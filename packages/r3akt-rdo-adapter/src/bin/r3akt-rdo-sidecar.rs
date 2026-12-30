//! HTTP/1.1 sidecar serving `/healthz` and `/v1/rdo/snapshot` from an [`RdoNode`].
//!
//! Supports `--demo fire-in-the-woods` to boot a local loopback closed-Fabric relay
//! with three live `RdoNode`s (`org1-forestry`, `org2-sar`, `org3-incident-cmd`) and
//! interactive demo control endpoints.

use std::net::{Ipv4Addr, TcpListener as StdTcpListener};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use r3akt_rdo_adapter::{
    AdapterError, AssetStatus, DEFAULT_LISTEN, DEFAULT_REFRESH_INTERVAL_SECS, EntityUpdate,
    KeyStore, RdoNode, RdoNodeConfig, TYPE_ASSET, TYPE_ASSIGNED_ASSET, TYPE_MISSION,
    TYPE_ORGANIZATION, TwinConfig, object_iri, parse_object_iri, parse_public_identity_hex,
    twin_iri, validate_loopback_listen,
};
use rand_core::OsRng;
use rdo_core::{Destination, OpResult, PublicIdentity, Status};
use rns_transport::identity::PrivateIdentity;
use rns_transport::iface::InterfaceSharedConfig;
use rns_transport::iface::tcp_server::TcpServer;
use rns_transport::transport::{Transport, TransportConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

const DEFAULT_DEMO_LISTEN: &str = "127.0.0.1:18490";
const DEFAULT_DATA_DIR: &str = "./rdo-data";
const DEMO_NAME: &str = "fire-in-the-woods";
const DEMO_TIMEOUT: Duration = Duration::from_secs(30);
const DEMO_REFRESH_INTERVAL: Duration = Duration::from_secs(5);
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024;
const WATER_TANKER_LABEL: &str = "Water Tanker #1";
const THERMAL_DRONE_LABEL: &str = "Thermal Drone";
const FIRE_MISSION_LABEL: &str = "Fire in the Woods";
/// Expected foreign `rdo.object` announces visible to Org 3:
/// - Org 1: Organization + 2 Assets + 2 `OwnedBy` = 5
/// - Org 2: Organization + 2 Assets + 2 `OwnedBy` = 5
const EXPECTED_FOREIGN_OBJECTS: usize = 10;

struct Args {
    config_path: Option<PathBuf>,
    show_public_key: bool,
    listen: Option<String>,
    data_dir: Option<PathBuf>,
    label: Option<String>,
    hub: Option<String>,
    peers: Vec<PublicIdentity>,
    refresh_interval_secs: Option<u64>,
    no_fetch_on_announce: bool,
    demo: bool,
}

struct AppState {
    source: Source,
    served: ServedSnapshot,
}

impl AppState {
    fn new(source: Source) -> Arc<Self> {
        Arc::new(Self {
            source,
            served: StdMutex::new(None),
        })
    }
}

enum Source {
    Single(Arc<RdoNode>),
    Demo(Arc<DemoState>),
}

struct DemoState {
    org1: RdoNode,
    org2: RdoNode,
    org3: Arc<RdoNode>,
    tanker: Destination,
    drone: Destination,
    mission: Destination,
    refresh_lock: Mutex<()>,
    relay: Transport,
    temp_dir: Option<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    parse_args_from(std::env::args().skip(1))
}

fn parse_args_from<I>(args: I) -> Result<Args, String>
where
    I: IntoIterator<Item = String>,
{
    let mut config_path: Option<PathBuf> = None;
    let mut show_public_key = false;
    let mut listen: Option<String> = None;
    let mut data_dir: Option<PathBuf> = None;
    let mut label: Option<String> = None;
    let mut hub: Option<String> = None;
    let mut peers = Vec::new();
    let mut refresh_interval_secs: Option<u64> = None;
    let mut no_fetch_on_announce = false;
    let mut demo = false;

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--config" => {
                config_path = Some(PathBuf::from(
                    iter.next().ok_or("missing value for --config")?,
                ));
            }
            "--show-public-key" => show_public_key = true,
            "--listen" => listen = Some(iter.next().ok_or("missing value for --listen")?),
            "--data-dir" => {
                data_dir = Some(PathBuf::from(
                    iter.next().ok_or("missing value for --data-dir")?,
                ));
            }
            "--label" => label = Some(iter.next().ok_or("missing value for --label")?),
            "--hub" => hub = Some(iter.next().ok_or("missing value for --hub")?),
            "--refresh-interval-secs" => {
                let raw = iter
                    .next()
                    .ok_or("missing value for --refresh-interval-secs")?;
                let secs = raw
                    .parse::<u64>()
                    .map_err(|e| format!("invalid --refresh-interval-secs value '{raw}': {e}"))?;
                refresh_interval_secs = Some(secs);
            }
            "--no-fetch-on-announce" => no_fetch_on_announce = true,
            "--demo" => {
                let name = iter.next().ok_or("missing value for --demo")?;
                if name != DEMO_NAME {
                    return Err(format!(
                        "unknown demo scenario '{name}' (expected '{DEMO_NAME}')"
                    ));
                }
                demo = true;
            }
            "--peer-pub" => {
                let raw = iter.next().ok_or("missing value for --peer-pub")?;
                let peer = parse_public_identity_hex(&raw)
                    .map_err(|err| format!("invalid --peer-pub: {err}"))?;
                peers.push(peer);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    if show_public_key && demo {
        return Err(String::from("--show-public-key cannot be used with --demo"));
    }

    Ok(Args {
        config_path,
        show_public_key,
        listen,
        data_dir,
        label,
        hub,
        peers,
        refresh_interval_secs,
        no_fetch_on_announce,
        demo,
    })
}

fn resolve_single_config(args: &Args) -> Result<(String, RdoNodeConfig), String> {
    let (mut listen, mut config) = if let Some(path) = &args.config_path {
        let file_cfg =
            TwinConfig::from_file(path).map_err(|err| format!("failed to load config: {err}"))?;
        let node_cfg = file_cfg
            .to_node_config()
            .map_err(|err| format!("invalid config: {err}"))?;
        (file_cfg.listen, node_cfg)
    } else {
        let label = args
            .label
            .clone()
            .unwrap_or_else(|| String::from("r3akt-node"));
        let data_dir = args
            .data_dir
            .clone()
            .unwrap_or_else(|| PathBuf::from(DEFAULT_DATA_DIR));
        let mut node_cfg = RdoNodeConfig::new(label, data_dir);
        node_cfg.refresh_interval = Some(Duration::from_secs(DEFAULT_REFRESH_INTERVAL_SECS));
        (String::from(DEFAULT_LISTEN), node_cfg)
    };

    if let Some(override_listen) = &args.listen {
        listen.clone_from(override_listen);
    }
    if let Some(override_dir) = &args.data_dir {
        config.data_dir.clone_from(override_dir);
    }
    if let Some(override_label) = &args.label {
        config.label.clone_from(override_label);
    }
    if let Some(override_hub) = &args.hub {
        config.hub_addr = Some(override_hub.clone());
    }
    if !args.peers.is_empty() {
        config.peers.extend(args.peers.iter().copied());
    }
    if let Some(secs) = args.refresh_interval_secs {
        config.refresh_interval = (secs > 0).then(|| Duration::from_secs(secs));
    }
    if args.no_fetch_on_announce {
        config.fetch_on_announce = false;
    }

    validate_loopback_listen(&listen).map_err(|err| err.to_string())?;
    Ok((listen, config))
}

fn load_or_create_public_key_hex(args: &Args) -> Result<String, String> {
    let (_listen, config) = resolve_single_config(args)?;
    std::fs::create_dir_all(&config.data_dir)
        .map_err(|err| format!("failed to create data dir: {err}"))?;
    let keys = KeyStore::open_or_create(config.data_dir.join("keys.db"), &config.label)
        .map_err(|err| format!("failed to open key store: {err}"))?;
    Ok(keys.twin_public_key_hex())
}

fn handle_identity(node: &RdoNode) -> (&'static str, String) {
    let body = serde_json::json!({
        "twin_id": twin_iri(&node.twin_id()),
        "label": node.label(),
        "public_key": node.public_key_hex(),
    });
    ("200 OK", body.to_string())
}

fn json_error(message: &str) -> String {
    serde_json::json!({ "error": message }).to_string()
}

/// The last snapshot served, with its version.
type ServedSnapshot = StdMutex<Option<(String, Arc<String>)>>;

/// The snapshot and its version, or no snapshot when `known` is still its version.
fn snapshot_response(
    node: &RdoNode,
    served: &ServedSnapshot,
    known: Option<&str>,
) -> Result<(String, Option<Arc<String>>), String> {
    // Held while the snapshot is built, so that requests at the same time build it once.
    let mut served = served
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let version = node
        .snapshot_version()
        .map_err(|err| format!("snapshot failed: {err}"))?;
    if known == Some(version.as_str()) {
        return Ok((version, None));
    }
    if let Some((last, json)) = &*served
        && *last == version
    {
        return Ok((version, Some(Arc::clone(json))));
    }
    let snapshot = node
        .snapshot()
        .map_err(|err| format!("snapshot failed: {err}"))?;
    let json = serde_json::to_string(&snapshot)
        .map_err(|err| format!("serialization failed: {err}"))
        .map(Arc::new)?;
    *served = Some((version.clone(), Arc::clone(&json)));
    Ok((version, Some(json)))
}

/// Answers `GET /v1/rdo/snapshot` with an `ETag`, and `304` to a reader that is up to date.
async fn write_snapshot(stream: &mut TcpStream, state: Arc<AppState>, known: Option<String>) {
    let built = tokio::task::spawn_blocking(move || {
        let node = match &state.source {
            Source::Single(node) => node,
            Source::Demo(demo) => &demo.org3,
        };
        snapshot_response(node, &state.served, known.as_deref())
    })
    .await
    .unwrap_or_else(|err| Err(format!("snapshot failed: {err}")));
    let (version, json) = match built {
        Ok(built) => built,
        Err(err) => {
            return write_response(stream, "500 Internal Server Error", &json_error(&err)).await;
        }
    };
    let Some(json) = json else {
        let head = format!(
            "HTTP/1.1 304 Not Modified\r\nETag: \"{version}\"\r\nConnection: close\r\n\r\n"
        );
        let _ = stream.write_all(head.as_bytes()).await;
        return;
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"{version}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        json.len()
    );
    if stream.write_all(head.as_bytes()).await.is_ok() {
        let _ = stream.write_all(json.as_bytes()).await;
    }
}

fn find_tanker_state(node: &RdoNode, tanker: &Destination) -> (Option<String>, Option<bool>) {
    let Ok(Some(tanker)) = node.object_snapshot(tanker) else {
        return (None, None);
    };
    let status = tanker
        .properties
        .get("asset_status")
        .and_then(serde_json::Value::as_str)
        .map(ToOwned::to_owned);
    (status, Some(tanker.withdrawn))
}

#[derive(serde::Deserialize)]
struct CreateObjectRequest {
    type_iri: String,
    name: String,
    description: Option<String>,
    asset_type: Option<String>,
    asset_status: Option<String>,
    quantity: Option<String>,
    unit: Option<String>,
    mission_status: Option<String>,
    owner_org_iri: Option<String>,
}

#[derive(serde::Deserialize)]
struct WithdrawObjectRequest {
    iri: String,
}

#[derive(serde::Deserialize)]
struct CreateRelationshipRequest {
    type_iri: String,
    source: String,
    destination: String,
}

#[derive(serde::Deserialize)]
struct WithdrawRelationshipRequest {
    iri: String,
}

struct HttpRequest {
    method: String,
    path: String,
    /// The version of the snapshot that the client has.
    if_none_match: Option<String>,
    body: Vec<u8>,
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn parse_content_length(headers: &str) -> Result<usize, (&'static str, String)> {
    let mut content_length: Option<usize> = None;
    for line in headers.lines().skip(1) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("content-length") {
            continue;
        }
        let parsed = value.trim().parse::<usize>().map_err(|_| {
            (
                "400 Bad Request",
                json_error("invalid Content-Length header"),
            )
        })?;
        if let Some(prev) = content_length
            && prev != parsed
        {
            return Err((
                "400 Bad Request",
                json_error("conflicting Content-Length headers"),
            ));
        }
        content_length = Some(parsed);
    }
    let len = content_length.unwrap_or(0);
    if len > MAX_BODY_BYTES {
        return Err((
            "413 Payload Too Large",
            json_error("request body too large"),
        ));
    }
    Ok(len)
}

async fn read_http_request(
    stream: &mut TcpStream,
) -> Result<Option<HttpRequest>, (&'static str, String)> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];

    let header_end = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        if buf.len() > MAX_HEADER_BYTES {
            return Err((
                "431 Request Header Fields Too Large",
                json_error("request headers too large"),
            ));
        }
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|e| ("400 Bad Request", json_error(&format!("read error: {e}"))))?;
        if read == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err(("400 Bad Request", json_error("incomplete HTTP headers")));
        }
        buf.extend_from_slice(&chunk[..read]);
    };

    let headers_str = std::str::from_utf8(&buf[..header_end]).map_err(|_| {
        (
            "400 Bad Request",
            json_error("HTTP headers must be valid UTF-8"),
        )
    })?;
    let mut parts = headers_str
        .lines()
        .next()
        .map(str::split_whitespace)
        .into_iter()
        .flatten();
    let method = parts.next().unwrap_or("").to_owned();
    let raw_path = parts.next().unwrap_or("/");
    let path = raw_path.split('?').next().unwrap_or(raw_path).to_owned();

    let content_length = parse_content_length(headers_str)?;
    let if_none_match = headers_str.lines().skip(1).find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("if-none-match")
            .then(|| value.trim().trim_matches('"').to_owned())
    });
    let body_start = header_end + 4;
    let total_needed = body_start + content_length;

    while buf.len() < total_needed {
        let remaining = total_needed - buf.len();
        let to_read = remaining.min(chunk.len());
        let read = stream
            .read(&mut chunk[..to_read])
            .await
            .map_err(|e| ("400 Bad Request", json_error(&format!("read error: {e}"))))?;
        if read == 0 {
            return Err(("400 Bad Request", json_error("incomplete request body")));
        }
        buf.extend_from_slice(&chunk[..read]);
    }

    let body = buf[body_start..total_needed].to_vec();
    Ok(Some(HttpRequest {
        method,
        path,
        if_none_match,
        body,
    }))
}

