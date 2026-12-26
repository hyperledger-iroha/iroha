//! DoS and abuse mitigation utilities for the relay handshake path.
use crate::{
    capability, client_network,
    config::{
        ConfigError, EmergencyThrottleConfig, PowConfig, QuotaConfig,
        RELAY_CONFIG_JSON_MAX_SEQUENCE_ELEMENTS_V1, RelayMode, SlowlorisConfig, TokenPolicySource,
        read_bounded_direct_regular_file,
    },
    metrics::Metrics,
    token_tool::{RevocationFile, TokenToolError},
};
use blake3::Hasher;
use hex;
use iroha_crypto::soranet::{
    puzzle,
    token::{AdmissionToken, AdmissionTokenVerifier, VerifyError as TokenVerifyError},
};
use norito::{DecodeLimits, derive::JsonDeserialize, json};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    hash::Hash,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock, TryLockError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
use thiserror::Error;
use tracing::warn;
// First-release bounds for the operator-reloadable emergency descriptor set.
// The entry ceiling is shared with the inline relay-config list. A fully
// escaped 64-byte descriptor string can occupy 386 source bytes, so 4 MiB
// admits all 8,192 descriptors while keeping both lexical and owned decode
// allocation finite before the retained HashSet is built.
const EMERGENCY_THROTTLE_MAX_DESCRIPTORS_V1: usize = RELAY_CONFIG_JSON_MAX_SEQUENCE_ELEMENTS_V1;
const EMERGENCY_THROTTLE_DESCRIPTOR_HEX_BYTES: usize = 64;
const EMERGENCY_THROTTLE_MAX_ENCODED_STRING_BYTES_V1: usize =
    EMERGENCY_THROTTLE_DESCRIPTOR_HEX_BYTES * 6 + 2;
const EMERGENCY_THROTTLE_MAX_TOTAL_STRING_BYTES_V1: usize =
    EMERGENCY_THROTTLE_MAX_DESCRIPTORS_V1 * EMERGENCY_THROTTLE_DESCRIPTOR_HEX_BYTES + 128;
