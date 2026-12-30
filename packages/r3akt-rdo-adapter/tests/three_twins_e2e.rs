//! Step 7 automated end-to-end test: four real OS processes (`reticulumd` +
//! three `r3akt-rdo-sidecar` binaries) driven by the three independent twin
//! Python scripts.
//!
//! Phase 1 runs the full scenario with periodic refresh OFF
//! (`refresh_interval_secs = 0`, `fetch_on_announce = true`) to prove that
//! announces deliver every change, verifies both fixed event orderings, and
//! prints the before-and-after revision digests from all three `changelog.jsonl`
//! files.
//!
//! Phase 2 restarts the three twins with periodic refresh ON
//! (`refresh_interval_secs = 2`, same data folders and identities), stops
//! Incident Command during Forestry changes to prove offline catch-up, and
//! restarts `reticulumd` on the same port while the twins keep running to prove
//! backbone-restart recovery.
//!
//! Run explicitly against a built `reticulumd` binary:
//! ```sh
//! RETICULUMD_BIN=/path/to/reticulumd \
//!   cargo +1.99.1 test -p r3akt-rdo-adapter --test three_twins_e2e -- --ignored --nocapture
//! ```

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use r3akt_rdo_adapter::{
    CHANGELOG_FILE, ChangeEvent, ChangeLog, ChangeLogEntry, MultiTwinSnapshot, ObjectSnapshot,
    TYPE_ASSET, TYPE_ASSIGNED_ASSET, TYPE_MISSION,
};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(20);
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(90);
const RECOVERY_TIMEOUT: Duration = Duration::from_secs(60);
const SCENARIO_INTERVAL_SECS: &str = "4";
const SCRIPT_STEP_TIMEOUT_SECS: &str = "60";

const FORESTRY_LABEL: &str = "Forestry Department";
const SAR_LABEL: &str = "Search & Rescue";
const IC_LABEL: &str = "Incident Command";

const TANKER_NAME: &str = "Water Tanker #1";
const DRONE_NAME: &str = "Thermal Drone";
const MISSION_NAME: &str = "Fire in the Woods";
const BOAT_NAME: &str = "Rescue Boat";
const ENGINE_NAME: &str = "Brush Engine #2";

/// RAII guard that terminates and reaps a spawned subprocess on drop.
struct ProcessGuard {
    label: String,
    child: Child,
    log_path: Option<PathBuf>,
    dumped: bool,
}

impl ProcessGuard {
    fn new(label: impl Into<String>, child: Child, log_path: Option<PathBuf>) -> Self {
        Self {
            label: label.into(),
            child,
            log_path,
            dumped: false,
        }
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn try_wait(&mut self) -> Option<std::process::ExitStatus> {
        self.child.try_wait().ok().flatten()
    }

    fn log_tail(&self, max_lines: usize) -> String {
        let Some(path) = &self.log_path else {
            return String::from("(no log file)");
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return format!("(failed to read {})", path.display());
        };
        let lines: Vec<&str> = text.lines().collect();
        let start = lines.len().saturating_sub(max_lines);
        lines[start..].join("\n")
    }

    fn dump_log_once(&mut self) {
        if self.dumped {
            return;
        }
        self.dumped = true;
        if let Some(path) = &self.log_path {
            eprintln!(
                "--- {} log ({}) ---\n{}",
                self.label,
                path.display(),
                self.log_tail(40)
            );
        }
    }
}

impl Drop for ProcessGuard {
    fn drop(&mut self) {
        self.stop();
        if std::thread::panicking() {
            self.dump_log_once();
        }
    }
}

struct TwinSpec {
    slug: &'static str,
    label: &'static str,
    script: &'static str,
    data_dir: PathBuf,
    config_path: PathBuf,
    log_path: PathBuf,
    listen: String,
    public_key: String,
}

impl TwinSpec {
    fn base_url(&self) -> String {
        format!("http://{}", self.listen)
    }

    fn changelog_path(&self) -> PathBuf {
        self.data_dir.join(CHANGELOG_FILE)
    }

