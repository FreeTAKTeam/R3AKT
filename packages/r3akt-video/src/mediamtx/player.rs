//! Playback through the hub, over WHEP. The viewer makes a WebRTC offer and
//! gets the server's answer back, so it never learns an address or a key that
//! would open another stream. The video then flows straight between the two.
use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;

use super::client::{Response, accepted, agent, answer, authorization, reached};
use super::{AddressError, MediaMtxError, playback_address, stream_path};

/// The server may ask a STUN server for its own address first, for up to 5 s.
const TIMEOUT: Duration = Duration::from_secs(10);
/// The most that the server accepts as an offer.
pub const MAX_SDP_BYTES: usize = 128 * 1024;

#[derive(Debug, Error)]
pub enum PlayError {
    #[error("nobody is sending this stream now")]
    NotLive,
    /// For example a codec that this viewer can't play.
    #[error("the media server can't play this stream to this viewer: {0}")]
    Unplayable(String),
    #[error(transparent)]
    Server(#[from] MediaMtxError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Playback {
    /// The server's SDP answer, with all of its network addresses.
    pub answer: String,
    /// Ends this playback, through [`MediaMtxPlayer::stop`]. Whoever has it can
    /// do that, so it goes to the viewer only.
    pub session: String,
}

#[derive(Deserialize)]
struct Refusal {
    error: String,
}

/// Starts and ends playbacks. Its calls block, as those of [`super::MediaMtxClient`].
pub struct MediaMtxPlayer {
    base: String,
    authorization: String,
    agent: ureq::Agent,
}

impl MediaMtxPlayer {
    /// `hub_key` is the key that the hub accepts for the `read` action.
    ///
    /// # Errors
    /// Rejects an address that [`playback_address`] rejects.
    pub fn new(address: &str, hub_key: &str) -> Result<Self, AddressError> {
        Ok(Self {
            base: playback_address(address)?,
            authorization: authorization(hub_key),
            agent: agent(TIMEOUT),
        })
    }

    /// Whether something answers at the address. Which stream can be watched, and
    /// by whom, only [`Self::play`] tells.
    ///
    /// # Errors
    /// Fails when nothing answers, or a proxy says that the server is away.
    pub fn check(&self) -> Result<(), MediaMtxError> {
        let call = "WebRTC address";
        let response = reached(call, self.agent.get(format!("{}/", self.base)).call())?;
        if response.status().is_server_error() {
            return accepted(call, Ok(response)).map(|_| ());
        }
        Ok(())
    }

    /// Passes on a viewer's SDP offer, which must hold all of its ICE
    /// candidates. The caller has checked that the viewer may watch the stream.
    ///
    /// # Errors
    /// Tells a stream without a publisher from an offer that does not fit and
    /// from a server that does not work.
    pub fn play(&self, stream_id: [u8; 8], offer: &str) -> Result<Playback, PlayError> {
        let call = format!("/{}/whep", stream_path(stream_id));
        let response = self
            .agent
            .post(format!("{}{call}", self.base))
            .header("Authorization", &self.authorization)
            .header("Content-Type", "application/sdp")
            .send(offer);
        let mut response = reached(&call, response)?;
        match response.status().as_u16() {
            404 => return Err(PlayError::NotLive),
            400 | 406 => {
                let body = text(&call, &mut response)?;
                let refusal = serde_json::from_str::<Refusal>(&body)
                    .map_err(|error| answer(&call, error.to_string()))?;
                return Err(PlayError::Unplayable(refusal.error));
            }
            _ => {}
        }
        let mut response = accepted(&call, Ok(response))?;
        let session = response
            .headers()
            .get("Location")
            .and_then(|location| location.to_str().ok())
            .and_then(session_from_location)
            .ok_or_else(|| answer(&call, "no session in the answer".into()))?;
        Ok(Playback {
            answer: text(&call, &mut response)?,
            session,
        })
    }

    /// Ends a playback. One that has already ended is no error.
    ///
    /// # Errors
    /// Fails when the server does not answer, and for a session that no
    /// playback can have.
    pub fn stop(&self, stream_id: [u8; 8], session: &str) -> Result<(), MediaMtxError> {
        // Names no session, because errors are logged.
        let call = format!("end playback of {}", stream_path(stream_id));
        if !is_session(session) {
            return Err(answer(&call, "not a session".into()));
        }
        let path = stream_path(stream_id);
        let response = self
            .agent
            .delete(format!("{}/{path}/whep/{session}", self.base))
            .header("Authorization", &self.authorization)
            .call();
        let response = reached(&call, response)?;
        if response.status() == 404 {
            return Ok(());
        }
        accepted(&call, Ok(response)).map(|_| ())
    }
}

fn text(call: &str, response: &mut Response) -> Result<String, MediaMtxError> {
    response
        .body_mut()
        .with_config()
        .limit(MAX_SDP_BYTES as u64)
        .read_to_string()
        .map_err(|error| answer(call, error.to_string()))
}

/// The server answers with `/<path>/whep/<session>`, perhaps behind a proxy's own prefix.
fn session_from_location(location: &str) -> Option<String> {
    let path = location.split('?').next()?;
    let session = path.rsplit('/').next()?;
    is_session(session).then(|| session.to_owned())
}

/// A UUID, so that it can't change the address that it goes into.
fn is_session(text: &str) -> bool {
    text.len() == 36 && text.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &str = "0b9e8f3c-6c1a-4a57-9d0e-2f6f3f0c9a11";

    #[test]
    fn a_session_is_only_ever_a_uuid() {
        for location in [
            format!("/r3v-0000000000000001/whep/{SESSION}"),
            format!("https://video.example.org/sub/r3v-0000000000000001/whep/{SESSION}?a=b/c"),
        ] {
            assert_eq!(session_from_location(&location).as_deref(), Some(SESSION));
        }
        for bad in ["", "/", "/r3v-0000000000000001/whep/", "/whep/../../api"] {
            assert_eq!(session_from_location(bad), None, "{bad}");
        }
        assert!(!is_session(&SESSION.replace('-', "/")));
    }
}
