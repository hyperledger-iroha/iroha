//! Compliance logging for relay handshake events.
//!
//! Logs are emitted in JSON Lines format, one event per line. Potential identifiers are hashed with
//! a mandatory private BLAKE3 key so operators can correlate events without exposing raw values or
//! an enumerable unsalted digest.
//!
//! An accepted handshake, an opened exit route and an accepted bandwidth proof happen only after
//! their record is durable. The relay refuses them when the log cannot record them in time.
//!
//! The record therefore states that the relay was about to act, and it can stand alone. A circuit
//! may end while its handshake or its route still waits for the record, and a record may reach the
//! disk after the wait for it has ended. Do not count `handshake_accepted` against
//! `circuit_closed`, or `exit_route_opened` against `exit_route_closed`.
use crate::{
    capability::NegotiatedCapabilities,
    config::{ComplianceConfig, RelayMode},
};
use blake3::Hasher as Blake3Hasher;
use iroha_crypto::soranet::handshake::HandshakeSuite;
use norito::json::{self, Map, Value};
use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, atomic::AtomicU64},
    time::Duration,
};
use thiserror::Error;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[cfg(any(unix, windows))]
mod log_file;
#[cfg_attr(
    not(any(unix, windows)),
    allow(dead_code, reason = "no native log custody")
)]
mod writer;
pub use writer::RecordError;
use writer::RecordWriter;

const HASH_DOMAIN_REMOTE: &[u8] = b"iroha.soranet.compliance.remote.v1";
const HASH_DOMAIN_DESCRIPTOR: &[u8] = b"iroha.soranet.compliance.descriptor.v1";
const HASH_DOMAIN_CIRCUIT: &[u8] = b"iroha.soranet.compliance.circuit.v1";
const HASH_DOMAIN_CHANNEL: &[u8] = b"iroha.soranet.compliance.channel.v1";
const HASH_DOMAIN_ROUTE: &[u8] = b"iroha.soranet.compliance.route.v1";
const HASH_DOMAIN_STREAM: &[u8] = b"iroha.soranet.compliance.stream.v1";
const HASH_DOMAIN_EXIT_MULTIADDR: &[u8] = b"iroha.soranet.compliance.exit-multiaddr.v1";
const HASH_DOMAIN_ADAPTER_TARGET: &[u8] = b"iroha.soranet.compliance.adapter-target.v1";
const HASH_DOMAIN_MEASUREMENT: &[u8] = b"iroha.soranet.compliance.measurement.v1";
const HASH_DOMAIN_RELAY: &[u8] = b"iroha.soranet.compliance.relay.v1";
const HASH_DOMAIN_VERIFIER: &[u8] = b"iroha.soranet.compliance.verifier.v1";

