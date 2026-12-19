//! Thresholded relay telemetry aggregation for `SoraNet`.
//!
//! Only successful handshakes qualify a direct-event or collector-share window.
//! Repeated handshakes can come from one client. The threshold provides neither
//! a count of distinct people nor a differential privacy guarantee. Direct
//! producers can supply more precise observations than the relay's live feed.
use blake3::Hasher as Blake3Hasher;
use iroha_data_model::soranet::privacy_metrics::{
    SoranetGarAbuseCountV1, SoranetGarAbuseShareV1, SoranetLatencyPercentileV1,
    SoranetPowFailureCountV1, SoranetPowFailureReasonV1, SoranetPrivacyBucketMetricsV1,
    SoranetPrivacyCollectorIdV1, SoranetPrivacyEventKindV1, SoranetPrivacyEventV1,
    SoranetPrivacyHandshakeFailureV1, SoranetPrivacyModeV1, SoranetPrivacyPrioShareV1,
    SoranetPrivacySuppressionReasonV1, SoranetPrivacyThrottleScopeV1,
};
use norito::json;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use thiserror::Error;
/// Percentiles exposed for RTT measurements.
/// Percentile configuration expressed as a rational ratio.
#[derive(Clone, Copy)]
struct PercentileSpec {
    label: &'static str,
    numerator: u64,
    denominator: u64,
}
const RTT_PERCENTILES: &[PercentileSpec] = &[
    PercentileSpec {
        label: "p50",
        numerator: 1,
        denominator: 2,
    },
    PercentileSpec {
        label: "p90",
        numerator: 9,
        denominator: 10,
    },
    PercentileSpec {
        label: "p99",
        numerator: 99,
        denominator: 100,
    },
];
/// Histogram bucket bounds (inclusive) for RTT observations, measured in milliseconds.
const RTT_BUCKET_BOUNDS_MS: &[u64] = &[
    10, 25, 50, 75, 100, 150, 200, 300, 500, 750, 1000, 1500, 2000, 2500, 3000,
];
/// Number of histogram buckets derived from [`RTT_BUCKET_BOUNDS_MS`].
const RTT_BUCKET_COUNT: usize = RTT_BUCKET_BOUNDS_MS.len() + 1;
/// Maximum GAR categories retained in one collector share.
const MAX_GAR_CATEGORIES_PER_SHARE: usize = 256;
/// Maximum distinct GAR categories retained in one event bucket.
const MAX_GAR_CATEGORIES_PER_BUCKET: usize = 256;
/// First-release upper bound for any time-based bucket window.
pub const MAX_PRIVACY_BUCKET_WINDOW_V1: u64 = 256;
/// First-release upper bound for each in-memory bucket queue.
pub const MAX_PRIVACY_BUCKET_BACKLOG_V1: usize = 256;
/// First-release upper bound for collectors contributing to one aggregate.
pub const MAX_PRIVACY_COLLECTOR_SHARES_V1: u16 = 16;
/// Maximum live NDJSON response size, before parsing individual records.
pub const MAX_PRIVACY_RESPONSE_BYTES: usize = 1024 * 1024;
/// Maximum lines in a live NDJSON response, including blank lines.
pub const MAX_PRIVACY_PAYLOAD_LINES: usize = 4096;
/// Maximum size of one NDJSON line, before trimming.
pub const MAX_PRIVACY_LINE_BYTES: usize = 16 * 1024;

/// Check the common response envelope before decoding observations or proxy alerts.
#[must_use]
pub fn privacy_payload_shape_is_bounded(payload: &str) -> bool {
    payload.len() <= MAX_PRIVACY_RESPONSE_BYTES
        && payload.lines().enumerate().all(|(index, line)| {
            index < MAX_PRIVACY_PAYLOAD_LINES && line.len() <= MAX_PRIVACY_LINE_BYTES
        })
}

/// Admission results for one response from a live privacy collector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[must_use]
pub struct PrivacyIngestSummary {
    /// Direct observations admitted into open buckets.
    pub events: usize,
    /// Collector shares admitted, including idempotent retries.
    pub shares: usize,
    /// Rejected lines, or one error when the entire response exceeds its envelope.
    pub errors: usize,
}

