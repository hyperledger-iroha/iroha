//! The Kaigi exit route: which hubs this relay serves, and its bounds.
use super::{ConfigError, validate_gar_category_v1, validate_wss_endpoint_v1};
use iroha_crypto::{ed25519_public_key_is_valid, soranet::replay::REPLAY_LEDGER_MAX_ENTRIES_V1};
use iroha_data_model::soranet::kaigi_route::KAIGI_ROUTE_SESSION_MAX_MS_V1;
use norito::derive::{JsonDeserialize, JsonSerialize};
use std::{collections::BTreeSet, ops::RangeInclusive, path::PathBuf};

/// Most hubs one relay serves.
pub const KAIGI_HUBS_MAX_V1: usize = 64;
/// Most routes one relay carries at a time.
pub const KAIGI_SESSIONS_MAX_V1: usize = 8_192;
/// Most routes one circuit carries at a time.
pub const KAIGI_CIRCUIT_SESSIONS_MAX_V1: usize = 32;
/// Most channels whose revocations a relay retains.
pub const KAIGI_REVOKED_CHANNELS_MAX_V1: usize = 16_384;
const SETUP_TIMEOUT_MAX_MILLIS: u64 = 60_000;

fn default_replay_store_path() -> PathBuf {
    PathBuf::from("./storage/soranet/kaigi_route_replays.norito")
}
fn default_replay_store_capacity() -> usize {
    16_384
}
fn default_revocation_store_path() -> PathBuf {
    PathBuf::from("./storage/soranet/kaigi_route_revocations.norito")
}
fn default_revocation_store_capacity() -> usize {
    4_096
}
fn default_setup_timeout_millis() -> u64 {
    5_000
}
// A member that renews is never idle for longer than one lease, so the default ends no quiet call.
fn default_idle_timeout_millis() -> u64 {
    KAIGI_ROUTE_SESSION_MAX_MS_V1
}
fn default_max_sessions() -> usize {
    1_024
}
fn default_max_sessions_per_circuit() -> usize {
    4
}

/// One hub this relay forwards Kaigi routes to.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
pub struct KaigiHubConfig {
    /// Ed25519 identity of the hub, as 64 hexadecimal digits. It must sign a route's grant.
    pub public_key_hex: String,
    /// Exact TLS WebSocket endpoint (`wss://`) of the hub. The relay dials nothing else.
    pub ws_url: String,
    /// PEM file with the only certificate authorities accepted for this hub. The platform's
    /// authorities apply when this is absent.
    #[norito(default)]
    pub trust_anchor_path: Option<PathBuf>,
}
impl KaigiHubConfig {
    /// Decode the hub identity.
    ///
    /// # Errors
    /// Rejects anything but one strict Ed25519 public key in hexadecimal.
    pub fn public_key(&self) -> Result<[u8; 32], ConfigError> {
        let mut key = [0_u8; 32];
        hex::decode_to_slice(&self.public_key_hex, &mut key)
            .ok()
            .filter(|()| ed25519_public_key_is_valid(&key))
            .ok_or_else(|| {
                ConfigError::Routing(
                    "kaigi_stream.hubs.public_key_hex must be a valid Ed25519 public key of 64 hexadecimal digits"
                        .to_owned(),
                )
            })?;
        Ok(key)
    }
}

