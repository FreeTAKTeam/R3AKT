//! Drives the client against a stand-in for the `MediaMTX` control API.
#![cfg(feature = "mediamtx")]
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};

use r3akt_video::mediamtx::{MediaMtxClient, ServerSetup, StreamFacts, stream_path};
use serde_json::{Value, json};

#[derive(Default)]
struct Media {
    /// Each configured path with the entry that the list of paths shows for it.
    paths: BTreeMap<String, Value>,
    calls: Vec<String>,
    authorization: BTreeSet<String>,
    refuse: bool,
    /// The answer of the server's own settings.
    config: Value,
}

struct Server {
    address: String,
    media: Arc<Mutex<Media>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let address = format!("http://{}", listener.local_addr().expect("address"));
        let media = Arc::<Mutex<Media>>::default();
        let shared = Arc::clone(&media);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                serve(stream.expect("stream"), &shared);
            }
        });
        Self { address, media }
    }

    fn client(&self) -> MediaMtxClient {
        MediaMtxClient::new(&self.address, "hub-key").expect("client")
    }

    fn media(&self) -> MutexGuard<'_, Media> {
        self.media.lock().expect("media")
    }

    /// The calls that change something, since the last look.
    fn changes(&self) -> Vec<String> {
        let calls = std::mem::take(&mut self.media().calls);
        calls
            .into_iter()
            .filter(|call| !call.starts_with("GET"))
            .collect()
    }
}

fn serve(stream: TcpStream, media: &Mutex<Media>) {
    let mut reader = BufReader::new(stream);
    let mut request = String::new();
    reader.read_line(&mut request).expect("request line");
    let mut length = 0;
    let mut authorization = None;
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).expect("header");
        let Some((name, value)) = header.trim().split_once(": ") else {
            break;
        };
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.parse().expect("length"),
            "authorization" => authorization = Some(value.to_owned()),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).expect("body");

    let mut words = request.split_whitespace();
    let method = words.next().expect("method").to_owned();
    let target = words.next().expect("target").to_owned();
    let (status, answer) = {
        let mut media = media.lock().expect("media");
        media.calls.push(format!("{method} {target}"));
        media.authorization.extend(authorization);
        answer(&mut media, &method, &target, &body)
    };
    let answer = answer.to_string();
    write!(
        reader.get_mut(),
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
        answer.len()
    )
    .expect("answer");
}

fn answer(media: &mut Media, method: &str, target: &str, body: &[u8]) -> (u16, Value) {
    if media.refuse {
        return (500, json!({"error": "refused"}));
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if let Some(name) = path.strip_prefix("/v3/config/paths/add/") {
        assert_eq!(method, "POST");
        let body: Value = serde_json::from_slice(body).expect("body");
        assert_eq!(body, json!({"source": "publisher"}));
        let entry = json!({"name": name, "available": false, "online": false});
        let known = media.paths.insert(name.to_owned(), entry).is_some();
        return (if known { 400 } else { 200 }, json!({}));
    }
    if let Some(name) = path.strip_prefix("/v3/config/paths/delete/") {
        assert_eq!(method, "DELETE");
        let known = media.paths.remove(name).is_some();
        return (if known { 200 } else { 404 }, json!({}));
    }
    assert_eq!(method, "GET");
    match path {
        "/v3/info" => {
            return (
                200,
                json!({"version": "v1.23.0", "started": "2026-12-24T12:00:00Z"}),
            );
        }
        "/v3/config/global/get" => return (200, media.config.clone()),
        _ => {}
    }
    // One item a page, so that every list has to be followed.
    let page: usize = query
        .strip_prefix("page=")
        .and_then(|page| page.parse().ok())
        .expect("page");
    let item = match path {
        "/v3/config/paths/list" => media
            .paths
            .keys()
            .nth(page)
            .map(|name| json!({"name": name})),
        "/v3/paths/list" => media.paths.values().nth(page).cloned(),
        other => panic!("unexpected call {other}"),
    };
    let count = media.paths.len();
    let items: Vec<Value> = item.into_iter().collect();
    (
        200,
        json!({"itemCount": count, "pageCount": count, "items": items}),
    )
}

const ONE: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 1];
const TWO: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 2];

#[test]
fn paths_follow_the_registered_streams() {
    let server = Server::start();
    let client = server.client();
    let other = json!({"name": "someone-else", "available": true});
    server.media().paths.insert("someone-else".into(), other);

    let both = BTreeSet::from([ONE, TWO]);
    assert!(client.sync(&both).expect("sync").is_empty());
    assert_eq!(
        server.changes(),
        [
            "POST /v3/config/paths/add/r3v-0000000000000001",
            "POST /v3/config/paths/add/r3v-0000000000000002"
        ]
    );
    client.sync(&both).expect("sync");
    assert!(server.changes().is_empty(), "nothing left to change");

    client.sync(&BTreeSet::from([TWO])).expect("sync");
    assert_eq!(
        server.changes(),
        ["DELETE /v3/config/paths/delete/r3v-0000000000000001"]
    );
    client.sync(&BTreeSet::new()).expect("sync");
    let left: Vec<String> = server.media().paths.keys().cloned().collect();
    assert_eq!(left, ["someone-else"]);
    // "rch:hub-key" in Base64.
    assert_eq!(
        server.media().authorization,
        BTreeSet::from(["Basic cmNoOmh1Yi1rZXk=".to_owned()])
    );
}