/// Configuration for the privacy-preserving aggregation pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrivacyBucketConfig {
    /// Width of a bucket in seconds.
    pub bucket_secs: u64,
    /// Minimum successful handshake count before a bucket may release measurements.
    pub min_contributors: u64,
    /// Number of completed bucket intervals to wait before flushing a bucket that meets the threshold.
    pub flush_delay_buckets: u64,
    /// Hard limit after which a bucket is emitted as suppressed even if it did not meet the threshold.
    pub force_flush_buckets: u64,
    /// Per-queue cap for completed, open-event, and incomplete-share buckets.
    pub max_completed_buckets: usize,
    /// Number of Prio collector shares required before emitting a combined bucket.
    pub expected_shares: u16,
    /// Maximum bucket lag allowed for collector shares before the bucket is suppressed.
    pub max_share_lag_buckets: u64,
}
impl Default for PrivacyBucketConfig {
    fn default() -> Self {
        Self {
            bucket_secs: 60,
            min_contributors: 12,
            flush_delay_buckets: 1,
            force_flush_buckets: 6,
            max_completed_buckets: 120,
            expected_shares: 2,
            max_share_lag_buckets: 12,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::soranet::privacy_metrics::{
        SoranetPrivacyEventHandshakeSuccessV1, SoranetPrivacyModeV1,
    };
    use std::{collections::BTreeMap, time::Duration};
    fn base_config() -> PrivacyBucketConfig {
        PrivacyBucketConfig {
            bucket_secs: 1,
            min_contributors: 2,
            flush_delay_buckets: 1,
            force_flush_buckets: 3,
            max_completed_buckets: 8,
            expected_shares: 2,
            max_share_lag_buckets: 3,
        }
    }
    #[test]
    fn snapshot_reports_open_buckets() {
        let aggregator =
            SoranetSecureAggregator::new(base_config()).expect("config should be valid");
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1);
        aggregator.record_handshake_success(SoranetPrivacyModeV1::Entry, start, None, None);
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(2);
        let (drained, snapshot) = aggregator.drain_ready_with_snapshot(now);
        assert!(
            drained.is_empty(),
            "no buckets should drain before reaching min contributors"
        );
        assert_eq!(snapshot.drained_buckets, 0);
        assert_eq!(snapshot.evicted_completed, 0);
        assert!(
            snapshot.suppressed_counts.is_empty(),
            "no suppressed buckets expected with empty drain"
        );
        assert_eq!(
            snapshot
                .open_buckets
                .get(&SoranetPrivacyModeV1::Entry)
                .copied()
                .unwrap_or(0),
            1,
            "entry mode open bucket count should be tracked"
        );
    }
    #[test]
    fn snapshot_tracks_evicted_completed_buckets() {
        let mut config = base_config();
        config.min_contributors = 1;
        config.max_completed_buckets = 1;
        config.force_flush_buckets = 2;
        let aggregator = SoranetSecureAggregator::new(config).expect("config should be valid");
        let first = SystemTime::UNIX_EPOCH + Duration::from_secs(1);
        let second = SystemTime::UNIX_EPOCH + Duration::from_secs(2);
        let third = SystemTime::UNIX_EPOCH + Duration::from_secs(3);
        for when in [first, second, third] {
            aggregator.record_handshake_success(SoranetPrivacyModeV1::Entry, when, None, None);
        }
        let (drained, snapshot) = aggregator.drain_ready_with_snapshot(third);
        assert_eq!(
            drained.len(),
            1,
            "only the newest completed bucket should remain"
        );
        assert_eq!(
            snapshot.evicted_completed, 1,
            "retention policy should evict the oldest completed bucket"
        );
        assert!(
            snapshot.suppressed_counts.is_empty(),
            "force flush not triggered so no suppressed buckets"
        );
        assert_eq!(
            snapshot
                .open_buckets
                .get(&SoranetPrivacyModeV1::Entry)
                .copied()
                .unwrap_or(0),
            1,
            "the newest bucket still collecting contributors should stay open"
        );
    }
    #[test]
    fn snapshot_reports_suppressed_counts() {
        let mut config = base_config();
        config.min_contributors = 2;
        config.flush_delay_buckets = 1;
        config.force_flush_buckets = 2;
        let aggregator = SoranetSecureAggregator::new(config).expect("config should be valid");
        let bucket_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1);
        aggregator.record_handshake_success(SoranetPrivacyModeV1::Exit, bucket_time, None, None);
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(4);
        let (drained, snapshot) = aggregator.drain_ready_with_snapshot(now);
        assert_eq!(drained.len(), 1, "forced flush should drain the bucket");
        assert_eq!(snapshot.drained_buckets, 1);
        let forced_flush_count = snapshot
            .suppressed_counts
            .get(&SoranetPrivacySuppressionReasonV1::ForcedFlushWindowElapsed)
            .copied()
            .unwrap_or(0);
        assert_eq!(
            forced_flush_count, 1,
            "suppressed map tracks forced flushes"
        );
        let forced_flush_by_mode = snapshot
            .suppressed_by_mode
            .get(&SoranetPrivacyModeV1::Exit)
            .and_then(|reason_map| {
                reason_map
                    .get(&SoranetPrivacySuppressionReasonV1::ForcedFlushWindowElapsed)
                    .copied()
            })
            .unwrap_or(0);
        assert_eq!(
            forced_flush_by_mode, 1,
            "per-mode suppressed map tracks forced flushes"
        );
    }
    #[test]
    fn verified_bytes_accumulate_in_bucket_metrics() {
        let aggregator =
            SoranetSecureAggregator::new(base_config()).expect("config should be valid");
        let bucket_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1);
        // Meet the contributor threshold so the bucket drains normally.
        aggregator.record_handshake_success(SoranetPrivacyModeV1::Entry, bucket_time, None, None);
        aggregator.record_handshake_success(SoranetPrivacyModeV1::Entry, bucket_time, None, None);
        // Track verified bytes, ensuring zero-byte samples are ignored.
        aggregator.record_verified_bytes(SoranetPrivacyModeV1::Entry, bucket_time, 2_048);
        aggregator.record_verified_bytes(SoranetPrivacyModeV1::Entry, bucket_time, 512);
        aggregator.record_verified_bytes(SoranetPrivacyModeV1::Entry, bucket_time, 0);
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(3);
        let (drained, snapshot) = aggregator.drain_ready_with_snapshot(now);
        assert_eq!(drained.len(), 1, "bucket should drain once delay elapses");
        assert_eq!(snapshot.drained_buckets, 1);
        assert!(
            snapshot.suppressed_counts.is_empty(),
            "bucket met the contributor threshold"
        );
        let metrics = &drained[0];
        assert_eq!(metrics.mode, SoranetPrivacyModeV1::Entry);
        assert!(!metrics.suppressed, "bucket was emitted, not suppressed");
        assert_eq!(
            metrics.verified_bytes_total, 2_560,
            "verified byte totals should saturate within the bucket"
        );
    }
    #[test]
    fn drain_ready_flushes_across_modes() {
        let mut config = base_config();
        config.min_contributors = 1;
        config.flush_delay_buckets = 1;
        config.force_flush_buckets = 2;
        let aggregator = SoranetSecureAggregator::new(config).expect("config should be valid");
        let ready_time = SystemTime::UNIX_EPOCH + Duration::from_secs(8);
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10);
        aggregator.record_handshake_success(SoranetPrivacyModeV1::Entry, now, None, None);
        aggregator.record_handshake_success(SoranetPrivacyModeV1::Exit, ready_time, None, None);
        let (drained, snapshot) = aggregator.drain_ready_with_snapshot(now);
        assert_eq!(
            drained.len(),
            1,
            "ready buckets must drain even when earlier modes are not ready"
        );
        assert_eq!(drained[0].mode, SoranetPrivacyModeV1::Exit);
        assert_eq!(snapshot.drained_buckets, 1);
        assert_eq!(
            snapshot
                .open_buckets
                .get(&SoranetPrivacyModeV1::Entry)
                .copied()
                .unwrap_or(0),
            1
        );
    }
    #[test]
    fn gar_categories_are_hashed_and_counted() {
        let aggregator =
            SoranetSecureAggregator::new(base_config()).expect("config should be valid");
        let bucket_time = SystemTime::UNIX_EPOCH + Duration::from_secs(10);
        aggregator.record_handshake_success(SoranetPrivacyModeV1::Exit, bucket_time, None, None);
        aggregator.record_handshake_success(SoranetPrivacyModeV1::Exit, bucket_time, None, None);
        aggregator.record_gar_category(SoranetPrivacyModeV1::Exit, bucket_time, "fraud");
        aggregator.record_gar_category(SoranetPrivacyModeV1::Exit, bucket_time, "fraud");
        aggregator.record_gar_category(SoranetPrivacyModeV1::Exit, bucket_time, "spam");
        aggregator.record_gar_category(SoranetPrivacyModeV1::Exit, bucket_time, "");
        aggregator.record_gar_category(SoranetPrivacyModeV1::Exit, bucket_time, "   ");
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(15);
        let (drained, _) = aggregator.drain_ready_with_snapshot(now);
        assert_eq!(drained.len(), 1, "bucket should drain once delay elapses");
        let metrics = &drained[0];
        assert_eq!(metrics.mode, SoranetPrivacyModeV1::Exit);
        assert!(!metrics.suppressed);
        let fraud_hash = gar_category_hash("fraud");
        let spam_hash = gar_category_hash("spam");
        let mut counts = BTreeMap::new();
        for entry in &metrics.gar_abuse_counts {
            counts.insert(entry.category_hash, entry.count);
        }
        assert_eq!(
            counts.get(&fraud_hash),
            Some(&2),
            "identical labels should increment the same counter"
        );
        assert_eq!(
            counts.get(&spam_hash),
            Some(&1),
            "distinct labels should receive separate counters"
        );
        assert!(
            !counts.contains_key(&gar_category_hash("")),
            "empty labels must be ignored"
        );
    }
    #[test]
    fn historical_collector_finalization_history_is_bounded() {
        let mut config = base_config();
        config.bucket_secs = 1;
        config.min_contributors = 1;
        config.expected_shares = 1;
        config.force_flush_buckets = 2;
        config.max_share_lag_buckets = 2;
        let aggregator = SoranetSecureAggregator::new(config).expect("config should be valid");

        for mode in [
            SoranetPrivacyModeV1::Entry,
            SoranetPrivacyModeV1::Middle,
            SoranetPrivacyModeV1::Exit,
        ] {
            for bucket_start in 1..=20 {
                let mut share = SoranetPrivacyPrioShareV1::new([1; 32], bucket_start, 1);
                share.mode = mode;
                share.handshake_accept_share = 1;
                aggregator
                    .ingest_historical_prio_share(share)
                    .expect("historical share should finalize");
            }
        }

        let state = aggregator.lock_state();
        assert_eq!(state.finalized_collector_buckets.len(), 6);
        for mode in [
            SoranetPrivacyModeV1::Entry,
            SoranetPrivacyModeV1::Middle,
            SoranetPrivacyModeV1::Exit,
        ] {
            assert_eq!(
                state
                    .finalized_collector_buckets
                    .iter()
                    .filter(|(candidate, _)| *candidate == mode)
                    .count(),
                2
            );
            assert_eq!(state.finalized_bucket_high_water.get(&mode), Some(&20));
        }
        drop(state);

        let mut replay = SoranetPrivacyPrioShareV1::new([2; 32], 1, 1);
        replay.mode = SoranetPrivacyModeV1::Entry;
        replay.handshake_accept_share = 1;
        assert!(matches!(
            aggregator.ingest_historical_prio_share(replay),
            Err(PrivacyShareError::HistoricalBucketBehindFinalizedHorizon {
                mode: SoranetPrivacyModeV1::Entry,
                bucket_start: 1,
                highest_finalized_bucket_start: 20,
            })
        ));
    }
    #[test]
    fn historical_collector_pending_bucket_can_finish_behind_high_water() {
        let mut config = base_config();
        config.bucket_secs = 1;
        config.min_contributors = 1;
        config.expected_shares = 2;
        config.max_share_lag_buckets = 2;
        let aggregator = SoranetSecureAggregator::new(config).expect("config should be valid");

        let mut first_old_share = SoranetPrivacyPrioShareV1::new([1; 32], 1, 1);
        first_old_share.handshake_accept_share = 1;
        aggregator
            .ingest_historical_prio_share(first_old_share)
            .expect("first old share should remain pending");

        for collector_id in [[2; 32], [3; 32]] {
            let mut newer_share = SoranetPrivacyPrioShareV1::new(collector_id, 20, 1);
            newer_share.handshake_accept_share = 1;
            aggregator
                .ingest_historical_prio_share(newer_share)
                .expect("newer bucket should finalize");
        }

        let mut second_old_share = SoranetPrivacyPrioShareV1::new([4; 32], 1, 1);
        second_old_share.handshake_accept_share = 1;
        aggregator
            .ingest_historical_prio_share(second_old_share)
            .expect("already-pending old bucket should be allowed to finalize");

        let mut replay = SoranetPrivacyPrioShareV1::new([5; 32], 1, 1);
        replay.handshake_accept_share = 1;
        assert!(matches!(
            aggregator.ingest_historical_prio_share(replay),
            Err(PrivacyShareError::BucketAlreadyFinalized { .. })
        ));
    }
    #[test]
    fn historical_event_finalization_history_is_bounded_and_prevents_replay() {
        let mut config = base_config();
        config.bucket_secs = 1;
        config.min_contributors = 1;
        config.flush_delay_buckets = 1;
        config.max_share_lag_buckets = 2;
        config.force_flush_buckets = 2;
        let aggregator = SoranetSecureAggregator::new(config).expect("config should be valid");

        for bucket_start in 1..=20 {
            let event = SoranetPrivacyEventV1 {
                timestamp_unix: bucket_start,
                mode: SoranetPrivacyModeV1::Entry,
                kind: SoranetPrivacyEventKindV1::HandshakeSuccess(
                    SoranetPrivacyEventHandshakeSuccessV1 {
                        rtt_ms: None,
                        active_circuits_after: None,
                    },
                ),
            };
            aggregator
                .record_historical_event(&event)
                .expect("ordered historical event should be accepted");
            let _ = aggregator
                .drain_ready(SystemTime::UNIX_EPOCH + Duration::from_secs(bucket_start + 1));
        }

        let state = aggregator.lock_state();
        assert!(state.finalized_event_buckets.len() <= 2);
        assert_eq!(
            state
                .finalized_bucket_high_water
                .get(&SoranetPrivacyModeV1::Entry),
            Some(&20)
        );
        drop(state);

        let replay = SoranetPrivacyEventV1 {
            timestamp_unix: 1,
            mode: SoranetPrivacyModeV1::Entry,
            kind: SoranetPrivacyEventKindV1::HandshakeSuccess(
                SoranetPrivacyEventHandshakeSuccessV1 {
                    rtt_ms: None,
                    active_circuits_after: None,
                },
            ),
        };
        assert!(matches!(
            aggregator.record_historical_event(&replay),
            Err(PrivacyEventError::HistoricalBucketBehindFinalizedHorizon {
                mode: SoranetPrivacyModeV1::Entry,
                bucket_start: 1,
                highest_finalized_bucket_start: 20,
            })
        ));
    }
    #[test]
    fn historical_event_open_bucket_can_finish_behind_high_water() {
        let mut config = base_config();
        config.bucket_secs = 1;
        config.min_contributors = 2;
        config.expected_shares = 1;
        let aggregator = SoranetSecureAggregator::new(config).expect("config should be valid");
        let event = SoranetPrivacyEventV1 {
            timestamp_unix: 1,
            mode: SoranetPrivacyModeV1::Entry,
            kind: SoranetPrivacyEventKindV1::HandshakeSuccess(
                SoranetPrivacyEventHandshakeSuccessV1 {
                    rtt_ms: None,
                    active_circuits_after: None,
                },
            ),
        };
        aggregator
            .record_historical_event(&event)
            .expect("old event bucket should open");

        let mut newer_share = SoranetPrivacyPrioShareV1::new([1; 32], 20, 1);
        newer_share.handshake_accept_share = 2;
        aggregator
            .ingest_historical_prio_share(newer_share)
            .expect("newer collector bucket should establish the high-water mark");

        aggregator
            .record_historical_event(&event)
            .expect("already-open old event bucket should continue accepting events");
        let drained = aggregator.drain_ready(SystemTime::UNIX_EPOCH + Duration::from_secs(21));
        let old_bucket = drained
            .iter()
            .find(|bucket| bucket.bucket_start_unix == 1)
            .expect("old event bucket should finalize");
        assert_eq!(old_bucket.handshake_accept_total, 2);
        assert!(!old_bucket.suppressed);
    }
}
impl PrivacyBucketConfig {
    // A delayed batch may use either input form. Keep both sets of finalized keys
    // until neither live admission window can accept the same mode and time.
    fn finalization_window(&self) -> u64 {
        self.force_flush_buckets.max(self.max_share_lag_buckets)
    }
    /// Validate the supplied configuration.
    ///
    /// # Errors
    ///
    /// Returns [`PrivacyConfigError`] if the configuration violates bucket constraints.
    pub fn validate(&self) -> Result<(), PrivacyConfigError> {
        if self.bucket_secs == 0 {
            return Err(PrivacyConfigError::ZeroBucketWidth);
        }
        if self.bucket_secs > u64::from(u32::MAX) {
            return Err(PrivacyConfigError::BucketWidthExceeds(self.bucket_secs));
        }
        if self.min_contributors == 0 {
            return Err(PrivacyConfigError::ZeroContributors);
        }
        if self.force_flush_buckets == 0 {
            return Err(PrivacyConfigError::ZeroForceFlushWindow);
        }
        if self.force_flush_buckets < self.flush_delay_buckets {
            return Err(PrivacyConfigError::ForceFlushLessThanDelay {
                flush_delay: self.flush_delay_buckets,
                force_flush: self.force_flush_buckets,
            });
        }
        if self.flush_delay_buckets > MAX_PRIVACY_BUCKET_WINDOW_V1 {
            return Err(PrivacyConfigError::FlushDelayExceedsLimit {
                received: self.flush_delay_buckets,
                maximum: MAX_PRIVACY_BUCKET_WINDOW_V1,
            });
        }
        if self.force_flush_buckets > MAX_PRIVACY_BUCKET_WINDOW_V1 {
            return Err(PrivacyConfigError::ForceFlushExceedsLimit {
                received: self.force_flush_buckets,
                maximum: MAX_PRIVACY_BUCKET_WINDOW_V1,
            });
        }
        if self.max_completed_buckets == 0 {
            return Err(PrivacyConfigError::ZeroCompletedCapacity);
        }
        if self.max_completed_buckets > MAX_PRIVACY_BUCKET_BACKLOG_V1 {
            return Err(PrivacyConfigError::CompletedCapacityExceedsLimit {
                received: self.max_completed_buckets,
                maximum: MAX_PRIVACY_BUCKET_BACKLOG_V1,
            });
        }
        if self.expected_shares == 0 {
            return Err(PrivacyConfigError::ZeroExpectedShares);
        }
        if self.expected_shares > MAX_PRIVACY_COLLECTOR_SHARES_V1 {
            return Err(PrivacyConfigError::ExpectedSharesExceedsLimit {
                received: self.expected_shares,
                maximum: MAX_PRIVACY_COLLECTOR_SHARES_V1,
            });
        }
        if self.max_share_lag_buckets == 0 {
            return Err(PrivacyConfigError::ZeroShareLagWindow);
        }
        if self.max_share_lag_buckets > MAX_PRIVACY_BUCKET_WINDOW_V1 {
            return Err(PrivacyConfigError::ShareLagExceedsLimit {
                received: self.max_share_lag_buckets,
                maximum: MAX_PRIVACY_BUCKET_WINDOW_V1,
            });
        }
        Ok(())
    }
}
/// Errors surfaced when the privacy bucket configuration is invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PrivacyConfigError {
    /// Bucket width must be non-zero.
    #[error("bucket width must be non-zero")]
    ZeroBucketWidth,
    /// Bucket width exceeds the maximum representable duration.
    #[error("bucket width {0} seconds exceeds u32::MAX seconds")]
    BucketWidthExceeds(u64),
    /// At least one contributor is required before a bucket may be emitted.
    #[error("minimum contributors must be non-zero")]
    ZeroContributors,
    /// Force-flush configuration must not fire before the standard flush delay.
    #[error(
        "force flush ({force_flush} buckets) must not be smaller than flush delay ({flush_delay} buckets)"
    )]
    ForceFlushLessThanDelay {
        /// Number of buckets to wait before attempting a standard flush.
        flush_delay: u64,
        /// Number of buckets after which a force-flush is triggered.
        force_flush: u64,
    },
    /// Forced flush must retain a bucket for at least one complete interval.
    #[error("force_flush_buckets must be non-zero")]
    ZeroForceFlushWindow,
    /// Standard flush delay exceeds the first-release retention bound.
    #[error("flush delay is {received} buckets; maximum is {maximum}")]
    FlushDelayExceedsLimit {
        /// Configured delay.
        received: u64,
        /// First-release maximum.
        maximum: u64,
    },
    /// Forced-flush delay exceeds the first-release retention bound.
    #[error("force-flush delay is {received} buckets; maximum is {maximum}")]
    ForceFlushExceedsLimit {
        /// Configured delay.
        received: u64,
        /// First-release maximum.
        maximum: u64,
    },
    /// Completed bucket retention must be non-zero.
    #[error("max_completed_buckets must be non-zero")]
    ZeroCompletedCapacity,
    /// Per-queue bucket capacity exceeds the first-release memory bound.
    #[error("bucket queue capacity is {received}; maximum is {maximum}")]
    CompletedCapacityExceedsLimit {
        /// Configured capacity.
        received: usize,
        /// First-release maximum.
        maximum: usize,
    },
    /// Expected share count must be non-zero.
    #[error("expected_shares must be non-zero")]
    ZeroExpectedShares,
    /// Collector threshold exceeds the first-release per-bucket bound.
    #[error("expected collector shares is {received}; maximum is {maximum}")]
    ExpectedSharesExceedsLimit {
        /// Configured threshold.
        received: u16,
        /// First-release maximum.
        maximum: u16,
    },
    /// Retention window for collector shares must be non-zero.
    #[error("max_share_lag_buckets must be non-zero")]
    ZeroShareLagWindow,
    /// Collector share lag exceeds the first-release retention bound.
    #[error("collector share lag is {received} buckets; maximum is {maximum}")]
    ShareLagExceedsLimit {
        /// Configured lag.
        received: u64,
        /// First-release maximum.
        maximum: u64,
    },
}
/// Errors surfaced when Prio collector shares are invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PrivacyShareError {
    /// Share referenced a bucket duration that differs from the configured width.
    #[error("bucket duration mismatch: expected {expected} seconds, received {received} seconds")]
    BucketDurationMismatch {
        /// Expected duration derived from the aggregator configuration.
        expected: u32,
        /// Duration advertised by the share.
        received: u32,
    },
    /// Share referenced a start timestamp that is not aligned to the configured bucket width.
    #[error("bucket start {bucket_start} is not aligned to {bucket_secs}-second buckets")]
    BucketAlignmentMismatch {
        /// Bucket start timestamp from the share.
        bucket_start: u64,
        /// Configured bucket width (seconds).
        bucket_secs: u64,
    },
    /// Share references a bucket later than the server's current bucket.
    #[error(
        "bucket start {bucket_start} is in the future; current bucket starts at {current_bucket_start}"
    )]
    FutureBucket {
        /// Bucket start timestamp from the share.
        bucket_start: u64,
        /// Start timestamp of the server's current bucket.
        current_bucket_start: u64,
    },
    /// Share references a bucket outside the configured retention window.
    #[error(
        "bucket start {bucket_start} is older than the oldest accepted bucket {oldest_bucket_start}"
    )]
    StaleBucket {
        /// Bucket start timestamp from the share.
        bucket_start: u64,
        /// Oldest bucket start accepted by the live-ingest window.
        oldest_bucket_start: u64,
    },
    /// A collector bucket has already emitted its final aggregate.
    #[error("collector bucket starting at {bucket_start} for mode {mode} is already finalized")]
    BucketAlreadyFinalized {
        /// Relay mode of the finalized bucket.
        mode: SoranetPrivacyModeV1,
        /// Start timestamp of the finalized bucket.
        bucket_start: u64,
    },
    /// Historical replay attempted to open a bucket at or behind the finalized high-water mark.
    #[error(
        "historical collector bucket {bucket_start} for mode {mode} is not newer than finalized horizon {highest_finalized_bucket_start}"
    )]
    HistoricalBucketBehindFinalizedHorizon {
        /// Relay mode of the rejected historical bucket.
        mode: SoranetPrivacyModeV1,
        /// Start timestamp supplied by the historical share.
        bucket_start: u64,
        /// Highest bucket start already finalized for this mode.
        highest_finalized_bucket_start: u64,
    },
    /// The same bucket is already being aggregated from direct events.
    #[error("bucket starting at {bucket_start} for mode {mode} already uses direct-event input")]
    EventInputConflict {
        /// Relay mode of the conflicting bucket.
        mode: SoranetPrivacyModeV1,
        /// Start timestamp of the conflicting bucket.
        bucket_start: u64,
    },
    /// The configured pending-bucket capacity has been reached.
    #[error("collector backlog reached its {capacity}-bucket capacity")]
    CollectorBacklogFull {
        /// Maximum number of incomplete collector buckets retained at once.
        capacity: usize,
    },
    /// A collector attempted to replace an already admitted share.
    #[error("collector {collector_id:?} submitted conflicting shares for the same bucket")]
    ConflictingCollectorShare {
        /// Stable collector identifier carried by both shares.
        collector_id: SoranetPrivacyCollectorIdV1,
    },
    /// Share provided an RTT histogram with an unexpected number of buckets.
    #[error("RTT histogram length mismatch: expected {expected}, received {received}")]
    HistogramLengthMismatch {
        /// Expected number of histogram buckets.
        expected: usize,
        /// Histogram buckets provided by the share.
        received: usize,
    },
    /// Share carried more GAR categories than the bounded accumulator permits.
    #[error("GAR category count exceeds limit: maximum {maximum}, received {received}")]
    TooManyGarCategories {
        /// Maximum categories accepted in one share.
        maximum: usize,
        /// Categories supplied by the share.
        received: usize,
    },
    /// Share aggregation yielded a negative result where only unsigned totals are allowed.
    #[error("negative aggregate in field `{field}`: {value}")]
    NegativeAggregate {
        /// Field name associated with the invalid aggregate.
        field: &'static str,
        /// Negative value encountered while combining shares.
        value: i128,
    },
    /// Share aggregation overflowed the supported numeric range.
    #[error("aggregate in field `{field}` exceeds supported range")]
    AggregateOverflow {
        /// Field that overflowed.
        field: &'static str,
    },
    /// Share disagreed on the relay mode for the bucket.
    #[error("share mode mismatch: expected {expected}, received {received}")]
    ModeMismatch {
        /// Mode observed in earlier shares for the bucket.
        expected: SoranetPrivacyModeV1,
        /// Mode advertised by the conflicting share.
        received: SoranetPrivacyModeV1,
    },
}
/// Errors encountered while ingesting relay privacy events.
#[derive(Debug, Error)]
pub enum PrivacyEventError {
    /// A line within the NDJSON payload failed to deserialize.
    #[error("failed to parse NDJSON line {line}: {source}")]
    InvalidNdjsonLine {
        /// 1-based line index.
        line: usize,
        /// Underlying JSON decode error.
        #[source]
        source: json::Error,
    },
    /// A handshake event paired a proof-of-work reason with the wrong failure class.
    #[error("handshake failure reason and pow_reason are not canonical")]
    InvalidHandshakeFailureReason,
    /// Event references a bucket later than the server's current bucket.
    #[error(
        "event timestamp {timestamp} is in a future bucket; current bucket starts at {current_bucket_start}"
    )]
    FutureBucket {
        /// Event timestamp supplied by the relay.
        timestamp: u64,
        /// Start timestamp of the server's current bucket.
        current_bucket_start: u64,
    },
    /// Event references a bucket that has already passed its force-flush window.
    #[error(
        "event timestamp {timestamp} is older than the oldest accepted bucket {oldest_bucket_start}"
    )]
    StaleBucket {
        /// Event timestamp supplied by the relay.
        timestamp: u64,
        /// Oldest bucket start accepted by the live-ingest window.
        oldest_bucket_start: u64,
    },
    /// Too many distinct event buckets are already open.
    #[error("event backlog reached its {capacity}-bucket capacity")]
    EventBacklogFull {
        /// Maximum number of open event buckets retained at once.
        capacity: usize,
    },
    /// An event bucket has already emitted and cannot be reopened by a late event.
    #[error("event bucket starting at {bucket_start} for mode {mode} is already finalized")]
    BucketAlreadyFinalized {
        /// Relay mode of the finalized bucket.
        mode: SoranetPrivacyModeV1,
        /// Start timestamp of the finalized bucket.
        bucket_start: u64,
    },
    /// Historical replay attempted to open a bucket at or behind the finalized high-water mark.
    #[error(
        "historical event bucket {bucket_start} for mode {mode} is not newer than finalized horizon {highest_finalized_bucket_start}"
    )]
    HistoricalBucketBehindFinalizedHorizon {
        /// Relay mode of the rejected historical bucket.
        mode: SoranetPrivacyModeV1,
        /// Start timestamp supplied by the historical event.
        bucket_start: u64,
        /// Highest bucket start already finalized for this mode.
        highest_finalized_bucket_start: u64,
    },
    /// The same bucket is already being aggregated from collector shares.
    #[error("bucket starting at {bucket_start} for mode {mode} already uses collector-share input")]
    CollectorInputConflict {
        /// Relay mode of the conflicting bucket.
        mode: SoranetPrivacyModeV1,
        /// Start timestamp of the conflicting bucket.
        bucket_start: u64,
    },
    /// An event would exceed the bounded set of GAR categories for its bucket.
    #[error("GAR category bucket capacity reached its {maximum}-category limit")]
    TooManyGarCategories {
        /// Maximum distinct categories retained for one bucket.
        maximum: usize,
    },
}
/// Observed handshake failure reasons surfaced by the aggregator inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::exhaustive_enums)]
pub enum HandshakeFailure {
    /// Proof-of-work validation rejected the ticket.
    Pow {
        /// Reason reported for the `PoW` rejection (best-effort).
        reason: SoranetPowFailureReasonV1,
    },
    /// The handshake exchange timed out.
    Timeout,
    /// Clients attempted to downgrade negotiated capabilities.
    Downgrade,
    /// Any other failure reason.
    Other,
}
/// Scope for throttling decisions surfaced to the aggregator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::exhaustive_enums)]
pub enum PrivacyThrottleScope {
    /// Congestion controller rejected the circuit.
    Congestion,
    /// Cooldown windows prevented new circuits from starting.
    Cooldown,
    /// Adaptive limits throttled a remote origin.
    RemoteQuota,
    /// Operator emergency stop throttled the circuit.
    Emergency,
}
/// Privacy-preserving aggregation pipeline that produces SNNet-8 metrics buckets.
#[derive(Debug)]
pub struct SoranetSecureAggregator {
    config: PrivacyBucketConfig,
    state: Mutex<PrivacyState>,
}
/// Snapshot of queue state returned alongside drained privacy buckets.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PrivacyDrainSnapshot {
    /// Number of buckets drained in this flush.
    pub drained_buckets: usize,
    /// Open buckets still accumulating contributors, keyed by relay mode.
    pub open_buckets: BTreeMap<SoranetPrivacyModeV1, usize>,
    /// Collector share accumulators still pending, keyed by relay mode.
    pub collector_backlog: BTreeMap<SoranetPrivacyModeV1, usize>,
    /// Buckets evicted due to completed-queue retention since the previous flush.
    pub evicted_completed: u64,
    /// Suppressed buckets drained in the last flush, keyed by suppression reason.
    pub suppressed_counts: BTreeMap<SoranetPrivacySuppressionReasonV1, u64>,
    /// Suppressed buckets keyed by relay mode and suppression reason.
    pub suppressed_by_mode:
        BTreeMap<SoranetPrivacyModeV1, BTreeMap<SoranetPrivacySuppressionReasonV1, u64>>,
}
impl SoranetSecureAggregator {
    /// Construct a new aggregator using the provided configuration.
    ///
    /// # Errors
    ///
    /// Returns [`PrivacyConfigError`] if the configuration fails validation.
    pub fn new(config: PrivacyBucketConfig) -> Result<Self, PrivacyConfigError> {
        config.validate()?;
        Ok(Self {
            config,
            state: Mutex::new(PrivacyState::default()),
        })
    }
    /// Access the current configuration.
    #[must_use]
    pub fn config(&self) -> PrivacyBucketConfig {
        self.config
    }
    /// Record a successful anonymous circuit establishment.
    pub fn record_handshake_success(
        &self,
        mode: SoranetPrivacyModeV1,
        when: SystemTime,
        rtt_millis: Option<u64>,
        active_circuits: Option<u64>,
    ) {
        self.with_bucket(mode, when, |bucket| {
            bucket.record_success(rtt_millis, active_circuits)
        });
    }
    /// Record a failed handshake and its failure reason.
    pub fn record_handshake_failure(
        &self,
        mode: SoranetPrivacyModeV1,
        when: SystemTime,
        reason: HandshakeFailure,
        rtt_millis: Option<u64>,
    ) {
        self.with_bucket(mode, when, |bucket| {
            bucket.record_failure(reason, rtt_millis)
        });
    }
    /// Record a throttling decision.
    pub fn record_throttle(
        &self,
        mode: SoranetPrivacyModeV1,
        when: SystemTime,
        scope: PrivacyThrottleScope,
    ) {
        self.with_bucket(mode, when, |bucket| bucket.record_throttle(scope));
    }
    /// Record an instantaneous sample of active circuits outside handshake events.
    pub fn record_active_sample(
        &self,
        mode: SoranetPrivacyModeV1,
        when: SystemTime,
        active_circuits: u64,
    ) {
        self.with_bucket(mode, when, |bucket| {
            bucket.record_active_sample(active_circuits)
        });
    }
    /// Record verified bytes relayed within the anonymised circuit.
    pub fn record_verified_bytes(&self, mode: SoranetPrivacyModeV1, when: SystemTime, bytes: u128) {
        if bytes == 0 {
            return;
        }
        self.with_bucket(mode, when, |bucket| bucket.record_verified_bytes(bytes));
    }
    /// Record an anonymised GAR abuse report category.
    pub fn record_gar_category(
        &self,
        mode: SoranetPrivacyModeV1,
        when: SystemTime,
        category: &str,
    ) {
        let trimmed = category.trim();
        if trimmed.is_empty() {
            return;
        }
        let hash = gar_category_hash(trimmed);
        self.with_bucket(mode, when, |bucket| {
            let _ = bucket.record_gar_category(hash);
        });
    }
    /// Record a live telemetry event after validating its bucket against the wall clock.
    ///
    /// # Errors
    ///
    /// Returns [`PrivacyEventError`] when the event is future-dated, stale, or would exceed the
    /// bounded open-bucket backlog.
    pub fn record_event(&self, event: &SoranetPrivacyEventV1) -> Result<(), PrivacyEventError> {
        self.record_event_at(event, SystemTime::now())
    }
    /// Record a live telemetry event using an explicit wall clock for validation.
    ///
    /// This variant is intended for deterministic callers and tests. Production ingress should
    /// normally use [`Self::record_event`].
    ///
    /// # Errors
    ///
    /// Returns [`PrivacyEventError`] when the event is outside the live admission window or the
    /// open-bucket backlog is full.
    pub fn record_event_at(
        &self,
        event: &SoranetPrivacyEventV1,
        now: SystemTime,
    ) -> Result<(), PrivacyEventError> {
        let current_idx = bucket_index(now, self.config.bucket_secs);
        let event_idx = self.live_event_index(event, current_idx)?;
        let mut state = self.lock_state();
        state.flush_ready(current_idx, &self.config);
        self.record_event_in_bucket(&mut state, event, event_idx, false)
    }
    fn live_event_index(
        &self,
        event: &SoranetPrivacyEventV1,
        current_idx: u64,
    ) -> Result<u64, PrivacyEventError> {
        let event_idx = event.timestamp_unix / self.config.bucket_secs;
        if event_idx > current_idx {
            return Err(PrivacyEventError::FutureBucket {
                timestamp: event.timestamp_unix,
                current_bucket_start: current_idx.saturating_mul(self.config.bucket_secs),
            });
        }
        let retention = self.config.force_flush_buckets.max(1);
        let oldest_idx = current_idx.saturating_sub(retention.saturating_sub(1));
        if event_idx < oldest_idx {
            return Err(PrivacyEventError::StaleBucket {
                timestamp: event.timestamp_unix,
                oldest_bucket_start: oldest_idx.saturating_mul(self.config.bucket_secs),
            });
        }
        Ok(event_idx)
    }
    /// Record an event without wall-clock freshness checks for bounded offline replay tooling.
    ///
    /// New historical buckets must advance beyond the highest bucket finalized for their mode.
    /// An older bucket that is already open may still finish. This ordered admission policy and a
    /// bounded window of exact tombstones prevent replay without unbounded history. The open-bucket
    /// capacity remains enforced. Network-facing callers must use [`Self::record_event`] instead.
    ///
    /// # Errors
    ///
    /// Returns [`PrivacyEventError::EventBacklogFull`] when too many historical buckets are open.
    pub fn record_historical_event(
        &self,
        event: &SoranetPrivacyEventV1,
    ) -> Result<(), PrivacyEventError> {
        let event_idx = event.timestamp_unix / self.config.bucket_secs;
        self.record_event_in_bucket(&mut self.lock_state(), event, event_idx, true)
    }
    fn record_event_in_bucket(
        &self,
        state: &mut PrivacyState,
        event: &SoranetPrivacyEventV1,
        event_idx: u64,
        historical: bool,
    ) -> Result<(), PrivacyEventError> {
        if let SoranetPrivacyEventKindV1::HandshakeFailure(payload) = &event.kind
            && !payload.has_canonical_reason()
        {
            return Err(PrivacyEventError::InvalidHandshakeFailureReason);
        }
        let bucket_key = (event.mode, event_idx);
        if state.finalized_event_buckets.contains(&bucket_key) {
            return Err(PrivacyEventError::BucketAlreadyFinalized {
                mode: event.mode,
                bucket_start: event_idx.saturating_mul(self.config.bucket_secs),
            });
        }
        if state.collector_shares.contains_key(&bucket_key)
            || state.finalized_collector_buckets.contains(&bucket_key)
        {
            return Err(PrivacyEventError::CollectorInputConflict {
                mode: event.mode,
                bucket_start: event_idx.saturating_mul(self.config.bucket_secs),
            });
        }
        if historical
            && !state.open.contains_key(&bucket_key)
            && let Some(&highest_idx) = state.finalized_bucket_high_water.get(&event.mode)
            && event_idx <= highest_idx
        {
            return Err(PrivacyEventError::HistoricalBucketBehindFinalizedHorizon {
                mode: event.mode,
                bucket_start: event_idx.saturating_mul(self.config.bucket_secs),
                highest_finalized_bucket_start: highest_idx.saturating_mul(self.config.bucket_secs),
            });
        }
        if !state.open.contains_key(&bucket_key)
            && state.open.len() >= self.config.max_completed_buckets
        {
            return Err(PrivacyEventError::EventBacklogFull {
                capacity: self.config.max_completed_buckets,
            });
        }
        let bucket = state.open.entry(bucket_key).or_default();
        match &event.kind {
            SoranetPrivacyEventKindV1::HandshakeSuccess(payload) => {
                bucket.record_success(payload.rtt_ms, payload.active_circuits_after);
            }
            SoranetPrivacyEventKindV1::HandshakeFailure(payload) => {
                let reason = match payload.reason {
                    SoranetPrivacyHandshakeFailureV1::Pow => HandshakeFailure::Pow {
                        reason: payload
                            .pow_reason
                            .expect("canonical PoW event has a typed failure reason"),
                    },
                    SoranetPrivacyHandshakeFailureV1::Timeout => HandshakeFailure::Timeout,
                    SoranetPrivacyHandshakeFailureV1::Downgrade => HandshakeFailure::Downgrade,
                    SoranetPrivacyHandshakeFailureV1::Other => HandshakeFailure::Other,
                };
                bucket.record_failure(reason, payload.rtt_ms);
            }
            SoranetPrivacyEventKindV1::Throttle(payload) => {
                bucket.record_throttle(payload.scope.into());
            }
            SoranetPrivacyEventKindV1::ActiveSample(payload) => {
                bucket.record_active_sample(payload.active_circuits);
            }
            SoranetPrivacyEventKindV1::VerifiedBytes(payload) => {
                if payload.bytes > 0 {
                    bucket.record_verified_bytes(payload.bytes);
                }
            }
            SoranetPrivacyEventKindV1::GarAbuseCategory(payload) => {
                if !bucket.record_gar_category(payload.category_hash) {
                    return Err(PrivacyEventError::TooManyGarCategories {
                        maximum: MAX_GAR_CATEGORIES_PER_BUCKET,
                    });
                }
            }
        }
        Ok(())
    }
    /// Admit one bounded live NDJSON response under a single clock sample and state lock.
    ///
    /// Decode before taking the lock. Invalid lines are reported separately, while valid
    /// events and shares retain their input order and the first input form owns its window.
    /// A delayed window cannot finalize between lines, even if another poll drains concurrently.
    pub fn ingest_live_ndjson(&self, payload: &str) -> PrivacyIngestSummary {
        enum Observation {
            Event(SoranetPrivacyEventV1),
            Share(SoranetPrivacyPrioShareV1),
        }
        let mut result = PrivacyIngestSummary::default();
        let mut records = Vec::new();
        if !privacy_payload_shape_is_bounded(payload)
            || records.try_reserve_exact(payload.lines().count()).is_err()
        {
            result.errors = 1;
            return result;
        }
        for line in payload
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            if let Ok(event) = json::from_str::<SoranetPrivacyEventV1>(line) {
                records.push(Observation::Event(event));
            } else if let Ok(share) = json::from_str::<SoranetPrivacyPrioShareV1>(line) {
                records.push(Observation::Share(share));
            } else {
                result.errors += 1;
            }
        }
        if records.is_empty() {
            return result;
        }

