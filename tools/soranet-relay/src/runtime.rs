//! Runtime orchestration for the relay daemon.
#![allow(unexpected_cfgs)]
mod admission;
mod cover;
mod kaigi;
mod listener;
mod live_circuit;
#[cfg(any(test, feature = "loopback-testing"))]
pub mod loopback;
mod measurement;
mod preauth;
#[cfg(test)]
mod qualification;
mod service;
mod shutdown;
mod strict_lane;
mod strict_mux;
mod strict_transport;
mod uptime;
mod vpn_tunnel;
use bytes::Bytes;
use iroha_crypto::{
    Algorithm, KeyPair, PrivateKey,
    soranet::{
        certificate::{
            RelayCertificateBundleV2, leaf_certificate_spki_sha256, select_circuit_endpoint,
            select_vpn_endpoint,
        },
        constant_rate::{
            CONSTANT_RATE_CELL_BYTES, CONSTANT_RATE_DELIVERY_WINDOW,
            CONSTANT_RATE_MAX_PAYLOAD_BYTES, CellClass as AuthenticatedCellClass,
            ConstantRateError, ConstantRateOpener, ConstantRateReceivePacer, ConstantRateSealer,
            FixedRateScheduler as AuthenticatedFixedRateScheduler, MuxChannel, MuxFlags, MuxFrame,
            STRICT_CONSTANT_RATE_RECEIVE_GRACE_TICKS, TickKind, codec as constant_rate_codec,
        },
        handshake::{
            ClientHelloMetadata, DEFAULT_TLS_SERVER_NAME, HandshakeSuite,
            HarnessError as NoiseHandshakeError, MAX_HANDSHAKE_FRAME_LEN,
            RelayAuthenticationSignerV1, RuntimeParams as NoiseRuntimeParams, SORANET_QUIC_ALPN,
            SessionSecrets, inspect_client_hello, process_client_hello, update_suite_list,
        },
        pow::{
            self, SignedTicket, Ticket as PowTicket, TicketRevocationInsertStatus,
            TicketRevocationStore, TicketRevocationStoreLimits,
        },
        puzzle::{self, ChallengeBinding as PuzzleBinding},
        record::{RecordEndpoint, RecordLayer, RecordStreamContext, RecordStreamKind},
        token::{self, AdmissionToken, DecodeError as TokenDecodeError},
    },
};
use kaigi::{KAIGI_STREAM, KaigiCircuit, KaigiRoutes, serve_kaigi_stream};
use std::{
    collections::{HashMap, HashSet},
    fmt::{self, Write as _},
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    str::FromStr,
    sync::{Arc, LazyLock, Mutex as StdMutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
iroha_crypto::define_soranet_record_io_adapters!(soranet_record_io);
#[cfg(test)]
use crate::metrics::normalize_downgrade_reason;
use crate::{
    capability::{
        self, CapabilityError, CapabilityWarning, ConstantRateMode, GreaseEntry,
        NegotiatedCapabilities, ServerCapabilities, SignatureId, encode_relay_advertisement,
        negotiate_capabilities, parse_client_advertisement,
    },
    circuit::{CircuitAdmissionError, CircuitRegistry, PaddingBudget, PaddingBudgetError},
    compliance::{ComplianceError, ComplianceLogger, ThrottleAudit},
    config::{
        self, ConfigError, PaddingConfig, RelayConfig, RelayMode, clear_sensitive_bytes,
        read_bounded_direct_regular_file, read_bounded_private_regular_file,
    },
    congestion::{CongestionController, CongestionError, CongestionLease},
    constant_rate::ConstantRateProfileSpec,
    dos::{AttemptContext, DoSControls, ThrottleReason, TokenPolicyError},
    error::RelayError,
    exit::{ExitRouting, ExitStreamTag, RouteOpenFrame, RouteOpenFrameError, SensitiveBytes},
    guard,
    incentive_log::IncentiveLogger,
    incentives::{
        BandwidthProofIngest, EpochSummary, INCENTIVE_MAX_ACTIVE_EPOCHS_V1, IncentiveCapacityError,
        RelayPerformanceAccumulator, SnapshotKind,
    },
    metrics::{Metrics, VpnRuntimeState},
    privacy::{
        PrivacyAggregator, PrivacyEventBuffer, ProxyPolicyEventBuffer, RejectReason, ThrottleScope,
    },
    store_clock,
    vpn::VpnOverlay,
};
use cover::Cover;
use iroha_data_model::soranet::{
    RelayId,
    incentives::{RelayBandwidthProofV1, RelayComplianceStatusV1, RelayEpochMetricsV1},
    kaigi_route::KaigiRoutePathV1,
    privacy_metrics::{SoranetPowFailureReasonV1, SoranetPrivacyModeV1},
    vpn::VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1,
    vpn_session::VpnSessionOpenV1,
};
use iroha_model_base::metadata::Metadata;
use iroha_model_base::name::Name;
use iroha_primitives::json::Json;
use norito::{DecodeLimits, codec::Decode};
use quinn::{
    ClosedStream, Connection, Dir, Endpoint, Incoming, RecvStream, SendStream, Side, StreamId,
    TransportConfig, VarInt, crypto::rustls::QuicServerConfig as QuinnRustlsServerConfig,
};
use rand::{SeedableRng, rngs::StdRng};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use sha2::{Digest as _, Sha256};
use shutdown::ShutdownSignal;
use soranet_record_io::{RecordReader, RecordWriter};
use strict_transport::*;
use thiserror::Error;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream},
    net::{TcpListener, TcpStream},
    sync::{Mutex, Semaphore, mpsc},
    task::{JoinHandle, JoinSet},
    time::{Instant as TokioInstant, timeout},
};
use tracing::{debug, info, warn};
use vpn_tunnel::{PendingVpnOpen, VpnCircuit, VpnOpenError, VpnService, VpnTunnelIo};
struct AdminRenderContext<'a> {
    metrics: &'a Metrics,
    privacy: &'a PrivacyAggregator,
    privacy_events: &'a PrivacyEventBuffer,
    proxy_policy_events: &'a ProxyPolicyEventBuffer,
    performance: &'a Mutex<RelayPerformanceAccumulator>,
}
struct ParsedAdminRequest<'a> {
    method: &'a str,
    path: &'a str,
    bearer_token: Option<&'a str>,
}
#[derive(Clone)]
struct AdminResources {
    metrics: Arc<Metrics>,
    privacy: Arc<PrivacyAggregator>,
    privacy_events: Arc<PrivacyEventBuffer>,
    proxy_policy_events: Arc<ProxyPolicyEventBuffer>,
    performance: Arc<Mutex<RelayPerformanceAccumulator>>,
}
struct AdminAuthorization {
    token_hash: blake3::Hash,
}
impl fmt::Debug for AdminAuthorization {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AdminAuthorization")
            .field("token_hash", &"<redacted>")
            .finish()
    }
}
impl Drop for AdminAuthorization {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.token_hash);
    }
}
impl AdminAuthorization {
    fn load(path: &Path) -> Result<Self, ConfigError> {
        let mut bytes = read_bounded_private_regular_file(
            path,
            258,
            "SoraNet relay admin authentication token",
        )
        .map_err(|error| {
            ConfigError::Admin(format!(
                "failed to read admin_auth_token_path ({}): {error}",
                path.display()
            ))
        })?;
        let token_hash = Self::hash_token(&bytes);
        bytes.clear();
        Ok(Self {
            token_hash: token_hash?,
        })
    }
    fn hash_token(bytes: &[u8]) -> Result<blake3::Hash, ConfigError> {
        let token = std::str::from_utf8(bytes).map_err(|_| {
            ConfigError::Admin("admin authentication token must be valid UTF-8".to_string())
        })?;
        let token = token.trim_end_matches(['\r', '\n']);
        if !(32..=256).contains(&token.len()) {
            return Err(ConfigError::Admin(
                "admin authentication token must contain 32 to 256 bytes".to_string(),
            ));
        }
        if !token.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(ConfigError::Admin(
                "admin authentication token must contain only printable non-whitespace ASCII"
                    .to_string(),
            ));
        }
        Ok(Self::hash_sensitive_token(token.as_bytes()))
    }
    fn matches(&self, candidate: &str) -> bool {
        // `blake3::Hash` equality is constant-time, so the secret is never
        // compared byte-by-byte with an attacker-controlled prefix.
        let mut candidate_hash = Self::hash_sensitive_token(candidate.as_bytes());
        let matches = self.token_hash == candidate_hash;
        zeroize::Zeroize::zeroize(&mut candidate_hash);
        matches
    }
    fn hash_sensitive_token(token: &[u8]) -> blake3::Hash {
        let mut hasher = blake3::Hasher::new();
        hasher.update(token);
        let digest = hasher.finalize();
        zeroize::Zeroize::zeroize(&mut hasher);
        digest
    }
}
const PROMETHEUS_CONTENT_TYPE: &str = "text/plain; version=0.0.4";
const NDJSON_CONTENT_TYPE: &str = "application/x-ndjson";
const PLAIN_TEXT_CONTENT_TYPE: &str = "text/plain; charset=utf-8";
const SORANET_HANDSHAKE_LOG_TARGET: &str = "soranet.handshake";
const HANDSHAKE_STREAM_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_PAYLOAD_TIMEOUT: Duration = Duration::from_secs(5);
const ADMIN_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const ADMIN_RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);
const ADMIN_MAX_HEADER_BYTES_V1: usize = 16 * 1024;
const ADMIN_MAX_CONCURRENT_CONNECTIONS_V1: usize = 64;
// A pending slot spans address validation through circuit registry admission.
const QUIC_MAX_PENDING_HANDSHAKES_V1: usize = 64;
// Argon2 and ML-DSA admission verification must never execute on Tokio's
// reactor threads. Keep this process-wide corridor deliberately smaller than
// the pending-handshake limit: two maximum-memory puzzles are already
// substantial resident work. Other handshakes wait for their turn. Each of them
// holds a pending slot and stays under the deadline of its whole handshake,
// which bounds both the queue and the wait.
const MAX_BLOCKING_ADMISSION_JOBS_V1: usize = 2;
static BLOCKING_ADMISSION_GATE: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(MAX_BLOCKING_ADMISSION_JOBS_V1)));
const QUIC_TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const QUIC_APPLICATION_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
const QUIC_MAX_INCOMING_V1: usize = QUIC_MAX_PENDING_HANDSHAKES_V1;
const QUIC_INCOMING_BUFFER_BYTES_V1: u64 = 64 * 1024;
const QUIC_TOTAL_INCOMING_BUFFER_BYTES_V1: u64 =
    QUIC_INCOMING_BUFFER_BYTES_V1 * QUIC_MAX_INCOMING_V1 as u64;
