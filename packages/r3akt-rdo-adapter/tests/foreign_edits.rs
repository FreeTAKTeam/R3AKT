//! Step 4 integration tests: edits and withdrawals of foreign objects are sent
//! to the owner over RDO, rejected by the owner's policy, and leave both the
//! owner's and observer's revision and state unchanged.

use std::net::{Ipv4Addr, TcpListener};
use std::time::{Duration, Instant};

use r3akt_rdo_adapter::{
    AdapterError, AssetStatus, EntityBody, EntityUpdate, RdoNode, RdoNodeConfig, object_iri,
};
use rand_core::OsRng;
use rdo_core::{Destination, Status};
use rns_transport::identity::PrivateIdentity;
use rns_transport::iface::InterfaceSharedConfig;
use rns_transport::iface::tcp_server::TcpServer;
use rns_transport::transport::{Transport, TransportConfig};

const TIMEOUT: Duration = Duration::from_secs(20);
const WAIT_TIMEOUT: Duration = Duration::from_secs(15);

async fn start_relay() -> (Transport, String) {
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .expect("reserve port")
        .local_addr()
        .expect("local addr")
        .port();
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

async fn wait_for_replica(node: &RdoNode, object: &Destination) {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        if node.record(object).expect("read replica").is_some() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {} replica on {}",
            object_iri(object),
            node.label()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn asset_status_of(node: &RdoNode, object: &Destination) -> AssetStatus {
    let rec = node
        .record(object)
        .expect("read record")
        .expect("record exists");
    let body =
        EntityBody::from_cbor_map(rec.revision().body.as_ref().expect("body")).expect("decode");
    body.asset_status.expect("asset_status present")
}

fn assert_tanker_unchanged(node: &RdoNode, object: &Destination, expected_rev: [u8; 32]) {
    let rec = node
        .record(object)
        .expect("read record")
        .expect("record exists");
    assert_eq!(rec.revision().id, expected_rev);
    assert!(!rec.revision().is_withdrawal());
    assert_eq!(asset_status_of(node, object), AssetStatus::Available);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn foreign_lost_update_and_withdraw_reach_owner_and_are_rejected() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_relay, hub) = start_relay().await;

    let make_cfg = |label: &str, name: &str| {
        let mut cfg = RdoNodeConfig::new(label, dir.path().join(name));
        cfg.hub_addr = Some(hub.clone());
        cfg.timeout = TIMEOUT;
        cfg.fetch_on_announce = true;
        cfg
    };

    let forestry = RdoNode::start(make_cfg("Forestry Dept", "forestry"))
        .await
        .expect("start forestry");
    let incident_cmd = RdoNode::start(make_cfg("Incident Command", "incident-cmd"))
        .await
        .expect("start incident-cmd");

    forestry
        .allow_peer(
            incident_cmd.twin_public_identity(),
            Some(incident_cmd.label()),
        )
        .expect("forestry allow incident-cmd");
    incident_cmd
        .allow_peer(forestry.twin_public_identity(), Some(forestry.label()))
        .expect("incident-cmd allow forestry");

    tokio::time::sleep(Duration::from_secs(1)).await;

    let (tanker, _) = forestry
        .publish_asset(
            "Water Tanker #1",
            Some("5000L fire water tanker".into()),
            "WATER_TANKER",
            AssetStatus::Available,
            Some("5000".into()),
            Some("liters".into()),
            None,
        )
        .await
        .expect("forestry publish tanker");

    wait_for_replica(&incident_cmd, &tanker).await;

    let rev_before = forestry
        .record(&tanker)
        .expect("forestry read tanker")
        .expect("tanker exists")
        .revision()
        .id;
    assert_tanker_unchanged(&forestry, &tanker, rev_before);
    assert_tanker_unchanged(&incident_cmd, &tanker, rev_before);
    assert_eq!(forestry.rejected_writes_count(), 0);

    // 1. Foreign LOST update reaches Forestry over RDO and is rejected.
    let update_result = incident_cmd
        .propose_entity_update_remote(
            tanker,
            EntityUpdate {
                asset_status: Some(AssetStatus::Lost.as_str().to_owned()),
                ..EntityUpdate::default()
            },
        )
        .await
        .expect("propose_entity_update_remote should return owner's OpResult");
    assert_eq!(update_result.status, Status::NotAuthorized);
    assert!(update_result.version.is_none());
    assert_eq!(forestry.rejected_writes_count(), 1);
    assert_tanker_unchanged(&forestry, &tanker, rev_before);
    assert_tanker_unchanged(&incident_cmd, &tanker, rev_before);

    // 2. Foreign withdraw reaches Forestry over RDO and is rejected.
    let withdraw_result = incident_cmd
        .withdraw_remote(tanker)
        .await
        .expect("withdraw_remote should return owner's OpResult");
    assert_eq!(withdraw_result.status, Status::NotAuthorized);
    assert!(withdraw_result.version.is_none());
    assert_eq!(forestry.rejected_writes_count(), 2);
    assert_tanker_unchanged(&forestry, &tanker, rev_before);
    assert_tanker_unchanged(&incident_cmd, &tanker, rev_before);

    forestry.stop().await;
    incident_cmd.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn foreign_edit_returns_rdo_error_when_owner_is_unreachable() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (relay, hub) = start_relay().await;

    let mut owner_cfg = RdoNodeConfig::new("Forestry Dept", dir.path().join("forestry"));
    owner_cfg.hub_addr = Some(hub.clone());
    owner_cfg.timeout = Duration::from_secs(2);
    owner_cfg.fetch_on_announce = true;

    let mut observer_cfg = RdoNodeConfig::new("Incident Command", dir.path().join("incident-cmd"));
    observer_cfg.hub_addr = Some(hub);
    observer_cfg.timeout = Duration::from_secs(2);
    observer_cfg.fetch_on_announce = true;

    let forestry = RdoNode::start(owner_cfg).await.expect("start forestry");
    let incident_cmd = RdoNode::start(observer_cfg)
        .await
        .expect("start incident-cmd");

    forestry
        .allow_peer(
            incident_cmd.twin_public_identity(),
            Some(incident_cmd.label()),
        )
        .expect("forestry allow incident-cmd");
    incident_cmd
        .allow_peer(forestry.twin_public_identity(), Some(forestry.label()))
        .expect("incident-cmd allow forestry");

    tokio::time::sleep(Duration::from_secs(1)).await;

    let (tanker, _) = forestry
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
        .expect("forestry publish tanker");

    wait_for_replica(&incident_cmd, &tanker).await;

    // Take both the owner and relay offline so the edit cannot reach Forestry.
    forestry.stop().await;
    stop_relay(relay).await;

    let err = incident_cmd
        .propose_entity_update_remote(
            tanker,
            EntityUpdate {
                asset_status: Some(AssetStatus::Lost.as_str().to_owned()),
                ..EntityUpdate::default()
            },
        )
        .await
        .expect_err("unreachable owner must return an error, not NotAuthorized");
    assert!(
        matches!(err, AdapterError::Rdo(_)),
        "expected AdapterError::Rdo for unreachable owner, got {err:?}"
    );

    incident_cmd.stop().await;
}
