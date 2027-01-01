//! HTTP/1.1 sidecar serving `/healthz`, `/v1/rdo/identity`, `/v1/rdo/snapshot`,
//! and object/relationship mutation endpoints from a single [`RdoNode`].

use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use r3akt_rdo_adapter::{
    AdapterError, AssetStatus, DEFAULT_LISTEN, DEFAULT_PASSPHRASE_ENV,
    DEFAULT_REFRESH_INTERVAL_SECS, EntityUpdate, KeyStore, RdoNode, RdoNodeConfig, TYPE_ASSET,
    TYPE_ASSIGNED_ASSET, TYPE_MISSION, TYPE_ORGANIZATION, TwinConfig, object_iri, parse_object_iri,
    parse_public_identity_hex, twin_iri, validate_loopback_listen,
};
use rdo_core::{Destination, OpResult, PublicIdentity, Status};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const DEFAULT_DATA_DIR: &str = "./rdo-data";
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024;

struct Args {
    config_path: Option<PathBuf>,
    show_public_key: bool,
    listen: Option<String>,
    data_dir: Option<PathBuf>,
    label: Option<String>,
    hub: Option<String>,
    network_name: Option<String>,
    network_passphrase_env: Option<String>,
    peers: Vec<PublicIdentity>,
    refresh_interval_secs: Option<u64>,
    no_fetch_on_announce: bool,
}

struct AppState {
    node: Arc<RdoNode>,
    served: ServedSnapshot,
}

