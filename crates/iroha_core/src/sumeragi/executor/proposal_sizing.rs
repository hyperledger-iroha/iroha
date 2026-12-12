//! Local sizing of fresh queue proposals using the Core's execution-time hint.

use std::time::Duration;

/// Keep the longest complete fresh execution observed since our last fresh queue selection.
/// A follower learns from a completed execution even when another proposal later wins.
#[derive(Default)]
pub(super) struct ProposalSizing {
    sample: Option<(usize, Duration)>,
    /// Last input limit and the Core hint under which we learned it.
    limit: Option<(usize, u32)>,
}

impl ProposalSizing {
    pub(super) fn observe(&mut self, inputs: usize, elapsed: Duration) {
        if inputs != 0 && self.sample.is_none_or(|(_, previous)| elapsed >= previous) {
            self.sample = Some((inputs, elapsed));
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
        let Some((inputs, elapsed)) = self.sample.take() else {
            return current;
        };
        let budget = Duration::from_millis(u64::from(budget_ms));
        let estimate =
            usize::try_from(inputs as u128 * budget.as_nanos() / elapsed.as_nanos().max(1))
                .unwrap_or(usize::MAX)
                .max(1);
        let next = if elapsed > budget {
            current.min(estimate)
        } else if inputs >= current {
            // Probe for spare capacity after a successful block filled the learned cap.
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
}
