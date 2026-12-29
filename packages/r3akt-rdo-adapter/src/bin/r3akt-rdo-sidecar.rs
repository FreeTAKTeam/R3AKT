//! Minimal HTTP/1.1 sidecar serving `/healthz` and `/v1/rdo/snapshot` from an [`RdoNode`].

use std::path::PathBuf;
use std::sync::Arc;

use r3akt_rdo_adapter::{RdoNode, RdoNodeConfig};
use rdo_core::PublicIdentity;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct Args {
    listen: String,
    data_dir: PathBuf,
    label: String,
    hub: Option<String>,
    peers: Vec<PublicIdentity>,
}

fn parse_args() -> Result<Args, String> {
    let mut listen = String::from("127.0.0.1:8090");
    let mut data_dir = PathBuf::from("./rdo-data");
    let mut label = String::from("r3akt-node");
    let mut hub = None;
    let mut peers = Vec::new();

    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--listen" => listen = iter.next().ok_or("missing value for --listen")?,
            "--data-dir" => {
                data_dir = PathBuf::from(iter.next().ok_or("missing value for --data-dir")?);
            }
            "--label" => label = iter.next().ok_or("missing value for --label")?,
            "--hub" => hub = Some(iter.next().ok_or("missing value for --hub")?),
            "--peer-pub" => {
                let raw = iter.next().ok_or("missing value for --peer-pub")?;
                let bytes =
                    hex::decode(&raw).map_err(|e| format!("invalid --peer-pub hex: {e}"))?;
                let key: [u8; 64] = bytes
                    .try_into()
                    .map_err(|_| String::from("--peer-pub must be 64 bytes (128 hex chars)"))?;
                peers.push(PublicIdentity(key));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    Ok(Args {
        listen,
        data_dir,
        label,
        hub,
        peers,
    })
}

async fn handle_connection(mut stream: TcpStream, node: Arc<RdoNode>) {
    let mut buf = [0u8; 4096];
    let Ok(read) = stream.read(&mut buf).await else {
        return;
    };
    if read == 0 {
        return;
    }
    let request = String::from_utf8_lossy(&buf[..read]);
    let path = request
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/");

    let (status, body) = match path {
        "/healthz" => ("200 OK", String::from("{\"status\":\"ok\"}")),
        "/v1/rdo/snapshot" => match node.snapshot() {
            Ok(snapshot) => match serde_json::to_string(&snapshot) {
                Ok(json) => ("200 OK", json),
                Err(err) => (
                    "500 Internal Server Error",
                    format!("{{\"error\":\"serialization failed: {err}\"}}"),
                ),
            },
            Err(err) => (
                "500 Internal Server Error",
                format!("{{\"error\":\"snapshot failed: {err}\"}}"),
            ),
        },
        _ => ("404 Not Found", String::from("{\"error\":\"not found\"}")),
    };

    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = parse_args().map_err(std::io::Error::other)?;
    let mut config = RdoNodeConfig::new(args.label, args.data_dir);
    config.hub_addr = args.hub;
    config.peers = args.peers;

    let node = Arc::new(RdoNode::start(config).await?);
    let listener = TcpListener::bind(&args.listen).await?;

    loop {
        let (stream, _) = listener.accept().await?;
        let node = Arc::clone(&node);
        tokio::spawn(async move {
            handle_connection(stream, node).await;
        });
    }
}