fn error_status(err: &AdapterError) -> &'static str {
    match err {
        AdapterError::Validation(_) => "400 Bad Request",
        AdapterError::UnknownObject(_) => "404 Not Found",
        AdapterError::Withdrawn(_) => "409 Conflict",
        _ => "500 Internal Server Error",
    }
}

fn remote_error_status(err: &AdapterError) -> &'static str {
    match err {
        AdapterError::Rdo(_) => "502 Bad Gateway",
        _ => error_status(err),
    }
}

fn rdo_status_name(status: Status) -> &'static str {
    match status {
        Status::Applied => "APPLIED",
        Status::Rejected => "REJECTED",
        Status::Pending => "PENDING",
        Status::Stale => "STALE",
        Status::NotAuthorized => "NOT_AUTHORIZED",
        Status::NotFound => "NOT_FOUND",
        Status::Error => "ERROR",
    }
}

fn remote_op_response(dest: &Destination, result: &OpResult) -> (&'static str, String) {
    let status_name = rdo_status_name(result.status);
    match result.status {
        Status::Applied => {
            let mut response = serde_json::json!({
                "iri": object_iri(dest),
                "status": status_name,
            });
            if let Some(version) = result.version {
                response["version"] = serde_json::Value::String(hex::encode(version));
            }
            ("200 OK", response.to_string())
        }
        Status::Pending => {
            let response = serde_json::json!({
                "iri": object_iri(dest),
                "status": status_name,
            });
            ("202 Accepted", response.to_string())
        }
        Status::NotAuthorized => (
            "403 Forbidden",
            serde_json::json!({
                "error": format!("owner rejected request: {status_name}"),
                "status": status_name,
                "iri": object_iri(dest),
            })
            .to_string(),
        ),
        Status::NotFound => (
            "404 Not Found",
            serde_json::json!({
                "error": format!("owner rejected request: {status_name}"),
                "status": status_name,
                "iri": object_iri(dest),
            })
            .to_string(),
        ),
        Status::Stale | Status::Rejected => (
            "409 Conflict",
            serde_json::json!({
                "error": format!("owner rejected request: {status_name}"),
                "status": status_name,
                "iri": object_iri(dest),
            })
            .to_string(),
        ),
        Status::Error => (
            "502 Bad Gateway",
            serde_json::json!({
                "error": format!("owner rejected request: {status_name}"),
                "status": status_name,
                "iri": object_iri(dest),
            })
            .to_string(),
        ),
    }
}

fn spawn_background_outbox_delivery(
    node: Arc<RdoNode>,
    rel_dest: Destination,
    action: &'static str,
) {
    tokio::spawn(async move {
        let deliveries = node.deliver_outbox().await;
        for delivery in &deliveries {
            if let Some(err) = &delivery.error {
                eprintln!(
                    "r3akt-rdo-sidecar: outbox {action}delivery warning for {}: {err}",
                    object_iri(&rel_dest)
                );
            }
        }
    });
}