/// Logger that writes compliance events to a JSON Lines file.
pub struct ComplianceLogger {
    hash_key: [u8; 32],
    max_bytes: u64,
    writer: RecordWriter,
}
/// Structured metadata describing a throttling decision for compliance logs.
#[derive(Debug, Clone, Copy)]
pub struct ThrottleAudit {
    /// Throttle scope label (e.g., quota, cooldown).
    pub scope: &'static str,
    /// Optional cooldown duration applied.
    pub cooldown: Option<Duration>,
    /// Optional quota window duration applied.
    pub window: Option<Duration>,
    /// Optional burst limit applied to the throttle.
    pub burst_limit: Option<u32>,
    /// Optional maximum entries enforced by the throttle.
    pub max_entries: Option<usize>,
    /// Optional gap observed between attempts when throttled.
    pub observed_gap: Option<Duration>,
}
impl ComplianceLogger {
    /// Construct a logger from the validated configuration. It adds every record that is not in
    /// the log to `lost`, except those of actions that it refused.
    ///
    /// # Errors
    /// Returns an error if the log file cannot be opened or its directory is not private.
    pub fn from_config(
        config: &ComplianceConfig,
        lost: Arc<AtomicU64>,
    ) -> Result<Option<Self>, ComplianceError> {
        if !config.enable {
            return Ok(None);
        }
        let mut hash_key = config
            .hash_salt_bytes()
            .map_err(|err| ComplianceError::Config(err.to_string()))?
            .ok_or_else(|| {
                ComplianceError::Config(
                    "compliance logging requires a private anonymisation key".to_owned(),
                )
            })?;
        let logger = open_writer(config, lost).map(|writer| Self {
            hash_key,
            max_bytes: config.max_log_bytes,
            writer,
        });
        zeroize::Zeroize::zeroize(&mut hash_key);
        logger.map(Some)
    }
    /// Record a successful handshake before the circuit does anything else.
    ///
    /// # Errors
    /// Reports a record that is not durable. The relay must refuse the circuit.
    #[allow(clippy::too_many_arguments)]
    pub async fn log_handshake_success(
        &self,
        remote: SocketAddr,
        mode: RelayMode,
        descriptor_commit: Option<&[u8]>,
        negotiated: &NegotiatedCapabilities,
        warnings: &[String],
        handshake_suite: HandshakeSuite,
        handshake_millis: u64,
        handshake_bytes: u64,
        puzzle_verify_micros: Option<u64>,
    ) -> Result<(), ComplianceError> {
        let timestamp = timestamp_string();
        let signatures = negotiated
            .signatures
            .iter()
            .map(|sig| sig.id.to_string())
            .collect::<Vec<_>>();
        let mut entry = Map::new();
        entry.insert("timestamp".to_owned(), Value::String(timestamp));
        entry.insert(
            "event".to_owned(),
            Value::String("handshake_accepted".to_owned()),
        );
        entry.insert("mode".to_owned(), Value::String(mode.as_label().to_owned()));
        entry.insert(
            "remote_hash".to_owned(),
            Value::String(self.remote_digest(remote)),
        );
        entry.insert(
            "descriptor_commit_hash".to_owned(),
            descriptor_commit
                .map(|bytes| Value::String(self.keyed_hash_hex(HASH_DOMAIN_DESCRIPTOR, bytes)))
                .unwrap_or(Value::Null),
        );
        entry.insert(
            "kem".to_owned(),
            Value::String(negotiated.kem.id.to_string()),
        );
        entry.insert(
            "signatures".to_owned(),
            Value::Array(signatures.into_iter().map(Value::String).collect()),
        );
        entry.insert("padding".to_owned(), Value::from(negotiated.padding));
        entry.insert(
            "handshake_suite".to_owned(),
            Value::String(handshake_suite.label().to_owned()),
        );
        entry.insert(
            "warnings".to_owned(),
            Value::Array(warnings.iter().cloned().map(Value::String).collect()),
        );
        entry.insert("handshake_millis".to_owned(), Value::from(handshake_millis));
        entry.insert("handshake_bytes".to_owned(), Value::from(handshake_bytes));
        if let Some(micros) = puzzle_verify_micros {
            entry.insert("puzzle_verify_micros".to_owned(), Value::from(micros));
        }
        self.permit(entry).await
    }
    /// Record a rejected handshake with `reason`.
    #[allow(clippy::too_many_arguments)]
    pub fn log_handshake_reject(
        &self,
        remote: SocketAddr,
        mode: RelayMode,
        descriptor_commit: Option<&[u8]>,
        reason: &str,
        throttle: Option<ThrottleAudit>,
        handshake_millis: Option<u64>,
        warnings: &[String],
    ) -> Result<(), ComplianceError> {
        let timestamp = timestamp_string();
        let mut entry = Map::new();
        entry.insert("timestamp".to_owned(), Value::String(timestamp));
        entry.insert(
            "event".to_owned(),
            Value::String("handshake_rejected".to_owned()),
        );
        entry.insert("mode".to_owned(), Value::String(mode.as_label().to_owned()));
        entry.insert(
            "remote_hash".to_owned(),
            Value::String(self.remote_digest(remote)),
        );
        entry.insert(
            "descriptor_commit_hash".to_owned(),
            descriptor_commit
                .map(|bytes| Value::String(self.keyed_hash_hex(HASH_DOMAIN_DESCRIPTOR, bytes)))
                .unwrap_or(Value::Null),
        );
        entry.insert("reason".to_owned(), Value::String(reason.to_owned()));
        if let Some(throttle) = throttle {
            let mut throttle_entry = Map::new();
            throttle_entry.insert("scope".to_owned(), Value::String(throttle.scope.to_owned()));
            if let Some(cooldown) = throttle.cooldown {
                throttle_entry.insert("cooldown_secs".to_owned(), Value::from(cooldown.as_secs()));
                throttle_entry.insert(
                    "cooldown_millis".to_owned(),
                    Value::from(cooldown.as_millis() as u64),
                );
            }
            if let Some(window) = throttle.window {
                throttle_entry.insert("window_secs".to_owned(), Value::from(window.as_secs()));
                throttle_entry.insert(
                    "window_millis".to_owned(),
                    Value::from(window.as_millis() as u64),
                );
            }
            if let Some(burst) = throttle.burst_limit {
                throttle_entry.insert("burst_limit".to_owned(), Value::from(burst));
            }
            if let Some(max_entries) = throttle.max_entries {
                throttle_entry.insert("max_entries".to_owned(), Value::from(max_entries as u64));
            }
            if let Some(observed) = throttle.observed_gap {
                throttle_entry.insert(
                    "observed_gap_millis".to_owned(),
                    Value::from(observed.as_millis() as u64),
                );
            }
            entry.insert("throttle".to_owned(), Value::Object(throttle_entry));
        }
        if let Some(millis) = handshake_millis {
            entry.insert("handshake_millis".to_owned(), Value::from(millis));
        }
        if !warnings.is_empty() {
            entry.insert(
                "warnings".to_owned(),
                Value::Array(warnings.iter().cloned().map(Value::String).collect()),
            );
        }
        self.note(entry)
    }
    /// Record the closure of a circuit along with selected telemetry.
    #[allow(clippy::too_many_arguments)]
    pub fn log_circuit_closed(
        &self,
        remote: SocketAddr,
        mode: RelayMode,
        circuit_id: u64,
        lifetime_millis: Option<u64>,
        kem: Option<&str>,
        signatures: Option<&[(String, bool)]>,
        padding: Option<u16>,
        active_circuits: u64,
        reason: &str,
    ) -> Result<(), ComplianceError> {
        let timestamp = timestamp_string();
        let mut entry = Map::new();
        entry.insert("timestamp".to_owned(), Value::String(timestamp));
        entry.insert(
            "event".to_owned(),
            Value::String("circuit_closed".to_owned()),
        );
        entry.insert("mode".to_owned(), Value::String(mode.as_label().to_owned()));
        entry.insert(
            "remote_hash".to_owned(),
            Value::String(self.remote_digest(remote)),
        );
        entry.insert(
            "circuit_hash".to_owned(),
            Value::String(self.keyed_hash_hex(HASH_DOMAIN_CIRCUIT, &circuit_id.to_be_bytes())),
        );
        entry.insert(
            "lifetime_millis".to_owned(),
            lifetime_millis.map(Value::from).unwrap_or(Value::Null),
        );
        entry.insert(
            "kem".to_owned(),
            kem.map(|value| Value::String(value.to_owned()))
                .unwrap_or(Value::Null),
        );
        let signatures_value = signatures
            .map(|items| {
                items
                    .iter()
                    .map(|(id, required)| {
                        let mut sig = Map::new();
                        sig.insert("id".to_owned(), Value::String(id.clone()));
                        sig.insert("required".to_owned(), Value::from(*required));
                        Value::Object(sig)
                    })
                    .collect::<Vec<_>>()
            })
            .map(Value::Array)
            .unwrap_or(Value::Null);
        entry.insert("signatures".to_owned(), signatures_value);
        entry.insert(
            "padding".to_owned(),
            padding.map(Value::from).unwrap_or(Value::Null),
        );
        entry.insert("active_circuits".to_owned(), Value::from(active_circuits));
        entry.insert("reason".to_owned(), Value::String(reason.to_owned()));
        self.keep(entry)
    }
    /// Record an exit route before it opens.
    ///
    /// # Errors
    /// Reports a record that is not durable. The relay must refuse the route.
    #[allow(clippy::too_many_arguments)]
    pub async fn permit_exit_route(
        &self,
        remote: SocketAddr,
        mode: RelayMode,
        stream: &'static str,
        authenticated: bool,
        channel_id: &[u8; 32],
        route_id: &[u8; 32],
        stream_id: &[u8; 32],
        access_kind: &str,
        padding_budget_ms: Option<u16>,
        exit_multiaddr: Option<&str>,
        adapter_target: &str,
    ) -> Result<(), ComplianceError> {
        let timestamp = timestamp_string();
        let mut entry = Map::new();
        entry.insert("timestamp".to_owned(), Value::String(timestamp));
        entry.insert(
            "event".to_owned(),
            Value::String("exit_route_opened".to_owned()),
        );
        entry.insert("mode".to_owned(), Value::String(mode.as_label().to_owned()));
        entry.insert(
            "remote_hash".to_owned(),
            Value::String(self.remote_digest(remote)),
        );
        entry.insert("stream".to_owned(), Value::String(stream.to_owned()));
        entry.insert("authenticated".to_owned(), Value::from(authenticated));
        entry.insert(
            "channel_hash".to_owned(),
            Value::String(self.keyed_hash_hex(HASH_DOMAIN_CHANNEL, channel_id)),
        );
        entry.insert(
            "route_hash".to_owned(),
            Value::String(self.keyed_hash_hex(HASH_DOMAIN_ROUTE, route_id)),
        );
        entry.insert(
            "stream_hash".to_owned(),
            Value::String(self.keyed_hash_hex(HASH_DOMAIN_STREAM, stream_id)),
        );
        entry.insert(
            "access_kind".to_owned(),
            Value::String(access_kind.to_owned()),
        );
        entry.insert(
            "padding_budget_ms".to_owned(),
            padding_budget_ms.map(Value::from).unwrap_or(Value::Null),
        );
        entry.insert(
            "exit_multiaddr_hash".to_owned(),
            exit_multiaddr
                .map(|address| {
                    Value::String(
                        self.keyed_hash_hex(HASH_DOMAIN_EXIT_MULTIADDR, address.as_bytes()),
                    )
                })
                .unwrap_or(Value::Null),
        );
        entry.insert(
            "adapter_target_hash".to_owned(),
            Value::String(
                self.keyed_hash_hex(HASH_DOMAIN_ADAPTER_TARGET, adapter_target.as_bytes()),
            ),
        );
        self.permit(entry).await
    }
    /// Record a rejected exit route attempt.
    pub fn log_exit_route_reject(
        &self,
        remote: SocketAddr,
        mode: RelayMode,
        stream: Option<&str>,
        channel_id: Option<&[u8; 32]>,
        reason: &str,
    ) -> Result<(), ComplianceError> {
        let timestamp = timestamp_string();
        let mut entry = Map::new();
        entry.insert("timestamp".to_owned(), Value::String(timestamp));
        entry.insert(
            "event".to_owned(),
            Value::String("exit_route_rejected".to_owned()),
        );
        entry.insert("mode".to_owned(), Value::String(mode.as_label().to_owned()));
        entry.insert(
            "remote_hash".to_owned(),
            Value::String(self.remote_digest(remote)),
        );
        entry.insert(
            "stream".to_owned(),
            stream
                .map(|value| Value::String(value.to_owned()))
                .unwrap_or(Value::Null),
        );
        entry.insert(
            "channel_hash".to_owned(),
            channel_id
                .map(|channel_id| {
                    Value::String(self.keyed_hash_hex(HASH_DOMAIN_CHANNEL, channel_id))
                })
                .unwrap_or(Value::Null),
        );
        entry.insert("reason".to_owned(), Value::String(reason.to_owned()));
        self.note(entry)
    }
    /// Record why an opened exit route ended.
    pub fn log_exit_route_closed(
        &self,
        remote: SocketAddr,
        mode: RelayMode,
        stream: &'static str,
        channel_id: &[u8; 32],
        reason: &str,
        lifetime: Duration,
    ) -> Result<(), ComplianceError> {
        let timestamp = timestamp_string();
        let mut entry = Map::new();
        entry.insert("timestamp".to_owned(), Value::String(timestamp));
        entry.insert(
            "event".to_owned(),
            Value::String("exit_route_closed".to_owned()),
        );
        entry.insert("mode".to_owned(), Value::String(mode.as_label().to_owned()));
        entry.insert(
            "remote_hash".to_owned(),
            Value::String(self.remote_digest(remote)),
        );
        entry.insert("stream".to_owned(), Value::String(stream.to_owned()));
        entry.insert(
            "channel_hash".to_owned(),
            Value::String(self.keyed_hash_hex(HASH_DOMAIN_CHANNEL, channel_id)),
        );
        entry.insert(
            "lifetime_millis".to_owned(),
            Value::from(u64::try_from(lifetime.as_millis()).unwrap_or(u64::MAX)),
        );
        entry.insert("reason".to_owned(), Value::String(reason.to_owned()));
        self.keep(entry)
    }
    /// Record the ingestion result of a blinded bandwidth proof.
    ///
    /// # Errors
    /// Reports the record of an accepted proof that is not durable. The relay must not count
    /// that proof.
    #[allow(clippy::too_many_arguments)]
    pub async fn log_bandwidth_proof(
        &self,
        remote: SocketAddr,
        mode: RelayMode,
        measurement_id: &[u8; 32],
        relay_id: &[u8; 32],
        epoch: u32,
        verified_bytes: u128,
        sample_count: u16,
        jitter_p95_ms: u16,
        confidence_per_mille: u16,
        issued_at_unix: u64,
        verifier_label: &str,
        accepted: bool,
        reason: Option<&str>,
    ) -> Result<(), ComplianceError> {
        let timestamp = timestamp_string();
        let mut entry = Map::new();
        entry.insert("timestamp".to_owned(), Value::String(timestamp));
        entry.insert(
            "event".to_owned(),
            Value::String("bandwidth_proof".to_owned()),
        );
        entry.insert("mode".to_owned(), Value::String(mode.as_label().to_owned()));
        entry.insert(
            "remote_hash".to_owned(),
            Value::String(self.remote_digest(remote)),
        );
        entry.insert(
            "measurement_hash".to_owned(),
            Value::String(self.keyed_hash_hex(HASH_DOMAIN_MEASUREMENT, measurement_id)),
        );
        entry.insert(
            "relay_hash".to_owned(),
            Value::String(self.keyed_hash_hex(HASH_DOMAIN_RELAY, relay_id)),
        );
        entry.insert("epoch".to_owned(), Value::from(epoch));
        entry.insert(
            "verified_bytes".to_owned(),
            Value::String(verified_bytes.to_string()),
        );
        entry.insert("sample_count".to_owned(), Value::from(sample_count));
        entry.insert("jitter_p95_ms".to_owned(), Value::from(jitter_p95_ms));
        entry.insert(
            "confidence_per_mille".to_owned(),
            Value::from(confidence_per_mille),
        );
        entry.insert("issued_at".to_owned(), Value::from(issued_at_unix));
        entry.insert(
            "verifier_hash".to_owned(),
            Value::String(self.keyed_hash_hex(HASH_DOMAIN_VERIFIER, verifier_label.as_bytes())),
        );
        entry.insert("accepted".to_owned(), Value::from(accepted));
        entry.insert(
            "status".to_owned(),
            Value::String(if accepted {
                "accepted".to_owned()
            } else {
                "discarded".to_owned()
            }),
        );
        entry.insert(
            "reason".to_owned(),
            reason
                .map(|text| Value::String(text.to_owned()))
                .unwrap_or(Value::Null),
        );
        if accepted {
            self.permit(entry).await
        } else {
            self.note(entry)
        }
    }
    /// Wait at most `limit` until the disk has taken or refused every record so far.
    ///
    /// The result is the number of records that it still has to answer for. Those that it refused
    /// are in the count of lost records.
    pub async fn flush(&self, limit: Duration) -> u64 {
        let _ = tokio::time::timeout(limit, self.writer.flush()).await;
        self.writer.open()
    }
    async fn permit(&self, entry: Map) -> Result<(), ComplianceError> {
        let line = self.render(entry)?;
        Ok(self.writer.permit(line).await?)
    }
    fn keep(&self, entry: Map) -> Result<(), ComplianceError> {
        let line = self.render(entry).inspect_err(|_| self.writer.lose(1))?;
        self.writer.keep(line);
        Ok(())
    }
    fn note(&self, entry: Map) -> Result<(), ComplianceError> {
        let line = self.render(entry).inspect_err(|_| self.writer.lose(1))?;
        self.writer.note(line);
        Ok(())
    }
    /// Render one line. It must fit into an empty log file.
    fn render(&self, entry: Map) -> Result<String, ComplianceError> {
        let line = json::to_string(&Value::Object(entry))?;
        let bytes = line.len().saturating_add(1);
        if u64::try_from(bytes).map_or(true, |bytes| bytes > self.max_bytes) {
            return Err(ComplianceError::EntryTooLarge {
                bytes,
                limit: self.max_bytes,
            });
        }
        Ok(line)
    }
    /// Identify the network that the quotas count, so that connections of one client match.
    fn remote_digest(&self, remote: SocketAddr) -> String {
        let network = crate::client_network(remote.ip()).to_string();
        self.keyed_hash_hex(HASH_DOMAIN_REMOTE, network.as_bytes())
    }
    fn keyed_hash_hex(&self, domain: &[u8], bytes: &[u8]) -> String {
        let mut hasher = Blake3Hasher::new_keyed(&self.hash_key);
        hasher.update(domain);
        hasher.update(&[0]);
        hasher.update(bytes);
        let mut digest = hasher.finalize();
        let encoded = digest.to_hex().to_string();
        zeroize::Zeroize::zeroize(&mut digest);
        zeroize::Zeroize::zeroize(&mut hasher);
        encoded
    }
}

