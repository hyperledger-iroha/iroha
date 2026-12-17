//! Local sizing of fresh queue proposals using the Core's execution-time hint.

use std::time::Duration;

/// Queue-only speculative work since this worker's last fresh selection.
/// Leaders rotate, so one selection can cover several executions as a follower.
#[derive(Default)]
struct Observations {
    inputs: usize,
    elapsed_ns: u128,
    blocks: u64,
    /// Fastest observation at the largest observed block size.
    largest: (usize, Duration),
    slowest: (usize, Duration),
}

/// A follower learns from a complete execution even when another proposal later wins.
#[derive(Default)]
pub(super) struct ProposalSizing {
    observations: Observations,
    /// Last input limit and the Core hint under which we learned it.
    limit: Option<(usize, u32)>,
}

impl ProposalSizing {
    pub(super) fn observe(&mut self, inputs: usize, elapsed: Duration) {
        if inputs == 0 {
            return;
        }
        let seen = &mut self.observations;
        seen.inputs = seen.inputs.saturating_add(inputs);
        seen.elapsed_ns = seen.elapsed_ns.saturating_add(elapsed.as_nanos());
        seen.blocks = seen.blocks.saturating_add(1);
        if inputs > seen.largest.0 || (inputs == seen.largest.0 && elapsed < seen.largest.1) {
            seen.largest = (inputs, elapsed);
        }
        if elapsed >= seen.slowest.1 {
            seen.slowest = (inputs, elapsed);
        }
    }