fn normalize_opt_string(value: Option<String>) -> Option<String> {
    value.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn is_known_foreign_object(node: &RdoNode, dest: &Destination) -> bool {
    node.record(dest).ok().flatten().is_some() || node.discovered_objects().contains(dest)
}

fn resolve_owner_org(
    node: &RdoNode,
    owner_org_iri: Option<String>,
) -> Result<Option<Destination>, (&'static str, String)> {
    if let Some(raw) = normalize_opt_string(owner_org_iri) {
        let dest = parse_object_iri(&raw)
            .map_err(|err| ("400 Bad Request", json_error(&err.to_string())))?;
        Ok(Some(dest))
    } else {
        node.local_organization()
            .map_err(|err| (error_status(&err), json_error(&err.to_string())))
    }
}

fn extract_required_str(
    primary: Option<&serde_json::Map<String, serde_json::Value>>,
    fallback: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<Option<String>, String> {
    let val = primary
        .and_then(|m| m.get(key))
        .or_else(|| fallback.get(key));
    match val {
        None => Ok(None),
        Some(serde_json::Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("field '{key}' must be a string")),
    }
}

fn parse_entity_update(
    root: &serde_json::Map<String, serde_json::Value>,
    props: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Result<EntityUpdate, String> {
    let mut updates = EntityUpdate {
        name: extract_required_str(props, root, "name")?,
        asset_type: extract_required_str(props, root, "asset_type")?,
        asset_status: extract_required_str(props, root, "asset_status")?,
        mission_status: extract_required_str(props, root, "mission_status")?,
        ..EntityUpdate::default()
    };
    for (key, slot) in [
        ("description", &mut updates.description),
        ("quantity", &mut updates.quantity),
        ("unit", &mut updates.unit),
    ] {
        let val = props.and_then(|m| m.get(key)).or_else(|| root.get(key));
        match val {
            None => {}
            Some(serde_json::Value::Null) => *slot = Some(None),
            Some(serde_json::Value::String(s)) => *slot = Some(Some(s.clone())),
            Some(_) => return Err(format!("field '{key}' must be a string or null")),
        }
    }
    Ok(updates)
}

async fn create_entity_from_request(
    node: &RdoNode,
    req: CreateObjectRequest,
    name: &str,
) -> Result<(Destination, &'static str, Option<Destination>), (&'static str, String)> {
    let description = normalize_opt_string(req.description);
    if req.type_iri == TYPE_ASSET || req.type_iri.ends_with("#Asset") {
        let asset_type =
            normalize_opt_string(req.asset_type).unwrap_or_else(|| String::from("equipment"));
        let asset_status = match normalize_opt_string(req.asset_status) {
            None => AssetStatus::Available,
            Some(raw) => raw
                .parse::<AssetStatus>()
                .map_err(|err| ("400 Bad Request", json_error(&err.to_string())))?,
        };
        let quantity = normalize_opt_string(req.quantity);
        let unit = normalize_opt_string(req.unit);
        let owner_org = resolve_owner_org(node, req.owner_org_iri)?;
        let (asset_dest, owned_by) = node
            .publish_asset(
                name.to_owned(),
                description,
                asset_type,
                asset_status,
                quantity,
                unit,
                owner_org,
            )
            .await
            .map_err(|err| (error_status(&err), json_error(&err.to_string())))?;
        Ok((asset_dest, TYPE_ASSET, owned_by))
    } else if req.type_iri == TYPE_MISSION || req.type_iri.ends_with("#Mission") {
        let mission_status = normalize_opt_string(req.mission_status)
            .unwrap_or_else(|| String::from("MISSION_ACTIVE"));
        let owner_org = resolve_owner_org(node, req.owner_org_iri)?;
        let mission_dest = node
            .publish_mission(name.to_owned(), description, mission_status)
            .await
            .map_err(|err| (error_status(&err), json_error(&err.to_string())))?;
        let owned_by = if let Some(org_dest) = owner_org {
            Some(
                node.link_owned_by(mission_dest, org_dest, name)
                    .await
                    .map_err(|err| (error_status(&err), json_error(&err.to_string())))?,
            )
        } else {
            None
        };
        Ok((mission_dest, TYPE_MISSION, owned_by))
    } else if req.type_iri == TYPE_ORGANIZATION || req.type_iri.ends_with("#Organization") {
        let org_dest = node
            .publish_organization(name.to_owned(), description)
            .await
            .map_err(|err| (error_status(&err), json_error(&err.to_string())))?;
        Ok((org_dest, TYPE_ORGANIZATION, None))
    } else {
        Err((
            "400 Bad Request",
            json_error(&format!("unsupported entity type_iri: {}", req.type_iri)),
        ))
    }
}

async fn handle_create_object(node: Arc<RdoNode>, body: &[u8]) -> (&'static str, String) {
    let req: CreateObjectRequest = match serde_json::from_slice(body) {
        Ok(req) => req,
        Err(err) => {
            return (
                "400 Bad Request",
                json_error(&format!("invalid JSON body: {err}")),
            );
        }
    };

    let name = req.name.trim().to_owned();
    if name.is_empty() {
        return ("400 Bad Request", json_error("name must not be empty"));
    }

    let (dest, canonical_type_iri, owned_by) =
        match create_entity_from_request(&node, req, &name).await {
            Ok(created) => created,
            Err(resp) => return resp,
        };

    if let Some(rel_dest) = owned_by {
        spawn_background_outbox_delivery(node, rel_dest, "");
    }

    let mut response = serde_json::Map::new();
    response.insert("iri".into(), serde_json::Value::String(object_iri(&dest)));
    response.insert(
        "type_iri".into(),
        serde_json::Value::String(canonical_type_iri.to_owned()),
    );
    response.insert("label".into(), serde_json::Value::String(name));
    if let Some(rel_dest) = owned_by {
        response.insert(
            "owned_by_iri".into(),
            serde_json::Value::String(object_iri(&rel_dest)),
        );
    }
    (
        "201 Created",
        serde_json::Value::Object(response).to_string(),
    )
}

async fn handle_update_object(node: Arc<RdoNode>, body: &[u8]) -> (&'static str, String) {
    let raw: serde_json::Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return (
                "400 Bad Request",
                json_error(&format!("invalid JSON body: {err}")),
            );
        }
    };
    let Some(root) = raw.as_object() else {
        return (
            "400 Bad Request",
            json_error("request body must be a JSON object"),
        );
    };
    let Some(iri_str) = root.get("iri").and_then(serde_json::Value::as_str) else {
        return (
            "400 Bad Request",
            json_error("missing or invalid 'iri' field"),
        );
    };
    let dest = match parse_object_iri(iri_str) {
        Ok(dest) => dest,
        Err(err) => return ("400 Bad Request", json_error(&err.to_string())),
    };

    let props = match root.get("properties") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::Object(map)) => Some(map),
        Some(_) => {
            return (
                "400 Bad Request",
                json_error("field 'properties' must be a JSON object"),
            );
        }
    };

    let updates = match parse_entity_update(root, props) {
        Ok(updates) => updates,
        Err(msg) => return ("400 Bad Request", json_error(&msg)),
    };

    if !node.is_owned_locally(&dest) {
        if is_known_foreign_object(&node, &dest) {
            return match node.propose_entity_update_remote(dest, updates).await {
                Ok(result) => remote_op_response(&dest, &result),
                Err(err) => (remote_error_status(&err), json_error(&err.to_string())),
            };
        }
        return ("404 Not Found", json_error("unknown object"));
    }

    if node.is_local_relationship(&dest) {
        return ("400 Bad Request", json_error("object is not an entity"));
    }

    match node.update_entity(dest, updates).await {
        Ok(version) => {
            let response = serde_json::json!({
                "iri": object_iri(&dest),
                "version": hex::encode(version),
            });
            ("200 OK", response.to_string())
        }
        Err(err) => (error_status(&err), json_error(&err.to_string())),
    }
}

async fn handle_withdraw_object(node: Arc<RdoNode>, body: &[u8]) -> (&'static str, String) {
    let req: WithdrawObjectRequest = match serde_json::from_slice(body) {
        Ok(req) => req,
        Err(err) => {
            return (
                "400 Bad Request",
                json_error(&format!("invalid JSON body: {err}")),
            );
        }
    };

    let dest = match parse_object_iri(&req.iri) {
        Ok(dest) => dest,
        Err(err) => return ("400 Bad Request", json_error(&err.to_string())),
    };

    if !node.is_owned_locally(&dest) {
        if is_known_foreign_object(&node, &dest) {
            return match node.withdraw_remote(dest).await {
                Ok(result) => remote_op_response(&dest, &result),
                Err(err) => (remote_error_status(&err), json_error(&err.to_string())),
            };
        }
        return ("404 Not Found", json_error("unknown object"));
    }

    let is_rel = node.is_local_relationship(&dest);
    if let Err(err) = node.withdraw_object(dest).await {
        return (error_status(&err), json_error(&err.to_string()));
    }
    if is_rel {
        spawn_background_outbox_delivery(node, dest, "withdrawal ");
    }

    let response = serde_json::json!({
        "iri": object_iri(&dest),
        "withdrawn": true,
    });
    ("200 OK", response.to_string())
}