#[test]
fn a_stream_is_readable_when_the_server_says_so() {
    let server = Server::start();
    let client = server.client();
    let streams = BTreeSet::from([ONE, TWO]);
    client.sync(&streams).expect("sync");

    // The newer field wins; `ready` alone comes from an older server.
    for (entry, readable) in [
        (json!({"available": true, "ready": false}), true),
        (json!({"available": false, "ready": true}), false),
        (json!({"ready": true}), true),
        (json!({"ready": false}), false),
    ] {
        let mut entry = entry;
        entry["name"] = json!(stream_path(ONE));
        server.media().paths.insert(stream_path(ONE), entry);
        let expected = if readable { vec![ONE] } else { Vec::new() };
        assert_eq!(
            client
                .sync(&streams)
                .expect("sync")
                .into_keys()
                .collect::<Vec<_>>(),
            expected
        );
    }
    let bare = json!({"name": stream_path(ONE)});
    server.media().paths.insert(stream_path(ONE), bare);
    assert!(client.sync(&streams).is_err(), "an unknown shape is no end");
}

#[test]
fn a_failed_call_is_an_error_without_the_key() {
    let server = Server::start();
    server.media().refuse = true;
    let error = server.client().sync(&BTreeSet::new()).expect_err("refused");
    assert_eq!(error.to_string(), "/v3/config/paths/list: HTTP 500");

    // Nothing listens on port 1.
    let client = MediaMtxClient::new("http://127.0.0.1:1", "hub-key").expect("client");
    let error = client.sync(&BTreeSet::new()).expect_err("no server");
    assert!(!format!("{error} {error:?}").contains("hub-key"));
}

/// The entry is what `MediaMTX` 1.23.0 answers for an RTMP publisher.
#[test]
fn a_live_stream_comes_with_its_facts() {
    let server = Server::start();
    let client = server.client();
    let streams = BTreeSet::from([ONE, TWO]);
    client.sync(&streams).expect("sync");
    let entry = json!({
        "name": stream_path(ONE), "confName": stream_path(ONE), "available": true,
        "online": true, "onlineTime": "2026-12-24T12:00:00Z", "recording": true,
        "source": {"type": "rtmpConn", "id": "0b9e8f3c-6c1a-4a57-9d0e-2f6f3f0c9a11"},
        "tracks2": [
            {"codec": "MPEG-4 Audio", "codecProps": {"sampleRate": 48000}},
            {"codec": "H264", "codecProps": {"width": 1280, "height": 720, "profile": "High"}},
            {"codec": "Generic", "codecProps": null},
        ],
        "readerCount": 2, "inboundBytes": 5_000_000_000_u64, "outboundBytes": 9,
    });
    server.media().paths.insert(stream_path(ONE), entry);
    let old = json!({"name": stream_path(TWO), "ready": true, "tracks": ["H264"]});
    server.media().paths.insert(stream_path(TWO), old);

    let live = client.sync(&streams).expect("sync");
    assert_eq!(
        live[&ONE],
        StreamFacts {
            viewers: 2,
            received_bytes: 5_000_000_000,
            recording: true,
            codec: Some("H264".into()),
            size: Some((1280, 720)),
        }
    );
    assert_eq!(live[&TWO], StreamFacts::default(), "an older server");

    let later = json!({"name": stream_path(TWO), "available": true, "readerCount": "many"});
    server.media().paths.insert(stream_path(TWO), later);
    let live = client.sync(&streams).expect("sync");
    assert_eq!(live[&TWO], StreamFacts::default(), "live all the same");
}

#[test]
fn a_server_tells_how_it_is_set_up() {
    let server = Server::start();
    let client = server.client();
    for (method, address, asked) in [
        (
            "http",
            "https://hub.example.org/access",
            Some("https://hub.example.org/access"),
        ),
        ("internal", "https://hub.example.org/access", None),
        ("http", "", None),
    ] {
        server.media().config = json!({
            "rtmp": true, "webrtc": false, "authMethod": method, "authHTTPAddress": address,
        });
        assert_eq!(
            client.setup().expect("setup"),
            ServerSetup {
                version: "v1.23.0".into(),
                rtmp: true,
                webrtc: false,
                access_address: asked.map(str::to_owned),
            }
        );
    }
    assert!(server.changes().is_empty(), "a look changes nothing");
}
