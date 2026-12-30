//! Observations for one Torii endpoint. Rates describe that peer, including any
//! catch-up, so they cannot be added together or treated as network throughput.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use crate::fetch::StatusPayload;

const WINDOW: Duration = Duration::from_secs(60);
// A minute at the CLI's 200 ms minimum interval, with room for jitter.
const MAX_SAMPLES: usize = 320;
const STALL_AFTER: Duration = Duration::from_secs(15);

/// Local work observed between successful status samples.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Progress {
    /// No fresh observation.
    #[default]
    Unknown,
    /// No queued or in-flight work and no height advance.
    Idle,
    /// Work is queued and no progress has been seen yet.
    Pending,
    /// Height advanced or the queue shrank on the latest observation.
    Advancing,
    /// Work persisted without either sign of progress.
    Stalled,
}

impl Progress {
    /// Human-readable progress for the dashboard.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Idle => "idle",
            Self::Pending => "pending",
            Self::Advancing => "advancing",
            Self::Stalled => "stalled",
        }
    }
}

/// Snapshot of one peer's recent observations at the current display time.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Assessment {
    /// Local time since the last distinct Torii observation.
    pub(crate) age: Option<Duration>,
    /// A last observation exists but is too old to describe current state.
    pub(crate) stale: bool,
    /// Distance below the highest fresh observed height.
    pub(crate) lag: Option<u64>,
    /// Change in this peer's approved counter per second.
    pub(crate) tps: Option<f64>,
    /// Change in this peer's rejected counter per second.
    pub(crate) rejected_per_sec: Option<f64>,
    /// Percent of this peer's observed transaction outcomes rejected.
    pub(crate) reject_pct: Option<f64>,
    /// Nearest-rank p95 over distinct observed committed heights.
    pub(crate) commit_p95_ms: Option<u64>,
    /// Signed change in queued plus in-flight work over the sample window.
    pub(crate) queue_delta: Option<i128>,
    /// Work and block progress at this peer.
    pub(crate) progress: Progress,
    /// A fresh local lane observation is ahead of its global merge frontier.
    pub(crate) unmerged: bool,
    /// The peer explicitly reports queue saturation.
    pub(crate) saturated: bool,
    /// Number of lanes reported sealed awaiting governance manifests.
    pub(crate) sealed_lanes: u32,
}

impl Assessment {
    /// Keep the table cell short while distinguishing an empty queue from no work.
    pub(crate) fn compact_progress(&self) -> &'static str {
        if self.unmerged && self.progress == Progress::Idle {
            "unmerged"
        } else {
            self.progress.label()
        }
    }

    /// Global catch-up and a remaining local merge gap can coexist.
    pub(crate) fn progress_description(&self) -> String {
        if self.unmerged && self.progress != Progress::Idle {
            format!("{} · unmerged", self.progress.label())
        } else {
            self.compact_progress().to_owned()
        }
    }
}

// Avoid retaining full status documents, which include catalogs and governance data.
struct Sample {
    observed_ms: u64,
    received: Instant,
    height: u64,
    approved: u64,
    rejected: u64,
    queue: u64,
    // Populated once per new height. An idle peer must not repeatedly contribute
    // its last commit time or keep it alive in the window indefinitely.
    commit_ms: Option<u64>,
}

/// Bounded contiguous history for one endpoint.
#[derive(Default)]
pub(crate) struct History {
    samples: VecDeque<Sample>,
    last_observation: Option<(u64, Instant)>,
    pending_since: Option<Instant>,
    // Compute the percentile and window deltas on ingestion, once per peer update.
    latest: Assessment,
}

impl History {
    /// Break the rate and progress windows on a failed poll, retaining last-seen age.
    pub(crate) fn interrupted(&mut self) {
        self.samples.clear();
        self.pending_since = None;
        self.latest = Assessment::default();
    }

