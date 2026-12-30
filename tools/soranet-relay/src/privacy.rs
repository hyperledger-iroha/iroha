//! Thresholded telemetry aggregation for the SoraNet relay runtime.
//!
//! The relay accumulates handshake, throttling, and capacity events into coarse-grained buckets so
//! operators can observe health without retaining client identifiers. Successful handshakes are
//! observations. A single client can contribute repeatedly. These filters do not implement differential privacy.
use crate::config::{
    PRIVACY_EVENT_BUFFER_MAX_CAPACITY_V1, PRIVACY_MAX_OPEN_BUCKETS_V1, PrivacyTelemetryConfig,
    RelayMode, is_canonical_gar_category_v1,
};
use iroha_data_model::soranet::privacy_metrics::{
    SoranetPowFailureReasonV1, SoranetPrivacyEventActiveSampleV1,
    SoranetPrivacyEventHandshakeFailureV1, SoranetPrivacyEventHandshakeSuccessV1,
    SoranetPrivacyEventKindV1, SoranetPrivacyEventThrottleV1, SoranetPrivacyEventV1,
    SoranetPrivacyEventVerifiedBytesV1, SoranetPrivacyHandshakeFailureV1, SoranetPrivacyModeV1,
    SoranetPrivacyThrottleScopeV1,
};
use norito::json;
use std::{
    collections::{BTreeMap, VecDeque},
    fmt,
    sync::{Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tracing::warn;
/// Percentiles captured in RTT exports.
const RTT_PERCENTILES: &[f64] = &[0.5, 0.9, 0.99];
/// Latency histogram bucket bounds (inclusive, milliseconds).
const RTT_BUCKET_BOUNDS_MS: &[u64] = &[
    10, 25, 50, 75, 100, 150, 200, 300, 500, 750, 1_000, 1_500, 2_000, 2_500, 3_000,
];
/// Maximum encoded JSON retained transiently for one privacy event.
const PRIVACY_EVENT_JSON_MAX_BYTES_V1: usize = 2 * 1024;
/// Match the orchestrator's per-response limits even with a larger retention queue.
const PRIVACY_RESPONSE_MAX_BYTES: usize = 1024 * 1024;
const PRIVACY_RESPONSE_MAX_LINES: usize = 4096;
/// The live NDJSON feed has its own fixed release policy, independent of the local metrics window.
const EVENT_WINDOW_SECS: u64 = 60;
const EVENT_GROUP_SIZE: usize = 12;
const ACTIVE_QUANTUM: u64 = 4;
const BYTE_QUANTUM: u128 = 1 << 20;
const COOLDOWN_QUANTUM_MS: u128 = 1_000;
/// Conservative bound for the fixed-cardinality Prometheus snapshot.
const PRIVACY_PROMETHEUS_MAX_BYTES_V1: usize = 128 * 1024;
struct BoundedText {
    inner: String,
    maximum: usize,
    failed: bool,
}
impl BoundedText {
    fn new(maximum: usize) -> Self {
        Self {
            inner: String::new(),
            maximum,
            failed: false,
        }
    }
    fn into_string(self) -> String {
        if self.failed {
            String::new()
        } else {
            self.inner
        }
    }
}
impl fmt::Write for BoundedText {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let Some(next) = self.inner.len().checked_add(value.len()) else {
            self.failed = true;
            return Err(fmt::Error);
        };
        if next > self.maximum || self.inner.try_reserve(value.len()).is_err() {
            self.failed = true;
            return Err(fmt::Error);
        }
        self.inner.push_str(value);
        Ok(())
    }
}
fn bounded_event_queue(requested: usize) -> (usize, VecDeque<SoranetPrivacyEventV1>) {
    let capacity = requested.clamp(1, PRIVACY_EVENT_BUFFER_MAX_CAPACITY_V1);
    let mut events = VecDeque::new();
    if events.try_reserve_exact(capacity).is_err() {
        return (0, events);
    }
    (capacity, events)
}
fn drain_event_ndjson(events: &mut VecDeque<SoranetPrivacyEventV1>) -> String {
    let mut body = String::new();
    for _ in 0..PRIVACY_RESPONSE_MAX_LINES {
        let Some(event) = events.pop_front() else {
            break;
        };
        let line = match json::to_json_bounded(&event, PRIVACY_EVENT_JSON_MAX_BYTES_V1) {
            Ok(line) => line,
            Err(error) => {
                warn!(%error, "failed to serialise bounded privacy event");
                continue;
            }
        };
        let additional = line.len().saturating_add(1);
        if body.len().saturating_add(additional) > PRIVACY_RESPONSE_MAX_BYTES
            || body.try_reserve(additional).is_err()
        {
            events.push_front(event);
            break;
        }
        body.push_str(&line);
        body.push('\n');
    }
    body
}
fn recover_privacy_lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
/// Aggregator configuration knobs used by the privacy telemetry layer.
#[derive(Debug, Clone, Copy)]
pub struct PrivacyConfig {
    /// Bucket duration in seconds.
    pub bucket_secs: u64,
    /// Minimum accepted handshakes required before flushing a bucket.
    pub min_handshakes: u64,
    /// Buckets to delay before flushing partially complete buckets.
    pub flush_delay_buckets: u64,
    /// Forced flush interval even when handshakes are below threshold.
    pub force_flush_buckets: u64,
    /// Capacity of the event buffer.
    pub event_buffer_capacity: usize,
}
impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            bucket_secs: 60,
            min_handshakes: 12,
            flush_delay_buckets: 1,
            force_flush_buckets: 6,
            event_buffer_capacity: 4_096,
        }
    }
}
/// Reasons why a handshake was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    Pow,
    Timeout,
    Downgrade,
    Other,
}
/// Throttle scopes tracked across buckets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThrottleScope {
    Congestion,
    Cooldown,
    Emergency,
    RemoteQuota,
}
impl From<RejectReason> for SoranetPrivacyHandshakeFailureV1 {
    fn from(reason: RejectReason) -> Self {
        match reason {
            RejectReason::Pow => Self::Pow,
            RejectReason::Timeout => Self::Timeout,
            RejectReason::Downgrade => Self::Downgrade,
            RejectReason::Other => Self::Other,
        }
    }
}
impl From<ThrottleScope> for SoranetPrivacyThrottleScopeV1 {
    fn from(scope: ThrottleScope) -> Self {
        match scope {
            ThrottleScope::Congestion => Self::Congestion,
            ThrottleScope::Cooldown => Self::Cooldown,
            ThrottleScope::Emergency => Self::Emergency,
            ThrottleScope::RemoteQuota => Self::RemoteQuota,
        }
    }
}
/// Bounded, redacted observations for live collectors. Never retain exact session measurements.
pub struct PrivacyEventBuffer {
    max_events: usize,
    events: Mutex<LiveEvents>,
}
struct LiveEvents {
    minute: u64,
    pending: VecDeque<SoranetPrivacyEventV1>,
}
impl LiveEvents {
    fn advance(&mut self, minute: u64) {
        if minute > self.minute || clock_moved_back(self.minute, minute) {
            self.pending.clear();
            self.minute = minute;
        }
    }
}
/// Whether an observation in window `now` shows that the wall clock was set back.
///
/// Observations race for the lock, so one from the window before is only late.
/// An older one means that `latest` came from a clock that ran ahead. Waiting
/// for the clock to reach it again could silence the relay for years.
///
/// Collection then restarts at `now` and drops what is still open. Every
/// observation still counts in at most one release, and every release still has
/// to reach its own threshold, also when a window number appears again.
fn clock_moved_back(latest: u64, now: u64) -> bool {
    now.saturating_add(1) < latest
}