const EMERGENCY_THROTTLE_DOCUMENT_MAX_BYTES_V1: usize = 4 * 1024 * 1024;
const EMERGENCY_THROTTLE_MAX_TOTAL_ELEMENTS_V1: usize = EMERGENCY_THROTTLE_MAX_DESCRIPTORS_V1 + 2;
const EMERGENCY_THROTTLE_MAX_DEPTH_V1: usize = 4;
const EMERGENCY_THROTTLE_MAX_ALLOCATED_BYTES_V1: usize = 2 * 1024 * 1024;
const EMERGENCY_THROTTLE_DECODE_LIMITS_V1: DecodeLimits = DecodeLimits::new(
    EMERGENCY_THROTTLE_MAX_DESCRIPTORS_V1,
    EMERGENCY_THROTTLE_DESCRIPTOR_HEX_BYTES,
    EMERGENCY_THROTTLE_MAX_TOTAL_ELEMENTS_V1,
    EMERGENCY_THROTTLE_MAX_ALLOCATED_BYTES_V1,
    EMERGENCY_THROTTLE_MAX_DEPTH_V1,
);
const fn emergency_throttle_preflight_limits_v1() -> json::JsonPreflightLimits {
    json::JsonPreflightLimits::new(
        EMERGENCY_THROTTLE_DOCUMENT_MAX_BYTES_V1,
        EMERGENCY_THROTTLE_MAX_TOTAL_ELEMENTS_V1 + 1,
        EMERGENCY_THROTTLE_MAX_ENCODED_STRING_BYTES_V1,
        EMERGENCY_THROTTLE_DESCRIPTOR_HEX_BYTES,
        EMERGENCY_THROTTLE_MAX_TOTAL_STRING_BYTES_V1,
        EMERGENCY_THROTTLE_MAX_DESCRIPTORS_V1,
        EMERGENCY_THROTTLE_MAX_DESCRIPTORS_V1,
        2,
        EMERGENCY_THROTTLE_MAX_TOTAL_ELEMENTS_V1,
        EMERGENCY_THROTTLE_MAX_DEPTH_V1,
    )
}
/// Aggregated controls applied to inbound handshakes.
pub struct DoSControls {
    remote_limiter: Mutex<RateLimiter<IpAddr>>,
    slowloris: SlowlorisDetector,
    puzzle: PuzzlePolicy,
    signed_ticket_public_key: Option<Arc<Vec<u8>>>,
    token: Option<TokenPolicy>,
    metrics: Arc<Metrics>,
    remote_limits: QuotaLimits,
    emergency: Option<EmergencyThrottle>,
}
impl DoSControls {
    /// Create a new controller from the relay PoW configuration.
    pub fn new(
        config: &PowConfig,
        token: Option<TokenPolicySource>,
        metrics: Arc<Metrics>,
        mode: RelayMode,
    ) -> Result<Self, ConfigError> {
        let puzzle = config.puzzle_parameters()?;
        let quotas_cfg = config.quotas_for_mode(mode);
        quotas_cfg.validate()?;
        let mut slowloris_cfg = config.slowloris.clone();
        slowloris_cfg.apply_defaults();
        let remote_params = RateLimitParams::from_remote(&quotas_cfg);
        let remote_limits = QuotaLimits::from(&remote_params);
        let remote_limiter = Mutex::new(RateLimiter::new(remote_params));
        metrics.set_pow_difficulty(puzzle.difficulty());
        metrics.set_active_remote_cooldowns(0);
        let puzzle_policy = PuzzlePolicy::new(puzzle);
        let signed_ticket_public_key = config.signed_ticket_public_key()?.map(Arc::new);
        let emergency = config
            .emergency_throttle()
            .map(|cfg| EmergencyThrottle::new(cfg.clone()))
            .transpose()?;
        Ok(Self {
            remote_limiter,
            slowloris: SlowlorisDetector::new(slowloris_cfg, remote_limits.max_entries()),
            puzzle: puzzle_policy,
            signed_ticket_public_key,
            token: token.map(TokenPolicy::from_source),
            metrics,
            remote_limits,
            emergency,
        })
    }
    /// Returns the static configured first-release puzzle parameters.
    pub fn current_puzzle_parameters(&self) -> puzzle::Parameters {
        self.puzzle.parameters()
    }
    /// Return the authenticated signed-puzzle verifier key, when configured.
    pub fn signed_ticket_public_key(&self) -> Option<Arc<Vec<u8>>> {
        self.signed_ticket_public_key.as_ref().map(Arc::clone)
    }
    /// Returns the configured admission token policy, if any.
    #[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
    pub(crate) fn has_token_policy(&self) -> bool {
        self.token.is_some()
    }
    /// Verify an admission token against the configured policy.
    pub fn verify_token(
        &self,
        token: &AdmissionToken,
        relay_id: &[u8; 32],
        transcript_hash: &[u8; 32],
        now: SystemTime,
    ) -> Result<(), TokenPolicyError> {
        let policy = self.token.as_ref().ok_or(TokenPolicyError::Unavailable)?;
        let issuer_hex = policy.issuer_hex().to_owned();
        let relay_hex = hex::encode(relay_id);
        let result = policy.verify(token, relay_id, transcript_hash, now);
        match &result {
            Ok(_) => self
                .metrics
                .record_token_outcome(&issuer_hex, &relay_hex, "accepted"),
            Err(err) => {
                self.metrics
                    .record_token_outcome(&issuer_hex, &relay_hex, token_outcome_label(err))
            }
        }
        result
    }
    /// Returns the active remote quota limits.
    pub fn remote_quota_limits(&self) -> QuotaLimits {
        self.remote_limits
    }
    /// Registers a pending handshake attempt, enforcing quota limits.
    pub fn begin(
        &self,
        remote: SocketAddr,
        descriptor_commit: Option<&[u8]>,
    ) -> Result<AttemptContext, Throttle> {
        self.begin_at(remote, descriptor_commit, Instant::now())
    }
    /// Same as [`Self::begin`] but allows tests to supply a deterministic timestamp.
    pub fn begin_at(
        &self,
        remote: SocketAddr,
        descriptor_commit: Option<&[u8]>,
        now: Instant,
    ) -> Result<AttemptContext, Throttle> {
        let ip = client_network(remote.ip());
        if let Some(cooldown) = self.slowloris.unavailable_cooldown() {
            return Err(Throttle {
                cooldown,
                reason: ThrottleReason::RemoteQuota,
            });
        }
        if let Some(emergency) = &self.emergency {
            if let Some(duration) = emergency.unavailable_cooldown() {
                self.metrics.record_emergency_throttle();
                return Err(Throttle {
                    cooldown: duration,
                    reason: ThrottleReason::Emergency,
                });
            }
            if let Some(commit_bytes) = descriptor_commit
                && let Some(duration) = emergency.should_throttle(commit_bytes, now)
            {
                self.metrics.record_emergency_throttle();
                return Err(Throttle {
                    cooldown: duration,
                    reason: ThrottleReason::Emergency,
                });
            }
        }
        if let Err(cooldown) = self.check_remote_limit(ip, now) {
            return Err(Throttle {
                cooldown,
                reason: ThrottleReason::RemoteQuota,
            });
        }
        Ok(AttemptContext {
            remote: ip,
            started_at: now,
            relay_work_micros: AtomicU64::new(0),
        })
    }
    /// Records a successful handshake outcome.
    pub fn record_success(&self, attempt: &AttemptContext, elapsed: Duration) {
        self.record_success_at(attempt, elapsed, Instant::now());
    }
    /// Same as [`Self::record_success`] but accepts an explicit timestamp.
    pub fn record_success_at(&self, attempt: &AttemptContext, elapsed: Duration, now: Instant) {
        self.observe_slowloris_success_at(attempt.remote, attempt.client_share(elapsed), now);
    }
    /// Records a PoW verification failure.
    pub fn record_pow_failure(&self, attempt: &AttemptContext, elapsed: Duration) {
        self.record_pow_failure_at(attempt, elapsed, Instant::now());
    }
    /// Same as [`Self::record_pow_failure`] but accepts an explicit timestamp.
    pub fn record_pow_failure_at(&self, attempt: &AttemptContext, elapsed: Duration, now: Instant) {
        self.record_failure_at(attempt, elapsed, now);
    }
    /// Records a timeout while reading the handshake.
    pub fn record_timeout(&self, attempt: &AttemptContext, elapsed: Duration) {
        self.record_timeout_at(attempt, elapsed, Instant::now());
    }
    /// Same as [`Self::record_timeout`] but accepts an explicit timestamp.
    pub fn record_timeout_at(&self, attempt: &AttemptContext, elapsed: Duration, now: Instant) {
        let client = attempt.client_share(elapsed);
        if !self.is_slow(client) && client < attempt.relay_work_time() {
            // This relay used up the deadline, not the client.
            return;
        }
        if let Some(penalty) = self
            .slowloris
            .observe(attempt.remote, SlowlorisEvent::Timeout, now)
        {
            self.impose_remote_cooldown(attempt.remote, now, penalty);
        }
    }
    fn is_slow(&self, client: Duration) -> bool {
        client >= Duration::from_millis(self.slowloris.cfg.max_handshake_millis)
    }
    /// Records a non-PoW failure outcome.
    pub fn record_failure(&self, attempt: &AttemptContext, elapsed: Duration) {
        self.record_failure_at(attempt, elapsed, Instant::now());
    }
    /// Same as [`Self::record_failure`] but accepts an explicit timestamp.
    pub fn record_failure_at(&self, attempt: &AttemptContext, elapsed: Duration, now: Instant) {
        // Fast invalid credentials neither earn credit nor count as a slow
        // observation. Only an admitted fast handshake can reduce a score.
        if self.is_slow(attempt.client_share(elapsed)) {
            self.record_timeout_at(attempt, elapsed, now);
        }
    }
    fn observe_slowloris_success_at(&self, ip: IpAddr, elapsed: Duration, now: Instant) {
        if let Some(penalty) = self
            .slowloris
            .observe(ip, SlowlorisEvent::Success(elapsed), now)
        {
            self.impose_remote_cooldown(ip, now, penalty);
        }
    }
    fn impose_remote_cooldown(&self, ip: IpAddr, now: Instant, cooldown: Duration) {
        if cooldown.is_zero() {
            return;
        }
        match self.remote_limiter.lock() {
            Ok(mut limiter) => {
                limiter.impose_cooldown(ip, now, cooldown);
                let count = limiter.cooldown_count();
                self.metrics.set_active_remote_cooldowns(count);
            }
            Err(error) => {
                // Future admission checks reject while this mutex is poisoned;
                // make the failed state update observable instead of silently
                // pretending that the cooldown was installed.
                warn!(%error, "remote quota mutex poisoned; cooldown was not recorded");
            }
        }
    }
    fn check_remote_limit(&self, ip: IpAddr, now: Instant) -> Result<(), Duration> {
        let mut limiter = self.remote_limiter.lock().map_err(|error| {
            warn!(%error, "remote quota mutex poisoned; rejecting admission");
            self.remote_limits.cooldown()
        })?;
        let result = limiter.check(ip, now);
        self.metrics
            .set_active_remote_cooldowns(limiter.cooldown_count());
        self.metrics.set_untracked_remotes(limiter.untracked);
        result
    }
}
/// Context associated with an inbound handshake attempt.
#[derive(Debug)]
pub struct AttemptContext {
    remote: IpAddr,
    started_at: Instant,
    relay_work_micros: AtomicU64,
}
impl AttemptContext {
    /// Returns the elapsed handshake duration.
    pub fn elapsed(&self) -> Duration {
        self.started_at.elapsed()
    }
    /// Run a step whose duration only this relay controls, such as checking a
    /// puzzle or writing a replay record.
    ///
    /// The slowloris detector does not charge the client for this time. That
    /// also holds when the handshake deadline cancels the step.
    pub async fn relay_work<F: Future>(&self, step: F) -> F::Output {
        let _charge = RelayWork {
            attempt: self,
            started_at: Instant::now(),
        };
        step.await
    }
    fn add_relay_work(&self, time: Duration) {
        let micros = u64::try_from(time.as_micros()).unwrap_or(u64::MAX);
        self.relay_work_micros.fetch_add(micros, Ordering::Relaxed);
    }
    pub(crate) fn relay_work_time(&self) -> Duration {
        Duration::from_micros(self.relay_work_micros.load(Ordering::Relaxed))
    }
    /// The part of `elapsed` that this relay spent waiting for the client.
    fn client_share(&self, elapsed: Duration) -> Duration {
        elapsed.saturating_sub(self.relay_work_time())
    }
}
struct RelayWork<'a> {
    attempt: &'a AttemptContext,
    started_at: Instant,
}
impl Drop for RelayWork<'_> {
    fn drop(&mut self) {
        self.attempt.add_relay_work(self.started_at.elapsed());
    }
}
/// Throttling decision describing the applied cooldown.
#[derive(Debug, Clone, Copy)]
pub struct Throttle {
    pub cooldown: Duration,
    pub reason: ThrottleReason,
}
/// Reasons why a handshake was throttled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThrottleReason {
    RemoteQuota,
    Emergency,
}
impl fmt::Display for ThrottleReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ThrottleReason::RemoteQuota => f.write_str("remote quota exceeded"),
            ThrottleReason::Emergency => f.write_str("consensus emergency throttle"),
        }
    }
}
fn descriptor_key(bytes: &[u8]) -> Option<[u8; 16]> {
    if bytes.is_empty() {
        return None;
    }
    let mut hasher = Hasher::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest.as_bytes()[..16]);
    Some(out)
}
/// Static first-release puzzle policy.
struct PuzzlePolicy {
    base: puzzle::Parameters,
}
impl PuzzlePolicy {
    fn new(base: puzzle::Parameters) -> Self {
        Self { base }
    }
    fn parameters(&self) -> puzzle::Parameters {
        self.base
    }
}
/// Admission-token verifier plus the local revocations.
struct TokenPolicy {
    verifier: AdmissionTokenVerifier,
    revoked: HashSet<[u8; 32]>,
    revocation_file: Option<RevocationFile>,
    issuer_hex: String,
}
impl TokenPolicy {
    fn from_source(source: TokenPolicySource) -> Self {
        let revoked = source.revocations.into_iter().collect::<HashSet<_>>();
        let issuer_hex = hex::encode(source.verifier.issuer_fingerprint());
        Self {
            verifier: source.verifier,
            revoked,
            revocation_file: source.revocation_file,
            issuer_hex,
        }
    }
    /// Refuses every token while the revocation file cannot be read. Clients can still
    /// present a puzzle ticket.
    fn check_revocation(&self, token_id: &[u8; 32]) -> Result<(), TokenPolicyError> {
        if self.revoked.contains(token_id) {
            return Err(TokenPolicyError::Revoked);
        }
        let Some(file) = &self.revocation_file else {
            return Ok(());
        };
        if let Err(error) = file.refresh(Instant::now()) {
            // Only a failed attempt is logged, and attempts are at least a second apart.
            if !matches!(error, TokenToolError::RevocationUnavailable) {
                warn!(
                    path = %file.path().display(),
                    %error,
                    "cannot read the token revocation list; refusing admission tokens"
                );
            }
            return Err(TokenPolicyError::Unavailable);
        }
        if file.contains(token_id) {
            return Err(TokenPolicyError::Revoked);
        }
        Ok(())
    }
    fn issuer_hex(&self) -> &str {
        &self.issuer_hex
    }
    fn verify(
        &self,
        token: &AdmissionToken,
        relay_id: &[u8; 32],
        transcript_hash: &[u8; 32],
        now: SystemTime,
    ) -> Result<(), TokenPolicyError> {
        self.check_revocation(&token.token_id())?;
        self.verifier
            .verify(token, relay_id, transcript_hash, now)
            .map_err(TokenPolicyError::Verify)
    }
}
/// Errors surfaced by the token policy checker.
#[derive(Debug, Error)]
pub enum TokenPolicyError {
    #[error("token verification failed: {0}")]
    Verify(#[from] TokenVerifyError),
    /// This text reaches logs, so it does not name the token.
    #[error("token revoked")]
    Revoked,
    #[error("token policy not available")]
    Unavailable,
}
impl TokenPolicyError {
    /// Whether the relay was unable to check a token that may well be valid.
    #[cfg_attr(not(feature = "runtime"), allow(dead_code, reason = "TODO: runtime"))]
    pub(crate) fn is_relay_fault(&self) -> bool {
        matches!(
            self,
            Self::Unavailable
                | Self::Verify(TokenVerifyError::Store(_) | TokenVerifyError::Clock(_))
        )
    }
}
fn token_outcome_label(error: &TokenPolicyError) -> &'static str {
    match error {
        TokenPolicyError::Verify(inner) => match inner {
            TokenVerifyError::IssuerMismatch(_) => "issuer_mismatch",
            TokenVerifyError::RelayMismatch => "relay_mismatch",
            TokenVerifyError::TranscriptMismatch => "transcript_mismatch",
            TokenVerifyError::NotYetValid { .. } => "not_yet_valid",
            TokenVerifyError::Expired { .. } => "expired",
            TokenVerifyError::TtlExceeded { .. } => "ttl_exceeded",
            TokenVerifyError::InvalidTemporalBounds => "invalid_temporal_bounds",
            TokenVerifyError::Clock(_) => "store_error",
            TokenVerifyError::Signature(_) => "signature_invalid",
            TokenVerifyError::InertSignature => "signature_invalid",
            TokenVerifyError::Store(_) => "store_error",
            TokenVerifyError::Replay(_) => "replay",
        },
        TokenPolicyError::Revoked => "revoked",
        TokenPolicyError::Unavailable => "store_error",
    }
}
struct EmergencyThrottle {
    configured_cooldown: Duration,
    refresh: Duration,
    file_path: Option<PathBuf>,
    static_descriptors: HashSet<[u8; 16]>,
    policy: RwLock<EmergencyPolicy>,
    /// When the document was last read. The caller that reads it holds this
    /// lock. Others never wait for the disk and use the policy they have.
    last_loaded: Mutex<Instant>,
    unavailable: AtomicBool,
}
/// The part of the policy that the operator's document can change.
struct EmergencyPolicy {
    descriptors: HashSet<[u8; 16]>,
    cooldown: Duration,
}
impl EmergencyThrottle {
    fn new(config: EmergencyThrottleConfig) -> Result<Self, ConfigError> {
        let static_descriptors = Self::decode_descriptor_list(config.descriptor_commit_hex.iter())
            .map_err(ConfigError::EmergencyThrottle)?;
        let configured_cooldown = Duration::from_secs(config.cooldown_secs.max(1));
        let policy = match &config.file_path {
            Some(path) => Self::load_document(path)
                .map_err(ConfigError::EmergencyThrottle)?
                .into_policy(configured_cooldown),
            None => EmergencyPolicy {
                descriptors: HashSet::new(),
                cooldown: configured_cooldown,
            },
        };
        Ok(Self {
            configured_cooldown,
            refresh: Duration::from_secs(config.refresh_secs),
            file_path: config.file_path,
            static_descriptors,
            policy: RwLock::new(policy),
            last_loaded: Mutex::new(Instant::now()),
            unavailable: AtomicBool::new(false),
        })
    }
    fn mark_unavailable(&self) {
        if !self.unavailable.swap(true, Ordering::AcqRel) {
            warn!("emergency throttle state lock poisoned; rejecting future admission");
        }
    }
    fn unavailable_cooldown(&self) -> Option<Duration> {
        if self.policy.is_poisoned() || self.last_loaded.is_poisoned() {
            self.mark_unavailable();
        }
        self.unavailable
            .load(Ordering::Acquire)
            .then(|| self.last_cooldown())
    }
    fn should_throttle(&self, descriptor_commit: &[u8], now: Instant) -> Option<Duration> {
        let key = descriptor_key(descriptor_commit)?;
        // A listed descriptor must not skip this step. A relay whose own
        // descriptor is listed sees no other, so it would never learn that the
        // operator removed the entry.
        self.reload_if_due(now);
        let Ok(policy) = self.policy.read() else {
            self.mark_unavailable();
            return Some(self.last_cooldown());
        };
        (self.static_descriptors.contains(&key) || policy.descriptors.contains(&key))
            .then_some(policy.cooldown)
    }
    /// The latest cooldown, also when a panicking writer left the lock poisoned.
    fn last_cooldown(&self) -> Duration {
        self.policy
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .cooldown
    }
    /// Read the document again once `refresh` has passed since the last read.
    ///
    /// A document that cannot be read, or that has one invalid entry, keeps the
    /// last policy in force. So a broken file cannot lift an emergency.
    fn reload_if_due(&self, now: Instant) {
        let Some(path) = &self.file_path else {
            return;
        };
        let mut last_loaded = match self.last_loaded.try_lock() {
            Ok(last_loaded) => last_loaded,
            Err(TryLockError::WouldBlock) => return,
            Err(TryLockError::Poisoned(_)) => {
                self.mark_unavailable();
                return;
            }
        };
        if now
            .checked_duration_since(*last_loaded)
            .is_none_or(|age| age < self.refresh)
        {
            return;
        }
        *last_loaded = now;
        match Self::load_document(path) {
            Ok(document) => match self.policy.write() {
                Ok(mut policy) => *policy = document.into_policy(self.configured_cooldown),
                Err(_) => self.mark_unavailable(),
            },
            Err(error) => warn!(%error, "failed to reload emergency throttle document"),
        }
    }
    fn decode_descriptor_list<I, S>(hex_values: I) -> Result<HashSet<[u8; 16]>, String>
    where
        I: ExactSizeIterator<Item = S>,
        S: AsRef<str>,
    {
        let descriptor_count = hex_values.len();
        if descriptor_count > EMERGENCY_THROTTLE_MAX_DESCRIPTORS_V1 {
            return Err(format!(
                "emergency throttle contains {descriptor_count} descriptors; first-release limit is {EMERGENCY_THROTTLE_MAX_DESCRIPTORS_V1}"
            ));
        }
        let mut set = HashSet::new();
        set.try_reserve(descriptor_count)
            .map_err(|_| "failed to reserve the bounded emergency descriptor set".to_owned())?;
        for (index, value) in hex_values.enumerate() {
            let key = capability::parse_descriptor_commit_hex(value.as_ref())
                .ok()
                .and_then(|commit| descriptor_key(&commit))
                .ok_or_else(|| {
                    format!(
                        "emergency throttle descriptor_commit_hex[{index}] is not 32 bytes in hex"
                    )
                })?;
            set.insert(key);
        }
        Ok(set)
    }
    fn load_document(path: &Path) -> Result<LoadedEmergencyThrottle, String> {
        let bytes = read_bounded_direct_regular_file(
            path,
            EMERGENCY_THROTTLE_DOCUMENT_MAX_BYTES_V1,
            "emergency throttle JSON",
        )
        .map_err(|err| format!("failed to read emergency throttle file {path:?}: {err}"))?;
        json::preflight_slice(&bytes, emergency_throttle_preflight_limits_v1()).map_err(
            |error| format!("emergency throttle file {path:?} failed JSON admission: {error}"),
        )?;
        let document: EmergencyThrottleDocument =
            norito::with_decode_limits_scope(EMERGENCY_THROTTLE_DECODE_LIMITS_V1, || {
                json::from_slice(&bytes)
            })
            .map_err(|error| {
                format!("failed to parse emergency throttle file {path:?}: {error}")
            })?;
        let descriptors = Self::decode_descriptor_list(document.descriptor_commit_hex.into_iter())?;
        Ok(LoadedEmergencyThrottle {
            descriptors,
            cooldown_override_secs: document.cooldown_secs,
        })
    }
}
#[derive(Debug)]
struct LoadedEmergencyThrottle {
    descriptors: HashSet<[u8; 16]>,
    cooldown_override_secs: Option<u64>,
}
impl LoadedEmergencyThrottle {
    /// A document without a cooldown uses the configured one.
    fn into_policy(self, configured_cooldown: Duration) -> EmergencyPolicy {
        EmergencyPolicy {
            descriptors: self.descriptors,
            cooldown: self
                .cooldown_override_secs
                .filter(|secs| *secs > 0)
                .map_or(configured_cooldown, Duration::from_secs),
        }
    }
}
#[derive(Debug, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct EmergencyThrottleDocument {
    #[norito(default)]
    descriptor_commit_hex: Vec<String>,
    #[norito(default)]
    cooldown_secs: Option<u64>,
}
/// Rate limiter entry.
struct RateEntry {
    window_start: Instant,
    count: u32,
    cooldown: Option<RateCooldown>,
}
#[derive(Clone, Copy)]
struct RateCooldown {
    started_at: Instant,
    duration: Duration,
}
impl RateCooldown {
    fn new(started_at: Instant, duration: Duration) -> Self {
        Self {
            started_at,
            duration,
        }
    }
    fn remaining(self, now: Instant) -> Duration {
        let elapsed = now
            .checked_duration_since(self.started_at)
            .unwrap_or_default();
        self.duration.saturating_sub(elapsed)
    }
    fn is_active(self, now: Instant) -> bool {
        !self.remaining(now).is_zero()
    }
}
#[derive(Clone, Copy)]
struct RateLimitParams {
    window: Duration,
    burst: u32,
    cooldown: Duration,
    max_entries: usize,
}
impl RateLimitParams {
    fn new(window: Duration, burst: u32, cooldown: Duration, max_entries: usize) -> Self {
        Self {
            window,
            burst,
            cooldown,
            max_entries,
        }
    }
    fn from_remote(cfg: &QuotaConfig) -> Self {
        Self::new(
            Duration::from_secs(cfg.per_remote_window_secs.max(1)),
            cfg.per_remote_burst,
            Duration::from_secs(cfg.cooldown_secs.max(1)),
            cfg.max_entries.max(1),
        )
    }
}
/// Per-remote rate limiter with cooldown tracking.
struct RateLimiter<K> {
    params: RateLimitParams,
    entries: HashMap<K, RateEntry>,
    last_cleanup: Option<Instant>,
    // After scanning a saturated table, no entry can expire before this
    // interval ends. New sources must not each induce a full-map scan.
    full_until: Option<RateCooldown>,
    active_cooldowns: u64,
    /// Attempts admitted without a quota because the table was full.
    untracked: u64,
}
/// Snapshot of quota settings for metrics and compliance logging.
#[derive(Debug, Clone, Copy)]
pub struct QuotaLimits {
    /// Maximum bursts permitted within a window.
    burst: u32,
    /// Window length used when enforcing quotas.
    window: Duration,
    /// Cooldown applied after exceeding the quota.
    cooldown: Duration,
    /// Maximum distinct entries tracked by the limiter.
    max_entries: usize,
}
impl From<&RateLimitParams> for QuotaLimits {
    fn from(params: &RateLimitParams) -> Self {
        Self {
            burst: params.burst,
            window: params.window,
            cooldown: params.cooldown,
            max_entries: params.max_entries,
        }
    }
}
impl QuotaLimits {
    pub fn burst(&self) -> u32 {
        self.burst
    }
    pub fn window(&self) -> Duration {
        self.window
    }
    pub fn cooldown(&self) -> Duration {
        self.cooldown
    }
    pub fn max_entries(&self) -> usize {
        self.max_entries
    }
}
impl<K> RateLimiter<K>
where
    K: Copy + Eq + Hash,
{
    fn new(params: RateLimitParams) -> Self {
        Self {
            params,
            entries: HashMap::new(),
            last_cleanup: None,
            full_until: None,
            active_cooldowns: 0,
            untracked: 0,
        }
    }
    /// Charge one attempt to `key`.
    ///
    /// A key that finds the table full is admitted without a quota. Refusing it would let a client
    /// with many addresses, which needs neither a ticket nor a TLS handshake to fill the table, lock
    /// out everybody else. The pending slots still bound the work of such attempts.
    fn check(&mut self, key: K, now: Instant) -> Result<(), Duration> {
        self.maybe_cleanup(now);
        if let Some(entry) = self.entries.get_mut(&key)
            && let Some(cooldown) = entry.cooldown
        {
            let remaining = cooldown.remaining(now);
            if !remaining.is_zero() {
                return Err(remaining);
            }
            entry.cooldown = None;
            self.active_cooldowns = self.active_cooldowns.saturating_sub(1);
            if entry.count == 0 {
                self.entries.remove(&key);
                self.full_until = None;
            }
        }
        if self.params.burst == 0 {
            // A zero burst disables ordinary quota accounting. Only cooldowns that are imposed
            // from outside, for example slowloris penalties, still use the table.
            return Ok(());
        }
        if !self.entries.contains_key(&key) {
            self.reclaim_capacity(now);
            if self.entries.len() >= self.params.max_entries || self.entries.try_reserve(1).is_err()
            {
                self.untracked = self.untracked.saturating_add(1);
                return Ok(());
            }
        }
        let entry = self.entries.entry(key).or_insert(RateEntry {
            window_start: now,
            count: 0,
            cooldown: None,
        });
        let elapsed = now
            .checked_duration_since(entry.window_start)
            .unwrap_or_default();
        if elapsed >= self.params.window {
            entry.window_start = now;
            entry.count = 0;
        }
        if entry.count >= self.params.burst {
            // A short cooldown cannot replenish a burst within the same
            // fixed observation window. Compare before incrementing so a
            // configured u32::MAX burst still has a finite boundary.
            let remaining = self.params.window.saturating_sub(elapsed);
            let duration = self.params.cooldown.max(remaining);
            entry.cooldown = Some(RateCooldown::new(now, duration));
            self.active_cooldowns = self.active_cooldowns.saturating_add(1);
            return Err(duration);
        }
        entry.count += 1;
        Ok(())
    }
    fn impose_cooldown(&mut self, key: K, now: Instant, cooldown: Duration) {
        let cooldown = if cooldown.is_zero() {
            self.params.cooldown
        } else {
            cooldown
        };
        self.maybe_cleanup(now);
        if !self.entries.contains_key(&key) {
            self.reclaim_capacity(now);
            if self.entries.len() >= self.params.max_entries || self.entries.try_reserve(1).is_err()
            {
                return;
            }
        }
        let entry = self.entries.entry(key).or_insert(RateEntry {
            window_start: now,
            count: 0,
            cooldown: None,
        });
        // A separate slowloris penalty must not refund the existing burst.
        let had_cached_cooldown = entry.cooldown.is_some();
        if entry
            .cooldown
            .is_none_or(|current| current.remaining(now) < cooldown)
        {
            entry.cooldown = Some(RateCooldown::new(now, cooldown));
            if !had_cached_cooldown {
                self.active_cooldowns = self.active_cooldowns.saturating_add(1);
            }
        }
    }
    fn cooldown_count(&self) -> u64 {
        self.active_cooldowns
    }
    fn reclaim_capacity(&mut self, now: Instant) {
        if self.entries.len() >= self.params.max_entries
            && self.full_until.is_none_or(|delay| !delay.is_active(now))
        {
            self.cleanup(now);
        }
    }
    fn maybe_cleanup(&mut self, now: Instant) {
        let interval = self
            .params
            .window
            .min(self.params.cooldown)
            .min(Duration::from_secs(1));
        let due = self.last_cleanup.is_none_or(|last| {
            now.checked_duration_since(last)
                .is_some_and(|elapsed| elapsed >= interval)
        });
        if due {
            self.cleanup(now);
        }
    }
    fn cleanup(&mut self, now: Instant) {
        self.last_cleanup = Some(now);
        let mut earliest = Duration::MAX;
        let mut active_cooldowns = 0_u64;
        self.entries.retain(|_, entry| {
            let quota = if entry.count == 0 {
                Duration::ZERO
            } else {
                self.params.window.saturating_sub(
                    now.checked_duration_since(entry.window_start)
                        .unwrap_or_default(),
                )
            };
            let penalty = entry.cooldown.map_or(Duration::ZERO, |c| c.remaining(now));
            if penalty.is_zero() {
                entry.cooldown = None;
            } else {
                active_cooldowns += 1;
            }
            let retention = quota.max(penalty);
            earliest = earliest.min(retention);
            !retention.is_zero()
        });
        self.active_cooldowns = active_cooldowns;
        self.full_until = (self.entries.len() >= self.params.max_entries)
            .then(|| RateCooldown::new(now, earliest));
    }
}
/// Events observed by the slowloris detector.
enum SlowlorisEvent {
    Success(Duration),
    Timeout,
}
struct SlowlorisEntry {
    window_start: Instant,
    score: u32,
}
struct SlowlorisDetector {
    cfg: SlowlorisConfig,
    max_entries: usize,
    entries: Mutex<HashMap<IpAddr, SlowlorisEntry>>,
    unavailable: AtomicBool,
}
impl SlowlorisDetector {
    fn new(cfg: SlowlorisConfig, max_entries: usize) -> Self {
        Self {
            cfg,
            max_entries: max_entries.max(1),
            entries: Mutex::new(HashMap::new()),
            unavailable: AtomicBool::new(false),
        }
    }
    fn penalty(&self) -> Duration {
        Duration::from_secs(self.cfg.penalty_secs)
    }
    fn mark_unavailable(&self) {
        if !self.unavailable.swap(true, Ordering::AcqRel) {
            warn!("slowloris mutex poisoned; rejecting future admission");
        }
    }
    fn unavailable_cooldown(&self) -> Option<Duration> {
        if !self.cfg.enabled {
            return None;
        }
        if self.entries.is_poisoned() {
            self.mark_unavailable();
        }
        self.unavailable
            .load(Ordering::Acquire)
            .then(|| self.penalty())
    }
    fn observe(&self, ip: IpAddr, event: SlowlorisEvent, now: Instant) -> Option<Duration> {
        if !self.cfg.enabled {
            return None;
        }
        let mut guard = match self.entries.lock() {
            Ok(guard) => guard,
            Err(_) => {
                // The score map can no longer make a trustworthy allow or
                // penalty decision. Latch the failure so every later begin is
                // rejected, and apply the deterministic configured penalty to
                // this just-completed attempt without inspecting poisoned data.
                self.mark_unavailable();
                return Some(self.penalty());
            }
        };
        let mut penalise = matches!(event, SlowlorisEvent::Timeout);
        if let SlowlorisEvent::Success(elapsed) = event {
            let threshold = Duration::from_millis(self.cfg.max_handshake_millis);
            if elapsed >= threshold {
                penalise = true;
            }
        }
        let window = Duration::from_secs(self.cfg.window_secs);
        if let Some(entry) = guard.get_mut(&ip) {
            if now
                .checked_duration_since(entry.window_start)
                .is_some_and(|elapsed| elapsed >= window)
            {
                entry.window_start = now;
                entry.score = 0;
            }
            if penalise {
                entry.score = entry.score.saturating_add(1);
            } else {
                entry.score = entry.score.saturating_sub(1);
            }
            let threshold_reached = entry.score >= self.cfg.timeout_threshold;
            let inactive = entry.score == 0;
            if threshold_reached || inactive {
                guard.remove(&ip);
            }
            return threshold_reached.then(|| self.penalty());
        }
        // Fast first-time outcomes carry no slowloris evidence and must not allocate
        // attacker-keyed history. Only suspicious observations enter the bounded map.
        if !penalise {
            return None;
        }
        if self.cfg.timeout_threshold <= 1 {
            return Some(self.penalty());
        }
        if guard.len() >= self.max_entries {
            // Reclaim scores whose complete observation window has elapsed before
            // rejecting an unseen source. Clock regression retains state fail closed.
            guard.retain(|_, entry| {
                now.checked_duration_since(entry.window_start)
                    .is_none_or(|elapsed| elapsed < window)
            });
        }
        if guard.len() >= self.max_entries || guard.try_reserve(1).is_err() {
            return Some(self.penalty());
        }
        guard.insert(
            ip,
            SlowlorisEntry {
                window_start: now,
                score: 1,
            },
        );
        None
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::{PuzzleConfig, TokenConfig},
        metrics::TokenOutcomeKey,
    };
    use iroha_crypto::soranet::token::compute_issuer_fingerprint;
    use rand::{SeedableRng, rngs::StdRng};
    use std::{fs, net::SocketAddr, time::UNIX_EPOCH};
    use tempfile::tempdir;
    fn canonical_system_now() -> SystemTime {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("test clock after Unix epoch")
            .as_secs();
        UNIX_EPOCH + Duration::from_secs(seconds)
    }
    #[test]
    fn rate_limiter_throttles_after_burst() {
        let params = RateLimitParams::new(Duration::from_secs(1), 2, Duration::from_secs(2), 16);
        let mut limiter = RateLimiter::new(params);
        let now = Instant::now();
        assert!(limiter.check(IpAddr::from([127, 0, 0, 1]), now).is_ok());
        assert!(limiter.check(IpAddr::from([127, 0, 0, 1]), now).is_ok());
        let err = limiter
            .check(IpAddr::from([127, 0, 0, 1]), now)
            .expect_err("expected throttle after burst exceeded");
        assert_eq!(err, Duration::from_secs(2));
    }
    #[test]
    fn fixed_burst_survives_short_cooldowns_and_external_penalties() {
        let params = RateLimitParams::new(Duration::from_secs(60), 2, Duration::from_secs(3), 8);
        let mut limiter = RateLimiter::new(params);
        let start = Instant::now();
        let ip = IpAddr::from([192, 0, 2, 1]);
        let at = |seconds| start + Duration::from_secs(seconds);
        assert_eq!(limiter.check(ip, start), Ok(()));
        limiter.impose_cooldown(ip, at(1), Duration::from_secs(5));
        assert_eq!(limiter.check(ip, at(5)), Err(Duration::from_secs(1)));
        assert_eq!(limiter.check(ip, at(6)), Ok(()));
        assert_eq!(limiter.check(ip, at(7)), Err(Duration::from_secs(53)));
        assert_eq!(limiter.check(ip, at(59)), Err(Duration::from_secs(1)));
        assert_eq!(limiter.cooldown_count(), 1);
        assert_eq!(limiter.check(ip, at(60)), Ok(()));
        assert_eq!(limiter.cooldown_count(), 0);
        assert_eq!(limiter.check(ip, at(118)), Ok(()));
        assert_eq!(limiter.check(ip, at(119)), Err(Duration::from_secs(3)));
        assert_eq!(limiter.check(ip, at(120)), Err(Duration::from_secs(2)));
        assert_eq!(limiter.check(ip, at(122)), Ok(()));
    }