    /// Record a successful poll, using the peer clock only for within-peer deltas.
    pub(crate) fn record(&mut self, status: &StatusPayload, now: Instant) {
        let observed_ms = status.observed_at_ms;
        if self
            .last_observation
            .is_none_or(|(ms, _)| ms != observed_ms)
        {
            self.last_observation = Some((observed_ms, now));
        }
        if let Some(previous) = self.samples.back() {
            if observed_ms == previous.observed_ms {
                // Re-reading a cached observation must not refresh its age.
                return;
            }
            if observed_ms < previous.observed_ms
                || status.blocks < previous.height
                || status.txs_approved < previous.approved
                || status.txs_rejected < previous.rejected
                || now.saturating_duration_since(previous.received) > WINDOW
            {
                self.interrupted();
            }
        }

        let previous = self.samples.back();
        let advanced =
            previous.is_some_and(|s| status.blocks > s.height || status.queue_size < s.queue);
        let progress = if advanced || status.queue_size == 0 {
            self.pending_since = (status.queue_size > 0).then_some(now);
            if advanced {
                Progress::Advancing
            } else {
                Progress::Idle
            }
        } else {
            let since = *self.pending_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= STALL_AFTER {
                Progress::Stalled
            } else {
                Progress::Pending
            }
        };
        let new_block = status.blocks > 0 && previous.is_none_or(|s| status.blocks > s.height);
        self.samples.push_back(Sample {
            observed_ms,
            received: now,
            height: status.blocks,
            approved: status.txs_approved,
            rejected: status.txs_rejected,
            queue: status.queue_size,
            commit_ms: new_block.then_some(status.commit_time_ms),
        });
        while self.samples.front().is_some_and(|s| {
            self.samples.len() > MAX_SAMPLES
                || now.saturating_duration_since(s.received) > WINDOW
                || Duration::from_millis(observed_ms - s.observed_ms) > WINDOW
        }) {
            self.samples.pop_front();
        }

        let consensus = status.sumeragi.as_ref();
        self.latest = Assessment {
            progress,
            commit_p95_ms: self.commit_p95_ms(),
            saturated: consensus.is_some_and(|s| s.tx_queue_saturated),
            sealed_lanes: consensus.map_or(0, |s| s.lane_governance_sealed_total),
            ..Assessment::default()
        };
        if let Some(first) = self.samples.front()
            && observed_ms > first.observed_ms
        {
            let seconds = Duration::from_millis(observed_ms - first.observed_ms).as_secs_f64();
            // Counter differences stay exact until conversion for display.
            #[allow(clippy::cast_precision_loss)]
            let approved = (status.txs_approved - first.approved) as f64;
            #[allow(clippy::cast_precision_loss)]
            let rejected = (status.txs_rejected - first.rejected) as f64;
            self.latest.tps = Some(approved / seconds);
            self.latest.rejected_per_sec = Some(rejected / seconds);
            if approved + rejected > 0.0 {
                self.latest.reject_pct = Some(100.0 * rejected / (approved + rejected));
            }
            self.latest.queue_delta = Some(i128::from(status.queue_size) - i128::from(first.queue));
        }
    }

    /// Queue readings in observation order, within the current uninterrupted window.
    pub(crate) fn queue_depths(&self) -> impl DoubleEndedIterator<Item = u64> {
        self.samples.iter().map(|s| s.queue)
    }

    /// Per-observation deltas. A reset or a failed poll starts a new window.
    pub(crate) fn approval_deltas(&self) -> impl DoubleEndedIterator<Item = u64> {
        self.samples
            .iter()
            .zip(self.samples.iter().skip(1))
            .map(|(start, end)| end.approved - start.approved)
    }

    /// One commit time per distinct observed height, oldest first.
    pub(crate) fn commit_times(&self) -> impl DoubleEndedIterator<Item = u64> {
        self.samples.iter().filter_map(|s| s.commit_ms)
    }

    fn commit_p95_ms(&self) -> Option<u64> {
        let mut times: Vec<_> = self.commit_times().collect();
        let rank = (times.len() * 95).div_ceil(100);
        let (_, value, _) = times.select_nth_unstable(rank.checked_sub(1)?);
        Some(*value)
    }

    /// Only reachable peers with advancing observations can establish the current tip.
    pub(crate) fn fresh_height(&self, now: Instant, refresh: Duration) -> Option<u64> {
        let last = self.samples.back()?;
        (!self.assess(now, refresh, None).stale).then_some(last.height)
    }