async fn handle_create_relationship(node: Arc<RdoNode>, body: &[u8]) -> (&'static str, String) {
    let req: CreateRelationshipRequest = match serde_json::from_slice(body) {
        Ok(req) => req,
        Err(err) => {
            return (
                "400 Bad Request",
                json_error(&format!("invalid JSON body: {err}")),
            );
        }
    };

    if req.type_iri != TYPE_ASSIGNED_ASSET && !req.type_iri.ends_with("#AssignedAsset") {
        return (
            "400 Bad Request",
            json_error(&format!(
                "unsupported relationship type_iri: {}",
                req.type_iri
            )),
        );
    }

    let source_dest = match parse_object_iri(&req.source) {
        Ok(dest) => dest,
        Err(err) => return ("400 Bad Request", json_error(&err.to_string())),
    };
    let dest_dest = match parse_object_iri(&req.destination) {
        Ok(dest) => dest,
        Err(err) => return ("400 Bad Request", json_error(&err.to_string())),
    };

    match node.create_assigned_asset(source_dest, dest_dest).await {
        Ok(rel_dest) => {
            spawn_background_outbox_delivery(node, rel_dest, "");
            let response = serde_json::json!({
                "iri": object_iri(&rel_dest),
                "type_iri": TYPE_ASSIGNED_ASSET,
                "source": object_iri(&source_dest),
                "destination": object_iri(&dest_dest),
            });
            ("201 Created", response.to_string())
        }
        Err(err) => (error_status(&err), json_error(&err.to_string())),
    }
}

async fn handle_withdraw_relationship(node: Arc<RdoNode>, body: &[u8]) -> (&'static str, String) {
    let req: WithdrawRelationshipRequest = match serde_json::from_slice(body) {
        Ok(req) => req,
        Err(err) => {
            return (
                "400 Bad Request",
                json_error(&format!("invalid JSON body: {err}")),
            );
        }
    };

    let rel_dest = match parse_object_iri(&req.iri) {
        Ok(dest) => dest,
        Err(err) => return ("400 Bad Request", json_error(&err.to_string())),
    };

    if !node.is_owned_locally(&rel_dest) {
        if is_known_foreign_object(&node, &rel_dest) {
            return match node.withdraw_remote(rel_dest).await {
                Ok(result) => remote_op_response(&rel_dest, &result),
                Err(err) => (remote_error_status(&err), json_error(&err.to_string())),
            };
        }
        return ("404 Not Found", json_error("unknown relationship"));
    }

    if !node.is_local_relationship(&rel_dest) {
        return (
            "400 Bad Request",
            json_error("object is not a relationship"),
        );
    }

    if let Err(err) = node.withdraw_object(rel_dest).await {
        return (error_status(&err), json_error(&err.to_string()));
    }

    spawn_background_outbox_delivery(node, rel_dest, "withdrawal ");

    let response = serde_json::json!({
        "iri": object_iri(&rel_dest),
        "withdrawn": true,
    });
    ("200 OK", response.to_string())
}

async fn handle_demo_maintenance(demo: &DemoState) -> (&'static str, String) {
    let _guard = demo.refresh_lock.lock().await;
    let version = match demo
        .org1
        .update_asset_status(demo.tanker, AssetStatus::Maintenance)
        .await
    {
        Ok(digest) => digest,
        Err(err) => return (error_status(&err), json_error(&err.to_string())),
    };
    let report = match demo.org3.refresh_objects([demo.tanker]).await {
        Ok(report) => report,
        Err(err) => return ("500 Internal Server Error", json_error(&err.to_string())),
    };
    let (observed_status, withdrawn) = find_tanker_state(&demo.org3, &demo.tanker);
    let body = serde_json::json!({
        "status": "ok",
        "asset": WATER_TANKER_LABEL,
        "iri": object_iri(&demo.tanker),
        "asset_status": observed_status.as_deref().unwrap_or(AssetStatus::Maintenance.as_str()),
        "withdrawn": withdrawn.unwrap_or(false),
        "version": hex::encode(version),
        "refresh": {
            "fetched": report.fetched,
            "withdrawn": report.withdrawn,
            "failed": report.failed,
        }
    });
    ("200 OK", body.to_string())
}

async fn handle_demo_withdraw(demo: &DemoState) -> (&'static str, String) {
    let _guard = demo.refresh_lock.lock().await;
    let version = match demo.org1.withdraw_object(demo.tanker).await {
        Ok(digest) => digest,
        Err(err) => return (error_status(&err), json_error(&err.to_string())),
    };
    let report = match demo.org3.refresh_objects([demo.tanker]).await {
        Ok(report) => report,
        Err(err) => return ("500 Internal Server Error", json_error(&err.to_string())),
    };
    let (_observed_status, withdrawn) = find_tanker_state(&demo.org3, &demo.tanker);
    let body = serde_json::json!({
        "status": "ok",
        "asset": WATER_TANKER_LABEL,
        "iri": object_iri(&demo.tanker),
        "withdrawn": withdrawn.unwrap_or(true),
        "version": hex::encode(version),
        "refresh": {
            "fetched": report.fetched,
            "withdrawn": report.withdrawn,
            "failed": report.failed,
        }
    });
    ("200 OK", body.to_string())
}

async fn write_response(stream: &mut TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
}

async fn handle_connection(mut stream: TcpStream, state: Arc<AppState>) {
    let request = match read_http_request(&mut stream).await {
        Ok(Some(req)) => req,
        Ok(None) => return,
        Err((status, body)) => {
            write_response(&mut stream, status, &body).await;
            return;
        }
    };

    if (request.method.as_str(), request.path.as_str()) == ("GET", "/v1/rdo/snapshot") {
        return write_snapshot(&mut stream, state, request.if_none_match).await;
    }

    let (status, body) = match (
        request.method.as_str(),
        request.path.as_str(),
        &state.source,
    ) {
        ("GET", "/healthz", _) => ("200 OK", String::from("{\"status\":\"ok\"}")),
        ("GET", "/v1/rdo/identity", Source::Single(node)) => handle_identity(node),
        ("GET", "/v1/rdo/identity", Source::Demo(demo)) => handle_identity(&demo.org3),
        ("POST", "/v1/rdo/objects", Source::Single(node)) => {
            handle_create_object(Arc::clone(node), &request.body).await
        }
        ("POST", "/v1/rdo/objects", Source::Demo(demo)) => {
            handle_create_object(Arc::clone(&demo.org3), &request.body).await
        }
        ("POST", "/v1/rdo/objects/update", Source::Single(node)) => {
            handle_update_object(Arc::clone(node), &request.body).await
        }
        ("POST", "/v1/rdo/objects/update", Source::Demo(demo)) => {
            handle_update_object(Arc::clone(&demo.org3), &request.body).await
        }
        ("POST", "/v1/rdo/objects/withdraw", Source::Single(node)) => {
            handle_withdraw_object(Arc::clone(node), &request.body).await
        }
        ("POST", "/v1/rdo/objects/withdraw", Source::Demo(demo)) => {
            handle_withdraw_object(Arc::clone(&demo.org3), &request.body).await
        }
        ("POST", "/v1/rdo/relationships", Source::Single(node)) => {
            handle_create_relationship(Arc::clone(node), &request.body).await
        }
        ("POST", "/v1/rdo/relationships", Source::Demo(demo)) => {
            handle_create_relationship(Arc::clone(&demo.org3), &request.body).await
        }
        ("POST", "/v1/rdo/relationships/withdraw", Source::Single(node)) => {
            handle_withdraw_relationship(Arc::clone(node), &request.body).await
        }
        ("POST", "/v1/rdo/relationships/withdraw", Source::Demo(demo)) => {
            handle_withdraw_relationship(Arc::clone(&demo.org3), &request.body).await
        }
        ("POST", "/v1/demo/maintenance", Source::Demo(demo)) => handle_demo_maintenance(demo).await,
        ("POST", "/v1/demo/withdraw", Source::Demo(demo)) => handle_demo_withdraw(demo).await,
        (
            _,
            "/healthz"
            | "/v1/rdo/identity"
            | "/v1/rdo/snapshot"
            | "/v1/rdo/objects"
            | "/v1/rdo/objects/update"
            | "/v1/rdo/objects/withdraw"
            | "/v1/rdo/relationships"
            | "/v1/rdo/relationships/withdraw",
            _,
        )
        | (_, "/v1/demo/maintenance" | "/v1/demo/withdraw", Source::Demo(_)) => {
            ("405 Method Not Allowed", json_error("method not allowed"))
        }
        _ => ("404 Not Found", json_error("not found")),
    };

    write_response(&mut stream, status, &body).await;
}

