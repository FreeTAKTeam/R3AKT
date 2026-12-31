//! Step 1 network proof: three independent `RdoNode` twins connected as TCP
//! clients to a real `reticulumd` backbone process.
//!
//! Proves through `reticulumd` (no in-process relay):
//! 1. Repeated announces for the same `rdo.object` destination are forwarded
//!    from `org1-forestry` to both `org2-sar` and `org3-incident-cmd`.
//! 2. Reads (`read_remote` and `refresh_foreign_objects`) return the verified
//!    `OwnerStatement` and payload.
//! 3. Unauthorized edits (`propose_remote` from `org3-incident-cmd` against
//!    `org1-forestry`'s object) reach the owner, are rejected with
//!    `Status::NotAuthorized`, and leave the owner's revision unchanged.
//!
//! Run explicitly against a built `reticulumd` binary:
//! ```sh
//! RETICULUMD_BIN=/path/to/reticulumd \
//!   cargo test -p r3akt-rdo-adapter --test backbone_network_proof -- --ignored --nocapture
//! ```

use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use r3akt_rdo_adapter::{AssetStatus, EntityBody, RdoNode, RdoNodeConfig, object_iri, twin_iri};
use rdo_core::{Destination, OpResult, Status};
use rns_transport::transport::AnnounceEvent;
use tokio::sync::broadcast;

const TIMEOUT: Duration = Duration::from_secs(20);
const ANNOUNCE_TIMEOUT: Duration = Duration::from_secs(15);

/// RAII guard that terminates and reaps the `reticulumd` subprocess on drop.
struct ReticulumdGuard {
    child: Child,
    addr: String,
    log_path: PathBuf,
}

impl ReticulumdGuard {
    fn addr(&self) -> &str {
        &self.addr
    }
}

impl Drop for ReticulumdGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn find_reticulumd() -> PathBuf {
    if let Some(raw) = std::env::var_os("RETICULUMD_BIN") {
        let path = PathBuf::from(raw);
        assert!(
            path.is_file(),
            "RETICULUMD_BIN={} does not exist or is not a file",
            path.display()
        );
        return path;
    }

    if let Ok(output) = Command::new("which").arg("reticulumd").output()
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if !text.is_empty() {
            let path = PathBuf::from(text);
            if path.is_file() {
                return path;
            }
        }
    }

    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let candidates = [
        manifest_dir.join("../../../LXMF-rs/target/release/reticulumd"),
        manifest_dir.join("../../../LXMF-rs/target/debug/reticulumd"),
    ];
    for candidate in candidates {
        if candidate.is_file() {
            return candidate;
        }
    }

    panic!(
        "could not locate reticulumd binary; set RETICULUMD_BIN, put reticulumd on PATH, or build LXMF-rs"
    );
}

fn reserve_port() -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("reserve free TCP port");
    listener.local_addr().expect("local addr").port()
}

fn start_reticulumd(work_dir: &Path) -> ReticulumdGuard {
    let bin = find_reticulumd();
    let port = reserve_port();
    let addr = format!("127.0.0.1:{port}");
    let config_path = work_dir.join("backbone.toml");
    let db_path = work_dir.join("reticulum.db");
    let identity_path = work_dir.join("identity");
    let rpc_sock_path = work_dir.join("rpc.sock");
    let log_path = work_dir.join("reticulumd.log");

    let template = include_str!("../config/backbone.toml");
    let config_text = template.replace("port = 4242", &format!("port = {port}"));
    assert!(
        config_text.contains(&format!("port = {port}")),
        "backbone.toml template must contain `port = 4242`"
    );
    std::fs::write(&config_path, config_text).expect("write backbone.toml");

    let log_file = std::fs::File::create(&log_path).expect("create reticulumd log");
    let log_err = log_file.try_clone().expect("clone log file handle");

    let child = Command::new(&bin)
        .arg("--config")
        .arg(&config_path)
        .arg("--db")
        .arg(&db_path)
        .arg("--identity")
        .arg(&identity_path)
        .arg("--rpc-unix")
        .arg(&rpc_sock_path)
        .arg("--strict-interface-startup")
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err))
        .spawn()
        .unwrap_or_else(|err| panic!("failed to spawn {}: {err}", bin.display()));

    let mut guard = ReticulumdGuard {
        child,
        addr: addr.clone(),
        log_path,
    };

    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Ok(Some(status)) = guard.child.try_wait() {
            let log = std::fs::read_to_string(&guard.log_path).unwrap_or_default();
            panic!("reticulumd exited early with {status}\n--- log ---\n{log}");
        }
        if TcpStream::connect(&addr).is_ok() {
            println!("started reticulumd ({}) on {addr}", bin.display());
            return guard;
        }
        if Instant::now() >= deadline {
            let log = std::fs::read_to_string(&guard.log_path).unwrap_or_default();
            panic!("timed out waiting for reticulumd TCP listener on {addr}\n--- log ---\n{log}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

async fn wait_for_announce(
    rx: &mut broadcast::Receiver<AnnounceEvent>,
    target: &Destination,
    label: &str,
    timeout: Duration,
) -> Instant {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for announce of {} on {label}",
            object_iri(target)
        );
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(event)) => {
                let addr = event.destination.lock().await.desc.address_hash;
                if addr.as_slice() == target {
                    return Instant::now();
                }
            }
            Ok(Err(broadcast::error::RecvError::Lagged(skipped))) => {
                eprintln!("{label}: announce receiver lagged by {skipped} events");
            }
            Ok(Err(broadcast::error::RecvError::Closed)) => {
                panic!("{label}: announce channel closed unexpectedly");
            }
            Err(elapsed) => {
                panic!(
                    "timed out ({elapsed}) waiting for announce of {} on {label}",
                    object_iri(target)
                );
            }
        }
    }
}

