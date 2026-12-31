//! Standalone 100k-object "Fire in the Woods" lazy-mode stress test.
//!
//! Runs in two separate OS processes so cold startup time and RSS are measured cleanly:
//! 1. `--mode seed --dir <path> [--objects N] [--lookups K]`
//!    Bulk-seeds `N/2` valid R3AKT `Asset` objects on Org 1 and `N/2` on Org 2 into `SQLite`
//!    (`rdo.db` schema v4 with `revision_id` populated, plus `keys.db` matching `KeyStore`),
//!    and writes `<dir>/manifest.json`.
//! 2. `--mode run --dir <path> [--active-cap C] [--lookups K] [--out report.json]`
//!    Boots a loopback Fabric relay and all 3 real `RdoNode`s in lazy mode with zero eager
//!    pre-registration, measures cold startup + RSS + per-node residency bounds, and runs the
//!    full 3-organization Fire in the Woods scenario.

use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use r3akt_rdo_adapter::{
    AssetStatus, EntityBody, KeyStore, RdoNode, RdoNodeConfig, TYPE_ASSET, object_iri,
};
use rand_core::OsRng;
use rdo_core::rns::system_clock;
use rdo_core::{
    Destination, ObjectIdentity, Owner, OwnerStatement, Revision, SigningIdentity, SqliteStore,
    Status,
};
use rns_transport::identity::PrivateIdentity;
use rns_transport::iface::InterfaceSharedConfig;
use rns_transport::iface::tcp_server::TcpServer;
use rns_transport::transport::{Transport, TransportConfig};
use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};

const DEFAULT_OBJECTS: usize = 100_000;
const DEFAULT_ACTIVE_CAP: usize = 1024;
const DEFAULT_LOOKUPS: usize = 100;
const DEFAULT_HISTORY_WINDOW: usize = 2;
const SEED_CHUNK_SIZE: usize = 5_000;
const MIN_MANIFEST_SAMPLES: usize = 2_048;
const TIMEOUT: Duration = Duration::from_secs(20);

type DynError = Box<dyn std::error::Error + Send + Sync>;
type Res<T> = std::result::Result<T, DynError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Seed,
    Run,
}

#[derive(Debug)]
struct Args {
    mode: Mode,
    dir: PathBuf,
    objects: usize,
    active_cap: usize,
    lookups: usize,
    out: Option<PathBuf>,
}

fn parse_args() -> Res<Args> {
    let mut mode: Option<Mode> = None;
    let mut dir: Option<PathBuf> = None;
    let mut objects = DEFAULT_OBJECTS;
    let mut active_cap = DEFAULT_ACTIVE_CAP;
    let mut lookups = DEFAULT_LOOKUPS;
    let mut out: Option<PathBuf> = None;

    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--mode" => {
                let raw = iter.next().ok_or("missing value for --mode")?;
                mode = Some(match raw.as_str() {
                    "seed" => Mode::Seed,
                    "run" => Mode::Run,
                    other => {
                        return Err(format!("invalid --mode '{other}', expected seed|run").into());
                    }
                });
            }
            "--dir" => dir = Some(PathBuf::from(iter.next().ok_or("missing value for --dir")?)),
            "--objects" => {
                objects = iter.next().ok_or("missing value for --objects")?.parse()?;
            }
            "--active-cap" => {
                active_cap = iter
                    .next()
                    .ok_or("missing value for --active-cap")?
                    .parse()?;
            }
            "--lookups" => {
                lookups = iter.next().ok_or("missing value for --lookups")?.parse()?;
            }
            "--out" => out = Some(PathBuf::from(iter.next().ok_or("missing value for --out")?)),
            "--help" | "-h" => {
                print_usage();
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument: {other}").into()),
        }
    }

    let mode = mode.ok_or("missing required --mode seed|run")?;
    let dir = dir.ok_or("missing required --dir <path>")?;
    if objects < 2 {
        return Err("--objects must be at least 2".into());
    }
    if active_cap == 0 {
        return Err("--active-cap must be at least 1".into());
    }
    if lookups == 0 {
        return Err("--lookups must be at least 1".into());
    }

    Ok(Args {
        mode,
        dir,
        objects,
        active_cap,
        lookups,
        out,
    })
}