        let mut state = self.lock_state();
        let current_idx = bucket_index(SystemTime::now(), self.config.bucket_secs);
        // Reclaim unrelated ready windows before checking backlog capacity. An already
        // open window in this response may have crossed its delay while in transit.
        let mut deferred = BTreeSet::new();
        for record in &records {
            if let Observation::Event(event) = record
                && let Ok(index) = self.live_event_index(event, current_idx)
                && state.open.contains_key(&(event.mode, index))
            {
                deferred.insert((event.mode, index));
            }
        }
        state.flush_ready_except(current_idx, &self.config, &deferred);
        for record in records {
            match record {
                Observation::Event(event) => {
                    let admitted = self
                        .live_event_index(&event, current_idx)
                        .and_then(|index| {
                            self.record_event_in_bucket(&mut state, &event, index, false)
                        });
                    if admitted.is_ok() {
                        result.events += 1;
                    } else {
                        result.errors += 1;
                    }
                }
                Observation::Share(share) => {
                    let admitted = self
                        .validate_live_share(&share, current_idx)
                        .and_then(|()| self.ingest_prio_share_inner(&mut state, share, false));
                    if admitted.is_ok() {
                        result.shares += 1;
                    } else {
                        result.errors += 1;
                    }
                }
            }
        }
        state.flush_ready(current_idx, &self.config);
        result
    }
    /// Ingest newline-delimited historical events without wall-clock freshness checks.
    ///
    /// # Errors
    /// Returns an error when a line fails to parse or the bounded historical backlog is full.
    pub fn ingest_historical_ndjson(&self, payload: &str) -> Result<usize, PrivacyEventError> {
        let mut count = 0usize;
        for (idx, line) in payload.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let event: SoranetPrivacyEventV1 =
                json::from_str(trimmed).map_err(|source| PrivacyEventError::InvalidNdjsonLine {
                    line: idx + 1,
                    source,
                })?;
            self.record_historical_event(&event)?;
            count = count.saturating_add(1);
        }
        Ok(count)
    }
    /// Ingest a Prio share emitted by a distributed privacy collector.
    ///
    /// Shares are accumulated per-bucket until [`PrivacyBucketConfig::expected_shares`]
    /// are present. Once the threshold is satisfied the combined bucket is added to
    /// the completed queue and becomes visible to [`drain_ready`](Self::drain_ready).
    ///
    /// # Errors
    ///
    /// Returns [`PrivacyShareError`] when share metadata is inconsistent with the current
    /// configuration (e.g., bucket width mismatch) or when combining shares yields invalid
    /// aggregates (negative totals or values exceeding supported ranges).
    pub fn ingest_prio_share(
        &self,
        share: SoranetPrivacyPrioShareV1,
    ) -> Result<(), PrivacyShareError> {
        self.ingest_prio_share_at(share, SystemTime::now())
    }
    /// Ingest a live Prio share using an explicit wall clock for admission checks.
    ///
    /// # Errors
    ///
    /// Returns [`PrivacyShareError`] when the share is future-dated, stale, replayed after bucket
    /// finalization, exceeds a structural bound, or cannot be combined safely.
    pub fn ingest_prio_share_at(
        &self,
        share: SoranetPrivacyPrioShareV1,
        now: SystemTime,
    ) -> Result<(), PrivacyShareError> {
        let current_idx = bucket_index(now, self.config.bucket_secs);
        self.validate_live_share(&share, current_idx)?;
        let mut state = self.lock_state();
        state.flush_ready(current_idx, &self.config);
        self.ingest_prio_share_inner(&mut state, share, false)
    }
    fn validate_live_share(
        &self,
        share: &SoranetPrivacyPrioShareV1,
        current_idx: u64,
    ) -> Result<(), PrivacyShareError> {
        let bucket_idx = share.bucket_start_unix / self.config.bucket_secs;
        if bucket_idx > current_idx {
            return Err(PrivacyShareError::FutureBucket {
                bucket_start: share.bucket_start_unix,
                current_bucket_start: current_idx.saturating_mul(self.config.bucket_secs),
            });
        }
        let oldest_idx =
            current_idx.saturating_sub(self.config.max_share_lag_buckets.saturating_sub(1));
        if bucket_idx < oldest_idx {
            return Err(PrivacyShareError::StaleBucket {
                bucket_start: share.bucket_start_unix,
                oldest_bucket_start: oldest_idx.saturating_mul(self.config.bucket_secs),
            });
        }
        Ok(())
    }
    /// Ingest a historical Prio share without wall-clock freshness checks.
    ///
    /// This is reserved for bounded offline replay tooling. New historical buckets must advance
    /// beyond the highest bucket finalized for their mode, while an older accumulator that is
    /// already pending may still receive its remaining shares. A bounded exact-tombstone window
    /// distinguishes recent retries; the high-water mark protects older finalized buckets without
    /// unbounded state. Network-facing callers must use [`Self::ingest_prio_share`] so hostile
    /// timestamps cannot retain accumulator state.
    ///
    /// # Errors
    ///
    /// Returns [`PrivacyShareError`] when metadata, replay, capacity, or aggregation validation
    /// fails.
    pub fn ingest_historical_prio_share(
        &self,
        share: SoranetPrivacyPrioShareV1,
    ) -> Result<(), PrivacyShareError> {
        self.ingest_prio_share_inner(&mut self.lock_state(), share, true)
    }
    fn ingest_prio_share_inner(
        &self,
        state: &mut PrivacyState,
        share: SoranetPrivacyPrioShareV1,
        historical: bool,
    ) -> Result<(), PrivacyShareError> {
        if let Some(metrics) = state.ingest_prio_share(share, &self.config, historical)? {
            state.push_completed(metrics, &self.config);
        }
        Ok(())
    }
    /// Drain ready buckets using the supplied timestamp to evaluate flush delays.
    pub fn drain_ready_with_snapshot(
        &self,
        now: SystemTime,
    ) -> (Vec<SoranetPrivacyBucketMetricsV1>, PrivacyDrainSnapshot) {
        let mut state = self.lock_state();
        let current_idx = bucket_index(now, self.config.bucket_secs);
        state.flush_ready(current_idx, &self.config);
        let updated_open = state.open_bucket_counts();
        let collector_backlog = state.collector_backlog_by_mode();
        let evicted_completed = state.take_evicted_completed();
        let mut drained: Vec<_> = state.completed.drain(..).collect();
        drained.sort_by_key(|bucket| (bucket.bucket_start_unix, bucket.mode));
        let mut suppressed_counts = BTreeMap::new();
        let mut suppressed_by_mode: BTreeMap<
            SoranetPrivacyModeV1,
            BTreeMap<SoranetPrivacySuppressionReasonV1, u64>,
        > = BTreeMap::new();
        for bucket in &drained {
            if let Some(reason) = bucket.suppression_reason {
                *suppressed_counts.entry(reason).or_default() += 1;
                *suppressed_by_mode
                    .entry(bucket.mode)
                    .or_default()
                    .entry(reason)
                    .or_default() += 1;
            }
        }
        let snapshot = PrivacyDrainSnapshot {
            drained_buckets: drained.len(),
            open_buckets: updated_open,
            collector_backlog,
            evicted_completed,
            suppressed_counts,
            suppressed_by_mode,
        };
        (drained, snapshot)
    }
    /// Drain ready buckets using the supplied timestamp and discard the snapshot metadata.
    pub fn drain_ready(&self, now: SystemTime) -> Vec<SoranetPrivacyBucketMetricsV1> {
        let (drained, _) = self.drain_ready_with_snapshot(now);
        drained
    }
    /// Drain ready buckets as of the current wall clock.
    pub fn drain_ready_now(&self) -> Vec<SoranetPrivacyBucketMetricsV1> {
        self.drain_ready(SystemTime::now())
    }
    /// Drain ready buckets and return the accompanying queue snapshot using the current wall clock.
    pub fn drain_ready_now_with_snapshot(
        &self,
    ) -> (Vec<SoranetPrivacyBucketMetricsV1>, PrivacyDrainSnapshot) {
        self.drain_ready_with_snapshot(SystemTime::now())
    }
    fn lock_state(&self) -> std::sync::MutexGuard<'_, PrivacyState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    fn with_bucket<F>(&self, mode: SoranetPrivacyModeV1, when: SystemTime, mut update: F)
    where
        F: FnMut(&mut BucketStats),
    {
        let mut state = self.lock_state();
        let bucket_idx = bucket_index(when, self.config.bucket_secs);
        state.flush_ready(bucket_idx, &self.config);
        let bucket_key = (mode, bucket_idx);
        if state.finalized_event_buckets.contains(&bucket_key)
            || state.collector_shares.contains_key(&bucket_key)
            || state.finalized_collector_buckets.contains(&bucket_key)
        {
            return;
        }
        if !state.open.contains_key(&bucket_key)
            && state.open.len() >= self.config.max_completed_buckets
        {
            return;
        }
        let bucket = state.open.entry(bucket_key).or_default();
        update(bucket);
    }
}
#[derive(Debug, Default)]
struct PrivacyState {
    open: BTreeMap<(SoranetPrivacyModeV1, u64), BucketStats>,
    completed: VecDeque<SoranetPrivacyBucketMetricsV1>,
    collector_shares: BTreeMap<(SoranetPrivacyModeV1, u64), CollectorShareAccumulator>,
    finalized_event_buckets: BTreeSet<(SoranetPrivacyModeV1, u64)>,
    finalized_collector_buckets: BTreeSet<(SoranetPrivacyModeV1, u64)>,
    finalized_bucket_high_water: BTreeMap<SoranetPrivacyModeV1, u64>,
    evicted_completed: u64,
}
impl PrivacyState {
    fn trim_finalized_event_history(&mut self, config: &PrivacyBucketConfig) {
        let capacity_per_mode = usize::try_from(config.finalization_window())
            .expect("validated privacy finalization window fits into usize");
        for mode in [
            SoranetPrivacyModeV1::Entry,
            SoranetPrivacyModeV1::Middle,
            SoranetPrivacyModeV1::Exit,
        ] {
            while self
                .finalized_event_buckets
                .iter()
                .filter(|(candidate, _)| *candidate == mode)
                .count()
                > capacity_per_mode
            {
                let Some(oldest) = self
                    .finalized_event_buckets
                    .iter()
                    .filter(|(candidate, _)| *candidate == mode)
                    .min_by_key(|(_, bucket_idx)| *bucket_idx)
                    .copied()
                else {
                    break;
                };
                self.finalized_event_buckets.remove(&oldest);
            }
        }
    }
    fn trim_finalized_collector_history(&mut self, config: &PrivacyBucketConfig) {
        let capacity_per_mode = usize::try_from(config.finalization_window())
            .expect("validated privacy finalization window fits into usize");
        for mode in [
            SoranetPrivacyModeV1::Entry,
            SoranetPrivacyModeV1::Middle,
            SoranetPrivacyModeV1::Exit,
        ] {
            while self
                .finalized_collector_buckets
                .iter()
                .filter(|(candidate, _)| *candidate == mode)
                .count()
                > capacity_per_mode
            {
                let Some(oldest) = self
                    .finalized_collector_buckets
                    .iter()
                    .filter(|(candidate, _)| *candidate == mode)
                    .min_by_key(|(_, bucket_idx)| *bucket_idx)
                    .copied()
                else {
                    break;
                };
                self.finalized_collector_buckets.remove(&oldest);
            }
        }
    }
    fn note_finalized_event(
        &mut self,
        mode: SoranetPrivacyModeV1,
        bucket_idx: u64,
        config: &PrivacyBucketConfig,
    ) {
        self.note_finalized_bucket(mode, bucket_idx);
        self.finalized_event_buckets.insert((mode, bucket_idx));
        self.trim_finalized_event_history(config);
    }
    fn note_finalized_collector(
        &mut self,
        mode: SoranetPrivacyModeV1,
        bucket_idx: u64,
        config: &PrivacyBucketConfig,
    ) {
        self.note_finalized_bucket(mode, bucket_idx);
        self.finalized_collector_buckets.insert((mode, bucket_idx));
        self.trim_finalized_collector_history(config);
    }
    fn note_finalized_bucket(&mut self, mode: SoranetPrivacyModeV1, bucket_idx: u64) {
        self.finalized_bucket_high_water
            .entry(mode)
            .and_modify(|highest_idx| *highest_idx = (*highest_idx).max(bucket_idx))
            .or_insert(bucket_idx);
    }
    fn flush_ready(&mut self, current_idx: u64, config: &PrivacyBucketConfig) {
        self.flush_ready_except(current_idx, config, &BTreeSet::new());
    }
    fn flush_ready_except(
        &mut self,
        current_idx: u64,
        config: &PrivacyBucketConfig,
        deferred: &BTreeSet<(SoranetPrivacyModeV1, u64)>,
    ) {
        self.evict_stale_collectors(current_idx, config);
        let retention = config.finalization_window();
        self.finalized_collector_buckets
            .retain(|&(_, bucket_idx)| current_idx.saturating_sub(bucket_idx) < retention);
        self.finalized_event_buckets
            .retain(|&(_, bucket_idx)| current_idx.saturating_sub(bucket_idx) < retention);
        let mut ready = Vec::new();
        for (&(mode, bucket_idx), stats) in &self.open {
            let age = current_idx.saturating_sub(bucket_idx);
            let meets_delay = age > 0 && age >= config.flush_delay_buckets;
            let force_flush = age > 0 && age >= config.force_flush_buckets;
            if !force_flush && (!meets_delay || deferred.contains(&(mode, bucket_idx))) {
                continue;
            }
            if meets_delay && stats.handshake_success >= config.min_contributors {
                ready.push(((mode, bucket_idx), None));
            } else if force_flush {
                ready.push((
                    (mode, bucket_idx),
                    Some(SoranetPrivacySuppressionReasonV1::ForcedFlushWindowElapsed),
                ));
            }
        }
        for ((mode, bucket_idx), suppression_reason) in ready {
            if let Some(stats) = self.open.remove(&(mode, bucket_idx)) {
                let metrics = stats.into_metrics(mode, bucket_idx, suppression_reason, config);
                self.note_finalized_event(mode, bucket_idx, config);
                self.push_completed(metrics, config);
            }
        }
    }
    fn push_completed(
        &mut self,
        metrics: SoranetPrivacyBucketMetricsV1,
        config: &PrivacyBucketConfig,
    ) {
        self.completed.push_back(metrics);
        while self.completed.len() > config.max_completed_buckets {
            self.completed.pop_front();
            self.evicted_completed = self.evicted_completed.saturating_add(1);
        }
    }
    fn open_bucket_counts(&self) -> BTreeMap<SoranetPrivacyModeV1, usize> {
        let mut counts = BTreeMap::new();
        for (mode, _) in self.open.keys() {
            *counts.entry(*mode).or_default() += 1;
        }
        counts
    }
    fn collector_backlog_by_mode(&self) -> BTreeMap<SoranetPrivacyModeV1, usize> {
        let mut counts = BTreeMap::new();
        for (mode, _) in self.collector_shares.keys() {
            *counts.entry(*mode).or_default() += 1;
        }
        counts
    }
    fn evict_stale_collectors(&mut self, current_idx: u64, config: &PrivacyBucketConfig) {
        let mut stale = Vec::new();
        let mut future = Vec::new();
        for (&(mode, bucket_idx), accumulator) in &self.collector_shares {
            if bucket_idx > current_idx {
                future.push((mode, bucket_idx));
                continue;
            }
            let age = current_idx.saturating_sub(bucket_idx);
            if age >= config.max_share_lag_buckets {
                stale.push((
                    mode,
                    bucket_idx,
                    accumulator.bucket_start_unix,
                    accumulator.bucket_duration_secs,
                ));
            }
        }
        for bucket_key in future {
            let _ = self.collector_shares.remove(&bucket_key);
        }
        for (mode, bucket_idx, bucket_start_unix, bucket_duration_secs) in stale {
            let _ = self.collector_shares.remove(&(mode, bucket_idx));
            self.note_finalized_collector(mode, bucket_idx, config);
            let suppressed = SoranetPrivacyBucketMetricsV1::suppressed_with_reason(
                mode,
                bucket_start_unix,
                bucket_duration_secs,
                SoranetPrivacySuppressionReasonV1::CollectorWindowElapsed,
            );
            self.push_completed(suppressed, config);
        }
    }
    fn take_evicted_completed(&mut self) -> u64 {
        let evicted = self.evicted_completed;
        self.evicted_completed = 0;
        evicted
    }
    fn ingest_prio_share(
        &mut self,
        share: SoranetPrivacyPrioShareV1,
        config: &PrivacyBucketConfig,
        historical: bool,
    ) -> Result<Option<SoranetPrivacyBucketMetricsV1>, PrivacyShareError> {
        let expected_duration = u32::try_from(config.bucket_secs)
            .expect("config validation ensures bucket_secs <= u32::MAX");
        if share.bucket_duration_secs != expected_duration {
            return Err(PrivacyShareError::BucketDurationMismatch {
                expected: expected_duration,
                received: share.bucket_duration_secs,
            });
        }
        if !share.bucket_start_unix.is_multiple_of(config.bucket_secs) {
            return Err(PrivacyShareError::BucketAlignmentMismatch {
                bucket_start: share.bucket_start_unix,
                bucket_secs: config.bucket_secs,
            });
        }
        let bucket_idx = share.bucket_start_unix / config.bucket_secs;
        let bucket_key = (share.mode, bucket_idx);
        let collector_id = share.collector_id;
        if self.open.contains_key(&bucket_key) || self.finalized_event_buckets.contains(&bucket_key)
        {
            return Err(PrivacyShareError::EventInputConflict {
                mode: share.mode,
                bucket_start: share.bucket_start_unix,
            });
        }
        if self.finalized_collector_buckets.contains(&bucket_key) {
            return Err(PrivacyShareError::BucketAlreadyFinalized {
                mode: share.mode,
                bucket_start: share.bucket_start_unix,
            });
        }
        if historical
            && !self.collector_shares.contains_key(&bucket_key)
            && let Some(&highest_idx) = self.finalized_bucket_high_water.get(&share.mode)
            && bucket_idx <= highest_idx
        {
            return Err(PrivacyShareError::HistoricalBucketBehindFinalizedHorizon {
                mode: share.mode,
                bucket_start: share.bucket_start_unix,
                highest_finalized_bucket_start: highest_idx.saturating_mul(config.bucket_secs),
            });
        }
        if !self.collector_shares.contains_key(&bucket_key)
            && self.collector_shares.len() >= config.max_completed_buckets
        {
            return Err(PrivacyShareError::CollectorBacklogFull {
                capacity: config.max_completed_buckets,
            });
        }
        if let Some(accumulator) = self.collector_shares.get_mut(&bucket_key) {
            accumulator.insert(share)?;
            if !accumulator.ready(config.expected_shares) {
                return Ok(None);
            }
            let metrics = match accumulator.combine(config) {
                Ok(metrics) => metrics,
                Err(error) => {
                    accumulator.shares.remove(&collector_id);
                    return Err(error);
                }
            };
            self.collector_shares.remove(&bucket_key);
            self.note_finalized_collector(bucket_key.0, bucket_key.1, config);
            return Ok(Some(metrics));
        }

        let mut accumulator = CollectorShareAccumulator::new(
            share.bucket_start_unix,
            share.bucket_duration_secs,
            share.mode,
        );
        accumulator.insert(share)?;
        if accumulator.ready(config.expected_shares) {
            let metrics = accumulator.combine(config)?;
            self.note_finalized_collector(bucket_key.0, bucket_key.1, config);
            Ok(Some(metrics))
        } else {
            self.collector_shares.insert(bucket_key, accumulator);
            Ok(None)
        }
    }
}
#[derive(Debug, Clone, Default)]
struct BucketStats {
    handshake_success: u64,
    handshake_pow_rejects: u64,
    pow_rejects_by_reason: BTreeMap<SoranetPowFailureReasonV1, u64>,
    handshake_downgrades: u64,
    handshake_timeouts: u64,
    handshake_other_failures: u64,
    throttle_congestion: u64,
    throttle_cooldown: u64,
    throttle_emergency: u64,
    throttle_remote: u64,
    active: ActiveAccumulator,
    rtt: LatencyHistogram,
    bytes_verified: u128,
    gar_counts: BTreeMap<[u8; 8], u64>,
}
impl BucketStats {
    fn record_success(&mut self, rtt_millis: Option<u64>, active_circuits: Option<u64>) {
        self.handshake_success = self.handshake_success.saturating_add(1);
        if let Some(latency) = rtt_millis {
            self.rtt.observe(latency);
        }
        if let Some(active) = active_circuits {
            self.active.record(active);
        }
    }
    fn record_failure(&mut self, reason: HandshakeFailure, rtt_millis: Option<u64>) {
        if let Some(latency) = rtt_millis {
            self.rtt.observe(latency);
        }
        match reason {
            HandshakeFailure::Pow { reason } => {
                self.handshake_pow_rejects = self.handshake_pow_rejects.saturating_add(1);
                let counter = self.pow_rejects_by_reason.entry(reason).or_insert(0);
                *counter = counter.saturating_add(1);
            }
            HandshakeFailure::Timeout => {
                self.handshake_timeouts = self.handshake_timeouts.saturating_add(1);
            }
            HandshakeFailure::Downgrade => {
                self.handshake_downgrades = self.handshake_downgrades.saturating_add(1);
            }
            HandshakeFailure::Other => {
                self.handshake_other_failures = self.handshake_other_failures.saturating_add(1);
            }
        }
    }
    fn record_throttle(&mut self, scope: PrivacyThrottleScope) {
        match scope {
            PrivacyThrottleScope::Congestion => {
                self.throttle_congestion = self.throttle_congestion.saturating_add(1);
            }
            PrivacyThrottleScope::Cooldown => {
                self.throttle_cooldown = self.throttle_cooldown.saturating_add(1);
            }
            PrivacyThrottleScope::Emergency => {
                self.throttle_emergency = self.throttle_emergency.saturating_add(1);
            }
            PrivacyThrottleScope::RemoteQuota => {
                self.throttle_remote = self.throttle_remote.saturating_add(1);
            }
        }
    }
    fn record_active_sample(&mut self, count: u64) {
        self.active.record(count);
    }
    fn record_verified_bytes(&mut self, bytes: u128) {
        self.bytes_verified = self.bytes_verified.saturating_add(bytes);
    }
    fn record_gar_category(&mut self, hash: [u8; 8]) -> bool {
        if let Some(counter) = self.gar_counts.get_mut(&hash) {
            *counter = counter.saturating_add(1);
            return true;
        }
        if self.gar_counts.len() >= MAX_GAR_CATEGORIES_PER_BUCKET {
            return false;
        }
        self.gar_counts.insert(hash, 1);
        true
    }
    fn into_metrics(
        self,
        mode: SoranetPrivacyModeV1,
        bucket_idx: u64,
        suppression_reason: Option<SoranetPrivacySuppressionReasonV1>,
        config: &PrivacyBucketConfig,
    ) -> SoranetPrivacyBucketMetricsV1 {
        let bucket_start_unix = bucket_idx.saturating_mul(config.bucket_secs);
        let bucket_duration_secs = u32::try_from(config.bucket_secs).unwrap_or(u32::MAX);
        if let Some(reason) = suppression_reason {
            return SoranetPrivacyBucketMetricsV1::suppressed_with_reason(
                mode,
                bucket_start_unix,
                bucket_duration_secs,
                reason,
            );
        }
        let contributor_count = u32::try_from(self.handshake_success).unwrap_or(u32::MAX);
        let Self {
            handshake_success,
            handshake_pow_rejects,
            pow_rejects_by_reason,
            handshake_downgrades,
            handshake_timeouts,
            handshake_other_failures,
            throttle_congestion,
            throttle_cooldown,
            throttle_emergency,
            throttle_remote,
            active,
            rtt,
            bytes_verified,
            gar_counts,
        } = self;
        let (active_mean, active_max) = active.into_summary();
        let percentiles = rtt
            .into_percentiles()
            .into_iter()
            .map(|(label, value)| SoranetLatencyPercentileV1::new(label, value))
            .collect();
        let gar_abuse_counts = gar_counts
            .into_iter()
            .map(|(hash, count)| SoranetGarAbuseCountV1::new(hash, count))
            .collect();
        let pow_rejects_by_reason = pow_rejects_by_reason
            .into_iter()
            .map(|(reason, count)| SoranetPowFailureCountV1 { reason, count })
            .collect();
        SoranetPrivacyBucketMetricsV1 {
            mode,
            bucket_start_unix,
            bucket_duration_secs,
            contributor_count,
            handshake_accept_total: handshake_success,
            handshake_pow_reject_total: handshake_pow_rejects,
            pow_rejects_by_reason,
            handshake_downgrade_total: handshake_downgrades,
            handshake_timeout_total: handshake_timeouts,
            handshake_other_failure_total: handshake_other_failures,
            throttle_congestion_total: throttle_congestion,
            throttle_cooldown_total: throttle_cooldown,
            throttle_emergency_total: throttle_emergency,
            throttle_remote_total: throttle_remote,
            active_circuits_mean: active_mean,
            active_circuits_max: active_max,
            verified_bytes_total: bytes_verified,
            rtt_percentiles_ms: percentiles,
            gar_abuse_counts,
            suppressed: false,
            suppression_reason: None,
        }
    }
}
#[derive(Debug)]
struct CollectorShareAccumulator {
    bucket_start_unix: u64,
    bucket_duration_secs: u32,
    mode: SoranetPrivacyModeV1,
    shares: BTreeMap<SoranetPrivacyCollectorIdV1, SoranetPrivacyPrioShareV1>,
}
impl CollectorShareAccumulator {
    fn new(bucket_start_unix: u64, bucket_duration_secs: u32, mode: SoranetPrivacyModeV1) -> Self {
        Self {
            bucket_start_unix,
            bucket_duration_secs,
            mode,
            shares: BTreeMap::new(),
        }
    }
    fn insert(&mut self, share: SoranetPrivacyPrioShareV1) -> Result<(), PrivacyShareError> {
        if share.bucket_start_unix != self.bucket_start_unix {
            return Err(PrivacyShareError::BucketAlignmentMismatch {
                bucket_start: share.bucket_start_unix,
                bucket_secs: u64::from(self.bucket_duration_secs),
            });
        }
        if share.bucket_duration_secs != self.bucket_duration_secs {
            return Err(PrivacyShareError::BucketDurationMismatch {
                expected: self.bucket_duration_secs,
                received: share.bucket_duration_secs,
            });
        }
        if share.mode != self.mode {
            return Err(PrivacyShareError::ModeMismatch {
                expected: self.mode,
                received: share.mode,
            });
        }
        if !share.rtt_bucket_shares.is_empty() && share.rtt_bucket_shares.len() != RTT_BUCKET_COUNT
        {
            return Err(PrivacyShareError::HistogramLengthMismatch {
                expected: RTT_BUCKET_COUNT,
                received: share.rtt_bucket_shares.len(),
            });
        }
        if share.gar_abuse_shares.len() > MAX_GAR_CATEGORIES_PER_SHARE {
            return Err(PrivacyShareError::TooManyGarCategories {
                maximum: MAX_GAR_CATEGORIES_PER_SHARE,
                received: share.gar_abuse_shares.len(),
            });
        }
        if let Some(existing) = self.shares.get(&share.collector_id) {
            if existing == &share {
                return Ok(());
            }
            return Err(PrivacyShareError::ConflictingCollectorShare {
                collector_id: share.collector_id,
            });
        }
        self.shares.insert(share.collector_id, share);
        Ok(())
    }
    fn ready(&self, expected_shares: u16) -> bool {
        u16::try_from(self.shares.len()).unwrap_or(u16::MAX) >= expected_shares.max(1)
    }
    fn combine(
        &self,
        config: &PrivacyBucketConfig,
    ) -> Result<SoranetPrivacyBucketMetricsV1, PrivacyShareError> {
        let mut totals = CombinedShareTotals::default();
        for share in self.shares.values() {
            totals.add_share(share)?;
        }
        totals.finalize(
            self.mode,
            self.bucket_start_unix,
            self.bucket_duration_secs,
            config,
        )
    }
}
#[derive(Debug)]
struct CombinedShareTotals {
    handshake_success: i128,
    handshake_pow_rejects: i128,
    handshake_downgrades: i128,
    handshake_timeouts: i128,
    handshake_other_failures: i128,
    throttle_congestion: i128,
    throttle_cooldown: i128,
    throttle_emergency: i128,
    throttle_remote: i128,
    active_sum: i128,
    active_samples: i128,
    active_max: Option<u64>,
    verified_bytes: i128,
    rtt_counts: [i128; RTT_BUCKET_COUNT],
    gar_counts: BTreeMap<[u8; 8], i128>,
    suppressed_all: bool,
}
impl Default for CombinedShareTotals {
    fn default() -> Self {
        Self {
            handshake_success: 0,
            handshake_pow_rejects: 0,
            handshake_downgrades: 0,
            handshake_timeouts: 0,
            handshake_other_failures: 0,
            throttle_congestion: 0,
            throttle_cooldown: 0,
            throttle_remote: 0,
            throttle_emergency: 0,
            active_sum: 0,
            active_samples: 0,
            active_max: None,
            verified_bytes: 0,
            rtt_counts: [0; RTT_BUCKET_COUNT],
            gar_counts: BTreeMap::new(),
            suppressed_all: true,
        }
    }
}
impl CombinedShareTotals {
    fn add_share(&mut self, share: &SoranetPrivacyPrioShareV1) -> Result<(), PrivacyShareError> {
        self.handshake_success = checked_add_i128(
            self.handshake_success,
            share.handshake_accept_share.into(),
            "handshake_accept",
        )?;
        self.handshake_pow_rejects = checked_add_i128(
            self.handshake_pow_rejects,
            share.handshake_pow_reject_share.into(),
            "handshake_pow_reject",
        )?;
        self.handshake_downgrades = checked_add_i128(
            self.handshake_downgrades,
            share.handshake_downgrade_share.into(),
            "handshake_downgrade",
        )?;
        self.handshake_timeouts = checked_add_i128(
            self.handshake_timeouts,
            share.handshake_timeout_share.into(),
            "handshake_timeout",
        )?;
        self.handshake_other_failures = checked_add_i128(
            self.handshake_other_failures,
            share.handshake_other_failure_share.into(),
            "handshake_other_failure",
        )?;
        self.throttle_congestion = checked_add_i128(
            self.throttle_congestion,
            share.throttle_congestion_share.into(),
            "throttle_congestion",
        )?;
        self.throttle_cooldown = checked_add_i128(
            self.throttle_cooldown,
            share.throttle_cooldown_share.into(),
            "throttle_cooldown",
        )?;
        self.throttle_emergency = checked_add_i128(
            self.throttle_emergency,
            share.throttle_emergency_share.into(),
            "throttle_emergency",
        )?;
        self.throttle_remote = checked_add_i128(
            self.throttle_remote,
            share.throttle_remote_share.into(),
            "throttle_remote",
        )?;
        self.active_sum = checked_add_i128(
            self.active_sum,
            share.active_circuits_sum_share.into(),
            "active_circuits_sum",
        )?;
        self.active_samples = checked_add_i128(
            self.active_samples,
            share.active_circuits_sample_share.into(),
            "active_circuits_samples",
        )?;
        if let Some(max) = share.active_circuits_max_observed {
            self.active_max = Some(self.active_max.map_or(max, |current| current.max(max)));
        }
        self.verified_bytes = checked_add_i128(
            self.verified_bytes,
            share.verified_bytes_share.into(),
            "verified_bytes",
        )?;
        if share.rtt_bucket_shares.is_empty() {
            // No observations contributed by this share.
        } else {
            for (slot, contribution) in self
                .rtt_counts
                .iter_mut()
                .zip(share.rtt_bucket_shares.iter())
            {
                *slot = checked_add_i128(*slot, (*contribution).into(), "rtt_bucket")?;
            }
        }
        for SoranetGarAbuseShareV1 {
            category_hash,
            count_share,
        } in &share.gar_abuse_shares
        {
            let entry = self.gar_counts.entry(*category_hash).or_insert(0);
            *entry = checked_add_i128(*entry, (*count_share).into(), "gar_abuse_counts")?;
        }
        self.suppressed_all &= share.suppressed;
        Ok(())
    }
    fn finalize(
        self,
        mode: SoranetPrivacyModeV1,
        bucket_start_unix: u64,
        bucket_duration_secs: u32,
        config: &PrivacyBucketConfig,
    ) -> Result<SoranetPrivacyBucketMetricsV1, PrivacyShareError> {
        let handshake_success =
            ensure_non_negative_u64(self.handshake_success, "handshake_accept")?;
        let handshake_pow =
            ensure_non_negative_u64(self.handshake_pow_rejects, "handshake_pow_reject")?;
        let handshake_downgrade =
            ensure_non_negative_u64(self.handshake_downgrades, "handshake_downgrade")?;
        let handshake_timeout =
            ensure_non_negative_u64(self.handshake_timeouts, "handshake_timeout")?;
        let handshake_other =
            ensure_non_negative_u64(self.handshake_other_failures, "handshake_other_failure")?;
        let throttle_congestion =
            ensure_non_negative_u64(self.throttle_congestion, "throttle_congestion")?;
        let throttle_cooldown =
            ensure_non_negative_u64(self.throttle_cooldown, "throttle_cooldown")?;
        let throttle_remote = ensure_non_negative_u64(self.throttle_remote, "throttle_remote")?;
        let throttle_emergency =
            ensure_non_negative_u64(self.throttle_emergency, "throttle_emergency")?;
        let active_sum = ensure_non_negative_u128(self.active_sum, "active_circuits_sum")?;
        let active_samples =
            ensure_non_negative_u64(self.active_samples, "active_circuits_samples")?;
        let verified_bytes = ensure_non_negative_u128(self.verified_bytes, "verified_bytes")?;
        let rtt_counts = ensure_non_negative_histogram(&self.rtt_counts)?;
        let mut gar_counts = BTreeMap::new();
        for (hash, count) in self.gar_counts {
            let value = ensure_non_negative_u64(count, "gar_abuse_counts")?;
            if value > 0 {
                gar_counts.insert(hash, value);
            }
        }
        let suppression_reason = if handshake_success < config.min_contributors {
            Some(SoranetPrivacySuppressionReasonV1::InsufficientContributors)
        } else if self.suppressed_all {
            Some(SoranetPrivacySuppressionReasonV1::CollectorSuppressed)
        } else {
            None
        };
        if let Some(reason) = suppression_reason {
            return Ok(SoranetPrivacyBucketMetricsV1::suppressed_with_reason(
                mode,
                bucket_start_unix,
                bucket_duration_secs,
                reason,
            ));
        }
        let stats = BucketStats {
            handshake_success,
            handshake_pow_rejects: handshake_pow,
            pow_rejects_by_reason: BTreeMap::new(),
            handshake_downgrades: handshake_downgrade,
            handshake_timeouts: handshake_timeout,
            handshake_other_failures: handshake_other,
            throttle_congestion,
            throttle_cooldown,
            throttle_emergency,
            throttle_remote,
            active: ActiveAccumulator {
                total: active_sum,
                count: active_samples,
                max: self.active_max.unwrap_or(0),
            },
            rtt: LatencyHistogram::from_counts(&rtt_counts),
            bytes_verified: verified_bytes,
            gar_counts,
        };
        let bucket_idx = bucket_start_unix / config.bucket_secs;
        Ok(stats.into_metrics(mode, bucket_idx, None, config))
    }
}
fn checked_add_i128(lhs: i128, rhs: i128, field: &'static str) -> Result<i128, PrivacyShareError> {
    lhs.checked_add(rhs)
        .ok_or(PrivacyShareError::AggregateOverflow { field })
}
fn ensure_non_negative_u64(value: i128, field: &'static str) -> Result<u64, PrivacyShareError> {
    if value < 0 {
        return Err(PrivacyShareError::NegativeAggregate { field, value });
    }
    u64::try_from(value).map_err(|_| PrivacyShareError::AggregateOverflow { field })
}
fn ensure_non_negative_u128(value: i128, field: &'static str) -> Result<u128, PrivacyShareError> {
    if value < 0 {
        return Err(PrivacyShareError::NegativeAggregate { field, value });
    }
    u128::try_from(value).map_err(|_| PrivacyShareError::AggregateOverflow { field })
}
fn ensure_non_negative_histogram(counts: &[i128]) -> Result<Vec<u64>, PrivacyShareError> {
    let mut result = Vec::with_capacity(counts.len());
    for value in counts {
        result.push(ensure_non_negative_u64(*value, "rtt_bucket")?);
    }
    Ok(result)
}
#[derive(Debug, Clone, Copy, Default)]
struct ActiveAccumulator {
    total: u128,
    count: u64,
    max: u64,
}
impl ActiveAccumulator {
    fn record(&mut self, sample: u64) {
        self.total = self.total.saturating_add(u128::from(sample));
        self.count = self.count.saturating_add(1);
        if self.count == 1 || sample > self.max {
            self.max = sample;
        }
    }
    fn into_summary(self) -> (Option<u64>, Option<u64>) {
        if self.count == 0 {
            return (None, None);
        }
        let avg_raw = self.total / u128::from(self.count);
        let avg = u64::try_from(avg_raw).unwrap_or(u64::MAX);
        (Some(avg), Some(self.max))
    }
}
#[derive(Debug, Clone)]
struct LatencyHistogram {
    buckets: [u64; RTT_BUCKET_BOUNDS_MS.len() + 1],
    total: u64,
}
impl Default for LatencyHistogram {
    fn default() -> Self {
        Self {
            buckets: [0; RTT_BUCKET_BOUNDS_MS.len() + 1],
            total: 0,
        }
    }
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
    fn merge_counts(&mut self, counts: &[u64]) {
        debug_assert_eq!(counts.len(), RTT_BUCKET_COUNT);
        let added: u64 = counts.iter().sum();
        self.total = self.total.saturating_add(added);
        for (slot, addition) in self.buckets.iter_mut().zip(counts.iter()) {
            *slot = slot.saturating_add(*addition);
        }
    }
    fn from_counts(counts: &[u64]) -> Self {
        let mut histogram = Self::default();
        if !counts.is_empty() {
            histogram.merge_counts(counts);
        }
        histogram
    }
    fn into_percentiles(self) -> Vec<(String, u64)> {
        if self.total == 0 {
            return Vec::new();
        }
        let mut result = Vec::with_capacity(RTT_PERCENTILES.len());
        for spec in RTT_PERCENTILES {
            let numerator = u128::from(spec.numerator);
            let denominator = u128::from(spec.denominator);
            let total = u128::from(self.total);
            let rank_raw = (total
                .saturating_mul(numerator)
                .saturating_add(denominator.saturating_sub(1)))
                / denominator;
            let rank = u64::try_from(rank_raw).unwrap_or(u64::MAX).max(1);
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
                            .map_or(1_000, |bound| bound.saturating_add(1_000))
                    };
                    break;
                }
            }
            result.push((spec.label.to_string(), value));
        }
        result
    }
}
fn bucket_index(timestamp: SystemTime, bucket_secs: u64) -> u64 {
    if bucket_secs == 0 {
        return 0;
    }
    timestamp
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs() / bucket_secs)
}
fn gar_category_hash(category: &str) -> [u8; 8] {
    let mut hasher = Blake3Hasher::new();
    hasher.update(category.trim().as_bytes());
    let digest = hasher.finalize();
    let mut truncated = [0u8; 8];
    truncated.copy_from_slice(&digest.as_bytes()[..8]);
    truncated
}
impl From<SoranetPrivacyHandshakeFailureV1> for HandshakeFailure {
    fn from(value: SoranetPrivacyHandshakeFailureV1) -> Self {
        match value {
            SoranetPrivacyHandshakeFailureV1::Pow => HandshakeFailure::Pow {
                reason: SoranetPowFailureReasonV1::InvalidSolution,
            },
            SoranetPrivacyHandshakeFailureV1::Timeout => HandshakeFailure::Timeout,
            SoranetPrivacyHandshakeFailureV1::Downgrade => HandshakeFailure::Downgrade,
            SoranetPrivacyHandshakeFailureV1::Other => HandshakeFailure::Other,
        }
    }
}
impl From<SoranetPrivacyThrottleScopeV1> for PrivacyThrottleScope {
    fn from(value: SoranetPrivacyThrottleScopeV1) -> Self {
        match value {
            SoranetPrivacyThrottleScopeV1::Congestion => PrivacyThrottleScope::Congestion,
            SoranetPrivacyThrottleScopeV1::Cooldown => PrivacyThrottleScope::Cooldown,
            SoranetPrivacyThrottleScopeV1::Emergency => PrivacyThrottleScope::Emergency,
            SoranetPrivacyThrottleScopeV1::RemoteQuota => PrivacyThrottleScope::RemoteQuota,
        }
    }
}