    #[test]
    fn maximum_burst_cannot_saturate_into_unlimited_admission() {
        let mut limiter = RateLimiter::new(RateLimitParams::new(
            Duration::from_secs(1),
            u32::MAX,
            Duration::from_secs(2),
            1,
        ));
        let now = Instant::now();
        limiter.entries.insert(
            1,
            RateEntry {
                window_start: now,
                count: u32::MAX - 1,
                cooldown: None,
            },
        );
        assert_eq!(limiter.check(1, now), Ok(()));
        assert_eq!(limiter.check(1, now), Err(Duration::from_secs(2)));
    }

    #[test]
    fn saturated_quota_table_batches_misses_until_the_first_expiry() {
        let mut limiter = RateLimiter::new(RateLimitParams::new(
            Duration::from_millis(800),
            1,
            Duration::from_secs(1),
            1,
        ));
        let start = Instant::now();
        assert_eq!(limiter.check(1, start), Ok(()));
        let at = |millis| start + Duration::from_millis(millis);
        assert_eq!(limiter.check(2, at(1)), Ok(()));
        let scan = limiter.last_cleanup;
        for key in 3..256 {
            assert_eq!(limiter.check(key, at(key)), Ok(()));
            assert_eq!(limiter.last_cleanup, scan);
        }
        assert!(limiter.entries.contains_key(&1));
        assert_eq!(limiter.check(2, at(800)), Ok(()));
        assert!(limiter.entries.contains_key(&2));
        assert_eq!(limiter.entries.len(), 1);
    }