    fn identity_iri(&self) -> String {
        let (_, json) = http_get_json(&self.base_url(), "/v1/rdo/identity", self.label, "identity");
        json["twin_id"]
            .as_str()
            .unwrap_or_else(|| panic!("[{}] missing twin_id in identity: {json}", self.label))
            .to_owned()
    }

    fn snapshot(&self) -> MultiTwinSnapshot {
        let (status, json) =
            http_get_json(&self.base_url(), "/v1/rdo/snapshot", self.label, "snapshot");
        assert_eq!(
            status, 200,
            "[{}] GET /v1/rdo/snapshot returned HTTP {status}: {json}",
            self.label
        );
        serde_json::from_value(json)
            .unwrap_or_else(|err| panic!("[{}] invalid snapshot JSON: {err}", self.label))
    }

    fn changelog(&self) -> Vec<ChangeLogEntry> {
        let path = self.changelog_path();
        ChangeLog::read_all(&path).unwrap_or_else(|err| {
            panic!("[{}] failed to read {}: {err}", self.label, path.display())
        })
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
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .expect("reserve free TCP port")
        .local_addr()
        .expect("local addr")
        .port()
}

fn start_reticulumd(daemon_dir: &Path, port: u16) -> ProcessGuard {
    std::fs::create_dir_all(daemon_dir).expect("create daemon dir");
    let bin = find_reticulumd();
    let addr = format!("127.0.0.1:{port}");
    let config_path = daemon_dir.join("backbone.toml");
    let db_path = daemon_dir.join("reticulum.db");
    let identity_path = daemon_dir.join("identity");
    let rpc_sock_path = daemon_dir.join("rpc.sock");
    let log_path = daemon_dir.join("reticulumd.log");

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

    let mut guard = ProcessGuard::new("reticulumd", child, Some(log_path));
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    loop {
        if let Some(status) = guard.try_wait() {
            panic!(
                "reticulumd exited early with {status}\n--- log ---\n{}",
                guard.log_tail(40)
            );
        }
        if TcpStream::connect(&addr).is_ok() {
            println!("started reticulumd ({}) on {addr}", bin.display());
            return guard;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for reticulumd TCP listener on {addr}\n--- log ---\n{}",
            guard.log_tail(40)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn write_twin_config(
    twin: &TwinSpec,
    backbone: &str,
    refresh_secs: u64,
    peers: &[serde_json::Value],
) {
    let cfg = serde_json::json!({
        "name": twin.label,
        "data_dir": twin.data_dir,
        "listen": twin.listen,
        "backbone": backbone,
        "refresh_interval_secs": refresh_secs,
        "fetch_on_announce": true,
        "peers": peers,
    });
    let json = serde_json::to_string_pretty(&cfg).expect("serialize twin config");
    std::fs::write(&twin.config_path, format!("{json}\n")).expect("write twin config");
}

fn init_twin_specs(root: &Path, backbone: &str, refresh_secs: u64) -> Vec<TwinSpec> {
    let sidecar_bin = env!("CARGO_BIN_EXE_r3akt-rdo-sidecar");
    let defs = [
        ("forestry", FORESTRY_LABEL, "twin_forestry.py"),
        ("sar", SAR_LABEL, "twin_sar.py"),
        ("incident-command", IC_LABEL, "twin_incident_command.py"),
    ];
    let mut twins: Vec<TwinSpec> = defs
        .into_iter()
        .map(|(slug, label, script)| {
            let data_dir = root.join(slug);
            std::fs::create_dir_all(&data_dir).expect("create twin data dir");
            TwinSpec {
                slug,
                label,
                script,
                config_path: root.join(format!("{slug}.json")),
                log_path: root.join(format!("{slug}.log")),
                data_dir,
                listen: format!("127.0.0.1:{}", reserve_port()),
                public_key: String::new(),
            }
        })
        .collect();

    for twin in &mut twins {
        write_twin_config(twin, backbone, refresh_secs, &[]);
        let output = Command::new(sidecar_bin)
            .arg("--config")
            .arg(&twin.config_path)
            .arg("--show-public-key")
            .output()
            .unwrap_or_else(|err| {
                panic!("failed to run --show-public-key for {}: {err}", twin.label)
            });
        assert!(
            output.status.success(),
            "[{}] --show-public-key failed: {}",
            twin.label,
            String::from_utf8_lossy(&output.stderr)
        );
        let pub_key = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        assert_eq!(
            pub_key.len(),
            128,
            "[{}] unexpected public key length",
            twin.label
        );
        twin.public_key = pub_key;
    }

    rewrite_peer_configs(&twins, backbone, refresh_secs);
    twins
}

fn rewrite_peer_configs(twins: &[TwinSpec], backbone: &str, refresh_secs: u64) {
    for twin in twins {
        let peers: Vec<serde_json::Value> = twins
            .iter()
            .filter(|other| other.slug != twin.slug)
            .map(|other| {
                serde_json::json!({
                    "name": other.label,
                    "public_key": other.public_key,
                })
            })
            .collect();
        write_twin_config(twin, backbone, refresh_secs, &peers);
    }
}

fn start_sidecar(twin: &TwinSpec) -> ProcessGuard {
    let sidecar_bin = env!("CARGO_BIN_EXE_r3akt-rdo-sidecar");
    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&twin.log_path)
        .unwrap_or_else(|err| {
            panic!(
                "[{}] open log {}: {err}",
                twin.label,
                twin.log_path.display()
            )
        });
    let log_err = log_file.try_clone().expect("clone sidecar log handle");

    let child = Command::new(sidecar_bin)
        .arg("--config")
        .arg(&twin.config_path)
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err))
        .spawn()
        .unwrap_or_else(|err| panic!("[{}] failed to spawn sidecar: {err}", twin.label));

    let mut guard = ProcessGuard::new(twin.label, child, Some(twin.log_path.clone()));
    wait_for_healthz(twin, &mut guard);
    guard
}

fn wait_for_healthz(twin: &TwinSpec, guard: &mut ProcessGuard) {
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    loop {
        if let Some(status) = guard.try_wait() {
            panic!(
                "[{}] sidecar exited early with {status}\n--- log ---\n{}",
                twin.label,
                guard.log_tail(40)
            );
        }
        if let Ok((200, _)) = try_http_request(&twin.base_url(), "GET", "/healthz", None) {
            println!("started sidecar '{}' at {}", twin.label, twin.base_url());
            return;
        }
        assert!(
            Instant::now() < deadline,
            "[{}] timed out waiting for /healthz during step 'startup'\n--- log ---\n{}",
            twin.label,
            guard.log_tail(40)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn try_http_request(
    base_url: &str,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> std::io::Result<(u16, String)> {
    let addr = base_url.strip_prefix("http://").unwrap_or(base_url);
    let mut stream = TcpStream::connect(addr)?;
    stream.set_read_timeout(Some(HTTP_TIMEOUT))?;
    stream.set_write_timeout(Some(HTTP_TIMEOUT))?;

    let req = if let Some(payload) = body {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        )
    } else {
        format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")
    };
    stream.write_all(req.as_bytes())?;

    let mut raw = String::new();
    stream.read_to_string(&mut raw)?;
    let (head, resp_body) = raw.split_once("\r\n\r\n").ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "malformed HTTP response")
    })?;
    let status_code = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "missing HTTP status code")
        })?;
    Ok((status_code, resp_body.to_owned()))
}

