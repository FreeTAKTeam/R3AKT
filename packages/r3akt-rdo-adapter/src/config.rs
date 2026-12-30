//! Configuration file loading and validation for a single-twin RDO node.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rdo_core::PublicIdentity;
use serde::Deserialize;

use crate::error::{AdapterError, Result};
use crate::node::RdoNodeConfig;

/// Default loopback HTTP listen address for the local twin API.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:8090";

/// Default periodic foreign-object refresh interval in seconds.
pub const DEFAULT_REFRESH_INTERVAL_SECS: u64 = 30;

fn default_listen() -> String {
    String::from(DEFAULT_LISTEN)
}

#[allow(clippy::unnecessary_wraps)]
const fn default_refresh_interval_secs() -> Option<u64> {
    Some(DEFAULT_REFRESH_INTERVAL_SECS)
}

const fn default_true() -> bool {
    true
}

/// Trusted peer entry in a [`TwinConfig`] file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerConfig {
    /// Optional human-readable label for the peer twin.
    #[serde(default)]
    pub name: Option<String>,
    /// Peer twin's 64-byte public key encoded as 128 hex characters.
    pub public_key: String,
}

impl PeerConfig {
    /// Decodes `public_key` into an `rdo_core::PublicIdentity`.
    ///
    /// # Errors
    ///
    /// Returns [`AdapterError::Validation`] if `public_key` is not valid 128-character hex.
    pub fn parse_public_identity(&self) -> Result<PublicIdentity> {
        parse_public_identity_hex(&self.public_key)
    }
}

/// JSON configuration file for one independent RDO twin node.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TwinConfig {
    /// Human-readable twin name (persisted on first initialization of `keys.db`).
    pub name: String,
    /// Directory containing this twin's `keys.db` and `rdo.db`.
    pub data_dir: PathBuf,
    /// Loopback TCP address for the local HTTP API (default `127.0.0.1:8090`).
    #[serde(default = "default_listen")]
    pub listen: String,
    /// Optional Fabric backbone TCP address (e.g. `127.0.0.1:4242`).
    #[serde(default)]
    pub backbone: Option<String>,
    /// Periodic foreign-object check interval in seconds. `0` disables periodic refresh.
    #[serde(default = "default_refresh_interval_secs")]
    pub refresh_interval_secs: Option<u64>,
    /// Whether receiving a foreign `rdo.object` announce triggers an immediate fetch.
    #[serde(default = "default_true")]
    pub fetch_on_announce: bool,
    /// Trusted closed-Fabric peer twins.
    #[serde(default)]
    pub peers: Vec<PeerConfig>,
}