    #[test]
    fn fast_rejections_do_not_erase_slowloris_scores_for_the_same_nat() {
        let mut cfg = PowConfig {
            slowloris: SlowlorisConfig {
                enabled: true,
                timeout_threshold: 2,
                max_handshake_millis: 500,
                penalty_secs: 7,
                ..SlowlorisConfig::default()
            },
            ..PowConfig::default()
        };
        cfg.apply_defaults().unwrap();
        let controls =
            DoSControls::new(&cfg, None, Arc::new(Metrics::new()), RelayMode::Entry).unwrap();
        let start = Instant::now();
        let first = "192.0.2.1:4000".parse().unwrap();
        let other = "[::ffff:192.0.2.1]:4001".parse().unwrap();
        let attempt = controls.begin_at(first, None, start).unwrap();
        controls.record_timeout_at(&attempt, Duration::from_secs(5), start);
        let rejected = controls.begin_at(other, None, start).unwrap();
        controls.record_pow_failure_at(&rejected, Duration::ZERO, start);
        controls.record_failure_at(&rejected, Duration::ZERO, start);
        controls.record_failure_at(&attempt, Duration::from_millis(500), start);
        assert_eq!(
            controls.begin_at(other, None, start).unwrap_err().cooldown,
            Duration::from_secs(7)
        );
        assert!(
            controls
                .begin_at(first, None, start + Duration::from_secs(7))
                .is_ok()
        );
    }