/// Starts a loopback TCP relay that searches for paths it does not know, matching
/// Fabric's `rns_references.rs` harness and `tests/fire_in_the_woods.rs`.
async fn start_relay() -> Result<(Transport, String), Box<dyn std::error::Error>> {
    let port = StdTcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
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
    if !guard.set_shared_config(server, searching) {
        return Err(std::io::Error::other("failed to configure relay shared config").into());
    }
    drop(guard);
    tokio::time::sleep(Duration::from_millis(300)).await;
    Ok((transport, addr))
}

async fn wait_for_discovered(
    node: &RdoNode,
    expected_count: usize,
    timeout: Duration,
) -> Result<Vec<Destination>, Box<dyn std::error::Error>> {
    let deadline = Instant::now() + timeout;
    loop {
        let found = node.discovered_objects();
        if found.len() >= expected_count {
            return Ok(found);
        }
        if Instant::now() >= deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!(
                    "timed out waiting for {expected_count} discovered objects, got {}",
                    found.len()
                ),
            )
            .into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn find_local_object(
    node: &RdoNode,
    label: &str,
) -> Result<Option<Destination>, Box<dyn std::error::Error>> {
    let owned = node.keys().load_object_keys()?;
    Ok(owned
        .into_iter()
        .find(|key| !key.is_relationship && key.label == label)
        .map(|key| key.destination))
}

fn has_assignment(
    node: &RdoNode,
    asset: &Destination,
    mission: &Destination,
) -> Result<bool, Box<dyn std::error::Error>> {
    let asset_iri = object_iri(asset);
    let mission_iri = object_iri(mission);
    let snap = node.snapshot()?;
    Ok(snap.relationships.iter().any(|rel| {
        rel.type_iri == TYPE_ASSIGNED_ASSET
            && rel.source == asset_iri
            && rel.destination == mission_iri
    }))
}

fn demo_node_config(label: &str, path: &Path, hub: &str) -> RdoNodeConfig {
    let mut cfg = RdoNodeConfig::new(label, path);
    cfg.hub_addr = Some(hub.to_owned());
    cfg.timeout = DEMO_TIMEOUT;
    cfg
}

fn create_demo_temp_dir() -> Result<PathBuf, std::io::Error> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "r3akt-fire-in-the-woods-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

async fn seed_org1(org1: &RdoNode) -> Result<Destination, Box<dyn std::error::Error>> {
    if let Some(tanker) = find_local_object(org1, WATER_TANKER_LABEL)? {
        return Ok(tanker);
    }
    let org1_entity = org1
        .publish_organization("Forestry Dept", Some("Wildfire suppression unit".into()))
        .await?;
    let (tanker, _) = org1
        .publish_asset(
            WATER_TANKER_LABEL,
            Some("5000L fire water tanker".into()),
            "water_tanker",
            AssetStatus::Available,
            Some("5000".into()),
            Some("liters".into()),
            Some(org1_entity),
        )
        .await?;
    org1.publish_asset(
        "Pump Kit Alpha",
        Some("Portable high-pressure pump kit".into()),
        "pump",
        AssetStatus::Available,
        Some("2".into()),
        Some("units".into()),
        Some(org1_entity),
    )
    .await?;
    Ok(tanker)
}

async fn seed_org2(org2: &RdoNode) -> Result<Destination, Box<dyn std::error::Error>> {
    if let Some(drone) = find_local_object(org2, THERMAL_DRONE_LABEL)? {
        return Ok(drone);
    }
    let org2_entity = org2
        .publish_organization("Mountain SAR", Some("Aerial thermal recon & rescue".into()))
        .await?;
    let (drone, _) = org2
        .publish_asset(
            THERMAL_DRONE_LABEL,
            Some("IR quadcopter".into()),
            "drone",
            AssetStatus::Available,
            Some("1".into()),
            Some("unit".into()),
            Some(org2_entity),
        )
        .await?;
    org2.publish_asset(
        "4x4 Ambulance",
        Some("All-terrain medical response vehicle".into()),
        "vehicle",
        AssetStatus::Available,
        Some("1".into()),
        Some("unit".into()),
        Some(org2_entity),
    )
    .await?;
    Ok(drone)
}

async fn seed_org3_mission(org3: &RdoNode) -> Result<Destination, Box<dyn std::error::Error>> {
    if let Some(mission) = find_local_object(org3, FIRE_MISSION_LABEL)? {
        return Ok(mission);
    }
    let org3_entity = org3
        .publish_organization("Incident Command", Some("Unified wildfire command".into()))
        .await?;
    let mission = org3
        .publish_mission(
            FIRE_MISSION_LABEL,
            Some("Sector north wildfire response".into()),
            "MISSION_ACTIVE",
        )
        .await?;
    org3.link_owned_by(mission, org3_entity, FIRE_MISSION_LABEL)
        .await?;
    Ok(mission)
}

fn verify_owner_statement(
    node: &RdoNode,
    object: &Destination,
    expected_owner: Destination,
    object_label: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let record = node
        .record(object)?
        .ok_or_else(|| std::io::Error::other(format!("missing replica for {object_label}")))?;
    let actual_owner = record.statement().map(|stmt| stmt.twin().hash());
    if actual_owner != Some(expected_owner) {
        return Err(std::io::Error::other(format!(
            "OwnerStatement mismatch for {object_label}: expected {}, got {actual_owner:?}",
            twin_iri(&expected_owner)
        ))
        .into());
    }
    Ok(())
}

async fn ensure_assignment(
    org3: &RdoNode,
    asset: Destination,
    mission: Destination,
    asset_label: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    if has_assignment(org3, &asset, &mission)? {
        return Ok(());
    }
    let (rel_dest, deliveries) = org3.assign_asset(asset, mission).await?;
    if !deliveries
        .iter()
        .any(|d| d.error.is_none() && d.kept.contains(&rel_dest))
    {
        return Err(std::io::Error::other(format!(
            "cross-owner AssignedAsset for {asset_label} was not accepted: {deliveries:?}"
        ))
        .into());
    }
    Ok(())
}

async fn start_demo(data_dir: Option<PathBuf>) -> Result<DemoState, Box<dyn std::error::Error>> {
    let (root_dir, temp_dir) = if let Some(dir) = data_dir {
        std::fs::create_dir_all(&dir)?;
        (dir, None)
    } else {
        let dir = create_demo_temp_dir()?;
        (dir.clone(), Some(dir))
    };

    let (relay, hub) = start_relay().await?;

    // Start all 3 nodes BEFORE publishing so announce subscriptions are live.
    let org1 = RdoNode::start(demo_node_config(
        "Forestry Dept",
        &root_dir.join("org1"),
        &hub,
    ))
    .await?;
    let org2 = RdoNode::start(demo_node_config(
        "Mountain SAR",
        &root_dir.join("org2"),
        &hub,
    ))
    .await?;
    let org3 = RdoNode::start(demo_node_config(
        "Incident Command",
        &root_dir.join("org3"),
        &hub,
    ))
    .await?;

    // Closed-Fabric membership: Twin public identities only (zero pre-shared object hashes).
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

    // Wait for TCP links to the local relay to establish.
    tokio::time::sleep(Duration::from_secs(1)).await;

    let tanker = seed_org1(&org1).await?;
    let drone = seed_org2(&org2).await?;
    let mission = seed_org3_mission(&org3).await?;

    wait_for_discovered(&org3, EXPECTED_FOREIGN_OBJECTS, DEMO_TIMEOUT).await?;
    let report = org3.refresh_foreign_objects().await?;
    if report.failed > 0 {
        return Err(std::io::Error::other(format!(
            "initial foreign refresh had failures: {report:?}"
        ))
        .into());
    }

    verify_owner_statement(&org3, &tanker, org1.twin_id(), WATER_TANKER_LABEL)?;
    verify_owner_statement(&org3, &drone, org2.twin_id(), THERMAL_DRONE_LABEL)?;

    // Pre-assign Water Tanker #1 only; leave Thermal Drone (and Pump Kit Alpha / 4x4 Ambulance)
    // unassigned so operators can connect them interactively from Dafrion Studio.
    ensure_assignment(&org3, tanker, mission, WATER_TANKER_LABEL).await?;

    Ok(DemoState {
        org1,
        org2,
        org3: Arc::new(org3),
        tanker,
        drone,
        mission,
        refresh_lock: Mutex::new(()),
        relay,
        temp_dir,
    })
}

fn print_demo_banner(listen: &str, demo: &DemoState) {
    let base_url = format!("http://{listen}");
    println!("============================================================");
    println!("  R3AKT RDO Demo: Fire in the Woods (closed-Fabric, 3 twins)");
    println!("============================================================");
    println!("  org1-forestry     : {}", twin_iri(&demo.org1.twin_id()));
    println!("  org2-sar          : {}", twin_iri(&demo.org2.twin_id()));
    println!("  org3-incident-cmd : {}", twin_iri(&demo.org3.twin_id()));
    println!(
        "  Water Tanker #1   : {} (pre-assigned)",
        object_iri(&demo.tanker)
    );
    println!(
        "  Thermal Drone     : {} (unassigned; ready to assign from Studio)",
        object_iri(&demo.drone)
    );
    println!("  Fire in the Woods : {}", object_iri(&demo.mission));
    println!("------------------------------------------------------------");
    println!("  Snapshot URL      : {base_url}/v1/rdo/snapshot");
    println!("  Dafrion Studio    : dafrion-studio --rdo-snapshot {base_url}");
    println!("------------------------------------------------------------");
    println!("  Control Endpoints :");
    println!("    GET  {base_url}/healthz");
    println!("    GET  {base_url}/v1/rdo/snapshot");
    println!("    POST {base_url}/v1/rdo/objects");
    println!("    POST {base_url}/v1/rdo/objects/update");
    println!("    POST {base_url}/v1/rdo/objects/withdraw");
    println!("    POST {base_url}/v1/rdo/relationships");
    println!("    POST {base_url}/v1/rdo/relationships/withdraw");
    println!("    POST {base_url}/v1/demo/maintenance");
    println!("    POST {base_url}/v1/demo/withdraw");
    println!(
        "  Auto-refresh      : every {}s on org3-incident-cmd",
        DEMO_REFRESH_INTERVAL.as_secs()
    );
    println!("============================================================");
}

fn spawn_demo_refresh_task(demo: Arc<DemoState>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(DEMO_REFRESH_INTERVAL);
        interval.tick().await;
        loop {
            interval.tick().await;
            let _guard = demo.refresh_lock.lock().await;
            if let Err(err) = demo.org3.refresh_foreign_objects().await {
                eprintln!("periodic org3 refresh error: {err}");
            }
        }
    })
}

