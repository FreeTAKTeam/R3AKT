//! Step 3 integration tests for autonomous twin-node synchronization:
//! 1. Announce-driven immediate fetch with periodic refresh disabled (`refresh_interval: None`).
//! 2. Offline twin restart catches up automatically without manual refresh.
//! 3. Network loss + backbone restart triggers reconnect, re-announce, and delivery.

use std::net::{Ipv4Addr, TcpListener};
use std::time::{Duration, Instant};

use r3akt_rdo_adapter::{AssetStatus, EntityBody, RdoNode, RdoNodeConfig, object_iri, twin_iri};
use rand_core::OsRng;
use rdo_core::{Destination, Digest};
use rns_transport::identity::PrivateIdentity;
use rns_transport::iface::InterfaceSharedConfig;
use rns_transport::iface::tcp_server::TcpServer;
use rns_transport::transport::{Transport, TransportConfig};

const TIMEOUT: Duration = Duration::from_secs(20);
const WAIT_TIMEOUT: Duration = Duration::from_secs(20);

fn reserve_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .expect("reserve port")
        .local_addr()
        .expect("local addr")
        .port()
}

async fn start_relay_on(port: u16) -> (Transport, String) {
    let identity = PrivateIdentity::new_from_rand(OsRng);
    let mut config = TransportConfig::new("relay", &identity, true);
    config.set_transport_enabled(true);
    let transport = Transport::new(config);
    let manager = transport.iface_manager();
    let mut guard = manager.lock().await;
    let addr = format!("127.0.0.1:{port}");
    let server = TcpServer::new(addr.clone(), manager.clone());
    let server = guard.spawn(server, TcpServer::spawn);
    let searching = InterfaceSharedConfig {
        recursive_prs: Some(true),
        ..Default::default()
    };
    assert!(guard.set_shared_config(server, searching));
    drop(guard);
    tokio::time::sleep(Duration::from_millis(300)).await;
    (transport, addr)
}

async fn stop_relay(relay: Transport) {
    let iface_manager = relay.iface_manager();
    let mut manager = iface_manager.lock().await;
    let addresses: Vec<_> = manager.interface_hashes().into_iter().collect();
    let mut tasks = Vec::new();
    for addr in addresses {
        manager.stop_interface(addr);
        tasks.extend(manager.retire_worker_tree(addr));
    }
    manager.detach_interfaces();
    drop(manager);
    drop(iface_manager);
    for task in tasks {
        let _ = task.await;
    }
    drop(relay);
}