    #[test]
    fn a_full_quota_table_locks_nobody_out() {
        let cooldown = Duration::from_secs(2);
        let params = RateLimitParams::new(Duration::from_secs(60), 2, cooldown, 2);
        let mut limiter = RateLimiter::new(params);
        let now = Instant::now();
        let first = IpAddr::from([127, 0, 0, 1]);
        let second = IpAddr::from([127, 0, 0, 2]);
        let overflow = IpAddr::from([127, 0, 0, 3]);
        assert!(limiter.check(first, now).is_ok());
        assert!(limiter.check(second, now).is_ok());
        for untracked in 1..=5 {
            assert_eq!(limiter.check(overflow, now), Ok(()));
            assert_eq!(limiter.untracked, untracked);
        }
        assert_eq!(limiter.entries.len(), 2);
        // The clients in the table keep their quota.
        assert_eq!(limiter.check(first, now), Ok(()));
        assert!(limiter.check(first, now).is_err());
        limiter.impose_cooldown(overflow, now, cooldown);
        assert_eq!(limiter.entries.len(), 2);
        assert!(!limiter.entries.contains_key(&overflow));
    }
    #[test]
    fn rate_limiter_batches_cleanup_between_admissions() {
        let params = RateLimitParams::new(Duration::from_secs(60), 4, Duration::from_secs(20), 16);
        let mut limiter = RateLimiter::new(params);
        let now = Instant::now();
        limiter
            .check(IpAddr::from([127, 0, 0, 1]), now)
            .expect("first admission");
        let first_cleanup = limiter.last_cleanup;

        limiter
            .check(
                IpAddr::from([127, 0, 0, 2]),
                now + Duration::from_millis(100),
            )
            .expect("second admission");

        assert_eq!(limiter.last_cleanup, first_cleanup);
    }
    #[test]
    fn a_full_quota_table_drops_expired_entries_first() {
        let params = RateLimitParams::new(Duration::from_secs(1), 1, Duration::from_secs(1), 1);
        let mut limiter = RateLimiter::new(params);
        let now = Instant::now();
        let stale = IpAddr::from([127, 0, 0, 1]);
        let replacement = IpAddr::from([127, 0, 0, 2]);
        limiter.entries.insert(
            stale,
            RateEntry {
                window_start: now
                    .checked_sub(Duration::from_secs(3))
                    .expect("test instant supports subtraction"),
                count: 1,
                cooldown: None,
            },
        );
        limiter.last_cleanup = Some(now);

        assert_eq!(limiter.check(replacement, now), Ok(()));
        assert!(!limiter.entries.contains_key(&stale));
        assert!(limiter.entries.contains_key(&replacement));
    }
    #[test]
    fn rate_limiter_handles_max_durations_without_absolute_instant_arithmetic() {
        let maximum = Duration::from_secs(u64::MAX);
        let params = RateLimitParams::new(maximum, 1, maximum, 16);
        let mut limiter = RateLimiter::new(params);
        let now = Instant::now();
        let throttled = IpAddr::from([127, 0, 0, 1]);
        let other = IpAddr::from([127, 0, 0, 2]);

        assert_eq!(limiter.check(throttled, now), Ok(()));
        assert_eq!(limiter.check(throttled, now), Err(maximum));
        assert_eq!(limiter.check(other, now), Ok(()));
        assert_eq!(limiter.check(throttled, now), Err(maximum));
    }
    #[test]
    fn programmatic_admission_rejects_unbounded_quota_tables() {
        let mut cfg = PowConfig::default();
        cfg.quotas.max_entries = usize::MAX;
        assert!(matches!(
            DoSControls::new(&cfg, None, Arc::new(Metrics::new()), RelayMode::Entry),
            Err(ConfigError::Quota(_))
        ));
    }

