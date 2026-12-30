//! Step 8 passphrase (IFAC) proof against a real `reticulumd` backbone process.
//!
//! Starts `reticulumd` with `network_name` and `passphrase` configured on
//! `rdo-backbone`, connects:
//! - two authorized twins (`org1-forestry`, `org2-sar`) with the matching IFAC credentials,
//! - one rogue twin with NO IFAC credentials, and
//! - one rogue twin with the WRONG passphrase.
//!
//! All twins are even added to `ClosedFabricPolicy` so this test proves IFAC
//! itself enforces network admission at the Fabric transport layer:
//! 1. `org1` and `org2` exchange announces and verify reads cleanly through `reticulumd`.
//! 2. Both rogue twins receive ZERO announces for `org1`'s object.
//! 3. The passphrase never appears in `reticulumd`'s log or `RdoNodeConfig` debug output.
//!
//! Run explicitly against a built `reticulumd` binary:
//! ```sh
//! RETICULUMD_BIN=/path/to/reticulumd \
//!   cargo +1.99.1 test -p r3akt-rdo-adapter --test backbone_passphrase -- --ignored --nocapture
//! ```

use std::fmt::Write as _;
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
const ROGUE_SILENCE_WINDOW: Duration = Duration::from_secs(3);
const TEST_NETWORK_NAME: &str = "rdo-phase1-ifac-test";
const TEST_PASSPHRASE: &str = "rdo-ifac-secret-passphrase-2026";
const WRONG_PASSPHRASE: &str = "rdo-ifac-wrong-passphrase-9999";