/// Local ordering only. Group identical redacted observations without retaining arrival order.
fn event_order(event: &SoranetPrivacyEventV1) -> (SoranetPrivacyModeV1, u8, u128) {
    use SoranetPrivacyEventKindV1 as Kind;
    let (kind, field) = match event.kind {
        Kind::HandshakeSuccess(_) => (0, 0),
        Kind::HandshakeFailure(failure) => (
            1,
            u128::from(failure.reason as u8) << 8
                | u128::from(failure.pow_reason.map_or(0, |value| value as u8)),
        ),
        Kind::Throttle(throttle) => (2, u128::from(throttle.scope as u8)),
        Kind::ActiveSample(sample) => (3, u128::from(sample.active_circuits)),
        Kind::VerifiedBytes(proof) => (4, proof.bytes),
        Kind::GarAbuseCategory(_) => (5, 0),
    };
    (event.mode, kind, field)
}
/// Bounded downgrade buffer used for orchestrator proxy remediation hooks.
pub struct ProxyPolicyEventBuffer {
    max_events: usize,
    events: Mutex<VecDeque<SoranetPrivacyEventV1>>,
}
impl PrivacyEventBuffer {
    /// Construct a new buffer retaining up to `max_events` entries.
    pub fn new(max_events: usize) -> Self {
        let (capacity, events) = bounded_event_queue(max_events);
        Self {
            max_events: capacity,
            events: Mutex::new(LiveEvents {
                minute: 0,
                pending: events,
            }),
        }
    }
    /// Queue a success without handshake timing or per-session active counts.
    pub fn record_handshake_success(
        &self,
        mode: SoranetPrivacyModeV1,
        when: SystemTime,
        _rtt_ms: Option<u64>,
        _active_after: Option<u64>,
    ) {
        let event = SoranetPrivacyEventV1 {
            timestamp_unix: unix_seconds(when),
            kind: SoranetPrivacyEventKindV1::HandshakeSuccess(
                SoranetPrivacyEventHandshakeSuccessV1 {
                    rtt_ms: None,
                    active_circuits_after: None,
                },
            ),
            mode,
        };
        self.push(event);
    }
    /// Queue only canonical failure classifications. They never qualify a release.
    pub fn record_handshake_failure(
        &self,
        mode: SoranetPrivacyModeV1,
        when: SystemTime,
        reason: SoranetPrivacyHandshakeFailureV1,
        pow_reason: Option<SoranetPowFailureReasonV1>,
        _rtt_ms: Option<u64>,
    ) {
        let payload = SoranetPrivacyEventHandshakeFailureV1 {
            reason,
            pow_reason,
            rtt_ms: None,
        };
        if !payload.has_canonical_reason() {
            return;
        }
        let event = SoranetPrivacyEventV1 {
            timestamp_unix: unix_seconds(when),
            kind: SoranetPrivacyEventKindV1::HandshakeFailure(payload),
            mode,
        };
        self.push(event);
    }
    /// Queue one throttle observation for its fixed scope.
    pub fn record_throttle(
        &self,
        mode: SoranetPrivacyModeV1,
        when: SystemTime,
        scope: SoranetPrivacyThrottleScopeV1,
    ) {
        let event = SoranetPrivacyEventV1 {
            timestamp_unix: unix_seconds(when),
            kind: SoranetPrivacyEventKindV1::Throttle(SoranetPrivacyEventThrottleV1 { scope }),
            mode,
        };
        self.push(event);
    }
    /// Queue an active count rounded down to a multiple of four.
    pub fn record_active_sample(
        &self,
        mode: SoranetPrivacyModeV1,
        when: SystemTime,
        active_circuits: u64,
    ) {
        let event = SoranetPrivacyEventV1 {
            timestamp_unix: unix_seconds(when),
            kind: SoranetPrivacyEventKindV1::ActiveSample(SoranetPrivacyEventActiveSampleV1 {
                active_circuits: active_circuits / ACTIVE_QUANTUM * ACTIVE_QUANTUM,
            }),
            mode,
        };
        self.push(event);
    }
    /// Queue only whole MiB from an individual measurement.
    pub fn record_verified_bytes(&self, mode: SoranetPrivacyModeV1, when: SystemTime, bytes: u128) {
        let bytes = bytes / BYTE_QUANTUM * BYTE_QUANTUM;
        if bytes == 0 {
            return;
        }
        let event = SoranetPrivacyEventV1 {
            timestamp_unix: unix_seconds(when),
            kind: SoranetPrivacyEventKindV1::VerifiedBytes(SoranetPrivacyEventVerifiedBytesV1 {
                bytes,
            }),
            mode,
        };
        self.push(event);
    }
    /// GAR reports contribute only to the aggregate counter. V1 event payloads require a
    /// stable, dictionary-searchable category hash, so no GAR observation enters this feed.
    pub fn record_gar_category(
        &self,
        _mode: SoranetPrivacyModeV1,
        _when: SystemTime,
        _label: &str,
    ) {
    }

    /// Emit whole groups within the current minute. Expire leftovers at rollover so a
    /// later poll cannot link them to an already finalized collection window.
    pub fn drain_ndjson(&self) -> String {
        self.drain_at(SystemTime::now())
    }