const QUIC_MAX_BIDI_STREAMS_V1: u32 = 32;
/// Exit streams that one circuit has served at the same time.
const EXIT_STREAMS_PER_CIRCUIT: usize = QUIC_MAX_BIDI_STREAMS_V1 as usize;
const _: () = assert!(config::KAIGI_CIRCUIT_SESSIONS_MAX_V1 <= EXIT_STREAMS_PER_CIRCUIT);
const QUIC_MAX_UNI_STREAMS_V1: u32 = 8;
// One credential and one ClientHello, including their two length prefixes.
const QUIC_PREAUTH_RECEIVE_WINDOW_BYTES_V1: u32 = 2 * (MAX_HANDSHAKE_FRAME_LEN as u32 + 2);
const QUIC_STREAM_RECEIVE_WINDOW_BYTES_V1: u32 = 256 * 1024;
const QUIC_CONNECTION_RECEIVE_WINDOW_BYTES_V1: u32 = 4 * 1024 * 1024;
const QUIC_SEND_WINDOW_BYTES_V1: u64 = 4 * 1024 * 1024;
const QUIC_CRYPTO_BUFFER_BYTES_V1: usize = 64 * 1024;
const QUIC_DATAGRAM_BUFFER_BYTES_V1: usize = 64 * 1024;
const QUIC_MAX_IDLE_TIMEOUT_MILLIS_V1: u32 = 30_000;
// First-release bounds for the TLS identity artifacts read during relay
// startup. Sixteen certificates leave ample room for a complete issuer chain,
// while the byte ceilings cover ordinary PEM expansion without allowing a
// corrupt local path to define startup allocation.
const TLS_CERTIFICATE_CHAIN_MAX_BYTES_V1: usize = 1024 * 1024;
const TLS_CERTIFICATE_CHAIN_MAX_ENTRIES_V1: usize = 16;
const TLS_PRIVATE_KEY_MAX_BYTES_V1: usize = 64 * 1024;
/// Maximum Norito-encoded bandwidth proof payload accepted over the QUIC measurement stream.
const MAX_BANDWIDTH_PROOF_FRAME_LEN: usize = 4 * 1024;
const BANDWIDTH_PROOF_DECODE_LIMITS_V1: DecodeLimits =
    DecodeLimits::new(128, MAX_BANDWIDTH_PROOF_FRAME_LEN, 512, 64 * 1024, 16);
/// GAR category recorded when a norito-stream request arrives without a configured route.
const NORITO_UNSUPPORTED_CATEGORY: &str = "stream.norito.unsupported";
/// GAR category recorded when a kaigi-stream request arrives without a configured route.
const FALLBACK_KAIGI_UNSUPPORTED_CATEGORY: &str = "stream.kaigi.unsupported";
fn record_stream_context(stream_id: StreamId) -> RecordStreamContext {
    let initiator = match stream_id.initiator() {
        Side::Client => RecordEndpoint::Client,
        Side::Server => RecordEndpoint::Relay,
    };
    let kind = match stream_id.dir() {
        Dir::Bi => RecordStreamKind::Bidirectional,
        Dir::Uni => RecordStreamKind::Unidirectional,
    };
    RecordStreamContext::new(initiator, kind, stream_id.index())
}
#[derive(Debug, Error)]
enum QuicSendFinishError {
    #[error("peer stopped the finished stream with code {0}")]
    PeerStopped(VarInt),
    #[error("failed while waiting for the peer to acknowledge the finished stream: {0}")]
    Transport(#[from] quinn::StoppedError),
}
async fn wait_for_finished_quic_send_stream(send: &SendStream) -> Result<(), QuicSendFinishError> {
    match send.stopped().await? {
        None => Ok(()),
        Some(code) => Err(QuicSendFinishError::PeerStopped(code)),
    }
}
/// Services of the relay that one circuit uses.
#[derive(Clone)]
struct MonitorCircuitResources {
    registry: Arc<CircuitRegistry>,
    privacy: Arc<PrivacyAggregator>,
    privacy_events: Arc<PrivacyEventBuffer>,
    performance: Arc<Mutex<RelayPerformanceAccumulator>>,
    relay_id: RelayId,
    incentives: Option<Arc<IncentiveLogger>>,
    mode: RelayMode,
    kaigi: Option<Arc<KaigiCircuit>>,
    compliance: Option<Arc<ComplianceLogger>>,
    metrics: Arc<Metrics>,
}

impl CircuitContext {
    /// Resources of the circuit whose handshake ended with `transcript_hash`.
    fn monitor_resources(&self, transcript_hash: [u8; 32]) -> MonitorCircuitResources {
        MonitorCircuitResources {
            registry: Arc::clone(&self.registry),
            privacy: Arc::clone(&self.privacy),
            privacy_events: Arc::clone(&self.privacy_events),
            performance: Arc::clone(&self.performance),
            relay_id: self.relay_id,
            incentives: self.incentives.clone(),
            mode: self.mode,
            kaigi: self
                .kaigi
                .as_ref()
                .map(|routes| routes.circuit(transcript_hash)),
            compliance: self.compliance.clone(),
            metrics: Arc::clone(&self.metrics),
        }
    }
}

const QUIC_DEPENDENCY_BLOCK_REASON: &str = "SoraNet relay QUIC is unavailable pending transport requalification of locked quinn-proto; dependency memory and panic fixes alone do not establish authenticated transport, resource, or interoperability qualification";

pub(crate) fn validate_shipping_quinn_dependency() -> Result<(), RelayError> {
    Err(RelayError::Quic(QUIC_DEPENDENCY_BLOCK_REASON.to_owned()))
}

fn milliseconds_to_duration(millis: f64) -> Duration {
    let clamped = millis.max(1.0);
    let micros = (clamped * 1_000.0).round() as u64;
    Duration::from_micros(micros.max(1))
}
#[derive(Clone)]
struct ExitStreamResources {
    kaigi: Option<Arc<KaigiCircuit>>,
    privacy: Arc<PrivacyAggregator>,
    privacy_events: Arc<PrivacyEventBuffer>,
    privacy_mode: SoranetPrivacyModeV1,
    mode: RelayMode,
    compliance: Option<Arc<ComplianceLogger>>,
}
fn derive_relay_id(identity_key: &KeyPair) -> Result<RelayId, RelayError> {
    let (algorithm, payload) = identity_key
        .public_key()
        .try_to_bytes()
        .map_err(|err| RelayError::Crypto(format!("malformed relay identity public key: {err}")))?;
    if algorithm != Algorithm::Ed25519 {
        return Err(RelayError::Crypto(format!(
            "unsupported relay identity algorithm `{algorithm:?}`"
        )));
    }
    if payload.len() != 32 {
        return Err(RelayError::Crypto(format!(
            "expected 32-byte Ed25519 public key, found {} bytes",
            payload.len()
        )));
    }
    let mut relay_id = [0u8; 32];
    relay_id.copy_from_slice(payload);
    Ok(relay_id)
}
struct IncentiveMetricsWriter {
    output: String,
    max_bytes: usize,
}
impl IncentiveMetricsWriter {
    fn new(max_bytes: usize) -> Result<Self, fmt::Error> {
        let mut output = String::new();
        output
            .try_reserve_exact(max_bytes)
            .map_err(|_| fmt::Error)?;
        Ok(Self { output, max_bytes })
    }
}
impl fmt::Write for IncentiveMetricsWriter {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let next = self
            .output
            .len()
            .checked_add(value.len())
            .ok_or(fmt::Error)?;
        if next > self.max_bytes {
            return Err(fmt::Error);
        }
        self.output.push_str(value);
        Ok(())
    }
}
include!("runtime/incentive_metrics.rs");
fn snapshot_from_summary(
    relay_id: RelayId,
    summary: EpochSummary,
    kind: SnapshotKind,
) -> RelayEpochMetricsV1 {
    let mut metadata = Metadata::default();
    metadata.insert(
        Name::from_str("snapshot").expect("valid metadata name"),
        Json::from(true),
    );
    metadata.insert(
        Name::from_str("snapshot_reason").expect("valid metadata name"),
        Json::from(kind.label()),
    );
    metadata.insert(
        Name::from_str("measurement_count").expect("valid metadata name"),
        Json::from(summary.measurement_ids.len() as u64),
    );
    RelayEpochMetricsV1 {
        relay_id,
        epoch: summary.epoch,
        uptime_seconds: summary.uptime_seconds,
        scheduled_uptime_seconds: summary.scheduled_uptime_seconds,
        verified_bandwidth_bytes: summary.verified_bandwidth_bytes,
        compliance: RelayComplianceStatusV1::Clean,
        reward_score: 0,
        confidence_floor_per_mille: summary.confidence_floor_per_mille,
        measurement_ids: summary.measurement_ids,
        metadata,
    }
}
struct HandshakeOutcome {
    negotiated: NegotiatedCapabilities,
    session: SessionSecrets,
    handshake_bytes: u64,
    puzzle_verify_micros: Option<u64>,
    vpn: Option<VpnCircuit>,
}
struct RelayClientHelloPreflight {
    #[cfg(any(test, all(feature = "loopback-testing", feature = "dev-tools")))]
    strict_requested: bool,
    metadata: ClientHelloMetadata,
    negotiated: NegotiatedCapabilities,
}
struct HandshakeByteGuard<'a> {
    metrics: &'a Metrics,
    bytes: u64,
    consumed: bool,
}
impl<'a> HandshakeByteGuard<'a> {
    fn new(metrics: &'a Metrics) -> Self {
        Self {
            metrics,
            bytes: 0,
            consumed: false,
        }
    }
    fn add(&mut self, delta: usize) {
        if !self.consumed {
            self.bytes = self.bytes.saturating_add(delta as u64);
        }
    }
    fn finish(mut self) -> u64 {
        if !self.consumed && self.bytes > 0 {
            self.metrics.record_handshake_bytes(self.bytes);
        }
        self.consumed = true;
        self.bytes
    }
}
impl<'a> Drop for HandshakeByteGuard<'a> {
    fn drop(&mut self) {
        if !self.consumed && self.bytes > 0 {
            self.metrics.record_handshake_bytes(self.bytes);
            self.consumed = true;
        }
    }
}
/// Fully configured relay runtime ready to serve traffic.
pub struct RelayRuntime {
    config: RelayConfig,
    server_config: quinn::ServerConfig,
    transport_trust: Option<Arc<RelayTransportTrust>>,
    admin_authorization: Option<Arc<AdminAuthorization>>,
    metrics: Arc<Metrics>,
    privacy: Arc<PrivacyAggregator>,
    privacy_events: Arc<PrivacyEventBuffer>,
    proxy_policy_events: Arc<ProxyPolicyEventBuffer>,
    registry: Arc<CircuitRegistry>,
    padding_budget: Option<Arc<PaddingBudget>>,
    server_caps: Arc<ServerCapabilities>,
    handshake_suites: Arc<Vec<HandshakeSuite>>,
    grease: Arc<Vec<GreaseEntry>>,
    descriptor_commit: Arc<Vec<u8>>,
    certificate_bundle: Arc<RelayCertificateBundleV2>,
    relay_authentication_signer: Arc<RelayAuthenticationSignerV1>,
    dos: Arc<DoSControls>,
    congestion: Option<CongestionController>,
    compliance: Option<Arc<ComplianceLogger>>,
    performance: Arc<Mutex<RelayPerformanceAccumulator>>,
    relay_id: RelayId,
    kaigi: Option<Arc<KaigiRoutes>>,
    incentives: Option<Arc<IncentiveLogger>>,
    constant_rate_profile: ConstantRateProfileSpec,
    vpn: Option<Arc<VpnService>>,
    ticket_replays: Arc<StdMutex<TicketReplayState>>,
}
#[derive(Clone)]
struct CircuitContext {
    #[cfg(any(test, all(feature = "loopback-testing", feature = "dev-tools")))]
    strict_kaigi_loopback: bool,
    metrics: Arc<Metrics>,
    privacy: Arc<PrivacyAggregator>,
    privacy_events: Arc<PrivacyEventBuffer>,
    proxy_policy_events: Arc<ProxyPolicyEventBuffer>,
    server_caps: Arc<ServerCapabilities>,
    handshake_suites: Arc<Vec<HandshakeSuite>>,
    grease: Arc<Vec<GreaseEntry>>,
    registry: Arc<CircuitRegistry>,
    padding: config::PaddingConfig,
    padding_budget: Option<Arc<PaddingBudget>>,
    mode: RelayMode,
    descriptor_commit: Arc<Vec<u8>>,
    relay_authentication_signer: Arc<RelayAuthenticationSignerV1>,
    dos: Arc<DoSControls>,
    congestion: Option<CongestionController>,
    compliance: Option<Arc<ComplianceLogger>>,
    performance: Arc<Mutex<RelayPerformanceAccumulator>>,
    relay_id: RelayId,
    transport_trust: Option<Arc<RelayTransportTrust>>,
    kaigi: Option<Arc<KaigiRoutes>>,
    incentives: Option<Arc<IncentiveLogger>>,
    constant_rate_profile: ConstantRateProfileSpec,
    vpn: Option<Arc<VpnService>>,
    ticket_replays: Arc<StdMutex<TicketReplayState>>,
}
#[derive(Debug, Clone)]
struct RelayTransportTrust {
    quic_multiaddr: String,
    tls_server_name: String,
    relay_mldsa65_public_key: [u8; VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1],
    tls_spki_sha256: [u8; 32],
    relay_certificate_sha256: [u8; 32],
    directory_snapshot_digest: [u8; 32],
    valid_until_ms: u64,
}
fn unix_time_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}
fn ensure_transport_trust_current(
    trust: Option<&RelayTransportTrust>,
    now_ms: u64,
) -> Result<(), HandshakeError> {
    if trust.is_some_and(|trust| now_ms >= trust.valid_until_ms) {
        return Err(HandshakeError::TransportTrustExpired);
    }
    Ok(())
}
const TICKET_STORE: &str = "ticket replay store (pow.revocation_store_path)";
#[derive(Debug)]
struct TicketReplayState {
    persisted: TicketRevocationStore,
    pending: HashSet<[u8; 32]>,
    capacity: usize,
}
fn absolute_replay_state_path(path: &Path) -> io::Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    Ok(std::env::current_dir()?.join(path))
}
impl TicketReplayState {
    fn load(config: &config::PowConfig, now: SystemTime) -> Result<Self, ConfigError> {
        let capacity = usize::try_from(config.revocation_store_capacity).map_err(|_| {
            ConfigError::TicketReplayStore(format!(
                "pow.revocation_store_capacity {} exceeds this platform's usize",
                config.revocation_store_capacity
            ))
        })?;
        let limits = TicketRevocationStoreLimits::new(
            capacity,
            Duration::from_secs(config.revocation_store_ttl_secs),
        )
        .map_err(|error| ConfigError::TicketReplayStore(error.to_string()))?;
        let replay_path = absolute_replay_state_path(&config.revocation_store_path)
            .map_err(|error| ConfigError::TicketReplayStore(error.to_string()))?;
        let persisted = TicketRevocationStore::load(replay_path, limits, now)
            .map_err(|error| ConfigError::TicketReplayStore(error.to_string()))?;
        store_clock::check(TICKET_STORE, persisted.clock_lead(now))
            .map_err(ConfigError::TicketReplayStore)?;
        Ok(Self {
            persisted,
            pending: HashSet::new(),
            capacity,
        })
    }
}
fn verify_and_consume_ticket(
    ticket: &PowTicket,
    replay_state: &StdMutex<TicketReplayState>,
    verify: impl FnOnce() -> Result<(), HandshakeError>,
) -> Result<(), HandshakeError> {
    let fingerprint = ticket.revocation_fingerprint();
    {
        let mut state = replay_state
            .lock()
            .map_err(|_| HandshakeError::ReplayStore("ticket replay lock poisoned".to_owned()))?;
        let now = SystemTime::now();
        let persisted_revoked = state
            .persisted
            .is_ticket_payload_revoked(ticket, now)
            .map_err(|error| HandshakeError::ReplayStore(error.to_string()))?;
        if persisted_revoked || state.pending.contains(&fingerprint) {
            return Err(HandshakeError::Pow(pow::Error::Replay));
        }
        let persisted_len = state
            .persisted
            .len(now)
            .map_err(|error| HandshakeError::ReplayStore(error.to_string()))?;
        if persisted_len.saturating_add(state.pending.len()) >= state.capacity {
            return Err(HandshakeError::ReplayStore(
                "ticket replay store at capacity".to_owned(),
            ));
        }
        state.pending.try_reserve(1).map_err(|_| {
            HandshakeError::ReplayStore("ticket replay pending-set allocation failed".to_owned())
        })?;
        state.pending.insert(fingerprint);
    }
    if let Err(error) = verify() {
        let mut state = replay_state
            .lock()
            .map_err(|_| HandshakeError::ReplayStore("ticket replay lock poisoned".to_owned()))?;
        state.pending.remove(&fingerprint);
        return Err(error);
    }
    let mut state = replay_state
        .lock()
        .map_err(|_| HandshakeError::ReplayStore("ticket replay lock poisoned".to_owned()))?;
    let now = SystemTime::now();
    let consumed = state
        .persisted
        .revoke_ticket_payload(ticket, now)
        .map_err(|error| HandshakeError::ReplayStore(error.to_string()))
        .and_then(|outcome| match outcome.status {
            TicketRevocationInsertStatus::Accepted => Ok(()),
            TicketRevocationInsertStatus::Duplicate => Err(HandshakeError::Pow(pow::Error::Replay)),
            TicketRevocationInsertStatus::Expired => {
                // The puzzle verifier has found the ticket current by the same clock.
                store_clock::check(TICKET_STORE, state.persisted.clock_lead(now))
                    .map_err(HandshakeError::ReplayStore)?;
                let now_secs = now
                    .duration_since(UNIX_EPOCH)
                    .map_err(|error| HandshakeError::Puzzle(puzzle::Error::Clock(error)))?;
                Err(HandshakeError::Puzzle(puzzle::Error::Expired(
                    ticket.expires_at,
                    now_secs.as_secs(),
                )))
            }
            TicketRevocationInsertStatus::TtlExceeded => Err(HandshakeError::ReplayStore(
                "revocation ttl exceeded configured maximum".to_owned(),
            )),
            TicketRevocationInsertStatus::Capacity => Err(HandshakeError::ReplayStore(
                "ticket replay store at capacity".to_owned(),
            )),
        });
    state.pending.remove(&fingerprint);
    consumed
}
fn verify_puzzle_ticket_binding(
    ticket: &PowTicket,
    params: &puzzle::Parameters,
    descriptor_commit: &[u8],
    relay_id: &[u8],
    transcript_hash: &[u8; 32],
    replay_state: &StdMutex<TicketReplayState>,
) -> Result<(), HandshakeError> {
    let binding = PuzzleBinding::new(descriptor_commit, relay_id, transcript_hash);
    verify_and_consume_ticket(ticket, replay_state, || {
        puzzle::verify(ticket, &binding, params).map_err(HandshakeError::Puzzle)
    })
}
fn verify_signed_puzzle_ticket_binding(
    signed_ticket: &SignedTicket,
    public_key: &[u8],
    params: &puzzle::Parameters,
    descriptor_commit: &[u8],
    relay_id: &[u8],
    transcript_hash: &[u8; 32],
    replay_state: &StdMutex<TicketReplayState>,
) -> Result<(), HandshakeError> {
    let binding = PuzzleBinding::new(descriptor_commit, relay_id, transcript_hash);
    verify_and_consume_ticket(&signed_ticket.ticket, replay_state, || {
        puzzle::verify_signed_ticket(signed_ticket, public_key, &binding, params).map_err(|error| {
            match error {
                puzzle::SignedTicketVerifyError::Envelope(error) => HandshakeError::Pow(error),
                puzzle::SignedTicketVerifyError::Puzzle(error) => HandshakeError::Puzzle(error),
            }
        })
    })
}
fn continue_after_admission<T>(
    admission: Result<(), HandshakeError>,
    expensive_handshake: impl FnOnce() -> Result<T, HandshakeError>,
) -> Result<T, HandshakeError> {
    admission?;
    expensive_handshake()
}
async fn run_blocking_admission_work<T, F>(work: F) -> Result<T, HandshakeError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, HandshakeError> + Send + 'static,
{
    run_blocking_admission_work_with_gate(Arc::clone(&BLOCKING_ADMISSION_GATE), work).await
}
async fn run_blocking_admission_work_with_gate<T, F>(
    gate: Arc<Semaphore>,
    work: F,
) -> Result<T, HandshakeError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, HandshakeError> + Send + 'static,
{
    // Permits go out in the order of arrival. The client has already paid for its
    // puzzle, so a busy relay delays it and does not refuse it.
    let permit = gate
        .acquire_owned()
        .await
        .map_err(|error| HandshakeError::AdmissionWorker(error.to_string()))?;
    tokio::task::spawn_blocking(move || {
        // The physical worker owns the permit. Cancelling or timing out the
        // request future cannot release capacity while Argon2/ML-DSA or replay
        // persistence is still running.
        let _permit = permit;
        work()
    })
    .await
    .map_err(|error| HandshakeError::AdmissionWorker(error.to_string()))?
}
fn require_guard_pinning_proof_persistence<E>(
    path: &Path,
    result: Result<(), E>,
) -> Result<(), ConfigError>
where
    E: fmt::Display,
{
    result.map_err(|error| {
        ConfigError::GuardDirectory(format!(
            "failed to persist configured guard pinning proof at `{}`: {error}",
            path.display()
        ))
    })
}
/// Account for an exit stream that the relay refused or that failed.
fn record_exit_stream_refusal(
    resources: &ExitStreamResources,
    remote: SocketAddr,
    error: &ExitStreamError,
) {
    // The route that could not be closed in order is already accounted for.
    if matches!(error, ExitStreamError::Undelivered) {
        return;
    }
    let (stream, reason) = error.compliance_context();
    if let Some(logger) = resources.compliance.as_ref()
        && let Err(error) =
            logger.log_exit_route_reject(remote, resources.mode, stream, None, reason)
    {
        warn!(%error, "failed to write compliance log entry");
    }
    warn!(
        stream = stream.unwrap_or("unknown"),
        reason, "failed to process exit stream"
    );
}

