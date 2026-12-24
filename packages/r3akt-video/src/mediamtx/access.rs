//! Answers `MediaMTX`'s HTTP authentication calls. The answer rests on keys and
//! never on the caller's IP, so it is the same wherever the server runs.
use serde::Deserialize;

use super::stream_id_from_path;

/// The parts of a call that the answer depends on. `MediaMTX` sends more.
#[derive(Clone, Deserialize)]
pub struct AccessRequest {
    action: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    password: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Allow,
    /// The client has not sent its credentials yet.
    AskCredentials,
    Deny,
}

impl Access {
    /// The HTTP status that tells `MediaMTX` the answer.
    #[must_use]
    pub fn status_code(self) -> u16 {
        match self {
            Self::Allow => 204,
            Self::AskCredentials => 401,
            Self::Deny => 403,
        }
    }
}

impl AccessRequest {
    /// The stream that the call is about, for the caller to look up. None when
    /// the path is not one of the hub's.
    #[must_use]
    pub fn stream_id(&self) -> Option<[u8; 8]> {
        stream_id_from_path(&self.path)
    }

    /// Lets a publisher write only its own stream, and only the hub read or use
    /// the control API. Viewers reach a stream through the hub alone.
    ///
    /// `publish_key` is the key of the stream that [`Self::stream_id`] names,
    /// or None when no such stream is registered.
    #[must_use]
    pub fn answer(&self, publish_key: Option<&str>, hub_key: &str) -> Access {
        let publish_key = publish_key.filter(|_| self.stream_id().is_some());
        let expected = match self.action.as_str() {
            "publish" => publish_key,
            "read" => publish_key.map(|_| hub_key),
            "api" => Some(hub_key),
            // Playback of recordings, metrics, profiling, the web UI and whatever comes later.
            _ => return Access::Deny,
        };
        if self.password.is_empty() {
            // The same answer for an unknown path, so paths can't be probed.
            return Access::AskCredentials;
        }
        match expected {
            Some(key) if same_key(key, &self.password) => Access::Allow,
            _ => Access::Deny,
        }
    }
}

/// Compares without stopping at the first difference. An empty key never matches.
fn same_key(expected: &str, given: &str) -> bool {
    let difference = expected
        .bytes()
        .zip(given.bytes())
        .fold(0_u8, |seen, (a, b)| seen | (a ^ b));
    !expected.is_empty() && expected.len() == given.len() && std::hint::black_box(difference) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    const HUB: &str = "hub-key";
    const DRONE: &str = "drone-key";
    const PATH: &str = "r3v-0000000000000001";

    fn ask(action: &str, path: &str, password: &str) -> Access {
        let call = serde_json::json!({
            "user": "rch", "password": password, "token": "", "ip": "203.0.113.9",
            "action": action, "path": path, "protocol": "rtmp", "id": null, "query": "",
        });
        let request: AccessRequest = serde_json::from_value(call).expect("request");
        request.answer((path == PATH).then_some(DRONE), HUB)
    }

    #[test]
    fn each_key_opens_only_its_own_action() {
        assert_eq!(ask("publish", PATH, DRONE), Access::Allow);
        assert_eq!(ask("read", PATH, HUB), Access::Allow);
        assert_eq!(ask("api", "", HUB), Access::Allow);
        assert_eq!(ask("publish", PATH, HUB), Access::Deny);
        assert_eq!(ask("read", PATH, DRONE), Access::Deny);
        assert_eq!(ask("api", "", DRONE), Access::Deny);
    }

    #[test]
    fn unknown_streams_and_other_actions_are_closed() {
        let unknown = "r3v-0000000000000002";
        assert_eq!(ask("publish", unknown, DRONE), Access::Deny);
        assert_eq!(ask("read", unknown, HUB), Access::Deny);
        for action in ["playback", "metrics", "pprof", "ui", "", "later"] {
            assert_eq!(ask(action, PATH, HUB), Access::Deny, "{action}");
            assert_eq!(ask(action, PATH, ""), Access::Deny, "{action}");
        }
    }

    #[test]
    fn missing_credentials_are_asked_for_without_naming_paths() {
        assert_eq!(ask("publish", PATH, ""), Access::AskCredentials);
        assert_eq!(ask("publish", "unknown", ""), Access::AskCredentials);
    }

    #[test]
    fn an_unset_key_opens_nothing() {
        let request = AccessRequest {
            action: "api".into(),
            path: String::new(),
            password: "x".into(),
        };
        assert_eq!(request.answer(None, ""), Access::Deny);
        assert!(!same_key("", ""));
        assert!(!same_key(DRONE, "drone-ke"));
    }

    #[test]
    fn a_key_on_a_path_that_is_not_the_hubs_opens_nothing() {
        let request = AccessRequest {
            action: "publish".into(),
            path: "someone-else".into(),
            password: DRONE.into(),
        };
        assert_eq!(request.answer(Some(DRONE), HUB), Access::Deny);
    }

    #[test]
    fn statuses_are_what_mediamtx_expects() {
        assert_eq!(Access::Allow.status_code(), 204);
        assert_eq!(Access::AskCredentials.status_code(), 401);
        assert_eq!(Access::Deny.status_code(), 403);
    }
}