    fn drain_at(&self, now: SystemTime) -> String {
        let minute = bucket_index(now, EVENT_WINDOW_SECS);
        let mut guard = recover_privacy_lock(&self.events);
        guard.advance(minute);
        if minute != guard.minute || guard.pending.len() < EVENT_GROUP_SIZE {
            return String::new();
        }
        let mut body = String::new();
        let events = guard.pending.make_contiguous();
        events.sort_unstable_by_key(event_order);
        let mut remaining = PRIVACY_RESPONSE_MAX_LINES;
        let mut keep = 0;
        let mut start = 0;
        // Every release needs a fresh group of successful handshakes in the same mode.
        // Event types and values are also thresholded, including typed PoW reasons.
        let mut eligible_mode = None;
        while start < events.len() {
            let event = events[start];
            let mut end = start + 1;
            while end < events.len() && events[end] == event {
                end += 1;
            }
            let count = end - start;
            let success = matches!(event.kind, SoranetPrivacyEventKindV1::HandshakeSuccess(_));
            let mut released = 0;
            if (success || eligible_mode == Some(event.mode))
                && count.min(remaining) >= EVENT_GROUP_SIZE
            {
                let Ok(line) = json::to_json_bounded(&event, PRIVACY_EVENT_JSON_MAX_BYTES_V1)
                else {
                    guard.pending.clear();
                    return String::new();
                };
                let fits = (PRIVACY_RESPONSE_MAX_BYTES - body.len()) / (line.len() + 1);
                released = count.min(remaining).min(fits) / EVENT_GROUP_SIZE * EVENT_GROUP_SIZE;
                if success && released > 0 {
                    eligible_mode = Some(event.mode);
                }
                remaining -= released;
                if body.try_reserve((line.len() + 1) * released).is_err() {
                    guard.pending.clear();
                    return String::new();
                }
                for _ in 0..released {
                    body.push_str(&line);
                    body.push('\n');
                }
            }
            events.copy_within(start + released..end, keep);
            keep += count - released;
            start = end;
        }
        guard.pending.truncate(keep);
        body
    }
    /// Return the local queue length. Never include this in public metrics.
    pub fn queue_depth(&self) -> usize {
        recover_privacy_lock(&self.events).pending.len()
    }
    fn push(&self, mut event: SoranetPrivacyEventV1) {
        let minute = event.timestamp_unix / EVENT_WINDOW_SECS;
        event.timestamp_unix = minute * EVENT_WINDOW_SECS;
        let mut guard = recover_privacy_lock(&self.events);
        guard.advance(minute);
        if minute != guard.minute || self.max_events == 0 {
            return;
        }
        if guard.pending.len() == self.max_events {
            guard.pending.pop_front();
        }
        guard.pending.push_back(event);
    }
}
impl ProxyPolicyEventBuffer {
    /// Construct a downgrade buffer retaining up to `max_events` entries.
    pub fn new(max_events: usize) -> Self {
        let (capacity, events) = bounded_event_queue(max_events);
        Self {
            max_events: capacity,
            events: Mutex::new(events),
        }
    }
    /// Preserve multiplicity for remediation, which uses receipt time to decide when to act.
    pub fn record_downgrade(&self, mode: SoranetPrivacyModeV1, when: SystemTime) {
        let event = SoranetPrivacyEventV1 {
            timestamp_unix: bucket_index(when, EVENT_WINDOW_SECS) * EVENT_WINDOW_SECS,
            kind: SoranetPrivacyEventKindV1::HandshakeFailure(
                SoranetPrivacyEventHandshakeFailureV1 {
                    reason: SoranetPrivacyHandshakeFailureV1::Downgrade,
                    pow_reason: None,
                    rtt_ms: None,
                },
            ),
            mode,
        };
        let mut guard = recover_privacy_lock(&self.events);
        if self.max_events == 0 {
            return;
        }
        if guard.len() == self.max_events {
            guard.pop_front();
        }
        guard.push_back(event);
    }
    /// Drain buffered downgrade events as NDJSON body.
    pub fn drain_ndjson(&self) -> String {
        let mut guard = recover_privacy_lock(&self.events);
        drain_event_ndjson(&mut guard)
    }
    /// Current number of downgrade events awaiting proxy remediation.
    pub fn queue_depth(&self) -> usize {
        let guard = recover_privacy_lock(&self.events);
        guard.len()
    }
}
/// Aggregates privacy-aware counters for a relay instance.
pub struct PrivacyAggregator {
    config: PrivacyConfig,
    state: Mutex<PrivacyState>,
}
/// Tracks the open buckets and what the closed ones have released.
#[derive(Debug, Default)]
struct PrivacyState {
    open: BTreeMap<u64, BucketStats>,
    prometheus: PrometheusState,
    finalized_through: Option<u64>,
}
/// What a closed bucket releases. It is added to the exported state and not retained.
#[derive(Debug, Default)]
struct BucketSummary {
    handshake_success: u64,
    handshake_pow_rejects: u64,
    handshake_downgrades: u64,
    handshake_timeouts: u64,
    handshake_other_failures: u64,
    capacity_rejects: u64,
    throttle_congestion: u64,
    throttle_cooldown: u64,
    throttle_emergency: u64,
    throttle_remote: u64,
    cooldown_millis_sum: u128,
    cooldown_count: u64,
    active_avg: Option<u64>,
    active_max: Option<u64>,
    bytes_verified: u128,
    rtt_percentiles: Vec<(String, u64)>,
    gar_reports: u64,
    suppressed: bool,
}
/// Lifetime counters and latest-bucket gauges exported with fixed label sets.
#[derive(Debug, Default)]
struct PrometheusState {
    latest_bucket: Option<u64>,
    latest_suppressed: bool,
    suppression_total: u64,
    handshake_success: u64,
    handshake_pow_rejects: u64,
    handshake_downgrades: u64,
    handshake_timeouts: u64,
    handshake_other_failures: u64,
    capacity_rejects: u64,
    throttle_congestion: u64,
    throttle_cooldown: u64,
    throttle_emergency: u64,
    throttle_remote: u64,
    cooldown_millis_sum: u128,
    cooldown_count: u64,
    bytes_verified: u128,
    gar_reports: u64,
    latest_active_avg: Option<u64>,
    latest_active_max: Option<u64>,
    latest_rtt_millis: [u64; 3],
}
/// Running bucket statistics before completion.
#[derive(Debug, Default)]
struct BucketStats {
    handshake_success: u64,
    handshake_pow_rejects: u64,
    handshake_downgrades: u64,
    handshake_timeouts: u64,
    handshake_other_failures: u64,
    capacity_rejects: u64,
    throttle_congestion: u64,
    throttle_cooldown: u64,
    throttle_emergency: u64,
    throttle_remote: u64,
    throttle_cooldown_sum_millis: u128,
    throttle_cooldown_count: u64,
    rtt: LatencyHistogram,
    active: ActiveAccumulator,
    bytes_verified: u128,
    byte_samples: u64,
    gar_reports: u64,
}
/// Histogram accumulator for RTT measurements.
#[derive(Debug, Default)]
struct LatencyHistogram {
    buckets: [u64; RTT_BUCKET_BOUNDS_MS.len() + 1],
    total: u64,
}
impl LatencyHistogram {
    fn observe(&mut self, millis: u64) {
        let idx = RTT_BUCKET_BOUNDS_MS
            .iter()
            .position(|bound| millis <= *bound)
            .unwrap_or(RTT_BUCKET_BOUNDS_MS.len());
        self.buckets[idx] = self.buckets[idx].saturating_add(1);
        self.total = self.total.saturating_add(1);
    }
    fn percentiles(&self) -> Vec<(String, u64)> {
        if self.total == 0 {
            return Vec::new();
        }
        let mut result = Vec::with_capacity(RTT_PERCENTILES.len());
        for percentile in RTT_PERCENTILES {
            let rank = ((*percentile * self.total as f64).ceil() as u64).max(1);
            let mut cumulative = 0u64;
            let mut value = RTT_BUCKET_BOUNDS_MS
                .last()
                .copied()
                .unwrap_or_default()
                .max(1);
            for (idx, count) in self.buckets.iter().copied().enumerate() {
                cumulative = cumulative.saturating_add(count);
                if cumulative >= rank {
                    value = if idx < RTT_BUCKET_BOUNDS_MS.len() {
                        RTT_BUCKET_BOUNDS_MS[idx]
                    } else {
                        RTT_BUCKET_BOUNDS_MS
                            .last()
                            .map(|bound| bound.saturating_add(1_000))
                            .unwrap_or(1_000)
                    };
                    break;
                }
            }
            let label = format!("p{}", (percentile * 100.0) as u32);
            result.push((label, value));
        }
        result
    }
}
/// Accumulator for active circuit counts.
#[derive(Debug, Default)]
struct ActiveAccumulator {
    total: u128,
    samples: u64,
    max: u64,
}
impl ActiveAccumulator {
    fn record(&mut self, value: u64) {
        self.total = self.total.saturating_add(u128::from(value));
        self.samples = self.samples.saturating_add(1);
        if value > self.max {
            self.max = value;
        }
    }
    fn summary(&self, minimum: u64) -> (Option<u64>, Option<u64>) {
        if self.samples < minimum {
            return (None, None);
        }
        let avg = u64::try_from(self.total / u128::from(self.samples)).unwrap_or(u64::MAX);
        (
            Some(avg / ACTIVE_QUANTUM * ACTIVE_QUANTUM),
            Some(self.max / ACTIVE_QUANTUM * ACTIVE_QUANTUM),
        )
    }
}
impl PrometheusState {
    fn record(&mut self, bucket_idx: u64, stats: &BucketSummary) {
        if stats.suppressed {
            self.suppression_total = self.suppression_total.saturating_add(1);
        } else {
            self.handshake_success = self
                .handshake_success
                .saturating_add(stats.handshake_success);
            self.handshake_pow_rejects = self
                .handshake_pow_rejects
                .saturating_add(stats.handshake_pow_rejects);
            self.handshake_downgrades = self
                .handshake_downgrades
                .saturating_add(stats.handshake_downgrades);
            self.handshake_timeouts = self
                .handshake_timeouts
                .saturating_add(stats.handshake_timeouts);
            self.handshake_other_failures = self
                .handshake_other_failures
                .saturating_add(stats.handshake_other_failures);
            self.capacity_rejects = self.capacity_rejects.saturating_add(stats.capacity_rejects);
            self.throttle_congestion = self
                .throttle_congestion
                .saturating_add(stats.throttle_congestion);
            self.throttle_cooldown = self
                .throttle_cooldown
                .saturating_add(stats.throttle_cooldown);
            self.throttle_emergency = self
                .throttle_emergency
                .saturating_add(stats.throttle_emergency);
            self.throttle_remote = self.throttle_remote.saturating_add(stats.throttle_remote);
            self.cooldown_millis_sum = self
                .cooldown_millis_sum
                .saturating_add(stats.cooldown_millis_sum);
            self.cooldown_count = self.cooldown_count.saturating_add(stats.cooldown_count);
            self.bytes_verified = self.bytes_verified.saturating_add(stats.bytes_verified);
            self.gar_reports = self.gar_reports.saturating_add(stats.gar_reports);
        }
        if self.latest_bucket.is_some_and(|latest| bucket_idx < latest) {
            return;
        }
        self.latest_bucket = Some(bucket_idx);
        self.latest_suppressed = stats.suppressed;
        self.latest_active_avg = (!stats.suppressed).then_some(stats.active_avg).flatten();
        self.latest_active_max = (!stats.suppressed).then_some(stats.active_max).flatten();
        self.latest_rtt_millis = [0; 3];
        if !stats.suppressed {
            for (label, value) in &stats.rtt_percentiles {
                let index = match label.as_str() {
                    "p50" => Some(0),
                    "p90" => Some(1),
                    "p99" => Some(2),
                    _ => None,
                };
                if let Some(index) = index {
                    self.latest_rtt_millis[index] = *value;
                }
            }
        }
    }
    fn render_prometheus(&self, output: &mut impl fmt::Write, mode: RelayMode, bucket_secs: u64) {
        let Some(latest_bucket) = self.latest_bucket else {
            return;
        };
        let mode = mode.as_label();
        let latest_bucket_start = latest_bucket.saturating_mul(bucket_secs);
        let _ = writeln!(
            output,
            "soranet_privacy_latest_bucket_start_unixtime{{mode=\"{mode}\"}} {latest_bucket_start}"
        );
        let _ = writeln!(
            output,
            "soranet_privacy_bucket_suppressed{{mode=\"{mode}\"}} {}",
            u8::from(self.latest_suppressed)
        );
        if self.suppression_total > 0 {
            let _ = writeln!(
                output,
                "soranet_privacy_suppression_total{{mode=\"{mode}\",reason=\"insufficient_contributors\"}} {}",
                self.suppression_total
            );
        }
        let mut emit_event = |kind: &str, value: u64| {
            if value == 0 {
                return;
            }
            let _ = writeln!(
                output,
                "soranet_privacy_circuit_events_total{{mode=\"{mode}\",kind=\"{kind}\"}} {value}"
            );
        };
        emit_event("accepted", self.handshake_success);
        emit_event("pow_rejected", self.handshake_pow_rejects);
        emit_event("downgrade", self.handshake_downgrades);
        emit_event("timeout", self.handshake_timeouts);
        emit_event("other_failure", self.handshake_other_failures);
        emit_event("capacity_reject", self.capacity_rejects);
        let throttles = [
            ("congestion", self.throttle_congestion),
            ("cooldown", self.throttle_cooldown),
            ("emergency", self.throttle_emergency),
            ("remote_quota", self.throttle_remote),
        ];
        for (scope, value) in throttles {
            if value == 0 {
                continue;
            }
            let _ = writeln!(
                output,
                "soranet_privacy_throttles_total{{mode=\"{mode}\",scope=\"{scope}\"}} {value}"
            );
        }
        if self.cooldown_count > 0 {
            let _ = writeln!(
                output,
                "soranet_privacy_throttle_cooldown_millis_sum{{mode=\"{mode}\"}} {}",
                self.cooldown_millis_sum
            );
            let _ = writeln!(
                output,
                "soranet_privacy_throttle_cooldown_millis_count{{mode=\"{mode}\"}} {}",
                self.cooldown_count
            );
        }
        let _ = writeln!(
            output,
            "soranet_privacy_active_circuits_avg{{mode=\"{mode}\"}} {}",
            self.latest_active_avg.unwrap_or(0)
        );
        let _ = writeln!(
            output,
            "soranet_privacy_active_circuits_max{{mode=\"{mode}\"}} {}",
            self.latest_active_max.unwrap_or(0)
        );
        if self.bytes_verified > 0 {
            let _ = writeln!(
                output,
                "soranet_privacy_verified_bytes_total{{mode=\"{mode}\"}} {}",
                self.bytes_verified
            );
        }
        for (percentile, value) in ["p50", "p90", "p99"]
            .into_iter()
            .zip(self.latest_rtt_millis)
        {
            let _ = writeln!(
                output,
                "soranet_privacy_rtt_millis{{mode=\"{mode}\",percentile=\"{percentile}\"}} {value}"
            );
        }
        if self.gar_reports > 0 {
            let _ = writeln!(
                output,
                "soranet_privacy_gar_reports_total{{mode=\"{mode}\"}} {}",
                self.gar_reports
            );
        }
    }
}
impl PrivacyAggregator {
    /// Create a new privacy aggregator using the supplied configuration.
    pub fn new(config: PrivacyConfig) -> Self {
        Self {
            config: normalize_config(config),
            state: Mutex::new(PrivacyState::default()),
        }
    }
    /// Record an accepted circuit handshake.
    pub fn record_circuit_accepted(
        &self,
        when: SystemTime,
        rtt_millis: Option<u64>,
        active_after: Option<u64>,
    ) {
        self.with_bucket(when, |bucket| {
            bucket.record_handshake_success(rtt_millis, active_after);
        });
    }
    /// Record a rejected circuit handshake.
    pub fn record_circuit_rejected(
        &self,
        when: SystemTime,
        reason: RejectReason,
        _rtt_millis: Option<u64>,
    ) {
        self.with_bucket(when, |bucket| {
            bucket.record_handshake_failure(reason);
        });
    }
    /// Record a throttling decision scoped to the supplied category.
    pub fn record_throttle(&self, when: SystemTime, scope: ThrottleScope) {
        self.with_bucket(when, |bucket| bucket.record_throttle(scope));
    }
    /// Record the cooldown associated with a throttle.
    pub fn record_throttle_cooldown(&self, when: SystemTime, cooldown: Duration) {
        if cooldown.is_zero() {
            return;
        }
        self.with_bucket(when, |bucket| bucket.record_throttle_cooldown(cooldown));
    }
    /// Record a capacity rejection originating from congestion limits.
    pub fn record_capacity_reject(&self, when: SystemTime) {
        self.with_bucket(when, BucketStats::record_capacity_reject);
    }
    /// Record an instantaneous snapshot of active circuits outside handshake paths.
    pub fn record_active_sample(&self, when: SystemTime, active_circuits: u64) {
        self.with_bucket(when, |bucket| bucket.record_active_sample(active_circuits));
    }
    /// Record the amount of verified bytes relayed by anonymity circuits.
    pub fn record_verified_bytes(&self, when: SystemTime, bytes: u128) {
        if bytes == 0 {
            return;
        }
        self.with_bucket(when, |bucket| bucket.record_verified_bytes(bytes));
    }
    /// Count a valid GAR report without retaining its category or any stable hash.
    pub fn record_gar_category(&self, when: SystemTime, category: &str) {
        if is_canonical_gar_category_v1(category) {
            self.with_bucket(when, |bucket| {
                bucket.gar_reports = bucket.gar_reports.saturating_add(1);
            });
        }
    }
    /// Render Prometheus metrics for completed buckets as of the supplied timestamp.
    pub fn render_prometheus(&self, mode: RelayMode, now: SystemTime) -> String {
        let bucket_secs = self.config.bucket_secs;
        let mut state = recover_privacy_lock(&self.state);
        let current_idx = bucket_index(now, bucket_secs);
        state.follow_clock(current_idx);
        state.flush_ready(current_idx, &self.config);
        let mut output = BoundedText::new(PRIVACY_PROMETHEUS_MAX_BYTES_V1);
        state
            .prometheus
            .render_prometheus(&mut output, mode, bucket_secs);
        output.into_string()
    }
    fn with_bucket<F>(&self, when: SystemTime, mut update: F)
    where
        F: FnMut(&mut BucketStats),
    {
        let mut state = recover_privacy_lock(&self.state);
        let bucket_idx = bucket_index(when, self.config.bucket_secs);
        state.follow_clock(bucket_idx);
        if state
            .finalized_through
            .is_some_and(|finalized| bucket_idx <= finalized)
        {
            return;
        }
        if !state.open.contains_key(&bucket_idx)
            && state.open.len()
                >= usize::try_from(PRIVACY_MAX_OPEN_BUCKETS_V1).unwrap_or(usize::MAX)
        {
            return;
        }
        let bucket = state.open.entry(bucket_idx).or_default();
        update(bucket);
        state.flush_ready(bucket_idx, &self.config);
    }
}
impl PrivacyState {
    /// Restart collection when the wall clock was set back behind a bucket that
    /// is already final. Released counters stay as they are.
    fn follow_clock(&mut self, current_idx: u64) {
        if self
            .finalized_through
            .is_some_and(|finalized| clock_moved_back(finalized, current_idx))
        {
            warn!("wall clock moved back; restarting privacy collection windows");
            self.open.clear();
            self.finalized_through = None;
            self.prometheus.latest_bucket = None;
        }
    }
    fn flush_ready(&mut self, current_idx: u64, config: &PrivacyConfig) {
        if config.bucket_secs == 0 {
            return;
        }
        let mut ready = Vec::new();
        if ready.try_reserve_exact(self.open.len()).is_err() {
            return;
        }
        for (&bucket_idx, stats) in self.open.iter() {
            let age = current_idx.saturating_sub(bucket_idx);
            let bucket_closed = age > 0;
            let meets_delay = bucket_closed && age >= config.flush_delay_buckets;
            let force_flush = bucket_closed && age >= config.force_flush_buckets;
            if !meets_delay && !force_flush {
                break;
            }
            if meets_delay && stats.handshake_success >= config.min_handshakes {
                ready.push((bucket_idx, false));
            } else if force_flush {
                ready.push((bucket_idx, true));
            }
        }
        for (bucket_idx, suppressed) in ready {
            if let Some(stats) = self.open.remove(&bucket_idx) {
                let summary = stats.into_summary(suppressed, config.min_handshakes);
                self.release(bucket_idx, &summary);
            }
        }
    }
    fn release(&mut self, bucket_idx: u64, summary: &BucketSummary) {
        self.finalized_through = Some(
            self.finalized_through
                .map_or(bucket_idx, |current| current.max(bucket_idx)),
        );
        self.prometheus.record(bucket_idx, summary);
    }
}
impl BucketStats {
    fn record_handshake_success(&mut self, rtt_millis: Option<u64>, active_after: Option<u64>) {
        self.handshake_success = self.handshake_success.saturating_add(1);
        if let Some(millis) = rtt_millis {
            self.rtt.observe(millis);
        }
        if let Some(active) = active_after {
            self.active.record(active);
        }
    }
    fn record_handshake_failure(&mut self, reason: RejectReason) {
        match reason {
            RejectReason::Pow => {
                self.handshake_pow_rejects = self.handshake_pow_rejects.saturating_add(1);
            }
            RejectReason::Timeout => {
                self.handshake_timeouts = self.handshake_timeouts.saturating_add(1);
            }
            RejectReason::Downgrade => {
                self.handshake_downgrades = self.handshake_downgrades.saturating_add(1);
            }
            RejectReason::Other => {
                self.handshake_other_failures = self.handshake_other_failures.saturating_add(1);
            }
        }
    }
    fn record_throttle(&mut self, scope: ThrottleScope) {
        match scope {
            ThrottleScope::Congestion => {
                self.throttle_congestion = self.throttle_congestion.saturating_add(1);
            }
            ThrottleScope::Cooldown => {
                self.throttle_cooldown = self.throttle_cooldown.saturating_add(1);
            }
            ThrottleScope::Emergency => {
                self.throttle_emergency = self.throttle_emergency.saturating_add(1);
            }
            ThrottleScope::RemoteQuota => {
                self.throttle_remote = self.throttle_remote.saturating_add(1);
            }
        }
    }
    fn record_throttle_cooldown(&mut self, cooldown: Duration) {
        let millis = cooldown.as_millis();
        if millis == 0 {
            return;
        }
        self.throttle_cooldown_sum_millis =
            self.throttle_cooldown_sum_millis.saturating_add(millis);
        self.throttle_cooldown_count = self.throttle_cooldown_count.saturating_add(1);
    }
    fn record_capacity_reject(&mut self) {
        self.capacity_rejects = self.capacity_rejects.saturating_add(1);
    }
    fn record_active_sample(&mut self, sample: u64) {
        self.active.record(sample);
    }
    fn record_verified_bytes(&mut self, bytes: u128) {
        self.bytes_verified = self.bytes_verified.saturating_add(bytes);
        self.byte_samples = self.byte_samples.saturating_add(1);
    }