impl RelayRuntime {
    /// Build a relay runtime from configuration, validating certificates,
    /// descriptor commits, guard snapshots, and identity keys along the way.
    pub fn new(config: RelayConfig) -> Result<Self, RelayError> {
        Self::new_with_transport_policy(config, false)
    }
    #[cfg(test)]
    fn new_for_test(config: RelayConfig) -> Result<Self, RelayError> {
        Self::new_with_transport_policy(config, true)
    }
    fn new_with_transport_policy(
        mut config: RelayConfig,
        allow_test_self_signed: bool,
    ) -> Result<Self, RelayError> {
        config.validate()?;
        let admin_authorization = config
            .admin_auth_token_path()
            .map(AdminAuthorization::load)
            .transpose()?
            .map(Arc::new);
        let validation_time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| {
                RelayError::Config(ConfigError::Handshake(
                    "system clock is before the Unix epoch".to_string(),
                ))
            })
            .and_then(|duration| {
                i64::try_from(duration.as_secs()).map_err(|_| {
                    RelayError::Config(ConfigError::Handshake(
                        "current Unix time exceeds i64::MAX".to_string(),
                    ))
                })
            })?;
        if let Some(vpn) = config.vpn_config() {
            vpn.require_runtime_available()?;
        }
        let constant_rate_profile = config.constant_rate_profile();
        let profile_spec = constant_rate_profile.spec();
        info!(
            profile = %constant_rate_profile,
            tick_ms = profile_spec.tick_millis,
            lane_cap = profile_spec.lane_cap,
            neighbor_cap = profile_spec.neighbor_cap,
            "configured constant-rate profile"
        );
        let padding = config.padding_config().clone();
        let padding_budget = PaddingBudget::from_config(&padding).map(Arc::new);
        if let Some(budget) = padding_budget.as_ref() {
            info!(
                limit_bytes_per_sec = budget.limit_per_sec(),
                burst_bytes = budget.burst_bytes(),
                "enabled global padding budget"
            );
        }
        let circuits = config.congestion_config().max_active_circuits;
        if let Some(covered) = padding.covered_circuits()
            && u64::try_from(circuits).is_ok_and(|circuits| circuits > covered)
        {
            warn!(
                covered,
                circuits,
                "padding.global_rate_limit_bytes_per_sec cannot cover congestion.max_active_circuits; circuits will skip padding cells"
            );
        }
        let policy = config.handshake_policy().clone();
        let certificate_bundle = policy.load_certificate_bundle_at(validation_time)?;
        let manual_descriptor = policy.descriptor_commit_bytes()?;
        let descriptor_commit_vec = match manual_descriptor {
            Some(manual) if manual != certificate_bundle.certificate.descriptor_commit => {
                return Err(RelayError::Config(ConfigError::Handshake(
                    "descriptor_commit_hex does not match certificate descriptor_commit"
                        .to_string(),
                )));
            }
            _ => certificate_bundle.certificate.descriptor_commit.to_vec(),
        };
        let descriptor_commit_bytes = if descriptor_commit_vec.is_empty() {
            None
        } else if descriptor_commit_vec.len() == 32 {
            let mut commit = [0u8; 32];
            commit.copy_from_slice(&descriptor_commit_vec);
            Some(commit)
        } else {
            return Err(RelayError::Config(ConfigError::Handshake(format!(
                "descriptor commit must be 32 bytes (got {})",
                descriptor_commit_vec.len()
            ))));
        };
        let descriptor_commit = Arc::new(descriptor_commit_vec);
        let manifest_path = policy.descriptor_manifest_path().ok_or_else(|| {
            RelayError::Config(ConfigError::Handshake(
                "first-release relay authentication requires handshake.descriptor_manifest_path"
                    .to_owned(),
            ))
        })?;
        let manifest_secrets = policy.manifest_secrets()?;
        let (mut identity_seed, mut mldsa65_private_bytes) = manifest_secrets.into_private_keys();
        debug!(
            manifest = %manifest_path.display(),
            "relay authentication identity material loaded from descriptor manifest"
        );
        let private_key = PrivateKey::from_bytes(Algorithm::Ed25519, &identity_seed);
        zeroize::Zeroize::zeroize(&mut identity_seed);
        let private_key = private_key.map_err(|err| {
            RelayError::Crypto(format!("failed to parse relay identity key: {err}"))
        })?;
        let identity_key = KeyPair::from_private_key(private_key).map_err(|err| {
            RelayError::Crypto(format!("failed to derive relay identity key pair: {err}"))
        })?;
        let mldsa65_private_key = PrivateKey::from_bytes(Algorithm::MlDsa, &mldsa65_private_bytes);
        clear_sensitive_bytes(&mut mldsa65_private_bytes);
        mldsa65_private_bytes.clear();
        let mldsa65_private_key = mldsa65_private_key.map_err(|err| {
            RelayError::Crypto(format!(
                "failed to parse relay ML-DSA-65 identity key: {err}"
            ))
        })?;
        let mldsa65_key = Arc::new(KeyPair::from_private_key(mldsa65_private_key).map_err(
            |err| {
                RelayError::Crypto(format!(
                    "failed to derive relay ML-DSA-65 identity key pair: {err}"
                ))
            },
        )?);
        let relay_id = derive_relay_id(&identity_key)?;
        let identity_key = Arc::new(identity_key);
        let (algorithm, public_bytes) =
            identity_key.public_key().try_to_bytes().map_err(|err| {
                RelayError::Crypto(format!("malformed relay identity public key: {err}"))
            })?;
        if algorithm != Algorithm::Ed25519
            || public_bytes != certificate_bundle.certificate.identity_ed25519
        {
            return Err(RelayError::Config(ConfigError::Handshake(
                "relay identity key does not match certificate identity_ed25519".to_string(),
            )));
        }
        if relay_id != certificate_bundle.certificate.relay_id {
            return Err(RelayError::Config(ConfigError::Handshake(
                "derived relay identifier does not match certificate relay_id".to_string(),
            )));
        }
        let (algorithm, mldsa65_public_bytes) =
            mldsa65_key.public_key().try_to_bytes().map_err(|err| {
                RelayError::Crypto(format!("malformed relay ML-DSA-65 public key: {err}"))
            })?;
        if algorithm != Algorithm::MlDsa
            || mldsa65_public_bytes != certificate_bundle.certificate.identity_mldsa65
        {
            return Err(RelayError::Config(ConfigError::Handshake(
                "relay ML-DSA-65 identity key does not match certificate identity_mldsa65"
                    .to_owned(),
            )));
        }
        let canonical_certificate_bundle = certificate_bundle.try_to_cbor().map_err(|err| {
            RelayError::Crypto(format!("failed to encode relay certificate binding: {err}"))
        })?;
        let authenticated_binding_digest: [u8; 32] =
            Sha256::digest(&canonical_certificate_bundle).into();
        let relay_authentication_signer = Arc::new(
            RelayAuthenticationSignerV1::try_new(
                Arc::clone(&identity_key),
                mldsa65_key,
                authenticated_binding_digest,
            )
            .map_err(|err| {
                RelayError::Crypto(format!("failed to bind relay authentication keys: {err}"))
            })?,
        );
        if config.guard_directory_config().is_some() && descriptor_commit_bytes.is_none() {
            return Err(RelayError::Config(ConfigError::GuardDirectory(
                "guard_directory requires descriptor_commit_hex or certificate bundle".to_string(),
            )));
        }
        let mut authenticated_guard_entry = None;
        if let Some(guard_cfg) = config.guard_directory_config() {
            let commit_bytes = descriptor_commit_bytes.expect("checked above");
            match guard::load_guard_entry_at(guard_cfg, &relay_id, &commit_bytes, validation_time) {
                Ok(entry) => {
                    if certificate_bundle != entry.bundle {
                        return Err(RelayError::Config(ConfigError::GuardDirectory(
                            "configured relay certificate bundle does not exactly match the authenticated guard-directory entry"
                                .to_owned(),
                        )));
                    }
                    info!(
                        directory_hash = %hex::encode(entry.directory_hash),
                        "validated guard directory snapshot"
                    );
                    if let Some(proof_path) = guard_cfg.pinning_proof_path() {
                        require_guard_pinning_proof_persistence(
                            proof_path,
                            guard::persist_guard_pinning_proof(
                                proof_path,
                                guard_cfg.snapshot_path(),
                                &entry,
                                &relay_id,
                                SystemTime::now(),
                            ),
                        )
                        .map_err(RelayError::Config)?;
                    }
                    authenticated_guard_entry = Some(entry);
                }
                Err(err) => return Err(RelayError::Config(err.into())),
            }
        }
        if !allow_test_self_signed && authenticated_guard_entry.is_none() {
            return Err(RelayError::Config(ConfigError::GuardDirectory(
                "production relay transport requires exact membership in an authenticated guard directory"
                    .to_owned(),
            )));
        }
        let transport_certificate_bundle = authenticated_guard_entry
            .as_ref()
            .map(|entry| &entry.bundle)
            .or(Some(&certificate_bundle));
        let directory_valid_until_unix = authenticated_guard_entry
            .as_ref()
            .map(|entry| entry.snapshot_valid_until_unix);
        let (server_config, transport_trust) = Self::prepare_server_transport(
            &config,
            transport_certificate_bundle,
            directory_valid_until_unix,
            allow_test_self_signed,
        )?;
        let incentive_logger = config
            .incentive_log_config()
            .as_logger(&hex::encode(relay_id))
            .map_err(RelayError::from)?
            .map(Arc::new);
        let incentive_max_active_epochs = config.incentive_log_config().max_active_epochs;
        let incentive_max_measurements_per_epoch =
            config.incentive_log_config().max_measurements_per_epoch;
        let pow_config = config.pow_config().clone();
        let token_policy = pow_config.token_policy().map_err(RelayError::Config)?;
        let ticket_replays = Arc::new(StdMutex::new(TicketReplayState::load(
            &pow_config,
            SystemTime::now(),
        )?));
        let grease_entries = policy.grease_entries()?;
        let congestion_controller = {
            let cfg = config.congestion_config().clone();
            if cfg.max_circuits_per_client == 0 {
                None
            } else {
                Some(CongestionController::new(cfg))
            }
        };
        let metrics = Arc::new(Metrics::new());
        let compliance_logger = match ComplianceLogger::from_config(
            config.compliance_config(),
            metrics.lifecycle().lost_compliance_records(),
        ) {
            Ok(Some(logger)) => Some(Arc::new(logger)),
            Ok(None) => None,
            Err(error) => {
                return Err(RelayError::Logging(format!(
                    "failed to initialise compliance logger: {error}"
                )));
            }
        };
        let kem_caps = policy
            .kem
            .iter()
            .map(|entry| capability::KemAdvertisement {
                id: config::parse_kem_id(&entry.id).expect("handshake configuration validated"),
                required: entry.required,
            })
            .collect::<Vec<_>>();
        let signature_caps = policy
            .signatures
            .iter()
            .map(|entry| capability::SignatureAdvertisement {
                id: config::parse_signature_id(&entry.id)
                    .expect("handshake configuration validated"),
                required: entry.required,
            })
            .collect::<Vec<_>>();
        let constant_rate_capability = config.constant_rate_capability();
        let server_caps = ServerCapabilities::new(
            kem_caps,
            signature_caps,
            padding.cell_size,
            descriptor_commit_bytes,
            role_bits(config.mode),
            constant_rate_capability,
        );
        metrics.set_constant_rate_profile(
            constant_rate_profile.as_str(),
            u64::from(profile_spec.neighbor_cap),
            profile_spec.tick_millis,
        );
        let vpn_overlay = config
            .vpn_config()
            .cloned()
            .filter(|cfg| cfg.enabled)
            .map(VpnOverlay::try_from_config)
            .transpose()?
            .map(Arc::new);
        if let Some(vpn) = vpn_overlay.as_ref() {
            let (session_label, byte_label) = vpn.billing_labels();
            metrics.set_vpn_meter_labels(session_label, byte_label);
            metrics.set_vpn_runtime_state(VpnRuntimeState::Active);
            info!(
                session_meter = session_label,
                byte_meter = byte_label,
                padding_budget_ms = vpn.config().padding_budget_ms,
                flow_label_bits = vpn.config().flow_label_bits,
                "vpn overlay enabled; tunnel runtime active"
            );
        } else {
            metrics.set_vpn_runtime_state(VpnRuntimeState::Disabled);
        }
        let vpn = vpn_overlay
            .map(|overlay| {
                VpnService::open(
                    overlay,
                    Arc::clone(&metrics),
                    relay_id,
                    Arc::clone(&identity_key),
                )
            })
            .transpose()?;
        let exit_routing_cfg = ExitRouting::from_config(config.exit_routing_config())?;
        let exit_routing = exit_routing_cfg.prepare(relay_id);
        let kaigi = match (
            config.exit_routing_config().kaigi_stream.as_ref(),
            exit_routing.kaigi_stream(),
        ) {
            (Some(route), Some(labels)) => Some(KaigiRoutes::open(
                route,
                labels,
                &certificate_bundle.certificate,
                Arc::clone(&identity_key),
                Arc::clone(&metrics),
            )?),
            _ => None,
        };
        if let Some(commit) = descriptor_commit_bytes {
            metrics.set_descriptor_commit_hex(Some(hex::encode(commit)));
        } else {
            metrics.set_descriptor_commit_hex(None);
        }
        let dos = Arc::new(DoSControls::new(
            &pow_config,
            token_policy,
            Arc::clone(&metrics),
            config.mode,
        )?);
        let privacy = Arc::new(PrivacyAggregator::new(config.privacy_config().into()));
        let event_capacity = config.privacy_config().event_buffer_capacity;
        let privacy_events = Arc::new(PrivacyEventBuffer::new(event_capacity));
        let proxy_policy_events = Arc::new(ProxyPolicyEventBuffer::new(event_capacity));
        let certificate_bundle_arc = Arc::new(certificate_bundle.clone());
        let handshake_suites = Arc::new(certificate_bundle.certificate.handshake_suites.clone());
        let registry = Arc::new(CircuitRegistry::new(
            config.congestion_config().max_active_circuits,
            profile_spec.neighbor_cap,
            Arc::clone(&metrics),
        ));
        Ok(Self {
            config,
            server_config,
            transport_trust: transport_trust.map(Arc::new),
            admin_authorization,
            metrics: Arc::clone(&metrics),
            privacy,
            privacy_events,
            proxy_policy_events,
            registry,
            padding_budget,
            server_caps: Arc::new(server_caps),
            handshake_suites,
            grease: Arc::new(grease_entries),
            descriptor_commit,
            certificate_bundle: certificate_bundle_arc,
            relay_authentication_signer,
            dos,
            congestion: congestion_controller,
            compliance: compliance_logger,
            performance: Arc::new(Mutex::new(RelayPerformanceAccumulator::with_limits(
                relay_id,
                incentive_max_active_epochs,
                incentive_max_measurements_per_epoch,
            ))),
            relay_id,
            kaigi,
            incentives: incentive_logger,
            constant_rate_profile: profile_spec,
            vpn,
            ticket_replays,
        })
    }
    /// Expose the metrics registry used by the runtime.
    pub fn metrics(&self) -> Arc<Metrics> {
        Arc::clone(&self.metrics)
    }
    /// Return the relay operating mode (entry/middle/exit).
    pub fn mode(&self) -> RelayMode {
        self.config.mode
    }
    /// Return the configured QUIC listen address string.
    pub fn listen(&self) -> &str {
        &self.config.listen
    }
    /// Return the descriptor commit used to pin handshakes.
    pub fn descriptor_commit(&self) -> &[u8] {
        self.descriptor_commit.as_slice()
    }
    /// Return the mandatory validated first-release certificate bundle.
    pub fn certificate_bundle(&self) -> Arc<RelayCertificateBundleV2> {
        Arc::clone(&self.certificate_bundle)
    }
    fn circuit_context(&self) -> CircuitContext {
        CircuitContext {
            #[cfg(any(test, all(feature = "loopback-testing", feature = "dev-tools")))]
            strict_kaigi_loopback: false,
            metrics: Arc::clone(&self.metrics),
            privacy: Arc::clone(&self.privacy),
            privacy_events: Arc::clone(&self.privacy_events),
            proxy_policy_events: Arc::clone(&self.proxy_policy_events),
            server_caps: Arc::clone(&self.server_caps),
            handshake_suites: Arc::clone(&self.handshake_suites),
            grease: Arc::clone(&self.grease),
            registry: Arc::clone(&self.registry),
            padding: self.config.padding_config().clone(),
            padding_budget: self.padding_budget.clone(),
            mode: self.config.mode,
            descriptor_commit: Arc::clone(&self.descriptor_commit),
            relay_authentication_signer: Arc::clone(&self.relay_authentication_signer),
            dos: Arc::clone(&self.dos),
            congestion: self.congestion.clone(),
            compliance: self.compliance.clone(),
            performance: Arc::clone(&self.performance),
            relay_id: self.relay_id,
            transport_trust: self.transport_trust.as_ref().map(Arc::clone),
            kaigi: self.kaigi.clone(),
            incentives: self.incentives.clone(),
            constant_rate_profile: self.constant_rate_profile,
            vpn: self.vpn.clone(),
            ticket_replays: Arc::clone(&self.ticket_replays),
        }
    }
    fn require_validated_quic_address(incoming: Incoming) -> Option<Incoming> {
        if incoming.remote_address_validated() {
            return Some(incoming);
        }
        if let Err(error) = incoming.retry() {
            error.into_incoming().refuse();
            warn!("failed to issue mandatory QUIC address-validation retry");
        }
        None
    }
    /// Serve every exit stream of one circuit at the same time, so that a stalled stream holds up
    /// no other. The circuit owns the tasks: none outlives its connection.
    ///
    /// When the relay stops, this serves the open streams to their end and accepts no other.
    async fn serve_exit_streams(
        connection: Connection,
        resources: ExitStreamResources,
        remote: SocketAddr,
        record_layer: Arc<RecordLayer>,
        signal: ShutdownSignal,
    ) {
        let mut streams = JoinSet::new();
        let mut draining = false;
        loop {
            let room = !draining && streams.len() < EXIT_STREAMS_PER_CIRCUIT;
            tokio::select! {
                Some(served) = streams.join_next() => {
                    if served.is_err() {
                        warn!("exit stream task failed");
                    }
                }
                () = signal.draining(), if !draining => draining = true,
                accepted = connection.accept_bi(), if room => {
                    match accepted {
                        Ok((send, recv)) => {
                            streams.spawn(Self::serve_exit_stream(
                                send,
                                recv,
                                resources.clone(),
                                remote,
                                Arc::clone(&record_layer),
                            ));
                        }
                        Err(error) => {
                            let reason = connection_failure(&error);
                            debug!(reason, "no more exit streams");
                            break;
                        }
                    }
                }
                _ = connection.closed() => break,
            }
            if draining && streams.is_empty() {
                break;
            }
        }
        streams.shutdown().await;
    }
    async fn serve_exit_stream(
        mut send: SendStream,
        mut recv: RecvStream,
        resources: ExitStreamResources,
        remote: SocketAddr,
        record_layer: Arc<RecordLayer>,
    ) {
        let record_stream = match record_layer.stream(record_stream_context(send.id())) {
            Ok(stream) => stream,
            Err(error) => {
                warn!(%error, "failed to derive exit-stream record keys");
                let _ = send.reset(VarInt::from_u32(0));
                let _ = recv.stop(VarInt::from_u32(0));
                return;
            }
        };
        let stream_id = u64::from(VarInt::from(send.id()));
        let mut protected_send = RecordWriter::new(&mut send, record_stream.sealer);
        let mut protected_recv = RecordReader::new(&mut recv, record_stream.opener);
        let result = Self::process_exit_stream(
            &resources,
            &mut protected_send,
            &mut protected_recv,
            remote,
            Some(KaigiRoutePathV1::Stream(stream_id)),
        )
        .await;
        drop(protected_send);
        drop(protected_recv);
        let Err(error) = result else {
            // The circuit may close as soon as this returns, and a close discards what the client
            // has not yet acknowledged.
            let _ = send.finish();
            let _ = wait_for_finished_quic_send_stream(&send).await;
            return;
        };
        record_exit_stream_refusal(&resources, remote, &error);
        let _ = send.reset(VarInt::from_u32(0));
        let _ = recv.stop(VarInt::from_u32(0));
    }
    /// Serve one exit stream. Only a QUIC stream or a strict Exit lane carries a Kaigi proof.
    async fn process_exit_stream<W, R>(
        resources: &ExitStreamResources,
        send: &mut W,
        recv: &mut R,
        remote: SocketAddr,
        path: Option<KaigiRoutePathV1>,
    ) -> Result<(), ExitStreamError>
    where
        W: AsyncWrite + Unpin,
        R: AsyncRead + Unpin,
    {
        let mut header = [0u8; RouteOpenFrame::length()];
        timeout(HANDSHAKE_STREAM_TIMEOUT, recv.read_exact(&mut header))
            .await
            .map_err(|elapsed| ExitStreamError::Read(elapsed.into()))?
            .map_err(ExitStreamError::Read)?;
        let frame = RouteOpenFrame::decode(&header)?;
        if let (ExitStreamTag::KaigiStream, Some(circuit), Some(path)) =
            (frame.tag(), resources.kaigi.as_deref(), path)
        {
            return serve_kaigi_stream(
                resources,
                circuit,
                send,
                recv,
                remote,
                frame.channel_id(),
                path,
            )
            .await;
        }
        let (stream, category) = match frame.tag() {
            // TODO(soranet-route-open-proof): serve norito-stream once the viewer proves its
            // authority over the route on this circuit and a revoked route stays revoked.
            ExitStreamTag::NoritoStream => ("norito-stream", NORITO_UNSUPPORTED_CATEGORY),
            ExitStreamTag::KaigiStream => (
                KAIGI_STREAM,
                resources
                    .kaigi
                    .as_ref()
                    .map_or(FALLBACK_KAIGI_UNSUPPORTED_CATEGORY, |circuit| {
                        circuit.gar_category(false)
                    }),
            ),
        };
        let now = SystemTime::now();
        resources.privacy.record_gar_category(now, category);
        resources
            .privacy_events
            .record_gar_category(resources.privacy_mode, now, category);
        Err(ExitStreamError::StreamDisabled { stream })
    }
    async fn perform_handshake(
        connection: &Connection,
        context: &CircuitContext,
        attempt: &AttemptContext,
    ) -> Result<HandshakeOutcome, HandshakeError> {
        // Production construction always installs authenticated transport
        // trust. Recheck its certificate/directory lifetime before reading a
        // bearer credential or doing any client-controlled handshake work.
        ensure_transport_trust_current(
            context.transport_trust.as_deref(),
            unix_time_ms(SystemTime::now()),
        )?;
        let transport_tls_server_name = context
            .transport_trust
            .as_deref()
            .map_or(DEFAULT_TLS_SERVER_NAME, |trust| {
                trust.tls_server_name.as_str()
            });
        preauth::check_transport(connection, transport_tls_server_name)?;
        let (mut send, mut recv) =
            match timeout(HANDSHAKE_STREAM_TIMEOUT, connection.accept_bi()).await {
                Ok(Ok(streams)) => streams,
                Ok(Err(error)) => return Err(HandshakeError::Connection(error)),
                Err(_) => return Err(HandshakeError::Timeout("handshake stream")),
            };
        let mut byte_guard = HandshakeByteGuard::new(&context.metrics);
        let puzzle_params = context.dos.current_puzzle_parameters();
        let has_token_policy = context.dos.has_token_policy();
        let mut pending_puzzle_ticket: Option<PowTicket> = None;
        let mut pending_signed_puzzle_ticket: Option<SignedTicket> = None;
        let mut admission_token: Option<AdmissionToken> = None;
        let mut vpn_open: Option<PendingVpnOpen> = None;
        let first_frame = match timeout(
            HANDSHAKE_PAYLOAD_TIMEOUT,
            Self::read_handshake_frame(&mut recv),
        )
        .await
        {
            Ok(Ok(frame)) => frame,
            Ok(Err(error)) => return Err(error),
            Err(_) => return Err(HandshakeError::Timeout("pow token/ticket")),
        };
        byte_guard.add(first_frame.len() + 2);
        if let Some(vpn) = context.vpn.as_ref()
            && VpnSessionOpenV1::looks_like(&first_frame)
        {
            // Refuse a spent or foreign ticket before the relay works for its bearer.
            let trust = context.transport_trust.as_ref();
            let checked = attempt.relay_work(vpn.verify_open(&first_frame, trust));
            vpn_open = Some(checked.await?);
        } else if has_token_policy && token::frame_looks_like_token(&first_frame) {
            admission_token =
                Some(AdmissionToken::decode(&first_frame).map_err(HandshakeError::TokenDecode)?);
        } else if context.dos.signed_ticket_public_key().is_some() {
            pending_signed_puzzle_ticket =
                Some(SignedTicket::decode(&first_frame).map_err(HandshakeError::Pow)?);
        } else {
            pending_puzzle_ticket =
                Some(PowTicket::parse(&first_frame).map_err(HandshakeError::Pow)?);
        }
        let client_frame = match timeout(
            HANDSHAKE_PAYLOAD_TIMEOUT,
            Self::read_handshake_frame(&mut recv),
        )
        .await
        {
            Ok(Ok(frame)) => {
                byte_guard.add(frame.len() + 2);
                frame
            }
            Ok(Err(error)) => return Err(error),
            Err(_) => return Err(HandshakeError::Timeout("client hello")),
        };
        let RelayClientHelloPreflight {
            metadata: client_hello,
            mut negotiated,
            ..
        } = context.preflight(&client_frame)?;
        let transcript_binding = pow::derive_admission_transcript(&client_frame);
        let mut response_caps = negotiated.clone();
        response_caps.grease.extend(context.grease.iter().cloned());
        let mut grease_entries = std::mem::take(&mut response_caps.grease);
        grease_entries.sort_by_key(|entry| entry.ty);
        let relay_caps_bytes =
            encode_relay_advertisement(&response_caps, context.server_caps.role_bits)?;
        let relay_caps_bytes =
            update_suite_list(&relay_caps_bytes, context.handshake_suites.as_slice(), true)
                .map_err(HandshakeError::Noise)?;
        let relay_caps_bytes = append_grease_tlvs(relay_caps_bytes, &grease_entries)?;
        let vpn_binding = match vpn_open.as_mut() {
            Some(open) => {
                open.verify_client_hello(&transcript_binding)?;
                Some(open.handshake_binding(context.descriptor_commit.as_slice()))
            }
            None => None,
        };

        // Keep one physical permit through credential verification, durable
        // replay checks, ML-KEM and relay signing. A verified credential cannot
        // lose a second race for worker capacity after it has been consumed.
        let transport_tls_server_name = transport_tls_server_name.to_owned();
        let descriptor_commit = Arc::clone(&context.descriptor_commit);
        let relay_id = context.relay_id;
        let replay_state = Arc::clone(&context.ticket_replays);
        let dos = Arc::clone(&context.dos);
        let metrics = Arc::clone(&context.metrics);
        let signer = Arc::clone(&context.relay_authentication_signer);
        let trust = context.transport_trust.clone();
        let kem_id = negotiated.kem.id.code();
        let work = run_blocking_admission_work(move || {
            ensure_transport_trust_current(trust.as_deref(), unix_time_ms(SystemTime::now()))?;
            let puzzle = pending_signed_puzzle_ticket.is_some() || pending_puzzle_ticket.is_some();
            let verify_start = Instant::now();
            let admission = if let Some(signed_ticket) = pending_signed_puzzle_ticket {
                let public_key =
                    dos.signed_ticket_public_key()
                        .ok_or(HandshakeError::InvalidClient(
                            "signed ticket verifier unavailable",
                        ))?;
                verify_signed_puzzle_ticket_binding(
                    &signed_ticket,
                    public_key.as_slice(),
                    &puzzle_params,
                    descriptor_commit.as_slice(),
                    relay_id.as_slice(),
                    &transcript_binding,
                    replay_state.as_ref(),
                )
            } else if let Some(ticket) = pending_puzzle_ticket {
                verify_puzzle_ticket_binding(
                    &ticket,
                    &puzzle_params,
                    descriptor_commit.as_slice(),
                    relay_id.as_slice(),
                    &transcript_binding,
                    replay_state.as_ref(),
                )
            } else if let Some(token) = admission_token {
                dos.verify_token(&token, &relay_id, &transcript_binding, SystemTime::now())
                    .map_err(HandshakeError::Token)
            } else if vpn_binding.is_some() {
                Ok(())
            } else {
                Err(HandshakeError::InvalidClient(
                    "missing admission credential",
                ))
            };
            let puzzle_verify_micros = puzzle.then(|| {
                let elapsed = verify_start.elapsed();
                metrics.record_puzzle_verify(elapsed);
                elapsed.as_micros().min(u128::from(u64::MAX)) as u64
            });
            let result = continue_after_admission(admission, || {
                ensure_transport_trust_current(trust.as_deref(), unix_time_ms(SystemTime::now()))?;
                let mut rng = StdRng::try_from_rng(&mut rand::rngs::SysRng).map_err(|_| {
                    HandshakeError::AdmissionWorker("OS randomness unavailable".to_owned())
                })?;
                let runtime_params = NoiseRuntimeParams {
                    descriptor_commit: descriptor_commit.as_slice(),
                    client_capabilities: client_hello.client_capabilities(),
                    relay_capabilities: &relay_caps_bytes,
                    kem_id,
                    sig_id: client_hello.sig_id(),
                    transport_alpn: SORANET_QUIC_ALPN,
                    tls_server_name: &transport_tls_server_name,
                    resume_hash: vpn_binding.as_ref().map_or_else(
                        || client_hello.resume_hash(),
                        |binding| Some(binding.as_slice()),
                    ),
                };
                match process_client_hello(
                    &client_frame,
                    &runtime_params,
                    signer.as_ref(),
                    &mut rng,
                ) {
                    Ok(result) => Ok(result),
                    Err(NoiseHandshakeError::Downgrade { warnings, .. }) => {
                        Err(HandshakeError::Downgrade { warnings })
                    }
                    Err(error) => Err(HandshakeError::Noise(error)),
                }
            })?;
            Ok((result, puzzle_verify_micros))
        });
        // The client pays neither for this work nor for the wait before it.
        let ((relay_hello, session), puzzle_verify_micros) = attempt.relay_work(work).await?;
        ensure_transport_trust_current(
            context.transport_trust.as_deref(),
            unix_time_ms(SystemTime::now()),
        )?;
        match timeout(
            HANDSHAKE_PAYLOAD_TIMEOUT,
            Self::write_handshake_frame(&mut send, &relay_hello),
        )
        .await
        {
            Ok(Ok(())) => {
                byte_guard.add(relay_hello.len() + 2);
            }
            Ok(Err(error)) => return Err(error),
            Err(_) => return Err(HandshakeError::Timeout("relay hello")),
        }
        send.finish().map_err(HandshakeError::Finish)?;
        negotiated.grease.extend(context.grease.iter().cloned());
        let handshake_bytes = byte_guard.finish();
        Ok(HandshakeOutcome {
            negotiated,
            session,
            handshake_bytes,
            puzzle_verify_micros,
            vpn: vpn_open.map(PendingVpnOpen::into_circuit),
        })
    }
    async fn read_handshake_frame(recv: &mut RecvStream) -> Result<SensitiveBytes, HandshakeError> {
        let mut len_buf = [0u8; 2];
        recv.read_exact(&mut len_buf)
            .await
            .map_err(HandshakeError::Read)?;
        let len = u16::from_be_bytes(len_buf) as usize;
        if len > MAX_HANDSHAKE_FRAME_LEN {
            return Err(HandshakeError::FrameTooLarge(len));
        }
        // Own the allocation before the first payload byte arrives. A short
        // read, timeout or cancelled task may already hold bearer material.
        let mut payload = SensitiveBytes::from_vec(vec![0u8; len]);
        recv.read_exact(payload.as_mut_slice())
            .await
            .map_err(HandshakeError::Read)?;
        Ok(payload)
    }
    async fn write_handshake_frame(
        send: &mut SendStream,
        payload: &[u8],
    ) -> Result<(), HandshakeError> {
        let len = handshake_frame_len_prefix(payload.len())?;
        send.write_all(&len).await.map_err(HandshakeError::Write)?;
        send.write_all(payload)
            .await
            .map_err(HandshakeError::Write)?;
        Ok(())
    }
    async fn read_admin_request<R>(reader: &mut R, deadline: Duration) -> io::Result<String>
    where
        R: AsyncRead + Unpin,
    {
        let bytes = timeout(deadline, async {
            let mut request = Vec::with_capacity(1024);
            let mut buffer = [0_u8; 1024];
            loop {
                let remaining = ADMIN_MAX_HEADER_BYTES_V1.saturating_sub(request.len());
                if remaining == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "admin request headers exceed the first-release limit",
                    ));
                }
                let read_capacity = remaining.min(buffer.len());
                let read = reader.read(&mut buffer[..read_capacity]).await?;
                if read == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "admin request ended before its headers were complete",
                    ));
                }
                request.extend_from_slice(&buffer[..read]);
                if let Some(header_end) = request
                    .windows(4)
                    .position(|window| window == b"\r\n\r\n")
                    .map(|offset| offset + 4)
                {
                    request.truncate(header_end);
                    break;
                }
            }
            Ok::<_, io::Error>(request)
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "admin request timed out"))??;
        String::from_utf8(bytes).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "admin request headers must be valid UTF-8",
            )
        })
    }
    fn admin_http_response(
        status: &str,
        content_type: &str,
        body: &str,
        extra_headers: &str,
    ) -> String {
        format!(
            concat!(
                "HTTP/1.1 {status}\r\n",
                "content-type: {content_type}\r\n",
                "content-length: {length}\r\n",
                "cache-control: no-store\r\n",
                "{extra_headers}",
                "connection: close\r\n",
                "\r\n",
                "{body}"
            ),
            status = status,
            content_type = content_type,
            length = body.len(),
            extra_headers = extra_headers,
            body = body,
        )
    }
    fn parse_admin_request(request: &str) -> Option<ParsedAdminRequest<'_>> {
        let headers = request.strip_suffix("\r\n\r\n")?;
        let (request_line, header_block) = headers.split_once("\r\n").unwrap_or((headers, ""));
        if request_line.is_empty()
            || !request_line.is_ascii()
            || request_line.bytes().any(|byte| byte.is_ascii_control())
        {
            return None;
        }
        // Split only on literal SP. Tabs, repeated spaces, leading/trailing
        // whitespace, and extra fields are rejected instead of normalized.
        let mut request_fields = request_line.split(' ');
        let method = request_fields.next()?;
        let path = request_fields.next()?;
        let version = request_fields.next()?;
        if request_fields.next().is_some()
            || method.is_empty()
            || !method.bytes().all(|byte| byte.is_ascii_alphabetic())
            || !path.starts_with('/')
            || path.starts_with("//")
            || path.contains('#')
            || !path.bytes().all(|byte| byte.is_ascii_graphic())
            || !matches!(version, "HTTP/1.0" | "HTTP/1.1")
        {
            return None;
        }
        let mut token = None;
        let mut host_seen = false;
        for line in header_block.split("\r\n") {
            if header_block.is_empty() {
                break;
            }
            if line.is_empty()
                || line.starts_with(' ')
                || line.starts_with('\t')
                || line.contains('\r')
                || line.contains('\n')
                || !line.is_ascii()
            {
                return None;
            }
            let (name, value) = line.split_once(':')?;
            if name.is_empty()
                || !name.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric()
                        || matches!(
                            byte,
                            b'!' | b'#'
                                | b'$'
                                | b'%'
                                | b'&'
                                | b'\''
                                | b'*'
                                | b'+'
                                | b'-'
                                | b'.'
                                | b'^'
                                | b'_'
                                | b'`'
                                | b'|'
                                | b'~'
                        )
                })
            {
                return None;
            }
            // Permit the conventional single SP after `:`, but reject tabs,
            // repeated/trailing whitespace, and all other control bytes.
            let value = value.strip_prefix(' ').unwrap_or(value);
            if value.starts_with(' ')
                || value.ends_with(' ')
                || value
                    .bytes()
                    .any(|byte| byte.is_ascii_control() || byte == 0x7f)
            {
                return None;
            }
            if name.eq_ignore_ascii_case("content-length")
                || name.eq_ignore_ascii_case("transfer-encoding")
            {
                // The first-release admin protocol is bodyless. Reject framing headers rather
                // than letting a local reverse proxy and this parser disagree about boundaries.
                return None;
            }
            if name.eq_ignore_ascii_case("host") {
                if host_seen
                    || value.is_empty()
                    || !value.bytes().all(|byte| byte.is_ascii_graphic())
                {
                    return None;
                }
                host_seen = true;
            }
            if !name.eq_ignore_ascii_case("authorization") {
                continue;
            }
            if token.is_some() {
                return None;
            }
            let (scheme, candidate) = value.split_once(' ')?;
            if !scheme.eq_ignore_ascii_case("bearer")
                || !(32..=256).contains(&candidate.len())
                || !candidate.bytes().all(|byte| byte.is_ascii_graphic())
                || candidate.contains(' ')
            {
                return None;
            }
            token = Some(candidate);
        }
        if version == "HTTP/1.1" && !host_seen {
            return None;
        }
        Some(ParsedAdminRequest {
            method,
            path,
            bearer_token: token,
        })
    }
    async fn render_admin_request(
        request: &str,
        authorization: &AdminAuthorization,
        context: AdminRenderContext<'_>,
        relay_id: RelayId,
        mode: RelayMode,
    ) -> String {
        let Some(parsed) = Self::parse_admin_request(request) else {
            return Self::admin_http_response(
                "400 Bad Request",
                PLAIN_TEXT_CONTENT_TYPE,
                "malformed request\n",
                "",
            );
        };
        if parsed.method != "GET" {
            return Self::admin_http_response(
                "405 Method Not Allowed",
                PLAIN_TEXT_CONTENT_TYPE,
                "method not allowed\n",
                "allow: GET\r\n",
            );
        }
        let authorized = parsed
            .bearer_token
            .is_some_and(|candidate| authorization.matches(candidate));
        if !authorized {
            return Self::admin_http_response(
                "401 Unauthorized",
                PLAIN_TEXT_CONTENT_TYPE,
                "authentication required\n",
                "www-authenticate: Bearer realm=\"soranet-relay-admin\"\r\n",
            );
        }
        if parsed.path == "/healthz" {
            return Self::admin_http_response("200 OK", PLAIN_TEXT_CONTENT_TYPE, "ok\n", "");
        }
        Self::render_admin_response(parsed.path, context, relay_id, mode).await
    }
    async fn render_admin_response(
        path: &str,
        context: AdminRenderContext<'_>,
        relay_id: RelayId,
        mode: RelayMode,
    ) -> String {
        if path == "/privacy/events" {
            let body = context.privacy_events.drain_ndjson();
            return Self::admin_http_response("200 OK", NDJSON_CONTENT_TYPE, &body, "");
        }
        if path == "/policy/proxy-toggle" {
            let body = context.proxy_policy_events.drain_ndjson();
            return Self::admin_http_response("200 OK", NDJSON_CONTENT_TYPE, &body, "");
        }
        if path != "/metrics" {
            return Self::admin_http_response(
                "404 Not Found",
                PLAIN_TEXT_CONTENT_TYPE,
                "not found\n",
                "",
            );
        }
        let proxy_queue_depth = context.proxy_policy_events.queue_depth() as u64;
        let mut body = context.metrics.render_prometheus(mode, proxy_queue_depth);
        let incentive_summary = {
            let guard = context.performance.lock().await;
            guard.try_summaries()
        };
        let incentive_summary = match incentive_summary {
            Ok(summary) => summary,
            Err(error) => {
                warn!(%error, "unable to render bounded incentive metrics snapshot");
                return Self::admin_http_response(
                    "503 Service Unavailable",
                    PLAIN_TEXT_CONTENT_TYPE,
                    "metrics capacity unavailable\n",
                    "",
                );
            }
        };
        let incentives = match render_incentive_prometheus(relay_id, &incentive_summary, mode) {
            Ok(incentives) => incentives,
            Err(_) => {
                warn!("unable to render incentive metrics within its bounded response corridor");
                return Self::admin_http_response(
                    "503 Service Unavailable",
                    PLAIN_TEXT_CONTENT_TYPE,
                    "metrics capacity unavailable\n",
                    "",
                );
            }
        };
        let privacy_metrics = context.privacy.render_prometheus(mode, SystemTime::now());
        if !body.ends_with('\n') && !incentives.is_empty() {
            body.push('\n');
        }
        body.push_str(&incentives);
        if !body.ends_with('\n') && !privacy_metrics.is_empty() {
            body.push('\n');
        }
        body.push_str(&privacy_metrics);
        Self::admin_http_response("200 OK", PROMETHEUS_CONTENT_TYPE, &body, "")
    }
    /// Answer admin requests for as long as the relay runs.
    async fn serve_admin(
        resources: AdminResources,
        relay_id: RelayId,
        listener: TcpListener,
        mode: RelayMode,
        authorization: Arc<AdminAuthorization>,
    ) {
        let metrics = Arc::clone(&resources.metrics);
        listener::serve(
            listener,
            ADMIN_MAX_CONCURRENT_CONNECTIONS_V1,
            |error| {
                metrics.lifecycle().record_admin_accept_error();
                warn!(%error, "failed to accept an admin connection");
            },
            |stream| {
                Self::serve_admin_connection(
                    resources.clone(),
                    relay_id,
                    stream,
                    mode,
                    Arc::clone(&authorization),
                )
            },
        )
        .await;
    }
    async fn serve_admin_connection(
        resources: AdminResources,
        relay_id: RelayId,
        mut stream: TcpStream,
        mode: RelayMode,
        authorization: Arc<AdminAuthorization>,
    ) {
        let request = match Self::read_admin_request(&mut stream, ADMIN_REQUEST_TIMEOUT).await {
            Ok(request) => request,
            Err(error) => {
                debug!(%error, "failed to read admin request");
                let (status, body) = match error.kind() {
                    io::ErrorKind::TimedOut => ("408 Request Timeout", "request timeout\n"),
                    io::ErrorKind::InvalidData => (
                        "431 Request Header Fields Too Large",
                        "invalid request headers\n",
                    ),
                    _ => ("400 Bad Request", "incomplete request\n"),
                };
                let response = Self::admin_http_response(status, PLAIN_TEXT_CONTENT_TYPE, body, "");
                let _ = timeout(
                    ADMIN_RESPONSE_TIMEOUT,
                    stream.write_all(response.as_bytes()),
                )
                .await;
                return;
            }
        };
        let context = AdminRenderContext {
            metrics: &resources.metrics,
            privacy: &resources.privacy,
            privacy_events: &resources.privacy_events,
            proxy_policy_events: &resources.proxy_policy_events,
            performance: &resources.performance,
        };
        let response =
            Self::render_admin_request(&request, &authorization, context, relay_id, mode).await;
        match timeout(
            ADMIN_RESPONSE_TIMEOUT,
            stream.write_all(response.as_bytes()),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => debug!(%error, "failed to send admin response"),
            Err(_) => debug!("timed out sending admin response"),
        }
        let _ = timeout(ADMIN_RESPONSE_TIMEOUT, stream.shutdown()).await;
    }
    fn prepare_server_transport(
        config: &RelayConfig,
        certificate_bundle: Option<&RelayCertificateBundleV2>,
        directory_valid_until_unix: Option<i64>,
        allow_test_self_signed: bool,
    ) -> Result<(quinn::ServerConfig, Option<RelayTransportTrust>), RelayError> {
        let Some(cert_path) = config.certificate_path() else {
            #[cfg(test)]
            if allow_test_self_signed {
                return Ok((
                    Self::self_signed_server_config(DEFAULT_TLS_SERVER_NAME)?,
                    None,
                ));
            }
            return Err(RelayError::Tls(
                "production relay transport requires tls.certificate_path and tls.private_key_path"
                    .to_owned(),
            ));
        };
        #[cfg(not(test))]
        let _ = allow_test_self_signed;
        let key_path = config.private_key_path().ok_or_else(|| {
            RelayError::Tls(
                "TLS private key path missing after configuration validation".to_owned(),
            )
        })?;
        let certs = Self::load_certificates(cert_path)?;
        let bundle = certificate_bundle.ok_or_else(|| {
            RelayError::Tls(
                "relay transport requires an authenticated relay certificate".to_owned(),
            )
        })?;
        let vpn_enabled = config.vpn_config().is_some_and(|vpn| vpn.enabled);
        let endpoint = if vpn_enabled {
            if !bundle.certificate.roles.exit {
                return Err(RelayError::Tls(
                    "VPN relay certificate must authorize the exit role".to_owned(),
                ));
            }
            select_vpn_endpoint(&bundle.certificate.endpoints).map_err(|error| {
                RelayError::Tls(format!("VPN endpoint selection failed: {error}"))
            })?
        } else {
            select_circuit_endpoint(&bundle.certificate.endpoints).ok_or_else(|| {
                RelayError::Tls(
                    "relay certificate must advertise at least one signed QUIC endpoint for circuits"
                        .to_owned(),
                )
            })?
        };
        let leaf = certs
            .first()
            .ok_or_else(|| RelayError::Tls("TLS certificate chain is empty".to_owned()))?;
        let leaf_spki = leaf_certificate_spki_sha256(leaf.as_ref())
            .map_err(|error| RelayError::Tls(format!("invalid TLS leaf certificate: {error}")))?;
        if leaf_spki != endpoint.tls_spki_sha256 {
            return Err(RelayError::Tls(
                "TLS leaf SPKI does not match the selected signed relay endpoint pin".to_owned(),
            ));
        }
        let certificate_bytes = bundle.try_to_cbor().map_err(|error| {
            RelayError::Tls(format!(
                "failed to encode verified relay certificate: {error}"
            ))
        })?;
        let relay_certificate_sha256: [u8; 32] = Sha256::digest(certificate_bytes).into();
        let relay_mldsa65_public_key: [u8; VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1] = bundle
            .certificate
            .identity_mldsa65
            .as_slice()
            .try_into()
            .map_err(|_| {
                RelayError::Tls(
                    "authenticated relay certificate has an invalid ML-DSA-65 identity width"
                        .to_owned(),
                )
            })?;
        let directory_snapshot_digest = config
            .guard_directory_config()
            .ok_or_else(|| {
                RelayError::Tls(
                    "relay transport requires an authenticated guard directory".to_owned(),
                )
            })?
            .expected_snapshot_digest()?;
        let valid_until_unix = directory_valid_until_unix
            .ok_or_else(|| {
                RelayError::Tls(
                    "relay transport requires authenticated directory validity".to_owned(),
                )
            })?
            .min(bundle.certificate.valid_until);
        let valid_until_ms = u64::try_from(valid_until_unix)
            .ok()
            .and_then(|seconds| seconds.checked_mul(1_000))
            .ok_or_else(|| {
                RelayError::Tls(
                    "authenticated directory validity exceeds Unix milliseconds".to_owned(),
                )
            })?;
        let trust = Some(RelayTransportTrust {
            quic_multiaddr: endpoint.quic_multiaddr.clone(),
            tls_server_name: endpoint.tls_server_name.clone(),
            relay_mldsa65_public_key,
            tls_spki_sha256: leaf_spki,
            relay_certificate_sha256,
            directory_snapshot_digest,
            valid_until_ms,
        });
        let key = Self::load_private_key(key_path)?;
        let strict = config
            .constant_rate_capability()
            .is_some_and(|capability| capability.mode == ConstantRateMode::Strict);
        let server_config = Self::server_config(certs, key, strict)?;
        Ok((server_config, trust))
    }
    #[cfg(test)]
    fn self_signed_server_config(subject: &str) -> Result<quinn::ServerConfig, RelayError> {
        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec![subject.to_owned()])
                .map_err(|error| RelayError::Tls(error.to_string()))?;
        let cert_der = cert.der().clone();
        let key_der = PrivateKeyDer::try_from(signing_key.serialize_der())
            .map_err(|error| RelayError::Tls(error.to_string()))?;
        Self::server_config(vec![cert_der], key_der, false)
    }
    fn server_config(
        certs: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
        strict: bool,
    ) -> Result<quinn::ServerConfig, RelayError> {
        let tls = Self::tls_server_config(certs, key)?;
        let crypto = QuinnRustlsServerConfig::try_from(Arc::new(tls))
            .map_err(|error| RelayError::Tls(error.to_string()))?;
        // A token that a client can reuse would replace the retry for two weeks,
        // and whoever forges the address of its holder could spend it.
        let mut tokens = quinn::ValidationTokenConfig::default();
        tokens.sent(0).log(Arc::new(quinn::NoneTokenLog));
        let mut config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
        config
            .validation_token_config(tokens)
            .transport_config(Self::quic_transport_config(strict))
            .max_incoming(QUIC_MAX_INCOMING_V1)
            .incoming_buffer_size(QUIC_INCOMING_BUFFER_BYTES_V1)
            .incoming_buffer_size_total(QUIC_TOTAL_INCOMING_BUFFER_BYTES_V1)
            // The relay's abuse accounting is keyed to the validated peer
            // address. Disabling migration prevents that identity from
            // changing after admission.
            .migration(false);
        Ok(config)
    }
    /// Transport limits of every relay connection. A relay that requires
    /// strict cells negotiates them with each client, so one configuration
    /// fits all of its circuits.
    fn quic_transport_config(strict: bool) -> Arc<TransportConfig> {
        let mut transport = TransportConfig::default();
        transport
            .max_concurrent_bidi_streams(VarInt::from_u32(1))
            .max_concurrent_uni_streams(VarInt::from_u32(0))
            .max_idle_timeout(Some(
                VarInt::from_u32(QUIC_MAX_IDLE_TIMEOUT_MILLIS_V1).into(),
            ))
            .stream_receive_window(VarInt::from_u32(QUIC_STREAM_RECEIVE_WINDOW_BYTES_V1))
            .receive_window(VarInt::from_u32(QUIC_PREAUTH_RECEIVE_WINDOW_BYTES_V1))
            .send_window(QUIC_SEND_WINDOW_BYTES_V1)
            .crypto_buffer_size(QUIC_CRYPTO_BUFFER_BYTES_V1)
            // Quinn sends DATAGRAMs only if it can also receive them. The
            // best-effort path never reads any, so it advertises a zero size,
            // and a peer that sends one breaks the protocol.
            .datagram_receive_buffer_size(Some(0))
            .datagram_send_buffer_size(QUIC_DATAGRAM_BUFFER_BYTES_V1)
            // The spin bit leaks an otherwise unnecessary RTT signal.
            .allow_spin(false);
        if strict {
            // The schedule alone decides when a packet leaves and how large it
            // is. A cell fits the minimum QUIC packet, so path probes and
            // batched sends could only add packets of other sizes.
            transport
                .datagram_receive_buffer_size(Some(QUIC_DATAGRAM_BUFFER_BYTES_V1))
                .congestion_controller_factory(Arc::new(FixedWindow))
                .mtu_discovery_config(None)
                .enable_segmentation_offload(false);
        }
        Arc::new(transport)
    }
    fn tls_server_config(
        certs: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
    ) -> Result<rustls::ServerConfig, RelayError> {
        let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| RelayError::Tls(error.to_string()))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|error| RelayError::Tls(error.to_string()))?;
        // The signed hybrid handshake and the SNR1 record layer run after QUIC setup.
        // Replayable TLS 0-RTT data must never reach either protocol.
        tls.max_early_data_size = 0;
        // A resumption ticket would link the connections of one client to each other.
        tls.send_tls13_tickets = 0;
        tls.alpn_protocols = vec![SORANET_QUIC_ALPN.to_vec()];
        Ok(tls)
    }
    pub(crate) fn load_certificates(
        path: &std::path::Path,
    ) -> Result<Vec<CertificateDer<'static>>, RelayError> {
        let data = read_bounded_direct_regular_file(
            path,
            TLS_CERTIFICATE_CHAIN_MAX_BYTES_V1,
            "relay TLS certificate chain",
        )?;
        let mut certs = Vec::new();
        for entry in CertificateDer::pem_slice_iter(&data) {
            if certs.len() == TLS_CERTIFICATE_CHAIN_MAX_ENTRIES_V1 {
                return Err(RelayError::Tls(format!(
                    "relay TLS certificate chain exceeds the first-release {TLS_CERTIFICATE_CHAIN_MAX_ENTRIES_V1}-certificate limit"
                )));
            }
            certs
                .try_reserve_exact(1)
                .map_err(|_| RelayError::Tls("failed to reserve bounded TLS chain".to_owned()))?;
            let certificate = entry.map_err(|error| RelayError::Tls(error.to_string()))?;
            certs.push(certificate);
        }
        if certs.is_empty() {
            return Err(RelayError::Tls(
                "no certificates found in PEM file".to_string(),
            ));
        }
        Ok(certs)
    }
    pub(crate) fn load_private_key(
        path: &std::path::Path,
    ) -> Result<PrivateKeyDer<'static>, RelayError> {
        let mut data = read_bounded_private_regular_file(
            path,
            TLS_PRIVATE_KEY_MAX_BYTES_V1,
            "relay TLS private key",
        )?;
        let key = PrivateKeyDer::from_pem_slice(&data)
            .map_err(|error| RelayError::Tls(error.to_string()));
        data.clear();
        key
    }
}
#[cfg(test)]
mod deployment_hardening_tests {
    use super::*;

