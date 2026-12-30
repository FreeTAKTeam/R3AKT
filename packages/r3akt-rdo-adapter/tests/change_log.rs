//! Step 5 integration test: each twin keeps a permanent append-only JSON Lines
//! change log (`<data_dir>/changelog.jsonl`), and the full path of a change
//! can be followed across all three twins by revision digest.

use std::net::{Ipv4Addr, TcpListener};
use std::time::{Duration, Instant};

use r3akt_rdo_adapter::{
    AssetStatus, CHANGELOG_FILE, ChangeEvent, ChangeLog, ChangeLogEntry, EntityBody, EntityUpdate,
    RdoNode, RdoNodeConfig, object_iri,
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

async fn wait_for_status(node: &RdoNode, object: &Destination, expected: AssetStatus) {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        if let Some(rec) = node.record(object).expect("read replica")
            && !rec.revision().is_withdrawal()
            && let Some(body_map) = rec.revision().body.as_ref()
            && let Ok(body) = EntityBody::from_cbor_map(body_map)
            && body.asset_status == Some(expected)
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {} status {expected:?} on {}",
            object_iri(object),
            node.label()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_for_withdrawal(node: &RdoNode, object: &Destination) {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        if let Some(rec) = node.record(object).expect("read replica")
            && rec.revision().is_withdrawal()
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {} withdrawal on {}",
            object_iri(object),
            node.label()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn allow_all_peers(nodes: &[&RdoNode]) {
    for a in nodes {
        for b in nodes {
            if a.twin_id() != b.twin_id() {
                a.allow_peer(b.twin_public_identity(), Some(b.label()))
                    .expect("allow peer");
            }
        }
    }
}

fn assert_logs_trace_tanker_lifecycle(
    forestry_log: &[ChangeLogEntry],
    sar_log: &[ChangeLogEntry],
    ic_log: &[ChangeLogEntry],
    tanker_iri: &str,
    r0: &str,
    r1: &str,
    r2: &str,
) {
    // Rejected unauthorized edit appears on both Forestry and Incident Command logs.
    for (name, log) in [("Forestry", forestry_log), ("Incident Command", ic_log)] {
        assert!(
            log.iter().any(|e| {
                e.event == ChangeEvent::RequestRejected
                    && e.object == tanker_iri
                    && e.old_revision.as_deref() == Some(r0)
                    && e.new_revision.is_none()
            }),
            "expected request_rejected for R0 on {name} log: {log:#?}"
        );
    }

    // Follow R0 -> R1 and R1 -> R2 across all three logs.
    for (old_rev, new_rev) in [(r0, r1), (r1, r2)] {
        assert!(
            forestry_log.iter().any(|e| {
                e.event == ChangeEvent::ChangeMade
                    && e.object == tanker_iri
                    && e.old_revision.as_deref() == Some(old_rev)
                    && e.new_revision.as_deref() == Some(new_rev)
            }),
            "expected change_made {old_rev}->{new_rev} on Forestry log: {forestry_log:#?}"
        );
        for (name, log) in [("Search & Rescue", sar_log), ("Incident Command", ic_log)] {
            assert!(
                log.iter().any(|e| {
                    e.event == ChangeEvent::RevisionVerified
                        && e.object == tanker_iri
                        && e.old_revision.as_deref() == Some(old_rev)
                        && e.new_revision.as_deref() == Some(new_rev)
                }),
                "expected revision_verified {old_rev}->{new_rev} on {name} log: {log:#?}"
            );
        }
    }

    for (name, log) in [("Search & Rescue", sar_log), ("Incident Command", ic_log)] {
        assert!(
            log.iter().any(|e| {
                e.event == ChangeEvent::AnnounceHeard
                    && e.object == tanker_iri
                    && e.old_revision.is_none()
                    && e.new_revision.is_none()
            }),
            "expected announce_heard on {name} log: {log:#?}"
        );
    }
}

fn twin_config(label: &str, root: &std::path::Path, folder: &str, hub: &str) -> RdoNodeConfig {
    let mut cfg = RdoNodeConfig::new(label, root.join(folder));
    cfg.hub_addr = Some(hub.to_owned());
    cfg.timeout = TIMEOUT;
    cfg.fetch_on_announce = true;
    cfg
}

async fn start_three_twins(root: &std::path::Path, hub: &str) -> (RdoNode, RdoNode, RdoNode) {
    let forestry = RdoNode::start(twin_config("Forestry Dept", root, "forestry", hub))
        .await
        .expect("start forestry");
    let sar = RdoNode::start(twin_config("Search & Rescue", root, "sar", hub))
        .await
        .expect("start sar");
    let incident_cmd = RdoNode::start(twin_config("Incident Command", root, "incident-cmd", hub))
        .await
        .expect("start incident-cmd");
    allow_all_peers(&[&forestry, &sar, &incident_cmd]);
    tokio::time::sleep(Duration::from_secs(1)).await;
    (forestry, sar, incident_cmd)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn path_of_change_followed_across_all_three_twins_logs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_relay, hub) = start_relay().await;
    let (forestry, sar, incident_cmd) = start_three_twins(dir.path(), &hub).await;

    let forestry_log_path = forestry.change_log_path().to_path_buf();
    let sar_log_path = sar.change_log_path().to_path_buf();
    let ic_log_path = incident_cmd.change_log_path().to_path_buf();
    assert_eq!(
        forestry_log_path,
        dir.path().join("forestry").join(CHANGELOG_FILE)
    );
    assert_eq!(sar_log_path, dir.path().join("sar").join(CHANGELOG_FILE));
    assert_eq!(
        ic_log_path,
        dir.path().join("incident-cmd").join(CHANGELOG_FILE)
    );

    // 1. Forestry publishes Water Tanker #1 (R0); SAR and Incident Command verify R0.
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
        .expect("publish tanker");
    let tanker_iri = object_iri(&tanker);
    let r0 = hex::encode(
        forestry
            .record(&tanker)
            .expect("read r0")
            .expect("tanker exists")
            .revision()
            .id,
    );

    wait_for_status(&sar, &tanker, AssetStatus::Available).await;
    wait_for_status(&incident_cmd, &tanker, AssetStatus::Available).await;

    // 2. Incident Command attempts unauthorized LOST update -> rejected on both sides.
    let rejected = incident_cmd
        .propose_entity_update_remote(
            tanker,
            EntityUpdate {
                asset_status: Some(AssetStatus::Lost.as_str().to_owned()),
                ..EntityUpdate::default()
            },
        )
        .await
        .expect("remote propose returns OpResult");
    assert_eq!(rejected.status, Status::NotAuthorized);

    // 3. Forestry updates Water Tanker #1 to MAINTENANCE (R0 -> R1).
    let r1 = hex::encode(
        forestry
            .update_asset_status(tanker, AssetStatus::Maintenance)
            .await
            .expect("update tanker to MAINTENANCE"),
    );
    wait_for_status(&sar, &tanker, AssetStatus::Maintenance).await;
    wait_for_status(&incident_cmd, &tanker, AssetStatus::Maintenance).await;

    // 4. Forestry withdraws Water Tanker #1 (R1 -> R2).
    let r2 = hex::encode(
        forestry
            .withdraw_object(tanker)
            .await
            .expect("withdraw tanker"),
    );
    wait_for_withdrawal(&sar, &tanker).await;
    wait_for_withdrawal(&incident_cmd, &tanker).await;

    // Read changelog.jsonl directly from disk for all three twins.
    let forestry_log = ChangeLog::read_all(&forestry_log_path).expect("read forestry log");
    let sar_log = ChangeLog::read_all(&sar_log_path).expect("read sar log");
    let ic_log = ChangeLog::read_all(&ic_log_path).expect("read incident-cmd log");
    assert_logs_trace_tanker_lifecycle(
        &forestry_log,
        &sar_log,
        &ic_log,
        &tanker_iri,
        &r0,
        &r1,
        &r2,
    );

    // Restart Search & Rescue from its data_dir and confirm prior entries persist on disk.
    sar.stop().await;
    let sar_restarted = RdoNode::start(twin_config("Search & Rescue", dir.path(), "sar", &hub))
        .await
        .expect("restart sar");
    let sar_entries_after = sar_restarted
        .read_change_log()
        .expect("read restarted sar log");
    assert_eq!(sar_entries_after, sar_log);

    forestry.stop().await;
    sar_restarted.stop().await;
    incident_cmd.stop().await;
}