/// Settings of the Kaigi exit route. A relay without hubs refuses every Kaigi route.
#[derive(Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
pub struct KaigiStreamRoutingConfig {
    /// Hubs this relay serves.
    #[norito(default)]
    pub hubs: Vec<KaigiHubConfig>,
    /// Durable ledger of the tickets this relay has consumed.
    #[norito(default = "default_replay_store_path")]
    pub replay_store_path: PathBuf,
    /// Most consumed tickets kept until their open windows end.
    #[norito(default = "default_replay_store_capacity")]
    pub replay_store_capacity: usize,
    /// Durable store of the newest revocation of every channel.
    #[norito(default = "default_revocation_store_path")]
    pub revocation_store_path: PathBuf,
    /// Most channels whose revocation is kept until their grants expire.
    #[norito(default = "default_revocation_store_capacity")]
    pub revocation_store_capacity: usize,
    /// Time to resolve, connect and complete the TLS and WebSocket handshakes with a hub.
    #[norito(default = "default_setup_timeout_millis")]
    pub connect_timeout_millis: u64,
    /// Time a member has to present its credential, and a hub has to accept it.
    #[norito(default = "default_setup_timeout_millis")]
    pub handshake_timeout_millis: u64,
    /// Longest time a live route may pass without a completed record in either direction.
    #[norito(default = "default_idle_timeout_millis")]
    pub idle_timeout_millis: u64,
    /// Most routes this relay carries at a time.
    #[norito(default = "default_max_sessions")]
    pub max_sessions: usize,
    /// Most routes one circuit carries at a time.
    #[norito(default = "default_max_sessions_per_circuit")]
    pub max_sessions_per_circuit: usize,
    /// GAR category recorded for refused routes.
    #[norito(default)]
    pub gar_category_public: Option<String>,
    /// GAR category recorded for admitted routes.
    #[norito(default)]
    pub gar_category_authenticated: Option<String>,
}
impl Default for KaigiStreamRoutingConfig {
    fn default() -> Self {
        Self {
            hubs: Vec::new(),
            replay_store_path: default_replay_store_path(),
            replay_store_capacity: default_replay_store_capacity(),
            revocation_store_path: default_revocation_store_path(),
            revocation_store_capacity: default_revocation_store_capacity(),
            connect_timeout_millis: default_setup_timeout_millis(),
            handshake_timeout_millis: default_setup_timeout_millis(),
            idle_timeout_millis: default_idle_timeout_millis(),
            max_sessions: default_max_sessions(),
            max_sessions_per_circuit: default_max_sessions_per_circuit(),
            gar_category_public: None,
            gar_category_authenticated: None,
        }
    }
}
impl KaigiStreamRoutingConfig {
    /// Check every setting. Nothing is replaced by a default here.
    ///
    /// # Errors
    /// Names the first setting outside its range.
    pub fn validate(&self) -> Result<(), ConfigError> {
        let count = |field: &str, value: usize, range: RangeInclusive<usize>| {
            within(
                field,
                value as u64,
                *range.start() as u64..=*range.end() as u64,
            )
        };
        count("hubs", self.hubs.len(), 0..=KAIGI_HUBS_MAX_V1)?;
        count(
            "replay_store_capacity",
            self.replay_store_capacity,
            1..=REPLAY_LEDGER_MAX_ENTRIES_V1,
        )?;
        count(
            "revocation_store_capacity",
            self.revocation_store_capacity,
            1..=KAIGI_REVOKED_CHANNELS_MAX_V1,
        )?;
        count("max_sessions", self.max_sessions, 1..=KAIGI_SESSIONS_MAX_V1)?;
        count(
            "max_sessions_per_circuit",
            self.max_sessions_per_circuit,
            1..=KAIGI_CIRCUIT_SESSIONS_MAX_V1,
        )?;
        within(
            "connect_timeout_millis",
            self.connect_timeout_millis,
            1..=SETUP_TIMEOUT_MAX_MILLIS,
        )?;
        within(
            "handshake_timeout_millis",
            self.handshake_timeout_millis,
            1..=SETUP_TIMEOUT_MAX_MILLIS,
        )?;
        within(
            "idle_timeout_millis",
            self.idle_timeout_millis,
            1..=KAIGI_ROUTE_SESSION_MAX_MS_V1,
        )?;
        if self.replay_store_path.as_os_str().is_empty()
            || self.revocation_store_path.as_os_str().is_empty()
            || self.replay_store_path == self.revocation_store_path
        {
            return Err(ConfigError::Routing(
                "kaigi_stream.replay_store_path and kaigi_stream.revocation_store_path must name two files"
                    .to_owned(),
            ));
        }
        let mut keys = BTreeSet::new();
        for hub in &self.hubs {
            validate_wss_endpoint_v1("kaigi_stream.hubs.ws_url", &hub.ws_url)?;
            if !keys.insert(hub.public_key()?) {
                return Err(ConfigError::Routing(
                    "kaigi_stream.hubs must not name one hub twice".to_owned(),
                ));
            }
            if hub
                .trust_anchor_path
                .as_ref()
                .is_some_and(|path| path.as_os_str().is_empty())
            {
                return Err(ConfigError::Routing(
                    "kaigi_stream.hubs.trust_anchor_path must not be empty".to_owned(),
                ));
            }
        }
        for (field, category) in [
            (
                "kaigi_stream.gar_category_public",
                &self.gar_category_public,
            ),
            (
                "kaigi_stream.gar_category_authenticated",
                &self.gar_category_authenticated,
            ),
        ] {
            if let Some(category) = category {
                validate_gar_category_v1(field, category)?;
            }
        }
        Ok(())
    }
}
fn within(field: &str, value: u64, range: RangeInclusive<u64>) -> Result<(), ConfigError> {
    if range.contains(&value) {
        return Ok(());
    }
    let (start, end) = range.into_inner();
    Err(ConfigError::Routing(format!(
        "kaigi_stream.{field} is {value}; it must be {start} to {end}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hub(seed: u8) -> KaigiHubConfig {
        let key =
            iroha_crypto::KeyPair::try_from_seed(vec![seed; 32], iroha_crypto::Algorithm::Ed25519)
                .expect("hub key");
        let (_, bytes) = key.public_key().try_to_bytes().expect("hub public key");
        KaigiHubConfig {
            public_key_hex: hex::encode(bytes),
            ws_url: "wss://hub.example/kaigi".to_owned(),
            trust_anchor_path: None,
        }
    }
    fn refused(change: impl FnOnce(&mut KaigiStreamRoutingConfig), field: &str) {
        let mut config = KaigiStreamRoutingConfig {
            hubs: vec![hub(1)],
            ..KaigiStreamRoutingConfig::default()
        };
        config.validate().expect("the unchanged settings are valid");
        change(&mut config);
        let error = config.validate().expect_err(field).to_string();
        assert!(error.contains(field), "{error} does not name {field}");
    }

    #[test]
    fn an_empty_section_has_safe_defaults_and_no_hub() {
        let config: KaigiStreamRoutingConfig =
            norito::json::from_str("{}").expect("parse empty section");
        assert_eq!(config, KaigiStreamRoutingConfig::default());
        config.validate().expect("defaults are valid");
        assert!(config.hubs.is_empty());
    }

    #[test]
    fn a_complete_section_roundtrips() {
        let mut private = hub(2);
        private.trust_anchor_path = Some(PathBuf::from("/etc/soranet/hub-ca.pem"));
        let config = KaigiStreamRoutingConfig {
            hubs: vec![hub(1), private],
            idle_timeout_millis: 30_000,
            gar_category_public: Some("stream.kaigi.refused".to_owned()),
            ..KaigiStreamRoutingConfig::default()
        };
        config.validate().expect("valid section");
        let json = norito::json::to_string(&config).expect("encode section");
        assert_eq!(
            norito::json::from_str::<KaigiStreamRoutingConfig>(&json).expect("decode section"),
            config
        );
    }

    #[test]
    fn unknown_and_superseded_fields_are_refused() {
        for field in [
            r#""hub_ws_url":"wss://hub.example/kaigi""#,
            r#""spool_dir":"/var/spool/kaigi""#,
            r#""route_refresh_secs":5"#,
            r#""max_session":1"#,
        ] {
            assert!(
                norito::json::from_str::<KaigiStreamRoutingConfig>(&format!("{{{field}}}"))
                    .is_err(),
                "{field} must be refused"
            );
        }
    }

    #[test]
    fn every_bound_is_enforced() {
        for value in [0, REPLAY_LEDGER_MAX_ENTRIES_V1 + 1] {
            refused(
                |config| config.replay_store_capacity = value,
                "replay_store_capacity",
            );
        }
        for value in [0, KAIGI_REVOKED_CHANNELS_MAX_V1 + 1] {
            refused(
                |config| config.revocation_store_capacity = value,
                "revocation_store_capacity",
            );
        }
        for value in [0, KAIGI_SESSIONS_MAX_V1 + 1] {
            refused(|config| config.max_sessions = value, "max_sessions");
        }
        for value in [0, KAIGI_CIRCUIT_SESSIONS_MAX_V1 + 1] {
            refused(
                |config| config.max_sessions_per_circuit = value,
                "max_sessions_per_circuit",
            );
        }
        for value in [0, SETUP_TIMEOUT_MAX_MILLIS + 1] {
            refused(
                |config| config.connect_timeout_millis = value,
                "connect_timeout_millis",
            );
            refused(
                |config| config.handshake_timeout_millis = value,
                "handshake_timeout_millis",
            );
        }
        for value in [0, KAIGI_ROUTE_SESSION_MAX_MS_V1 + 1] {
            refused(
                |config| config.idle_timeout_millis = value,
                "idle_timeout_millis",
            );
        }
        refused(
            |config| config.hubs = vec![hub(1); KAIGI_HUBS_MAX_V1 + 1],
            "hubs",
        );
    }

    #[test]
    fn stores_and_hubs_must_be_distinct_and_well_formed() {
        refused(
            |config| config.replay_store_path = PathBuf::new(),
            "replay_store_path",
        );
        refused(
            |config| config.revocation_store_path = config.replay_store_path.clone(),
            "revocation_store_path",
        );
        refused(|config| config.hubs = vec![hub(1), hub(1)], "twice");
        refused(
            |config| config.hubs[0].trust_anchor_path = Some(PathBuf::new()),
            "trust_anchor_path",
        );
        for key in [
            String::new(),
            "00".repeat(32),
            "zz".repeat(32),
            "11".repeat(33),
        ] {
            refused(
                |config| config.hubs[0].public_key_hex = key,
                "public_key_hex",
            );
        }
        for url in ["ws://hub.example/kaigi", "https://hub.example/kaigi", ""] {
            refused(|config| config.hubs[0].ws_url = url.to_owned(), "wss://");
        }
        refused(
            |config| config.gar_category_public = Some("Not Canonical".to_owned()),
            "gar_category_public",
        );
        refused(
            |config| config.gar_category_authenticated = Some(String::new()),
            "gar_category_authenticated",
        );
    }
}