    #[test]
    fn configured_guard_pinning_proof_persistence_failure_is_fatal() {
        let path = Path::new("/var/lib/soranet-relay/guard-pinning-proofs/relay.json");
        let source = io::Error::new(io::ErrorKind::PermissionDenied, "read-only volume");
        let error = require_guard_pinning_proof_persistence(path, Err(source))
            .expect_err("configured proof persistence must fail startup");
        let ConfigError::GuardDirectory(message) = error else {
            panic!("pinning proof persistence must map to guard-directory configuration error");
        };
        assert!(message.contains(&path.display().to_string()));
        assert!(message.contains("failed to persist configured guard pinning proof"));
        assert!(message.contains("read-only volume"));
    }
}
include!("runtime/stream_errors.rs");
fn role_bits(mode: RelayMode) -> u8 {
    match mode {
        RelayMode::Entry => 0x01,
        RelayMode::Middle => 0x02,
        RelayMode::Exit => 0x04,
    }
}
impl CircuitContext {
    fn preflight(&self, client_frame: &[u8]) -> Result<RelayClientHelloPreflight, HandshakeError> {
        #[cfg(any(test, all(feature = "loopback-testing", feature = "dev-tools")))]
        if self.strict_kaigi_loopback {
            let hello = negotiate_client_hello(client_frame, &self.server_caps)?;
            if !hello
                .negotiated
                .constant_rate
                .is_some_and(|cap| cap.mode == ConstantRateMode::Strict)
                || !hello.strict_requested
            {
                return Err(HandshakeError::InvalidClient(
                    "strict Core Kaigi circuit required",
                ));
            }
            return Ok(hello);
        }
        preflight_client_hello(client_frame, &self.server_caps)
    }
}

