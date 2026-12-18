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
    shortest: Option<Duration>,
}

/// Recent queue-only service across leader rotations. Retain counts and times,
/// never transaction or State references. The fit uses at most 28 secants.
#[derive(Default)]
struct ServiceHistory {
    samples: [(usize, Duration); HISTORY],
    next: usize,
}

const HISTORY: usize = 8;

/// With no batch measurements, allow one input per 2 ms, up to 256.
/// A short readiness execution is not evidence for an unbounded burst.
/// At a 500 ms hint this covers the observed ~1.5 ms/input cold run
/// with a quarter of the hint left for setup and variation.
fn cold_limit(budget_ms: u32) -> usize {
    (budget_ms / 2).clamp(1, 256) as usize
}

#[derive(Debug, PartialEq, Eq)]
struct ServiceFit {
    intercept_ns: u128,
    marginal_ns: u128,
    shortest_ns: u128,
}

impl ServiceHistory {
    fn record(&mut self, inputs: usize, elapsed: Duration) {
        self.samples[self.next] = (inputs, elapsed);
        self.next = (self.next + 1) % HISTORY;
    }

    /// A leader with a stale low cap may have served several larger batches
    /// since its last turn, then seen an even larger one miss the hint. Learn
    /// no more than what two affordable executions demonstrated. Every miss
    /// also bounds that size by the rate it actually delivered.
    fn confirmed(&self, seen: &Observations, budget: Duration) -> usize {
        let count = usize::try_from(seen.blocks).unwrap_or(usize::MAX);
        if count > HISTORY {
            // The ring can no longer account for every miss in this rotation.
            return 0;
        }
        let mut best = 0;
        let mut second = 0;
        let mut ceiling = usize::MAX;
        for age in 1..=count {
            let (n, elapsed) = self.samples[(self.next + HISTORY - age) % HISTORY];
            if elapsed > budget {
                ceiling = ceiling.min(capacity(n, elapsed.as_nanos(), budget));
            } else {
                second = second.max(best.min(n));
                best = best.max(n);
            }
        }
        second.min(ceiling)
    }

    /// When service alternates between fast and slow, a probe that uses
    /// only the last service rate can double and halve forever. After two
    /// saturations in the last four samples within the probe range, stay
    /// at or below the second-lowest of their rates. This ignores single
    /// stalls and misses outside the range being probed.
    fn probe_ceiling(&self, current: usize, budget: Duration) -> usize {
        let double = current.saturating_mul(2);
        // Two consecutive batches with headroom break the alternating
        // pattern. A readiness singleton alone cannot release the bound.
        if (1..=2).all(|age| {
            let (n, t) = self.samples[(self.next + HISTORY - age) % HISTORY];
            n > 1 && t < budget
        }) {
            return double;
        }
        let mut worst = double;
        let mut second = double;
        for age in 1..=4 {
            let (n, elapsed) = self.samples[(self.next + HISTORY - age) % HISTORY];
            if n > 1 && elapsed >= budget && (current..=double).contains(&n) {
                let rate = capacity(n, elapsed.as_nanos(), budget);
                second = second.min(worst.max(rate));
                worst = worst.min(rate);
            }
        }
        second.max(current)
    }

    /// A controller that merely repeats the last rate misses the hint
    /// on every step of a slowdown. Project one more step only when three
    /// comparable batches near the hint slowed despite no growth in size.
    fn declining_rate_ceiling(&self, current: usize, budget: Duration) -> usize {
        let mut rates = [0; 3];
        let mut newer = current;
        for (age, rate) in rates.iter_mut().enumerate() {
            let (n, elapsed) = self.samples[(self.next + HISTORY - 1 - age) % HISTORY];
            if (age == 0 && n != current)
                || n < newer
                || n > newer.saturating_add(newer / 4)
                || elapsed.abs_diff(budget) > budget / 8
            {
                return usize::MAX;
            }
            *rate = capacity(n, elapsed.as_nanos(), budget);
            newer = n;
        }
        let [latest, prior, oldest] = rates;
        if latest < prior && prior < oldest {
            // Never reserve more than one eighth of the delivered rate.
            latest - (prior - latest).min(latest / 8)
        } else {
            usize::MAX
        }
    }

