//! Per-stream timing hint for compression and public gossip credit runs.

use super::record::GossipPath;
use std::time::Duration;
use tokio::time::Instant;

const DELAY: Duration = Duration::from_millis(20);
const SHORT: Duration = Duration::from_millis(4);
// A short wait can still include a nearby network hop. Keep the broader
// compression hint independent of the stricter gate for reserving credits.
const FAST_GRANT: Duration = Duration::from_millis(1);
const REQUIRED_SAMPLES: i8 = 2;

/// Request-to-grant time includes scheduling and admission delays. It can
/// guide encoding and requests. The receiver enforces all limits independently.
#[derive(Default)]
pub(super) struct PathDelay {
    pending: Option<(u64, Instant)>,
    // Negative for short waits, positive for delayed waits.
    streak: i8,
    fast_grants: i8,
}

impl PathDelay {
    /// Sample one Low request at a time, even if the queue never drains.
    /// Overlapping requests cannot turn one stall into multiple samples.
    pub(super) fn sent(&mut self, sequence: u64) {
        self.pending
            .get_or_insert_with(|| (sequence, Instant::now()));
    }

    /// Finish at most one sample for an authenticated Low grant.
    pub(super) fn granted(&mut self, sequence: u64) {
        let Some((_, sent)) = self.pending.take_if(|(seq, _)| *seq == sequence) else {
            return;
        };
        let wait = sent.elapsed();
        self.fast_grants = if wait <= FAST_GRANT {
            (self.fast_grants + 1).min(REQUIRED_SAMPLES)
        } else {
            0
        };
        self.streak = if wait >= DELAY {
            (self.streak.max(0) + 1).min(REQUIRED_SAMPLES)
        } else if wait <= SHORT {
            (self.streak.min(0) - 1).max(-REQUIRED_SAMPLES)
        } else {
            0
        };
    }

    /// Runs avoid control wakeups on very fast links and round trips on
    /// delayed links. Intermediate waits keep ordinary credit requests.
    pub(super) fn allows_run(&self) -> bool {
        self.fast_grants == REQUIRED_SAMPLES || self.streak == REQUIRED_SAMPLES
    }

    /// Require two consecutive observations. One contrary sample restores
    /// the default before the other extreme can become active.
    pub(super) fn path(&self) -> GossipPath {
        if self.streak == REQUIRED_SAMPLES {
            GossipPath::Delayed
        } else if self.streak == -REQUIRED_SAMPLES {
            GossipPath::Short
        } else {
            GossipPath::Unknown
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn requires_consecutive_samples_and_resets_on_one_fast_grant() {
        let mut path = PathDelay::default();
        assert_eq!(path.path(), GossipPath::Unknown);
        use GossipPath::{Delayed, Short, Unknown};
        for (sequence, millis, expected) in [
            (1, 80, Unknown),
            (2, 19, Unknown),
            (3, 20, Unknown),
            (4, 20, Delayed),
            (5, 160, Delayed),
            (6, 1, Unknown),
            (7, 4, Short),
            (8, 1, Short),
            (9, 5, Unknown),
            (10, 4, Unknown),
            (11, 4, Short),
            (12, 20, Unknown),
            (13, 20, Delayed),
        ] {
            path.sent(sequence);
            tokio::time::advance(Duration::from_millis(millis)).await;
            path.granted(sequence);
            assert_eq!(path.path(), expected, "sequence {sequence}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn credit_runs_have_a_tighter_short_threshold_than_compression() {
        use GossipPath::{Delayed, Short, Unknown};
        let mut path = PathDelay::default();
        for (sequence, micros, expected, allows_run) in [
            (1, 4000, Unknown, false),
            (2, 4000, Short, false),
            (3, 1000, Short, false),
            (4, 1000, Short, true),
            (5, 1001, Short, false),
            (6, 999, Short, false),
            (7, 20_000, Unknown, false),
            (8, 20_000, Delayed, true),
            (9, 0, Unknown, false),
            (10, 0, Short, true),
        ] {
            path.sent(sequence);
            tokio::time::advance(Duration::from_micros(micros)).await;
            path.granted(sequence);
            assert_eq!(path.path(), expected, "sequence {sequence}");
            assert_eq!(path.allows_run(), allows_run, "sequence {sequence}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_matching_grant_spends_a_sample_once() {
        let mut path = PathDelay::default();
        path.sent(1);
        for sequence in 2..=8 {
            path.sent(sequence);
        }
        tokio::time::advance(DELAY).await;
        path.granted(1);
        path.granted(1);
        assert_eq!(path.path(), GossipPath::Unknown);

        path.sent(9);
        for sequence in 2..=8 {
            path.granted(sequence);
        }
        tokio::time::advance(DELAY).await;
        path.granted(9);
        assert_eq!(path.path(), GossipPath::Delayed);
    }
}