fn dump_log(path: &Path) {
    if let Ok(text) = std::fs::read_to_string(path) {
        let lines: Vec<&str> = text.lines().collect();
        let start = lines.len().saturating_sub(40);
        eprintln!(
            "--- reticulumd log (last {} lines) ---",
            lines.len() - start
        );
        for line in &lines[start..] {
            eprintln!("{line}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a real reticulumd binary (run with -- --ignored)"]
#[allow(clippy::too_many_lines)]
async fn reticulumd_forwards_repeated_announces_reads_and_rejected_edits() {
    let dir = tempfile::tempdir().expect("tempdir");
    let daemon_dir = dir.path().join("reticulumd");
    std::fs::create_dir_all(&daemon_dir).expect("create daemon dir");
    let daemon = start_reticulumd(&daemon_dir);
    let hub = daemon.addr().to_owned();

    let make_cfg = |label: &str| {
        let mut cfg = RdoNodeConfig::new(label, dir.path().join(label));
        cfg.hub_addr = Some(hub.clone());
        cfg.timeout = TIMEOUT;
        cfg
    };

    let org1 = RdoNode::start(make_cfg("org1-forestry"))
        .await
        .expect("start org1");
    let org2 = RdoNode::start(make_cfg("org2-sar"))
        .await
        .expect("start org2");
    let org3 = RdoNode::start(make_cfg("org3-incident-cmd"))
        .await
        .expect("start org3");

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

    // Subscribe directly to raw transport announces on org2 and org3 BEFORE publication
    // so repeated announces for the same object are observable (discovered_objects is a Set).
    let mut org2_announces = org2.transport().recv_announces().await;
    let mut org3_announces = org3.transport().recv_announces().await;

    // Allow TCP client connections to settle on reticulumd.
    tokio::time::sleep(Duration::from_secs(1)).await;

    // 1. Initial announce through reticulumd.
    let (tanker, _owned_by) = org1
        .publish_asset(
            "Water Tanker #1",
            Some("4000L fire water tanker".into()),
            "WATER_TANKER",
            AssetStatus::Available,
            Some("1".into()),
            Some("unit".into()),
            None,
        )
        .await
        .expect("org1 publish tanker");
    let org1_head_before = org1
        .record(&tanker)
        .expect("read local tanker")
        .expect("tanker exists locally");
    let rev_before = org1_head_before.revision().id;
    println!(
        "published tanker {} rev {}",
        object_iri(&tanker),
        hex::encode(rev_before)
    );

    let t1_org2 = wait_for_announce(
        &mut org2_announces,
        &tanker,
        "org2 (initial)",
        ANNOUNCE_TIMEOUT,
    )
    .await;
    let t1_org3 = wait_for_announce(
        &mut org3_announces,
        &tanker,
        "org3 (initial)",
        ANNOUNCE_TIMEOUT,
    )
    .await;
    println!("initial announce received by org2 and org3");

    // 2. Repeated announce for the SAME object through reticulumd.
    tokio::time::sleep(Duration::from_millis(800)).await;
    org1.reannounce_all().await.expect("org1 reannounce_all");
    let t2_org2 = wait_for_announce(
        &mut org2_announces,
        &tanker,
        "org2 (repeat #1)",
        ANNOUNCE_TIMEOUT,
    )
    .await;
    let t2_org3 = wait_for_announce(
        &mut org3_announces,
        &tanker,
        "org3 (repeat #1)",
        ANNOUNCE_TIMEOUT,
    )
    .await;
    println!(
        "repeat #1 announce received by org2 (+{:?}) and org3 (+{:?})",
        t2_org2.duration_since(t1_org2),
        t2_org3.duration_since(t1_org3)
    );

    // 3. Reads through reticulumd (read_remote + fetch_remote_record + refresh_foreign_objects).
    let read_org2: OpResult = org2
        .read_remote(tanker)
        .await
        .expect("org2 read_remote through reticulumd");
    assert_eq!(
        read_org2.status,
        Status::Applied,
        "org2 read_remote failed: {read_org2:?}"
    );
    assert_eq!(
        read_org2.version,
        Some(rev_before),
        "org2 read_remote returned unexpected revision"
    );
    let read_rev_bytes = read_org2
        .value
        .as_deref()
        .expect("read_remote signed revision bytes present");
    let org2_rec = org2
        .fetch_remote_record(tanker)
        .await
        .expect("org2 fetch_remote_record through reticulumd")
        .expect("org2 fetched tanker record");
    assert_eq!(org2_rec.revision().id, rev_before);
    assert_eq!(
        org2_rec.statement().map(|s| s.twin().hash()),
        Some(org1.twin_id()),
        "OwnerStatement on org2 must name {}",
        twin_iri(&org1.twin_id())
    );
    let read_rev = org2_rec
        .object()
        .verify_revision(read_rev_bytes)
        .expect("verify read_remote revision");
    assert_eq!(read_rev.id, rev_before);
    let read_body_map = read_rev.body.as_ref().expect("read_remote body present");
    let read_body = EntityBody::from_cbor_map(read_body_map).expect("decode read_remote body");
    assert_eq!(read_body.name, "Water Tanker #1");
    assert_eq!(read_body.asset_status, Some(AssetStatus::Available));
    println!(
        "org2 read_remote + fetch_remote_record verified rev {} OwnerStatement and status AVAILABLE",
        hex::encode(rev_before)
    );

    let refresh_org3 = org3
        .refresh_foreign_objects()
        .await
        .expect("org3 refresh_foreign_objects through reticulumd");
    assert!(
        refresh_org3.fetched >= 1 && refresh_org3.failed == 0,
        "org3 refresh failed: {refresh_org3:?}"
    );
    let org3_rec = org3
        .record(&tanker)
        .expect("read org3 replica")
        .expect("org3 replica exists");
    assert_eq!(org3_rec.revision().id, rev_before);
    assert_eq!(
        org3_rec.statement().map(|s| s.twin().hash()),
        Some(org1.twin_id()),
        "OwnerStatement on org3 must name {}",
        twin_iri(&org1.twin_id())
    );
    let org3_body = EntityBody::from_cbor_map(
        org3_rec
            .revision()
            .body
            .as_ref()
            .expect("org3 replica body"),
    )
    .expect("decode org3 replica body");
    assert_eq!(org3_body.asset_status, Some(AssetStatus::Available));
    println!("org3 refresh_foreign_objects verified OwnerStatement and payload");

    // 4. Rejected edit through reticulumd.
    let forged_body = EntityBody::asset(
        "Water Tanker #1",
        Some("Unauthorized status change".into()),
        "WATER_TANKER",
        AssetStatus::Lost,
        Some("1".into()),
        Some("unit".into()),
    )
    .to_cbor_map()
    .expect("encode forged body");

    let denied = org3
        .propose_remote(tanker, rev_before, forged_body)
        .await
        .expect("org3 propose_remote answered through reticulumd");
    assert_eq!(
        denied.status,
        Status::NotAuthorized,
        "expected NOT_AUTHORIZED from org1, got {denied:?}"
    );
    println!(
        "org3 propose_remote rejected by org1 with {:?}",
        denied.status
    );

    // Owner revision and status must remain unchanged.
    let org1_head_after = org1
        .record(&tanker)
        .expect("read local tanker after denied edit")
        .expect("tanker exists locally after denied edit");
    assert_eq!(
        org1_head_after.revision().id,
        rev_before,
        "owner revision changed after unauthorized propose"
    );
    let after_body = EntityBody::from_cbor_map(
        org1_head_after
            .revision()
            .body
            .as_ref()
            .expect("owner body after denied edit"),
    )
    .expect("decode owner body after denied edit");
    assert_eq!(after_body.asset_status, Some(AssetStatus::Available));
    println!(
        "org1 head unchanged: rev {} status AVAILABLE",
        hex::encode(rev_before)
    );

    org1.stop().await;
    org2.stop().await;
    org3.stop().await;
    dump_log(&daemon.log_path);
}
