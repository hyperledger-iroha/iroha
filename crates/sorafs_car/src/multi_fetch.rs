//! Multi-source chunk retrieval for SoraFS payloads.
//!
//! The orchestrator defined in this module schedules chunk downloads across a pool of providers,
//! verifies returned data, and emits a consolidated result that higher layers can stream into a CAR
//! writer or on-disk store. It is transport-agnostic: callers provide an async fetcher that knows
//! how to talk to their networking stack or storage adapters, while the scheduler handles
//! determinism, retry policy, and basic fairness.
use crate::{CarBuildPlan, CarPlanError, ChunkFetchSpec};
use futures::{
    Future, FutureExt, StreamExt,
    future::{AbortHandle, abortable},
    stream::FuturesUnordered,
};
use std::{
    collections::{BTreeMap, VecDeque},
    fmt,
    num::{NonZeroU32, NonZeroUsize},
    sync::Arc,
    time::Duration,
};
use tokio::time::Instant;
mod ranges;
mod runtime;
pub use ranges::CarRangeRequest;
use runtime::{ProviderRateWindow, classify_provider_error};

/// Maximum retained payload for the eager convenience API. Larger objects require a sink.
pub const MAX_EAGER_PAYLOAD_BYTES: u64 = 64 * 1024 * 1024;
/// A provider whose request was taken over gets no new one for this long. It stays usable
/// afterwards, because it may be the only one that has some chunk.
const SLOW_PROVIDER_PAUSE: Duration = Duration::from_secs(30);
/// A request may take this many times as long as an idle provider needed, plus the margin,
/// before that provider takes it over. Providers of similar speed never reach it.
const TAKEOVER_FACTOR: u32 = 3;
const TAKEOVER_MARGIN: Duration = Duration::from_secs(1);
/// How long a request may take before a provider that has served nothing yet takes it over.
const TAKEOVER_BY_UNMEASURED: Duration = Duration::from_secs(10);
/// Identifier used to reference providers that can serve SoraFS chunks.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProviderId(String);
impl ProviderId {
    /// Creates a new provider identifier.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
    /// Returns the identifier as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
/// Static configuration for a provider participating in multi-source fetch.
#[derive(Debug, Clone)]
pub struct FetchProvider {
    id: ProviderId,
    max_concurrent_chunks: NonZeroUsize,
    weight: NonZeroU32,
    metadata: Option<ProviderMetadata>,
}
impl FetchProvider {
    /// Creates a provider with the supplied identifier and default limits.
    ///
    /// By default a provider allows two in-flight chunk requests and carries a
    /// weight of one for the round-robin scheduler.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: ProviderId::new(id),
            max_concurrent_chunks: NonZeroUsize::MIN.saturating_add(1),
            weight: NonZeroU32::MIN,
            metadata: None,
        }
    }
    /// Updates the maximum number of concurrent chunk requests permitted.
    #[must_use]
    pub fn with_max_concurrent_chunks(mut self, value: NonZeroUsize) -> Self {
        self.max_concurrent_chunks = value;
        self
    }
    /// Updates the provider weight used by the round-robin scheduler.
    #[must_use]
    pub fn with_weight(mut self, weight: NonZeroU32) -> Self {
        self.weight = weight;
        self
    }
    /// Attaches provider metadata (e.g., capabilities, stakes) if available.
    #[must_use]
    pub fn with_metadata(mut self, metadata: ProviderMetadata) -> Self {
        self.metadata = Some(metadata);
        self
    }
    /// Returns the provider identifier.
    #[must_use]
    pub fn id(&self) -> &ProviderId {
        &self.id
    }
    /// Returns the maximum number of in-flight chunk requests permitted.
    #[must_use]
    pub fn max_concurrent_chunks(&self) -> usize {
        self.max_concurrent_chunks.get()
    }
    /// Returns the provider scheduling weight.
    #[must_use]
    pub fn weight(&self) -> NonZeroU32 {
        self.weight
    }
    /// Returns optional metadata describing this provider.
    #[must_use]
    pub fn metadata(&self) -> Option<&ProviderMetadata> {
        self.metadata.as_ref()
    }
}
/// Supplemental metadata sourced from provider advertisements.
#[derive(Debug, Clone)]
pub struct ProviderMetadata {
    pub provider_id: Option<String>,
    pub profile_id: Option<String>,
    pub profile_aliases: Vec<String>,
    pub availability: Option<String>,
    pub stake_amount: Option<String>,
    pub max_streams: Option<u16>,
    /// Signed per-token request quota; consumed before dispatch, including failed requests.
    pub requests_per_minute: Option<u32>,
    pub refresh_deadline: Option<u64>,
    pub expires_at: Option<u64>,
    pub ttl_secs: Option<u64>,
    pub allow_unknown_capabilities: bool,
    pub capability_names: Vec<String>,
    pub rendezvous_topics: Vec<String>,
    pub notes: Option<String>,
    pub range_capability: Option<RangeCapability>,
    pub stream_budget: Option<StreamBudget>,
    pub transport_hints: Vec<TransportHint>,
    /// Optional admin endpoint exposing privacy telemetry.
    pub privacy_events_url: Option<String>,
}
impl ProviderMetadata {
    #[must_use]
    pub fn new() -> Self {
        Self {
            provider_id: None,
            profile_id: None,
            profile_aliases: Vec::new(),
            availability: None,
            stake_amount: None,
            max_streams: None,
            requests_per_minute: None,
            refresh_deadline: None,
            expires_at: None,
            ttl_secs: None,
            allow_unknown_capabilities: false,
            capability_names: Vec::new(),
            rendezvous_topics: Vec::new(),
            notes: None,
            range_capability: None,
            stream_budget: None,
            transport_hints: Vec::new(),
            privacy_events_url: None,
        }
    }
}
impl Default for ProviderMetadata {
    fn default() -> Self {
        Self::new()
    }
}
/// Range-capability metadata decoded from provider adverts.
#[derive(Debug, Clone)]
pub struct RangeCapability {
    pub max_chunk_span: u32,
    pub min_granularity: u32,
    pub supports_sparse_offsets: bool,
    pub requires_alignment: bool,
    pub supports_merkle_proof: bool,
}
/// Stream budget advertised by providers.
#[derive(Debug, Clone)]
pub struct StreamBudget {
    pub max_in_flight: u16,
    pub max_bytes_per_sec: u64,
    pub burst_bytes: Option<u64>,
}
/// Transport hint advertised by providers for ranged fetch.
#[derive(Debug, Clone)]
pub struct TransportHint {
    pub protocol: String,
    pub protocol_id: u8,
    pub priority: u8,
}
/// Normalised transport protocols understood by the fetcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportProtocolKind {
    /// HTTP range transport served by Torii.
    ToriiHttpRange,
    /// QUIC stream delivery.
    QuicStream,
    /// SoraNet relay transport.
    SoraNetRelay,
    /// Vendor-specific transport. The orchestrator ignores it for capability matching.
    VendorReserved,
    /// Transport protocol is unknown to the orchestrator.
    Unknown,
}
impl TransportProtocolKind {
    /// Classify a hint by its advertised `protocol_id`; the `protocol` label is display-only.
    const fn from_hint(hint: &TransportHint) -> Self {
        match hint.protocol_id {
            1 => Self::ToriiHttpRange,
            2 => Self::QuicStream,
            3 => Self::SoraNetRelay,
            255 => Self::VendorReserved,
            _ => Self::Unknown,
        }
    }
}
impl TransportHint {
    /// Returns the transport protocol advertised by this hint's `protocol_id`.
    #[must_use]
    pub fn protocol_kind(&self) -> TransportProtocolKind {
        TransportProtocolKind::from_hint(self)
    }
}
/// Reasons a provider cannot serve a specific chunk request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapabilityMismatch {
    /// Provider metadata omitted the mandatory range capability descriptor.
    MissingRangeCapability,
    /// Chunk length exceeds the provider's advertised window.
    ChunkTooLarge {
        /// Length of the requested chunk in bytes.
        chunk_length: u32,
        /// Maximum contiguous span the provider is willing to serve.
        max_span: u32,
    },
    /// Chunk offset is not aligned to the advertised granularity.
    OffsetMisaligned {
        /// Byte offset of the chunk in the payload.
        offset: u64,
        /// Required alignment in bytes.
        required_alignment: u32,
    },
    /// Chunk length is not a multiple of the advertised granularity.
    LengthMisaligned {
        /// Chunk length in bytes.
        length: u32,
        /// Required alignment in bytes.
        required_alignment: u32,
    },
    /// Chunk length exceeds the provider's burst or rate budget.
    StreamBurstTooSmall {
        /// Chunk length in bytes.
        chunk_length: u32,
        /// Maximum burst window permitted (bytes).
        burst_limit: u64,
    },
}
impl fmt::Display for CapabilityMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingRangeCapability => write!(
                f,
                "provider metadata is missing the chunk_range_fetch capability descriptor"
            ),
            Self::ChunkTooLarge {
                chunk_length,
                max_span,
            } => write!(
                f,
                "chunk length {chunk_length} B exceeds provider max_chunk_span {max_span} B"
            ),
            Self::OffsetMisaligned {
                offset,
                required_alignment,
            } => write!(
                f,
                "chunk offset {offset} is not aligned to {required_alignment}-byte granularity"
            ),
            Self::LengthMisaligned {
                length,
                required_alignment,
            } => write!(
                f,
                "chunk length {length} B is not aligned to {required_alignment}-byte granularity"
            ),
            Self::StreamBurstTooSmall {
                chunk_length,
                burst_limit,
            } => write!(
                f,
                "chunk length {chunk_length} B exceeds provider stream burst budget {burst_limit} B"
            ),
        }
    }
}
/// Fetch-time configuration knobs for the orchestrator.
#[derive(Clone)]
pub struct FetchOptions {
    /// Combine adjacent chunks for transports implementing authenticated block CAR ranges.
    /// Generic chunk fetchers keep this disabled.
    pub coalesce_car_ranges: bool,
    /// Maximum complete object accepted before allocating or dispatching any payload request.
    pub max_payload_bytes: u64,
    /// Maximum sum of chunks, files, and logical path components in the admitted plan.
    ///
    /// Receipts and canonical CAR geometry remain proportional to this separately bounded
    /// inventory. This does not describe the payload reservation tracked by the buffer limit.
    pub max_metadata_entries: usize,
    /// Maximum reserved bytes across running requests and the ordered delivery window.
    pub max_buffered_bytes: usize,
    /// Absolute fetch deadline, including provider cooldowns and sink delivery.
    pub session_timeout: Duration,
    /// Verify returned chunk length against the plan.
    pub verify_lengths: bool,
    /// Verify returned chunk digest against the plan (BLAKE3-256).
    pub verify_digests: bool,
    /// Attempts a chunk gets before the fetch gives up; `None` means unlimited retries.
    ///
    /// A chunk goes first to providers that have not failed it. One that failed it is asked
    /// again only within this limit, while no other can take the chunk. The fetch gives up only
    /// once the limit is reached and every live, compatible, allowed provider has failed the
    /// chunk, so a few bad providers cannot hide one that has it.
    pub per_chunk_retry_limit: Option<usize>,
    /// Consecutive failures before a provider is marked disabled. `0` disables the guard.
    ///
    /// Requests that were already running when one failed belong to the same failure, so one
    /// lost connection counts once. A chunk that the provider fails again within the retry
    /// limit also counts once, so a single damaged chunk cannot disable its provider.
    pub provider_failure_threshold: usize,
    /// Hard cap on total in-flight requests across all providers; `None` uses the
    /// sum of provider capacities.
    pub global_parallel_limit: Option<usize>,
    /// Optional scoring policy used to influence provider priority.
    pub score_policy: Option<Arc<dyn ScorePolicy>>,
}
impl Default for FetchOptions {
    fn default() -> Self {
        Self {
            coalesce_car_ranges: false,
            max_payload_bytes: 8 * 1024 * 1024 * 1024,
            max_metadata_entries: 262_144,
            max_buffered_bytes: 16 * 1024 * 1024,
            session_timeout: Duration::from_secs(15 * 60),
            verify_lengths: true,
            verify_digests: true,
            per_chunk_retry_limit: Some(3),
            provider_failure_threshold: 3,
            global_parallel_limit: None,
            score_policy: None,
        }
    }
}
impl fmt::Debug for FetchOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FetchOptions")
            .field("coalesce_car_ranges", &self.coalesce_car_ranges)
            .field("max_payload_bytes", &self.max_payload_bytes)
            .field("max_metadata_entries", &self.max_metadata_entries)
            .field("max_buffered_bytes", &self.max_buffered_bytes)
            .field("session_timeout", &self.session_timeout)
            .field("verify_lengths", &self.verify_lengths)
            .field("verify_digests", &self.verify_digests)
            .field("per_chunk_retry_limit", &self.per_chunk_retry_limit)
            .field(
                "provider_failure_threshold",
                &self.provider_failure_threshold,
            )
            .field("global_parallel_limit", &self.global_parallel_limit)
            .field(
                "score_policy",
                &self.score_policy.as_ref().map(|_| "ScorePolicy"),
            )
            .finish()
    }
}
impl FetchOptions {
    /// Admit complete object and metadata inventory limits before derived fetch allocations.
    pub fn validate_plan_limits(&self, plan: &CarBuildPlan) -> Result<(), MultiSourceError> {
        if self.max_payload_bytes == 0 || plan.content_length > self.max_payload_bytes {
            return Err(MultiSourceError::ResourceLimit(
                "complete payload exceeds the configured object limit",
            ));
        }
        let entries = plan
            .files
            .iter()
            .try_fold(plan.chunks.len(), |count, file| {
                count.checked_add(1)?.checked_add(file.path.len())
            });
        if self.max_metadata_entries == 0
            || self.max_metadata_entries > crate::CAR_PLAN_MAX_CHUNKS
            || entries.is_none_or(|count| count > self.max_metadata_entries)
        {
            return Err(MultiSourceError::ResourceLimit(
                "plan exceeds the configured metadata inventory limit",
            ));
        }
        Ok(())
    }
}
/// Request metadata passed to the caller-supplied fetcher.
#[derive(Debug, Clone)]
pub struct FetchRequest {
    /// Contiguous range beginning at `spec`. A range fetcher returns all raw bytes in plan order.
    pub car_range: Option<CarRangeRequest>,
    /// Provider to contact for this attempt.
    pub provider: Arc<FetchProvider>,
    /// Chunk specification describing offset, length, and digest expectation.
    pub spec: ChunkFetchSpec,
    /// 1-based attempt counter for the chunk.
    pub attempt: usize,
}
/// Successful chunk response returned by the fetcher.
#[derive(Debug, Clone)]
pub struct ChunkResponse {
    /// Raw chunk bytes as returned by the provider.
    pub bytes: Vec<u8>,
}
impl ChunkResponse {
    /// Creates a new response wrapper.
    #[must_use]
    pub fn new(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }
}
/// Verification failures encountered while validating chunk contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChunkVerificationError {
    /// Chunk length differed from the plan.
    LengthMismatch { expected: u32, actual: usize },
    /// BLAKE3 digest differed from the plan.
    DigestMismatch {
        expected: [u8; 32],
        actual: [u8; 32],
    },
}
/// Categorises a failed chunk attempt.
#[derive(Debug, Clone)]
pub enum AttemptFailure {
    /// Transport or provider-level failure (timeout, HTTP error, etc.).
    Provider {
        message: String,
        policy_block: Option<PolicyBlockEvidence>,
    },
    /// Provider returned data that failed deterministic verification.
    InvalidChunk(ChunkVerificationError),
}
/// Evidence emitted when a gateway blocks a request for policy reasons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyBlockEvidence {
    /// Status observed on the wire.
    pub observed_status: reqwest::StatusCode,
    /// Exact canonical policy code parsed from the gateway response body.
    pub code: String,
    /// Governed decision source (`baseline` or `legal_safety_hold`).
    pub source: String,
    /// Lowercase hexadecimal digest of the active governed catalog.
    pub catalog_digest_hex: String,
}
/// Detailed information about the most recent attempt for a chunk.
#[derive(Debug, Clone)]
pub struct AttemptError {
    /// Provider that served (or attempted to serve) the chunk.
    pub provider: ProviderId,
    /// Failure mode for the attempt.
    pub failure: AttemptFailure,
}
/// Receipt describing how a chunk was ultimately retrieved.
#[derive(Debug, Clone)]
pub struct ChunkReceipt {
    /// Index of the chunk within the plan (0-based).
    pub chunk_index: usize,
    /// Provider that successfully supplied the chunk.
    pub provider: ProviderId,
    /// Attempts taken to retrieve the chunk (including successes).
    pub attempts: usize,
    /// Latency of the successful attempt in milliseconds.
    pub latency_ms: f64,
    /// Size of the chunk payload in bytes.
    pub bytes: u32,
}
/// Aggregate report for a provider after a fetch session.
#[derive(Debug, Clone)]
pub struct ProviderReport {
    /// Provider configuration.
    pub provider: Arc<FetchProvider>,
    /// Number of successful chunk deliveries.
    pub successes: usize,
    /// Number of failed provider requests, counting a rejected range once.
    pub failures: usize,
    /// Whether the provider was disabled due to consecutive failures.
    pub disabled: bool,
}
/// Final outcome returned by the orchestrator.
#[derive(Debug, Clone)]
pub struct FetchOutcome {
    /// Chunk payloads ordered by their index in the plan.
    pub chunks: Vec<Vec<u8>>,
    /// Receipts describing the serving provider for each chunk.
    pub chunk_receipts: Vec<ChunkReceipt>,
    /// Per-provider statistics from the session.
    pub provider_reports: Vec<ProviderReport>,
}
/// Completed consuming fetch. Payload bytes have been delivered to the sink and released.
#[derive(Debug, Clone)]
pub struct StreamFetchOutcome {
    /// Receipts in plan order, including each verified chunk's length.
    pub chunk_receipts: Vec<ChunkReceipt>,
    /// Per-provider health statistics; throttling does not count as failure.
    pub provider_reports: Vec<ProviderReport>,
    /// Peak bytes reserved by running requests and completed chunks awaiting ordered delivery.
    pub peak_buffered_bytes: usize,
}