fn http_get_json(base_url: &str, path: &str, twin: &str, step: &str) -> (u16, serde_json::Value) {
    let (status, body) = try_http_request(base_url, "GET", path, None)
        .unwrap_or_else(|err| panic!("[{twin}] GET {path} failed during '{step}': {err}"));
    let json = serde_json::from_str(&body)
        .unwrap_or_else(|err| panic!("[{twin}] invalid JSON from GET {path}: {err} (body={body})"));
    (status, json)
}

fn http_post_json(
    base_url: &str,
    path: &str,
    payload: &serde_json::Value,
    twin: &str,
    step: &str,
) -> (u16, serde_json::Value) {
    let encoded = serde_json::to_string(payload).expect("encode JSON payload");
    let (status, body) = try_http_request(base_url, "POST", path, Some(&encoded))
        .unwrap_or_else(|err| panic!("[{twin}] POST {path} failed during '{step}': {err}"));
    let json = serde_json::from_str(&body).unwrap_or_else(|err| {
        panic!("[{twin}] invalid JSON from POST {path}: {err} (body={body})")
    });
    (status, json)
}

fn spawn_twin_script(twin: &TwinSpec, log_dir: &Path) -> ProcessGuard {
    let script_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scripts")
        .join(twin.script);
    let log_path = log_dir.join(format!("{}-script.log", twin.slug));
    let log_file = std::fs::File::create(&log_path).expect("create script log");
    let log_err = log_file.try_clone().expect("clone script log handle");

    let child = Command::new("python3")
        .arg(&script_path)
        .arg("--api")
        .arg(twin.base_url())
        .arg("--interval")
        .arg(SCENARIO_INTERVAL_SECS)
        .arg("--timeout")
        .arg(SCRIPT_STEP_TIMEOUT_SECS)
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err))
        .spawn()
        .unwrap_or_else(|err| {
            panic!(
                "[{}] failed to spawn {}: {err}",
                twin.label,
                script_path.display()
            )
        });
    ProcessGuard::new(format!("{}-script", twin.slug), child, Some(log_path))
}

