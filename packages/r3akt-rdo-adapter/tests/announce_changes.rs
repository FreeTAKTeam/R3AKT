//! Step 2 test: every kind of change sends an empty `rdo.object` announce,
//! and a second twin hears each announce, fetches the new revision, and
//! verifies it (revision digest, payload/withdrawal state, and `OwnerStatement`).
//!
//! Covers all five change kinds through a loopback TCP relay:
//! 1. Entity creation (`publish_asset`)
//! 2. Relationship creation (`create_assigned_asset`)
//! 3. Entity update (`update_asset_status`)
//! 4. Relationship withdrawal (`withdraw_object` on a relationship)
//! 5. Entity withdrawal (`withdraw_object` on an entity)

use std::net::{Ipv4Addr, TcpListener};
use std::time::{Duration, Instant};

use r3akt_rdo_adapter::{
    AssetStatus, EntityBody, RdoNode, RdoNodeConfig, TYPE_ASSIGNED_ASSET, object_iri, twin_iri,
};
use rand_core::OsRng;
use rdo_core::identity::sha256;
use rdo_core::{Destination, Relation};
use rns_transport::identity::PrivateIdentity;
use rns_transport::iface::InterfaceSharedConfig;
use rns_transport::iface::tcp_server::TcpServer;
use rns_transport::transport::{AnnounceEvent, Transport, TransportConfig};
use tokio::sync::broadcast;

const TIMEOUT: Duration = Duration::from_secs(20);
const ANNOUNCE_TIMEOUT: Duration = Duration::from_secs(10);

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

async fn wait_for_object_announce(
    rx: &mut broadcast::Receiver<AnnounceEvent>,
    target: &Destination,
    step: &str,
) {
    let expected_name_hash: [u8; 10] = sha256(b"rdo.object")[..10]
        .try_into()
        .expect("10-byte name hash");
    let deadline = Instant::now() + ANNOUNCE_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for rdo.object announce ({step}) for {}",
            object_iri(target)
        );
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(event)) => {
                if event.name_hash != expected_name_hash {
                    continue;
                }
                let addr = event.destination.lock().await.desc.address_hash;
                if addr.as_slice() == target {
                    assert!(
                        event.app_data.as_slice().is_empty(),
                        "announce ({step}) must carry no payload, got {} bytes",
                        event.app_data.as_slice().len()
                    );
                    return;
                }
            }
            Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
            Ok(Err(broadcast::error::RecvError::Closed)) => {
                panic!("announce channel closed unexpectedly ({step})");
            }
            Err(elapsed) => {
                panic!(
                    "timed out ({elapsed}) waiting for rdo.object announce ({step}) for {}",
                    object_iri(target)
                );
            }
        }
    }
}