async fn wait_for_asset_status(
    node: &RdoNode,
    object: &Destination,
    expected_rev: Digest,
    expected_status: AssetStatus,
    expected_owner: Destination,
    step: &str,
) {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        if let Some(rec) = node.record(object).expect("read replica")
            && rec.revision().id == expected_rev
        {
            assert_eq!(
                rec.statement().map(|s| s.twin().hash()),
                Some(expected_owner),
                "OwnerStatement mismatch ({step}): expected {}",
                twin_iri(&expected_owner)
            );
            assert!(
                !rec.revision().is_withdrawal(),
                "expected active entity ({step}) for {}",
                object_iri(object)
            );
            let body = EntityBody::from_cbor_map(rec.revision().body.as_ref().expect("body"))
                .expect("decode body");
            assert_eq!(body.asset_status, Some(expected_status), "status ({step})");
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {} rev {} ({expected_status:?}) on {} ({step})",
            object_iri(object),
            hex::encode(expected_rev),
            node.label()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_for_withdrawal(
    node: &RdoNode,
    object: &Destination,
    expected_rev: Digest,
    expected_parent: Digest,
    expected_owner: Destination,
    step: &str,
) {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        if let Some(rec) = node.record(object).expect("read replica")
            && rec.revision().id == expected_rev
        {
            assert_eq!(rec.revision().parent, Some(expected_parent));
            assert_eq!(
                rec.statement().map(|s| s.twin().hash()),
                Some(expected_owner),
                "OwnerStatement mismatch ({step}): expected {}",
                twin_iri(&expected_owner)
            );
            assert!(
                rec.revision().is_withdrawal(),
                "expected withdrawal ({step}) for {}",
                object_iri(object)
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for withdrawal of {} rev {} on {} ({step})",
            object_iri(object),
            hex::encode(expected_rev),
            node.label()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn announce_driven_fetch_without_periodic_refresh() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_relay, hub) = start_relay_on(reserve_port()).await;

    let make_cfg = |label: &str| {
        let mut cfg = RdoNodeConfig::new(label, dir.path().join(label));
        cfg.hub_addr = Some(hub.clone());
        cfg.timeout = TIMEOUT;
        cfg.fetch_on_announce = true;
        cfg.refresh_interval = None;
        cfg
    };

    let owner = RdoNode::start(make_cfg("owner"))
        .await
        .expect("start owner");
    let observer = RdoNode::start(make_cfg("observer"))
        .await
        .expect("start observer");

    owner
        .allow_peer(observer.twin_public_identity(), Some(observer.label()))
        .expect("owner allow observer");
    observer
        .allow_peer(owner.twin_public_identity(), Some(owner.label()))
        .expect("observer allow owner");

    tokio::time::sleep(Duration::from_secs(1)).await;

    let (tanker, _) = owner
        .publish_asset(
            "Water Tanker #1",
            None,
            "WATER_TANKER",
            AssetStatus::Available,
            None,
            None,
            None,
        )
        .await
        .expect("publish tanker");
    let rev_1 = owner
        .record(&tanker)
        .expect("owner record")
        .expect("tanker exists")
        .revision()
        .id;

    wait_for_asset_status(
        &observer,
        &tanker,
        rev_1,
        AssetStatus::Available,
        owner.twin_id(),
        "initial publish without polling",
    )
    .await;

    let rev_2 = owner
        .update_asset_status(tanker, AssetStatus::Maintenance)
        .await
        .expect("update tanker");
    assert_ne!(rev_2, rev_1);

    wait_for_asset_status(
        &observer,
        &tanker,
        rev_2,
        AssetStatus::Maintenance,
        owner.twin_id(),
        "update without polling",
    )
    .await;

    let rev_3 = owner
        .withdraw_object(tanker)
        .await
        .expect("withdraw tanker");
    assert_ne!(rev_3, rev_2);

    wait_for_withdrawal(
        &observer,
        &tanker,
        rev_3,
        rev_2,
        owner.twin_id(),
        "withdraw without polling",
    )
    .await;

    owner.stop().await;
    observer.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_twin_catches_up_without_help() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_relay, hub) = start_relay_on(reserve_port()).await;
    let owner_dir = dir.path().join("owner");
    let observer_dir = dir.path().join("observer");

    let make_cfg = |label: &str, path: &std::path::Path| {
        let mut cfg = RdoNodeConfig::new(label, path);
        cfg.hub_addr = Some(hub.clone());
        cfg.timeout = TIMEOUT;
        cfg.fetch_on_announce = true;
        cfg.refresh_interval = Some(Duration::from_secs(1));
        cfg
    };

    let owner = RdoNode::start(make_cfg("owner", &owner_dir))
        .await
        .expect("start owner");
    let observer = RdoNode::start(make_cfg("observer", &observer_dir))
        .await
        .expect("start observer");

    let owner_pub = owner.twin_public_identity();
    let owner_id = owner.twin_id();
    owner
        .allow_peer(observer.twin_public_identity(), Some(observer.label()))
        .expect("owner allow observer");
    observer
        .allow_peer(owner_pub, Some(owner.label()))
        .expect("observer allow owner");

    tokio::time::sleep(Duration::from_secs(1)).await;

    let (tanker, _) = owner
        .publish_asset(
            "Water Tanker #1",
            None,
            "WATER_TANKER",
            AssetStatus::Available,
            None,
            None,
            None,
        )
        .await
        .expect("publish tanker");
    let rev_1 = owner
        .record(&tanker)
        .expect("owner record")
        .expect("tanker exists")
        .revision()
        .id;

    wait_for_asset_status(
        &observer,
        &tanker,
        rev_1,
        AssetStatus::Available,
        owner_id,
        "initial sync before going offline",
    )
    .await;

    // Take observer offline while owner updates the tanker.
    observer.stop().await;

    let rev_2 = owner
        .update_asset_status(tanker, AssetStatus::Maintenance)
        .await
        .expect("owner update while observer offline");
    assert_ne!(rev_2, rev_1);

    // Restart observer from the same data directory with owner configured as a trusted peer.
    let mut restart_cfg = make_cfg("observer", &observer_dir);
    restart_cfg.peers = vec![owner_pub];
    restart_cfg.peer_labels = vec![(owner_pub, String::from("owner"))];
    let observer = RdoNode::start(restart_cfg).await.expect("restart observer");

    // Must catch up automatically without any manual refresh call.
    wait_for_asset_status(
        &observer,
        &tanker,
        rev_2,
        AssetStatus::Maintenance,
        owner_id,
        "catch-up after offline period",
    )
    .await;

    owner.stop().await;
    observer.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reconnect_after_network_loss_reannounces_and_delivers_changes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let port = reserve_port();
    let (relay, hub) = start_relay_on(port).await;

    let make_cfg = |label: &str| {
        let mut cfg = RdoNodeConfig::new(label, dir.path().join(label));
        cfg.hub_addr = Some(hub.clone());
        cfg.timeout = TIMEOUT;
        cfg.fetch_on_announce = true;
        // Disable periodic polling to prove reconnect re-announce + fetch-on-announce heals delivery.
        cfg.refresh_interval = None;
        cfg
    };

    let owner = RdoNode::start(make_cfg("owner"))
        .await
        .expect("start owner");
    let observer = RdoNode::start(make_cfg("observer"))
        .await
        .expect("start observer");

    owner
        .allow_peer(observer.twin_public_identity(), Some(observer.label()))
        .expect("owner allow observer");
    observer
        .allow_peer(owner.twin_public_identity(), Some(owner.label()))
        .expect("observer allow owner");

    tokio::time::sleep(Duration::from_secs(1)).await;

    let (tanker, _) = owner
        .publish_asset(
            "Water Tanker #1",
            None,
            "WATER_TANKER",
            AssetStatus::Available,
            None,
            None,
            None,
        )
        .await
        .expect("publish tanker");
    let rev_1 = owner
        .record(&tanker)
        .expect("owner record")
        .expect("tanker exists")
        .revision()
        .id;

    wait_for_asset_status(
        &observer,
        &tanker,
        rev_1,
        AssetStatus::Available,
        owner.twin_id(),
        "initial sync before relay drop",
    )
    .await;

    // Simulate network loss / backbone restart by cleanly stopping the relay and closing all sockets.
    stop_relay(relay).await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    // Update while the backbone is down (announce cannot reach observer).
    let rev_2 = owner
        .update_asset_status(tanker, AssetStatus::Maintenance)
        .await
        .expect("owner update during outage");
    assert_ne!(rev_2, rev_1);

    // Bring a fresh relay up on the same port (empty path table).
    let (relay2, _hub2) = start_relay_on(port).await;

    // Twins reconnect, owner re-announces its objects, observer fetches rev_2 automatically.
    wait_for_asset_status(
        &observer,
        &tanker,
        rev_2,
        AssetStatus::Maintenance,
        owner.twin_id(),
        "reconnect re-announce after relay restart",
    )
    .await;

    owner.stop().await;
    observer.stop().await;
    stop_relay(relay2).await;
}