fn wait_for_scripts(scripts: &mut [ProcessGuard], timeout: Duration) {
    let deadline = Instant::now() + timeout;
    let mut done = vec![false; scripts.len()];
    while done.iter().any(|&flag| !flag) {
        for (idx, guard) in scripts.iter_mut().enumerate() {
            if done[idx] {
                continue;
            }
            if let Some(status) = guard.try_wait() {
                done[idx] = true;
                let log = guard.log_tail(80);
                println!("=== {} output ===\n{log}", guard.label);
                assert!(
                    status.success(),
                    "script '{}' exited with {status}\n--- log ---\n{log}",
                    guard.label
                );
            }
        }
        if done.iter().any(|&flag| !flag) {
            assert!(
                Instant::now() < deadline,
                "timed out after {timeout:?} waiting for twin scripts to finish"
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

fn all_objects(snapshot: &MultiTwinSnapshot) -> Vec<&ObjectSnapshot> {
    let mut out: Vec<&ObjectSnapshot> = snapshot.local_twin.objects.iter().collect();
    for foreign in &snapshot.foreign_twins {
        out.extend(foreign.objects.iter());
    }
    out
}

fn find_object_by_label<'a>(
    snapshot: &'a MultiTwinSnapshot,
    label: &str,
    type_iri: &str,
) -> Option<&'a ObjectSnapshot> {
    all_objects(snapshot)
        .into_iter()
        .find(|obj| obj.label == label && obj.type_iri == type_iri)
}

fn print_revision_log(heading: &str, twins: &[TwinSpec], object_filter: Option<&str>) {
    println!("\n=== {heading} ===");
    for twin in twins {
        println!(
            "--- {} ({}) ---",
            twin.label,
            twin.changelog_path().display()
        );
        for entry in twin.changelog() {
            if entry.event == ChangeEvent::AnnounceHeard {
                continue;
            }
            if let Some(filter_iri) = object_filter
                && entry.object != filter_iri
            {
                continue;
            }
            let old_r = entry.old_revision.as_deref().unwrap_or("-");
            let new_r = entry.new_revision.as_deref().unwrap_or("-");
            let detail = entry.detail.as_deref().unwrap_or("");
            println!(
                "  {}  {:?}  obj={}  {} -> {}  {}",
                entry.time, entry.event, entry.object, old_r, new_r, detail
            );
        }
    }
}

fn find_entry_idx(
    entries: &[ChangeLogEntry],
    event: ChangeEvent,
    object: &str,
    old_rev: Option<&str>,
    new_rev: Option<&str>,
) -> Option<usize> {
    entries.iter().position(|e| {
        e.event == event
            && e.object == object
            && e.old_revision.as_deref() == old_rev
            && e.new_revision.as_deref() == new_rev
    })
}

fn find_create_rev<'a>(
    log: &'a [ChangeLogEntry],
    owner_label: &str,
    object_name: &str,
    object_iri: &str,
) -> &'a str {
    log.iter()
        .find(|e| {
            e.event == ChangeEvent::ChangeMade && e.object == object_iri && e.old_revision.is_none()
        })
        .and_then(|e| e.new_revision.as_deref())
        .unwrap_or_else(|| {
            panic!("[{owner_label}] missing create entry for '{object_name}' ({object_iri})")
        })
}

