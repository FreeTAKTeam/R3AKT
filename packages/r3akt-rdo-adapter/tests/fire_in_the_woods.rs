//! Three-node closed-Fabric "Fire in the Woods" integration test.
//!
//! Verifies:
//! 1. Three isolated `RdoNode` instances (`org1-forestry`, `org2-sar`, `org3-incident-cmd`)
//!    over loopback TCP relay with separate `SQLite` directories and announce subscription
//!    before publication (zero pre-shared object hashes).
//! 2. Org 1 publishes `Organization` + `Asset` ("Water Tanker #1", `AVAILABLE`) + `OwnedBy`.
//!    Org 2 publishes `Organization` + `Asset` ("Thermal Drone", `AVAILABLE`) + `OwnedBy`.
//!    Org 3 publishes `Organization` + `Mission` ("Fire in the Woods").
//! 3. Org 3 discovers Org 1 & Org 2's Assets via announce + `RecordFetch` and verifies `OwnerStatement`s.
//! 4. Org 3 creates `AssignedAsset` (`Asset -> Mission`) for both foreign Assets and delivers via
//!    `Outbox`; both Org 1 and Org 2's `ReferenceService` receive and hold them.
//! 5. Org 3's attempt to mutate Org 1's Asset over the network is rejected (`Status::NotAuthorized`).
//! 6. Org 1 updates "Water Tanker #1" to `MAINTENANCE`; Org 3 calls `refresh_foreign_objects()` and
//!    observes `MAINTENANCE` BEFORE withdrawal.
//! 7. Org 1 issues `Request::withdraw` on "Water Tanker #1"; Org 3 refreshes and observes terminal
//!    withdrawal (`withdrawn: true`).
//! 8. All 3 nodes restart from their `SQLite` files; Destinations are identical and terminal
//!    withdrawal persists.
//!
//! After steps 4, 6, 7 and 8 an Oxigraph view of Org 3's accepted records answers one SPARQL
//! query that crosses all three Twins (Mission → Asset → owning Organization).

mod graph;

use std::net::{Ipv4Addr, TcpListener};
use std::time::{Duration, Instant};

use graph::GraphView;
use r3akt_rdo_adapter::{
    AssetStatus, EntityBody, RdoNode, RdoNodeConfig, TYPE_ASSET, TYPE_ASSIGNED_ASSET, TYPE_MISSION,
    TYPE_ORGANIZATION, TYPE_OWNED_BY, object_iri, parse_object_iri, twin_iri,
};
use rand_core::OsRng;
use rdo_core::{Destination, Status};
use rns_transport::identity::PrivateIdentity;
use rns_transport::iface::InterfaceSharedConfig;
use rns_transport::iface::tcp_server::TcpServer;
use rns_transport::transport::{Transport, TransportConfig};

const TIMEOUT: Duration = Duration::from_secs(20);

/// Starts a loopback TCP relay that searches for paths it does not know, matching
/// Fabric's `rns_references.rs` harness.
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

