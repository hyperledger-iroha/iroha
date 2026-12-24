//! Configuration file of the `kaigi-hub` executable.
use super::{Hub, HubError, HubIdentity, HubLimits};
use norito::{derive::JsonDeserialize, json};
use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject as _},
};
use std::{
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const MAX_CONFIG_BYTES: usize = 64 * 1_024;
const MAX_CERTIFICATE_CHAIN_BYTES: usize = 256 * 1_024;
const MAX_PRIVATE_KEY_BYTES: usize = 64 * 1_024;

/// Where a hub listens, what it is and what it keeps. A Norito JSON file.
#[derive(Debug, Clone, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct HubConfig {
    /// Address and TCP port that relays dial, for example `0.0.0.0:8443`.
    pub listen: String,
    /// PEM certificate chain for the host name in the relays' `wss://` URL.
    pub tls_certificate_path: PathBuf,
    /// Owner-private PEM key of that certificate.
    pub tls_private_key_path: PathBuf,
    /// Identity file from `kaigi-hub identity`.
    pub identity_path: PathBuf,
    /// Owner-private directory for consumed tickets and revocations.
    pub state_dir: PathBuf,
    /// Bounds that differ from their defaults.
    #[norito(default)]
    pub limits: LimitsConfig,
}

/// Bounds of a hub. A missing field keeps the value of [`HubLimits::default`].
#[derive(Debug, Clone, Copy, Default, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct LimitsConfig {
    /// See [`HubLimits::max_channels`].
    #[norito(default)]
    pub max_channels: Option<usize>,
    /// See [`HubLimits::max_sessions`].
    #[norito(default)]
    pub max_sessions: Option<usize>,
    /// See [`HubLimits::max_handshakes`].
    #[norito(default)]
    pub max_handshakes: Option<usize>,
    /// See [`HubLimits::max_tickets`].
    #[norito(default)]
    pub max_tickets: Option<usize>,
    /// See [`HubLimits::handshake_timeout`].
    #[norito(default)]
    pub handshake_timeout_ms: Option<u64>,
    /// See [`HubLimits::close_timeout`].
    #[norito(default)]
    pub close_timeout_ms: Option<u64>,
    /// See [`HubLimits::stall_timeout`].
    #[norito(default)]
    pub stall_timeout_ms: Option<u64>,
    /// See [`HubLimits::control_queue`].
    #[norito(default)]
    pub control_queue_records: Option<usize>,
    /// See [`HubLimits::control_queue`].
    #[norito(default)]
    pub control_queue_bytes: Option<usize>,
    /// See [`HubLimits::media_queue`].
    #[norito(default)]
    pub media_queue_records: Option<usize>,
    /// See [`HubLimits::media_queue`].
    #[norito(default)]
    pub media_queue_bytes: Option<usize>,
    /// See [`HubLimits::queued_bytes`].
    #[norito(default)]
    pub queued_bytes: Option<usize>,
    /// See [`HubLimits::send_rate`].
    #[norito(default)]
    pub send_bytes_per_second: Option<u32>,
    /// See [`HubLimits::send_rate`].
    #[norito(default)]
    pub send_burst_bytes: Option<u32>,
    /// See [`HubLimits::send_rate`].
    #[norito(default)]
    pub send_records_per_second: Option<u32>,
    /// See [`HubLimits::send_rate`].
    #[norito(default)]
    pub send_burst_records: Option<u32>,
}

impl LimitsConfig {
    /// Apply these values over the defaults.
    #[must_use]
    pub fn limits(&self) -> HubLimits {
        fn set<T>(bound: &mut T, value: Option<T>) {
            if let Some(value) = value {
                *bound = value;
            }
        }
        let mut limits = HubLimits::default();
        set(&mut limits.max_channels, self.max_channels);
        set(&mut limits.max_sessions, self.max_sessions);
        set(&mut limits.max_handshakes, self.max_handshakes);
        set(&mut limits.max_tickets, self.max_tickets);
        set(
            &mut limits.handshake_timeout,
            self.handshake_timeout_ms.map(Duration::from_millis),
        );
        set(
            &mut limits.close_timeout,
            self.close_timeout_ms.map(Duration::from_millis),
        );
        set(
            &mut limits.stall_timeout,
            self.stall_timeout_ms.map(Duration::from_millis),
        );
        set(
            &mut limits.control_queue.records,
            self.control_queue_records,
        );
        set(&mut limits.control_queue.bytes, self.control_queue_bytes);
        set(&mut limits.media_queue.records, self.media_queue_records);
        set(&mut limits.media_queue.bytes, self.media_queue_bytes);
        set(&mut limits.queued_bytes, self.queued_bytes);
        let rate = &mut limits.send_rate;
        set(&mut rate.bytes_per_second, self.send_bytes_per_second);
        set(&mut rate.burst_bytes, self.send_burst_bytes);
        set(&mut rate.records_per_second, self.send_records_per_second);
        set(&mut rate.burst_records, self.send_burst_records);
        limits
    }
}

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> HubError {
    HubError::Io(io::Error::new(io::ErrorKind::InvalidData, error))
}