async fn run_server(listener: TcpListener, state: Arc<AppState>) {
    loop {
        tokio::select! {
            accept = listener.accept() => {
                match accept {
                    Ok((stream, _)) => {
                        let state = Arc::clone(&state);
                        tokio::spawn(async move {
                            handle_connection(stream, state).await;
                        });
                    }
                    Err(err) => {
                        eprintln!("accept error: {err}");
                        break;
                    }
                }
            }
            _ = tokio::signal::ctrl_c() => {
                break;
            }
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = parse_args().map_err(std::io::Error::other)?;

    if args.show_public_key {
        let public_key = load_or_create_public_key_hex(&args).map_err(std::io::Error::other)?;
        println!("{public_key}");
        return Ok(());
    }

    if args.demo {
        let listen = args
            .listen
            .unwrap_or_else(|| String::from(DEFAULT_DEMO_LISTEN));
        validate_loopback_listen(&listen).map_err(std::io::Error::other)?;
        let listener = TcpListener::bind(&listen).await?;
        let demo = Arc::new(start_demo(args.data_dir).await?);
        print_demo_banner(&listen, &demo);
        let refresh_task = spawn_demo_refresh_task(Arc::clone(&demo));

        run_server(listener, AppState::new(Source::Demo(Arc::clone(&demo)))).await;

        refresh_task.abort();
        let _ = refresh_task.await;
        if let Ok(demo) = Arc::try_unwrap(demo) {
            let temp_dir = demo.temp_dir;
            demo.org1.stop().await;
            demo.org2.stop().await;
            if let Ok(org3) = Arc::try_unwrap(demo.org3) {
                org3.stop().await;
            }
            drop(demo.relay);
            if let Some(dir) = temp_dir {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        return Ok(());
    }

    let (listen, config) = resolve_single_config(&args).map_err(std::io::Error::other)?;
    let backbone_desc = config.hub_addr.as_deref().unwrap_or("none").to_owned();
    let refresh_desc = config
        .refresh_interval
        .map_or_else(|| String::from("off"), |d| format!("{}s", d.as_secs()));
    let fetch_on_announce = config.fetch_on_announce;
    let peer_count = config.peers.len();

    let listener = TcpListener::bind(&listen).await?;
    let node = Arc::new(RdoNode::start(config).await?);
    println!(
        "r3akt-rdo-sidecar started: label=\"{}\" twin_id={} public_key={} listen=http://{listen} backbone={backbone_desc} refresh={refresh_desc} fetch_on_announce={fetch_on_announce} peers={peer_count}",
        node.label(),
        twin_iri(&node.twin_id()),
        node.public_key_hex()
    );

    run_server(listener, AppState::new(Source::Single(Arc::clone(&node)))).await;

    if let Ok(node) = Arc::try_unwrap(node) {
        node.stop().await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3akt_rdo_adapter::{
        MultiTwinSnapshot, ROLE_OWNED_ENTITY, ROLE_OWNER_ORGANIZATION, TYPE_OWNED_BY,
    };

    async fn send_http_request(
        state: Arc<AppState>,
        method: &str,
        path: &str,
        body: &str,
    ) -> String {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind test listener");
        let addr = listener.local_addr().expect("local addr");
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept");
            handle_connection(stream, state).await;
        });

        let mut client = TcpStream::connect(addr).await.expect("connect");
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        client.write_all(req.as_bytes()).await.expect("write req");
        let mut response = String::new();
        client
            .read_to_string(&mut response)
            .await
            .expect("read resp");
        server.await.expect("server task");
        response
    }

    fn split_status_and_body(response: &str) -> (&str, &str) {
        let (head, body) = response.split_once("\r\n\r\n").expect("http response");
        let status = head.lines().next().expect("status line");
        (status, body)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn relationship_create_and_withdraw_return_without_blocking_on_refresh_or_outbox() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (relay, _hub) = start_relay().await.expect("start relay");

        let make_cfg = |label: &str, name: &str| {
            let mut cfg = RdoNodeConfig::new(label, dir.path().join(name));
            cfg.timeout = DEMO_TIMEOUT;
            cfg
        };

        // No hub_addr configured on org3, so deliver_outbox() cannot reach any remote peer
        // and would stall for DEMO_TIMEOUT (30s) if awaited synchronously.
        let org1 = RdoNode::start(make_cfg("org1", "org1"))
            .await
            .expect("start org1");
        let org2 = RdoNode::start(make_cfg("org2", "org2"))
            .await
            .expect("start org2");
        let org3 = Arc::new(
            RdoNode::start(make_cfg("org3", "org3"))
                .await
                .expect("start org3"),
        );
        let mission = org3
            .publish_mission("Fire in the Woods", None, "MISSION_ACTIVE")
            .await
            .expect("publish mission");
        let foreign_asset = [0x42u8; 16];

        let demo = Arc::new(DemoState {
            org1,
            org2,
            org3,
            tanker: foreign_asset,
            drone: [0x43u8; 16],
            mission,
            refresh_lock: Mutex::new(()),
            relay,
            temp_dir: None,
        });
        let state = AppState::new(Source::Demo(Arc::clone(&demo)));

        // Hold refresh_lock for the entire test to prove POST endpoints do not wait on it.
        let _refresh_guard = demo.refresh_lock.lock().await;

        let create_body = serde_json::json!({
            "type_iri": TYPE_ASSIGNED_ASSET,
            "source": object_iri(&foreign_asset),
            "destination": object_iri(&mission),
        })
        .to_string();

        let started = Instant::now();
        let create_resp = send_http_request(
            Arc::clone(&state),
            "POST",
            "/v1/rdo/relationships",
            &create_body,
        )
        .await;
        let create_elapsed = started.elapsed();
        assert!(
            create_elapsed < Duration::from_secs(3),
            "POST /v1/rdo/relationships took too long: {create_elapsed:?}"
        );
        let (status, body) = split_status_and_body(&create_resp);
        assert_eq!(
            status, "HTTP/1.1 201 Created",
            "unexpected response: {body}"
        );
        let created: serde_json::Value = serde_json::from_str(body).expect("json body");
        let rel_iri = created["iri"].as_str().expect("iri").to_owned();

        // Snapshot must immediately include the newly created relationship.
        let snap_resp = send_http_request(Arc::clone(&state), "GET", "/v1/rdo/snapshot", "").await;
        let (status, body) = split_status_and_body(&snap_resp);
        assert_eq!(status, "HTTP/1.1 200 OK");
        let snap: MultiTwinSnapshot = serde_json::from_str(body).expect("snapshot json");
        let rel = snap
            .relationships
            .iter()
            .find(|r| r.iri == rel_iri)
            .expect("created relationship must appear immediately in snapshot");
        assert!(!rel.withdrawn);

        // Withdraw immediately while the background deliver_outbox() from create is still running.
        let withdraw_body = serde_json::json!({ "iri": rel_iri }).to_string();
        let started = Instant::now();
        let withdraw_resp = send_http_request(
            Arc::clone(&state),
            "POST",
            "/v1/rdo/relationships/withdraw",
            &withdraw_body,
        )
        .await;
        let withdraw_elapsed = started.elapsed();
        assert!(
            withdraw_elapsed < Duration::from_secs(3),
            "POST /v1/rdo/relationships/withdraw took too long: {withdraw_elapsed:?}"
        );
        let (status, body) = split_status_and_body(&withdraw_resp);
        assert_eq!(status, "HTTP/1.1 200 OK", "unexpected response: {body}");

        // Snapshot must immediately show the relationship as withdrawn.
        let snap_resp = send_http_request(state, "GET", "/v1/rdo/snapshot", "").await;
        let (status, body) = split_status_and_body(&snap_resp);
        assert_eq!(status, "HTTP/1.1 200 OK");
        let snap: MultiTwinSnapshot = serde_json::from_str(body).expect("snapshot json");
        let rel = snap
            .relationships
            .iter()
            .find(|r| r.iri == rel_iri)
            .expect("withdrawn relationship must still appear in snapshot");
        assert!(rel.withdrawn);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn seed_org3_mission_links_mission_owned_by_incident_command() {
        let dir = tempfile::tempdir().expect("tempdir");
        let org3 = RdoNode::start(RdoNodeConfig::new("Incident Command", dir.path()))
            .await
            .expect("start org3");

        let mission = seed_org3_mission(&org3).await.expect("seed org3 mission");
        let org3_entity = find_local_object(&org3, "Incident Command")
            .expect("lookup org3 entity")
            .expect("Incident Command organization must exist");

        let snap = org3.snapshot().expect("snapshot");
        let mission_iri = object_iri(&mission);
        let org_iri = object_iri(&org3_entity);
        let rel = snap
            .relationships
            .iter()
            .find(|r| {
                r.type_iri == TYPE_OWNED_BY && r.source == mission_iri && r.destination == org_iri
            })
            .expect("Mission -> Incident Command OwnedBy relationship must exist");
        assert_eq!(rel.source_role, ROLE_OWNED_ENTITY);
        assert_eq!(rel.destination_role, ROLE_OWNER_ORGANIZATION);
        assert!(!rel.withdrawn);

        org3.stop().await;
    }

    async fn post_json(
        state: &Arc<AppState>,
        path: &str,
        payload: serde_json::Value,
    ) -> (String, String) {
        let resp = send_http_request(Arc::clone(state), "POST", path, &payload.to_string()).await;
        let (status, body) = split_status_and_body(&resp);
        (status.to_owned(), body.to_owned())
    }

    async fn fetch_snapshot(state: &Arc<AppState>) -> MultiTwinSnapshot {
        let resp = send_http_request(Arc::clone(state), "GET", "/v1/rdo/snapshot", "").await;
        let (status, body) = split_status_and_body(&resp);
        assert_eq!(status, "HTTP/1.1 200 OK");
        serde_json::from_str(body).expect("snapshot json")
    }

    async fn seed_crud_entities(state: &Arc<AppState>) -> (String, String, String, String, String) {
        let (status, body) = post_json(
            state,
            "/v1/rdo/objects",
            serde_json::json!({
                "type_iri": TYPE_ORGANIZATION,
                "name": "Incident Command",
                "description": "Local command org"
            }),
        )
        .await;
        assert_eq!(status, "HTTP/1.1 201 Created", "unexpected: {body}");
        let org_iri = serde_json::from_str::<serde_json::Value>(&body).expect("org json")["iri"]
            .as_str()
            .expect("org iri")
            .to_owned();

        let (status, body) = post_json(
            state,
            "/v1/rdo/objects",
            serde_json::json!({
                "type_iri": TYPE_ASSET,
                "name": "Command Radio",
                "description": "VHF base station",
                "quantity": "2",
                "unit": "units"
            }),
        )
        .await;
        assert_eq!(status, "HTTP/1.1 201 Created", "unexpected: {body}");
        let asset_json: serde_json::Value = serde_json::from_str(&body).expect("asset json");
        let asset_iri = asset_json["iri"].as_str().expect("asset iri").to_owned();
        let asset_owned_by = asset_json["owned_by_iri"]
            .as_str()
            .expect("asset owned_by_iri")
            .to_owned();

        let (status, body) = post_json(
            state,
            "/v1/rdo/objects",
            serde_json::json!({
                "type_iri": TYPE_MISSION,
                "name": "Sector Bravo Recon",
                "description": "Check ridge line"
            }),
        )
        .await;
        assert_eq!(status, "HTTP/1.1 201 Created", "unexpected: {body}");
        let mission_json: serde_json::Value = serde_json::from_str(&body).expect("mission json");
        let mission_iri = mission_json["iri"]
            .as_str()
            .expect("mission iri")
            .to_owned();
        let mission_owned_by = mission_json["owned_by_iri"]
            .as_str()
            .expect("mission owned_by_iri")
            .to_owned();

        (
            org_iri,
            asset_iri,
            asset_owned_by,
            mission_iri,
            mission_owned_by,
        )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn object_crud_create_update_withdraw_lifecycle() {
        let dir = tempfile::tempdir().expect("tempdir");
        let node = Arc::new(
            RdoNode::start(RdoNodeConfig::new("Incident Command", dir.path()))
                .await
                .expect("start node"),
        );
        let state = AppState::new(Source::Single(Arc::clone(&node)));

        let (org_iri, asset_iri, asset_owned_by, mission_iri, mission_owned_by) =
            seed_crud_entities(&state).await;

        let snap = fetch_snapshot(&state).await;
        let asset_obj = snap
            .local_twin
            .objects
            .iter()
            .find(|o| o.iri == asset_iri)
            .expect("asset in snapshot");
        assert_eq!(asset_obj.properties["asset_type"], "equipment");
        assert_eq!(asset_obj.properties["asset_status"], "AVAILABLE");
        assert!(snap.local_twin.objects.iter().any(|o| {
            o.iri == mission_iri && o.properties["mission_status"] == "MISSION_ACTIVE"
        }));
        assert!(snap.relationships.iter().any(|r| {
            r.iri == asset_owned_by
                && r.type_iri == TYPE_OWNED_BY
                && r.source == asset_iri
                && r.destination == org_iri
        }));
        assert!(snap.relationships.iter().any(|r| {
            r.iri == mission_owned_by
                && r.type_iri == TYPE_OWNED_BY
                && r.source == mission_iri
                && r.destination == org_iri
        }));

        let (status, body) = post_json(
            &state,
            "/v1/rdo/objects/update",
            serde_json::json!({
                "iri": asset_iri,
                "properties": {
                    "name": "Command Radio Alpha",
                    "description": "Upgraded repeater",
                    "asset_status": "MAINTENANCE"
                }
            }),
        )
        .await;
        assert_eq!(status, "HTTP/1.1 200 OK", "unexpected: {body}");
        let snap = fetch_snapshot(&state).await;
        let asset_obj = snap
            .local_twin
            .objects
            .iter()
            .find(|o| o.iri == asset_iri)
            .expect("updated asset");
        assert_eq!(asset_obj.label, "Command Radio Alpha");
        assert_eq!(asset_obj.properties["description"], "Upgraded repeater");
        assert_eq!(asset_obj.properties["asset_status"], "MAINTENANCE");

        let (bad_status, _) = post_json(
            &state,
            "/v1/rdo/objects/update",
            serde_json::json!({ "iri": asset_iri, "properties": { "asset_status": "INVALID" } }),
        )
        .await;
        assert_eq!(bad_status, "HTTP/1.1 400 Bad Request");
        let (rel_status, _) = post_json(
            &state,
            "/v1/rdo/objects/update",
            serde_json::json!({ "iri": asset_owned_by, "properties": { "name": "Nope" } }),
        )
        .await;
        assert_eq!(rel_status, "HTTP/1.1 400 Bad Request");

        let (status, body) = post_json(
            &state,
            "/v1/rdo/objects/withdraw",
            serde_json::json!({ "iri": asset_iri }),
        )
        .await;
        assert_eq!(status, "HTTP/1.1 200 OK", "unexpected: {body}");
        let snap = fetch_snapshot(&state).await;
        let asset_obj = snap
            .local_twin
            .objects
            .iter()
            .find(|o| o.iri == asset_iri)
            .expect("withdrawn asset");
        assert!(asset_obj.withdrawn);
        assert_eq!(asset_obj.label, "Command Radio Alpha");

        drop(state);
        if let Ok(n) = Arc::try_unwrap(node) {
            n.stop().await;
        }
    }

    async fn setup_replicated_foreign_tanker(
        dir: &Path,
        hub: &str,
    ) -> (RdoNode, Arc<RdoNode>, Destination, rdo_core::Digest) {
        let make_cfg = |label: &str, name: &str| {
            let mut cfg = RdoNodeConfig::new(label, dir.join(name));
            cfg.hub_addr = Some(hub.to_owned());
            cfg.timeout = Duration::from_secs(10);
            cfg.fetch_on_announce = true;
            cfg
        };
        let owner = RdoNode::start(make_cfg("Forestry Dept", "owner"))
            .await
            .expect("start owner");
        let node = Arc::new(
            RdoNode::start(make_cfg("Incident Command", "observer"))
                .await
                .expect("start node"),
        );
        owner
            .allow_peer(node.twin_public_identity(), Some(node.label()))
            .expect("owner allow observer");
        node.allow_peer(owner.twin_public_identity(), Some(owner.label()))
            .expect("observer allow owner");

        tokio::time::sleep(Duration::from_secs(1)).await;

        let (tanker, _) = owner
            .publish_asset(
                "Water Tanker #1",
                Some("5000L fire water tanker".into()),
                "water_tanker",
                AssetStatus::Available,
                Some("5000".into()),
                Some("liters".into()),
                None,
            )
            .await
            .expect("publish tanker");
        let rev_before = owner
            .record(&tanker)
            .expect("owner read tanker")
            .expect("tanker exists")
            .revision()
            .id;

        let deadline = Instant::now() + Duration::from_secs(15);
        while node
            .record(&tanker)
            .expect("observer read tanker")
            .is_none()
        {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for observer to replicate {}",
                object_iri(&tanker)
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        (owner, node, tanker, rev_before)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn object_validation_methods_and_sovereignty_guards() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (_relay, hub) = start_relay().await.expect("start relay");
        let (owner, node, tanker, rev_before) =
            setup_replicated_foreign_tanker(dir.path(), &hub).await;
        let foreign_iri = object_iri(&tanker);
        let state = AppState::new(Source::Single(Arc::clone(&node)));

        for path in [
            "/v1/rdo/objects",
            "/v1/rdo/objects/update",
            "/v1/rdo/objects/withdraw",
        ] {
            let resp = send_http_request(Arc::clone(&state), "GET", path, "").await;
            assert_eq!(
                split_status_and_body(&resp).0,
                "HTTP/1.1 405 Method Not Allowed",
                "path {path}"
            );
        }

        for payload in [
            serde_json::json!({ "type_iri": "urn:example#Bogus", "name": "Nope" }),
            serde_json::json!({ "type_iri": TYPE_ASSET, "name": "   " }),
            serde_json::json!({ "type_iri": TYPE_ASSET, "name": "Bad", "asset_status": "BOGUS" }),
        ] {
            let (status, _) = post_json(&state, "/v1/rdo/objects", payload).await;
            assert_eq!(status, "HTTP/1.1 400 Bad Request");
        }

        let unknown_iri = object_iri(&[0x77u8; 16]);
        for (path, payload) in [
            (
                "/v1/rdo/objects/update",
                serde_json::json!({ "iri": unknown_iri, "properties": { "name": "X" } }),
            ),
            (
                "/v1/rdo/objects/withdraw",
                serde_json::json!({ "iri": unknown_iri }),
            ),
        ] {
            let (status, _) = post_json(&state, path, payload).await;
            assert_eq!(status, "HTTP/1.1 404 Not Found");
        }

        let rejected_before = owner.rejected_writes_count();
        for (i, (path, payload)) in [
            (
                "/v1/rdo/objects/update",
                serde_json::json!({ "iri": foreign_iri, "properties": { "asset_status": "LOST" } }),
            ),
            (
                "/v1/rdo/objects/withdraw",
                serde_json::json!({ "iri": foreign_iri }),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let (status, body) = post_json(&state, path, payload).await;
            assert_eq!(status, "HTTP/1.1 403 Forbidden", "unexpected: {body}");
            let json: serde_json::Value = serde_json::from_str(&body).expect("json");
            assert_eq!(json["status"], "NOT_AUTHORIZED");
            assert_eq!(json["iri"], foreign_iri);
            assert_eq!(
                owner.rejected_writes_count(),
                rejected_before + u64::try_from(i + 1).expect("small count")
            );
        }

        let owner_after = owner
            .record(&tanker)
            .expect("owner read tanker after")
            .expect("tanker still exists");
        assert_eq!(owner_after.revision().id, rev_before);
        assert!(!owner_after.revision().is_withdrawal());
        let owner_snap = owner
            .object_snapshot(&tanker)
            .expect("owner snapshot")
            .expect("tanker snapshot");
        assert_eq!(owner_snap.properties["asset_status"], "AVAILABLE");
        assert!(!owner_snap.withdrawn);

        drop(state);
        if let Ok(n) = Arc::try_unwrap(node) {
            n.stop().await;
        }
        owner.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn identity_endpoint_returns_twin_id_label_and_public_key() {
        let dir = tempfile::tempdir().expect("tempdir");
        let node = Arc::new(
            RdoNode::start(RdoNodeConfig::new("Forestry Dept", dir.path()))
                .await
                .expect("start node"),
        );
        let expected_twin_id = twin_iri(&node.twin_id());
        let expected_pub = node.public_key_hex();
        let state = AppState::new(Source::Single(Arc::clone(&node)));

        let resp = send_http_request(Arc::clone(&state), "GET", "/v1/rdo/identity", "").await;
        let (status, body) = split_status_and_body(&resp);
        assert_eq!(status, "HTTP/1.1 200 OK");
        let json: serde_json::Value = serde_json::from_str(body).expect("identity json");
        assert_eq!(json["twin_id"], expected_twin_id);
        assert_eq!(json["label"], "Forestry Dept");
        assert_eq!(json["public_key"], expected_pub);
        assert_eq!(expected_pub.len(), 128);

        let post_resp = send_http_request(Arc::clone(&state), "POST", "/v1/rdo/identity", "").await;
        assert_eq!(
            split_status_and_body(&post_resp).0,
            "HTTP/1.1 405 Method Not Allowed"
        );

        drop(state);
        if let Ok(n) = Arc::try_unwrap(node) {
            n.stop().await;
        }
    }

    #[test]
    fn config_flag_and_show_public_key_persist_identity() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cfg_path = dir.path().join("forestry.json");
        let data_dir = dir.path().join("data");
        let peer_hex = hex::encode([0xCD; 64]);
        let cfg_json = serde_json::json!({
            "name": "Forestry Dept",
            "data_dir": data_dir,
            "listen": "127.0.0.1:8091",
            "backbone": "127.0.0.1:4242",
            "refresh_interval_secs": 15,
            "fetch_on_announce": true,
            "peers": [{ "name": "SAR", "public_key": peer_hex }]
        })
        .to_string();
        std::fs::write(&cfg_path, cfg_json).expect("write config");

        let args = parse_args_from([
            String::from("--config"),
            cfg_path.display().to_string(),
            String::from("--show-public-key"),
        ])
        .expect("parse args");
        let key_1 = load_or_create_public_key_hex(&args).expect("first show-public-key");
        let key_2 = load_or_create_public_key_hex(&args).expect("second show-public-key");
        assert_eq!(key_1.len(), 128);
        assert_eq!(key_1, key_2);

        let override_args = parse_args_from([
            String::from("--config"),
            cfg_path.display().to_string(),
            String::from("--listen"),
            String::from("127.0.0.1:9091"),
            String::from("--refresh-interval-secs"),
            String::from("0"),
            String::from("--no-fetch-on-announce"),
        ])
        .expect("parse override args");
        let (listen, node_cfg) = resolve_single_config(&override_args).expect("resolve config");
        assert_eq!(listen, "127.0.0.1:9091");
        assert_eq!(node_cfg.label, "Forestry Dept");
        assert!(node_cfg.refresh_interval.is_none());
        assert!(!node_cfg.fetch_on_announce);

        let bad_listen = parse_args_from([
            String::from("--config"),
            cfg_path.display().to_string(),
            String::from("--listen"),
            String::from("0.0.0.0:8091"),
        ])
        .expect("parse bad listen args");
        assert!(resolve_single_config(&bad_listen).is_err());

        assert!(
            parse_args_from([
                String::from("--demo"),
                String::from(DEMO_NAME),
                String::from("--show-public-key"),
            ])
            .is_err()
        );
    }
}