fn print_usage() {
    eprintln!(
        "Usage: fire_in_the_woods_100k --mode <seed|run> --dir <path> \
         [--objects 100000] [--active-cap 1024] [--lookups 100] [--out report.json]"
    );
}

#[derive(Debug, Serialize, Deserialize)]
struct Manifest {
    objects_total: usize,
    org1_count: usize,
    org2_count: usize,
    seed_elapsed_ms: f64,
    org1_twin_id: String,
    org2_twin_id: String,
    org3_twin_id: String,
    org1_samples: Vec<String>,
    org2_samples: Vec<String>,
}

struct SeededAsset {
    index: usize,
    destination: Destination,
    public_key: [u8; 64],
    private_key: [u8; 64],
    head: [u8; 32],
    rev_bytes: Vec<u8>,
    stmt_bytes: Vec<u8>,
    label: String,
    created_at: u64,
}

#[allow(clippy::struct_field_names)]
#[derive(Debug, Clone, Default, Serialize)]
struct ProcMemory {
    vm_rss_mib: f64,
    rss_anon_mib: f64,
    vm_hwm_mib: f64,
}

#[derive(Debug, Clone, Serialize)]
struct NodeResidency {
    node: String,
    pinned_destinations: usize,
    lazy_active_destinations: usize,
    pinned_owners: usize,
    lazy_active_owners: usize,
    resident_revisions: usize,
    resident_revision_bytes: usize,
    dest_evictions: u64,
    owner_evictions: u64,
    dest_cold_hits: u64,
    dest_warm_hits: u64,
    owner_cold_hits: u64,
    owner_warm_hits: u64,
}

#[derive(Debug, Clone, Serialize)]
struct LatencyStats {
    count: usize,
    p50_ms: f64,
    p95_ms: f64,
    p99_ms: f64,
    max_ms: f64,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Serialize)]
struct ScenarioChecks {
    mission_created: bool,
    cold_reads_ok: bool,
    warm_reads_ok: bool,
    cross_owner_assignments_ok: bool,
    unauthorized_mutation_rejected: bool,
    maintenance_update_observed: bool,
    withdrawal_observed: bool,
    residency_within_cap: bool,
}

#[derive(Debug, Serialize)]
struct StressReport {
    objects_total: usize,
    org1_count: usize,
    org2_count: usize,
    active_cap: usize,
    history_window: usize,
    lookups_per_org: usize,
    cold_startup_ms: f64,
    memory_after_start: ProcMemory,
    memory_after_scenario: ProcMemory,
    residency_after_start: Vec<NodeResidency>,
    residency_after_scenario: Vec<NodeResidency>,
    cold_lookup_latency: LatencyStats,
    warm_lookup_latency: LatencyStats,
    checks: ScenarioChecks,
    all_passed: bool,
    total_run_ms: f64,
}

fn read_proc_memory() -> ProcMemory {
    let Ok(status) = fs::read_to_string("/proc/self/status") else {
        return ProcMemory::default();
    };
    let mut mem = ProcMemory::default();
    for line in status.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        let Some(val_str) = parts.next() else {
            continue;
        };
        let Ok(kb) = val_str.parse::<f64>() else {
            continue;
        };
        let mib = kb / 1024.0;
        match key {
            "VmRSS:" => mem.vm_rss_mib = mib,
            "RssAnon:" => mem.rss_anon_mib = mib,
            "VmHWM:" => mem.vm_hwm_mib = mib,
            _ => {}
        }
    }
    mem
}

fn node_residency(node: &RdoNode) -> NodeResidency {
    let ds = node.lazy_destination_stats();
    let os = node.memory_stats();
    NodeResidency {
        node: node.label().to_owned(),
        pinned_destinations: ds.pinned_destinations,
        lazy_active_destinations: ds.lazy_active_destinations,
        pinned_owners: os.pinned_owners,
        lazy_active_owners: os.lazy_active_owners,
        resident_revisions: os.resident_revisions,
        resident_revision_bytes: os.resident_revision_bytes,
        dest_evictions: ds.evictions,
        owner_evictions: os.owner_evictions,
        dest_cold_hits: ds.cold_hits,
        dest_warm_hits: ds.warm_hits,
        owner_cold_hits: os.cold_hits,
        owner_warm_hits: os.warm_hits,
    }
}