    /// Fit the nonnegative terms in t(n) = fixed + marginal * n.
    /// Use the upper median pairwise slope (Theil–Sen), rounding up in ns.
    /// Decreasing pairs contribute zero, rather than biasing toward expensive
    /// inputs by dropping them. A singleton mostly measures setup of its own.
    fn fit(&self) -> Option<ServiceFit> {
        let mut slopes = [0_u128; HISTORY * (HISTORY - 1) / 2];
        let mut pairs = 0;
        let mut used = 0;
        let mut shortest = u128::MAX;
        for (i, &(n, t)) in self.samples.iter().enumerate() {
            if n <= 1 {
                continue;
            }
            used += 1;
            shortest = shortest.min(t.as_nanos());
            for &(m, s) in &self.samples[..i] {
                if m <= 1 || n == m {
                    continue;
                }
                let delta = if n > m {
                    t.saturating_sub(s)
                } else {
                    s.saturating_sub(t)
                };
                slopes[pairs] = delta.as_nanos().div_ceil(n.abs_diff(m) as u128);
                pairs += 1;
            }
        }
        // One unusual size among identical batches supplies only used - 1
        // slopes, all involving that same observation. Require more support.
        if used < 5 || pairs < used {
            return None;
        }
        slopes[..pairs].sort_unstable();
        let marginal = slopes[pairs / 2];
        let mut residuals = self.samples.map(|(n, t)| {
            if n <= 1 {
                u128::MAX
            } else {
                t.as_nanos()
                    .saturating_sub(marginal.saturating_mul(n as u128))
            }
        });
        residuals.sort_unstable();
        Some(ServiceFit {
            intercept_ns: residuals[used / 2],
            marginal_ns: marginal,
            shortest_ns: shortest,
        })
    }

    /// Charge one setup per observed block and one for the new proposal.
    /// With no measured variable work there is no rate to extrapolate.
    /// A positive historical slope can recover from a transient spike in
    /// fixed cost, bounded by the current rotation's remaining headroom.
    fn capacity(&self, seen: &Observations, budget: Duration) -> Option<usize> {
        let fit = self.fit()?;
        let fixed = fit
            .intercept_ns
            .min(fit.shortest_ns)
            .min(seen.shortest?.as_nanos());
        let spare = budget.as_nanos().checked_sub(fixed)?;
        let work = seen
            .elapsed_ns
            .checked_sub(u128::from(seen.blocks) * fixed)?;
        let service = (seen.inputs as u128 * spare).checked_div(work)?;
        // Refit the intercept to the rotation when its observed service
        // costs more than the historical line predicts. A stale cheap
        // regime cannot spend more than the measured remaining time.
        let mean_ns = seen.elapsed_ns.div_ceil(u128::from(seen.blocks));
        let mean_n = seen.inputs as u128 / u128::from(seen.blocks);
        let recent = mean_ns.saturating_sub(mean_n.saturating_mul(fit.marginal_ns));
        let projected = budget
            .as_nanos()
            .saturating_sub(fit.intercept_ns.max(recent))
            .checked_div(fit.marginal_ns)
            .unwrap_or(0);
        Some(usize::try_from(service.max(projected)).unwrap_or(usize::MAX))
    }
}

fn capacity(inputs: usize, ns: u128, budget: Duration) -> usize {
    usize::try_from(inputs as u128 * budget.as_nanos() / ns.max(1))
        .unwrap_or(usize::MAX)
        .max(1)
}

/// A follower learns from a complete execution even when another proposal later wins.
#[derive(Default)]
pub(super) struct ProposalSizing {
    observations: Observations,
    history: ServiceHistory,
    /// Last input limit and the Core hint under which we learned it.
    limit: Option<(usize, u32)>,
}