async fn wait_for_discovered(
    node: &RdoNode,
    expected_count: usize,
    timeout: Duration,
) -> Vec<Destination> {
    let deadline = Instant::now() + timeout;
    loop {
        let found = node.discovered_objects();
        if found.len() >= expected_count {
            return found;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {expected_count} discovered objects, got {}: {:?}",
            found.len(),
            found.iter().map(object_iri).collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Reads every record that `node` holds and brings `view` up to date with it.
fn sync_view(view: &GraphView, node: &RdoNode) {
    let snapshot = node.snapshot().expect("snapshot");
    let objects = snapshot.local_twin.objects.iter();
    let foreign = snapshot.foreign_twins.iter().flat_map(|t| &t.objects);
    let iris = objects
        .chain(foreign)
        .map(|o| &o.iri)
        .chain(snapshot.relationships.iter().map(|r| &r.iri));
    for iri in iris {
        let dest = parse_object_iri(iri).expect("object IRI");
        let record = node.record(&dest).expect("read record");
        view.apply(&record.expect("snapshot object has a record"));
    }
}

#[allow(clippy::too_many_lines)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fire_in_the_woods_three_twin_closed_fabric() {
    let dir = tempfile::tempdir().expect("tempdir");
    let org1_dir = dir.path().join("org1-forestry");
    let org2_dir = dir.path().join("org2-sar");
    let org3_dir = dir.path().join("org3-incident-cmd");

    let (_relay, hub) = start_relay().await;

    let make_cfg = |label: &str, path: &std::path::Path| {
        let mut cfg = RdoNodeConfig::new(label, path);
        cfg.hub_addr = Some(hub.clone());
        cfg.timeout = TIMEOUT;
        cfg
    };

    // Start all 3 nodes BEFORE any object is published so announce subscriptions are live.
    let org1 = RdoNode::start(make_cfg("org1-forestry", &org1_dir))
        .await
        .expect("start org1");
    let org2 = RdoNode::start(make_cfg("org2-sar", &org2_dir))
        .await
        .expect("start org2");
    let org3 = RdoNode::start(make_cfg("org3-incident-cmd", &org3_dir))
        .await
        .expect("start org3");

    // Configure closed-Fabric peer membership (identities only — ZERO pre-shared object hashes).
    let peers = [
        (org1.twin_public_identity(), org1.label()),
        (org2.twin_public_identity(), org2.label()),
        (org3.twin_public_identity(), org3.label()),
    ];
    for node in [&org1, &org2, &org3] {
        for (pub_id, lbl) in peers {
            node.allow_peer(pub_id, Some(lbl)).expect("allow peer");
        }
    }

    // Wait for TCP links to relay to establish.
    tokio::time::sleep(Duration::from_secs(1)).await;

    // Org 1: Forestry Department + Water Tanker #1 (AVAILABLE) + OwnedBy
    let org1_entity = org1
        .publish_organization("Forestry Department", Some("Wildfire tanker unit".into()))
        .await
        .expect("publish org1");
    let (tanker, tanker_owned_by) = org1
        .publish_asset(
            "Water Tanker #1",
            Some("4000L fire water tanker".into()),
            "WATER_TANKER",
            AssetStatus::Available,
            Some("1".into()),
            Some("unit".into()),
            Some(org1_entity),
        )
        .await
        .expect("publish tanker");
    let tanker_owned_by = tanker_owned_by.expect("OwnedBy relationship for tanker");

    // Org 2: Search & Rescue + Thermal Drone (AVAILABLE) + OwnedBy
    let org2_entity = org2
        .publish_organization("Search & Rescue", Some("Aerial thermal recon".into()))
        .await
        .expect("publish org2");
    let (drone, drone_owned_by) = org2
        .publish_asset(
            "Thermal Drone",
            Some("IR quadcopter".into()),
            "DRONE",
            AssetStatus::Available,
            Some("1".into()),
            Some("unit".into()),
            Some(org2_entity),
        )
        .await
        .expect("publish drone");
    let drone_owned_by = drone_owned_by.expect("OwnedBy relationship for drone");

    // Org 3: Incident Command + Mission ("Fire in the Woods")
    let org3_entity = org3
        .publish_organization("Incident Command", Some("Unified command".into()))
        .await
        .expect("publish org3");
    let mission = org3
        .publish_mission(
            "Fire in the Woods",
            Some("Sector north wildfire".into()),
            "ACTIVE",
        )
        .await
        .expect("publish mission");

    // Org 3 discovers all 6 foreign rdo.object announces (2 orgs, 2 assets, 2 OwnedBy).
    let discovered = wait_for_discovered(&org3, 6, TIMEOUT).await;
    for expected in [
        org1_entity,
        tanker,
        tanker_owned_by,
        org2_entity,
        drone,
        drone_owned_by,
    ] {
        assert!(
            discovered.contains(&expected),
            "org3 failed to discover {}",
            object_iri(&expected)
        );
    }

    // Org 3 fetches all discovered foreign records via RecordFetch and verifies OwnerStatements.
    let report = org3.refresh_foreign_objects().await.expect("refresh org3");
    assert_eq!(
        report.fetched, 6,
        "expected 6 fetched foreign records: {report:?}"
    );
    assert_eq!(report.failed, 0, "unexpected fetch failures: {report:?}");

    let tanker_rec = org3
        .record(&tanker)
        .expect("read tanker")
        .expect("tanker replica exists");
    assert_eq!(
        tanker_rec.statement().map(|s| s.twin().hash()),
        Some(org1.twin_id()),
        "tanker OwnerStatement must name org1"
    );
    let drone_rec = org3
        .record(&drone)
        .expect("read drone")
        .expect("drone replica exists");
    assert_eq!(
        drone_rec.statement().map(|s| s.twin().hash()),
        Some(org2.twin_id()),
        "drone OwnerStatement must name org2"
    );

    // Org 3 creates AssignedAsset (Asset -> Mission) for both foreign Assets and delivers via Outbox.
    let (assign_tanker, tanker_deliveries) = org3
        .assign_asset(tanker, mission)
        .await
        .expect("assign tanker");
    assert!(
        tanker_deliveries
            .iter()
            .any(|d| d.error.is_none() && d.kept.contains(&assign_tanker)),
        "org1 did not accept AssignedAsset for tanker: {tanker_deliveries:?}"
    );
    let (assign_drone, drone_deliveries) = org3
        .assign_asset(drone, mission)
        .await
        .expect("assign drone");
    assert!(
        drone_deliveries
            .iter()
            .any(|d| d.error.is_none() && d.kept.contains(&assign_drone)),
        "org2 did not accept AssignedAsset for drone: {drone_deliveries:?}"
    );

    // Confirm both Org 1 and Org 2's ReferenceService hold the cross-owner AssignedAsset relationships.
    let org1_snap = org1.snapshot().expect("org1 snapshot");
    let org1_assigned = org1_snap
        .relationships
        .iter()
        .find(|r| r.iri == object_iri(&assign_tanker))
        .expect("org1 must hold AssignedAsset for tanker");
    assert_eq!(org1_assigned.type_iri, TYPE_ASSIGNED_ASSET);
    assert_eq!(org1_assigned.source, object_iri(&tanker));
    assert_eq!(org1_assigned.destination, object_iri(&mission));
    assert_eq!(org1_assigned.source_role, "asset");
    assert_eq!(org1_assigned.destination_role, "mission_or_assignment");
    assert_eq!(
        org1_assigned.owner_twin.as_deref(),
        Some(twin_iri(&org3.twin_id()).as_str())
    );
    assert!(!org1_assigned.withdrawn);

    let org2_snap = org2.snapshot().expect("org2 snapshot");
    let org2_assigned = org2_snap
        .relationships
        .iter()
        .find(|r| r.iri == object_iri(&assign_drone))
        .expect("org2 must hold AssignedAsset for drone");
    assert_eq!(org2_assigned.type_iri, TYPE_ASSIGNED_ASSET);
    assert_eq!(
        org2_assigned.owner_twin.as_deref(),
        Some(twin_iri(&org3.twin_id()).as_str())
    );

    // Check OwnedBy relationship is also visible on Org 1 snapshot.
    assert!(
        org1_snap
            .relationships
            .iter()
            .any(|r| r.iri == object_iri(&tanker_owned_by)
                && r.type_iri == TYPE_OWNED_BY
                && r.source == object_iri(&tanker)
                && r.destination == object_iri(&org1_entity)
                && r.source_role == "owned_entity"
                && r.destination_role == "owner_organization"),
        "org1 snapshot missing OwnedBy relationship"
    );

    // One query crosses three Twins: Org 3's Mission and assignments, the Assets and Organizations
    // of Org 1 and Org 2. Each row names the Twin that owns the Asset.
    let row = |asset: &str, status: &str, organization: &str, twin: Destination| {
        [asset, status, organization, &twin_iri(&twin)].map(str::to_owned)
    };
    let drone_row = row(
        "Thermal Drone",
        "AVAILABLE",
        "Search & Rescue",
        org2.twin_id(),
    );
    let view = GraphView::new();
    sync_view(&view, &org3);
    assert_eq!(
        view.mission_assets(&mission),
        [
            drone_row.clone(),
            row(
                "Water Tanker #1",
                "AVAILABLE",
                "Forestry Department",
                org1.twin_id()
            ),
        ]
    );
    let quads = view.len();
    sync_view(&view, &org3);
    assert_eq!(view.len(), quads, "applying the same heads changes nothing");

    // Org 3 attempts to mutate Org 1's Asset -> MUST be rejected with NOT_AUTHORIZED.
    let forged_body = EntityBody::asset(
        "Water Tanker #1",
        Some("Hijacked".into()),
        "WATER_TANKER",
        AssetStatus::Lost,
        Some("1".into()),
        Some("unit".into()),
    )
    .to_cbor_map()
    .expect("encode forged body");
    let denied = org3
        .propose_remote(tanker, tanker_rec.revision().id, forged_body)
        .await
        .expect("remote propose answered");
    assert_eq!(
        denied.status,
        Status::NotAuthorized,
        "foreign mutation must be NOT_AUTHORIZED"
    );

    // Org 1 updates Water Tanker #1 to MAINTENANCE; Org 3 refreshes and observes MAINTENANCE BEFORE withdrawal.
    org1.update_asset_status(tanker, AssetStatus::Maintenance)
        .await
        .expect("update tanker to MAINTENANCE");
    let report = org3
        .refresh_foreign_objects()
        .await
        .expect("refresh after MAINTENANCE");
    assert_eq!(
        report.failed, 0,
        "unexpected failures refreshing MAINTENANCE: {report:?}"
    );

    let snap_maint = org3.snapshot().expect("org3 snapshot after MAINTENANCE");
    let org1_foreign = snap_maint
        .foreign_twins
        .iter()
        .find(|t| t.twin_id == twin_iri(&org1.twin_id()))
        .expect("org1 present in org3 foreign_twins");
    let tanker_maint = org1_foreign
        .objects
        .iter()
        .find(|o| o.iri == object_iri(&tanker))
        .expect("tanker present in org3 snapshot");
    assert_eq!(tanker_maint.type_iri, TYPE_ASSET);
    assert_eq!(
        tanker_maint
            .properties
            .get("asset_status")
            .and_then(serde_json::Value::as_str),
        Some("MAINTENANCE"),
        "org3 must observe MAINTENANCE before withdrawal"
    );
    assert!(!tanker_maint.withdrawn);

    // The new revision replaces the old one in the view: one row, one status.
    sync_view(&view, &org3);
    assert_eq!(
        view.mission_assets(&mission),
        [
            drone_row.clone(),
            row(
                "Water Tanker #1",
                "MAINTENANCE",
                "Forestry Department",
                org1.twin_id()
            ),
        ]
    );

    // Org 1 issues Request::withdraw on Water Tanker #1; Org 3 refreshes and observes terminal withdrawal.
    org1.withdraw_object(tanker).await.expect("withdraw tanker");
    let report = org3
        .refresh_foreign_objects()
        .await
        .expect("refresh after withdraw");
    assert_eq!(
        report.failed, 0,
        "unexpected failures refreshing withdrawal: {report:?}"
    );
    assert!(
        report.withdrawn >= 1,
        "expected at least 1 withdrawn object in report: {report:?}"
    );

    let snap_withdrawn = org3.snapshot().expect("org3 snapshot after withdraw");
    let org1_foreign = snap_withdrawn
        .foreign_twins
        .iter()
        .find(|t| t.twin_id == twin_iri(&org1.twin_id()))
        .expect("org1 still present after withdraw");
    let tanker_w = org1_foreign
        .objects
        .iter()
        .find(|o| o.iri == object_iri(&tanker))
        .expect("withdrawn tanker still visible in snapshot");
    assert!(tanker_w.withdrawn, "tanker must be marked withdrawn: true");

    sync_view(&view, &org3);
    assert_eq!(
        view.mission_assets(&mission),
        std::slice::from_ref(&drone_row),
        "a withdrawn Asset leaves the view"
    );

    // Save pre-restart identities and Destinations.
    let org1_twin = org1.twin_id();
    let org2_twin = org2.twin_id();
    let org3_twin = org3.twin_id();

    // Stop and restart all 3 nodes from their SQLite files.
    org1.stop().await;
    org2.stop().await;
    org3.stop().await;

    let org1_r = RdoNode::start(make_cfg("org1-forestry", &org1_dir))
        .await
        .expect("restart org1");
    let org2_r = RdoNode::start(make_cfg("org2-sar", &org2_dir))
        .await
        .expect("restart org2");
    let org3_r = RdoNode::start(make_cfg("org3-incident-cmd", &org3_dir))
        .await
        .expect("restart org3");

    assert_eq!(org1_r.twin_id(), org1_twin);
    assert_eq!(org2_r.twin_id(), org2_twin);
    assert_eq!(org3_r.twin_id(), org3_twin);

    // Verify identical object Destinations and persisted terminal withdrawal on owner & observer.
    let org1_snap_r = org1_r.snapshot().expect("restarted org1 snapshot");
    assert!(
        org1_snap_r
            .local_twin
            .objects
            .iter()
            .any(|o| o.iri == object_iri(&org1_entity) && o.type_iri == TYPE_ORGANIZATION),
        "restarted org1 missing Organization"
    );
    let org1_tanker_r = org1_snap_r
        .local_twin
        .objects
        .iter()
        .find(|o| o.iri == object_iri(&tanker))
        .expect("restarted org1 missing tanker");
    assert!(
        org1_tanker_r.withdrawn,
        "tanker withdrawal must persist on org1 after restart"
    );

    let org2_snap_r = org2_r.snapshot().expect("restarted org2 snapshot");
    assert!(
        org2_snap_r
            .local_twin
            .objects
            .iter()
            .any(|o| o.iri == object_iri(&drone) && !o.withdrawn),
        "restarted org2 missing drone"
    );

    let org3_snap_r = org3_r.snapshot().expect("restarted org3 snapshot");
    assert!(
        org3_snap_r
            .local_twin
            .objects
            .iter()
            .any(|o| o.iri == object_iri(&org3_entity) && o.type_iri == TYPE_ORGANIZATION),
        "restarted org3 missing Organization"
    );
    assert!(
        org3_snap_r
            .local_twin
            .objects
            .iter()
            .any(|o| o.iri == object_iri(&mission) && o.type_iri == TYPE_MISSION),
        "restarted org3 missing Mission"
    );
    let org3_tanker_r = org3_snap_r
        .foreign_twins
        .iter()
        .flat_map(|t| &t.objects)
        .find(|o| o.iri == object_iri(&tanker))
        .expect("restarted org3 missing tanker replica");
    assert!(
        org3_tanker_r.withdrawn,
        "tanker withdrawal must persist on org3 after restart"
    );

    // The view is disposable: a new one built from Org 3's SQLite file gives the same answer.
    let rebuilt = GraphView::new();
    sync_view(&rebuilt, &org3_r);
    assert_eq!(rebuilt.mission_assets(&mission), [drone_row]);
    assert_eq!(rebuilt.len(), view.len());

    org1_r.stop().await;
    org2_r.stop().await;
    org3_r.stop().await;
}
