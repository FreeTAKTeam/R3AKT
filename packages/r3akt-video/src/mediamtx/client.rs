//! The calls to the control API (v3, with the field names of v1.23.0). They
//! block, so an async program makes them from a blocking thread.
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use thiserror::Error;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use super::{AddressError, USER, control_address, stream_id_from_path, stream_path};

const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RESPONSE_BYTES: u64 = 4 * 1024 * 1024;
/// Far more than a hub registers; it only stops a server that never ends its list.
const MAX_PAGES: u32 = 100;

pub(super) type Response = ureq::http::Response<ureq::Body>;

/// Names the API call, never a key.
#[derive(Debug, Error)]
pub enum MediaMtxError {
    #[error("{call}: {source}")]
    Connection {
        call: String,
        source: Box<ureq::Error>,
    },
    #[error("{call}: HTTP {status}")]
    Refused { call: String, status: u16 },
    #[error("{call}: {reason}")]
    Answer { call: String, reason: String },
}

pub struct MediaMtxClient {
    base: String,
    authorization: String,
    agent: ureq::Agent,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    page_count: u32,
    items: Vec<T>,
}

#[derive(Deserialize)]
struct ConfiguredPath {
    name: String,
}

#[derive(Deserialize)]
struct ActivePath {
    name: String,
    /// Replaces `ready`, which older servers send and newer ones deprecate.
    available: Option<bool>,
    ready: Option<bool>,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

/// Older servers leave some of these out, so none of them is needed.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct ReportedFacts {
    reader_count: u32,
    inbound_bytes: u64,
    recording: bool,
    tracks2: Vec<Track>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Track {
    codec: String,
    codec_props: Option<CodecProps>,
}

#[derive(Deserialize)]
struct CodecProps {
    width: Option<u32>,
    height: Option<u32>,
}

/// What the server says about a stream that can be read. Servers before v1.22.0
/// leave some fields empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamFacts {
    /// Everyone who reads the stream now.
    pub viewers: u32,
    /// Since the publisher connected. A bitrate is the difference between two looks.
    pub received_bytes: u64,
    pub recording: bool,
    pub codec: Option<String>,
    /// Width and height in pixels.
    pub size: Option<(u32, u32)>,
}

impl StreamFacts {
    /// Figures in a form that this client doesn't know stay empty. They are no
    /// reason to lose sight of the stream.
    fn read(entry: Map<String, Value>) -> Self {
        let reported: ReportedFacts =
            serde_json::from_value(Value::Object(entry)).unwrap_or_default();
        let size = |track: &Track| {
            let props = track.codec_props.as_ref()?;
            Some((props.width?, props.height?))
        };
        // Only a picture has a size; the other tracks are sound or data.
        let video = reported.tracks2.iter().find(|track| size(track).is_some());
        Self {
            viewers: reported.reader_count,
            received_bytes: reported.inbound_bytes,
            recording: reported.recording,
            codec: video
                .or(reported.tracks2.first())
                .map(|track| track.codec.clone()),
            size: video.and_then(size),
        }
    }
}

#[derive(Deserialize)]
struct Info {
    version: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GlobalConfig {
    rtmp: bool,
    webrtc: bool,
    auth_method: String,
    #[serde(default, rename = "authHTTPAddress")]
    auth_http_address: String,
}

/// How a server is set up, for a test of its address before a hub uses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerSetup {
    pub version: String,
    /// Publishers can send.
    pub rtmp: bool,
    /// Viewers can watch.
    pub webrtc: bool,
    /// Whom the server asks for access; None when it asks no other program.
    pub access_address: Option<String>,
}

impl MediaMtxClient {
    /// `hub_key` is the key that the hub accepts for the `api` action.
    ///
    /// # Errors
    /// Rejects an address that [`control_address`] rejects.
    pub fn new(address: &str, hub_key: &str) -> Result<Self, AddressError> {
        Ok(Self {
            base: control_address(address)?,
            authorization: authorization(hub_key),
            agent: agent(TIMEOUT),
        })
    }

    /// Reads the server's version.
    ///
    /// # Errors
    /// Fails when the server does not answer or refuses the key.
    pub fn version(&self) -> Result<String, MediaMtxError> {
        self.get::<Info>("/v3/info", "/v3/info")
            .map(|info| info.version)
    }

    /// Reads how the server is set up. Changes nothing.
    ///
    /// # Errors
    /// The same as [`Self::version`].
    pub fn setup(&self) -> Result<ServerSetup, MediaMtxError> {
        let call = "/v3/config/global/get";
        let version = self.version()?;
        let config: GlobalConfig = self.get(call, call)?;
        let asks = config.auth_method == "http" && !config.auth_http_address.is_empty();
        Ok(ServerSetup {
            version,
            rtmp: config.rtmp,
            webrtc: config.webrtc,
            access_address: asks.then_some(config.auth_http_address),
        })
    }