#[allow(clippy::too_many_lines)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn second_twin_hears_empty_announce_and_verifies_every_change_kind() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_relay, hub) = start_relay().await;

    let make_cfg = |label: &str| {
        let mut cfg = RdoNodeConfig::new(label, dir.path().join(label));
        cfg.hub_addr = Some(hub.clone());
        cfg.timeout = TIMEOUT;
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

    let mut observer_announces = observer.transport().recv_announces().await;

    // Allow TCP client links to relay to settle.
    tokio::time::sleep(Duration::from_secs(1)).await;

    let mission = observer
        .publish_mission("Fire in the Woods", None, "ACTIVE")
        .await
        .expect("observer publish mission");

    // 1. Entity creation.
    let (tanker, _) = owner
        .publish_asset(
            "Water Tanker #1",
            Some("4000L tanker".into()),
            "WATER_TANKER",
            AssetStatus::Available,
            Some("1".into()),
            Some("unit".into()),
            None,
        )
        .await
        .expect("owner publish tanker");
    wait_for_object_announce(&mut observer_announces, &tanker, "entity creation").await;

    let tanker_rev_1 = owner
        .record(&tanker)
        .expect("owner read tanker")
        .expect("tanker exists")
        .revision()
        .id;
    let report = observer
        .refresh_foreign_objects()
        .await
        .expect("observer refresh after entity creation");
    assert!(
        report.fetched >= 1 && report.failed == 0,
        "refresh failed after entity creation: {report:?}"
    );
    let rec = observer
        .record(&tanker)
        .expect("observer read tanker")
        .expect("observer tanker replica");
    assert_eq!(rec.revision().id, tanker_rev_1);
    assert_eq!(
        rec.statement().map(|s| s.twin().hash()),
        Some(owner.twin_id()),
        "entity creation OwnerStatement must name {}",
        twin_iri(&owner.twin_id())
    );
    let body = EntityBody::from_cbor_map(rec.revision().body.as_ref().expect("entity body"))
        .expect("decode entity body");
    assert_eq!(body.asset_status, Some(AssetStatus::Available));
    assert!(!rec.revision().is_withdrawal());

    // 2. Relationship creation (without Outbox delivery, so observer relies on announce + fetch).
    let rel = owner
        .create_assigned_asset(tanker, mission)
        .await
        .expect("owner create AssignedAsset");
    wait_for_object_announce(&mut observer_announces, &rel, "relationship creation").await;

    let rel_rev_1 = owner
        .record(&rel)
        .expect("owner read rel")
        .expect("rel exists")
        .revision()
        .id;
    let report = observer
        .refresh_foreign_objects()
        .await
        .expect("observer refresh after relationship creation");
    assert!(
        report.fetched >= 1 && report.failed == 0,
        "refresh failed after relationship creation: {report:?}"
    );
    let rel_rec = observer
        .record(&rel)
        .expect("observer read rel")
        .expect("observer rel replica");
    assert_eq!(rel_rec.revision().id, rel_rev_1);
    assert_eq!(
        rel_rec.statement().map(|s| s.twin().hash()),
        Some(owner.twin_id()),
        "relationship creation OwnerStatement must name {}",
        twin_iri(&owner.twin_id())
    );
    assert!(!rel_rec.revision().is_withdrawal());
    let Some(Relation::Relationship(r)) = rel_rec.revision().relation() else {
        panic!("expected Relationship revision for {}", object_iri(&rel));
    };
    assert_eq!(r.kind, TYPE_ASSIGNED_ASSET);
    assert_eq!(r.source, tanker);
    assert_eq!(r.destination, mission);

    // 3. Entity update.
    let tanker_rev_2 = owner
        .update_asset_status(tanker, AssetStatus::Maintenance)
        .await
        .expect("owner update tanker to MAINTENANCE");
    assert_ne!(tanker_rev_2, tanker_rev_1);
    wait_for_object_announce(&mut observer_announces, &tanker, "entity update").await;

    let report = observer
        .refresh_foreign_objects()
        .await
        .expect("observer refresh after entity update");
    assert!(
        report.fetched >= 1 && report.failed == 0,
        "refresh failed after entity update: {report:?}"
    );
    let rec = observer
        .record(&tanker)
        .expect("observer read updated tanker")
        .expect("observer updated tanker replica");
    assert_eq!(rec.revision().id, tanker_rev_2);
    assert_eq!(rec.revision().parent, Some(tanker_rev_1));
    assert_eq!(
        rec.statement().map(|s| s.twin().hash()),
        Some(owner.twin_id()),
        "entity update OwnerStatement must name {}",
        twin_iri(&owner.twin_id())
    );
    let body = EntityBody::from_cbor_map(rec.revision().body.as_ref().expect("updated body"))
        .expect("decode updated body");
    assert_eq!(body.asset_status, Some(AssetStatus::Maintenance));
    assert!(!rec.revision().is_withdrawal());

    // 4. Relationship withdrawal (without Outbox delivery, so observer relies on announce + fetch).
    let rel_rev_2 = owner
        .withdraw_object(rel)
        .await
        .expect("owner withdraw relationship");
    assert_ne!(rel_rev_2, rel_rev_1);
    wait_for_object_announce(&mut observer_announces, &rel, "relationship withdrawal").await;

    let report = observer
        .refresh_foreign_objects()
        .await
        .expect("observer refresh after relationship withdrawal");
    assert!(
        report.withdrawn >= 1 && report.failed == 0,
        "refresh failed after relationship withdrawal: {report:?}"
    );
    let rel_rec = observer
        .record(&rel)
        .expect("observer read withdrawn rel")
        .expect("observer withdrawn rel replica");
    assert_eq!(rel_rec.revision().id, rel_rev_2);
    assert_eq!(rel_rec.revision().parent, Some(rel_rev_1));
    assert_eq!(
        rel_rec.statement().map(|s| s.twin().hash()),
        Some(owner.twin_id()),
        "relationship withdrawal OwnerStatement must name {}",
        twin_iri(&owner.twin_id())
    );
    assert!(rel_rec.revision().is_withdrawal());

    // 5. Entity withdrawal.
    let tanker_rev_3 = owner
        .withdraw_object(tanker)
        .await
        .expect("owner withdraw tanker");
    assert_ne!(tanker_rev_3, tanker_rev_2);
    wait_for_object_announce(&mut observer_announces, &tanker, "entity withdrawal").await;

    let report = observer
        .refresh_foreign_objects()
        .await
        .expect("observer refresh after entity withdrawal");
    assert!(
        report.withdrawn >= 1 && report.failed == 0,
        "refresh failed after entity withdrawal: {report:?}"
    );
    let rec = observer
        .record(&tanker)
        .expect("observer read withdrawn tanker")
        .expect("observer withdrawn tanker replica");
    assert_eq!(rec.revision().id, tanker_rev_3);
    assert_eq!(rec.revision().parent, Some(tanker_rev_2));
    assert_eq!(
        rec.statement().map(|s| s.twin().hash()),
        Some(owner.twin_id()),
        "entity withdrawal OwnerStatement must name {}",
        twin_iri(&owner.twin_id())
    );
    assert!(rec.revision().is_withdrawal());

    owner.stop().await;
    observer.stop().await;
}

/// The announces of all peers reach a Twin over one interface, so they can come close together
/// although each peer paces its own. The Twin must not hold them: it would then learn of a new
/// object only after half a minute or more, one every 5 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn twin_hears_a_burst_of_new_objects_at_once() {
    const OBJECTS: usize = 12;

    let dir = tempfile::tempdir().expect("tempdir");
    let (backbone, hub) = start_relay().await;
    let mut cfg = RdoNodeConfig::new("observer", dir.path().join("observer"));
    cfg.hub_addr = Some(hub);
    cfg.timeout = TIMEOUT;
    let observer = RdoNode::start(cfg).await.expect("start observer");
    // Allow the TCP client link to settle.
    tokio::time::sleep(Duration::from_secs(1)).await;

    for _ in 0..OBJECTS {
        let identity = PrivateIdentity::new_from_rand(OsRng);
        let object = rdo_core::rns::object::register(&backbone, &identity).await;
        backbone.send_announce(&object, None).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let deadline = Instant::now() + ANNOUNCE_TIMEOUT;
    loop {
        let heard = observer.discovered_objects().len();
        if heard == OBJECTS {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "heard {heard} of {OBJECTS} new objects"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    observer.stop().await;
}