struct ReticulumdGuard {
    child: Child,
    addr: String,
    log_path: PathBuf,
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
    for candidate in [
        manifest_dir.join("../../../LXMF-rs/target/release/reticulumd"),
        manifest_dir.join("../../../LXMF-rs/target/debug/reticulumd"),
    ] {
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

fn start_protected_reticulumd(work_dir: &Path) -> ReticulumdGuard {
    let bin = find_reticulumd();
    let port = reserve_port();
    let addr = format!("127.0.0.1:{port}");
    let config_path = work_dir.join("backbone.toml");
    let db_path = work_dir.join("reticulum.db");
    let identity_path = work_dir.join("identity");
    let rpc_sock_path = work_dir.join("rpc.sock");
    let log_path = work_dir.join("reticulumd.log");

    let template = include_str!("../config/backbone.toml");
    let mut config_text = template.replace("port = 4242", &format!("port = {port}"));
    assert!(
        config_text.contains(&format!("port = {port}")),
        "backbone.toml template must contain `port = 4242`"
    );
    writeln!(
        config_text,
        "\nnetwork_name = \"{TEST_NETWORK_NAME}\"\npassphrase = \"{TEST_PASSPHRASE}\""
    )
    .expect("append IFAC settings");
    std::fs::write(&config_path, config_text).expect("write protected backbone.toml");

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
            println!(
                "started IFAC-protected reticulumd ({}) on {addr}",
                bin.display()
            );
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
) {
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
                    return;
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

async fn count_matching_announces(
    rx: &mut broadcast::Receiver<AnnounceEvent>,
    target: &Destination,
    window: Duration,
) -> usize {
    let deadline = Instant::now() + window;
    let mut count = 0usize;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return count;
        }
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(event)) => {
                let addr = event.destination.lock().await.desc.address_hash;
                if addr.as_slice() == target {
                    count += 1;
                }
            }
            Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
            Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => return count,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a real reticulumd binary (run with -- --ignored)"]
#[allow(clippy::too_many_lines)]
async fn reticulumd_ifac_allows_matching_twins_and_blocks_rogue_twins() {
    let dir = tempfile::tempdir().expect("tempdir");
    let daemon_dir = dir.path().join("reticulumd");
    std::fs::create_dir_all(&daemon_dir).expect("create daemon dir");
    let daemon = start_protected_reticulumd(&daemon_dir);
    let hub = daemon.addr.clone();

    let make_cfg = |label: &str, net: Option<&str>, pass: Option<&str>| {
        let mut cfg = RdoNodeConfig::new(label, dir.path().join(label));
        cfg.hub_addr = Some(hub.clone());
        cfg.network_name = net.map(str::to_owned);
        cfg.network_passphrase = pass.map(str::to_owned);
        cfg.timeout = TIMEOUT;
        cfg
    };

    let org1_cfg = make_cfg(
        "org1-forestry",
        Some(TEST_NETWORK_NAME),
        Some(TEST_PASSPHRASE),
    );
    assert!(!format!("{org1_cfg:?}").contains(TEST_PASSPHRASE));

    let org1 = RdoNode::start(org1_cfg).await.expect("start org1");
    let org2 = RdoNode::start(make_cfg(
        "org2-sar",
        Some(TEST_NETWORK_NAME),
        Some(TEST_PASSPHRASE),
    ))
    .await
    .expect("start org2");
    let rogue_no_ifac = RdoNode::start(make_cfg("rogue-no-ifac", None, None))
        .await
        .expect("start rogue_no_ifac");
    let rogue_wrong_pass = RdoNode::start(make_cfg(
        "rogue-wrong-pass",
        Some(TEST_NETWORK_NAME),
        Some(WRONG_PASSPHRASE),
    ))
    .await
    .expect("start rogue_wrong_pass");

    // Allow ALL twins in policy so only IFAC on the wire separates authorized from rogue twins.
    let all_peers = [
        (org1.twin_public_identity(), org1.label()),
        (org2.twin_public_identity(), org2.label()),
        (rogue_no_ifac.twin_public_identity(), rogue_no_ifac.label()),
        (
            rogue_wrong_pass.twin_public_identity(),
            rogue_wrong_pass.label(),
        ),
    ];
    for node in [&org1, &org2, &rogue_no_ifac, &rogue_wrong_pass] {
        for (pub_id, lbl) in all_peers {
            node.allow_peer(pub_id, Some(lbl)).expect("allow peer");
        }
    }

    let mut org2_announces = org2.transport().recv_announces().await;
    let mut rogue_no_ifac_announces = rogue_no_ifac.transport().recv_announces().await;
    let mut rogue_wrong_pass_announces = rogue_wrong_pass.transport().recv_announces().await;

    tokio::time::sleep(Duration::from_secs(1)).await;

    let (tanker, _owned_by) = org1
        .publish_asset(
            "Water Tanker #1",
            Some("IFAC protected tanker".into()),
            "WATER_TANKER",
            AssetStatus::Available,
            Some("1".into()),
            Some("unit".into()),
            None,
        )
        .await
        .expect("org1 publish tanker");
    let rev = org1
        .record(&tanker)
        .expect("read local tanker")
        .expect("tanker exists")
        .revision()
        .id;

    // Authorized twin hears the initial announce AND can verify reads through protected reticulumd.
    wait_for_announce(
        &mut org2_announces,
        &tanker,
        "org2 (authorized)",
        ANNOUNCE_TIMEOUT,
    )
    .await;
    println!(
        "authorized twin org2 received announce for {} rev {}",
        object_iri(&tanker),
        hex::encode(rev)
    );

    let read_org2: OpResult = org2
        .read_remote(tanker)
        .await
        .expect("org2 read_remote through IFAC reticulumd");
    assert_eq!(
        read_org2.status,
        Status::Applied,
        "read failed: {read_org2:?}"
    );
    assert_eq!(read_org2.version, Some(rev));

    let fetched = org2
        .fetch_remote_record(tanker)
        .await
        .expect("org2 fetch_remote_record through IFAC reticulumd")
        .expect("org2 fetched tanker record");
    assert_eq!(fetched.revision().id, rev);
    assert_eq!(
        fetched.statement().map(|s| s.twin().hash()),
        Some(org1.twin_id()),
        "OwnerStatement on org2 must name {}",
        twin_iri(&org1.twin_id())
    );
    let body = EntityBody::from_cbor_map(fetched.revision().body.as_ref().expect("body"))
        .expect("decode body");
    assert_eq!(body.asset_status, Some(AssetStatus::Available));
    println!(
        "authorized twin org2 verified read + OwnerStatement rev {}",
        hex::encode(rev)
    );

    // Send one more announce so rogue twins have multiple opportunities to leak a packet.
    tokio::time::sleep(Duration::from_millis(800)).await;
    org1.reannounce_all().await.expect("org1 reannounce_all");
    wait_for_announce(
        &mut org2_announces,
        &tanker,
        "org2 (repeat)",
        ANNOUNCE_TIMEOUT,
    )
    .await;

    let (no_ifac_count, wrong_pass_count) = tokio::join!(
        count_matching_announces(&mut rogue_no_ifac_announces, &tanker, ROGUE_SILENCE_WINDOW),
        count_matching_announces(
            &mut rogue_wrong_pass_announces,
            &tanker,
            ROGUE_SILENCE_WINDOW
        ),
    );
    assert_eq!(
        no_ifac_count, 0,
        "rogue twin WITHOUT IFAC credentials must receive 0 announces, got {no_ifac_count}"
    );
    assert_eq!(
        wrong_pass_count, 0,
        "rogue twin WITH WRONG passphrase must receive 0 announces, got {wrong_pass_count}"
    );
    println!(
        "rogue twins blocked: no_ifac_announces={no_ifac_count} wrong_pass_announces={wrong_pass_count}"
    );

    org1.stop().await;
    org2.stop().await;
    rogue_no_ifac.stop().await;
    rogue_wrong_pass.stop().await;

    let daemon_log = std::fs::read_to_string(&daemon.log_path).unwrap_or_default();
    assert!(
        !daemon_log.contains(TEST_PASSPHRASE),
        "reticulumd log must never contain the IFAC passphrase"
    );
    assert!(
        !daemon_log.contains(WRONG_PASSPHRASE),
        "reticulumd log must never contain any client passphrase"
    );
}