    fn into_summary(self, suppressed: bool, minimum: u64) -> BucketSummary {
        // An underfilled bucket releases nothing but the fact that it was suppressed.
        if suppressed {
            return BucketSummary {
                suppressed: true,
                ..BucketSummary::default()
            };
        }
        let count = |value: u64| value / minimum * minimum;
        let (active_avg, active_max) = self.active.summary(minimum);
        let rtt_percentiles = if self.rtt.total >= minimum {
            self.rtt.percentiles()
        } else {
            Vec::new()
        };
        let bytes_verified = if self.byte_samples >= minimum {
            self.bytes_verified / BYTE_QUANTUM * BYTE_QUANTUM
        } else {
            0
        };
        // Keep sum and count paired. A partial group would bias the exported mean.
        let (cooldown_millis_sum, cooldown_count) = if self.throttle_cooldown_count >= minimum {
            (
                self.throttle_cooldown_sum_millis / COOLDOWN_QUANTUM_MS * COOLDOWN_QUANTUM_MS,
                self.throttle_cooldown_count,
            )
        } else {
            (0, 0)
        };
        BucketSummary {
            handshake_success: count(self.handshake_success),
            handshake_pow_rejects: count(self.handshake_pow_rejects),
            handshake_downgrades: count(self.handshake_downgrades),
            handshake_timeouts: count(self.handshake_timeouts),
            handshake_other_failures: count(self.handshake_other_failures),
            capacity_rejects: count(self.capacity_rejects),
            throttle_congestion: count(self.throttle_congestion),
            throttle_cooldown: count(self.throttle_cooldown),
            throttle_emergency: count(self.throttle_emergency),
            throttle_remote: count(self.throttle_remote),
            cooldown_millis_sum,
            cooldown_count,
            active_avg,
            active_max,
            bytes_verified,
            rtt_percentiles,
            gar_reports: count(self.gar_reports),
            suppressed: false,
        }
    }
}
fn bucket_index(timestamp: SystemTime, bucket_secs: u64) -> u64 {
    if bucket_secs == 0 {
        return 0;
    }
    timestamp
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() / bucket_secs)
        .unwrap_or(0)
}
fn unix_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}
fn normalize_config(mut config: PrivacyConfig) -> PrivacyConfig {
    if config.min_handshakes == 0 {
        config.min_handshakes = PrivacyConfig::default().min_handshakes;
    }
    if config.bucket_secs == 0 {
        config.bucket_secs = PrivacyConfig::default().bucket_secs;
    }
    if config.event_buffer_capacity == 0 {
        config.event_buffer_capacity = PrivacyConfig::default().event_buffer_capacity;
    }
    config.event_buffer_capacity = config
        .event_buffer_capacity
        .min(PRIVACY_EVENT_BUFFER_MAX_CAPACITY_V1);
    config.flush_delay_buckets = config.flush_delay_buckets.min(PRIVACY_MAX_OPEN_BUCKETS_V1);
    config.force_flush_buckets = config
        .force_flush_buckets
        .clamp(1, PRIVACY_MAX_OPEN_BUCKETS_V1);
    if config.force_flush_buckets < config.flush_delay_buckets {
        config.force_flush_buckets = config.flush_delay_buckets;
    }
    config
}
impl From<&PrivacyTelemetryConfig> for PrivacyConfig {
    fn from(config: &PrivacyTelemetryConfig) -> Self {
        Self {
            bucket_secs: config.bucket_secs,
            min_handshakes: config.min_handshakes,
            flush_delay_buckets: config.flush_delay_buckets,
            force_flush_buckets: config.force_flush_buckets,
            event_buffer_capacity: config.event_buffer_capacity,
        }
    }
}
impl From<PrivacyTelemetryConfig> for PrivacyConfig {
    fn from(config: PrivacyTelemetryConfig) -> Self {
        Self::from(&config)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::GAR_CATEGORY_MAX_BYTES_V1;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    fn poison<T>(mutex: &Mutex<T>) {
        let result = catch_unwind(AssertUnwindSafe(|| {
            let _guard = mutex.lock().expect("unpoisoned fixture mutex");
            panic!("poison observability fixture mutex");
        }));
        assert!(result.is_err());
    }

    fn base_time() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_000)
    }

    #[test]
    fn poisoned_privacy_observability_locks_recover_without_panicking() {
        let mode = SoranetPrivacyModeV1::Entry;
        let when = base_time();

        let events = PrivacyEventBuffer::new(2);
        poison(&events.events);
        events.record_handshake_success(mode, when, None, None);
        assert_eq!(events.queue_depth(), 1);
        assert!(
            events.drain_at(when).is_empty(),
            "a recovered lock must still suppress"
        );

        let proxy = ProxyPolicyEventBuffer::new(2);
        poison(&proxy.events);
        proxy.record_downgrade(mode, when);
        assert_eq!(proxy.queue_depth(), 1);
        assert!(!proxy.drain_ndjson().is_empty());

        let aggregator = PrivacyAggregator::new(PrivacyConfig {
            bucket_secs: 1,
            min_handshakes: 1,
            ..PrivacyConfig::default()
        });
        poison(&aggregator.state);
        aggregator.record_circuit_accepted(when, None, None);
        let output = aggregator.render_prometheus(RelayMode::Entry, when + Duration::from_secs(2));
        assert!(output.contains("soranet_privacy_circuit_events_total"));
    }

    #[test]
    fn renders_metrics_when_threshold_met() {
        let config = PrivacyConfig {
            min_handshakes: 1,
            ..PrivacyConfig::default()
        };
        let bucket_secs = config.bucket_secs.max(1);
        let aggregator = PrivacyAggregator::new(config);
        let bucket_start = base_time();
        aggregator.record_circuit_accepted(bucket_start, Some(42), Some(7));
        aggregator.record_throttle(bucket_start, ThrottleScope::Cooldown);
        aggregator.record_throttle_cooldown(bucket_start, Duration::from_millis(500));
        aggregator.record_verified_bytes(bucket_start, BYTE_QUANTUM + 1_024);
        aggregator.record_gar_category(bucket_start, "abuse.spam");
        aggregator.record_active_sample(bucket_start, 9);
        let render_time = bucket_start + Duration::from_secs(bucket_secs.saturating_mul(2));
        let output = aggregator.render_prometheus(RelayMode::Entry, render_time);
        assert!(
            output.contains("soranet_privacy_circuit_events_total"),
            "expected handshake counter in metrics: {output}"
        );
        assert!(
            output.contains("soranet_privacy_active_circuits_avg"),
            "expected active circuit average in metrics: {output}"
        );
        assert!(
            output.contains("soranet_privacy_verified_bytes_total"),
            "expected verified bytes counter in metrics: {output}"
        );
        assert!(
            output.contains("soranet_privacy_gar_reports_total"),
            "expected GAR report counter in metrics: {output}"
        );
    }
    #[test]
    fn prometheus_export_has_fixed_labels_cumulative_counters_and_latest_gauges() {
        let aggregator = PrivacyAggregator::new(PrivacyConfig {
            bucket_secs: 60,
            min_handshakes: 1,
            flush_delay_buckets: 1,
            force_flush_buckets: 2,
            ..PrivacyConfig::default()
        });
        let first = UNIX_EPOCH + Duration::from_secs(120);
        aggregator.record_circuit_accepted(first, Some(25), Some(4));
        aggregator.record_throttle(first, ThrottleScope::Emergency);
        aggregator.record_gar_category(first, "first-category");
        let first_render =
            aggregator.render_prometheus(RelayMode::Entry, first + Duration::from_secs(60));
        assert!(
            first_render
                .contains("soranet_privacy_latest_bucket_start_unixtime{mode=\"entry\"} 120")
        );

        let second = first + Duration::from_secs(60);
        aggregator.record_circuit_accepted(second, Some(50), Some(9));
        aggregator.record_throttle(second, ThrottleScope::Emergency);
        aggregator.record_gar_category(second, "rotated-category");
        let output =
            aggregator.render_prometheus(RelayMode::Entry, second + Duration::from_secs(60));
        assert!(
            output.contains(
                "soranet_privacy_circuit_events_total{mode=\"entry\",kind=\"accepted\"} 2"
            )
        );
        assert!(
            output
                .contains("soranet_privacy_throttles_total{mode=\"entry\",scope=\"emergency\"} 2")
        );
        assert!(output.contains("soranet_privacy_gar_reports_total{mode=\"entry\"} 2"));
        assert!(
            output.contains("soranet_privacy_latest_bucket_start_unixtime{mode=\"entry\"} 180")
        );
        assert!(output.contains("soranet_privacy_active_circuits_max{mode=\"entry\"} 8"));
        assert!(!output.contains("bucket_start=\""));
        assert!(!output.contains("category_hash=\""));
        assert!(!output.contains("first-category"));
        assert!(!output.contains("rotated-category"));
        assert_eq!(
            output
                .lines()
                .filter(|line| line.starts_with("soranet_privacy_rtt_millis{"))
                .count(),
            3,
            "RTT export must remain limited to fixed p50/p90/p99 series"
        );
        assert_eq!(
            aggregator.render_prometheus(RelayMode::Entry, second + Duration::from_secs(60)),
            output,
            "scraping must not count completed buckets again"
        );
        aggregator.record_circuit_accepted(first, None, None);
        assert_eq!(
            aggregator.render_prometheus(RelayMode::Entry, second + Duration::from_secs(60)),
            output,
            "late events must not reopen and recount a finalized bucket"
        );
    }
    #[test]
    fn metrics_follow_a_clock_that_is_set_back() {
        let aggregator = PrivacyAggregator::new(PrivacyConfig {
            bucket_secs: 60,
            min_handshakes: 1,
            flush_delay_buckets: 1,
            force_flush_buckets: 2,
            ..PrivacyConfig::default()
        });
        let minute = Duration::from_secs(60);
        let accepted = |output: &str, count: u64| {
            output.contains(&format!(
                "soranet_privacy_circuit_events_total{{mode=\"entry\",kind=\"accepted\"}} {count}\n"
            ))
        };
        let ahead = UNIX_EPOCH + Duration::from_secs(30 * 24 * 60 * 60);
        aggregator.record_circuit_accepted(ahead, None, None);
        aggregator.record_circuit_accepted(ahead + minute, None, None);
        let output = aggregator.render_prometheus(RelayMode::Entry, ahead + minute);
        assert!(accepted(&output, 1), "{output}");

        let now = UNIX_EPOCH + Duration::from_secs(120);
        aggregator.record_circuit_accepted(now, None, None);
        aggregator.record_circuit_accepted(now + minute, None, None);
        let output = aggregator.render_prometheus(RelayMode::Entry, now + 2 * minute);
        assert!(
            accepted(&output, 3),
            "both new buckets count, the one left open by the wrong clock does not: {output}"
        );
        assert!(
            output.contains("soranet_privacy_latest_bucket_start_unixtime{mode=\"entry\"} 180")
        );
    }
    #[test]
    fn renders_emergency_scope_metric() {
        let config = PrivacyConfig {
            min_handshakes: 1,
            ..PrivacyConfig::default()
        };
        let bucket_secs = config.bucket_secs.max(1);
        let aggregator = PrivacyAggregator::new(config);
        let bucket_start = base_time();
        aggregator.record_circuit_accepted(bucket_start, None, None);
        aggregator.record_throttle(bucket_start, ThrottleScope::Emergency);
        let render_time = bucket_start + Duration::from_secs(bucket_secs.saturating_mul(2));
        let output = aggregator.render_prometheus(RelayMode::Middle, render_time);
        assert!(
            output.contains("scope=\"emergency\""),
            "expected emergency throttle scope in metrics: {output}"
        );
    }
    #[test]
    fn suppressed_bucket_emits_marker() {
        let config = PrivacyConfig {
            min_handshakes: 5,
            flush_delay_buckets: 1,
            force_flush_buckets: 1,
            ..PrivacyConfig::default()
        };
        let bucket_secs = config.bucket_secs.max(1);
        let aggregator = PrivacyAggregator::new(config);
        let bucket_start = base_time();
        aggregator.record_circuit_accepted(bucket_start, Some(5), None);
        let render_time = bucket_start + Duration::from_secs(bucket_secs.saturating_mul(2));
        let output = aggregator.render_prometheus(RelayMode::Exit, render_time);
        assert!(
            output.contains("soranet_privacy_bucket_suppressed"),
            "expected suppressed marker in metrics: {output}"
        );
        assert!(
            !output.contains("soranet_privacy_circuit_events_total"),
            "suppressed bucket should not expose counters: {output}"
        );
    }
    #[test]
    fn current_bucket_never_flushes_or_reopens_when_delay_is_zero() {
        let aggregator = PrivacyAggregator::new(PrivacyConfig {
            bucket_secs: 60,
            min_handshakes: 1,
            flush_delay_buckets: 0,
            force_flush_buckets: 1,
            ..PrivacyConfig::default()
        });
        let bucket_start = UNIX_EPOCH + Duration::from_secs(120);
        aggregator.record_circuit_accepted(bucket_start, None, None);
        assert!(
            aggregator
                .render_prometheus(RelayMode::Entry, bucket_start + Duration::from_secs(59))
                .is_empty(),
            "an open current bucket must not emit"
        );
        aggregator.record_circuit_accepted(bucket_start + Duration::from_secs(30), None, None);
        let output =
            aggregator.render_prometheus(RelayMode::Entry, bucket_start + Duration::from_secs(60));
        assert!(
            output.contains("kind=\"accepted\"} 2"),
            "the closed bucket must emit once with both contributions: {output}"
        );
    }
    #[test]
    fn event_buffer_releases_only_fresh_redacted_groups_in_canonical_order() {
        let buffer = PrivacyEventBuffer::new(128);
        let mode = SoranetPrivacyModeV1::Entry;
        let when = base_time();
        buffer.record_handshake_failure(
            mode,
            when,
            SoranetPrivacyHandshakeFailureV1::Pow,
            None,
            None,
        );
        buffer.record_handshake_failure(
            mode,
            when,
            SoranetPrivacyHandshakeFailureV1::Timeout,
            Some(SoranetPowFailureReasonV1::ClockError),
            None,
        );
        assert_eq!(
            buffer.queue_depth(),
            0,
            "drop non-canonical failure reasons"
        );
        for _ in 0..EVENT_GROUP_SIZE {
            buffer.record_throttle(mode, when, SoranetPrivacyThrottleScopeV1::Emergency);
            buffer.record_active_sample(mode, when, 19);
            buffer.record_verified_bytes(mode, when, BYTE_QUANTUM + 1_234);
            buffer.record_gar_category(mode, when, "policy.secret");
            buffer.record_handshake_failure(
                mode,
                when,
                SoranetPrivacyHandshakeFailureV1::Pow,
                Some(SoranetPowFailureReasonV1::SignatureInvalid),
                Some(123),
            );
            buffer.record_handshake_success(SoranetPrivacyModeV1::Exit, when, None, None);
        }
        buffer.record_throttle(mode, when, SoranetPrivacyThrottleScopeV1::Congestion);
        for _ in 1..EVENT_GROUP_SIZE {
            buffer.record_handshake_success(mode, when, Some(73), Some(21));
        }
        let exit = buffer.drain_at(when);
        assert_eq!(exit.lines().count(), EVENT_GROUP_SIZE);
        assert!(!exit.contains("entry"), "modes cannot qualify each other");
        assert!(buffer.drain_at(when).is_empty());
        buffer.record_handshake_success(mode, when + Duration::from_secs(1), Some(74), Some(22));
        let body = buffer.drain_at(when + Duration::from_secs(1));
        let events: Vec<_> = body
            .lines()
            .map(|line| json::from_str::<SoranetPrivacyEventV1>(line).expect("valid typed NDJSON"))
            .collect();
        assert_eq!(events.len(), 5 * EVENT_GROUP_SIZE);
        assert!(
            events
                .iter()
                .all(|event| event.timestamp_unix == 960 && event.mode == mode)
        );
        assert!(events.is_sorted_by_key(event_order));
        for event in &events {
            match event.kind {
                SoranetPrivacyEventKindV1::HandshakeSuccess(data) => {
                    assert_eq!(data.rtt_ms, None);
                    assert_eq!(data.active_circuits_after, None);
                }
                SoranetPrivacyEventKindV1::HandshakeFailure(data) => {
                    assert_eq!(data.rtt_ms, None);
                    assert_eq!(
                        data.pow_reason,
                        Some(SoranetPowFailureReasonV1::SignatureInvalid)
                    );
                }
                SoranetPrivacyEventKindV1::ActiveSample(data) => {
                    assert_eq!(data.active_circuits, 16)
                }
                SoranetPrivacyEventKindV1::VerifiedBytes(data) => {
                    assert_eq!(data.bytes, BYTE_QUANTUM)
                }
                SoranetPrivacyEventKindV1::Throttle(data) => {
                    assert_eq!(data.scope, SoranetPrivacyThrottleScopeV1::Emergency)
                }
                SoranetPrivacyEventKindV1::GarAbuseCategory(_) => panic!("category disclosure"),
            }
        }
        assert_eq!(buffer.queue_depth(), 1, "the singleton scope is suppressed");
        assert!(buffer.drain_at(when).is_empty());
        for _ in 1..EVENT_GROUP_SIZE {
            buffer.record_throttle(mode, when, SoranetPrivacyThrottleScopeV1::Congestion);
        }
        assert!(
            buffer.drain_at(when).is_empty(),
            "cannot reuse a released group"
        );
        assert!(buffer.drain_at(when + Duration::from_secs(60)).is_empty());
        buffer.record_handshake_success(mode, when, None, None);
        assert_eq!(buffer.queue_depth(), 0, "expired windows cannot reopen");
    }

    #[test]
    fn event_buffer_follows_a_clock_that_is_set_back() {
        let mode = SoranetPrivacyModeV1::Entry;
        let buffer = PrivacyEventBuffer::new(64);
        let now = base_time();
        let ahead = now + Duration::from_secs(30 * 24 * 60 * 60);
        for _ in 0..EVENT_GROUP_SIZE {
            buffer.record_handshake_success(mode, ahead, None, None);
        }
        for _ in 1..EVENT_GROUP_SIZE {
            buffer.record_handshake_success(mode, now, None, None);
        }
        assert!(
            buffer.drain_at(now).is_empty(),
            "events from the wrong clock cannot complete a group"
        );
        buffer.record_handshake_success(mode, now, None, None);
        let body = buffer.drain_at(now);
        assert_eq!(body.lines().count(), EVENT_GROUP_SIZE);
        for line in body.lines() {
            let event: SoranetPrivacyEventV1 = json::from_str(line).expect("typed event");
            assert_eq!(
                event.timestamp_unix,
                unix_seconds(now) / EVENT_WINDOW_SECS * EVENT_WINDOW_SECS
            );
        }
    }

    #[test]
    fn event_capacity_smaller_than_a_group_never_releases() {
        let buffer = PrivacyEventBuffer::new(EVENT_GROUP_SIZE - 1);
        for _ in 0..2 * EVENT_GROUP_SIZE {
            buffer.record_handshake_success(
                SoranetPrivacyModeV1::Entry,
                base_time(),
                Some(7),
                Some(5),
            );
        }
        assert_eq!(buffer.queue_depth(), EVENT_GROUP_SIZE - 1);
        assert!(buffer.drain_at(base_time()).is_empty());
    }

    #[test]
    fn proxy_policy_buffer_emits_typed_downgrades_and_caps_queue() {
        let buffer = ProxyPolicyEventBuffer::new(2);
        let mode = SoranetPrivacyModeV1::Middle;
        let when = base_time();
        buffer.record_downgrade(mode, when);
        buffer.record_downgrade(mode, when + Duration::from_secs(1));
        assert_eq!(buffer.queue_depth(), 2, "queue depth respects capacity");
        let body = buffer.drain_ndjson();
        let lines: Vec<&str> = body.trim_end().split('\n').collect();
        assert_eq!(
            lines.len(),
            2,
            "expected ndjson entries for both downgrades"
        );
        assert!(
            lines
                .iter()
                .all(|line| line.contains("\"reason\":\"downgrade\"")),
            "only typed downgrade events should be emitted: {body}"
        );
        assert!(
            !body.contains("\"detail\""),
            "free-form detail must be absent: {body}"
        );
        assert_eq!(buffer.queue_depth(), 0, "drain must empty queue");
        assert!(
            lines
                .iter()
                .all(|line| line.contains("\"timestamp_unix\":960"))
        );
        buffer.record_downgrade(mode, when);
        buffer.record_downgrade(mode, when + Duration::from_secs(60));
        buffer.record_downgrade(mode, when + Duration::from_secs(120));
        assert_eq!(buffer.queue_depth(), 2, "oldest downgrade must be evicted");
        let truncated = buffer.drain_ndjson();
        assert!(
            !truncated.contains("\"timestamp_unix\":960"),
            "oldest downgrade should be dropped when capacity exceeded: {truncated}"
        );
        assert!(
            truncated.contains("\"timestamp_unix\":1020")
                && truncated.contains("\"timestamp_unix\":1080"),
            "newest downgrades must remain in buffer: {truncated}"
        );
    }
    #[test]
    fn both_admin_feeds_respect_the_collectors_response_envelope() {
        let capacity = PRIVACY_RESPONSE_MAX_LINES + 2 * EVENT_GROUP_SIZE;
        let buffer = PrivacyEventBuffer::new(capacity);
        let proxy = ProxyPolicyEventBuffer::new(capacity);
        let when = base_time();
        let mode = SoranetPrivacyModeV1::Entry;
        for _ in 0..capacity {
            buffer.record_handshake_success(mode, when, None, None);
            proxy.record_downgrade(mode, when);
        }
        let released = buffer.drain_at(when);
        let count = released.lines().count();
        assert!(count > 0 && count <= PRIVACY_RESPONSE_MAX_LINES);
        assert_eq!(count % EVENT_GROUP_SIZE, 0);
        assert!(released.len() <= PRIVACY_RESPONSE_MAX_BYTES);
        assert_eq!(buffer.queue_depth(), capacity - count);
        assert!(buffer.drain_at(when).lines().count() >= EVENT_GROUP_SIZE);
        assert_eq!(buffer.queue_depth(), capacity % EVENT_GROUP_SIZE);
        let alerts = proxy.drain_ndjson();
        assert!(alerts.len() <= PRIVACY_RESPONSE_MAX_BYTES);
        assert_eq!(alerts.lines().count(), PRIVACY_RESPONSE_MAX_LINES);
        assert_eq!(
            proxy.drain_ndjson().lines().count(),
            capacity - PRIVACY_RESPONSE_MAX_LINES
        );
    }
    #[test]
    fn gar_is_counted_only_in_aggregate_and_never_retains_category_identifiers() {
        let aggregator = PrivacyAggregator::new(PrivacyConfig {
            min_handshakes: 1,
            ..PrivacyConfig::default()
        });
        let when = base_time();
        aggregator.record_circuit_accepted(when, None, None);
        aggregator.record_gar_category(when, "policy.secret");
        aggregator.record_gar_category(when, " Policy.Spam ");
        aggregator.record_gar_category(when, &"a".repeat(GAR_CATEGORY_MAX_BYTES_V1 + 1));
        let output = aggregator.render_prometheus(RelayMode::Entry, when + Duration::from_secs(60));
        assert!(output.contains("soranet_privacy_gar_reports_total{mode=\"entry\"} 1"));
        assert!(!output.contains("policy.secret") && !output.contains("category_hash"));
        let buffer = PrivacyEventBuffer::new(128);
        buffer.record_gar_category(SoranetPrivacyModeV1::Entry, when, "policy.secret");
        assert_eq!(buffer.queue_depth(), 0);
    }
    #[test]
    fn converts_from_telemetry_config() {
        let telemetry = PrivacyTelemetryConfig {
            bucket_secs: 90,
            min_handshakes: 7,
            flush_delay_buckets: 2,
            force_flush_buckets: 5,
            event_buffer_capacity: 2_048,
        };
        let config: PrivacyConfig = telemetry.into();
        assert_eq!(config.bucket_secs, 90);
        assert_eq!(config.min_handshakes, 7);
        assert_eq!(config.flush_delay_buckets, 2);
        assert_eq!(config.force_flush_buckets, 5);
        assert_eq!(config.event_buffer_capacity, 2_048);
    }
    #[test]
    fn programmatic_privacy_limits_are_clamped_before_allocation() {
        let aggregator = PrivacyAggregator::new(PrivacyConfig {
            flush_delay_buckets: u64::MAX,
            force_flush_buckets: u64::MAX,
            event_buffer_capacity: usize::MAX,
            ..PrivacyConfig::default()
        });
        assert_eq!(
            aggregator.config.event_buffer_capacity,
            PRIVACY_EVENT_BUFFER_MAX_CAPACITY_V1
        );
        assert_eq!(
            aggregator.config.flush_delay_buckets,
            PRIVACY_MAX_OPEN_BUCKETS_V1
        );
        assert_eq!(
            aggregator.config.force_flush_buckets,
            PRIVACY_MAX_OPEN_BUCKETS_V1
        );
        let buffer = PrivacyEventBuffer::new(usize::MAX);
        assert!(
            buffer.max_events == 0 || buffer.max_events == PRIVACY_EVENT_BUFFER_MAX_CAPACITY_V1
        );
        let proxy = ProxyPolicyEventBuffer::new(usize::MAX);
        assert!(proxy.max_events == 0 || proxy.max_events == PRIVACY_EVENT_BUFFER_MAX_CAPACITY_V1);
    }
    #[test]
    fn programmatic_zero_force_window_normalizes_to_one_closed_bucket() {
        let aggregator = PrivacyAggregator::new(PrivacyConfig {
            flush_delay_buckets: 0,
            force_flush_buckets: 0,
            ..PrivacyConfig::default()
        });
        assert_eq!(aggregator.config.flush_delay_buckets, 0);
        assert_eq!(aggregator.config.force_flush_buckets, 1);
    }
    #[test]
    fn rejected_attempts_cannot_release_metrics_and_suppressed_values_are_discarded() {
        let aggregator = PrivacyAggregator::new(PrivacyConfig {
            min_handshakes: 0,
            force_flush_buckets: 1,
            ..PrivacyConfig::default()
        });
        assert_eq!(
            aggregator.config.min_handshakes,
            PrivacyConfig::default().min_handshakes
        );
        let when = base_time();
        for _ in 1..aggregator.config.min_handshakes {
            aggregator.record_circuit_accepted(when, Some(333), Some(123));
        }
        for _ in 0..100 {
            for reason in [
                RejectReason::Pow,
                RejectReason::Timeout,
                RejectReason::Downgrade,
                RejectReason::Other,
            ] {
                aggregator.record_circuit_rejected(when, reason, Some(555));
            }
            aggregator.record_capacity_reject(when);
            aggregator.record_verified_bytes(when, BYTE_QUANTUM);
            aggregator.record_gar_category(when, "abuse.spam");
        }
        let output = aggregator.render_prometheus(RelayMode::Exit, when + Duration::from_secs(60));
        assert!(output.contains("soranet_privacy_bucket_suppressed{mode=\"exit\"} 1"));
        for label in ["circuit_events", "verified_bytes", "gar_reports"] {
            assert!(!output.contains(label), "{output}");
        }
        let state = aggregator.state.lock().expect("state");
        assert!(state.open.is_empty(), "the closed bucket is not retained");
        let released = &state.prometheus;
        assert_eq!(released.suppression_total, 1);
        assert_eq!(released.handshake_success, 0);
        assert_eq!(released.bytes_verified, 0);
        assert!(released.latest_active_avg.is_none() && released.latest_active_max.is_none());
        assert_eq!(released.latest_rtt_millis, [0; 3]);
    }

    #[test]
    fn eligible_buckets_still_withhold_sparse_series_and_round_measurements() {
        let aggregator = PrivacyAggregator::new(PrivacyConfig {
            min_handshakes: 3,
            ..PrivacyConfig::default()
        });
        let when = base_time();
        aggregator.record_circuit_accepted(when, Some(98), Some(37));
        for _ in 0..3 {
            aggregator.record_circuit_accepted(when, None, None);
            aggregator.record_circuit_rejected(when, RejectReason::Timeout, Some(50));
            aggregator.record_verified_bytes(when, BYTE_QUANTUM + 123);
            aggregator.record_throttle_cooldown(when, Duration::from_millis(543));
        }
        aggregator.record_gar_category(when, "policy.secret");
        aggregator.record_throttle(when, ThrottleScope::Emergency);
        let output = aggregator.render_prometheus(RelayMode::Entry, when + Duration::from_secs(60));
        assert!(output.contains("kind=\"accepted\"} 3") && output.contains("kind=\"timeout\"} 3"));
        assert!(!output.contains("gar_reports") && !output.contains("emergency"));
        assert!(output.contains("verified_bytes_total{mode=\"entry\"} 3145728"));
        assert!(output.contains("cooldown_millis_sum{mode=\"entry\"} 1000"));
        let state = aggregator.state.lock().expect("state");
        assert!(state.open.is_empty(), "the closed bucket is not retained");
        let released = &state.prometheus;
        assert_eq!(
            released.latest_rtt_millis, [0; 3],
            "failure RTT is excluded"
        );
        assert!(released.latest_active_avg.is_none() && released.latest_active_max.is_none());
    }

    #[test]
    fn open_bucket_retention_stops_at_the_first_release_limit() {
        let aggregator = PrivacyAggregator::new(PrivacyConfig {
            bucket_secs: 1,
            min_handshakes: u64::MAX,
            flush_delay_buckets: PRIVACY_MAX_OPEN_BUCKETS_V1,
            force_flush_buckets: PRIVACY_MAX_OPEN_BUCKETS_V1,
            ..PrivacyConfig::default()
        });
        for bucket in (0..=PRIVACY_MAX_OPEN_BUCKETS_V1).rev() {
            aggregator.record_capacity_reject(UNIX_EPOCH + Duration::from_secs(bucket));
        }
        let state = aggregator.state.lock().expect("privacy state");
        assert_eq!(
            state.open.len(),
            usize::try_from(PRIVACY_MAX_OPEN_BUCKETS_V1).expect("fixed limit fits usize")
        );
    }
}