impl AppState {
    fn new(node: Arc<RdoNode>) -> Arc<Self> {
        Arc::new(Self {
            node,
            served: StdMutex::new(None),
        })
    }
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
    let mut network_name: Option<String> = None;
    let mut network_passphrase_env: Option<String> = None;
    let mut peers = Vec::new();
    let mut refresh_interval_secs: Option<u64> = None;
    let mut no_fetch_on_announce = false;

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
            "--network-name" => {
                network_name = Some(iter.next().ok_or("missing value for --network-name")?);
            }
            "--network-passphrase-env" => {
                network_passphrase_env = Some(
                    iter.next()
                        .ok_or("missing value for --network-passphrase-env")?,
                );
            }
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
            "--peer-pub" => {
                let raw = iter.next().ok_or("missing value for --peer-pub")?;
                let peer = parse_public_identity_hex(&raw)
                    .map_err(|err| format!("invalid --peer-pub: {err}"))?;
                peers.push(peer);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    Ok(Args {
        config_path,
        show_public_key,
        listen,
        data_dir,
        label,
        hub,
        network_name,
        network_passphrase_env,
        peers,
        refresh_interval_secs,
        no_fetch_on_announce,
    })
}

fn read_non_empty_env<F>(var_name: &str, get_env: &F) -> Result<String, String>
where
    F: Fn(&str) -> Result<String, std::env::VarError>,
{
    let var_name = var_name.trim();
    if var_name.is_empty() {
        return Err(String::from("--network-passphrase-env must not be empty"));
    }
    let val = get_env(var_name).map_err(|_| {
        format!("environment variable '{var_name}' for IFAC passphrase is not set or invalid UTF-8")
    })?;
    if val.trim().is_empty() {
        return Err(format!(
            "environment variable '{var_name}' for IFAC passphrase must not be empty"
        ));
    }
    Ok(val)
}

fn resolve_single_config(args: &Args) -> Result<(String, RdoNodeConfig), String> {
    resolve_single_config_with(args, |name| std::env::var(name))
}

fn resolve_single_config_with<F>(args: &Args, get_env: F) -> Result<(String, RdoNodeConfig), String>
where
    F: Fn(&str) -> Result<String, std::env::VarError>,
{
    let (mut listen, mut config) = if let Some(path) = &args.config_path {
        let mut file_cfg =
            TwinConfig::from_file(path).map_err(|err| format!("failed to load config: {err}"))?;
        if let Some(override_env) = &args.network_passphrase_env {
            file_cfg.network_passphrase = None;
            file_cfg.network_passphrase_env = Some(override_env.clone());
        }
        if let Some(override_name) = &args.network_name {
            file_cfg.network_name = Some(override_name.clone());
        }
        let node_cfg = file_cfg
            .to_node_config_with_env(&get_env)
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
        if let Some(override_name) = &args.network_name {
            if override_name.trim().is_empty() {
                return Err(String::from("--network-name must not be empty"));
            }
            node_cfg.network_name = Some(override_name.clone());
        }
        if let Some(env_var) = &args.network_passphrase_env {
            node_cfg.network_passphrase = Some(read_non_empty_env(env_var, &get_env)?);
        }
        (String::from(DEFAULT_LISTEN), node_cfg)
    };

    if args.network_passphrase_env.is_none() && config.network_passphrase.is_none() {
        match get_env(DEFAULT_PASSPHRASE_ENV) {
            Ok(val) => {
                if val.trim().is_empty() {
                    return Err(format!(
                        "environment variable '{DEFAULT_PASSPHRASE_ENV}' must not be empty when set"
                    ));
                }
                config.network_passphrase = Some(val);
            }
            Err(std::env::VarError::NotPresent) => {}
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err(format!(
                    "environment variable '{DEFAULT_PASSPHRASE_ENV}' must be valid UTF-8"
                ));
            }
        }
    }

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
    let (mut label, mut data_dir) = if let Some(path) = &args.config_path {
        let file_cfg =
            TwinConfig::from_file(path).map_err(|err| format!("failed to load config: {err}"))?;
        (file_cfg.name.trim().to_owned(), file_cfg.data_dir)
    } else {
        (String::from("r3akt-node"), PathBuf::from(DEFAULT_DATA_DIR))
    };
    if let Some(override_dir) = &args.data_dir {
        data_dir.clone_from(override_dir);
    }
    if let Some(override_label) = &args.label {
        label.clone_from(override_label);
    }
    std::fs::create_dir_all(&data_dir)
        .map_err(|err| format!("failed to create data dir: {err}"))?;
    let keys = KeyStore::open_or_create(data_dir.join("keys.db"), &label)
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
        snapshot_response(&state.node, &state.served, known.as_deref())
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
        _ => "UNKNOWN",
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
        // `Error`, and any status that a later Fabric adds.
        _ => (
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

    let node = &state.node;
    let (status, body) = match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/healthz") => ("200 OK", String::from("{\"status\":\"ok\"}")),
        ("GET", "/v1/rdo/identity") => handle_identity(node),
        ("POST", "/v1/rdo/objects") => handle_create_object(Arc::clone(node), &request.body).await,
        ("POST", "/v1/rdo/objects/update") => {
            handle_update_object(Arc::clone(node), &request.body).await
        }
        ("POST", "/v1/rdo/objects/withdraw") => {
            handle_withdraw_object(Arc::clone(node), &request.body).await
        }
        ("POST", "/v1/rdo/relationships") => {
            handle_create_relationship(Arc::clone(node), &request.body).await
        }
        ("POST", "/v1/rdo/relationships/withdraw") => {
            handle_withdraw_relationship(Arc::clone(node), &request.body).await
        }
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
        ) => ("405 Method Not Allowed", json_error("method not allowed")),
        _ => ("404 Not Found", json_error("not found")),
    };

    write_response(&mut stream, status, &body).await;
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

    let (listen, config) = resolve_single_config(&args).map_err(std::io::Error::other)?;
    let backbone_desc = config.hub_addr.as_deref().unwrap_or("none").to_owned();
    let ifac_desc = if config.has_ifac() {
        "enabled"
    } else {
        "disabled"
    };
    let refresh_desc = config
        .refresh_interval
        .map_or_else(|| String::from("off"), |d| format!("{}s", d.as_secs()));
    let fetch_on_announce = config.fetch_on_announce;
    let peer_count = config.peers.len();

    let listener = TcpListener::bind(&listen).await?;
    let node = Arc::new(RdoNode::start(config).await?);
    println!(
        "r3akt-rdo-sidecar started: label=\"{}\" twin_id={} public_key={} listen=http://{listen} backbone={backbone_desc} ifac={ifac_desc} refresh={refresh_desc} fetch_on_announce={fetch_on_announce} peers={peer_count}",
        node.label(),
        twin_iri(&node.twin_id()),
        node.public_key_hex()
    );

    run_server(listener, AppState::new(Arc::clone(&node))).await;

    if let Ok(node) = Arc::try_unwrap(node) {
        node.stop().await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, TcpListener as StdTcpListener};
    use std::path::Path;
    use std::time::Instant;

    use r3akt_rdo_adapter::{MultiTwinSnapshot, TYPE_OWNED_BY};
    use rand_core::OsRng;
    use rns_transport::identity::PrivateIdentity;
    use rns_transport::iface::InterfaceSharedConfig;
    use rns_transport::iface::tcp_server::TcpServer;
    use rns_transport::transport::{Transport, TransportConfig};

    const TEST_TIMEOUT: Duration = Duration::from_secs(30);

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

        // No hub_addr configured on org3, so deliver_outbox() cannot reach any remote peer
        // and would stall for TEST_TIMEOUT (30s) if awaited synchronously.
        let mut cfg = RdoNodeConfig::new("org3", dir.path().join("org3"));
        cfg.timeout = TEST_TIMEOUT;
        let org3 = Arc::new(RdoNode::start(cfg).await.expect("start org3"));
        let mission = org3
            .publish_mission("Fire in the Woods", None, "MISSION_ACTIVE")
            .await
            .expect("publish mission");
        let foreign_asset = [0x42u8; 16];

        let state = AppState::new(Arc::clone(&org3));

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

        if let Ok(n) = Arc::try_unwrap(org3) {
            n.stop().await;
        }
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
        let state = AppState::new(Arc::clone(&node));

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
        let state = AppState::new(Arc::clone(&node));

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
        let state = AppState::new(Arc::clone(&node));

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
    }

    #[test]
    fn ifac_cli_flags_and_default_env_resolve_without_requiring_secret_for_show_key() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cfg_path = dir.path().join("sar.json");
        let data_dir = dir.path().join("data");
        std::fs::write(
            &cfg_path,
            serde_json::json!({
                "name": "Mountain SAR",
                "data_dir": data_dir,
                "backbone": "127.0.0.1:4242",
                "network_name": "rdo-phase1",
                "network_passphrase_env": "UNSET_SAR_PASS"
            })
            .to_string(),
        )
        .expect("write config");

        // --show-public-key must succeed even before the passphrase env var is exported.
        let show_args = parse_args_from([
            String::from("--config"),
            cfg_path.display().to_string(),
            String::from("--show-public-key"),
        ])
        .expect("parse show args");
        assert_eq!(
            load_or_create_public_key_hex(&show_args)
                .expect("show-public-key")
                .len(),
            128
        );

        // CLI --network-name and --network-passphrase-env override config file values.
        let cli_args = parse_args_from([
            String::from("--config"),
            cfg_path.display().to_string(),
            String::from("--network-name"),
            String::from("override-net"),
            String::from("--network-passphrase-env"),
            String::from("CUSTOM_PASS"),
        ])
        .expect("parse cli args");
        let (_, node_cfg) = resolve_single_config_with(&cli_args, |k| {
            if k == "CUSTOM_PASS" {
                Ok(String::from("secret-from-custom"))
            } else {
                Err(std::env::VarError::NotPresent)
            }
        })
        .expect("resolve override");
        assert_eq!(node_cfg.network_name.as_deref(), Some("override-net"));
        assert_eq!(
            node_cfg.network_passphrase.as_deref(),
            Some("secret-from-custom")
        );
        assert!(!format!("{node_cfg:?}").contains("secret-from-custom"));

        // Default RDO_NETWORK_PASSPHRASE env var applies when config omits passphrase.
        let plain_args = parse_args_from([
            String::from("--label"),
            String::from("CLI Twin"),
            String::from("--data-dir"),
            data_dir.display().to_string(),
        ])
        .expect("parse plain args");
        let (_, default_cfg) = resolve_single_config_with(&plain_args, |k| {
            if k == DEFAULT_PASSPHRASE_ENV {
                Ok(String::from("secret-from-default"))
            } else {
                Err(std::env::VarError::NotPresent)
            }
        })
        .expect("resolve default env");
        assert_eq!(
            default_cfg.network_passphrase.as_deref(),
            Some("secret-from-default")
        );
        assert!(!format!("{default_cfg:?}").contains("secret-from-default"));

        // Blank RDO_NETWORK_PASSPHRASE must fail rather than silently running plaintext.
        assert!(
            resolve_single_config_with(&plain_args, |k| {
                if k == DEFAULT_PASSPHRASE_ENV {
                    Ok(String::from("   "))
                } else {
                    Err(std::env::VarError::NotPresent)
                }
            })
            .is_err()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn demo_flag_and_endpoints_are_removed() {
        assert!(
            parse_args_from([String::from("--demo"), String::from("fire-in-the-woods")]).is_err()
        );
        assert!(parse_args_from([String::from("--demo")]).is_err());

        let dir = tempfile::tempdir().expect("tempdir");
        let node = Arc::new(
            RdoNode::start(RdoNodeConfig::new("Incident Command", dir.path()))
                .await
                .expect("start node"),
        );
        let state = AppState::new(Arc::clone(&node));

        for (method, path) in [
            ("POST", "/v1/demo/maintenance"),
            ("GET", "/v1/demo/maintenance"),
            ("POST", "/v1/demo/withdraw"),
            ("GET", "/v1/demo/withdraw"),
        ] {
            let resp = send_http_request(Arc::clone(&state), method, path, "").await;
            assert_eq!(
                split_status_and_body(&resp).0,
                "HTTP/1.1 404 Not Found",
                "{method} {path} must return 404"
            );
        }

        drop(state);
        if let Ok(n) = Arc::try_unwrap(node) {
            n.stop().await;
        }
    }
}