    /// Compute freshness and lag relative to the same display time as other peers.
    pub(crate) fn assess(&self, now: Instant, refresh: Duration, tip: Option<u64>) -> Assessment {
        let age = self
            .last_observation
            .map(|(_, at)| now.saturating_duration_since(at));
        let stale =
            age.is_some_and(|age| age >= refresh.saturating_mul(3).max(Duration::from_secs(5)));
        if let Some(sample) = self.samples.back()
            && !stale
        {
            Assessment {
                age,
                lag: tip.map(|height| height.saturating_sub(sample.height)),
                ..self.latest
            }
        } else {
            Assessment {
                age,
                stale,
                ..Assessment::default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_torii_shared::status::SumeragiConsensusStatus;

    const REFRESH: Duration = Duration::from_secs(1);

    #[test]
    fn rates_use_peer_elapsed_time_and_exact_counter_differences() {
        let mut history = History::default();
        let now = Instant::now();
        let mut status = StatusPayload {
            observed_at_ms: 10_000,
            blocks: u64::MAX - 5,
            txs_approved: u64::MAX - 12,
            txs_rejected: 8,
            queue_size: u64::MAX,
            ..StatusPayload::default()
        };
        history.record(&status, now);
        assert_eq!(history.assess(now, REFRESH, None).tps, None);
        status.observed_at_ms += 1_500;
        status.txs_approved += 12;
        status.txs_rejected += 3;
        status.queue_size = 0;
        let later = now + REFRESH;
        history.record(&status, later);
        let a = history.assess(later, REFRESH, Some(u64::MAX));
        assert_eq!(a.lag, Some(5));
        assert_eq!(a.tps, Some(8.0));
        assert_eq!(history.approval_deltas().collect::<Vec<_>>(), [12]);
        assert_eq!(history.queue_depths().collect::<Vec<_>>(), [u64::MAX, 0]);
        assert_eq!(history.commit_times().count(), 1);
        assert_eq!(a.rejected_per_sec, Some(2.0));
        assert_eq!(a.reject_pct, Some(20.0));
        assert_eq!(a.queue_delta, Some(-i128::from(u64::MAX)));
        assert_eq!(a.progress.label(), "advancing");
    }

    #[test]
    fn cached_observations_age_out_even_with_successful_polls() {
        let mut history = History::default();
        let now = Instant::now();
        let status = StatusPayload {
            blocks: 55,
            observed_at_ms: 123,
            sumeragi: Some(SumeragiConsensusStatus {
                tx_queue_saturated: true,
                lane_governance_sealed_total: 2,
                ..SumeragiConsensusStatus::default()
            }),
            ..StatusPayload::default()
        };
        history.record(&status, now);
        let a = history.assess(now, REFRESH, None);
        assert!(a.saturated);
        assert_eq!(a.sealed_lanes, 2);
        let later = now + Duration::from_secs(5);
        history.record(&status, later);
        assert_eq!(history.fresh_height(later, 2 * REFRESH), Some(55));
        assert_eq!(history.fresh_height(later, REFRESH), None);
        let a = history.assess(later, REFRESH, Some(56));
        assert_eq!(a.age, Some(Duration::from_secs(5)));
        assert!(a.stale);
        assert_eq!(a.lag, None);
        assert_eq!(a.progress.label(), "unknown");
        assert_eq!(a.commit_p95_ms, None);
        assert!(!a.saturated);
    }

    #[test]
    fn interruptions_and_regressions_require_a_new_baseline() {
        let mut history = History::default();
        let now = Instant::now();
        let mut status = StatusPayload {
            observed_at_ms: 100,
            blocks: 5,
            txs_approved: 30,
            txs_rejected: 10,
            ..StatusPayload::default()
        };
        history.record(&status, now);
        history.interrupted();
        assert_eq!(history.fresh_height(now, REFRESH), None);
        assert_eq!(
            history.assess(now + REFRESH, REFRESH, None).age,
            Some(REFRESH)
        );
        for (step, (ms, blocks, approved, rejected)) in [
            (200, 9, 100, 12), // recovered
            (300, 9, 0, 12),   // approved reset
            (400, 9, 1, 0),    // rejected reset
            (500, 8, 2, 1),    // lower height
            (450, 8, 3, 2),    // backwards observation clock
        ]
        .into_iter()
        .enumerate()
        {
            status.observed_at_ms = ms;
            status.blocks = blocks;
            status.txs_approved = approved;
            status.txs_rejected = rejected;
            let at = now + Duration::from_secs(step as u64 + 1);
            history.record(&status, at);
            let a = history.assess(at, REFRESH, None);
            assert_eq!(a.tps, None);
            assert_eq!(a.rejected_per_sec, None);
            assert_eq!(a.queue_delta, None);
        }
    }

    #[test]
    fn stalls_require_continuous_queued_work_without_observed_progress() {
        let mut history = History::default();
        let now = Instant::now();
        let mut observe = |seconds, queue_size, blocks| {
            let at = now + Duration::from_secs(seconds);
            history.record(
                &StatusPayload {
                    observed_at_ms: seconds * 1_000,
                    blocks,
                    queue_size,
                    ..StatusPayload::default()
                },
                at,
            );
            history.assess(at, REFRESH, None)
        };
        assert_eq!(observe(1, 0, 0).progress.label(), "idle");
        let idle = observe(31, 0, 0);
        assert_eq!(idle.progress, Progress::Idle);
        assert_eq!(idle.reject_pct, None);
        assert_eq!(idle.commit_p95_ms, None);
        assert_eq!(observe(32, 2, 0).progress.label(), "pending");
        assert_eq!(observe(46, 3, 0).progress, Progress::Pending);
        assert_eq!(observe(47, 3, 0).progress.label(), "stalled");
        assert_eq!(observe(48, 3, 1).progress, Progress::Advancing);
        assert_eq!(observe(49, 3, 1).progress, Progress::Pending);
        assert_eq!(observe(50, 1, 1).progress, Progress::Advancing);
        assert_eq!(observe(64, 1, 1).progress, Progress::Pending);
    }

    #[test]
    fn commit_percentile_counts_each_height_once_and_expires_idle_samples() {
        let mut history = History::default();
        let now = Instant::now();
        let mut status = StatusPayload::default();
        for seconds in 1..=81 {
            status.observed_at_ms = seconds * 1_000;
            status.blocks = seconds.min(20);
            status.commit_time_ms = status.blocks;
            let at = now + Duration::from_secs(seconds);
            history.record(&status, at);
            if seconds == 60 {
                assert_eq!(history.assess(at, REFRESH, None).commit_p95_ms, Some(19));
            }
        }
        assert_eq!(history.commit_p95_ms(), None);
        assert_eq!(history.samples.len(), 61);
        for _ in 0..MAX_SAMPLES {
            status.observed_at_ms += 1;
            history.record(&status, now + Duration::from_secs(82));
        }
        assert_eq!(history.samples.len(), MAX_SAMPLES);
    }
}