    pub(super) fn input_limit(&mut self, budget_ms: u32) -> usize {
        if budget_ms == 0 {
            return 1;
        }
        let current = self.limit.map_or(usize::MAX, |(inputs, old_budget)| {
            usize::try_from(inputs as u128 * u128::from(budget_ms) / u128::from(old_budget))
                .unwrap_or(usize::MAX)
                .max(1)
        });
        let seen = std::mem::take(&mut self.observations);
        if seen.blocks == 0 {
            return current;
        }
        let budget = Duration::from_millis(u64::from(budget_ms));
        // Sum work and elapsed time before dividing. Averaging per-block rates
        // overweights tiny, fast blocks. Using only the longest block instead
        // makes the cap depend on how many peers proposed before our turn.
        let capacity = |inputs: usize, ns: u128| {
            usize::try_from(inputs as u128 * budget.as_nanos() / ns.max(1))
                .unwrap_or(usize::MAX)
                .max(1)
        };
        let estimate = capacity(seen.inputs, seen.elapsed_ns);
        let next = if seen.slowest.1 >= budget * 2 {
            // A major overrun must still back off immediately, even after a
            // long series of cheap speculative executions.
            current.min(capacity(seen.slowest.0, seen.slowest.1.as_nanos()))
        } else if seen.largest.1 > budget {
            // A cheap sparse block can hide an overloaded large block in
            // the mean. Require an affordable observation at that size.
            current
                .min(estimate)
                .min(capacity(seen.largest.0, seen.largest.1.as_nanos()))
        } else if seen.elapsed_ns > u128::from(seen.blocks) * budget.as_nanos() {
            current.min(estimate)
        } else if self.limit.is_none() && seen.largest.0 > 1 {
            // A single readiness transaction mostly measures fixed block work.
            // A completed batch gives us a first rate even when it was cheap.
            // Keep at least the batch size we already served within the hint,
            // but do not jump straight to the protocol ceiling on a burst.
            estimate.max(seen.largest.0)
        } else if seen.largest.0 >= current && estimate >= current {
            // Probe only with evidence that a block filled the learned cap
            // and the aggregate service rate can sustain at least that cap.
            estimate.clamp(current.saturating_add(1), current.saturating_mul(2))
        } else {
            // A sparse, affordable block establishes no pressure on a larger proposal.
            return current;
        };
        self.limit = Some((next, budget_ms));
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn over_budget_execution_sizes_future_proposals_and_fast_full_blocks_recover() {
        let mut sizing = ProposalSizing::default();
        assert_eq!(sizing.input_limit(500), usize::MAX);
        sizing.observe(1, Duration::from_millis(60));
        assert_eq!(sizing.input_limit(500), usize::MAX);
        sizing.observe(2048, Duration::from_secs(8));
        sizing.observe(1, Duration::from_millis(60));
        assert_eq!(sizing.input_limit(500), 128);
        sizing.observe(3, Duration::from_millis(50));
        assert_eq!(sizing.input_limit(500), 128);
        sizing.observe(128, Duration::from_millis(300));
        assert_eq!(sizing.input_limit(500), 213);
        assert_eq!(sizing.input_limit(1000), 426);
        sizing.observe(213, Duration::ZERO);
        assert_eq!(sizing.input_limit(500), 426);
        sizing.observe(1, Duration::from_secs(3));
        assert_eq!(sizing.input_limit(500), 1);
        sizing.observe(0, Duration::MAX);
        sizing.observe(1, Duration::from_millis(490));
        assert_eq!(sizing.input_limit(500), 2);
        assert_eq!(sizing.input_limit(0), 1);
    }

    #[test]
    fn first_affordable_batch_bounds_a_burst_before_any_overrun() {
        let mut sizing = ProposalSizing::default();
        sizing.observe(1, Duration::from_millis(45));
        assert_eq!(sizing.input_limit(500), usize::MAX);
        sizing.observe(50, Duration::from_millis(40));
        // A queue surge must no longer switch from 50 inputs to 20,000
        // without an intermediate execution. A rebuild learns nothing new.
        assert_eq!(sizing.input_limit(500), 625);
        assert_eq!(sizing.input_limit(500), 625);
        sizing.observe(625, Duration::from_millis(250));
        assert_eq!(sizing.input_limit(500), 1250);

        let mut follower = ProposalSizing::default();
        follower.observe(1, Duration::from_millis(450));
        follower.observe(800, Duration::from_millis(400));
        assert_eq!(follower.input_limit(500), 800);
        follower.observe(400, Duration::from_millis(120));
        assert_eq!(follower.input_limit(500), 800);
    }

    #[test]
    fn rotation_uses_total_service_instead_of_one_slow_follower_execution() {
        let observations = [(200, 250), (200, 300), (200, 300), (200, 650)];
        for offset in 0..observations.len() {
            let mut sizing = ProposalSizing::default();
            sizing.observe(400, Duration::from_secs(1));
            assert_eq!(sizing.input_limit(500), 200);
            for &(n, ms) in observations.iter().cycle().skip(offset).take(4) {
                sizing.observe(n, Duration::from_millis(ms));
            }
            // 800 inputs in 1500 ms support 266 per 500 ms. The slowest
            // observation alone would ratchet the local limit down to 153.
            assert_eq!(sizing.input_limit(500), 266);
            assert_eq!(sizing.input_limit(500), 266);
        }
    }

    #[test]
    fn persistent_pressure_and_major_overruns_reduce_the_limit() {
        let mut sizing = ProposalSizing::default();
        sizing.observe(500, Duration::from_millis(700));
        sizing.observe(250, Duration::from_millis(550));
        assert_eq!(sizing.input_limit(500), 300);
        sizing.observe(300, Duration::from_millis(200));
        sizing.observe(200, Duration::from_millis(1000));
        assert_eq!(sizing.input_limit(500), 100);
        sizing.observe(100, Duration::from_millis(120));
        sizing.observe(5, Duration::from_millis(30));
        assert_eq!(sizing.input_limit(500), 200, "growth is at most twofold");
    }

    #[test]
    fn sparse_blocks_cannot_mask_an_overloaded_largest_block() {
        for learned in [false, true] {
            let mut sizing = ProposalSizing::default();
            if learned {
                sizing.observe(2000, Duration::from_secs(1));
                assert_eq!(sizing.input_limit(500), 1000);
            }
            sizing.observe(50, Duration::from_millis(50));
            sizing.observe(1000, Duration::from_millis(900));
            assert_eq!(sizing.input_limit(500), 552);
            sizing.observe(500, Duration::from_millis(10));
            sizing.observe(600, Duration::from_millis(750));
            assert_eq!(sizing.input_limit(500), 400);
        }
    }

    #[test]
    fn sparse_rotations_and_zero_hint_preserve_previous_scale() {
        let mut sizing = ProposalSizing::default();
        sizing.observe(300, Duration::from_millis(750));
        assert_eq!(sizing.input_limit(0), 1);
        assert_eq!(sizing.input_limit(500), 200);
        sizing.observe(10, Duration::from_millis(20));
        sizing.observe(2, Duration::from_millis(600));
        assert_eq!(sizing.input_limit(500), 200);
        assert_eq!(sizing.input_limit(250), 100);
        sizing.observe(usize::MAX, Duration::MAX);
        sizing.observe(1, Duration::MAX);
        assert_eq!(sizing.input_limit(u32::MAX), 1);
    }
}