impl ProposalSizing {
    pub(super) fn observe(&mut self, inputs: usize, elapsed: Duration) {
        if inputs == 0 {
            return;
        }
        self.history.record(inputs, elapsed);
        let seen = &mut self.observations;
        seen.shortest = Some(seen.shortest.map_or(elapsed, |old| old.min(elapsed)));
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

    /// Merged executions supply no queue-only timing observations. If merges
    /// consume the entire hint every turn, the estimator cannot learn its way
    /// out of a zero-slot queue. Allow one FIFO slot alongside mandatory work.
    /// The packer still reserves merges against both hard caps and checks bytes.
    pub(super) fn packing_limit(
        &mut self,
        budget_ms: u32,
        pending: usize,
        busy: bool,
        merged: usize,
    ) -> usize {
        self.input_limit(budget_ms, pending, busy)
            .max(merged.saturating_add(1))
    }

    /// Consume each rotation once. Displacing speculative work can justify
    /// shrinking a replacement, but cannot establish headroom for a probe.
    pub(super) fn input_limit(&mut self, budget_ms: u32, pending: usize, busy: bool) -> usize {
        if budget_ms == 0 {
            return 1;
        }
        let cold = cold_limit(budget_ms);
        let current = self.limit.map_or(cold, |(inputs, old_budget)| {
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
        let estimate = capacity(seen.inputs, seen.elapsed_ns, budget);
        let rotation_ns = u128::from(seen.blocks) * budget.as_nanos();
        let next = if seen.slowest.1 >= budget * 2 {
            // A major overrun must still back off immediately, even after a
            // long series of cheap speculative executions.
            current.min(capacity(seen.slowest.0, seen.slowest.1.as_nanos(), budget))
        } else if seen.largest.1 > budget {
            // An overloaded large batch rules out extrapolation. Under
            // pressure, allow only demonstrated service within all the
            // current rotation's rate bounds, and at most twofold growth.
            let confirmed = if !busy && pending > current && seen.elapsed_ns <= rotation_ns {
                self.history.confirmed(&seen, budget)
            } else {
                0
            };
            current
                .max(confirmed.min(self.history.probe_ceiling(current, budget)))
                .min(estimate)
                .min(capacity(seen.largest.0, seen.largest.1.as_nanos(), budget))
        } else if seen.elapsed_ns > rotation_ns {
            current.min(estimate)
        } else if self.limit.is_none() {
            if seen.largest.0 == 1 {
                // If the hint itself only admits a singleton at the cold
                // rate, a two-input probe is the only way to learn a batch.
                if cold != 1 || busy || pending <= 1 || seen.elapsed_ns >= rotation_ns {
                    return cold;
                }
                2
            } else {
                // Other leaders can already have served larger batches. Bound
                // extrapolation even on a near-zero first service measurement.
                let probe = if busy {
                    cold
                } else {
                    cold.max(seen.largest.0.saturating_mul(2))
                };
                estimate.max(seen.largest.0).min(probe)
            }
        } else if busy || pending <= current {
            return current;
        } else {
            // Several larger follower blocks can have completed on this
            // worker since its last selection. With no misses, update the
            // starting point once from two measured successes. Any increase
            // beyond twice the old limit must already have been served.
            let largest = seen.largest.0;
            let double = current.saturating_mul(2);
            let adopted = if largest > current && seen.slowest.1 <= budget {
                self.history.confirmed(&seen, budget).clamp(current, double)
            } else {
                current
            };
            // At equal batch sizes the slope is unidentified. Even without a
            // fit, two follower observations can support a conservative probe
            // using total service, which charges the entire setup per input.
            let supported = if largest >= current {
                // Crossing the cap by one can reveal a slope when rounding
                // masks headroom. Never probe past an exact budget match.
                let floor = if estimate == current && seen.elapsed_ns < rotation_ns {
                    current.saturating_add(1)
                } else {
                    largest
                };
                estimate.max(floor)
            } else if seen.blocks >= 2 && largest > 1 {
                estimate
            } else {
                0
            };
            let fitted = if largest > 1 && seen.elapsed_ns < rotation_ns {
                self.history.capacity(&seen, budget).unwrap_or_default()
            } else {
                0
            };
            supported
                .max(fitted)
                .min(largest.saturating_mul(2))
                .min(self.history.probe_ceiling(adopted, budget))
                .min(double.max(largest))
                .max(current)
        };
        // Mixed rotations use aggregate service. A single execution at the
        // old cap can also expose a continuing drop in marginal throughput.
        let next = if seen.blocks == 1 {
            next.min(self.history.declining_rate_ceiling(current, budget))
        } else {
            next
        };
        self.limit = Some((next, budget_ms));
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recurring_mandatory_merges_leave_a_probe_without_training_the_queue_estimate() {
        let mut sizing = ProposalSizing::default();
        for merged in [250, 251, 500, 19_999, 20_000, usize::MAX, 250] {
            let limit = sizing.packing_limit(500, 32_768, false, merged);
            assert_eq!(
                limit.min(20_000).saturating_sub(merged),
                usize::from(merged < 20_000)
            );
            assert_eq!(sizing.packing_limit(500, 32_768, false, 0), 250);
        }
        sizing.observe(20, Duration::from_secs(2));
        assert_eq!(sizing.packing_limit(500, 32_768, true, 300), 301);
        assert_eq!(sizing.packing_limit(500, 32_768, false, 0), 5);
        assert_eq!(sizing.packing_limit(500, 32_768, false, 2), 5);
    }

    #[test]
    fn over_budget_execution_sizes_future_proposals_and_fast_full_blocks_recover() {
        let mut sizing = ProposalSizing::default();
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 250);
        sizing.observe(1, Duration::from_millis(60));
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 250);
        sizing.observe(2048, Duration::from_secs(8));
        sizing.observe(1, Duration::from_millis(60));
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 128);
        sizing.observe(3, Duration::from_millis(50));
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 128);
        sizing.observe(128, Duration::from_millis(300));
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 213);
        assert_eq!(sizing.input_limit(1000, usize::MAX, false), 426);
        sizing.observe(213, Duration::ZERO);
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 426);
        sizing.observe(1, Duration::from_secs(3));
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 1);
        sizing.observe(0, Duration::MAX);
        sizing.observe(1, Duration::from_millis(490));
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 2);
        assert_eq!(sizing.input_limit(0, usize::MAX, false), 1);
    }

    #[test]
    fn first_affordable_batch_bounds_a_burst_before_any_overrun() {
        let mut sizing = ProposalSizing::default();
        sizing.observe(1, Duration::from_millis(45));
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 250);
        sizing.observe(50, Duration::from_millis(40));
        // A queue surge must no longer switch from 50 inputs to 20,000
        // without an intermediate execution. A rebuild learns nothing new.
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 250);
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 250);
        sizing.observe(250, Duration::from_millis(250));
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 500);

        let mut follower = ProposalSizing::default();
        follower.observe(1, Duration::from_millis(450));
        follower.observe(800, Duration::from_millis(400));
        assert_eq!(follower.input_limit(500, usize::MAX, false), 800);
        follower.observe(400, Duration::from_millis(120));
        assert_eq!(follower.input_limit(500, usize::MAX, false), 800);
    }

    #[test]
    fn cold_rotation_is_bounded_and_recovers_full_capacity_on_measured_service() {
        assert_eq!(cold_limit(1), 1);
        assert_eq!(cold_limit(100), 50);
        assert_eq!(cold_limit(u32::MAX), 256);
        let mut sizing = ProposalSizing::default();
        for _ in 0..3 {
            sizing.observe(1, Duration::from_millis(20));
            assert_eq!(sizing.input_limit(500, 32_768, false), 250);
        }
        // At 100 ms fixed + 20 µs per transfer the full batch fits exactly.
        for expected in [250, 500, 1000, 2000, 4000, 8000, 16000, 20000, 20000] {
            let cap = sizing.input_limit(500, 32_768, false);
            assert_eq!(cap, expected);
            sizing.observe(cap, Duration::from_micros(100_000 + cap as u64 * 20));
        }
        let mut fast = ProposalSizing::default();
        fast.observe(2, Duration::ZERO);
        assert_eq!(fast.input_limit(500, 32_768, false), 250);
    }

    #[test]
    fn tiny_hint_can_still_learn_a_batch_from_a_fast_singleton() {
        for (pending, busy, micros, expected) in [
            (1, false, 250, 1),
            (20, true, 250, 1),
            (20, false, 1_000, 1),
            (20, false, 250, 2),
        ] {
            let mut sizing = ProposalSizing::default();
            assert_eq!(sizing.input_limit(1, pending, busy), 1);
            sizing.observe(1, Duration::from_micros(micros));
            assert_eq!(sizing.input_limit(1, pending, busy), expected);
            assert_eq!(sizing.input_limit(1, pending, busy), expected);
        }
    }

    #[test]
    fn replacement_holds_growth_but_still_backs_off_and_consumes_evidence() {
        let mut sizing = ProposalSizing::default();
        sizing.observe(400, Duration::from_millis(100));
        assert_eq!(sizing.input_limit(500, 32_768, true), 250);
        sizing.observe(250, Duration::from_millis(120));
        assert_eq!(sizing.input_limit(500, 32_768, true), 250);
        assert_eq!(sizing.input_limit(500, 32_768, false), 250);
        sizing.observe(250, Duration::from_secs(1));
        assert_eq!(sizing.input_limit(500, 32_768, true), 125);
        sizing.observe(125, Duration::from_millis(100));
        assert_eq!(sizing.input_limit(500, 32_768, false), 250);
    }

    #[test]
    fn modest_overshoot_can_only_adopt_repeatedly_demonstrated_capacity() {
        for (last_ms, busy, expected) in [(800, false, 180), (800, true, 100), (1000, false, 100)] {
            let mut sizing = ProposalSizing::default();
            sizing.observe(100, Duration::from_millis(500));
            assert_eq!(sizing.input_limit(500, 20_000, false), 100);
            sizing.observe(180, Duration::from_millis(200));
            sizing.observe(240, Duration::from_millis(250));
            sizing.observe(400, Duration::from_millis(last_ms));
            assert_eq!(sizing.input_limit(500, 20_000, busy), expected);
        }
        let mut sizing = ProposalSizing::default();
        for _ in 0..HISTORY {
            sizing.observe(400, Duration::from_millis(100));
        }
        sizing.observe(700, Duration::from_millis(600));
        assert_eq!(sizing.input_limit(500, 20_000, false), 250);
    }

    #[test]
    fn sustained_follower_service_needs_no_slope_and_uses_real_queue_pressure() {
        for (pending, expected) in [(125, 125), (20_000, 200)] {
            let mut sizing = ProposalSizing::default();
            sizing.observe(100, Duration::from_millis(400));
            assert_eq!(sizing.input_limit(500, pending, false), 125);
            for _ in 0..2 {
                sizing.observe(100, Duration::from_millis(150));
            }
            assert_eq!(sizing.input_limit(500, pending, false), expected);
        }
    }

    #[test]
    fn a_rotating_leader_catches_up_only_to_service_it_actually_delivered() {
        for (smaller, larger, expected) in [
            (70, 700, 200),  // Only one success above the old cap.
            (150, 700, 300), // Twice the second-largest successful batch.
            (180, 240, 240), // No speculation beyond the largest observed size.
            (400, 700, 400), // At most two doubling steps.
        ] {
            let mut sizing = ProposalSizing::default();
            sizing.observe(100, Duration::from_millis(500));
            assert_eq!(sizing.input_limit(500, 20_000, false), 100);
            sizing.observe(smaller, Duration::from_millis(150));
            sizing.observe(larger, Duration::from_millis(200));
            assert_eq!(sizing.input_limit(500, 20_000, false), expected);
            assert_eq!(sizing.input_limit(500, 20_000, false), expected);
        }
    }

    #[test]
    fn alternating_service_settles_and_allows_recovery_when_pressure_lifts() {
        let mut sizing = ProposalSizing::default();
        sizing.observe(100, Duration::from_millis(400));
        for turn in 0..32 {
            let cap = sizing.input_limit(500, 32_768, false);
            let cost = if turn % 2 == 0 { 300 } else { 1800 };
            sizing.observe(cap, Duration::from_micros(50_000 + cost * cap as u64));
            if turn >= 24 {
                assert_eq!(cap, 250);
            }
        }
        for _ in 0..4 {
            let cap = sizing.input_limit(500, 32_768, false);
            sizing.observe(cap, Duration::from_millis(100));
        }
        assert!(sizing.input_limit(500, 32_768, false) >= 500);
    }

    #[test]
    fn declining_service_anticipates_the_next_step_and_releases_on_recovery() {
        let mut sizing = ProposalSizing::default();
        sizing.observe(100, Duration::from_millis(400));
        for turn in 0..64 {
            let cap = sizing.input_limit(500, 32_768, false);
            let cost = 100 + 10 * turn;
            let elapsed = 150_000 + cost * cap as u64;
            if turn >= 12 {
                assert!((475_000..=500_000).contains(&elapsed));
            }
            sizing.observe(cap, Duration::from_micros(elapsed));
        }
        let cap = sizing.input_limit(500, 32_768, false);
        sizing.observe(cap, Duration::from_millis(200));
        assert_eq!(sizing.input_limit(500, 32_768, false), cap * 2);
    }

    #[test]
    fn rotation_uses_total_service_instead_of_one_slow_follower_execution() {
        let observations = [(200, 250), (200, 300), (200, 300), (200, 650)];
        for offset in 0..observations.len() {
            let mut sizing = ProposalSizing::default();
            sizing.observe(400, Duration::from_secs(1));
            assert_eq!(sizing.input_limit(500, usize::MAX, false), 200);
            for &(n, ms) in observations.iter().cycle().skip(offset).take(4) {
                sizing.observe(n, Duration::from_millis(ms));
            }
            // 800 inputs in 1500 ms support 266 per 500 ms. The slowest
            // observation alone would ratchet the local limit down to 153.
            assert_eq!(sizing.input_limit(500, usize::MAX, false), 266);
            assert_eq!(sizing.input_limit(500, usize::MAX, false), 266);
        }
    }

    #[test]
    fn persistent_pressure_and_major_overruns_reduce_the_limit() {
        let mut sizing = ProposalSizing::default();
        sizing.observe(500, Duration::from_millis(500));
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 500);
        sizing.observe(500, Duration::from_millis(700));
        sizing.observe(250, Duration::from_millis(550));
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 300);
        sizing.observe(300, Duration::from_millis(200));
        sizing.observe(200, Duration::from_millis(1000));
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 100);
        sizing.observe(100, Duration::from_millis(120));
        sizing.observe(5, Duration::from_millis(30));
        assert_eq!(
            sizing.input_limit(500, usize::MAX, false),
            200,
            "growth is at most twofold"
        );
    }

    #[test]
    fn sparse_blocks_cannot_mask_an_overloaded_largest_block() {
        for learned in [false, true] {
            let mut sizing = ProposalSizing::default();
            if learned {
                sizing.observe(2000, Duration::from_millis(500));
                assert_eq!(sizing.input_limit(500, usize::MAX, false), 2000);
                sizing.observe(2000, Duration::from_secs(1));
                assert_eq!(sizing.input_limit(500, usize::MAX, false), 1000);
            }
            sizing.observe(50, Duration::from_millis(50));
            sizing.observe(1000, Duration::from_millis(900));
            assert_eq!(
                sizing.input_limit(500, usize::MAX, false),
                if learned { 552 } else { 250 }
            );
            sizing.observe(500, Duration::from_millis(10));
            sizing.observe(600, Duration::from_millis(750));
            assert_eq!(
                sizing.input_limit(500, usize::MAX, false),
                if learned { 400 } else { 250 }
            );
        }
    }

    #[test]
    fn sparse_rotations_and_zero_hint_preserve_previous_scale() {
        let mut sizing = ProposalSizing::default();
        sizing.observe(300, Duration::from_millis(750));
        assert_eq!(sizing.input_limit(0, usize::MAX, false), 1);
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 200);
        sizing.observe(10, Duration::from_millis(20));
        sizing.observe(2, Duration::from_millis(600));
        assert_eq!(sizing.input_limit(500, usize::MAX, false), 200);
        assert_eq!(sizing.input_limit(250, usize::MAX, false), 100);
        sizing.observe(usize::MAX, Duration::MAX);
        sizing.observe(1, Duration::MAX);
        assert_eq!(sizing.input_limit(u32::MAX, usize::MAX, false), 1);
    }

    #[test]
    fn rotation_recovers_underfilled_caps_only_with_demand_and_new_evidence() {
        // 300 ms of setup plus 1 ms per input fits 200 per 500 ms. The
        // through-origin rate learns 125 on the first 100-input block.
        for (pending, expected) in [(0, 125), (125, 125), (20_000, 200)] {
            let mut sizing = ProposalSizing::default();
            sizing.observe(100, Duration::from_millis(400));
            assert_eq!(sizing.input_limit(500, pending, false), 125);
            for n in [80, 90, 100, 110] {
                sizing.observe(n, Duration::from_millis(300 + n as u64));
            }
            assert_eq!(sizing.input_limit(500, pending, false), expected);
            // A rebuild cannot use the same observations to grow again.
            assert_eq!(sizing.input_limit(500, 20_000, false), expected);
        }
    }

    #[test]
    fn pressured_probes_are_bounded_by_both_recent_service_and_the_prior_cap() {
        // The model predicts 1,000. A few small blocks cannot authorize that jump.
        let mut sizing = ProposalSizing::default();
        sizing.observe(100, Duration::from_millis(410));
        assert_eq!(sizing.input_limit(500, 20_000, false), 121);
        for n in [70, 80, 90, 100] {
            sizing.observe(n, Duration::from_micros(400_000 + 100 * n as u64));
        }
        assert_eq!(sizing.input_limit(500, 20_000, false), 200);
        sizing.observe(300, Duration::from_millis(430));
        assert_eq!(sizing.input_limit(500, 20_000, false), 400);
        // Both largest-size and severe overloads outrank the fit.
        sizing.observe(300, Duration::from_millis(600));
        assert_eq!(sizing.input_limit(500, 20_000, false), 250);
        sizing.observe(200, Duration::from_millis(1_000));
        assert_eq!(sizing.input_limit(500, 20_000, false), 100);
    }

    #[test]
    fn fixed_cost_fit_resists_outliers_and_expires_old_service() {
        for noisy in 0..HISTORY {
            let mut history = ServiceHistory::default();
            for i in 0..HISTORY {
                let inputs = 50 + i;
                let elapsed = if i == noisy {
                    Duration::MAX
                } else {
                    Duration::from_millis(300 + inputs as u64)
                };
                history.record(inputs, elapsed);
            }
            assert_eq!(
                history.fit().map(|fit| (fit.intercept_ns, fit.marginal_ns)),
                Some((300_000_000, 1_000_000))
            );
            // A single different size cannot provide all the slopes.
            for _ in 1..HISTORY {
                history.record(100, Duration::from_millis(500));
            }
            assert_eq!(history.fit(), None);
            for _ in 0..HISTORY {
                history.record(1, Duration::from_millis(5));
            }
            assert_eq!(history.fit(), None);
        }
    }

    #[test]
    fn no_fit_can_amplify_unmeasurable_work_or_an_overloaded_singleton() {
        let mut sizing = ProposalSizing::default();
        for n in 2..=HISTORY {
            sizing.observe(n, Duration::from_millis(300));
        }
        assert_eq!(
            sizing
                .history
                .capacity(&sizing.observations, Duration::from_millis(500)),
            None
        );
        assert_eq!(
            sizing
                .history
                .capacity(&sizing.observations, Duration::ZERO),
            None
        );

        let mut cold = ProposalSizing::default();
        for _ in 0..HISTORY {
            cold.observe(1, Duration::from_millis(550));
            assert_eq!(cold.input_limit(500, 20_000, false), 1);
        }
        cold.observe(1, Duration::from_millis(450));
        assert_eq!(cold.input_limit(500, 20_000, false), 2);
        cold.observe(2, Duration::from_millis(300));
        assert_eq!(cold.input_limit(500, 20_000, false), 3);
    }
}