impl HubConfig {
    /// Read a configuration file.
    ///
    /// # Errors
    /// Refuses a file others can write, a larger one than any configuration needs, unknown
    /// fields and values of the wrong type.
    pub fn load(path: &Path) -> Result<Self, HubError> {
        let bytes = iroha_fs::read_regular(path, MAX_CONFIG_BYTES)?;
        json::from_slice(&bytes).map_err(|error| invalid(error.to_string()))
    }

    /// The address to listen on.
    ///
    /// # Errors
    /// Rejects anything but a numeric address and a port.
    pub fn listen_address(&self) -> Result<SocketAddr, HubError> {
        self.listen
            .parse()
            .map_err(|_| invalid("`listen` must be a numeric address and a port"))
    }

    /// Load the TLS 1.3 server certificate and key.
    ///
    /// # Errors
    /// Refuses unsafe or unreadable files, and a key that does not match the certificate.
    pub fn server_tls(&self) -> Result<Arc<ServerConfig>, HubError> {
        let chain =
            iroha_fs::read_regular(&self.tls_certificate_path, MAX_CERTIFICATE_CHAIN_BYTES)?;
        let key = iroha_fs::read_private(&self.tls_private_key_path, MAX_PRIVATE_KEY_BYTES)?;
        let chain = CertificateDer::pem_slice_iter(&chain)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| invalid("the TLS certificate chain is not PEM"))?;
        let key = PrivateKeyDer::from_pem_slice(&key)
            .map_err(|_| invalid("the TLS private key is not PEM"))?;
        server_tls(chain, key).map_err(invalid)
    }

    /// Load the identity and open the hub's durable state.
    ///
    /// # Errors
    /// Refuses unusable files and limits out of range.
    pub fn open(&self) -> Result<Hub, HubError> {
        let identity = HubIdentity::load(&self.identity_path)?;
        Hub::open(identity, self.limits.limits(), &self.state_dir)
    }
}

/// TLS 1.3 without client certificates: relays prove themselves inside the connection.
pub(crate) fn server_tls(
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> Result<Arc<ServerConfig>, rustls::Error> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(chain, key)?;
    Ok(Arc::new(config))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::private_directory;
    use iroha_fs::{PrivateDirectory, PublishMode};

    fn write(directory: &Path, name: &str, contents: &str) -> PathBuf {
        PrivateDirectory::open(directory)
            .and_then(|directory| {
                directory.write_atomic(name, contents.as_bytes(), PublishMode::Replace)
            })
            .expect("write fixture");
        directory.join(name)
    }

    fn json(directory: &Path, limits: &str) -> String {
        let path =
            |name| json::to_json(directory.join(name).to_str().expect("UTF-8 path")).expect("path");
        format!(
            r#"{{
                "listen": "127.0.0.1:0",
                "tls_certificate_path": {},
                "tls_private_key_path": {},
                "identity_path": {},
                "state_dir": {},
                "limits": {limits}
            }}"#,
            path("chain.pem"),
            path("tls.pem"),
            path("hub.key"),
            path("state"),
        )
    }

    #[test]
    fn a_configuration_opens_a_hub_with_only_the_named_limits_changed() {
        let directory = private_directory();
        let certified =
            rcgen::generate_simple_self_signed(vec!["hub.test".to_owned()]).expect("certificate");
        write(directory.path(), "chain.pem", &certified.cert.pem());
        write(
            directory.path(),
            "tls.pem",
            &certified.signing_key.serialize_pem(),
        );
        let created = HubIdentity::create(&directory.path().join("hub.key")).expect("identity");
        let path = write(
            directory.path(),
            "hub.json",
            &json(
                directory.path(),
                r#"{
                    "max_sessions": 7,
                    "handshake_timeout_ms": 1500,
                    "queued_bytes": 16777216,
                    "send_burst_records": 9
                }"#,
            ),
        );
        let config = HubConfig::load(&path).expect("configuration");
        let mut expected = HubLimits {
            max_sessions: 7,
            handshake_timeout: Duration::from_millis(1_500),
            queued_bytes: 16 * 1_024 * 1_024,
            ..HubLimits::default()
        };
        expected.send_rate.burst_records = 9;
        assert_eq!(config.limits.limits(), expected);
        assert_eq!(config.listen_address().expect("address").port(), 0);
        config.server_tls().expect("certificate and key");
        let hub = config.open().expect("hub");
        assert!(format!("{hub:?}").contains(&hex::encode(created.public_key())));
        config.open().expect_err("one process holds the state");
    }

    #[test]
    fn unknown_fields_bad_limits_and_missing_files_are_refused() {
        let directory = private_directory();
        let load = |text: &str| HubConfig::load(&write(directory.path(), "hub.json", text));
        load("{}").expect_err("required fields");
        let valid = json(directory.path(), "{}");
        load(&json(directory.path(), r#"{ "max_session": 7 }"#)).expect_err("misspelt limit");
        load(&valid.replace("\"listen\"", "\"listen_address\"")).expect_err("misspelt field");
        let mut config = load(&valid).expect("configuration");
        assert!(matches!(config.server_tls(), Err(HubError::Io(_))));
        assert!(matches!(config.open(), Err(HubError::Io(_))));
        HubIdentity::create(&directory.path().join("hub.key")).expect("identity");
        config.limits.max_tickets = Some(0);
        assert!(matches!(config.open(), Err(HubError::Limit("max_tickets"))));
        config.listen = "hub.test:8443".to_owned();
        config.listen_address().expect_err("host name");
    }
}