fn find_successor_rev<'a>(
    log: &'a [ChangeLogEntry],
    owner_label: &str,
    object_name: &str,
    object_iri: &str,
    prev_rev: &str,
    detail_substr: &str,
) -> &'a str {
    log.iter()
        .find(|e| {
            e.event == ChangeEvent::ChangeMade
                && e.object == object_iri
                && e.old_revision.as_deref() == Some(prev_rev)
                && e.detail
                    .as_deref()
                    .is_some_and(|d| d.contains(detail_substr))
        })
        .and_then(|e| e.new_revision.as_deref())
        .unwrap_or_else(|| {
            panic!(
                "[{owner_label}] missing '{detail_substr}' entry for '{object_name}' ({object_iri})"
            )
        })
}

fn assert_tanker_lifecycle_and_order(
    forestry_log: &[ChangeLogEntry],
    sar_log: &[ChangeLogEntry],
    ic_log: &[ChangeLogEntry],
    tanker_iri: &str,
) {
    let r0 = find_create_rev(forestry_log, FORESTRY_LABEL, TANKER_NAME, tanker_iri);
    let r1 = find_successor_rev(
        forestry_log,
        FORESTRY_LABEL,
        TANKER_NAME,
        tanker_iri,
        r0,
        "MAINTENANCE",
    );
    let r2 = find_successor_rev(
        forestry_log,
        FORESTRY_LABEL,
        TANKER_NAME,
        tanker_iri,
        r1,
        "withdraw",
    );

    let reject_idx = find_entry_idx(
        forestry_log,
        ChangeEvent::RequestRejected,
        tanker_iri,
        Some(r0),
        None,
    )
    .unwrap_or_else(|| {
        panic!("[{FORESTRY_LABEL}] missing request_rejected for '{TANKER_NAME}' at rev {r0}")
    });
    let maint_idx = find_entry_idx(
        forestry_log,
        ChangeEvent::ChangeMade,
        tanker_iri,
        Some(r0),
        Some(r1),
    )
    .unwrap_or_else(|| {
        panic!("[{FORESTRY_LABEL}] missing MAINTENANCE change_made {r0}->{r1} for '{TANKER_NAME}'")
    });
    assert!(
        reject_idx < maint_idx,
        "[{FORESTRY_LABEL}] order violation on '{TANKER_NAME}': LOST rejection (idx={reject_idx}) must precede MAINTENANCE (idx={maint_idx})"
    );
    assert!(
        find_entry_idx(
            ic_log,
            ChangeEvent::RequestRejected,
            tanker_iri,
            Some(r0),
            None
        )
        .is_some(),
        "[{IC_LABEL}] missing request_rejected for '{TANKER_NAME}' at rev {r0}"
    );

    for (label, log) in [(SAR_LABEL, sar_log), (IC_LABEL, ic_log)] {
        assert!(
            log.iter()
                .any(|e| e.event == ChangeEvent::AnnounceHeard && e.object == tanker_iri),
            "[{label}] never logged announce_heard for '{TANKER_NAME}' ({tanker_iri})"
        );
        let obs_maint = find_entry_idx(
            log,
            ChangeEvent::RevisionVerified,
            tanker_iri,
            Some(r0),
            Some(r1),
        )
        .unwrap_or_else(|| {
            panic!("[{label}] missing revision_verified MAINTENANCE {r0}->{r1} for '{TANKER_NAME}'")
        });
        let obs_withdraw = find_entry_idx(
            log,
            ChangeEvent::RevisionVerified,
            tanker_iri,
            Some(r1),
            Some(r2),
        )
        .unwrap_or_else(|| {
            panic!("[{label}] missing revision_verified withdraw {r1}->{r2} for '{TANKER_NAME}'")
        });
        assert!(
            obs_maint < obs_withdraw,
            "[{label}] order violation on '{TANKER_NAME}': MAINTENANCE (idx={obs_maint}) must be verified before withdrawal (idx={obs_withdraw})"
        );
    }
    println!("verified '{TANKER_NAME}' lifecycle & fixed ordering: {r0} -> {r1} -> {r2}");
}