impl TwinConfig {
    /// Loads and validates a [`TwinConfig`] from a JSON file.
    ///
    /// Relative `data_dir` paths are resolved relative to the config file's parent directory.
    ///
    /// # Errors
    ///
    /// Returns an error if reading, parsing, or validating the configuration fails.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path)?;
        let mut config: Self = serde_json::from_str(&text)
            .map_err(|err| AdapterError::Validation(format!("invalid config JSON: {err}")))?;
        if config.data_dir.is_relative()
            && !config.data_dir.as_os_str().is_empty()
            && let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            config.data_dir = parent.join(&config.data_dir);
        }
        config.validate()?;
        Ok(config)
    }

    /// Parses and validates a [`TwinConfig`] from a JSON string.
    ///
    /// # Errors
    ///
    /// Returns an error if parsing or validation fails.
    pub fn from_json_str(json: &str) -> Result<Self> {
        let config: Self = serde_json::from_str(json)
            .map_err(|err| AdapterError::Validation(format!("invalid config JSON: {err}")))?;
        config.validate()?;
        Ok(config)
    }

    /// Validates all configuration invariants.
    ///
    /// # Errors
    ///
    /// Returns [`AdapterError::Validation`] if any field is invalid.
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(AdapterError::Validation(
                "config 'name' must not be empty".into(),
            ));
        }
        if self.data_dir.as_os_str().is_empty() {
            return Err(AdapterError::Validation(
                "config 'data_dir' must not be empty".into(),
            ));
        }
        validate_loopback_listen(&self.listen)?;
        if let Some(backbone) = &self.backbone
            && backbone.trim().is_empty()
        {
            return Err(AdapterError::Validation(
                "config 'backbone' must not be blank when specified".into(),
            ));
        }
        for (idx, peer) in self.peers.iter().enumerate() {
            if let Some(name) = &peer.name
                && name.trim().is_empty()
            {
                return Err(AdapterError::Validation(format!(
                    "config 'peers[{idx}].name' must not be blank when specified"
                )));
            }
            peer.parse_public_identity().map_err(|err| {
                AdapterError::Validation(format!("config 'peers[{idx}].public_key': {err}"))
            })?;
        }
        Ok(())
    }

    /// Returns the configured periodic refresh interval, or `None` when disabled (`0` or unset).
    #[must_use]
    pub fn refresh_interval(&self) -> Option<Duration> {
        self.refresh_interval_secs
            .filter(|&secs| secs > 0)
            .map(Duration::from_secs)
    }

    /// Converts this file configuration into an [`RdoNodeConfig`].
    ///
    /// # Errors
    ///
    /// Returns [`AdapterError::Validation`] if validation fails.
    pub fn to_node_config(&self) -> Result<RdoNodeConfig> {
        self.validate()?;
        let mut peers = Vec::with_capacity(self.peers.len());
        let mut peer_labels = Vec::new();
        for peer in &self.peers {
            let id = peer.parse_public_identity()?;
            peers.push(id);
            if let Some(name) = &peer.name {
                peer_labels.push((id, name.trim().to_owned()));
            }
        }
        let mut node_cfg = RdoNodeConfig::new(self.name.trim(), &self.data_dir);
        node_cfg.hub_addr = self.backbone.as_deref().map(|s| s.trim().to_owned());
        node_cfg.peers = peers;
        node_cfg.peer_labels = peer_labels;
        node_cfg.fetch_on_announce = self.fetch_on_announce;
        node_cfg.refresh_interval = self.refresh_interval();
        Ok(node_cfg)
    }
}

/// Parses a 64-byte public identity encoded as 128 hex characters.
///
/// # Errors
///
/// Returns [`AdapterError::Validation`] if `raw` is not valid hex or is not 64 bytes long.
pub fn parse_public_identity_hex(raw: &str) -> Result<PublicIdentity> {
    let trimmed = raw.trim();
    let bytes = hex::decode(trimmed)
        .map_err(|err| AdapterError::Validation(format!("invalid public key hex: {err}")))?;
    let key: [u8; 64] = bytes.try_into().map_err(|_| {
        AdapterError::Validation("public key must be 64 bytes (128 hex chars)".into())
    })?;
    Ok(PublicIdentity(key))
}

