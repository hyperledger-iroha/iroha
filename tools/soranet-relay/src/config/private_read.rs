//! Settings of the private-read service.
use super::ConfigError;
use iroha_crypto::soranet::replay::REPLAY_LEDGER_MAX_ENTRIES_V1;
use iroha_data_model::NetworkId;
use norito::derive::{JsonDeserialize, JsonSerialize};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
};

/// Longest useful drain. No circuit lives longer.
const MAX_DRAIN_SECS: u64 = 30;
const MAX_CIRCUITS: usize = 1024;
const MAX_POLL_SECS: u64 = 3600;

/// Private-read service of a relay. The service is off without this section.
///
/// It has its own address, TLS key and ticket ledger. Nothing here is shared
/// with the general relay listener except the identity keys.
#[derive(Debug, Clone, JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
pub struct PrivateReadConfig {
    /// UDP address of the listener. The relay certificate names its public
    /// endpoint under the tag `private-read`.
    pub listen: String,
    /// PEM certificate chain, leaf first. The relay certificate pins its key.
    pub tls_certificate_path: PathBuf,
    /// Owner-private PEM key of the leaf.
    pub tls_private_key_path: PathBuf,
    /// PEM certificates of the authorities that certify the next hop's TLS name.
    pub tls_roots_path: PathBuf,
    /// Network whose World approves the relay directory.
    pub network_id: NetworkId,
    /// Chain of that network.
    pub chain_id: String,
    /// Owner-private archive of verified directory publications.
    pub directory_path: PathBuf,
    /// Owner-private state: spent tickets and the newest accepted directory.
    pub state_path: PathBuf,
    /// Owner-private public pins to serve as an exit, each in a directory named
    /// by its manifest digest. Without it, exit reads are refused.
    #[norito(default)]
    pub pins_path: Option<PathBuf>,
    /// Memory for pinned payloads and manifests, in MiB.
    #[norito(default = "PrivateReadConfig::default_max_pin_mib")]
    pub max_pin_mib: usize,
    /// Circuits served at once. An exit may hold 4 MiB for each.
    #[norito(default = "PrivateReadConfig::default_max_circuits")]
    pub max_circuits: usize,
    /// Of these, circuits whose ticket has not been accepted yet.
    #[norito(default = "PrivateReadConfig::default_max_pending")]
    pub max_pending: usize,
    /// Pending circuits from one IPv4 address or IPv6 /64 network.
    #[norito(default = "PrivateReadConfig::default_max_pending_per_source")]
    pub max_pending_per_source: usize,
    /// Tickets verified at once. Each verification fills the approved puzzle memory.
    #[norito(default = "PrivateReadConfig::default_max_verifications")]
    pub max_verifications: usize,
    /// Spent tickets remembered until they expire.
    #[norito(default = "PrivateReadConfig::default_ticket_ledger_entries")]
    pub ticket_ledger_entries: usize,
    /// Interval between checks for a new directory or pin, in seconds.
    #[norito(default = "PrivateReadConfig::default_poll_secs")]
    pub poll_secs: u64,
    /// Time that open circuits have to finish on shutdown, in seconds.
    #[norito(default = "PrivateReadConfig::default_drain_secs")]
    pub drain_secs: u64,
}

impl PrivateReadConfig {
    const fn default_max_pin_mib() -> usize {
        256
    }
    const fn default_max_circuits() -> usize {
        64
    }
    const fn default_max_pending() -> usize {
        32
    }
    const fn default_max_pending_per_source() -> usize {
        8
    }
    const fn default_max_verifications() -> usize {
        2
    }
    /// More than the verifiers can admit while a ticket lives. A full ledger refuses everybody.
    const fn default_ticket_ledger_entries() -> usize {
        REPLAY_LEDGER_MAX_ENTRIES_V1
    }
    const fn default_poll_secs() -> u64 {
        5
    }
    const fn default_drain_secs() -> u64 {
        MAX_DRAIN_SECS
    }