fn preflight_client_hello(
    client_frame: &[u8],
    server_caps: &ServerCapabilities,
) -> Result<RelayClientHelloPreflight, HandshakeError> {
    let hello = negotiate_client_hello(client_frame, server_caps)?;
    ensure_constant_rate_runtime_available(&hello.negotiated)?;
    Ok(hello)
}

fn negotiate_client_hello(
    client_frame: &[u8],
    server_caps: &ServerCapabilities,
) -> Result<RelayClientHelloPreflight, HandshakeError> {
    // This is deliberately the crypto engine's canonical NK2/NK3 parser. A
    // second relay-local decoder previously diverged from the live wire types
    // and rejected every current ClientHello before admission.
    let metadata = inspect_client_hello(client_frame).map_err(HandshakeError::Noise)?;
    let client_caps = parse_client_advertisement(metadata.client_capabilities())
        .map_err(HandshakeError::Capability)?;
    let negotiated =
        negotiate_capabilities(&client_caps, server_caps).map_err(HandshakeError::Capability)?;
    validate_client_selection(&negotiated, metadata.kem_id(), metadata.sig_id())?;
    Ok(RelayClientHelloPreflight {
        #[cfg(any(test, all(feature = "loopback-testing", feature = "dev-tools")))]
        strict_requested: client_caps
            .constant_rate
            .is_some_and(|cap| cap.mode == ConstantRateMode::Strict),
        metadata,
        negotiated,
    })
}