fn percentile_stats(samples: &mut [f64]) -> LatencyStats {
    if samples.is_empty() {
        return LatencyStats {
            count: 0,
            p50_ms: 0.0,
            p95_ms: 0.0,
            p99_ms: 0.0,
            max_ms: 0.0,
        };
    }
    samples.sort_by(f64::total_cmp);
    let pick = |pct: f64| -> f64 {
        let max_idx = samples.len() - 1;
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let idx = ((max_idx as f64) * pct).round().clamp(0.0, max_idx as f64) as usize;
        samples[idx]
    };
    LatencyStats {
        count: samples.len(),
        p50_ms: pick(0.50),
        p95_ms: pick(0.95),
        p99_ms: pick(0.99),
        max_ms: samples[samples.len() - 1],
    }
}

fn clean_org_dir(dir: &Path) -> Res<()> {
    fs::create_dir_all(dir)?;
    for name in [
        "rdo.db",
        "rdo.db-wal",
        "rdo.db-shm",
        "keys.db",
        "keys.db-wal",
        "keys.db-shm",
    ] {
        let p = dir.join(name);
        if p.exists() {
            fs::remove_file(p)?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
fn seed_org_assets(
    org_dir: &Path,
    label: &str,
    asset_prefix: &str,
    asset_type: &str,
    count: usize,
    sample_cap: usize,
) -> Res<(String, Vec<String>)> {
    clean_org_dir(org_dir)?;
    let keys_path = org_dir.join("keys.db");
    let rdo_path = org_dir.join("rdo.db");

    // Initialize exact KeyStore and SqliteStore (schema v4) files, then close before bulk insert.
    let ks = KeyStore::open_or_create(&keys_path, label)?;
    let twin_priv = ks.twin_identity()?.to_private_key_bytes();
    let twin_id = hex::encode(ks.twin_id());
    drop(ks);

    let store = SqliteStore::open(&rdo_path)?;
    drop(store);

    let mut rdo_conn = Connection::open(&rdo_path)?;
    let mut keys_conn = Connection::open(&keys_path)?;
    rdo_conn.execute_batch("PRAGMA journal_mode = MEMORY; PRAGMA synchronous = OFF;")?;
    keys_conn.execute_batch("PRAGMA journal_mode = MEMORY; PRAGMA synchronous = OFF;")?;

    let threads = std::thread::available_parallelism()
        .map_or(4, std::num::NonZeroUsize::get)
        .min(16);
    let now = system_clock();
    let stride = if count <= sample_cap || sample_cap == 0 {
        1
    } else {
        (count / sample_cap).max(1)
    };
    let mut samples = Vec::with_capacity(sample_cap.min(count));

    let started = Instant::now();
    let mut chunk_start = 0usize;
    while chunk_start < count {
        let chunk_end = (chunk_start + SEED_CHUNK_SIZE).min(count);
        let chunk_len = chunk_end - chunk_start;
        let per_worker = chunk_len.div_ceil(threads).max(1);

        let mut generated = std::thread::scope(|scope| {
            let mut handles = Vec::new();
            let mut cur = chunk_start;
            while cur < chunk_end {
                let end = (cur + per_worker).min(chunk_end);
                handles.push(scope.spawn(move || -> Res<Vec<SeededAsset>> {
                    let twin_signer = SigningIdentity::from_private_bytes(&twin_priv);
                    let mut out = Vec::with_capacity(end - cur);
                    for idx in cur..end {
                        let priv_id = PrivateIdentity::new_from_rand(OsRng);
                        let private_key = priv_id.to_private_key_bytes();
                        let obj_signer = SigningIdentity::from_private_bytes(&private_key);
                        let public_key = obj_signer.public().0;
                        let destination = ObjectIdentity::new(obj_signer.public()).destination();
                        let asset_label = format!("{asset_prefix} #{idx}");
                        let body = EntityBody::asset(
                            asset_label.clone(),
                            Some(format!("Bulk-seeded {asset_type} asset {idx}")),
                            asset_type,
                            AssetStatus::Available,
                            Some("1".into()),
                            Some("unit".into()),
                        );
                        let cbor_body = body.to_cbor_map()?;
                        let rev =
                            Revision::sign(&obj_signer, destination, None, TYPE_ASSET, cbor_body)?;
                        let stmt = OwnerStatement::issue(&obj_signer, &twin_signer, now);
                        out.push(SeededAsset {
                            index: idx,
                            destination,
                            public_key,
                            private_key,
                            head: rev.id,
                            rev_bytes: rev.bytes,
                            stmt_bytes: stmt.as_bytes().to_vec(),
                            label: asset_label,
                            created_at: now + u64::try_from(idx).unwrap_or(0),
                        });
                    }
                    Ok(out)
                }));
                cur = end;
            }
            let mut all = Vec::with_capacity(chunk_len);
            for handle in handles {
                all.extend(handle.join().map_err(|_| "seed worker panicked")??);
            }
            Ok::<Vec<SeededAsset>, DynError>(all)
        })?;

        generated.sort_unstable_by_key(|a| a.index);

        let rdo_tx = rdo_conn.transaction()?;
        let keys_tx = keys_conn.transaction()?;
        {
            let mut ins_obj = rdo_tx.prepare_cached(
                "INSERT INTO rdo_objects(object, head, key, statement) VALUES (?1, ?2, ?3, ?4)",
            )?;
            let mut ins_rev = rdo_tx.prepare_cached(
                "INSERT INTO rdo_revisions(object, seq, bytes, revision_id) VALUES (?1, 0, ?2, ?3)",
            )?;
            let mut ins_key = keys_tx.prepare_cached(
                "INSERT INTO rdo_object_keys
                    (destination, private_key, kind, label, is_relationship, created_at)
                 VALUES (?1, ?2, ?3, ?4, 0, ?5)",
            )?;
            for asset in &generated {
                ins_obj.execute(params![
                    &asset.destination[..],
                    &asset.head[..],
                    &asset.public_key[..],
                    &asset.stmt_bytes[..],
                ])?;
                ins_rev.execute(params![
                    &asset.destination[..],
                    &asset.rev_bytes[..],
                    &asset.head[..],
                ])?;
                ins_key.execute(params![
                    &asset.destination[..],
                    &asset.private_key[..],
                    TYPE_ASSET,
                    &asset.label,
                    i64::try_from(asset.created_at).unwrap_or(i64::MAX),
                ])?;
                if samples.len() < sample_cap && asset.index.is_multiple_of(stride) {
                    samples.push(hex::encode(asset.destination));
                }
            }
        }
        rdo_tx.commit()?;
        keys_tx.commit()?;

        chunk_start = chunk_end;
        if count >= 20_000 && (chunk_end.is_multiple_of(25_000) || chunk_end == count) {
            eprintln!(
                "[{label}] seeded {chunk_end}/{count} assets ({:.2}s)",
                started.elapsed().as_secs_f64()
            );
        }
    }

    rdo_conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA wal_checkpoint(TRUNCATE);",
    )?;
    keys_conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA wal_checkpoint(TRUNCATE);",
    )?;
    drop(rdo_conn);
    drop(keys_conn);

    // Spot-check first sample via real SqliteStore + KeyStore + Owner::open_object_window.
    if let Some(first_hex) = samples.first() {
        let dest: Destination = hex::decode(first_hex)?
            .try_into()
            .map_err(|_| "invalid destination hex")?;
        let store = std::sync::Arc::new(SqliteStore::open(&rdo_path)?);
        let keys_ro = Connection::open_with_flags(&keys_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let priv_bytes: Vec<u8> = keys_ro.query_row(
            "SELECT private_key FROM rdo_object_keys WHERE destination = ?1",
            params![&dest[..]],
            |row| row.get(0),
        )?;
        let raw: [u8; 64] = priv_bytes
            .try_into()
            .map_err(|_| "corrupt private key length")?;
        let owner = Owner::open_object_window(
            SigningIdentity::from_private_bytes(&raw),
            store,
            DEFAULT_HISTORY_WINDOW,
        )?;
        if owner.object() != dest || owner.statement().is_none() {
            return Err(format!("spot check failed for {label} asset {first_hex}").into());
        }
    }

    Ok((twin_id, samples))
}

fn run_seed(args: &Args) -> Res<()> {
    let total_start = Instant::now();
    fs::create_dir_all(&args.dir)?;

    let org1_count = args.objects / 2;
    let org2_count = args.objects - org1_count;
    let sample_cap = args.lookups.max(MIN_MANIFEST_SAMPLES);

    let (org1_twin_id, org1_samples) = seed_org_assets(
        &args.dir.join("org1"),
        "org1-forestry",
        "Water Tanker",
        "WATER_TANKER",
        org1_count,
        sample_cap,
    )?;
    let (org2_twin_id, org2_samples) = seed_org_assets(
        &args.dir.join("org2"),
        "org2-sar",
        "Thermal Drone",
        "DRONE",
        org2_count,
        sample_cap,
    )?;

    let org3_dir = args.dir.join("org3");
    clean_org_dir(&org3_dir)?;
    let org3_ks = KeyStore::open_or_create(org3_dir.join("keys.db"), "org3-incident-cmd")?;
    let org3_twin_id = hex::encode(org3_ks.twin_id());
    drop(org3_ks);
    drop(SqliteStore::open(org3_dir.join("rdo.db"))?);

    let seed_elapsed_ms = total_start.elapsed().as_secs_f64() * 1_000.0;
    let manifest = Manifest {
        objects_total: args.objects,
        org1_count,
        org2_count,
        seed_elapsed_ms,
        org1_twin_id,
        org2_twin_id,
        org3_twin_id,
        org1_samples,
        org2_samples,
    };
    let manifest_path = args.dir.join("manifest.json");
    fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)?;

    println!(
        "Seeded {} objects (org1={}, org2={}) into {} in {:.2}s",
        manifest.objects_total,
        manifest.org1_count,
        manifest.org2_count,
        args.dir.display(),
        seed_elapsed_ms / 1_000.0
    );
    Ok(())
}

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

fn parse_dest(hex_str: &str) -> Res<Destination> {
    hex::decode(hex_str)?
        .try_into()
        .map_err(|_| format!("invalid 16-byte destination hex: {hex_str}").into())
}

#[allow(clippy::too_many_lines)]
fn print_markdown_report(report: &StressReport) {
    println!("\n### Fire in the Woods Lazy-Mode Stress Report\n");
    println!("| Metric | Value |");
    println!("| --- | --- |");
    println!(
        "| Total objects seeded | {} (org1={}, org2={}) |",
        report.objects_total, report.org1_count, report.org2_count
    );
    println!(
        "| Active cap / history window | {} / {} |",
        report.active_cap, report.history_window
    );
    println!(
        "| Lookups per org | {} ({} total) |",
        report.lookups_per_org,
        report.lookups_per_org * 2
    );
    println!(
        "| Cold startup (all 3 nodes) | {:.2} ms |",
        report.cold_startup_ms
    );
    println!(
        "| RSS after startup (VmRSS / RssAnon / VmHWM) | {:.2} / {:.2} / {:.2} MiB |",
        report.memory_after_start.vm_rss_mib,
        report.memory_after_start.rss_anon_mib,
        report.memory_after_start.vm_hwm_mib
    );
    println!(
        "| RSS after scenario (VmRSS / RssAnon / VmHWM) | {:.2} / {:.2} / {:.2} MiB |",
        report.memory_after_scenario.vm_rss_mib,
        report.memory_after_scenario.rss_anon_mib,
        report.memory_after_scenario.vm_hwm_mib
    );
    println!(
        "| Cold lookup latency (n={}) | p50={:.2} ms, p95={:.2} ms, p99={:.2} ms, max={:.2} ms |",
        report.cold_lookup_latency.count,
        report.cold_lookup_latency.p50_ms,
        report.cold_lookup_latency.p95_ms,
        report.cold_lookup_latency.p99_ms,
        report.cold_lookup_latency.max_ms
    );
    println!(
        "| Warm lookup latency (n={}) | p50={:.2} ms, p95={:.2} ms, p99={:.2} ms, max={:.2} ms |",
        report.warm_lookup_latency.count,
        report.warm_lookup_latency.p50_ms,
        report.warm_lookup_latency.p95_ms,
        report.warm_lookup_latency.p99_ms,
        report.warm_lookup_latency.max_ms
    );
    println!(
        "| Total run wall time | {:.2} s |",
        report.total_run_ms / 1_000.0
    );

    println!("\n#### Per-Node Residency (After Scenario)\n");
    println!(
        "| Node | Pinned Dest | Lazy Active Dest | Pinned Owners | Lazy Active Owners | Resident Revs | Resident Bytes | Dest Evict | Owner Evict |"
    );
    println!("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |");
    for r in &report.residency_after_scenario {
        println!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            r.node,
            r.pinned_destinations,
            r.lazy_active_destinations,
            r.pinned_owners,
            r.lazy_active_owners,
            r.resident_revisions,
            r.resident_revision_bytes,
            r.dest_evictions,
            r.owner_evictions
        );
    }

    let c = &report.checks;
    println!("\n#### Scenario Checks\n");
    println!("| Check | Status |");
    println!("| --- | --- |");
    println!(
        "| Mission created (Org 3) | {} |",
        if c.mission_created { "PASS" } else { "FAIL" }
    );
    println!(
        "| Cold reads (Org 1 + Org 2) | {} |",
        if c.cold_reads_ok { "PASS" } else { "FAIL" }
    );
    println!(
        "| Warm reads (Org 1 + Org 2) | {} |",
        if c.warm_reads_ok { "PASS" } else { "FAIL" }
    );
    println!(
        "| Cross-owner AssignedAsset delivered | {} |",
        if c.cross_owner_assignments_ok {
            "PASS"
        } else {
            "FAIL"
        }
    );
    println!(
        "| Unauthorized mutation rejected (NOT_AUTHORIZED) | {} |",
        if c.unauthorized_mutation_rejected {
            "PASS"
        } else {
            "FAIL"
        }
    );
    println!(
        "| Maintenance update observed | {} |",
        if c.maintenance_update_observed {
            "PASS"
        } else {
            "FAIL"
        }
    );
    println!(
        "| Withdrawal observed | {} |",
        if c.withdrawal_observed {
            "PASS"
        } else {
            "FAIL"
        }
    );
    println!(
        "| Residency bounded (<= active_cap) | {} |",
        if c.residency_within_cap {
            "PASS"
        } else {
            "FAIL"
        }
    );
}