struct InternalFetchOutcome {
    retained: FetchOutcome,
    peak_buffered_bytes: usize,
}
impl FetchOutcome {
    /// Concatenates chunks in plan order, returning the assembled payload.
    #[must_use]
    pub fn assemble_payload(&self) -> Vec<u8> {
        let total: usize = self.chunks.iter().map(Vec::len).sum();
        let mut out = Vec::with_capacity(total);
        for chunk in &self.chunks {
            out.extend_from_slice(chunk);
        }
        out
    }
}
/// Chunk payload delivered to observers when streaming is enabled.
pub struct ChunkDelivery<'a> {
    /// Index of the chunk within the plan (0-based).
    pub chunk_index: usize,
    /// Original chunk specification describing offset, length, and digest.
    pub spec: &'a ChunkFetchSpec,
    /// Provider that served the chunk.
    pub provider: &'a ProviderId,
    /// Attempts taken (including the successful attempt).
    pub attempts: usize,
    /// Latency of the successful attempt in milliseconds.
    pub latency_ms: f64,
    /// Verified chunk bytes.
    pub bytes: &'a [u8],
}
/// Errors emitted by chunk observers.
#[derive(Debug, Clone)]
pub struct ObserverError {
    message: String,
}
impl ObserverError {
    /// Creates a new observer error with the provided message.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}
impl fmt::Display for ObserverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ObserverError {}
impl From<&str> for ObserverError {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}
impl From<String> for ObserverError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}
/// Observer invoked when chunks become available in plan order.
pub trait ChunkObserver: Send {
    /// Called once per chunk after verification succeeds.
    fn on_chunk(&mut self, delivery: ChunkDelivery<'_>) -> Result<(), ObserverError>;
}
impl<F> ChunkObserver for F
where
    F: for<'a> FnMut(ChunkDelivery<'a>) -> Result<(), ObserverError> + Send,
{
    fn on_chunk(&mut self, delivery: ChunkDelivery<'_>) -> Result<(), ObserverError> {
        self(delivery)
    }
}
fn effective_capacity(provider: &FetchProvider) -> usize {
    let configured = provider.max_concurrent_chunks();
    let mut capacity = configured;
    if let Some(metadata) = provider.metadata()
        && let Some(budget) = &metadata.stream_budget
    {
        let budget_limit = usize::from(budget.max_in_flight.max(1));
        capacity = capacity.min(budget_limit.max(1));
    }
    capacity.max(1)
}
pub(crate) fn provider_can_serve_chunk(
    provider: &FetchProvider,
    spec: &ChunkFetchSpec,
) -> Result<(), CapabilityMismatch> {
    let Some(metadata) = provider.metadata() else {
        return Ok(());
    };
    let range = metadata
        .range_capability
        .as_ref()
        .ok_or(CapabilityMismatch::MissingRangeCapability)?;
    if spec.length > range.max_chunk_span {
        return Err(CapabilityMismatch::ChunkTooLarge {
            chunk_length: spec.length,
            max_span: range.max_chunk_span,
        });
    }
    if range.requires_alignment {
        let alignment = u64::from(range.min_granularity.max(1));
        if !spec.offset.is_multiple_of(alignment) {
            return Err(CapabilityMismatch::OffsetMisaligned {
                offset: spec.offset,
                required_alignment: range.min_granularity,
            });
        }
        if u64::from(spec.length) % alignment != 0 {
            return Err(CapabilityMismatch::LengthMisaligned {
                length: spec.length,
                required_alignment: range.min_granularity,
            });
        }
    }
    if let Some(budget) = &metadata.stream_budget {
        let mut burst_limit = budget
            .burst_bytes
            .filter(|value| *value > 0)
            .unwrap_or_else(|| budget.max_bytes_per_sec.max(1));
        if budget.max_bytes_per_sec != 0 {
            // A larger concurrency burst cannot authorize a single request that would exceed
            // the gateway's complete one-second byte quota in every possible window.
            burst_limit = burst_limit.min(budget.max_bytes_per_sec);
        }
        if u64::from(spec.length) > burst_limit {
            return Err(CapabilityMismatch::StreamBurstTooSmall {
                chunk_length: spec.length,
                burst_limit,
            });
        }
    }
    Ok(())
}
/// Errors returned by the multi-source fetch orchestrator.
#[derive(Debug)]
pub enum MultiSourceError {
    /// Configured complete-object or buffered-response resource limit was exceeded.
    ResourceLimit(&'static str),
    /// The absolute fetch deadline expired, including time spent in quota cooldowns.
    DeadlineExceeded,
    /// The fetch plan was malformed or its bounded fetch specification inventory could not be
    /// allocated.
    InvalidPlan(CarPlanError),
    /// No providers were supplied.
    NoProviders,
    /// All providers became unavailable before completing the plan.
    NoHealthyProviders {
        chunk_index: usize,
        attempts: usize,
        last_error: Option<Box<AttemptError>>,
    },
    /// Providers were available but none could satisfy the capability constraints.
    NoCompatibleProviders {
        /// Chunk index that could not be scheduled.
        chunk_index: usize,
        /// Providers evaluated alongside their incompatibility reason.
        providers: Vec<(ProviderId, CapabilityMismatch)>,
    },
    /// Every currently available compatible provider was rejected by the score policy.
    NoPolicyEligibleProviders {
        /// Chunk index that could not be scheduled.
        chunk_index: usize,
        /// Available compatible providers rejected by the policy.
        providers: Vec<ProviderId>,
    },
    /// Reached the retry limit for a chunk that every usable provider has failed.
    ExhaustedRetries {
        chunk_index: usize,
        attempts: usize,
        last_error: Box<AttemptError>,
    },
    /// Observer (streaming callback) returned an error.
    ObserverFailed {
        chunk_index: usize,
        source: ObserverError,
    },
    /// Internal invariant violation (should not occur; indicates a logic bug).
    InternalInvariant(String),
}
impl fmt::Display for MultiSourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ResourceLimit(reason) => write!(f, "fetch resource limit exceeded: {reason}"),
            Self::DeadlineExceeded => f.write_str("fetch session deadline exceeded"),
            Self::InvalidPlan(error) => write!(f, "invalid multi-source fetch plan: {error}"),
            Self::NoProviders => write!(f, "no providers available for multi-source fetch"),
            Self::NoHealthyProviders {
                chunk_index,
                attempts,
                ..
            } => write!(
                f,
                "no healthy providers remaining for chunk {chunk_index} after {attempts} attempt(s)"
            ),
            Self::NoCompatibleProviders {
                chunk_index,
                providers,
            } => {
                let details = providers
                    .iter()
                    .map(|(provider, reason)| format!("{provider}: {reason}"))
                    .collect::<Vec<_>>()
                    .join("; ");
                write!(
                    f,
                    "no compatible providers for chunk {chunk_index}: {details}"
                )
            }
            Self::NoPolicyEligibleProviders {
                chunk_index,
                providers,
            } => {
                let providers = providers
                    .iter()
                    .map(ProviderId::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(
                    f,
                    "score policy rejected every available provider for chunk {chunk_index}: {providers}"
                )
            }
            Self::ExhaustedRetries {
                chunk_index,
                attempts,
                ..
            } => write!(
                f,
                "retry budget exhausted for chunk {chunk_index} after {attempts} attempt(s)"
            ),
            Self::ObserverFailed {
                chunk_index,
                source,
            } => write!(f, "chunk observer failed for chunk {chunk_index}: {source}"),
            Self::InternalInvariant(reason) => {
                write!(f, "internal orchestrator invariant violated: {reason}")
            }
        }
    }
}
impl std::error::Error for MultiSourceError {}
struct ChunkAttempt {
    spec: ChunkFetchSpec,
    attempts: usize,
}
/// What went wrong so far for one chunk that has no verified response yet.
struct ChunkFailures {
    last_error: AttemptError,
    /// Providers that failed a request for this chunk alone, by position. A failed range says
    /// nothing about any single chunk in it.
    providers: Vec<usize>,
}
/// Providers that already failed `chunk_index`.
fn failed_providers(failures: &BTreeMap<usize, ChunkFailures>, chunk_index: usize) -> &[usize] {
    failures
        .get(&chunk_index)
        .map_or(&[], |failures| failures.providers.as_slice())
}
type BoxedObserver = Box<dyn ChunkObserver + 'static>;
pub async fn fetch_plan_parallel<F, Fut, E>(
    plan: &CarBuildPlan,
    providers: impl IntoIterator<Item = FetchProvider>,
    fetcher: F,
    options: FetchOptions,
) -> Result<FetchOutcome, MultiSourceError>
where
    F: Fn(FetchRequest) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<ChunkResponse, E>> + Send + 'static,
    E: std::error::Error + Send + Sync + 'static,
{
    fetch_plan_parallel_internal(plan, providers, fetcher, options, None)
        .await
        .map(|outcome| outcome.retained)
}
/// Consume verified chunks in plan order without retaining the complete payload.
///
/// The response reservation window includes unfinished requests and completed out-of-order
/// chunks. Observer callbacks must return promptly; an elapsed deadline is checked after every
/// callback. On failure the sink may contain a verified prefix and must not be published.
pub async fn fetch_plan_parallel_with_observer<F, Fut, E, O>(
    plan: &CarBuildPlan,
    providers: impl IntoIterator<Item = FetchProvider>,
    fetcher: F,
    options: FetchOptions,
    observer: O,
) -> Result<StreamFetchOutcome, MultiSourceError>
where
    F: Fn(FetchRequest) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<ChunkResponse, E>> + Send + 'static,
    E: std::error::Error + Send + Sync + 'static,
    O: ChunkObserver + 'static,
{
    let outcome =
        fetch_plan_parallel_internal(plan, providers, fetcher, options, Some(Box::new(observer)))
            .await?;
    Ok(StreamFetchOutcome {
        chunk_receipts: outcome.retained.chunk_receipts,
        provider_reports: outcome.retained.provider_reports,
        peak_buffered_bytes: outcome.peak_buffered_bytes,
    })
}
#[derive(Clone)]
struct ProviderState {
    config: Arc<FetchProvider>,
    capacity: usize,
    burst_limit: Option<u64>,
    bytes_inflight: u64,
    inflight: usize,
    failures: usize,
    consecutive_failures: usize,
    successes: usize,
    disabled: bool,
    rate_window: ProviderRateWindow,
    /// Requests from this number on started after the last counted failure.
    failures_counted_before: u64,
    /// Duration and payload length of the latest verified response.
    pace: Option<(Duration, u64)>,
}
impl std::fmt::Debug for ProviderState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderState")
            .field("config", &self.config)
            .field("capacity", &self.capacity)
            .field("burst_limit", &self.burst_limit)
            .field("bytes_inflight", &self.bytes_inflight)
            .field("inflight", &self.inflight)
            .field("failures", &self.failures)
            .field("consecutive_failures", &self.consecutive_failures)
            .field("successes", &self.successes)
            .field("disabled", &self.disabled)
            .finish()
    }
}
impl ProviderState {
    fn new(config: FetchProvider) -> Self {
        let capacity = effective_capacity(&config);
        let burst_limit = config
            .metadata()
            .and_then(|metadata| metadata.stream_budget.as_ref())
            .map(|budget| {
                budget
                    .burst_bytes
                    .filter(|value| *value > 0)
                    .unwrap_or_else(|| budget.max_bytes_per_sec.max(1))
            });
        Self {
            rate_window: ProviderRateWindow::new(&config),
            config: Arc::new(config),
            capacity,
            burst_limit,
            bytes_inflight: 0,
            inflight: 0,
            failures: 0,
            consecutive_failures: 0,
            successes: 0,
            disabled: false,
            failures_counted_before: 0,
            pace: None,
        }
    }
    fn capacity(&self) -> usize {
        self.capacity
    }
    fn is_available(&self) -> bool {
        !self.disabled && self.inflight < self.capacity()
    }
    /// Whether a request of this length could start now.
    fn can_take(&self, length: u32, now: Instant) -> bool {
        let length = u64::from(length);
        self.is_available()
            && self.rate_window.ready_at(length, now) <= now
            && self
                .burst_limit
                .is_none_or(|limit| self.bytes_inflight.saturating_add(length) <= limit)
    }
    /// How long this provider should need for `length` bytes, once it has served any. A longer
    /// request is assumed to take proportionally longer, a shorter one just as long.
    fn expected_duration(&self, length: usize) -> Option<Duration> {
        let (duration, served) = self.pace?;
        let ratio = (length as u64).div_ceil(served.max(1)).max(1);
        Some(duration.saturating_mul(u32::try_from(ratio).unwrap_or(u32::MAX)))
    }
    fn record_success(&mut self) {
        self.successes += 1;
        self.consecutive_failures = 0;
    }
    /// Record a failed request. Only a `separate` failure is new evidence about the provider.
    fn record_failure(&mut self, threshold: usize, separate: bool) {
        self.failures += 1;
        if !separate {
            return;
        }
        self.consecutive_failures += 1;
        if threshold != 0 && self.consecutive_failures >= threshold {
            self.disabled = true;
        }
    }
    fn into_report(self) -> ProviderReport {
        ProviderReport {
            provider: self.config,
            successes: self.successes,
            failures: self.failures,
            disabled: self.disabled,
        }
    }
    fn runtime_stats(&self) -> ProviderStats {
        ProviderStats {
            inflight: self.inflight,
            bytes_inflight: self.bytes_inflight,
            successes: self.successes,
            failures: self.failures,
            consecutive_failures: self.consecutive_failures,
            disabled: self.disabled,
        }
    }
}
/// A request that has not ended yet. Its capacity and buffer reservations last until its
/// future is gone, also after a takeover cancelled it.
struct RunningRequest {
    provider_idx: usize,
    /// First chunk of the request.
    spec: ChunkFetchSpec,
    chunk_count: usize,
    length: usize,
    attempt: usize,
    started: Instant,
    cancel: AbortHandle,
}
/// Find the time at which an idle provider should take over the earliest running request, and
/// that request's number.
///
/// Delivery is in order, so one provider that answers just before its time limit can hold back
/// the complete object while every other provider waits for buffer space. Its request goes to
/// an idle provider that has not failed the chunk: soon to one that is known to be much
/// faster, later to one that has served nothing yet.
fn earliest_takeover(
    running: &BTreeMap<u64, RunningRequest>,
    states: &[ProviderState],
    failures: &BTreeMap<usize, ChunkFailures>,
    score_policy: Option<&dyn ScorePolicy>,
    now: Instant,
) -> Option<(Instant, u64)> {
    let (sequence, request) = running
        .iter()
        .min_by_key(|(_, request)| request.spec.chunk_index)?;
    if request.cancel.is_aborted() {
        return None;
    }
    let failed = failed_providers(failures, request.spec.chunk_index);
    let patience = states
        .iter()
        .enumerate()
        .filter(|(index, state)| {
            *index != request.provider_idx
                && !failed.contains(index)
                && state.can_take(request.spec.length, now)
                && matches!(
                    provider_standing(state, &request.spec, score_policy),
                    ProviderStanding::Eligible(_)
                )
        })
        .map(|(_, state)| match state.expected_duration(request.length) {
            Some(expected) => expected
                .saturating_mul(TAKEOVER_FACTOR)
                .saturating_add(TAKEOVER_MARGIN),
            None => TAKEOVER_BY_UNMEASURED,
        })
        .min()?;
    Some((request.started.checked_add(patience)?, *sequence))
}
enum ProviderSelectionOutcome {
    Selected(usize),
    Unavailable,
    Ineligible(Vec<(usize, CapabilityMismatch)>),
    PolicyDenied(Vec<usize>),
}
fn has_active_providers(states: &[ProviderState]) -> bool {
    states.iter().any(|state| !state.disabled)
}
/// Snapshot of provider runtime statistics available to score policies.
#[derive(Debug, Clone)]
pub struct ProviderStats {
    pub inflight: usize,
    pub bytes_inflight: u64,
    pub successes: usize,
    pub failures: usize,
    pub consecutive_failures: usize,
    pub disabled: bool,
}
/// Context supplied to custom score policies.
pub struct ProviderScoreContext<'a> {
    pub provider: &'a FetchProvider,
    pub stats: &'a ProviderStats,
    pub spec: &'a ChunkFetchSpec,
}
/// Decision returned by a score policy.
#[derive(Debug, Clone, Copy)]
pub struct ProviderScoreDecision {
    pub priority_delta: i64,
    pub allow: bool,
}
impl ProviderScoreDecision {
    #[must_use]
    pub fn allow() -> Self {
        Self {
            priority_delta: 0,
            allow: true,
        }
    }
}
impl Default for ProviderScoreDecision {
    fn default() -> Self {
        Self::allow()
    }
}
/// Trait implemented by custom provider scoring policies.
pub trait ScorePolicy: Send + Sync {
    fn score(&self, ctx: ProviderScoreContext<'_>) -> ProviderScoreDecision;
}
/// Whether a provider may be asked for a chunk once it has free capacity and quota.
enum ProviderStanding {
    /// Disabled, or unable to serve this chunk at all.
    Unfit,
    /// Refused by the score policy.
    Denied,
    /// Usable, with this priority adjustment.
    Eligible(i64),
}
fn provider_standing(
    state: &ProviderState,
    spec: &ChunkFetchSpec,
    score_policy: Option<&dyn ScorePolicy>,
) -> ProviderStanding {
    if state.disabled || provider_can_serve_chunk(&state.config, spec).is_err() {
        return ProviderStanding::Unfit;
    }
    let Some(policy) = score_policy else {
        return ProviderStanding::Eligible(0);
    };
    let decision = policy.score(ProviderScoreContext {
        provider: &state.config,
        stats: &state.runtime_stats(),
        spec,
    });
    if decision.allow {
        ProviderStanding::Eligible(decision.priority_delta)
    } else {
        ProviderStanding::Denied
    }
}
/// Pick a provider for `spec`, preferring those that have not failed this chunk.
///
/// A provider in `failed` is asked again if no other usable provider exists, or if none of the
/// others can take the chunk now and it still has `retries_left`. Without that, one failed
/// request of a healthy provider would hand all its chunks to a provider that is busy because
/// it is slow. The last attempts always wait for the providers that were not asked yet.
#[allow(clippy::too_many_arguments)]
fn select_weighted_provider(
    states: &[ProviderState],
    credits: &mut [i64],
    total_weight: i64,
    spec: &ChunkFetchSpec,
    failed: &[usize],
    retries_left: bool,
    score_policy: Option<&dyn ScorePolicy>,
    now: Instant,
) -> ProviderSelectionOutcome {
    if states.is_empty() || states.len() != credits.len() {
        return ProviderSelectionOutcome::Unavailable;
    }
    let serviceable_exists = states
        .iter()
        .any(|state| !state.disabled && provider_can_serve_chunk(&state.config, spec).is_ok());
    let mut choice: Option<usize> = None;
    let mut max_credit = i64::MIN;
    let mut policy_denied = Vec::new();
    // A compatible provider remains policy-eligible while its quota or capacity recovers.
    // Only a policy rejection by every compatible live provider is terminal.
    let mut eligible = Vec::new();
    for (idx, state) in states.iter().enumerate() {
        match provider_standing(state, spec, score_policy) {
            ProviderStanding::Unfit => {}
            ProviderStanding::Denied => policy_denied.push(idx),
            ProviderStanding::Eligible(priority_delta) => eligible.push((idx, priority_delta)),
        }
    }
    let policy_eligible_exists = !eligible.is_empty();
    let can_take = |idx: usize| states[idx].can_take(spec.length, now);
    if eligible
        .iter()
        .any(|&(idx, _)| !failed.contains(&idx) && (!retries_left || can_take(idx)))
    {
        eligible.retain(|(idx, _)| !failed.contains(idx));
    }
    for (idx, priority_delta) in eligible {
        let state = &states[idx];
        if !can_take(idx) {
            continue;
        }
        credits[idx] = credits[idx]
            .saturating_add(state.config.weight().get() as i64)
            .saturating_add(priority_delta);
        if credits[idx] > max_credit || choice.is_none() {
            max_credit = credits[idx];
            choice = Some(idx);
        }
    }
    if let Some(idx) = choice {
        credits[idx] -= total_weight;
        return ProviderSelectionOutcome::Selected(idx);
    }
    if !serviceable_exists {
        let mut reasons = Vec::new();
        for (idx, state) in states.iter().enumerate() {
            if state.disabled {
                continue;
            }
            if let Err(reason) = provider_can_serve_chunk(&state.config, spec) {
                reasons.push((idx, reason));
            }
        }
        if !reasons.is_empty() {
            return ProviderSelectionOutcome::Ineligible(reasons);
        }
    }
    if !policy_eligible_exists && !policy_denied.is_empty() {
        return ProviderSelectionOutcome::PolicyDenied(policy_denied);
    }
    ProviderSelectionOutcome::Unavailable
}
fn verify_chunk(
    spec: &ChunkFetchSpec,
    response: &ChunkResponse,
    options: &FetchOptions,
) -> Result<(), ChunkVerificationError> {
    if options.verify_lengths && response.bytes.len() != spec.length as usize {
        return Err(ChunkVerificationError::LengthMismatch {
            expected: spec.length,
            actual: response.bytes.len(),
        });
    }
    if options.verify_digests {
        let digest = blake3::hash(&response.bytes);
        if digest.as_bytes() != &spec.digest {
            return Err(ChunkVerificationError::DigestMismatch {
                expected: spec.digest,
                actual: *digest.as_bytes(),
            });
        }
    }
    Ok(())
}
/// Record the failed request number `sequence` for `specs` and queue its first chunk again.
/// `next_sequence` is the number that the next request will get.
#[allow(clippy::too_many_arguments)]
fn handle_attempt_failure(
    provider_states: &mut [ProviderState],
    provider_idx: usize,
    (sequence, next_sequence): (u64, u64),
    specs: &[ChunkFetchSpec],
    attempt: usize,
    attempt_error: AttemptError,
    options: &FetchOptions,
    failures: &mut BTreeMap<usize, ChunkFailures>,
    pending: &mut VecDeque<ChunkAttempt>,
    pending_front: &mut Option<ChunkAttempt>,
) -> Result<(), MultiSourceError> {
    let repeated = options.per_chunk_retry_limit.is_some()
        && failed_providers(failures, specs[0].chunk_index).contains(&provider_idx);
    let state = &mut provider_states[provider_idx];
    let separate = !repeated && sequence >= state.failures_counted_before;
    if separate {
        state.failures_counted_before = next_sequence;
    }
    state.record_failure(options.provider_failure_threshold, separate);
    for spec in specs {
        let failures = failures
            .entry(spec.chunk_index)
            .or_insert_with(|| ChunkFailures {
                last_error: attempt_error.clone(),
                providers: Vec::new(),
            });
        failures.last_error = attempt_error.clone();
        if specs.len() == 1 && !failures.providers.contains(&provider_idx) {
            failures.providers.push(provider_idx);
        }
    }
    let spec = specs[0].clone();
    let failed = failed_providers(failures, spec.chunk_index);
    let another_provider = provider_states.iter().enumerate().any(|(index, state)| {
        index != provider_idx
            && !failed.contains(&index)
            && matches!(
                provider_standing(state, &spec, options.score_policy.as_deref()),
                ProviderStanding::Eligible(_)
            )
    });
    if let Some(limit) = options.per_chunk_retry_limit
        && attempt >= limit
        && !another_provider
    {
        return Err(MultiSourceError::ExhaustedRetries {
            chunk_index: spec.chunk_index,
            attempts: attempt,
            last_error: Box::new(attempt_error),
        });
    }
    if !has_active_providers(provider_states) {
        return Err(MultiSourceError::NoHealthyProviders {
            chunk_index: spec.chunk_index,
            attempts: attempt,
            last_error: Some(Box::new(attempt_error)),
        });
    }
    let retry = ChunkAttempt {
        spec,
        attempts: attempt,
    };
    if let Some(front) = pending_front.replace(retry) {
        pending.push_front(front);
    }
    Ok(())
}
/// Fetches chunks described by `plan` using the supplied providers and fetcher.
///
/// The orchestrator schedules chunk requests across providers using a weighted round-robin policy,
/// enforces per-provider and global concurrency limits, verifies returned data, and retries failed
/// chunks until they succeed or exhaust the configured retry budget.
async fn fetch_plan_parallel_internal<F, Fut, E>(
    plan: &CarBuildPlan,
    providers: impl IntoIterator<Item = FetchProvider>,
    fetcher: F,
    options: FetchOptions,
    mut observer: Option<BoxedObserver>,
) -> Result<InternalFetchOutcome, MultiSourceError>
where
    F: Fn(FetchRequest) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<ChunkResponse, E>> + Send + 'static,
    E: std::error::Error + Send + Sync + 'static,
{
    if !options.verify_lengths || !options.verify_digests {
        return Err(MultiSourceError::ResourceLimit(
            "chunk integrity verification must remain enabled",
        ));
    }
    if options.session_timeout.is_zero()
        || options.session_timeout > Duration::from_secs(24 * 60 * 60)
    {
        return Err(MultiSourceError::ResourceLimit(
            "session timeout must be between zero and 24 hours",
        ));
    }
    let deadline = Instant::now() + options.session_timeout;
    options.validate_plan_limits(plan)?;
    let consuming = observer.is_some();
    if !consuming && plan.content_length > MAX_EAGER_PAYLOAD_BYTES {
        return Err(MultiSourceError::ResourceLimit(
            "eager payload exceeds 64 MiB; use the consuming sink API",
        ));
    }
    let chunk_specs = plan
        .try_chunk_fetch_specs()
        .map_err(MultiSourceError::InvalidPlan)?;
    if options.max_buffered_bytes == 0
        || options.max_buffered_bytes > 256 * 1024 * 1024
        || chunk_specs
            .iter()
            .any(|spec| spec.length as usize > options.max_buffered_bytes)
    {
        return Err(MultiSourceError::ResourceLimit(
            "one chunk exceeds the configured reorder buffer",
        ));
    }
    let mut provider_states = Vec::new();
    for provider in providers {
        if provider_states.len() == 256 {
            return Err(MultiSourceError::ResourceLimit(
                "provider inventory exceeds 256",
            ));
        }
        if provider
            .metadata()
            .is_some_and(|metadata| metadata.requests_per_minute == Some(0))
        {
            return Err(MultiSourceError::ResourceLimit(
                "provider request quota must be positive",
            ));
        }
        provider_states.push(ProviderState::new(provider));
    }
    if provider_states.is_empty() {
        return Err(MultiSourceError::NoProviders);
    }
    let total_capacity = provider_states
        .iter()
        .map(ProviderState::capacity)
        .fold(0usize, usize::saturating_add);
    let global_limit = options
        .global_parallel_limit
        .unwrap_or(total_capacity)
        .max(1)
        .min(total_capacity)
        .min(256);
    let total_chunks = chunk_specs.len();
    let coalesce = options.coalesce_car_ranges && options.score_policy.is_none();
    // Bound the ordered window in chunks even when each in-flight slot owns a range.
    // The independent payload byte reservation remains the tighter bound for large chunks.
    let delivery_window = if coalesce {
        global_limit.saturating_mul(ranges::MAX_RANGE_CHUNKS)
    } else {
        global_limit
    };
    let mut pending = VecDeque::new();
    let mut undispatched = 0usize;
    let mut pending_front: Option<ChunkAttempt> = None;
    let mut chunk_results = BTreeMap::<usize, Vec<u8>>::new();
    let mut chunk_receipts: Vec<Option<ChunkReceipt>> = vec![None; total_chunks];
    let mut chunk_failures = BTreeMap::<usize, ChunkFailures>::new();
    let mut next_delivery = 0usize;
    let mut buffered_bytes = 0usize;
    let mut peak_buffered_bytes = 0usize;
    let mut payload_hasher = blake3::Hasher::new();
    let mut in_flight: FuturesUnordered<_> = FuturesUnordered::new();
    let mut running = BTreeMap::<u64, RunningRequest>::new();
    let mut next_sequence = 0u64;
    let fetcher = Arc::new(fetcher);
    let total_weight = provider_states
        .iter()
        .map(|state| i64::from(state.config.weight().get()))
        .sum();
    let mut provider_credits = vec![0i64; provider_states.len()];
    let mut completed = 0usize;
    while completed < total_chunks {
        // One reading per round: a pause that ends between two readings would otherwise look
        // over to one check and still running to the other, and the fetch would give up.
        let now = Instant::now();
        if now >= deadline {
            return Err(MultiSourceError::DeadlineExceeded);
        }
        while in_flight.len() < global_limit {
            let task = pending_front
                .take()
                .or_else(|| pending.pop_front())
                .or_else(|| {
                    let spec = chunk_specs.get(undispatched)?.clone();
                    undispatched += 1;
                    Some(ChunkAttempt { spec, attempts: 0 })
                });
            let Some(task) = task else { break };
            // Reserve both unfinished requests and completed out-of-order responses. A stalled
            // first chunk cannot cause the rest of the object to accumulate behind the sink.
            if buffered_bytes.saturating_add(task.spec.length as usize) > options.max_buffered_bytes
                || (consuming
                    && task.spec.chunk_index >= next_delivery.saturating_add(delivery_window))
            {
                pending_front = Some(task);
                break;
            }
            let selection = select_weighted_provider(
                &provider_states,
                &mut provider_credits,
                total_weight,
                &task.spec,
                failed_providers(&chunk_failures, task.spec.chunk_index),
                options
                    .per_chunk_retry_limit
                    .is_none_or(|limit| task.attempts < limit),
                options.score_policy.as_deref(),
                now,
            );
            let provider_idx = match selection {
                ProviderSelectionOutcome::Selected(index) => index,
                ProviderSelectionOutcome::Unavailable => {
                    pending_front = Some(task);
                    break;
                }
                ProviderSelectionOutcome::Ineligible(reasons) => {
                    return Err(MultiSourceError::NoCompatibleProviders {
                        chunk_index: task.spec.chunk_index,
                        providers: reasons
                            .into_iter()
                            .map(|(index, reason)| {
                                (provider_states[index].config.id().clone(), reason)
                            })
                            .collect(),
                    });
                }
                ProviderSelectionOutcome::PolicyDenied(indices) => {
                    if in_flight.is_empty() {
                        return Err(MultiSourceError::NoPolicyEligibleProviders {
                            chunk_index: task.spec.chunk_index,
                            providers: indices
                                .into_iter()
                                .map(|index| provider_states[index].config.id().clone())
                                .collect(),
                        });
                    }
                    pending_front = Some(task);
                    break;
                }
            };
            let spec = task.spec;
            let attempt_number = task.attempts + 1;
            let state = &mut provider_states[provider_idx];
            // Retries stay individually schedulable, including on smaller providers. Only
            // contiguous work never dispatched before can join an authenticated CAR request.
            let car_range = (coalesce
                && attempt_number == 1
                && pending.is_empty()
                && spec.chunk_index + 1 == undispatched)
                .then(|| {
                    ranges::select(
                        plan,
                        &chunk_specs,
                        &spec,
                        state,
                        options.max_buffered_bytes - buffered_bytes,
                        now,
                    )
                })
                .flatten();
            let chunk_count = car_range
                .as_ref()
                .map_or(1, |range| range.plan.chunks.len());
            let length = car_range.as_ref().map_or(spec.length as usize, |range| {
                range.plan.content_length as usize
            });
            undispatched += chunk_count - 1;
            state.inflight += 1;
            state.bytes_inflight += length as u64;
            state.rate_window.reserve(length as u64, now);
            buffered_bytes += length;
            peak_buffered_bytes = peak_buffered_bytes.max(buffered_bytes);
            let provider = state.config.clone();
            let fetcher = Arc::clone(&fetcher);
            let sequence = next_sequence;
            next_sequence += 1;
            let request = FetchRequest {
                car_range,
                provider,
                spec: spec.clone(),
                attempt: attempt_number,
            };
            let (answer, cancel) = abortable(async move {
                let start = Instant::now();
                let result = fetcher(request).await;
                (result, start.elapsed())
            });
            running.insert(
                sequence,
                RunningRequest {
                    provider_idx,
                    spec,
                    chunk_count,
                    length,
                    attempt: attempt_number,
                    started: Instant::now(),
                    cancel,
                },
            );
            in_flight.push(async move { (sequence, answer.await) }.boxed());
        }
        let next_wake = pending_front.as_ref().and_then(|task| {
            provider_states
                .iter()
                .filter(|state| {
                    !state.disabled
                        && state.is_available()
                        && provider_can_serve_chunk(&state.config, &task.spec).is_ok()
                })
                .map(|state| state.rate_window.ready_at(u64::from(task.spec.length), now))
                .filter(|ready| *ready > now)
                .min()
        });
        if in_flight.is_empty() && next_wake.is_none() {
            let task = pending_front.as_ref().ok_or_else(|| {
                MultiSourceError::InternalInvariant(
                    "fetch has unfinished chunks without a pending request".into(),
                )
            })?;
            return Err(MultiSourceError::NoHealthyProviders {
                chunk_index: task.spec.chunk_index,
                attempts: task.attempts,
                last_error: chunk_failures
                    .get(&task.spec.chunk_index)
                    .map(|failures| Box::new(failures.last_error.clone())),
            });
        }
        let mut wake = next_wake.unwrap_or(deadline).min(deadline);
        if let Some((due, sequence)) = earliest_takeover(
            &running,
            &provider_states,
            &chunk_failures,
            options.score_policy.as_deref(),
            now,
        ) {
            if due <= now {
                // The cancelled request ends below like any other, and only then frees its slot.
                running[&sequence].cancel.abort();
            } else {
                wake = wake.min(due);
            }
        }
        let ended = tokio::select! {
            result = in_flight.next(), if !in_flight.is_empty() => result,
            _ = runtime::sleep_until(wake) => None,
        };
        let Some((sequence, answer)) = ended else {
            continue;
        };
        let request = running.remove(&sequence).ok_or_else(|| {
            MultiSourceError::InternalInvariant(format!("request {sequence} ended twice"))
        })?;
        let provider_idx = request.provider_idx;
        let chunk_index = request.spec.chunk_index;
        let state = &mut provider_states[provider_idx];
        let provider_id = state.config.id().clone();
        state.inflight -= 1;
        state.bytes_inflight -= request.length as u64;
        let specs = &chunk_specs[chunk_index..chunk_index + request.chunk_count];
        let retry_tail = |pending: &mut VecDeque<ChunkAttempt>, attempts: usize| {
            for spec in specs[1..].iter().rev() {
                pending.push_front(ChunkAttempt {
                    spec: spec.clone(),
                    attempts,
                });
            }
        };
        // A stalled response may have left a later chunk waiting at the front. Ensure
        // retries cannot hide an earlier chunk outside the ordered delivery window.
        let order_retries = |pending: &mut VecDeque<ChunkAttempt>,
                             front: &mut Option<ChunkAttempt>| {
            if consuming && !pending.is_empty() {
                if let Some(first) = front.take() {
                    pending.push_front(first);
                }
                pending
                    .make_contiguous()
                    .sort_unstable_by_key(|task| task.spec.chunk_index);
            }
        };
        // A quota denial and a takeover end a request without a verdict on the chunk: they spend
        // none of its retries. The session deadline bounds how often either can happen.
        let postpone = |state: &mut ProviderState,
                        pending: &mut VecDeque<ChunkAttempt>,
                        front: &mut Option<ChunkAttempt>,
                        pause: Duration| {
            state.rate_window.throttle(pause);
            retry_tail(pending, request.attempt - 1);
            pending.push_front(ChunkAttempt {
                spec: request.spec.clone(),
                attempts: request.attempt - 1,
            });
            if let Some(waiting) = front.take() {
                pending.push_back(waiting);
            }
            order_retries(pending, front);
        };
        let Ok((result, latency)) = answer else {
            buffered_bytes -= request.length;
            postpone(state, &mut pending, &mut pending_front, SLOW_PROVIDER_PAUSE);
            continue;
        };
        match result {
            Ok(response) => match ranges::verify(specs, response, &options) {
                Ok(verified) => {
                    state.pace = Some((latency, request.length as u64));
                    for (spec, bytes) in specs.iter().zip(verified) {
                        state.record_success();
                        let chunk_index = spec.chunk_index;
                        if chunk_receipts[chunk_index].is_some() {
                            return Err(MultiSourceError::InternalInvariant(format!(
                                "chunk {chunk_index} completed twice"
                            )));
                        }
                        chunk_results.insert(chunk_index, bytes);
                        chunk_receipts[chunk_index] = Some(ChunkReceipt {
                            chunk_index,
                            provider: provider_id.clone(),
                            attempts: request.attempt,
                            latency_ms: latency.as_secs_f64() * 1_000.0,
                            bytes: spec.length,
                        });
                        chunk_failures.remove(&chunk_index);
                        completed += 1;
                    }
                    if let Some(sink) = observer.as_mut() {
                        while let Some(bytes) = chunk_results.remove(&next_delivery) {
                            let receipt = chunk_receipts[next_delivery]
                                .as_ref()
                                .expect("completed chunk has a receipt");
                            payload_hasher.update(&bytes);
                            sink.on_chunk(ChunkDelivery {
                                chunk_index: next_delivery,
                                spec: &chunk_specs[next_delivery],
                                provider: &receipt.provider,
                                attempts: receipt.attempts,
                                latency_ms: receipt.latency_ms,
                                bytes: &bytes,
                            })
                            .map_err(|source| {
                                MultiSourceError::ObserverFailed {
                                    chunk_index: next_delivery,
                                    source,
                                }
                            })?;
                            buffered_bytes -= bytes.len();
                            next_delivery += 1;
                            if Instant::now() >= deadline {
                                return Err(MultiSourceError::DeadlineExceeded);
                            }
                        }
                    } else {
                        buffered_bytes -= request.length;
                    }
                }
                Err(reason) => {
                    buffered_bytes -= request.length;
                    retry_tail(&mut pending, request.attempt);
                    let error = AttemptError {
                        provider: provider_id,
                        failure: AttemptFailure::InvalidChunk(reason),
                    };
                    handle_attempt_failure(
                        &mut provider_states,
                        provider_idx,
                        (sequence, next_sequence),
                        specs,
                        request.attempt,
                        error,
                        &options,
                        &mut chunk_failures,
                        &mut pending,
                        &mut pending_front,
                    )?;
                    order_retries(&mut pending, &mut pending_front);
                }
            },
            Err(error) => {
                buffered_bytes -= request.length;
                let (failure, retry_after) = classify_provider_error(&error);
                if let Some(delay) = retry_after {
                    postpone(state, &mut pending, &mut pending_front, delay);
                    continue;
                }
                retry_tail(&mut pending, request.attempt);
                let error = AttemptError {
                    provider: provider_id,
                    failure,
                };
                handle_attempt_failure(
                    &mut provider_states,
                    provider_idx,
                    (sequence, next_sequence),
                    specs,
                    request.attempt,
                    error,
                    &options,
                    &mut chunk_failures,
                    &mut pending,
                    &mut pending_front,
                )?;
                order_retries(&mut pending, &mut pending_front);
            }
        }
    }
    let chunks: Vec<Vec<u8>> = chunk_results.into_values().collect();
    if !consuming {
        for bytes in &chunks {
            payload_hasher.update(bytes);
        }
    }
    if payload_hasher.finalize() != plan.payload_digest {
        // Each chunk already matched its plan digest, so the plan's whole-payload digest
        // contradicts its own chunk inventory: a malformed or substituted plan, not a bug here.
        return Err(MultiSourceError::InvalidPlan(
            CarPlanError::PayloadDigestMismatch,
        ));
    }
    if Instant::now() >= deadline {
        return Err(MultiSourceError::DeadlineExceeded);
    }
    let receipts = chunk_receipts
        .into_iter()
        .map(|receipt| {
            receipt.ok_or_else(|| {
                MultiSourceError::InternalInvariant("missing verified chunk receipt".into())
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(InternalFetchOutcome {
        retained: FetchOutcome {
            chunks,
            chunk_receipts: receipts,
            provider_reports: provider_states
                .into_iter()
                .map(ProviderState::into_report)
                .collect(),
        },
        peak_buffered_bytes,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use futures::future::poll_fn;
    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("test runtime")
            .block_on(future)
    }
    use sorafs_chunker::ChunkProfile;
    use std::{
        error::Error,
        num::{NonZeroU32, NonZeroUsize},
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
    };
    #[derive(Debug, Clone)]
    struct TestError(&'static str);
    #[test]
    fn transport_hint_protocol_kind_prefers_identifier() {
        let hint = TransportHint {
            protocol: "soranet".to_owned(),
            protocol_id: 3,
            priority: 0,
        };
        assert_eq!(hint.protocol_kind(), TransportProtocolKind::SoraNetRelay);
    }
    #[test]
    fn transport_hint_protocol_kind_ignores_display_label() {
        for (label, protocol_id, expected) in [
            ("quic", 0, TransportProtocolKind::Unknown),
            ("torii_http_range", 0, TransportProtocolKind::Unknown),
            ("vendor_reserved", 0, TransportProtocolKind::Unknown),
            ("custom", 42, TransportProtocolKind::Unknown),
            ("soranet", 1, TransportProtocolKind::ToriiHttpRange),
            ("torii", 2, TransportProtocolKind::QuicStream),
            ("quic", 3, TransportProtocolKind::SoraNetRelay),
            ("fixture", 255, TransportProtocolKind::VendorReserved),
        ] {
            let hint = TransportHint {
                protocol: label.to_owned(),
                protocol_id,
                priority: 0,
            };
            assert_eq!(hint.protocol_kind(), expected, "{label}/{protocol_id}");
        }
    }
    impl fmt::Display for TestError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.0)
        }
    }
    impl Error for TestError {}
    fn plan_for_payload(payload: &[u8]) -> CarBuildPlan {
        CarBuildPlan::single_file(payload).expect("plan")
    }
    fn record_max(counter: &AtomicUsize, value: usize) {
        let mut current = counter.load(Ordering::SeqCst);
        while value > current {
            match counter.compare_exchange(current, value, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => break,
                Err(next) => current = next,
            }
        }
    }
    async fn cooperative_yield() {
        let mut yielded = false;
        poll_fn(|cx| {
            if yielded {
                std::task::Poll::Ready(())
            } else {
                yielded = true;
                cx.waker().wake_by_ref();
                std::task::Poll::Pending
            }
        })
        .await;
    }
    #[test]
    fn provider_capacity_respects_stream_budget() {
        let mut metadata = ProviderMetadata::new();
        metadata.stream_budget = Some(StreamBudget {
            max_in_flight: 1,
            max_bytes_per_sec: 1024,
            burst_bytes: Some(1024),
        });
        let provider = FetchProvider::new("throttled")
            .with_max_concurrent_chunks(NonZeroUsize::new(4).unwrap())
            .with_metadata(metadata);
        let state = ProviderState::new(provider);
        assert_eq!(state.capacity(), 1);
    }
    #[test]
    fn orchestrator_errors_when_all_providers_incompatible() {
        let payload: Vec<u8> = (0..=255u8).cycle().take(8 * 1024).collect();
        let plan = plan_for_payload(&payload);
        let chunk_len = plan
            .chunks
            .first()
            .map(|chunk| chunk.length)
            .expect("at least one chunk");
        assert!(chunk_len > 1, "chunk length must exceed 1 byte for test");
        let mut metadata = ProviderMetadata::new();
        metadata.range_capability = Some(RangeCapability {
            max_chunk_span: chunk_len - 1,
            min_granularity: 1,
            supports_sparse_offsets: false,
            requires_alignment: false,
            supports_merkle_proof: false,
        });
        let providers = vec![FetchProvider::new("limited").with_metadata(metadata)];
        let shared_payload = Arc::new(payload.clone());
        let fetcher = move |req: FetchRequest| {
            let payload = Arc::clone(&shared_payload);
            async move {
                let start = req.spec.offset as usize;
                let end = start + req.spec.length as usize;
                let bytes = payload[start..end].to_vec();
                Ok::<ChunkResponse, TestError>(ChunkResponse::new(bytes))
            }
        };
        let result = block_on(fetch_plan_parallel(
            &plan,
            providers,
            fetcher,
            FetchOptions::default(),
        ));
        match result {
            Err(MultiSourceError::NoCompatibleProviders {
                chunk_index,
                providers,
            }) => {
                assert_eq!(chunk_index, 0);
                assert_eq!(providers.len(), 1);
                let (provider_id, reason) = &providers[0];
                assert_eq!(provider_id.as_str(), "limited");
                assert_eq!(
                    *reason,
                    CapabilityMismatch::ChunkTooLarge {
                        chunk_length: chunk_len,
                        max_span: chunk_len - 1
                    }
                );
            }
            other => panic!("expected NoCompatibleProviders error, received {other:?}"),
        }
    }
    #[test]
    fn orchestrator_prefers_compatible_provider_when_mixed() {
        let payload: Vec<u8> = (0..=255u8).cycle().take(32 * 1024).collect();
        let plan = plan_for_payload(&payload);
        let chunk_len = plan
            .chunks
            .first()
            .map(|chunk| chunk.length)
            .expect("plan has chunks");
        assert!(chunk_len > 1, "chunk length must exceed one byte");
        let mut limited_metadata = ProviderMetadata::new();
        limited_metadata.range_capability = Some(RangeCapability {
            max_chunk_span: chunk_len - 1,
            min_granularity: 1,
            supports_sparse_offsets: false,
            requires_alignment: false,
            supports_merkle_proof: false,
        });
        let limited = FetchProvider::new("limited").with_metadata(limited_metadata);
        let mut full_metadata = ProviderMetadata::new();
        full_metadata.range_capability = Some(RangeCapability {
            max_chunk_span: chunk_len * 2,
            min_granularity: 1,
            supports_sparse_offsets: true,
            requires_alignment: false,
            supports_merkle_proof: false,
        });
        let compatible = FetchProvider::new("compatible").with_metadata(full_metadata);
        let providers = vec![limited, compatible];
        let shared_payload = Arc::new(payload.clone());
        let fetcher = move |req: FetchRequest| {
            let payload = Arc::clone(&shared_payload);
            async move {
                let start = req.spec.offset as usize;
                let end = start + req.spec.length as usize;
                let bytes = payload[start..end].to_vec();
                Ok::<ChunkResponse, TestError>(ChunkResponse::new(bytes))
            }
        };
        let outcome = block_on(fetch_plan_parallel(
            &plan,
            providers,
            fetcher,
            FetchOptions::default(),
        ))
        .expect("fetch succeeds with compatible provider");
        let limited_report = outcome
            .provider_reports
            .iter()
            .find(|report| report.provider.id().as_str() == "limited")
            .expect("limited provider report");
        assert_eq!(limited_report.successes, 0);
        assert_eq!(limited_report.failures, 0);
        assert!(!limited_report.disabled);
        let compatible_report = outcome
            .provider_reports
            .iter()
            .find(|report| report.provider.id().as_str() == "compatible")
            .expect("compatible provider report");
        assert_eq!(compatible_report.successes, plan.chunks.len());
        assert!(!compatible_report.disabled);
    }
    #[test]
    fn orchestrator_errors_when_provider_missing_range_capability() {
        let payload: Vec<u8> = (0..=255u8).cycle().take(8 * 1024).collect();
        let plan = plan_for_payload(&payload);
        let mut metadata = ProviderMetadata::new();
        metadata.stream_budget = Some(StreamBudget {
            max_in_flight: 1,
            max_bytes_per_sec: 1_000_000,
            burst_bytes: Some(1_000_000),
        });
        let providers = vec![FetchProvider::new("fallback").with_metadata(metadata)];
        let shared_payload = Arc::new(payload.clone());
        let fetcher = move |req: FetchRequest| {
            let payload = Arc::clone(&shared_payload);
            async move {
                let start = req.spec.offset as usize;
                let end = start + req.spec.length as usize;
                let bytes = payload[start..end].to_vec();
                Ok::<ChunkResponse, TestError>(ChunkResponse::new(bytes))
            }
        };
        match block_on(fetch_plan_parallel(
            &plan,
            providers,
            fetcher,
            FetchOptions::default(),
        )) {
            Err(MultiSourceError::NoCompatibleProviders {
                chunk_index,
                providers,
            }) => {
                assert_eq!(chunk_index, 0);
                assert_eq!(providers.len(), 1);
                let (provider_id, reason) = &providers[0];
                assert_eq!(provider_id.as_str(), "fallback");
                assert_eq!(*reason, CapabilityMismatch::MissingRangeCapability);
            }
            other => panic!("expected NoCompatibleProviders error, received {other:?}"),
        }
    }
    #[test]
    fn orchestrator_falls_back_when_stream_budget_rejects_primary() {
        let payload: Vec<u8> = (0..=255u8).cycle().take(32 * 1024).collect();
        let plan = plan_for_payload(&payload);
        let chunk_len = plan
            .chunks
            .first()
            .map(|chunk| chunk.length)
            .expect("plan has chunks");
        let mut limited_metadata = ProviderMetadata::new();
        limited_metadata.range_capability = Some(RangeCapability {
            max_chunk_span: chunk_len,
            min_granularity: 1,
            supports_sparse_offsets: false,
            requires_alignment: false,
            supports_merkle_proof: false,
        });
        limited_metadata.stream_budget = Some(StreamBudget {
            max_in_flight: 1,
            max_bytes_per_sec: u64::from(chunk_len - 1),
            burst_bytes: Some(u64::from(chunk_len - 1)),
        });
        let mut healthy_metadata = ProviderMetadata::new();
        healthy_metadata.range_capability = Some(RangeCapability {
            max_chunk_span: chunk_len * 2,
            min_granularity: 1,
            supports_sparse_offsets: true,
            requires_alignment: false,
            supports_merkle_proof: false,
        });
        healthy_metadata.stream_budget = Some(StreamBudget {
            max_in_flight: 4,
            max_bytes_per_sec: u64::from(chunk_len) * 8,
            burst_bytes: None,
        });
        let providers = vec![
            FetchProvider::new("limited").with_metadata(limited_metadata),
            FetchProvider::new("healthy")
                .with_max_concurrent_chunks(NonZeroUsize::new(2).unwrap())
                .with_metadata(healthy_metadata),
        ];
        let shared_payload = Arc::new(payload.clone());
        let fetcher = move |req: FetchRequest| {
            let payload = Arc::clone(&shared_payload);
            async move {
                let start = req.spec.offset as usize;
                let end = start + req.spec.length as usize;
                let bytes = payload[start..end].to_vec();
                Ok::<ChunkResponse, TestError>(ChunkResponse::new(bytes))
            }
        };
        let outcome = block_on(fetch_plan_parallel(
            &plan,
            providers,
            fetcher,
            FetchOptions::default(),
        ))
        .expect("fetch succeeds");
        let limited_report = outcome
            .provider_reports
            .iter()
            .find(|report| report.provider.id().as_str() == "limited")
            .expect("limited provider present");
        let healthy_report = outcome
            .provider_reports
            .iter()
            .find(|report| report.provider.id().as_str() == "healthy")
            .expect("healthy provider present");
        assert_eq!(limited_report.successes, 0);
        assert_eq!(limited_report.failures, 0);
        assert!(!limited_report.disabled);
        assert_eq!(healthy_report.successes, plan.chunks.len());
        assert_eq!(healthy_report.failures, 0);
        for receipt in outcome.chunk_receipts {
            assert_eq!(receipt.provider.as_str(), "healthy");
        }
    }
    #[test]
    fn orchestrator_reports_length_alignment_mismatch() {
        let payload: Vec<u8> = (0u8..12u8).collect();
        let plan = plan_for_payload(&payload);
        let chunk_len = plan
            .chunks
            .first()
            .map(|chunk| chunk.length)
            .expect("plan contains at least one chunk");
        assert!(
            chunk_len > 2,
            "chunk length {chunk_len} too small to trigger alignment mismatch"
        );
        let required_alignment = chunk_len.saturating_sub(1).max(2);
        let mut metadata = ProviderMetadata::new();
        metadata.range_capability = Some(RangeCapability {
            max_chunk_span: chunk_len,
            min_granularity: required_alignment,
            supports_sparse_offsets: false,
            requires_alignment: true,
            supports_merkle_proof: false,
        });
        let providers = vec![FetchProvider::new("aligned").with_metadata(metadata)];
        let shared_payload = Arc::new(payload.clone());
        let fetcher = move |req: FetchRequest| {
            let payload = Arc::clone(&shared_payload);
            async move {
                let start = req.spec.offset as usize;
                let end = start + req.spec.length as usize;
                Ok::<ChunkResponse, TestError>(ChunkResponse::new(payload[start..end].to_vec()))
            }
        };
        let result = block_on(fetch_plan_parallel(
            &plan,
            providers,
            fetcher,
            FetchOptions::default(),
        ));
        match result {
            Err(MultiSourceError::NoCompatibleProviders {
                chunk_index,
                providers,
            }) => {
                assert_eq!(chunk_index, 0);
                assert_eq!(providers.len(), 1);
                let (provider_id, reason) = &providers[0];
                assert_eq!(provider_id.as_str(), "aligned");
                match reason {
                    CapabilityMismatch::LengthMisaligned {
                        length,
                        required_alignment: alignment,
                    } => {
                        assert_eq!(*length, chunk_len);
                        assert_eq!(*alignment, required_alignment);
                    }
                    other => panic!("unexpected mismatch reason: {other:?}"),
                }
            }
            other => panic!("expected NoCompatibleProviders error, received {other:?}"),
        }
    }
    #[test]
    fn provider_reports_offset_alignment_mismatch() {
        let chunk_offset = 6u64;
        let chunk_length = 8u32;
        let spec = ChunkFetchSpec {
            chunk_index: 0,
            offset: chunk_offset,
            length: chunk_length,
            digest: [0xAA; 32],
        };
        let mut metadata = ProviderMetadata::new();
        metadata.range_capability = Some(RangeCapability {
            max_chunk_span: chunk_length,
            min_granularity: 4,
            supports_sparse_offsets: false,
            requires_alignment: true,
            supports_merkle_proof: false,
        });
        let provider = FetchProvider::new("offset").with_metadata(metadata);
        match provider_can_serve_chunk(&provider, &spec) {
            Err(CapabilityMismatch::OffsetMisaligned {
                offset,
                required_alignment,
            }) => {
                assert_eq!(offset, chunk_offset);
                assert_eq!(required_alignment, 4);
            }
            other => panic!("expected offset-alignment mismatch, received {other:?}"),
        }
    }
    #[test]
    fn stream_budget_max_in_flight_limits_parallelism() {
        let payload: Vec<u8> = (0..0x100000u32).map(|value| (value % 251) as u8).collect();
        let plan = plan_for_payload(&payload);
        assert!(
            plan.chunks.len() > 1,
            "plan must contain multiple chunks to test concurrency"
        );
        let max_chunk_len = plan
            .chunks
            .iter()
            .map(|chunk| chunk.length)
            .max()
            .expect("at least one chunk present");
        let mut metadata = ProviderMetadata::new();
        metadata.range_capability = Some(RangeCapability {
            max_chunk_span: max_chunk_len,
            min_granularity: 1,
            supports_sparse_offsets: false,
            requires_alignment: false,
            supports_merkle_proof: false,
        });
        metadata.stream_budget = Some(StreamBudget {
            max_in_flight: 1,
            max_bytes_per_sec: 512 * 1024,
            burst_bytes: Some(512 * 1024),
        });
        let provider = FetchProvider::new("throttled")
            .with_max_concurrent_chunks(NonZeroUsize::new(4).unwrap())
            .with_metadata(metadata);
        let shared_payload = Arc::new(payload.clone());
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let shared_payload_for_fetcher = Arc::clone(&shared_payload);
        let active_for_fetcher = Arc::clone(&active);
        let peak_for_fetcher = Arc::clone(&peak);
        let fetcher = move |req: FetchRequest| {
            let payload = Arc::clone(&shared_payload_for_fetcher);
            let active = Arc::clone(&active_for_fetcher);
            let peak = Arc::clone(&peak_for_fetcher);
            async move {
                let start = req.spec.offset as usize;
                let length = req.spec.length as usize;
                let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                record_max(&peak, current);
                assert!(
                    current <= 1,
                    "expected at most one in-flight chunk, saw {current}"
                );
                cooperative_yield().await;
                let end = start + length;
                let bytes = payload[start..end].to_vec();
                active.fetch_sub(1, Ordering::SeqCst);
                Ok::<ChunkResponse, TestError>(ChunkResponse::new(bytes))
            }
        };
        let outcome = block_on(fetch_plan_parallel(
            &plan,
            vec![provider],
            fetcher,
            FetchOptions::default(),
        ))
        .expect("fetch succeeds");
        assert_eq!(outcome.chunks.len(), plan.chunks.len());
        assert!(
            peak.load(Ordering::SeqCst) <= 1,
            "observed more than one in-flight chunk"
        );
    }
    #[test]
    fn weighted_scheduler_respects_provider_weights() {
        let chunk_count = 8;
        let chunk_len = 1024;
        let mut payload = Vec::with_capacity(chunk_count * chunk_len);
        for idx in 0..chunk_count * chunk_len {
            payload.push((idx % 251) as u8);
        }
        let profile = ChunkProfile {
            min_size: chunk_len,
            target_size: chunk_len,
            max_size: chunk_len,
            break_mask: 1,
        };
        let plan =
            CarBuildPlan::single_file_with_profile(&payload, profile).expect("weighted plan");
        assert_eq!(plan.chunks.len(), chunk_count);
        let providers = vec![
            FetchProvider::new("heavy")
                .with_max_concurrent_chunks(NonZeroUsize::new(2).unwrap())
                .with_weight(NonZeroU32::new(3).unwrap()),
            FetchProvider::new("light")
                .with_max_concurrent_chunks(NonZeroUsize::new(2).unwrap())
                .with_weight(NonZeroU32::new(1).unwrap()),
        ];
        let shared_payload = Arc::new(payload.clone());
        let outcome = block_on(fetch_plan_parallel(
            &plan,
            providers,
            move |request: FetchRequest| {
                let payload = Arc::clone(&shared_payload);
                async move {
                    let start = request.spec.offset as usize;
                    let end = start + request.spec.length as usize;
                    Ok::<ChunkResponse, TestError>(ChunkResponse::new(payload[start..end].to_vec()))
                }
            },
            FetchOptions::default(),
        ))
        .expect("fetch succeeds");
        let heavy = outcome
            .provider_reports
            .iter()
            .find(|report| report.provider.id().as_str() == "heavy")
            .expect("heavy provider present");
        let light = outcome
            .provider_reports
            .iter()
            .find(|report| report.provider.id().as_str() == "light")
            .expect("light provider present");
        assert_eq!(heavy.successes + light.successes, chunk_count);
        assert!(
            heavy.successes >= light.successes,
            "heavy {} <= light {}",
            heavy.successes,
            light.successes
        );
        assert!(heavy.successes >= 4, "heavy successes {}", heavy.successes);
        assert!(light.successes >= 1, "light successes {}", light.successes);
    }
    #[test]
    fn multi_provider_fetch_succeeds() {
        let payload: Vec<u8> = (0..=255u8).cycle().take(32 * 1024).collect();
        let plan = plan_for_payload(&payload);
        let providers = vec![
            FetchProvider::new("alpha").with_max_concurrent_chunks(NonZeroUsize::new(2).unwrap()),
            FetchProvider::new("beta").with_max_concurrent_chunks(NonZeroUsize::new(2).unwrap()),
        ];
        let shared_payload = Arc::new(payload.clone());
        let fetcher = move |req: FetchRequest| {
            let payload = Arc::clone(&shared_payload);
            async move {
                let start = req.spec.offset as usize;
                let end = start + req.spec.length as usize;
                let bytes = payload[start..end].to_vec();
                Ok::<ChunkResponse, TestError>(ChunkResponse::new(bytes))
            }
        };
        let outcome = block_on(fetch_plan_parallel(
            &plan,
            providers,
            fetcher,
            FetchOptions::default(),
        ))
        .expect("fetch succeeds");
        assert_eq!(outcome.chunks.len(), plan.chunks.len());
        let mut assembled = Vec::new();
        for chunk in &outcome.chunks {
            assembled.extend_from_slice(chunk);
        }
        assert_eq!(assembled, payload);
        let total_successes: usize = outcome
            .provider_reports
            .iter()
            .map(|report| report.successes)
            .sum();
        assert_eq!(total_successes, plan.chunks.len());
        assert_eq!(outcome.chunk_receipts.len(), plan.chunks.len());
    }
    struct DenyAlphaPolicy;
    impl ScorePolicy for DenyAlphaPolicy {
        fn score(&self, ctx: ProviderScoreContext<'_>) -> ProviderScoreDecision {
            if ctx.provider.id().as_str() == "alpha" {
                ProviderScoreDecision {
                    priority_delta: 0,
                    allow: false,
                }
            } else {
                ProviderScoreDecision::allow()
            }
        }
    }
    struct DenyAllPolicy;
    impl ScorePolicy for DenyAllPolicy {
        fn score(&self, _ctx: ProviderScoreContext<'_>) -> ProviderScoreDecision {
            ProviderScoreDecision {
                priority_delta: 0,
                allow: false,
            }
        }
    }
    #[test]
    fn score_policy_can_filter_providers() {
        let payload: Vec<u8> = (0..=255u8).cycle().take(16 * 1024).collect();
        let plan = plan_for_payload(&payload);
        let providers = vec![FetchProvider::new("alpha"), FetchProvider::new("beta")];
        let shared_payload = Arc::new(payload.clone());
        let fetcher = move |req: FetchRequest| {
            let payload = Arc::clone(&shared_payload);
            async move {
                let start = req.spec.offset as usize;
                let end = start + req.spec.length as usize;
                Ok::<ChunkResponse, TestError>(ChunkResponse::new(payload[start..end].to_vec()))
            }
        };
        let options = FetchOptions {
            score_policy: Some(Arc::new(DenyAlphaPolicy)),
            ..FetchOptions::default()
        };
        let outcome = block_on(fetch_plan_parallel(&plan, providers, fetcher, options))
            .expect("fetch succeeds with filtered providers");
        let beta_report = outcome
            .provider_reports
            .iter()
            .find(|report| report.provider.id().as_str() == "beta")
            .expect("beta provider present");
        assert_eq!(beta_report.successes, plan.chunks.len());
        let alpha_report = outcome
            .provider_reports
            .iter()
            .find(|report| report.provider.id().as_str() == "alpha")
            .expect("alpha provider present");
        assert_eq!(alpha_report.successes, 0);
        assert_eq!(alpha_report.failures, 0);
        assert!(!alpha_report.disabled, "policy should skip before failure");
    }
    #[test]
    fn substituted_payload_digest_is_an_invalid_plan_after_every_chunk_verifies() {
        let payload: Vec<u8> = (0..=255u8).cycle().take(16 * 1024).collect();
        let mut plan = plan_for_payload(&payload);
        plan.payload_digest = blake3::hash(b"substituted whole-payload digest");
        let shared_payload = Arc::new(payload);
        let fetcher = move |req: FetchRequest| {
            let payload = Arc::clone(&shared_payload);
            async move {
                let start = req.spec.offset as usize;
                let end = start + req.spec.length as usize;
                Ok::<ChunkResponse, TestError>(ChunkResponse::new(payload[start..end].to_vec()))
            }
        };

        let error = block_on(fetch_plan_parallel(
            &plan,
            vec![FetchProvider::new("alpha")],
            fetcher,
            FetchOptions::default(),
        ))
        .expect_err("a plan whose whole-payload digest contradicts its chunks must fail");

        assert!(
            matches!(
                error,
                MultiSourceError::InvalidPlan(CarPlanError::PayloadDigestMismatch)
            ),
            "{error}"
        );
    }
    #[test]
    fn score_policy_rejecting_every_provider_returns_without_fetching() {
        let payload = b"policy-denied payload";
        let plan = plan_for_payload(payload);
        let providers = vec![FetchProvider::new("alpha"), FetchProvider::new("beta")];
        let fetch_calls = Arc::new(AtomicUsize::new(0));
        let fetch_calls_for_fetcher = Arc::clone(&fetch_calls);
        let fetcher = move |_req: FetchRequest| {
            let fetch_calls = Arc::clone(&fetch_calls_for_fetcher);
            async move {
                fetch_calls.fetch_add(1, Ordering::SeqCst);
                Ok::<ChunkResponse, TestError>(ChunkResponse::new(Vec::new()))
            }
        };
        let options = FetchOptions {
            score_policy: Some(Arc::new(DenyAllPolicy)),
            ..FetchOptions::default()
        };

        let error = block_on(fetch_plan_parallel(&plan, providers, fetcher, options))
            .expect_err("an all-deny score policy must fail without stalling");

        match error {
            MultiSourceError::NoPolicyEligibleProviders {
                chunk_index,
                providers,
            } => {
                assert_eq!(chunk_index, 0);
                assert_eq!(
                    providers.iter().map(ProviderId::as_str).collect::<Vec<_>>(),
                    ["alpha", "beta"]
                );
            }
            other => panic!("expected policy-eligibility error, received {other:?}"),
        }
        assert_eq!(fetch_calls.load(Ordering::SeqCst), 0);
    }
    #[test]
    fn orchestrator_failover_to_backup_provider() {
        let payload: Vec<u8> = (0..=255u8).cycle().take(16 * 1024).collect();
        let plan = plan_for_payload(&payload);
        let providers = vec![
            FetchProvider::new("primary").with_max_concurrent_chunks(NonZeroUsize::new(2).unwrap()),
            FetchProvider::new("backup").with_max_concurrent_chunks(NonZeroUsize::new(2).unwrap()),
        ];
        let shared_payload = Arc::new(payload.clone());
        let fetcher = move |req: FetchRequest| {
            let payload = Arc::clone(&shared_payload);
            async move {
                if req.provider.id().as_str() == "primary" {
                    Err::<ChunkResponse, TestError>(TestError("primary offline"))
                } else {
                    let start = req.spec.offset as usize;
                    let end = start + req.spec.length as usize;
                    let bytes = payload[start..end].to_vec();
                    Ok::<ChunkResponse, TestError>(ChunkResponse::new(bytes))
                }
            }
        };
        let outcome = block_on(fetch_plan_parallel(
            &plan,
            providers,
            fetcher,
            FetchOptions::default(),
        ))
        .expect("backup provider should complete fetch");
        let backup_report = outcome
            .provider_reports
            .iter()
            .find(|report| report.provider.id().as_str() == "backup")
            .expect("backup present");
        assert_eq!(backup_report.successes, plan.chunks.len());
        let primary_report = outcome
            .provider_reports
            .iter()
            .find(|report| report.provider.id().as_str() == "primary")
            .expect("primary present");
        assert!(primary_report.failures > 0);
    }
    /// Fetch with `providers`, where the listed ones fail every chunk in `missing`.
    fn fetch_with_missing_chunks(
        providers: Vec<FetchProvider>,
        failing: &'static [&'static str],
        missing: &'static [usize],
        options: FetchOptions,
    ) -> (Result<FetchOutcome, MultiSourceError>, Vec<(String, usize)>) {
        let payload: Vec<u8> = (0..=255u8).cycle().take(2 * 1024 * 1024).collect();
        let plan = plan_for_payload(&payload);
        assert!(plan.chunks.len() >= 3, "the fixture needs several chunks");
        let calls = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&calls);
        let result = block_on(fetch_plan_parallel(
            &plan,
            providers,
            move |request: FetchRequest| {
                let provider = request.provider.id().as_str().to_owned();
                let index = request.spec.chunk_index;
                let start = request.spec.offset as usize;
                let bytes = payload[start..start + request.spec.length as usize].to_vec();
                let fails = failing.contains(&provider.as_str()) && missing.contains(&index);
                observed.lock().unwrap().push((provider, index));
                async move {
                    if fails {
                        Err(TestError("chunk missing"))
                    } else {
                        Ok(ChunkResponse::new(bytes))
                    }
                }
            },
            options,
        ));
        let calls = calls.lock().unwrap().clone();
        (result, calls)
    }
    #[test]
    fn a_chunk_reaches_the_provider_that_has_it_before_its_retries_run_out() {
        let weighted =
            |name, weight| FetchProvider::new(name).with_weight(NonZeroU32::new(weight).unwrap());
        // The preferred provider misses one chunk and has the others. It may be asked again
        // while the light one is busy, but not beyond the limit, and it stays in rotation.
        let (result, calls) = fetch_with_missing_chunks(
            vec![weighted("heavy", 6), weighted("light", 1)],
            &["heavy"],
            &[1],
            FetchOptions::default(),
        );
        let outcome = result.expect("the light provider has the chunk");
        assert_eq!(outcome.chunk_receipts[1].provider.as_str(), "light");
        assert!(!outcome.provider_reports[0].disabled);
        let asked = |name: &str| {
            calls
                .iter()
                .filter(|(provider, index)| provider == name && *index == 1)
                .count()
        };
        assert!((1..=3).contains(&asked("heavy")), "{calls:?}");
        assert_eq!(asked("light"), 1);
        assert_eq!(outcome.chunk_receipts[1].attempts, asked("heavy") + 1);
    }
    #[test]
    fn the_retry_limit_never_hides_an_untried_provider() {
        let (result, _) = fetch_with_missing_chunks(
            ["a", "b", "c", "d", "last"].map(FetchProvider::new).into(),
            &["a", "b", "c", "d"],
            &[0],
            FetchOptions {
                per_chunk_retry_limit: Some(2),
                ..FetchOptions::default()
            },
        );
        let outcome = result.expect("the fifth provider has the chunk");
        assert_eq!(outcome.chunk_receipts[0].provider.as_str(), "last");
        // Two attempts within the limit, then one for each provider that was not asked yet.
        assert!(outcome.chunk_receipts[0].attempts <= 2 + 4);
    }
    #[test]
    fn a_chunk_no_provider_has_fails_after_each_was_asked() {
        let (result, calls) = fetch_with_missing_chunks(
            ["a", "b", "c"].map(FetchProvider::new).into(),
            &["a", "b", "c"],
            &[0],
            FetchOptions {
                per_chunk_retry_limit: Some(1),
                provider_failure_threshold: 0,
                ..FetchOptions::default()
            },
        );
        let Err(MultiSourceError::ExhaustedRetries {
            chunk_index: 0,
            attempts: 3,
            ..
        }) = result
        else {
            panic!("unexpected result {result:?}")
        };
        let mut asked = calls
            .iter()
            .filter(|(_, index)| *index == 0)
            .map(|(provider, _)| provider.as_str())
            .collect::<Vec<_>>();
        asked.sort_unstable();
        assert_eq!(asked, ["a", "b", "c"]);
    }
    #[test]
    fn a_provider_the_policy_refuses_does_not_extend_the_retries() {
        let (result, calls) = fetch_with_missing_chunks(
            vec![FetchProvider::new("alpha"), FetchProvider::new("beta")],
            &["beta"],
            &[0],
            FetchOptions {
                per_chunk_retry_limit: Some(2),
                provider_failure_threshold: 0,
                score_policy: Some(Arc::new(DenyAlphaPolicy)),
                // Without the rule, the request would repeat until this deadline.
                session_timeout: Duration::from_secs(5),
                ..FetchOptions::default()
            },
        );
        assert!(
            matches!(
                result,
                Err(MultiSourceError::ExhaustedRetries { attempts: 2, .. })
            ),
            "{result:?}"
        );
        assert!(calls.iter().all(|(provider, _)| provider == "beta"));
    }
    #[test]
    fn digest_mismatch_triggers_error_after_retries() {
        let payload: Vec<u8> = (0..=255u8).cycle().take(8 * 1024).collect();
        let plan = plan_for_payload(&payload);
        let providers = vec![
            FetchProvider::new("alpha").with_max_concurrent_chunks(NonZeroUsize::new(1).unwrap()),
            FetchProvider::new("beta").with_max_concurrent_chunks(NonZeroUsize::new(1).unwrap()),
        ];
        let shared_payload = Arc::new(payload);
        let fetcher = move |req: FetchRequest| {
            let payload = Arc::clone(&shared_payload);
            async move {
                let start = req.spec.offset as usize;
                let end = start + req.spec.length as usize;
                let mut bytes = payload[start..end].to_vec();
                if let Some(first) = bytes.first_mut() {
                    *first = first.wrapping_add(1);
                }
                Ok::<ChunkResponse, TestError>(ChunkResponse::new(bytes))
            }
        };
        let options = FetchOptions {
            per_chunk_retry_limit: Some(2),
            provider_failure_threshold: 0,
            ..FetchOptions::default()
        };
        let result =
            block_on(fetch_plan_parallel(&plan, providers, fetcher, options)).expect_err("fails");
        match result {
            MultiSourceError::ExhaustedRetries { last_error, .. } => match last_error.failure {
                AttemptFailure::InvalidChunk(ChunkVerificationError::DigestMismatch { .. }) => {}
                other => panic!("unexpected failure mode: {other:?}"),
            },
            other => panic!("unexpected error variant: {other:?}"),
        }
    }
    #[test]
    fn streaming_observer_receives_chunks_in_order() {
        let payload = vec![0x5a; 8192];
        let plan = plan_for_payload(&payload);
        let shared_payload = Arc::new(payload.clone());
        let deliveries = Arc::new(Mutex::new(Vec::new()));
        let deliveries_for_observer = Arc::clone(&deliveries);
        let outcome = block_on(fetch_plan_parallel_with_observer(
            &plan,
            vec![FetchProvider::new("alpha")],
            {
                let payload = Arc::clone(&shared_payload);
                move |request: FetchRequest| {
                    let payload = Arc::clone(&payload);
                    async move {
                        let start = request.spec.offset as usize;
                        let end = start + request.spec.length as usize;
                        Ok::<ChunkResponse, TestError>(ChunkResponse::new(
                            payload[start..end].to_vec(),
                        ))
                    }
                }
            },
            FetchOptions::default(),
            move |delivery: ChunkDelivery<'_>| {
                deliveries_for_observer
                    .lock()
                    .expect("lock deliveries")
                    .push(delivery.chunk_index);
                Ok(())
            },
        ))
        .expect("fetch succeeds");
        let expected: Vec<usize> = (0..outcome.chunk_receipts.len()).collect();
        let observed = deliveries.lock().expect("lock deliveries").clone();
        assert_eq!(observed, expected);
    }
    #[test]
    fn streaming_observer_failure_propagates() {
        let payload = vec![0x1f; 2 * 256 * 1024];
        let plan = plan_for_payload(&payload);
        assert!(plan.chunks.len() > 1, "expected multiple chunks");
        let shared_payload = Arc::new(payload.clone());
        let error = block_on(fetch_plan_parallel_with_observer(
            &plan,
            vec![FetchProvider::new("alpha")],
            {
                let payload = Arc::clone(&shared_payload);
                move |request: FetchRequest| {
                    let payload = Arc::clone(&payload);
                    async move {
                        let start = request.spec.offset as usize;
                        let end = start + request.spec.length as usize;
                        Ok::<ChunkResponse, TestError>(ChunkResponse::new(
                            payload[start..end].to_vec(),
                        ))
                    }
                }
            },
            FetchOptions::default(),
            |delivery: ChunkDelivery<'_>| {
                if delivery.chunk_index == 1 {
                    return Err(ObserverError::new("observer failure"));
                }
                Ok(())
            },
        ))
        .expect_err("observer error should propagate");
        match error {
            MultiSourceError::ObserverFailed {
                chunk_index,
                source,
            } => {
                assert_eq!(chunk_index, 1);
                assert_eq!(source.to_string(), "observer failure");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
    include!("multi_fetch/resource_tests.rs");
}