fn ensure_constant_rate_runtime_available(
    negotiated: &NegotiatedCapabilities,
) -> Result<(), HandshakeError> {
    if negotiated
        .constant_rate
        .is_some_and(|capability| capability.mode == ConstantRateMode::Strict)
    {
        // The locked quinn-proto fixes per-entry accounting.
        // The strict mux must remain unreachable until its scheduling,
        // resource bounds and every payload consumer are qualified end to end.
        return Err(HandshakeError::StrictConstantRateUnavailable);
    }
    Ok(())
}
fn validate_client_selection(
    negotiated: &NegotiatedCapabilities,
    kem_id: u8,
    sig_id: u8,
) -> Result<(), HandshakeError> {
    if negotiated.kem.id.code() != kem_id {
        return Err(HandshakeError::InvalidClient(
            "client kem_id does not match negotiated capability",
        ));
    }
    let Some(sig) = SignatureId::from_code(sig_id) else {
        return Err(HandshakeError::InvalidClient(
            "client sig_id is not a supported signature suite",
        ));
    };
    if !negotiated.signatures.iter().any(|entry| entry.id == sig) {
        return Err(HandshakeError::InvalidClient(
            "client sig_id does not match negotiated capability",
        ));
    }
    Ok(())
}
fn handshake_frame_len_prefix(payload_len: usize) -> Result<[u8; 2], HandshakeError> {
    if payload_len > MAX_HANDSHAKE_FRAME_LEN {
        return Err(HandshakeError::FrameTooLarge(payload_len));
    }
    let len = u16::try_from(payload_len).map_err(|_| HandshakeError::FrameTooLarge(payload_len))?;
    Ok(len.to_be_bytes())
}
fn append_grease_tlvs(
    mut base: Vec<u8>,
    grease: &[GreaseEntry],
) -> Result<Vec<u8>, CapabilityError> {
    let mut encoded_len = base.len();
    if encoded_len > capability::MAX_CAP_VECTOR_LEN {
        return Err(CapabilityError::CapabilityVectorTooLarge);
    }
    for entry in grease {
        let len = u16::try_from(entry.value.len()).map_err(|_| {
            CapabilityError::CapabilityValueTooLarge {
                ty: entry.ty,
                length: entry.value.len(),
            }
        })?;
        encoded_len = encoded_len
            .checked_add(4)
            .and_then(|total| total.checked_add(usize::from(len)))
            .ok_or(CapabilityError::CapabilityVectorTooLarge)?;
        if encoded_len > capability::MAX_CAP_VECTOR_LEN {
            return Err(CapabilityError::CapabilityVectorTooLarge);
        }
    }
    base.try_reserve(encoded_len.saturating_sub(base.len()))
        .map_err(|_| CapabilityError::CapabilityVectorTooLarge)?;
    for entry in grease {
        base.extend_from_slice(&entry.ty.to_be_bytes());
        let len = u16::try_from(entry.value.len()).map_err(|_| {
            CapabilityError::CapabilityValueTooLarge {
                ty: entry.ty,
                length: entry.value.len(),
            }
        })?;
        base.extend_from_slice(&len.to_be_bytes());
        base.extend_from_slice(&entry.value);
    }
    Ok(base)
}
include!("runtime/handshake_diagnostics.rs");
include!("runtime/tests.rs");