#[allow(clippy::too_many_lines)]
async fn run_scenario(args: &Args) -> Res<()> {
    let run_start = Instant::now();
    let manifest: Manifest =
        serde_json::from_str(&fs::read_to_string(args.dir.join("manifest.json"))?)?;
    let k = args
        .lookups
        .min(manifest.org1_samples.len())
        .min(manifest.org2_samples.len());
    if k == 0 {
        return Err("manifest has no sample assets".into());
    }

    let org1_targets: Vec<Destination> = manifest.org1_samples[..k]
        .iter()
        .map(|s| parse_dest(s))
        .collect::<Res<_>>()?;
    let org2_targets: Vec<Destination> = manifest.org2_samples[..k]
        .iter()
        .map(|s| parse_dest(s))
        .collect::<Res<_>>()?;

    let (_relay, hub) = start_relay().await;
    let make_cfg = |label: &str, path: PathBuf| {
        let mut cfg = RdoNodeConfig::new(label, path);
        cfg.hub_addr = Some(hub.clone());
        cfg.timeout = TIMEOUT;
        cfg.active_cap = args.active_cap;
        cfg.history_window = DEFAULT_HISTORY_WINDOW;
        cfg
    };

    // Measure cold startup of all 3 nodes with zero eager pre-registration of the seeded Assets.
    let start_t = Instant::now();
    let org1 = RdoNode::start(make_cfg("org1-forestry", args.dir.join("org1"))).await?;
    let org2 = RdoNode::start(make_cfg("org2-sar", args.dir.join("org2"))).await?;
    let org3 = RdoNode::start(make_cfg("org3-incident-cmd", args.dir.join("org3"))).await?;
    let cold_startup_ms = start_t.elapsed().as_secs_f64() * 1_000.0;

    let memory_after_start = read_proc_memory();
    let residency_after_start = vec![
        node_residency(&org1),
        node_residency(&org2),
        node_residency(&org3),
    ];

    // Configure closed-Fabric peer membership (identities only — ZERO pre-shared object hashes).
    let peers = [
        (org1.twin_public_identity(), org1.label()),
        (org2.twin_public_identity(), org2.label()),
        (org3.twin_public_identity(), org3.label()),
    ];
    for node in [&org1, &org2, &org3] {
        for (pub_id, lbl) in peers {
            node.allow_peer(pub_id, Some(lbl))?;
        }
    }

    // Allow TCP links to relay to establish.
    tokio::time::sleep(Duration::from_secs(1)).await;

    // 1. Org 3 creates the Mission ("Fire in the Woods").
    let mission = org3
        .publish_mission(
            "Fire in the Woods",
            Some("100k-object lazy-mode stress scenario".into()),
            "ACTIVE",
        )
        .await?;
    let mission_created = org3.record(&mission)?.is_some();

    // 2. Org 3 cold-resolves and reads K Assets from Org 1 and K Assets from Org 2.
    let mut cold_samples_ms = Vec::with_capacity(k * 2);
    let mut cold_reads_ok = true;
    for &dest in org1_targets.iter().chain(&org2_targets) {
        let t = Instant::now();
        match org3.read_remote(dest).await {
            Ok(res) if res.status == Status::Applied && res.value.is_some() => {
                cold_samples_ms.push(t.elapsed().as_secs_f64() * 1_000.0);
            }
            Ok(res) => {
                eprintln!(
                    "cold read unexpected status for {}: {:?}",
                    object_iri(&dest),
                    res.status
                );
                cold_reads_ok = false;
            }
            Err(err) => {
                eprintln!("cold read failed for {}: {err}", object_iri(&dest));
                cold_reads_ok = false;
            }
        }
    }

    // Warm reads over a subset (or all if K is small) that should still be hot in lazy cache.
    let warm_n = k.min(args.active_cap.max(1) / 2).max(1);
    let mut warm_samples_ms = Vec::with_capacity(warm_n * 2);
    let mut warm_reads_ok = true;
    for &dest in org1_targets[..warm_n].iter().chain(&org2_targets[..warm_n]) {
        let t = Instant::now();
        match org3.read_remote(dest).await {
            Ok(res) if res.status == Status::Applied && res.value.is_some() => {
                warm_samples_ms.push(t.elapsed().as_secs_f64() * 1_000.0);
            }
            Ok(res) => {
                eprintln!(
                    "warm read unexpected status for {}: {:?}",
                    object_iri(&dest),
                    res.status
                );
                warm_reads_ok = false;
            }
            Err(err) => {
                eprintln!("warm read failed for {}: {err}", object_iri(&dest));
                warm_reads_ok = false;
            }
        }
    }

    // 3. Org 3 creates cross-owner AssignedAsset relationships linking sample Org 1 & Org 2 Assets.
    let assign_org1 = org1_targets[0];
    let assign_org2 = org2_targets[0];
    let (rel1, deliv1) = org3.assign_asset(assign_org1, mission).await?;
    let (rel2, deliv2) = org3.assign_asset(assign_org2, mission).await?;
    let cross_owner_assignments_ok = deliv1
        .iter()
        .any(|d| d.error.is_none() && d.kept.contains(&rel1))
        && deliv2
            .iter()
            .any(|d| d.error.is_none() && d.kept.contains(&rel2));

    // Fetch verified head records for the two assigned Assets so we have revision IDs & replicas.
    let org1_rec_before = org3
        .fetch_remote_record(assign_org1)
        .await?
        .ok_or("failed to fetch assigned org1 asset record")?;
    let _org2_rec_before = org3
        .fetch_remote_record(assign_org2)
        .await?
        .ok_or("failed to fetch assigned org2 asset record")?;

    // 4. Unauthorized mutation test: Org 3 attempts to mutate Org 1's Asset -> NOT_AUTHORIZED.
    let forged_body = EntityBody::asset(
        "Hijacked Asset",
        Some("Unauthorized overwrite".into()),
        "WATER_TANKER",
        AssetStatus::Lost,
        Some("1".into()),
        Some("unit".into()),
    )
    .to_cbor_map()?;
    let denied = org3
        .propose_remote(assign_org1, org1_rec_before.revision().id, forged_body)
        .await?;
    let unauthorized_mutation_rejected = denied.status == Status::NotAuthorized;

    // 5. Maintenance update: Org 1 updates assigned Asset status to Maintenance; Org 3 observes it.
    org1.update_asset_status(assign_org1, AssetStatus::Maintenance)
        .await?;
    let org1_rec_maint = org3
        .fetch_remote_record(assign_org1)
        .await?
        .ok_or("failed to fetch updated org1 asset record")?;
    let maintenance_update_observed = org1_rec_maint
        .revision()
        .body
        .as_ref()
        .and_then(|b| EntityBody::from_cbor_map(b).ok())
        .is_some_and(|body| body.asset_status == Some(AssetStatus::Maintenance));

    // 6. Withdrawal: Org 2 withdraws assigned Asset; Org 3 observes terminal withdrawal.
    org2.withdraw_object(assign_org2).await?;
    let org2_rec_withdrawn = org3
        .fetch_remote_record(assign_org2)
        .await?
        .ok_or("failed to fetch withdrawn org2 asset record")?;
    let withdrawal_observed = org2_rec_withdrawn.revision().is_withdrawal();

    let memory_after_scenario = read_proc_memory();
    let residency_after_scenario = vec![
        node_residency(&org1),
        node_residency(&org2),
        node_residency(&org3),
    ];

    let residency_within_cap = residency_after_scenario.iter().all(|r| {
        r.lazy_active_destinations <= args.active_cap
            && r.lazy_active_owners <= args.active_cap
            && r.pinned_destinations == 0
            && r.pinned_owners == 0
    }) && residency_after_start.iter().all(|r| {
        r.lazy_active_destinations == 0
            && r.lazy_active_owners == 0
            && r.pinned_destinations == 0
            && r.pinned_owners == 0
    });

    let checks = ScenarioChecks {
        mission_created,
        cold_reads_ok,
        warm_reads_ok,
        cross_owner_assignments_ok,
        unauthorized_mutation_rejected,
        maintenance_update_observed,
        withdrawal_observed,
        residency_within_cap,
    };
    let all_passed = checks.mission_created
        && checks.cold_reads_ok
        && checks.warm_reads_ok
        && checks.cross_owner_assignments_ok
        && checks.unauthorized_mutation_rejected
        && checks.maintenance_update_observed
        && checks.withdrawal_observed
        && checks.residency_within_cap;

    let report = StressReport {
        objects_total: manifest.objects_total,
        org1_count: manifest.org1_count,
        org2_count: manifest.org2_count,
        active_cap: args.active_cap,
        history_window: DEFAULT_HISTORY_WINDOW,
        lookups_per_org: k,
        cold_startup_ms,
        memory_after_start,
        memory_after_scenario,
        residency_after_start,
        residency_after_scenario,
        cold_lookup_latency: percentile_stats(&mut cold_samples_ms),
        warm_lookup_latency: percentile_stats(&mut warm_samples_ms),
        checks,
        all_passed,
        total_run_ms: run_start.elapsed().as_secs_f64() * 1_000.0,
    };

    print_markdown_report(&report);
    if let Some(out_path) = &args.out {
        fs::write(out_path, serde_json::to_string_pretty(&report)?)?;
        println!("\nWrote JSON report to {}", out_path.display());
    }

    org1.stop().await;
    org2.stop().await;
    org3.stop().await;

    if !all_passed {
        return Err("one or more Fire in the Woods stress checks failed".into());
    }
    Ok(())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() -> Res<()> {
    let args = parse_args()?;
    match args.mode {
        Mode::Seed => run_seed(&args),
        Mode::Run => run_scenario(&args).await,
    }
}