    /// Check paths, address and limits before anything is opened.
    ///
    /// # Errors
    /// Names the first unusable setting.
    pub fn validate(&self) -> Result<(), ConfigError> {
        let invalid = |message: &str| Err(ConfigError::PrivateRead(message.to_owned()));
        let relative = |path: &Path| !path.is_absolute();
        self.listen_addr()?;
        if [
            &self.tls_certificate_path,
            &self.tls_private_key_path,
            &self.tls_roots_path,
            &self.directory_path,
            &self.state_path,
        ]
        .into_iter()
        .chain(&self.pins_path)
        .any(|path| relative(path))
        {
            return invalid("every path must be absolute");
        }
        if self.chain_id.is_empty() {
            return invalid("chain_id must not be empty");
        }
        if !(1..=MAX_CIRCUITS).contains(&self.max_circuits) {
            return invalid("max_circuits must be between 1 and 1024");
        }
        if !(1..=self.max_circuits).contains(&self.max_pending)
            || !(1..=self.max_pending).contains(&self.max_pending_per_source)
            || !(1..=self.max_pending).contains(&self.max_verifications)
        {
            return invalid(
                "max_pending_per_source and max_verifications must be at least 1 and at most max_pending, which max_circuits limits",
            );
        }
        if self.ticket_ledger_entries < self.max_circuits {
            return invalid("ticket_ledger_entries must be at least max_circuits");
        }
        if !(1..=MAX_POLL_SECS).contains(&self.poll_secs) {
            return invalid("poll_secs must be between 1 and 3600");
        }
        if self.drain_secs > MAX_DRAIN_SECS {
            return invalid("drain_secs must be at most 30, the lifetime of a circuit");
        }
        if self.pins_path.is_some() && self.max_pin_bytes().is_none_or(|bytes| bytes == 0) {
            return invalid("max_pin_mib must be positive and addressable");
        }
        Ok(())
    }

    pub(crate) fn listen_addr(&self) -> Result<SocketAddr, ConfigError> {
        self.listen.parse().map_err(|_| {
            ConfigError::InvalidAddress("private_read.listen".to_owned(), self.listen.clone())
        })
    }

    pub(crate) fn max_pin_bytes(&self) -> Option<usize> {
        self.max_pin_mib.checked_mul(1024 * 1024)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Hash, HashOf};

    fn absolute_path_json(name: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(name);
        norito::json::to_string(&path).expect("encode absolute fixture path")
    }

    fn json(extra: &str) -> String {
        let network =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"genesis")));
        format!(
            r#"{{"listen": "0.0.0.0:4443",
                "tls_certificate_path": {certificate},
                "tls_private_key_path": {key},
                "tls_roots_path": {roots},
                "network_id": "{network}",
                "chain_id": "test",
                "directory_path": {directory},
                "state_path": {state}{extra}}}"#,
            certificate = absolute_path_json("read.pem"),
            key = absolute_path_json("read.key"),
            roots = absolute_path_json("roots.pem"),
            directory = absolute_path_json("directory"),
            state = absolute_path_json("reads"),
        )
    }

    fn parse(extra: &str) -> Result<PrivateReadConfig, norito::json::Error> {
        norito::json::from_str(&json(extra))
    }

    #[test]
    fn required_settings_suffice_and_unknown_ones_are_refused() {
        let config = parse("").unwrap();
        config.validate().unwrap();
        assert_eq!(config.pins_path, None);
        assert_eq!(
            (
                config.max_circuits,
                config.max_pending,
                config.max_pending_per_source,
                config.max_verifications,
                config.ticket_ledger_entries,
                config.max_pin_mib,
                config.poll_secs,
                config.drain_secs,
            ),
            (64, 32, 8, 2, 65_536, 256, 5, 30)
        );
        assert!(parse(r#", "allow_direct": true"#).is_err());
        assert!(norito::json::from_str::<PrivateReadConfig>("{}").is_err());
    }

    #[test]
    fn the_default_ledger_cannot_be_filled_through_the_verifiers() {
        let config = parse("").unwrap();
        // The example policy lets a ticket live for 300 s, and one check takes 20 ms or more.
        let admitted = 300_000 / 20 * config.max_verifications;
        assert!(config.ticket_ledger_entries > admitted, "{admitted}");
    }

    #[test]
    fn unusable_settings_are_refused() {
        let pins = absolute_path_json("pins");
        for extra in [
            r#""max_circuits": 0"#,
            r#""max_circuits": 1025"#,
            r#""max_circuits": 16"#,
            r#""max_pending": 0"#,
            r#""max_pending_per_source": 33"#,
            r#""max_pending_per_source": 0"#,
            r#""max_verifications": 0"#,
            r#""max_verifications": 33"#,
            r#""ticket_ledger_entries": 63"#,
            r#""poll_secs": 0"#,
            r#""poll_secs": 3601"#,
            r#""drain_secs": 31"#,
            r#""pins_path": "relative""#,
            &format!(r#""pins_path": {pins}, "max_pin_mib": 0"#),
        ] {
            let config = parse(&format!(", {extra}")).unwrap();
            assert!(config.validate().is_err(), "{extra}");
        }
        let valid = parse(&format!(r#", "pins_path": {pins}, "drain_secs": 0"#)).unwrap();
        valid.validate().unwrap();
        for change in [
            (|c: &mut PrivateReadConfig| c.listen = "localhost".to_owned()) as fn(&mut _),
            |c| c.chain_id.clear(),
            |c| c.state_path = "state".into(),
        ] {
            let mut config = valid.clone();
            change(&mut config);
            assert!(config.validate().is_err());
        }
    }
}