    /// Makes the server's paths match the registered streams, and returns the
    /// streams that can be read now, each with what the server says about it.
    /// Adds what is missing, also after a server restart, and removes the hub's
    /// own paths that no stream has any more: that ends such a stream at once.
    /// Every other path stays as it is.
    ///
    /// # Errors
    /// Fails at the first call that fails. That says nothing about the streams:
    /// treat them as [`crate::MediaState::Unknown`].
    pub fn sync(
        &self,
        streams: &BTreeSet<[u8; 8]>,
    ) -> Result<BTreeMap<[u8; 8], StreamFacts>, MediaMtxError> {
        let configured: BTreeSet<[u8; 8]> = self
            .list::<ConfiguredPath>("/v3/config/paths/list")?
            .iter()
            .filter_map(|path| stream_id_from_path(&path.name))
            .collect();
        for stream_id in streams.difference(&configured) {
            self.add(*stream_id)?;
        }
        for stream_id in configured.difference(streams) {
            self.remove(*stream_id)?;
        }
        self.readable()
    }

    fn readable(&self) -> Result<BTreeMap<[u8; 8], StreamFacts>, MediaMtxError> {
        let call = "/v3/paths/list";
        let mut readable = BTreeMap::new();
        for path in self.list::<ActivePath>(call)? {
            let Some(stream_id) = stream_id_from_path(&path.name) else {
                continue;
            };
            let state = path.available.or(path.ready).ok_or_else(|| {
                let reason = format!("{} has neither 'available' nor 'ready'", path.name);
                answer(call, reason)
            })?;
            if state {
                readable.insert(stream_id, StreamFacts::read(path.rest));
            }
        }
        Ok(readable)
    }

    /// Adds a path that waits for a publisher. Whether to record stays with the
    /// server's own defaults.
    fn add(&self, stream_id: [u8; 8]) -> Result<(), MediaMtxError> {
        let call = format!("/v3/config/paths/add/{}", stream_path(stream_id));
        let response = self
            .agent
            .post(format!("{}{call}", self.base))
            .header("Authorization", &self.authorization)
            .header("Content-Type", "application/json")
            .send(json!({"source": "publisher"}).to_string().as_bytes());
        accepted(&call, response).map(|_| ())
    }

    fn remove(&self, stream_id: [u8; 8]) -> Result<(), MediaMtxError> {
        let call = format!("/v3/config/paths/delete/{}", stream_path(stream_id));
        let response = self
            .agent
            .delete(format!("{}{call}", self.base))
            .header("Authorization", &self.authorization)
            .call();
        accepted(&call, response).map(|_| ())
    }

    /// `call` names the call in an error, without its query.
    fn get<T: DeserializeOwned>(&self, call: &str, target: &str) -> Result<T, MediaMtxError> {
        let response = self
            .agent
            .get(format!("{}{target}", self.base))
            .header("Authorization", &self.authorization)
            .call();
        let body = accepted(call, response)?
            .body_mut()
            .with_config()
            .limit(MAX_RESPONSE_BYTES)
            .read_to_string()
            .map_err(|error| answer(call, error.to_string()))?;
        serde_json::from_str(&body).map_err(|error| answer(call, error.to_string()))
    }

    fn list<T: DeserializeOwned>(&self, call: &str) -> Result<Vec<T>, MediaMtxError> {
        let mut items = Vec::new();
        for page in 0..MAX_PAGES {
            let read: Page<T> = self.get(call, &format!("{call}?page={page}"))?;
            items.extend(read.items);
            if page + 1 >= read.page_count {
                return Ok(items);
            }
        }
        Err(answer(call, format!("more than {MAX_PAGES} pages")))
    }
}

pub(super) fn authorization(hub_key: &str) -> String {
    format!("Basic {}", STANDARD.encode(format!("{USER}:{hub_key}")))
}

/// Goes straight to the server, and checks its certificate as the system does.
pub(super) fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .max_redirects(0)
        .http_status_as_error(false)
        .proxy(None)
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .new_agent()
}

pub(super) fn answer(call: &str, reason: String) -> MediaMtxError {
    MediaMtxError::Answer {
        call: call.to_owned(),
        reason,
    }
}

pub(super) fn reached(
    call: &str,
    response: Result<Response, ureq::Error>,
) -> Result<Response, MediaMtxError> {
    response.map_err(|source| MediaMtxError::Connection {
        call: call.to_owned(),
        source: Box::new(source),
    })
}

pub(super) fn accepted(
    call: &str,
    response: Result<Response, ureq::Error>,
) -> Result<Response, MediaMtxError> {
    let response = reached(call, response)?;
    if response.status().is_success() {
        Ok(response)
    } else {
        Err(MediaMtxError::Refused {
            call: call.to_owned(),
            status: response.status().as_u16(),
        })
    }
}