fn assert_boat_lifecycle(
    sar_log: &[ChangeLogEntry],
    forestry_log: &[ChangeLogEntry],
    ic_log: &[ChangeLogEntry],
    boat_iri: &str,
) {
    let b0 = find_create_rev(sar_log, SAR_LABEL, BOAT_NAME, boat_iri);
    let b1 = find_successor_rev(sar_log, SAR_LABEL, BOAT_NAME, boat_iri, b0, "IN_USE");
    let b2 = find_successor_rev(sar_log, SAR_LABEL, BOAT_NAME, boat_iri, b1, "withdraw");

    for (label, log) in [(FORESTRY_LABEL, forestry_log), (IC_LABEL, ic_log)] {
        assert!(
            log.iter()
                .any(|e| e.event == ChangeEvent::AnnounceHeard && e.object == boat_iri),
            "[{label}] never logged announce_heard for '{BOAT_NAME}' ({boat_iri})"
        );
        assert!(
            find_entry_idx(
                log,
                ChangeEvent::RevisionVerified,
                boat_iri,
                Some(b0),
                Some(b1)
            )
            .is_some(),
            "[{label}] missing revision_verified IN_USE {b0}->{b1} for '{BOAT_NAME}'"
        );
        assert!(
            find_entry_idx(
                log,
                ChangeEvent::RevisionVerified,
                boat_iri,
                Some(b1),
                Some(b2)
            )
            .is_some(),
            "[{label}] missing revision_verified withdraw {b1}->{b2} for '{BOAT_NAME}'"
        );
    }
    println!("verified '{BOAT_NAME}' lifecycle via announces: {b0} -> {b1} -> {b2}");
}

fn assert_relationship_owner(
    snap: &MultiTwinSnapshot,
    twin_label: &str,
    asset_name: &str,
    source_iri: &str,
    mission_iri: &str,
    require_active: bool,
    expected_owner: &str,
) {
    let rel = snap
        .relationships
        .iter()
        .find(|r| {
            (!require_active || !r.withdrawn)
                && r.type_iri == TYPE_ASSIGNED_ASSET
                && r.source == source_iri
                && r.destination == mission_iri
        })
        .unwrap_or_else(|| panic!("[{twin_label}] missing AssignedAsset link for '{asset_name}'"));
    assert_eq!(
        rel.owner_twin.as_deref(),
        Some(expected_owner),
        "[{twin_label}] '{asset_name}' assignment owner mismatch"
    );
}

fn verify_phase1_snapshots(
    twins: &[TwinSpec],
    sar_twin_id: &str,
    ic_twin_id: &str,
) -> (String, String) {
    let mut tanker_iri = String::new();
    let mut boat_iri = String::new();

    for twin in twins {
        let snap = twin.snapshot();
        let tanker = find_object_by_label(&snap, TANKER_NAME, TYPE_ASSET).unwrap_or_else(|| {
            panic!("[{}] missing '{TANKER_NAME}' in final snapshot", twin.label)
        });
        let boat = find_object_by_label(&snap, BOAT_NAME, TYPE_ASSET)
            .unwrap_or_else(|| panic!("[{}] missing '{BOAT_NAME}' in final snapshot", twin.label));
        let drone = find_object_by_label(&snap, DRONE_NAME, TYPE_ASSET)
            .unwrap_or_else(|| panic!("[{}] missing '{DRONE_NAME}' in final snapshot", twin.label));
        let mission =
            find_object_by_label(&snap, MISSION_NAME, TYPE_MISSION).unwrap_or_else(|| {
                panic!(
                    "[{}] missing '{MISSION_NAME}' in final snapshot",
                    twin.label
                )
            });

        assert!(
            tanker.withdrawn,
            "[{}] '{TANKER_NAME}' must be withdrawn",
            twin.label
        );
        assert!(
            boat.withdrawn,
            "[{}] '{BOAT_NAME}' must be withdrawn",
            twin.label
        );
        assert!(
            !drone.withdrawn,
            "[{}] '{DRONE_NAME}' must not be withdrawn",
            twin.label
        );
        assert_eq!(
            drone
                .properties
                .get("asset_status")
                .and_then(serde_json::Value::as_str),
            Some("AVAILABLE"),
            "[{}] '{DRONE_NAME}' must remain AVAILABLE",
            twin.label
        );
        assert!(
            !mission.withdrawn,
            "[{}] '{MISSION_NAME}' must not be withdrawn",
            twin.label
        );
        assert_eq!(
            mission
                .properties
                .get("mission_status")
                .and_then(serde_json::Value::as_str),
            Some("ACTIVE"),
            "[{}] '{MISSION_NAME}' must remain ACTIVE",
            twin.label
        );

        assert_relationship_owner(
            &snap,
            twin.label,
            DRONE_NAME,
            &drone.iri,
            &mission.iri,
            true,
            ic_twin_id,
        );
        assert_relationship_owner(
            &snap,
            twin.label,
            BOAT_NAME,
            &boat.iri,
            &mission.iri,
            false,
            sar_twin_id,
        );

        tanker_iri.clone_from(&tanker.iri);
        boat_iri.clone_from(&boat.iri);
    }

    (tanker_iri, boat_iri)
}

