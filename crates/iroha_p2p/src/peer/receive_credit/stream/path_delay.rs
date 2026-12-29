//! Per-stream timing hint for compression and delayed tail markers.

use super::record::GossipPath;
use std::time::Duration;
use tokio::time::Instant;

const DELAY: Duration = Duration::from_millis(20);
const REQUIRED_SAMPLES: u8 = 2;

/// Request-to-grant time includes scheduling and admission delays. It can
/// guide encoding and tail markers. The receiver enforces all limits independently.
#[derive(Default)]
pub(super) struct PathDelay {
    pending: Option<(u64, Instant)>,
    streak: u8,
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
        self.streak = if sent.elapsed() >= DELAY {
            (self.streak + 1).min(REQUIRED_SAMPLES)
        } else {
            0
        };
    }

    /// Require two consecutive delayed grants. One faster grant restores the default.
    pub(super) fn path(&self) -> GossipPath {
        if self.streak == REQUIRED_SAMPLES {
            GossipPath::Delayed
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
        use GossipPath::{Delayed, Unknown};
        for (sequence, millis, expected) in [
            (1, 80, Unknown),
            (2, 19, Unknown),
            (3, 20, Unknown),
            (4, 20, Delayed),
            (5, 160, Delayed),
            (6, 1, Unknown),
            (7, 4, Unknown),
            (8, 1, Unknown),
            (9, 5, Unknown),
            (10, 4, Unknown),
            (11, 4, Unknown),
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
    async fn delayed_hint_includes_twenty_milliseconds_and_resets_just_below_it() {
        use GossipPath::{Delayed, Unknown};
        let mut path = PathDelay::default();
        for (sequence, micros, expected) in [
            (1, 20_000, Unknown),
            (2, 20_000, Delayed),
            (3, 19_999, Unknown),
            (4, 20_000, Unknown),
            (5, 19_999, Unknown),
            (6, 20_000, Unknown),
            (7, 20_000, Delayed),
            (8, 0, Unknown),
        ] {
            path.sent(sequence);
            tokio::time::advance(Duration::from_micros(micros)).await;
            path.granted(sequence);
            assert_eq!(path.path(), expected, "sequence {sequence}");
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