impl std::fmt::Debug for ComplianceLogger {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ComplianceLogger")
            .field("hash_key", &"<redacted>")
            .field("max_bytes", &self.max_bytes)
            .finish_non_exhaustive()
    }
}

impl Drop for ComplianceLogger {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.hash_key);
    }
}
#[cfg(any(unix, windows))]
fn open_writer(
    config: &ComplianceConfig,
    lost: Arc<AtomicU64>,
) -> Result<RecordWriter, ComplianceError> {
    let log = log_file::LogFile::open(config)?;
    RecordWriter::spawn(log, lost).map_err(|error| {
        ComplianceError::Config(format!(
            "failed to start the compliance log writer: {error}"
        ))
    })
}
#[cfg(not(any(unix, windows)))]
fn open_writer(
    _config: &ComplianceConfig,
    _lost: Arc<AtomicU64>,
) -> Result<RecordWriter, ComplianceError> {
    Err(ComplianceError::Config(
        "compliance persistence requires native filesystem custody guarantees".to_owned(),
    ))
}
fn timestamp_string() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}
#[cfg(all(test, feature = "runtime"))]
impl ComplianceLogger {
    /// A log whose disk refuses every record.
    pub(crate) fn on_a_broken_disk() -> Self {
        struct BrokenDisk;
        impl writer::RecordSink for BrokenDisk {
            type Error = std::io::Error;
            fn append(&mut self, _: &[String], _: u64) -> Result<(), Self::Error> {
                Err(std::io::Error::other("injected disk failure"))
            }
        }
        Self {
            hash_key: [0x55; 32],
            max_bytes: u64::MAX,
            writer: RecordWriter::spawn(BrokenDisk, Arc::default()).expect("start the writer"),
        }
    }
}
#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;
    use crate::capability::{
        GreaseEntry, KemAdvertisement, KemId, NegotiatedCapabilities, SignatureAdvertisement,
        SignatureId,
    };
    use norito::json::{self, Value as JsonValue};
    #[cfg(windows)]
    use std::os::windows::fs::symlink_file as symlink;
    use std::{
        fs,
        net::{IpAddr, Ipv4Addr, SocketAddr},
        path::Path,
        sync::atomic::Ordering,
    };
    #[cfg(unix)]
    use std::{
        fs::{DirBuilder, OpenOptions},
        io::Write as _,
        os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
    };
    #[cfg(unix)]
    use tempfile::tempdir;
    /// Longer than any test should take, so only a hang reaches it.
    const HANG: Duration = Duration::from_secs(600);
    const TEST_HASH_KEY: [u8; 32] = [
        0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F,
        0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E,
        0x1F, 0x20,
    ];

    fn expected_hash(domain: &[u8], value: &[u8]) -> String {
        let mut hasher = Blake3Hasher::new_keyed(&TEST_HASH_KEY);
        hasher.update(domain);
        hasher.update(&[0]);
        hasher.update(value);
        hasher.finalize().to_hex().to_string()
    }

    #[cfg(windows)]
    fn create_private_dir(path: &Path) {
        iroha_fs::PrivateDirectory::open_or_create(path).expect("create private directory");
    }
    #[cfg(unix)]
    fn create_private_dir(path: &Path) {
        let mut builder = DirBuilder::new();
        builder.mode(0o700);
        builder.create(path).expect("create private directory");
    }
    #[cfg(windows)]
    fn private_tempdir() -> crate::tests::PrivateTestDir {
        crate::tests::private_test_tempdir_in(std::env::temp_dir())
    }
    #[cfg(unix)]
    fn private_tempdir() -> tempfile::TempDir {
        let temp = tempdir().expect("tempdir");
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700))
            .expect("protect tempdir");
        temp
    }
    #[cfg(windows)]
    fn write_hash_key(directory: &Path) -> PathBuf {
        let name = "compliance-hash-key.hex";
        iroha_fs::PrivateDirectory::open(directory)
            .expect("private parent")
            .write_atomic(
                name,
                hex::encode(TEST_HASH_KEY).as_bytes(),
                iroha_fs::PublishMode::CreateNew,
            )
            .expect("private hash key");
        directory.join(name)
    }
    #[cfg(unix)]
    fn write_hash_key(directory: &Path) -> PathBuf {
        let path = directory.join("compliance-hash-key.hex");
        let mut options = OpenOptions::new();
        let mut file = options
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
            .expect("create hash key");
        file.write_all(hex::encode(TEST_HASH_KEY).as_bytes())
            .expect("write hash key");
        file.sync_all().expect("sync hash key");
        path
    }
    /// Open the log. It may not lose a record unless the test asks for `lost`.
    fn open(config: &ComplianceConfig) -> Result<Option<ComplianceLogger>, ComplianceError> {
        ComplianceLogger::from_config(config, Arc::default())
    }
    fn build_logger() -> (
        ComplianceLogger,
        std::path::PathBuf,
        crate::tests::PrivateTestDir,
    ) {
        let temp = private_tempdir();
        let log_path = temp.path().join("compliance.jsonl");
        let hash_salt_path = write_hash_key(temp.path());
        let mut config = ComplianceConfig {
            enable: true,
            log_path: Some(log_path.clone()),
            hash_salt_path: Some(hash_salt_path),
            max_log_bytes: 0,
            max_backup_files: 0,
            pipeline_spool_dir: None,
        };
        config.apply_defaults().expect("defaults");
        let logger = open(&config).expect("logger result").expect("logger");
        (logger, log_path, temp)
    }
    fn sample_negotiated() -> NegotiatedCapabilities {
        NegotiatedCapabilities {
            kem: KemAdvertisement {
                id: KemId::MlKem768,
                required: true,
            },
            signatures: vec![SignatureAdvertisement {
                id: SignatureId::Dilithium3,
                required: true,
            }],
            padding: 1024,
            descriptor_commit: None,
            grease: vec![GreaseEntry {
                ty: 0xFFFF,
                value: vec![0xAA, 0xBB, 0xCC],
            }],
            constant_rate: None,
        }
    }
    #[tokio::test]
    async fn circuit_closed_event_logged() {
        let (logger, log_path, _temp) = build_logger();
        let debug = format!("{logger:?}");
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains(&hex::encode(TEST_HASH_KEY)));
        let remote = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 4433);
        let signatures = vec![("dilithium3".to_owned(), true)];
        logger
            .log_circuit_closed(
                remote,
                RelayMode::Entry,
                7,
                Some(1_234),
                Some("mlkem768"),
                Some(signatures.as_slice()),
                Some(512),
                3,
                "application_closed",
            )
            .expect("log circuit closed");
        assert_eq!(logger.flush(HANG).await, 0);
        let contents = std::fs::read_to_string(log_path).expect("read log");
        let line = contents.lines().next().expect("line");
        let value: JsonValue = norito::json::from_str(line).expect("json value");
        let expected_remote_hash =
            expected_hash(HASH_DOMAIN_REMOTE, remote.ip().to_string().as_bytes());
        assert_eq!(value["event"].as_str().unwrap(), "circuit_closed");
        assert_eq!(value["mode"].as_str().unwrap(), "entry");
        assert_eq!(value["remote_hash"].as_str().unwrap(), expected_remote_hash);
        assert_eq!(
            value["circuit_hash"].as_str().unwrap(),
            expected_hash(HASH_DOMAIN_CIRCUIT, &7_u64.to_be_bytes())
        );
        assert_eq!(value["lifetime_millis"].as_u64().unwrap(), 1_234);
        assert_eq!(value["kem"].as_str().unwrap(), "mlkem768");
        assert_eq!(value["padding"].as_u64().unwrap(), 512);
        assert_eq!(value["active_circuits"].as_u64().unwrap(), 3);
        assert_eq!(value["reason"].as_str().unwrap(), "application_closed");
        let signature = value["signatures"]
            .as_array()
            .expect("signatures array")
            .first()
            .expect("signature entry");
        assert_eq!(signature["id"].as_str().unwrap(), "dilithium3");
        assert!(signature["required"].as_bool().expect("required bool"));
    }
    #[tokio::test]
    async fn connections_of_one_client_have_the_same_hash() {
        let (logger, _log_path, _temp) = build_logger();
        let digest = |remote: &str| logger.remote_digest(remote.parse().expect("address"));
        let client = digest("192.0.2.1:4000");
        assert_eq!(client, digest("192.0.2.1:4001"));
        assert_eq!(client, digest("[::ffff:192.0.2.1]:4000"));
        assert_ne!(client, digest("192.0.2.2:4000"));
        let client = digest("[2001:db8:0:1::1]:4000");
        assert_eq!(client, digest("[2001:db8:0:1:ffff::2]:5000"));
        assert_ne!(client, digest("[2001:db8:0:2::1]:4000"));
    }
    #[tokio::test]
    async fn exit_route_events_logged() {
        let (logger, log_path, _temp) = build_logger();
        let remote = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9000);
        let channel = [0x11u8; 32];
        let route = [0x22u8; 32];
        let stream = [0x33u8; 32];
        logger
            .permit_exit_route(
                remote,
                RelayMode::Exit,
                "kaigi-stream",
                true,
                &channel,
                &route,
                &stream,
                "Authenticated",
                Some(50),
                Some("/dns/example.com/tcp/443"),
                "wss://example.com/socket",
            )
            .await
            .expect("log exit open");
        logger
            .log_exit_route_reject(
                remote,
                RelayMode::Exit,
                Some("kaigi-stream"),
                Some(&channel),
                "route missing",
            )
            .expect("log exit reject");
        logger
            .log_exit_route_closed(
                remote,
                RelayMode::Exit,
                "kaigi-stream",
                &channel,
                "lease_expired",
                Duration::from_millis(1_250),
            )
            .expect("log exit close");
        assert_eq!(logger.flush(HANG).await, 0);
        let contents = std::fs::read_to_string(&log_path).expect("read log");
        let mut lines = contents.lines();
        let open: JsonValue = norito::json::from_str(lines.next().unwrap()).unwrap();
        let reject: JsonValue = norito::json::from_str(lines.next().unwrap()).unwrap();
        let closed: JsonValue = norito::json::from_str(lines.next().unwrap()).unwrap();
        assert_eq!(open["event"].as_str().unwrap(), "exit_route_opened");
        assert_eq!(open["mode"].as_str().unwrap(), "exit");
        assert_eq!(open["stream"].as_str().unwrap(), "kaigi-stream");
        assert!(open["authenticated"].as_bool().unwrap());
        assert_eq!(
            open["channel_hash"].as_str().unwrap(),
            expected_hash(HASH_DOMAIN_CHANNEL, &channel)
        );
        assert_eq!(
            open["route_hash"].as_str().unwrap(),
            expected_hash(HASH_DOMAIN_ROUTE, &route)
        );
        assert_eq!(
            open["stream_hash"].as_str().unwrap(),
            expected_hash(HASH_DOMAIN_STREAM, &stream)
        );
        assert_eq!(open["access_kind"].as_str().unwrap(), "Authenticated");
        assert_eq!(open["padding_budget_ms"].as_u64().unwrap(), 50);
        let expected_exit_hash =
            expected_hash(HASH_DOMAIN_EXIT_MULTIADDR, b"/dns/example.com/tcp/443");
        assert_eq!(
            open["exit_multiaddr_hash"].as_str().unwrap(),
            expected_exit_hash
        );
        let expected_target_hash =
            expected_hash(HASH_DOMAIN_ADAPTER_TARGET, b"wss://example.com/socket");
        assert_eq!(
            open["adapter_target_hash"].as_str().unwrap(),
            expected_target_hash
        );
        assert_eq!(reject["event"].as_str().unwrap(), "exit_route_rejected");
        assert_eq!(reject["stream"].as_str().unwrap(), "kaigi-stream");
        assert_eq!(reject["channel_hash"], open["channel_hash"]);
        assert_eq!(reject["reason"].as_str().unwrap(), "route missing");
        assert_eq!(closed["event"].as_str().unwrap(), "exit_route_closed");
        assert_eq!(closed["mode"].as_str().unwrap(), "exit");
        assert_eq!(closed["stream"].as_str().unwrap(), "kaigi-stream");
        assert_eq!(closed["remote_hash"], open["remote_hash"]);
        assert_eq!(closed["channel_hash"], open["channel_hash"]);
        assert_eq!(closed["lifetime_millis"].as_u64().unwrap(), 1_250);
        assert_eq!(closed["reason"].as_str().unwrap(), "lease_expired");
        assert!(!contents.contains(&hex::encode(channel)));
    }
    #[tokio::test]
    async fn spool_writes_handshake_payload() {
        let temp = private_tempdir();
        let log_path = temp.path().join("compliance.jsonl");
        let spool_dir = temp.path().join("spool");
        create_private_dir(&spool_dir);
        let mut config = ComplianceConfig {
            enable: true,
            log_path: Some(log_path),
            hash_salt_path: Some(write_hash_key(temp.path())),
            max_log_bytes: 0,
            max_backup_files: 0,
            pipeline_spool_dir: Some(spool_dir.clone()),
        };
        config.apply_defaults().expect("defaults");
        let logger = open(&config).expect("logger result").expect("logger");
        let negotiated = sample_negotiated();
        let remote = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9001);
        logger
            .log_handshake_success(
                remote,
                RelayMode::Entry,
                None,
                &negotiated,
                &[],
                HandshakeSuite::Nk2Hybrid,
                12,
                512,
                None,
            )
            .await
            .expect("write handshake spool entry");
        let entries: Vec<_> = fs::read_dir(&spool_dir)
            .expect("read spool dir")
            .collect::<Result<_, _>>()
            .expect("spool entries");
        assert_eq!(entries.len(), 1, "expected one spool file");
        let payload = fs::read_to_string(entries[0].path()).expect("read spool payload");
        let value: JsonValue = norito::json::from_str(&payload).expect("parse spool json");
        assert_eq!(value["event"].as_str().unwrap(), "handshake_accepted");
        let expected_hash = expected_hash(HASH_DOMAIN_REMOTE, remote.ip().to_string().as_bytes());
        assert_eq!(value["remote_hash"].as_str().unwrap(), expected_hash);
        #[cfg(unix)]
        {
            let metadata = fs::metadata(entries[0].path()).expect("spool metadata");
            assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
            assert_eq!(metadata.nlink(), 1);
        }
        #[cfg(windows)]
        iroha_fs::RetainedFile::open_private(entries[0].path())
            .expect("single-link, protected spool original");
    }

    #[test]
    fn compliance_paths_reject_aliases_links_and_permissive_custody() {
        let temp = private_tempdir();
        let target = temp.path().join("target");
        #[cfg(windows)]
        drop(iroha_fs::RetainedFile::create_new_private(&target).expect("private target"));
        fs::write(&target, b"do not modify").expect("write target");
        #[cfg(unix)]
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).expect("protect target");
        let link = temp.path().join("compliance.jsonl");
        symlink(&target, &link).expect("create log symlink");
        let mut config = ComplianceConfig {
            log_path: Some(link),
            ..private_config(temp.path())
        };
        config.apply_defaults().expect("defaults");
        assert!(open(&config).is_err());
        assert_eq!(fs::read(&target).expect("read target"), b"do not modify");

        let permissive = temp.path().join("permissive");
        #[cfg(unix)]
        {
            create_private_dir(&permissive);
            fs::set_permissions(&permissive, fs::Permissions::from_mode(0o750))
                .expect("make directory permissive");
        }
        #[cfg(windows)]
        fs::create_dir(&permissive).expect("directory without a protected DACL");
        config.log_path = Some(permissive.join("compliance.jsonl"));
        assert!(open(&config).is_err());

        config.log_path = Some(PathBuf::from("relative-compliance.jsonl"));
        assert!(open(&config).is_err());
    }

    #[test]
    fn compliance_logger_requires_key_even_without_prior_config_validation() {
        let temp = private_tempdir();
        let log_path = temp.path().join("compliance.jsonl");
        let config = ComplianceConfig {
            hash_salt_path: None,
            ..private_config(temp.path())
        };
        assert!(matches!(
            open(&config),
            Err(ComplianceError::Config(message)) if message.contains("anonymisation key")
        ));
        assert!(!log_path.exists());
    }

    #[tokio::test]
    async fn concurrent_records_are_complete_json_lines() {
        let (logger, log_path, _temp) = build_logger();
        let logger = Arc::new(logger);
        let mut tasks = tokio::task::JoinSet::new();
        for worker in 0..8 {
            let logger = Arc::clone(&logger);
            tasks.spawn(async move {
                for sequence in 0..32 {
                    let mut entry = Map::new();
                    entry.insert("worker".to_owned(), Value::from(worker));
                    entry.insert("sequence".to_owned(), Value::from(sequence));
                    logger.permit(entry).await.expect("durable record");
                }
            });
        }
        while let Some(task) = tasks.join_next().await {
            task.expect("worker");
        }
        let contents = fs::read_to_string(log_path).expect("read log");
        let mut next = [0; 8];
        for line in contents.lines() {
            let entry: JsonValue = json::from_str(line).expect("complete JSON line");
            let worker =
                usize::try_from(entry["worker"].as_u64().expect("worker")).expect("worker index");
            assert_eq!(entry["sequence"].as_u64(), Some(next[worker]));
            next[worker] += 1;
        }
        assert_eq!(next, [32; 8]);
    }
    fn private_config(directory: &Path) -> ComplianceConfig {
        ComplianceConfig {
            enable: true,
            log_path: Some(directory.join("compliance.jsonl")),
            hash_salt_path: Some(write_hash_key(directory)),
            ..ComplianceConfig::default()
        }
    }
    #[tokio::test]
    async fn a_failing_disk_refuses_actions_and_counts_everything_else() {
        let temp = private_tempdir();
        let spool = temp.path().join("spool");
        create_private_dir(&spool);
        let config = ComplianceConfig {
            pipeline_spool_dir: Some(spool.clone()),
            #[cfg(windows)]
            max_log_bytes: 64 * 1024,
            ..private_config(temp.path())
        };
        // NTFS pins the spool directory. Force a real disk refusal by filling the log
        // and occupying the next backup name with a directory.
        #[cfg(windows)]
        {
            let log = iroha_fs::RetainedFile::create_new_private(config.log_path().expect("log"))
                .expect("create log");
            log.file().set_len(config.max_log_bytes).expect("fill log");
            create_private_dir(&temp.path().join("compliance.jsonl.1"));
        }
        let lost = Arc::<AtomicU64>::default();
        let logger = ComplianceLogger::from_config(&config, Arc::clone(&lost))
            .expect("logger result")
            .expect("logger");
        // Without its spool directory, the log takes no record.
        #[cfg(unix)]
        fs::remove_dir(&spool).expect("remove spool");
        let remote = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9_002);
        let accepted = logger
            .log_handshake_success(
                remote,
                RelayMode::Entry,
                None,
                &sample_negotiated(),
                &[],
                HandshakeSuite::Nk2Hybrid,
                1,
                1,
                None,
            )
            .await;
        assert!(matches!(
            accepted,
            Err(ComplianceError::Record(RecordError::NotDurable))
        ));
        assert_eq!(lost.load(Ordering::Relaxed), 0, "the caller knows");
        logger
            .log_exit_route_reject(remote, RelayMode::Entry, None, None, "refused")
            .expect("queued");
        assert_eq!(logger.flush(HANG).await, 0);
        assert_eq!(lost.load(Ordering::Relaxed), 1);
    }
    #[tokio::test]
    async fn a_bounded_flush_reports_what_the_disk_has_not_answered_for() {
        /// A disk that hangs until the test lets it go.
        struct Stuck(std::sync::mpsc::Receiver<()>);
        impl writer::RecordSink for Stuck {
            type Error = std::io::Error;
            fn append(&mut self, _: &[String], _: u64) -> std::io::Result<()> {
                let _ = self.0.recv();
                Ok(())
            }
        }
        let (release, stuck) = std::sync::mpsc::channel();
        let logger = ComplianceLogger {
            hash_key: TEST_HASH_KEY,
            max_bytes: 1_024,
            writer: RecordWriter::spawn(Stuck(stuck), Arc::default()).expect("writer"),
        };
        for _ in 0..3 {
            logger.keep(Map::new()).expect("queued");
        }
        assert_eq!(logger.flush(Duration::from_millis(20)).await, 3);
        drop(release);
        assert_eq!(logger.flush(HANG).await, 0);
    }
    #[tokio::test]
    async fn an_oversized_record_is_counted_and_never_written() {
        let temp = private_tempdir();
        let config = ComplianceConfig {
            max_log_bytes: 128,
            ..private_config(temp.path())
        };
        let lost = Arc::<AtomicU64>::default();
        let logger = ComplianceLogger::from_config(&config, Arc::clone(&lost))
            .expect("logger result")
            .expect("logger");
        let entry = || {
            let mut entry = Map::new();
            entry.insert("reason".to_owned(), Value::String("x".repeat(128)));
            entry
        };
        let too_large = |result| {
            matches!(
                result,
                Err(ComplianceError::EntryTooLarge { limit: 128, .. })
            )
        };
        assert!(too_large(logger.permit(entry()).await));
        assert_eq!(lost.load(Ordering::Relaxed), 0, "the caller knows");
        assert!(too_large(logger.keep(entry())));
        assert!(too_large(logger.note(entry())));
        assert_eq!(lost.load(Ordering::Relaxed), 2);
        assert_eq!(logger.flush(HANG).await, 0);
        let log = fs::read_to_string(temp.path().join("compliance.jsonl")).expect("log");
        assert_eq!(log.lines().count(), 1, "the log states the loss: {log}");
        assert!(log.contains("records_lost") && !log.contains("xxx"));
    }
    #[tokio::test]
    async fn success_log_includes_handshake_metrics() {
        let (logger, log_path, _temp) = build_logger();
        let negotiated = sample_negotiated();
        let warnings = vec!["client preferred NK3 but negotiated NK2".to_string()];
        logger
            .log_handshake_success(
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9_000),
                RelayMode::Entry,
                None,
                &negotiated,
                &warnings,
                HandshakeSuite::Nk2Hybrid,
                87,
                2_048,
                Some(42),
            )
            .await
            .expect("write log");
        let contents = fs::read_to_string(&log_path).expect("read log");
        let line = contents.lines().next().expect("line");
        let value: JsonValue = json::from_str(line).expect("json value");
        assert_eq!(value["handshake_millis"].as_u64(), Some(87));
        assert_eq!(value["handshake_bytes"].as_u64(), Some(2_048));
        assert_eq!(value["puzzle_verify_micros"].as_u64(), Some(42));
        let warnings_value = value["warnings"].as_array().expect("warnings array");
        assert_eq!(warnings_value.len(), 1);
    }
    #[tokio::test]
    async fn reject_log_surfaces_warnings_and_latency() {
        let (logger, log_path, _temp) = build_logger();
        let warnings = vec!["relay omitted suite_list capability".to_string()];
        logger
            .log_handshake_reject(
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9_001),
                RelayMode::Entry,
                None,
                "downgrade",
                None,
                Some(123),
                &warnings,
            )
            .expect("write log");
        assert_eq!(logger.flush(HANG).await, 0);
        let contents = fs::read_to_string(&log_path).expect("read log");
        let line = contents.lines().next().expect("line");
        let value: JsonValue = json::from_str(line).expect("json value");
        assert_eq!(value["handshake_millis"].as_u64(), Some(123));
        let warnings_value = value["warnings"].as_array().expect("warnings array");
        assert_eq!(warnings_value.len(), 1);
        assert_eq!(
            warnings_value[0].as_str(),
            Some("relay omitted suite_list capability")
        );
    }
    #[tokio::test]
    async fn bandwidth_proof_events_include_status() {
        let (logger, log_path, _temp) = build_logger();
        let remote = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9000);
        let measurement = [0xAB; 32];
        let relay_id = [0xCD; 32];
        let verifier = "relay@sora";
        logger
            .log_bandwidth_proof(
                remote,
                RelayMode::Entry,
                &measurement,
                &relay_id,
                42,
                9_765_625_u128,
                32,
                12,
                975,
                1_698_000,
                verifier,
                true,
                None,
            )
            .await
            .expect("log proof");
        logger
            .log_bandwidth_proof(
                remote,
                RelayMode::Entry,
                &measurement,
                &relay_id,
                42,
                9_765_625_u128,
                32,
                12,
                975,
                1_698_000,
                verifier,
                false,
                Some("duplicate_measurement"),
            )
            .await
            .expect("log duplicate");
        assert_eq!(logger.flush(HANG).await, 0);
        let contents = fs::read_to_string(&log_path).expect("read log");
        let mut lines = contents.lines();
        let accepted: JsonValue = json::from_str(lines.next().unwrap()).unwrap();
        let rejected: JsonValue = json::from_str(lines.next().unwrap()).unwrap();
        let expected_remote_hash =
            expected_hash(HASH_DOMAIN_REMOTE, remote.ip().to_string().as_bytes());
        assert_eq!(accepted["event"].as_str(), Some("bandwidth_proof"));
        assert_eq!(accepted["mode"].as_str(), Some("entry"));
        assert_eq!(
            accepted["remote_hash"].as_str(),
            Some(expected_remote_hash.as_str())
        );
        assert_eq!(
            accepted["measurement_hash"].as_str(),
            Some(expected_hash(HASH_DOMAIN_MEASUREMENT, &measurement).as_str())
        );
        assert_eq!(
            accepted["relay_hash"].as_str(),
            Some(expected_hash(HASH_DOMAIN_RELAY, &relay_id).as_str())
        );
        assert_eq!(accepted["epoch"].as_u64(), Some(42));
        assert_eq!(accepted["verified_bytes"].as_str(), Some("9765625"));
        assert!(accepted["reason"].is_null());
        assert!(accepted["accepted"].as_bool().unwrap());
        let verifier_hash = expected_hash(HASH_DOMAIN_VERIFIER, verifier.as_bytes());
        assert_eq!(
            accepted["verifier_hash"].as_str(),
            Some(verifier_hash.as_str())
        );
        assert!(!rejected["accepted"].as_bool().unwrap());
        assert_eq!(rejected["reason"].as_str(), Some("duplicate_measurement"));
    }
}
/// Errors that may occur while logging compliance events.
#[derive(Debug, Error)]
pub enum ComplianceError {
    #[error("I/O error while writing compliance log `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to render compliance log entry: {0}")]
    Json(#[from] json::Error),
    #[error("compliance log entry is {bytes} bytes; configured limit is {limit} bytes")]
    EntryTooLarge { bytes: usize, limit: u64 },
    #[error(transparent)]
    Record(#[from] RecordError),
    #[error("invalid compliance configuration: {0}")]
    Config(String),
}