fn wait_for_asset_status(twin: &TwinSpec, label: &str, expected_status: &str, step: &str) {
    let deadline = Instant::now() + RECOVERY_TIMEOUT;
    loop {
        if let Ok((200, raw)) = try_http_request(&twin.base_url(), "GET", "/v1/rdo/snapshot", None)
            && let Ok(snap) = serde_json::from_str::<MultiTwinSnapshot>(&raw)
            && let Some(obj) = find_object_by_label(&snap, label, TYPE_ASSET)
            && !obj.withdrawn
            && obj
                .properties
                .get("asset_status")
                .and_then(serde_json::Value::as_str)
                == Some(expected_status)
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "[{}] timed out after {RECOVERY_TIMEOUT:?} waiting for object '{label}' status '{expected_status}' during step '{step}'",
            twin.label
        );
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn wait_for_revision_verified(twin: &TwinSpec, object_iri: &str, target_rev: &str, step: &str) {
    let deadline = Instant::now() + RECOVERY_TIMEOUT;
    loop {
        if twin.changelog().iter().any(|e| {
            e.event == ChangeEvent::RevisionVerified
                && e.object == object_iri
                && e.new_revision.as_deref() == Some(target_rev)
        }) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "[{}] timed out after {RECOVERY_TIMEOUT:?} waiting for revision_verified of '{object_iri}' rev '{target_rev}' during step '{step}'",
            twin.label
        );
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn update_engine_status(twin: &TwinSpec, engine_iri: &str, new_status: &str, step: &str) -> String {
    let (status, resp) = http_post_json(
        &twin.base_url(),
        "/v1/rdo/objects/update",
        &serde_json::json!({
            "iri": engine_iri,
            "properties": { "asset_status": new_status }
        }),
        twin.label,
        step,
    );
    assert_eq!(
        status, 200,
        "[{}] update {ENGINE_NAME} to {new_status} failed: {resp}",
        twin.label
    );
    resp["version"].as_str().expect("engine version").to_owned()
}

fn run_phase2_recovery(
    root: &Path,
    backbone_port: u16,
    backbone_addr: &str,
    mut daemon: ProcessGuard,
    twins: &[TwinSpec],
) {
    rewrite_peer_configs(twins, backbone_addr, 2);
    let mut sidecars: Vec<ProcessGuard> = twins.iter().map(start_sidecar).collect();

    // Create Brush Engine #2 while all three twins are online so Incident Command
    // has discovered its object destination before going offline (RDO has no catalog).
    let (status, created_engine) = http_post_json(
        &twins[0].base_url(),
        "/v1/rdo/objects",
        &serde_json::json!({
            "type_iri": TYPE_ASSET,
            "name": ENGINE_NAME,
            "asset_type": "engine",
            "asset_status": "AVAILABLE"
        }),
        FORESTRY_LABEL,
        "phase2_create_brush_engine",
    );
    assert_eq!(
        status, 201,
        "[{FORESTRY_LABEL}] create {ENGINE_NAME} failed: {created_engine}"
    );
    let engine_iri = created_engine["iri"]
        .as_str()
        .expect("engine iri")
        .to_owned();
    for twin in &twins[1..] {
        wait_for_asset_status(
            twin,
            ENGINE_NAME,
            "AVAILABLE",
            "phase2_initial_brush_engine_discovery",
        );
    }

    // 2a. Stop Incident Command while Forestry updates Brush Engine #2 to MAINTENANCE.
    sidecars[2].stop();
    let rev_maint = update_engine_status(
        &twins[0],
        &engine_iri,
        "MAINTENANCE",
        "phase2_update_brush_engine_maintenance",
    );
    wait_for_asset_status(
        &twins[1],
        ENGINE_NAME,
        "MAINTENANCE",
        "phase2a_sar_sees_maintenance",
    );

    // Restart Incident Command and verify automatic catch-up without manual refresh.
    sidecars[2] = start_sidecar(&twins[2]);
    wait_for_asset_status(&twins[2], ENGINE_NAME, "MAINTENANCE", "phase2a_ic_catchup");
    wait_for_revision_verified(&twins[2], &engine_iri, &rev_maint, "phase2a_ic_catchup_log");
    println!(
        "verified offline twin catch-up: [{IC_LABEL}] caught up to '{ENGINE_NAME}' MAINTENANCE rev {rev_maint}"
    );

    // 2b. Restart reticulumd on the SAME TCP port while all three twins stay running.
    daemon.stop();
    drop(daemon);
    let _daemon2 = start_reticulumd(&root.join("reticulumd-2"), backbone_port);
    std::thread::sleep(Duration::from_secs(2));

    let rev_in_use = update_engine_status(
        &twins[0],
        &engine_iri,
        "IN_USE",
        "phase2b_update_brush_engine_in_use",
    );
    for twin in &twins[1..] {
        wait_for_asset_status(
            twin,
            ENGINE_NAME,
            "IN_USE",
            "phase2b_backbone_restart_recovery",
        );
        wait_for_revision_verified(
            twin,
            &engine_iri,
            &rev_in_use,
            "phase2b_backbone_restart_log",
        );
    }
    println!(
        "verified backbone restart recovery: '{ENGINE_NAME}' IN_USE rev {rev_in_use} verified on SAR & IC"
    );

    print_revision_log(
        "Phase 2 revision trace (refresh_interval_secs=2, Brush Engine #2)",
        twins,
        Some(&engine_iri),
    );
    for guard in &mut sidecars {
        guard.stop();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a real reticulumd binary and python3 (run with -- --ignored)"]
async fn three_twins_scenario_and_recovery() {
    let dir = tempfile::tempdir().expect("tempdir");
    let backbone_port = reserve_port();
    let backbone_addr = format!("127.0.0.1:{backbone_port}");
    let daemon = start_reticulumd(&dir.path().join("reticulumd-1"), backbone_port);

    // Phase 1: periodic refresh OFF (announces only).
    let twins = init_twin_specs(dir.path(), &backbone_addr, 0);
    let mut sidecars: Vec<ProcessGuard> = twins.iter().map(start_sidecar).collect();
    let sar_twin_id = twins[1].identity_iri();
    let ic_twin_id = twins[2].identity_iri();

    let mut scripts: Vec<ProcessGuard> = twins
        .iter()
        .map(|twin| spawn_twin_script(twin, dir.path()))
        .collect();
    wait_for_scripts(&mut scripts, SCRIPT_TIMEOUT);

    let (tanker_iri, boat_iri) = verify_phase1_snapshots(&twins, &sar_twin_id, &ic_twin_id);
    let forestry_log = twins[0].changelog();
    let sar_log = twins[1].changelog();
    let ic_log = twins[2].changelog();

    print_revision_log(
        "Phase 1 revision trace (refresh_interval_secs=0)",
        &twins,
        None,
    );
    assert_tanker_lifecycle_and_order(&forestry_log, &sar_log, &ic_log, &tanker_iri);
    assert_boat_lifecycle(&sar_log, &forestry_log, &ic_log, &boat_iri);

    // Phase 2: restart twins with periodic refresh ON (same data folders and identities).
    for guard in &mut sidecars {
        guard.stop();
    }
    drop(sidecars);
    run_phase2_recovery(dir.path(), backbone_port, &backbone_addr, daemon, &twins);
}