/// Ensures the local HTTP API binds only to a loopback address (`127.0.0.1`, `::1`, or `localhost`).
///
/// # Errors
///
/// Returns [`AdapterError::Validation`] if `listen` is malformed or non-loopback.
pub fn validate_loopback_listen(listen: &str) -> Result<()> {
    let trimmed = listen.trim();
    if trimmed.is_empty() {
        return Err(AdapterError::Validation(
            "listen address must not be empty".into(),
        ));
    }
    if let Ok(addr) = trimmed.parse::<SocketAddr>() {
        if addr.ip().is_loopback() {
            return Ok(());
        }
        return Err(AdapterError::Validation(format!(
            "listen address '{trimmed}' must be loopback (127.0.0.1, ::1, or localhost)"
        )));
    }
    if let Some((host, port)) = trimmed.rsplit_once(':')
        && host.eq_ignore_ascii_case("localhost")
        && port.parse::<u16>().is_ok()
    {
        return Ok(());
    }
    Err(AdapterError::Validation(format!(
        "listen address '{trimmed}' must be a valid loopback host:port (127.0.0.1, ::1, or localhost)"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_hex_key(byte: u8) -> String {
        hex::encode([byte; 64])
    }

    #[test]
    fn parses_full_valid_config() {
        let key_hex = sample_hex_key(0xAB);
        let json = serde_json::json!({
            "name": "Forestry Dept",
            "data_dir": "/tmp/forestry",
            "listen": "127.0.0.1:8091",
            "backbone": "127.0.0.1:4242",
            "refresh_interval_secs": 15,
            "fetch_on_announce": false,
            "peers": [
                { "name": "Mountain SAR", "public_key": key_hex }
            ]
        })
        .to_string();

        let cfg = TwinConfig::from_json_str(&json).expect("valid config");
        assert_eq!(cfg.name, "Forestry Dept");
        assert_eq!(cfg.data_dir, PathBuf::from("/tmp/forestry"));
        assert_eq!(cfg.listen, "127.0.0.1:8091");
        assert_eq!(cfg.backbone.as_deref(), Some("127.0.0.1:4242"));
        assert_eq!(cfg.refresh_interval(), Some(Duration::from_secs(15)));
        assert!(!cfg.fetch_on_announce);
        assert_eq!(cfg.peers.len(), 1);

        let node_cfg = cfg.to_node_config().expect("node config");
        assert_eq!(node_cfg.label, "Forestry Dept");
        assert_eq!(node_cfg.hub_addr.as_deref(), Some("127.0.0.1:4242"));
        assert_eq!(node_cfg.peers, vec![PublicIdentity([0xAB; 64])]);
        assert_eq!(
            node_cfg.peer_labels,
            vec![(PublicIdentity([0xAB; 64]), String::from("Mountain SAR"))]
        );
        assert!(!node_cfg.fetch_on_announce);
        assert_eq!(node_cfg.refresh_interval, Some(Duration::from_secs(15)));
    }

    #[test]
    fn applies_defaults_and_disables_refresh_on_zero() {
        let json = r#"{
            "name": "Incident Command",
            "data_dir": "./ic",
            "refresh_interval_secs": 0
        }"#;
        let cfg = TwinConfig::from_json_str(json).expect("valid config");
        assert_eq!(cfg.listen, DEFAULT_LISTEN);
        assert!(cfg.backbone.is_none());
        assert!(cfg.fetch_on_announce);
        assert!(cfg.refresh_interval().is_none());
        assert_eq!(cfg.peers, []);

        let defaults_json = r#"{ "name": "SAR", "data_dir": "./sar" }"#;
        let defaults = TwinConfig::from_json_str(defaults_json).expect("valid defaults");
        assert_eq!(
            defaults.refresh_interval(),
            Some(Duration::from_secs(DEFAULT_REFRESH_INTERVAL_SECS))
        );
    }

    #[test]
    fn resolves_relative_data_dir_against_config_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cfg_path = dir.path().join("twin.json");
        std::fs::write(
            &cfg_path,
            r#"{ "name": "Forestry", "data_dir": "data/forestry" }"#,
        )
        .expect("write config");
        let cfg = TwinConfig::from_file(&cfg_path).expect("load config");
        assert_eq!(cfg.data_dir, dir.path().join("data/forestry"));
    }

    #[test]
    fn rejects_invalid_public_keys_and_unknown_fields() {
        let bad_hex = r#"{
            "name": "A",
            "data_dir": "/tmp/a",
            "peers": [{ "public_key": "not-hex" }]
        }"#;
        assert!(TwinConfig::from_json_str(bad_hex).is_err());

        let short_hex = r#"{
            "name": "A",
            "data_dir": "/tmp/a",
            "peers": [{ "public_key": "abcd" }]
        }"#;
        assert!(TwinConfig::from_json_str(short_hex).is_err());

        let unknown_field = r#"{
            "name": "A",
            "data_dir": "/tmp/a",
            "backbone_addr": "127.0.0.1:4242"
        }"#;
        assert!(TwinConfig::from_json_str(unknown_field).is_err());
    }

    #[test]
    fn validates_loopback_listen_addresses() {
        for ok in [
            "127.0.0.1:8090",
            "127.0.0.2:0",
            "[::1]:8090",
            "localhost:8090",
            "LOCALHOST:9000",
        ] {
            assert!(
                validate_loopback_listen(ok).is_ok(),
                "expected loopback address '{ok}' to be accepted"
            );
        }

        for bad in [
            "",
            "0.0.0.0:8090",
            "[::]:8090",
            "192.168.1.10:8090",
            "example.com:8090",
            "localhost",
            "localhost:99999",
        ] {
            assert!(
                validate_loopback_listen(bad).is_err(),
                "expected address '{bad}' to be rejected"
            );
        }
    }
}