    #[test]
    fn remote_quota_throttle_sets_active_gauge() {
        let metrics = Arc::new(Metrics::new());
        let mut pow_cfg = PowConfig {
            quotas: QuotaConfig {
                per_remote_burst: 1,
                cooldown_secs: 1,
                ..QuotaConfig::default()
            },
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("pow defaults");
        let controls = DoSControls::new(&pow_cfg, None, Arc::clone(&metrics), RelayMode::Entry)
            .expect("dos controls");
        let remote: SocketAddr = "127.0.0.1:2000".parse().expect("remote addr");
        controls.begin(remote, None).expect("first attempt allowed");
        let throttle = controls
            .begin(remote, None)
            .expect_err("second attempt should throttle");
        assert!(matches!(throttle.reason, ThrottleReason::RemoteQuota));
        let snapshot = metrics.snapshot();
        assert_eq!(snapshot.active_remote_cooldowns, 1);
    }
    #[test]
    fn slowloris_penalty_is_enforced_when_remote_burst_is_disabled() {
        let metrics = Arc::new(Metrics::new());
        let mut pow_cfg = PowConfig {
            quotas: QuotaConfig {
                per_remote_burst: 0,
                per_remote_window_secs: 1,
                cooldown_secs: 2,
                ..QuotaConfig::default()
            },
            slowloris: SlowlorisConfig {
                enabled: true,
                timeout_threshold: 1,
                window_secs: 1,
                penalty_secs: 5,
                ..SlowlorisConfig::default()
            },
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("pow defaults");
        let controls = DoSControls::new(&pow_cfg, None, Arc::clone(&metrics), RelayMode::Entry)
            .expect("dos controls");
        let remote: SocketAddr = "127.0.0.20:2000".parse().expect("remote addr");
        let other: SocketAddr = "127.0.0.21:2000".parse().expect("remote addr");
        let now = Instant::now();
        let attempt = controls
            .begin_at(remote, None, now)
            .expect("disabled burst quota must admit the initial attempt");

        controls.record_timeout_at(&attempt, Duration::ZERO, now);
        let throttle = controls
            .begin_at(remote, None, now + Duration::from_secs(1))
            .expect_err("slowloris penalty must survive a disabled burst quota");
        assert_eq!(throttle.reason, ThrottleReason::RemoteQuota);
        assert_eq!(throttle.cooldown, Duration::from_secs(4));
        controls
            .begin_at(other, None, now + Duration::from_secs(1))
            .expect("one penalized remote must not block unrelated capacity");
        controls
            .begin_at(remote, None, now + Duration::from_secs(5))
            .expect("remote must be admitted at the configured penalty boundary");
        assert_eq!(metrics.snapshot().active_remote_cooldowns, 0);
    }
    #[test]
    fn slowloris_penalty_outlives_the_quota_cleanup_horizon() {
        let metrics = Arc::new(Metrics::new());
        let mut pow_cfg = PowConfig {
            quotas: QuotaConfig {
                per_remote_burst: 4,
                per_remote_window_secs: 1,
                cooldown_secs: 1,
                ..QuotaConfig::default()
            },
            slowloris: SlowlorisConfig {
                enabled: true,
                timeout_threshold: 1,
                window_secs: 1,
                penalty_secs: 10,
                ..SlowlorisConfig::default()
            },
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("pow defaults");
        let controls =
            DoSControls::new(&pow_cfg, None, metrics, RelayMode::Entry).expect("dos controls");
        let remote: SocketAddr = "127.0.0.22:2000".parse().expect("remote addr");
        let now = Instant::now();
        let attempt = controls
            .begin_at(remote, None, now)
            .expect("initial attempt");

        controls.record_timeout_at(&attempt, Duration::ZERO, now);
        let throttle = controls
            .begin_at(remote, None, now + Duration::from_secs(3))
            .expect_err("active penalty must not be evicted by quota cleanup");
        assert_eq!(throttle.cooldown, Duration::from_secs(7));
        controls
            .begin_at(remote, None, now + Duration::from_secs(10))
            .expect("remote must be admitted when the full penalty expires");
    }
    #[test]
    fn maximum_slowloris_penalty_does_not_poison_remote_admission() {
        let metrics = Arc::new(Metrics::new());
        let mut pow_cfg = PowConfig {
            quotas: QuotaConfig {
                per_remote_burst: 0,
                per_remote_window_secs: 1,
                cooldown_secs: 1,
                ..QuotaConfig::default()
            },
            slowloris: SlowlorisConfig {
                enabled: true,
                timeout_threshold: 1,
                window_secs: 1,
                penalty_secs: u64::MAX,
                ..SlowlorisConfig::default()
            },
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("pow defaults");
        let controls =
            DoSControls::new(&pow_cfg, None, metrics, RelayMode::Entry).expect("dos controls");
        let remote: SocketAddr = "127.0.0.23:2000".parse().expect("remote addr");
        let other: SocketAddr = "127.0.0.24:2000".parse().expect("remote addr");
        let now = Instant::now();
        let attempt = controls
            .begin_at(remote, None, now)
            .expect("initial attempt");

        controls.record_timeout_at(&attempt, Duration::ZERO, now);
        let throttle = controls
            .begin_at(remote, None, now)
            .expect_err("maximum representable penalty must remain enforceable");
        assert_eq!(throttle.cooldown, Duration::from_secs(u64::MAX));
        controls
            .begin_at(other, None, now)
            .expect("maximum penalty must not poison shared admission state");
    }
    #[test]
    fn remote_quota_canonicalizes_ipv4_mapped_ipv6() {
        let metrics = Arc::new(Metrics::new());
        let mut pow_cfg = PowConfig {
            quotas: QuotaConfig {
                per_remote_burst: 1,
                cooldown_secs: 1,
                ..QuotaConfig::default()
            },
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("pow defaults");
        let controls =
            DoSControls::new(&pow_cfg, None, metrics, RelayMode::Entry).expect("dos controls");
        let address = std::net::Ipv4Addr::new(192, 0, 2, 9);
        let ipv4 = SocketAddr::new(IpAddr::V4(address), 2_000);
        let mapped = SocketAddr::new(IpAddr::V6(address.to_ipv6_mapped()), 2_001);

        controls.begin(ipv4, None).expect("first attempt allowed");
        let throttle = controls
            .begin(mapped, None)
            .expect_err("mapped address must share the IPv4 quota");
        assert_eq!(throttle.reason, ThrottleReason::RemoteQuota);
    }
    #[test]
    fn poisoned_remote_quota_fails_closed() {
        let metrics = Arc::new(Metrics::new());
        let mut pow_cfg = PowConfig {
            quotas: QuotaConfig {
                per_remote_burst: 4,
                cooldown_secs: 7,
                ..QuotaConfig::default()
            },
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("pow defaults");
        let controls = Arc::new(
            DoSControls::new(&pow_cfg, None, metrics, RelayMode::Entry).expect("dos controls"),
        );
        let poison_target = Arc::clone(&controls);
        let poisoned = std::thread::spawn(move || {
            let _guard = poison_target
                .remote_limiter
                .lock()
                .expect("remote quota lock");
            panic!("poison remote quota state");
        })
        .join();
        assert!(poisoned.is_err(), "poisoning worker must panic");

        let remote: SocketAddr = "127.0.0.8:2000".parse().expect("remote addr");
        let throttle = controls
            .begin(remote, None)
            .expect_err("poisoned remote quota must reject admission");
        assert_eq!(throttle.reason, ThrottleReason::RemoteQuota);
        assert_eq!(throttle.cooldown, Duration::from_secs(7));
    }
    #[test]
    fn poisoned_slowloris_state_latches_fail_closed_admission() {
        let metrics = Arc::new(Metrics::new());
        let mut pow_cfg = PowConfig {
            quotas: QuotaConfig {
                per_remote_burst: 4,
                ..QuotaConfig::default()
            },
            slowloris: SlowlorisConfig {
                enabled: true,
                penalty_secs: 13,
                ..SlowlorisConfig::default()
            },
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("pow defaults");
        let controls = Arc::new(
            DoSControls::new(&pow_cfg, None, metrics, RelayMode::Entry).expect("dos controls"),
        );
        let first_remote: SocketAddr = "127.0.0.11:2000".parse().expect("remote addr");
        let attempt = controls
            .begin(first_remote, None)
            .expect("healthy slowloris state must admit");
        let poison_target = Arc::clone(&controls);
        let poisoned = std::thread::spawn(move || {
            let _guard = poison_target
                .slowloris
                .entries
                .lock()
                .expect("slowloris lock");
            panic!("poison slowloris state");
        })
        .join();
        assert!(poisoned.is_err(), "poisoning worker must panic");

        controls.record_timeout_at(&attempt, Duration::ZERO, Instant::now());
        let next_remote: SocketAddr = "127.0.0.12:2000".parse().expect("remote addr");
        let throttle = controls
            .begin(next_remote, None)
            .expect_err("poisoned slowloris state must reject future admission");
        assert_eq!(throttle.reason, ThrottleReason::RemoteQuota);
        assert_eq!(throttle.cooldown, Duration::from_secs(13));
    }
    #[test]
    fn slowloris_fast_first_outcomes_do_not_allocate_history() {
        let detector = SlowlorisDetector::new(SlowlorisConfig::default(), 2);
        let now = Instant::now();
        for octet in 1..=32 {
            let ip = IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, octet));
            assert_eq!(
                detector.observe(ip, SlowlorisEvent::Success(Duration::ZERO), now),
                None
            );
        }
        assert!(
            detector
                .entries
                .lock()
                .expect("slowloris entries")
                .is_empty(),
            "benign first-time outcomes must not consume attacker-keyed capacity"
        );
    }
    #[test]
    fn slowloris_rejects_new_suspicious_sources_at_capacity() {
        let detector = SlowlorisDetector::new(
            SlowlorisConfig {
                timeout_threshold: 3,
                penalty_secs: 17,
                ..SlowlorisConfig::default()
            },
            2,
        );
        let now = Instant::now();
        for ip in ["192.0.2.1", "192.0.2.2"] {
            assert_eq!(
                detector.observe(ip.parse().expect("test IP"), SlowlorisEvent::Timeout, now),
                None
            );
        }
        assert_eq!(
            detector.observe(
                "192.0.2.3".parse().expect("test IP"),
                SlowlorisEvent::Timeout,
                now,
            ),
            Some(Duration::from_secs(17)),
            "an unseen suspicious source must fail closed at capacity"
        );
        assert_eq!(detector.entries.lock().expect("slowloris entries").len(), 2);
    }
    #[test]
    fn slowloris_reclaims_stale_entries_at_window_boundary() {
        let cfg = SlowlorisConfig {
            timeout_threshold: 3,
            window_secs: 5,
            ..SlowlorisConfig::default()
        };
        let detector = SlowlorisDetector::new(cfg, 1);
        let now = Instant::now();
        let stale_ip = "192.0.2.1".parse().expect("test IP");
        let replacement_ip = "192.0.2.2".parse().expect("test IP");
        assert_eq!(
            detector.observe(stale_ip, SlowlorisEvent::Timeout, now),
            None
        );
        assert_eq!(
            detector.observe(
                replacement_ip,
                SlowlorisEvent::Timeout,
                now + Duration::from_secs(5),
            ),
            None,
            "the exact window boundary must make the stale slot reusable"
        );
        let entries = detector.entries.lock().expect("slowloris entries");
        assert_eq!(entries.len(), 1);
        assert!(entries.contains_key(&replacement_ip));
    }
    #[test]
    fn emergency_throttle_blocks_descriptor() {
        let metrics = Arc::new(Metrics::new());
        let descriptor = [0x42u8; 32];
        let mut pow_cfg = PowConfig {
            emergency: Some(EmergencyThrottleConfig {
                descriptor_commit_hex: vec![hex::encode(descriptor)],
                file_path: None,
                cooldown_secs: 5,
                refresh_secs: 60,
            }),
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("pow defaults");
        let controls = DoSControls::new(&pow_cfg, None, Arc::clone(&metrics), RelayMode::Entry)
            .expect("dos controls");
        let remote: SocketAddr = "127.0.0.3:3030".parse().expect("remote addr");
        let throttle = controls
            .begin(remote, Some(&descriptor))
            .expect_err("descriptor should be blocked by emergency throttle");
        assert!(matches!(throttle.reason, ThrottleReason::Emergency));
        let snapshot = metrics.snapshot();
        assert_eq!(snapshot.throttled_emergency, 1);
    }
    #[test]
    fn hosts_of_one_ipv6_network_share_the_remote_quota() {
        let mut pow_cfg = PowConfig {
            quotas: QuotaConfig {
                per_remote_burst: 2,
                ..QuotaConfig::default()
            },
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("pow defaults");
        let controls = DoSControls::new(&pow_cfg, None, Arc::new(Metrics::new()), RelayMode::Entry)
            .expect("dos controls");
        let now = Instant::now();
        let admit = |address: &str| {
            let remote = SocketAddr::new(address.parse().expect("address"), 3_030);
            controls.begin_at(remote, None, now).map(drop)
        };
        admit("2001:db8:1:2::1").expect("first attempt");
        admit("2001:db8:1:2::2").expect("second attempt");
        let refused = admit("2001:db8:1:2:ffff::3").expect_err("the network used its quota");
        assert_eq!(refused.reason, ThrottleReason::RemoteQuota);
        admit("2001:db8:1:3::1").expect("another network has its own quota");
    }
    /// Controls with a file-backed emergency list and room for many attempts.
    fn emergency_file_controls(path: &Path, cooldown_secs: u64) -> DoSControls {
        let mut pow_cfg = PowConfig {
            quotas: QuotaConfig {
                per_remote_burst: 64,
                ..QuotaConfig::default()
            },
            emergency: Some(EmergencyThrottleConfig {
                descriptor_commit_hex: Vec::new(),
                file_path: Some(path.to_path_buf()),
                cooldown_secs,
                refresh_secs: EMERGENCY_TEST_REFRESH.as_secs(),
            }),
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("pow defaults");
        DoSControls::new(&pow_cfg, None, Arc::new(Metrics::new()), RelayMode::Entry)
            .expect("dos controls")
    }
    const EMERGENCY_TEST_REFRESH: Duration = Duration::from_secs(3_600);
    const EMERGENCY_TEST_DESCRIPTOR: [u8; 32] = [0x42; 32];
    fn write_emergency_file(path: &Path, listed: bool, cooldown_secs: Option<u64>) {
        let descriptors = if listed {
            format!("\"{}\"", hex::encode(EMERGENCY_TEST_DESCRIPTOR))
        } else {
            String::new()
        };
        let cooldown = cooldown_secs
            .map(|secs| format!(",\"cooldown_secs\":{secs}"))
            .unwrap_or_default();
        fs::write(
            path,
            format!("{{\"descriptor_commit_hex\":[{descriptors}]{cooldown}}}"),
        )
        .expect("write emergency document");
    }
    fn emergency_cooldown(controls: &DoSControls, now: Instant) -> Option<Duration> {
        let remote: SocketAddr = "192.0.2.7:3030".parse().expect("remote addr");
        match controls.begin_at(remote, Some(&EMERGENCY_TEST_DESCRIPTOR), now) {
            Ok(_) => None,
            Err(throttle) => {
                assert_eq!(throttle.reason, ThrottleReason::Emergency);
                Some(throttle.cooldown)
            }
        }
    }
    #[test]
    fn emergency_throttle_ends_when_the_operator_clears_the_file() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("emergency.json");
        write_emergency_file(&path, true, None);
        let controls = emergency_file_controls(&path, 19);
        let now = Instant::now();
        let cooldown = Some(Duration::from_secs(19));
        assert_eq!(emergency_cooldown(&controls, now), cooldown);
        write_emergency_file(&path, false, None);
        assert_eq!(
            emergency_cooldown(&controls, now + EMERGENCY_TEST_REFRESH / 2),
            cooldown,
            "the document is not read before the refresh interval ends"
        );
        assert_eq!(
            emergency_cooldown(&controls, now + EMERGENCY_TEST_REFRESH),
            None,
            "this relay only ever asks about its own, listed, descriptor"
        );
    }
    #[test]
    fn unreadable_emergency_file_keeps_the_last_policy() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("emergency.json");
        write_emergency_file(&path, true, Some(7));
        let controls = emergency_file_controls(&path, 19);
        let now = Instant::now();
        let listed = Some(Duration::from_secs(7));
        assert_eq!(emergency_cooldown(&controls, now), listed);
        fs::write(&path, b"{").expect("write broken document");
        assert_eq!(
            emergency_cooldown(&controls, now + EMERGENCY_TEST_REFRESH),
            listed
        );
        fs::remove_file(&path).expect("remove document");
        assert_eq!(
            emergency_cooldown(&controls, now + 2 * EMERGENCY_TEST_REFRESH),
            listed
        );
        // One digit is missing in the only entry.
        let typo = format!(r#"{{"descriptor_commit_hex":["{}"]}}"#, "a".repeat(63));
        fs::write(&path, typo).expect("write document with an invalid entry");
        assert_eq!(
            emergency_cooldown(&controls, now + 3 * EMERGENCY_TEST_REFRESH),
            listed
        );
        write_emergency_file(&path, false, None);
        assert_eq!(
            emergency_cooldown(&controls, now + 4 * EMERGENCY_TEST_REFRESH),
            None
        );
    }
    #[test]
    fn a_misspelled_emergency_document_is_not_an_empty_one() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("emergency.json");
        fs::write(&path, br#"{"descriptor_commits_hex":[]}"#).expect("write document");
        let error = EmergencyThrottle::load_document(&path).expect_err("unknown field");
        assert!(error.contains("descriptor_commits_hex"), "{error}");
    }
    #[test]
    fn emergency_cooldown_returns_to_the_configured_value() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("emergency.json");
        write_emergency_file(&path, true, Some(7));
        let controls = emergency_file_controls(&path, 19);
        let now = Instant::now();
        assert_eq!(
            emergency_cooldown(&controls, now),
            Some(Duration::from_secs(7))
        );
        write_emergency_file(&path, true, None);
        assert_eq!(
            emergency_cooldown(&controls, now + EMERGENCY_TEST_REFRESH),
            Some(Duration::from_secs(19))
        );
    }
    #[test]
    fn admission_does_not_wait_for_another_emergency_reload() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("emergency.json");
        write_emergency_file(&path, true, None);
        let controls = emergency_file_controls(&path, 19);
        let due = Instant::now() + EMERGENCY_TEST_REFRESH;
        write_emergency_file(&path, false, None);
        let emergency = controls.emergency.as_ref().expect("emergency throttle");
        let reading = emergency.last_loaded.lock().expect("reload lock");
        assert_eq!(
            emergency_cooldown(&controls, due),
            Some(Duration::from_secs(19)),
            "the current policy applies while another caller reads the file"
        );
        drop(reading);
        assert_eq!(emergency_cooldown(&controls, due), None);
    }
    fn slowloris_controls() -> (DoSControls, SlowlorisConfig) {
        let mut pow_cfg = PowConfig {
            quotas: QuotaConfig {
                per_remote_burst: 64,
                ..QuotaConfig::default()
            },
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("pow defaults");
        let slowloris = pow_cfg.slowloris.clone();
        assert!(slowloris.enabled);
        let controls = DoSControls::new(&pow_cfg, None, Arc::new(Metrics::new()), RelayMode::Entry)
            .expect("dos controls");
        (controls, slowloris)
    }
    /// Report `threshold` identical attempts and return whether the next is refused.
    fn refused_after(
        report: impl Fn(&DoSControls, &AttemptContext, Duration, Instant),
        relay: impl Fn(Duration) -> Duration,
        client: impl Fn(Duration) -> Duration,
    ) -> bool {
        let (controls, slowloris) = slowloris_controls();
        let limit = Duration::from_millis(slowloris.max_handshake_millis);
        let remote: SocketAddr = "192.0.2.9:3030".parse().expect("remote addr");
        let now = Instant::now();
        for _ in 0..slowloris.timeout_threshold {
            let attempt = controls.begin_at(remote, None, now).expect("admitted");
            attempt.add_relay_work(relay(limit));
            report(&controls, &attempt, relay(limit) + client(limit), now);
        }
        controls.begin_at(remote, None, now).is_err()
    }
    #[test]
    fn slowloris_does_not_charge_the_client_for_relay_work() {
        type Report = fn(&DoSControls, &AttemptContext, Duration, Instant);
        let reports: [(&str, Report); 4] = [
            ("success", DoSControls::record_success_at),
            ("failure", DoSControls::record_failure_at),
            ("pow failure", DoSControls::record_pow_failure_at),
            ("timeout", DoSControls::record_timeout_at),
        ];
        for (outcome, report) in reports {
            assert!(
                !refused_after(report, |limit| limit * 4, |limit| limit / 2),
                "a fast client behind a slow relay: {outcome}"
            );
            assert!(
                refused_after(report, |limit| limit * 4, |limit| limit),
                "a slow client behind a slow relay: {outcome}"
            );
            assert!(
                refused_after(report, |_| Duration::ZERO, |limit| limit),
                "a slow client: {outcome}"
            );
        }
        assert!(
            refused_after(
                DoSControls::record_timeout_at,
                |_| Duration::ZERO,
                |_| Duration::ZERO
            ),
            "a timeout without relay work is the client's"
        );
    }
    #[tokio::test]
    async fn cancelled_relay_work_is_still_recorded() {
        let (controls, _) = slowloris_controls();
        let remote: SocketAddr = "192.0.2.9:3030".parse().expect("remote addr");
        let attempt = controls.begin(remote, None).expect("admitted");
        assert_eq!(attempt.relay_work(async { 7 }).await, 7);
        let before = attempt.relay_work_time();
        let deadline = Duration::from_millis(20);
        tokio::time::timeout(deadline, attempt.relay_work(std::future::pending::<()>()))
            .await
            .expect_err("the step never ends");
        assert!(attempt.relay_work_time() - before >= deadline);
        assert!(attempt.elapsed() >= attempt.relay_work_time());
    }
    #[test]
    fn poisoned_emergency_state_latches_fail_closed_admission() {
        let metrics = Arc::new(Metrics::new());
        let mut pow_cfg = PowConfig {
            quotas: QuotaConfig {
                per_remote_burst: 4,
                ..QuotaConfig::default()
            },
            emergency: Some(EmergencyThrottleConfig {
                descriptor_commit_hex: Vec::new(),
                file_path: None,
                cooldown_secs: 17,
                refresh_secs: 60,
            }),
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("pow defaults");
        let controls = Arc::new(
            DoSControls::new(&pow_cfg, None, Arc::clone(&metrics), RelayMode::Entry)
                .expect("dos controls"),
        );
        let poison_target = Arc::clone(&controls);
        let poisoned = std::thread::spawn(move || {
            let emergency = poison_target
                .emergency
                .as_ref()
                .expect("configured emergency throttle");
            let _guard = emergency.policy.write().expect("emergency policy lock");
            panic!("poison emergency throttle state");
        })
        .join();
        assert!(poisoned.is_err(), "poisoning worker must panic");

        let remote: SocketAddr = "127.0.0.13:3030".parse().expect("remote addr");
        let throttle = controls
            .begin(remote, None)
            .expect_err("poisoned emergency state must reject even without a descriptor");
        assert_eq!(throttle.reason, ThrottleReason::Emergency);
        assert_eq!(throttle.cooldown, Duration::from_secs(17));
        assert_eq!(metrics.snapshot().throttled_emergency, 1);
    }
    #[test]
    fn configured_emergency_file_must_load_at_startup() {
        let directory = tempdir().expect("temporary directory");
        let missing_path = directory.path().join("missing-emergency-policy.json");
        let mut pow_cfg = PowConfig {
            emergency: Some(EmergencyThrottleConfig {
                descriptor_commit_hex: Vec::new(),
                file_path: Some(missing_path),
                cooldown_secs: 19,
                refresh_secs: 60,
            }),
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("pow defaults");

        let error =
            match DoSControls::new(&pow_cfg, None, Arc::new(Metrics::new()), RelayMode::Entry) {
                Ok(_) => panic!("missing configured emergency document must prevent startup"),
                Err(error) => error,
            };
        assert!(
            matches!(
                &error,
                ConfigError::EmergencyThrottle(message)
                    if message.contains("failed to read emergency throttle file")
            ),
            "unexpected startup error: {error}"
        );
    }
    #[test]
    fn emergency_throttle_descriptor_count_accepts_exact_limit() {
        let descriptor = hex::encode([0x31_u8; 32]);
        let exact = vec![descriptor.clone(); EMERGENCY_THROTTLE_MAX_DESCRIPTORS_V1];
        let decoded = EmergencyThrottle::decode_descriptor_list(exact.iter())
            .expect("exact descriptor count");
        assert_eq!(decoded.len(), 1, "duplicate descriptors collapse");
        let overflow = vec![descriptor; EMERGENCY_THROTTLE_MAX_DESCRIPTORS_V1 + 1];
        let error = EmergencyThrottle::decode_descriptor_list(overflow.iter())
            .expect_err("max+1 descriptors must fail before retention");
        assert!(error.contains("first-release limit"), "{error}");
    }
    #[test]
    fn emergency_throttle_document_accepts_exact_file_limit() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("emergency.json");
        let prefix = br#"{"descriptor_commit_hex":[]}"#;
        let mut exact = vec![b' '; EMERGENCY_THROTTLE_DOCUMENT_MAX_BYTES_V1];
        exact[..prefix.len()].copy_from_slice(prefix);
        fs::write(&path, &exact).expect("write exact document");
        let loaded = EmergencyThrottle::load_document(&path).expect("exact document");
        assert!(loaded.descriptors.is_empty());
        exact.push(b' ');
        fs::write(&path, exact).expect("write oversized document");
        let error = EmergencyThrottle::load_document(&path)
            .expect_err("max+1 document must fail before decode");
        assert!(error.contains("first-release limit"), "{error}");
    }
    #[cfg(unix)]
    #[test]
    fn emergency_throttle_document_rejects_symlink() {
        use std::os::unix::fs::symlink;
        let directory = tempdir().expect("temporary directory");
        let target = directory.path().join("target.json");
        let link = directory.path().join("emergency.json");
        fs::write(&target, br#"{"descriptor_commit_hex":[]}"#).expect("write target");
        symlink(&target, &link).expect("create symlink");
        let error = EmergencyThrottle::load_document(&link)
            .expect_err("symlinked document must fail before read");
        assert!(error.contains("direct regular file"), "{error}");
    }
    #[test]
    fn puzzle_parameters_share_static_configured_difficulty() {
        let metrics = Arc::new(Metrics::new());
        let mut pow_cfg = PowConfig {
            difficulty: 6,
            max_future_skew_secs: 90,
            min_ticket_ttl_secs: 30,
            puzzle: PuzzleConfig {
                memory_kib: 4096,
                time_cost: 1,
                lanes: 1,
            },
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("defaults");
        let quotas = pow_cfg.quotas_for_mode(RelayMode::Entry);
        assert_eq!(quotas.per_remote_burst, pow_cfg.quotas.per_remote_burst);
        let controls =
            DoSControls::new(&pow_cfg, None, metrics, RelayMode::Entry).expect("dos controls");
        let params = controls.current_puzzle_parameters();
        assert_eq!(params.difficulty(), 6);
        assert_eq!(params.memory_kib().get(), 4096);
    }
    #[test]
    fn token_policy_verifies_valid_token() {
        use soranet_pq::{MlDsaSuite, generate_mldsa_keypair_from_os as generate_mldsa_keypair};
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44)
            .expect("ML-DSA keypair generation should succeed");
        let issuer_hex = hex::encode(keypair.public_key());
        let replay_dir = tempdir().expect("replay tempdir");
        let mut pow_cfg = PowConfig {
            token: Some(TokenConfig {
                enabled: true,
                issuer_public_key_hex: Some(issuer_hex),
                max_ttl_secs: 600,
                clock_skew_secs: 5,
                replay_store_path: replay_dir.path().join("tokens.norito"),
                revocation_list_hex: Vec::new(),
                revocation_list_path: None,
                ..TokenConfig::default()
            }),
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("defaults");
        let token_policy = pow_cfg
            .token_policy()
            .expect("token policy result")
            .expect("token policy enabled");
        let metrics = Arc::new(Metrics::new());
        let controls = DoSControls::new(
            &pow_cfg,
            Some(token_policy),
            Arc::clone(&metrics),
            RelayMode::Entry,
        )
        .expect("dos controls");
        let relay_id = [0xAB; 32];
        let transcript_hash = [0xCD; 32];
        let issued = canonical_system_now();
        let expires = issued + Duration::from_secs(300);
        let mut rng = StdRng::seed_from_u64(0xDEADBEEF);
        let token = AdmissionToken::mint(
            MlDsaSuite::MlDsa44,
            keypair.secret_key(),
            compute_issuer_fingerprint(keypair.public_key()),
            relay_id,
            transcript_hash,
            issued,
            expires,
            0,
            &mut rng,
        )
        .expect("mint token");
        controls
            .verify_token(
                &token,
                &relay_id,
                &transcript_hash,
                issued + Duration::from_secs(10),
            )
            .expect("token should verify");
    }
    #[cfg(unix)]
    #[test]
    fn a_revocation_reaches_the_running_relay_and_a_lost_list_blocks_tokens() {
        use crate::token_tool::RevocationList;
        use soranet_pq::{MlDsaSuite, generate_mldsa_keypair_from_os as generate_mldsa_keypair};
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44).expect("issuer keys");
        let dir = tempdir().expect("tempdir");
        let list = dir.path().join("revocations.json");
        std::fs::write(&list, b"[]\n").expect("write empty list");
        let mut pow_cfg = PowConfig {
            token: Some(TokenConfig {
                enabled: true,
                issuer_public_key_hex: Some(hex::encode(keypair.public_key())),
                max_ttl_secs: 600,
                replay_store_path: dir.path().join("tokens.norito"),
                ..TokenConfig::default()
            }),
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("defaults");
        let mut policy = pow_cfg
            .token_policy()
            .expect("token policy result")
            .expect("token policy enabled");
        // Read the file for every token, so that the test need not wait.
        policy.revocation_file =
            Some(RevocationFile::open(list.clone(), Duration::ZERO).expect("open empty list"));
        let controls = DoSControls::new(
            &pow_cfg,
            Some(policy),
            Arc::new(Metrics::new()),
            RelayMode::Entry,
        )
        .expect("dos controls");
        let relay_id = [0x44; 32];
        let transcript_hash = [0x11; 32];
        let issued = canonical_system_now();
        let mut rng = StdRng::seed_from_u64(43);
        let mut mint = || {
            AdmissionToken::mint(
                MlDsaSuite::MlDsa44,
                keypair.secret_key(),
                compute_issuer_fingerprint(keypair.public_key()),
                relay_id,
                transcript_hash,
                issued,
                issued + Duration::from_secs(300),
                0,
                &mut rng,
            )
            .expect("mint token")
        };
        let (accepted, revoked, later) = (mint(), mint(), mint());
        let verify = |token: &AdmissionToken| {
            controls.verify_token(
                token,
                &relay_id,
                &transcript_hash,
                issued + Duration::from_secs(10),
            )
        };
        verify(&accepted).expect("nothing is revoked yet");
        RevocationList::insert_durable(&list, revoked.token_id()).expect("revoke");
        assert!(matches!(verify(&revoked), Err(TokenPolicyError::Revoked)));
        std::fs::remove_file(&list).expect("lose the list");
        assert!(matches!(verify(&later), Err(TokenPolicyError::Unavailable)));
    }
    #[test]
    fn token_policy_rejects_revoked_token() {
        use soranet_pq::{MlDsaSuite, generate_mldsa_keypair_from_os as generate_mldsa_keypair};
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44)
            .expect("ML-DSA keypair generation should succeed");
        let issuer_hex = hex::encode(keypair.public_key());
        let relay_id = [0x44; 32];
        let transcript_hash = [0x11; 32];
        let issued = canonical_system_now();
        let expires = issued + Duration::from_secs(300);
        let mut rng = StdRng::seed_from_u64(42);
        let token = AdmissionToken::mint(
            MlDsaSuite::MlDsa44,
            keypair.secret_key(),
            compute_issuer_fingerprint(keypair.public_key()),
            relay_id,
            transcript_hash,
            issued,
            expires,
            0,
            &mut rng,
        )
        .expect("mint token");
        let revoked_hex = hex::encode(token.token_id());
        let replay_dir = tempdir().expect("replay tempdir");
        let mut pow_cfg = PowConfig {
            token: Some(TokenConfig {
                enabled: true,
                issuer_public_key_hex: Some(issuer_hex),
                max_ttl_secs: 600,
                clock_skew_secs: 5,
                replay_store_path: replay_dir.path().join("tokens.norito"),
                revocation_list_hex: vec![revoked_hex],
                revocation_list_path: None,
                ..TokenConfig::default()
            }),
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("defaults");
        let token_policy = pow_cfg
            .token_policy()
            .expect("token policy result")
            .expect("token policy enabled");
        let metrics = Arc::new(Metrics::new());
        let controls = DoSControls::new(
            &pow_cfg,
            Some(token_policy),
            Arc::clone(&metrics),
            RelayMode::Entry,
        )
        .expect("dos controls");
        let err = controls
            .verify_token(
                &token,
                &relay_id,
                &transcript_hash,
                issued + Duration::from_secs(15),
            )
            .expect_err("token should be revoked");
        assert!(matches!(err, TokenPolicyError::Revoked));
        assert!(
            !err.to_string().contains(&hex::encode(token.token_id())),
            "the relay logs this text"
        );
    }
    #[test]
    fn token_outcome_labels_inert_signature_as_invalid_signature() {
        let error = TokenPolicyError::Verify(TokenVerifyError::InertSignature);
        assert_eq!(token_outcome_label(&error), "signature_invalid");
    }
    #[test]
    fn token_outcome_metrics_recorded() {
        use soranet_pq::{MlDsaSuite, generate_mldsa_keypair_from_os as generate_mldsa_keypair};
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44)
            .expect("ML-DSA keypair generation should succeed");
        let issuer_hex = hex::encode(keypair.public_key());
        let relay_id = [0x55; 32];
        let transcript_hash = [0x66; 32];
        let issued = canonical_system_now();
        let expires = issued + Duration::from_secs(300);
        let mut rng = StdRng::seed_from_u64(17);
        let token = AdmissionToken::mint(
            MlDsaSuite::MlDsa44,
            keypair.secret_key(),
            compute_issuer_fingerprint(keypair.public_key()),
            relay_id,
            transcript_hash,
            issued,
            expires,
            0,
            &mut rng,
        )
        .expect("mint token");
        let replay_dir = tempdir().expect("replay tempdir");
        let mut pow_cfg = PowConfig {
            token: Some(TokenConfig {
                enabled: true,
                issuer_public_key_hex: Some(issuer_hex),
                max_ttl_secs: 600,
                clock_skew_secs: 5,
                replay_store_path: replay_dir.path().join("tokens.norito"),
                ..TokenConfig::default()
            }),
            ..PowConfig::default()
        };
        pow_cfg.apply_defaults().expect("defaults");
        let token_policy = pow_cfg
            .token_policy()
            .expect("token policy result")
            .expect("token policy enabled");
        let metrics = Arc::new(Metrics::new());
        let controls = DoSControls::new(
            &pow_cfg,
            Some(token_policy),
            Arc::clone(&metrics),
            RelayMode::Entry,
        )
        .expect("dos controls");
        let now = issued + Duration::from_secs(5);
        controls
            .verify_token(&token, &relay_id, &transcript_hash, now)
            .expect("first use");
        let _ = controls.verify_token(&token, &relay_id, &transcript_hash, now);
        let snapshot = metrics.snapshot();
        let accepted_key = TokenOutcomeKey {
            issuer: hex::encode(token.issuer_fingerprint()),
            relay: hex::encode(relay_id),
            outcome: "accepted".to_string(),
        };
        let replay_key = TokenOutcomeKey {
            issuer: hex::encode(token.issuer_fingerprint()),
            relay: hex::encode(relay_id),
            outcome: "replay".to_string(),
        };
        assert_eq!(snapshot.token_outcomes.get(&accepted_key), Some(&1));
        assert_eq!(snapshot.token_outcomes.get(&replay_key), Some(&1));
    }
}
