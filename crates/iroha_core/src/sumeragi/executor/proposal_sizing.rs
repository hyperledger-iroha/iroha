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
    /// Longest call evicted from this rotation's eight-sample history.
    evicted_longest: Duration,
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

    /// A small first batch is expensive per input when setup dominates. Use
    /// the fastest recent singleton as the cost of setup plus one input.
    /// With k executions this leaves N - k additional inputs in T - k * seed.
    /// Reject a weak denominator. More than half the measured time must still
    /// be charged to those additions. A singleton alone cannot justify growth.
    fn startup_capacity(&self, seen: &Observations, budget: Duration) -> Option<usize> {
        let seed = self
            .samples
            .iter()
            .filter_map(|&(n, t)| (n == 1 && t < budget).then_some(t.as_nanos()))
            .min()?;
        let blocks = u128::from(seen.blocks);
        let extra = (seen.inputs as u128).checked_sub(blocks)?;
        let setup = seed.checked_mul(blocks)?;
        if seed == 0 || extra == 0 || setup.checked_mul(2)? >= seen.elapsed_ns {
            return None;
        }
        let added = extra.checked_mul(budget.as_nanos() - seed)? / (seen.elapsed_ns - setup);
        Some(usize::try_from(added.saturating_add(1)).unwrap_or(usize::MAX))
    }

    /// With variable service, fitting a high setup cost to one cheap batch can
    /// predict a near-zero marginal cost. If two recent batches no larger than
    /// the aggregate estimate missed the hint, require two measured rates to
    /// support any further extrapolation. If the fit would cross a batch
    /// that ran more than a quarter over budget, allow at most a quarter
    /// above the aggregate rate. Leave the direct rate available.
    fn extrapolation_ceiling(&self, estimate: usize, fitted: usize, budget: Duration) -> usize {
        let mut misses = 0;
        let mut saturated = true;
        let mut crossed_misses = 0;
        let mut ceiling = usize::MAX;
        let mut best = 0;
        let mut second = 0;
        for &(n, elapsed) in &self.samples {
            // A nearly flat fit through an entire ring close to the
            // hint can jump well beyond every observed rate. Count
            // repeated misses within that projection as well.
            saturated &= n > 1 && elapsed >= budget.saturating_sub(budget / 4);
            if n <= 1 || elapsed.is_zero() {
                continue;
            }
            crossed_misses += usize::from(elapsed > budget && n <= fitted);
            if n <= fitted && elapsed > budget.saturating_add(budget / 4) {
                ceiling = estimate.saturating_add(estimate / 4);
            }
            if elapsed > budget && n <= estimate {
                misses += 1;
            } else if elapsed < budget {
                let rate = capacity(n, elapsed.as_nanos(), budget);
                second = second.max(best.min(rate));
                best = best.max(rate);
            }
        }
        if misses >= 2 || (saturated && crossed_misses >= 2) {
            ceiling.min(estimate.max(second))
        } else {
            ceiling
        }
    }

    /// A leader with a stale low cap may have served several larger batches
    /// since its last turn, then seen an even larger one miss the hint. Learn
    /// from two affordable executions. With a warm limit and spare time,
    /// two batches at the limit may support a small probe. Every miss
    /// also bounds that size by the rate it actually delivered.
    fn confirmed(
        &self,
        seen: &Observations,
        budget: Duration,
        current: usize,
        allow_probe: bool,
    ) -> usize {
        let count = usize::try_from(seen.blocks).unwrap_or(usize::MAX);
        let mut ceiling = usize::MAX;
        let wrapped = count > HISTORY;
        if wrapped {
            // A long rotation can confirm a size only if every miss
            // is still in the ring. Never extrapolate on this evidence.
            let (n, elapsed) = self.samples[(self.next + HISTORY - 1) % HISTORY];
            if seen.largest.1 <= budget
                || seen.evicted_longest > budget
                || n <= current
                || elapsed.is_zero()
                || elapsed >= budget
            {
                return 0;
            }
            ceiling = n.min(capacity(current, elapsed.as_nanos(), budget));
            // After a full affordable window outside the ring, an entire
            // second window may already have served twice the stale cap.
            // Confirm at most that doubling. Keep the latest-rate bound
            // under recent pressure or without two consecutive successes.
            let double = current.saturating_mul(2);
            if count >= 2 * HISTORY
                && seen.evicted_longest < budget
                && seen.shortest.is_some_and(|t| !t.is_zero())
                && self.samples[(self.next + HISTORY - 2) % HISTORY].1 < budget
                && self.samples.iter().all(|&(size, _)| size >= double)
                && self
                    .samples
                    .iter()
                    .any(|&(_, t)| t < budget.saturating_sub(budget / 4))
                && self
                    .samples
                    .iter()
                    .map(|&(_, t)| t.as_nanos())
                    .sum::<u128>()
                    < budget.as_nanos() * HISTORY as u128
            {
                ceiling = double;
            }
        }
        let probe = allow_probe && !wrapped;
        let count = count.min(HISTORY);
        let mut best = 0;
        let mut second = 0;
        let mut largest_spare = 0;
        let mut best_rate = 0;
        let mut second_rate = 0;
        for age in 1..=count {
            let (n, elapsed) = self.samples[(self.next + HISTORY - age) % HISTORY];
            if elapsed > budget {
                ceiling = ceiling.min(capacity(n, elapsed.as_nanos(), budget));
            } else if !wrapped || !elapsed.is_zero() {
                second = second.max(best.min(n));
                best = best.max(n);
                if probe && n >= current && n > 1 && !elapsed.is_zero() && elapsed < budget {
                    let rate = capacity(n, elapsed.as_nanos(), budget);
                    largest_spare = largest_spare.max(n);
                    second_rate = second_rate.max(best_rate.min(rate));
                    best_rate = best_rate.max(rate);
                }
            }
        }
        if probe && second == current {
            // Repeating the old cap can keep rotating leaders stuck there
            // indefinitely. Charge setup in both rates and spend one eighth
            // of the smaller of measured headroom and the current limit.
            let spare = second_rate.min(ceiling).saturating_sub(current);
            second = current.saturating_add(spare.min(current) / 8);
        }
        if probe && second_rate > 0 && largest_spare > second {
            // The current rotation served a larger batch but only once.
            // Older service may confirm a size, never an extrapolated rate.
            // Keep the ordinary probe independent of stale observations.
            let mut earlier = 0;
            let mut bound = largest_spare
                .min(second_rate)
                .min(current.saturating_mul(2));
            for age in (count + 1)..=HISTORY {
                let (n, elapsed) = self.samples[(self.next + HISTORY - age) % HISTORY];
                if elapsed >= budget {
                    bound = bound.min(capacity(n, elapsed.as_nanos(), budget));
                } else if !elapsed.is_zero() {
                    earlier = earlier.max(n);
                }
            }
            second = second.max(earlier.min(bound));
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

    /// The eight-sample fit can lag a change in service or lack enough
    /// samples at startup. Require three consecutive distinct batch sizes.
    /// Their positive adjacent slopes must agree within one eighth. The steeper
    /// slope makes the smaller correction in either direction.
    fn recent_capacity(&self, budget: Duration, backoff: bool) -> Option<usize> {
        let mut recent = [1, 2, 3].map(|age| self.samples[(self.next + HISTORY - age) % HISTORY]);
        recent.sort_unstable();
        let [(small, short), (middle, mid), (large, long)] = recent;
        if small <= 1
            || small == middle
            || middle == large
            || short.is_zero()
            || short >= mid
            || mid >= long
        {
            return None;
        }
        let first = mid
            .checked_sub(short)?
            .as_nanos()
            .div_ceil((middle - small) as u128);
        let second = long
            .checked_sub(mid)?
            .as_nanos()
            .div_ceil((large - middle) as u128);
        let slope = first.max(second);
        let low = first.min(second);
        if slope - low > low / 8 {
            return None;
        }
        if backoff {
            // Require pressure at two sizes. Rounding the slopes up ensures
            // the correction cannot cross a measured affordable size.
            if mid < budget {
                return None;
            }
            let excess = long.checked_sub(budget)?.as_nanos().div_ceil(slope);
            Some(large.saturating_sub(usize::try_from(excess).ok()?).max(1))
        } else {
            // All three measured sizes must have headroom.
            if long >= budget {
                return None;
            }
            let spare = budget.checked_sub(long)?.as_nanos();
            let extra = usize::try_from(spare / slope).unwrap_or(usize::MAX);
            Some(large.saturating_add(extra))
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
        let Some(fit) = self.fit() else {
            return if seen.slowest.1 < budget {
                self.recent_capacity(budget, false)
            } else {
                None
            };
        };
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
        iroha_logger::debug!(
            inputs,
            elapsed_us = elapsed.as_micros(),
            "sumeragi: queue execution measured for proposal sizing"
        );
        let seen = &mut self.observations;
        if seen.blocks >= HISTORY as u64 {
            seen.evicted_longest = seen
                .evicted_longest
                .max(self.history.samples[self.history.next].1);
        }
        self.history.record(inputs, elapsed);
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
            // An overloaded large batch rules out fitting a slope. Under
            // pressure require two affordable batches, honor all the current
            // rotation's rate bounds and allow at most twofold growth.
            let confirmed = if !busy && pending > current && seen.elapsed_ns <= rotation_ns {
                let probe = self.limit.is_some() && seen.elapsed_ns < rotation_ns;
                self.history.confirmed(&seen, budget, current, probe)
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
                let double = seen.largest.0.saturating_mul(2);
                let probe = if busy { cold } else { cold.max(double) };
                let mut seed = estimate.max(seen.largest.0);
                if !busy
                    && pending > current
                    && seen.slowest.1 < budget
                    && let Some(fitted) = self.history.startup_capacity(&seen, budget)
                {
                    seed = seed.max(fitted.min(double));
                }
                seed.min(probe)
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
                self.history
                    .confirmed(&seen, budget, current, false)
                    .clamp(current, double)
            } else {
                current
            };
            // At equal batch sizes the slope is unidentified. Even without a
            // fit, two follower observations can support a conservative probe
            // using total service, which charges the entire setup per input.
            let supported = if largest >= current {
                // Crossing the cap by one can reveal a slope when rounding
                // masks headroom. Do not repeat a known miss until it
                // leaves the history or the rate itself supports growth.
                let floor = if estimate == current && seen.elapsed_ns < rotation_ns {
                    let probe = current.saturating_add(1);
                    if largest == current
                        && current > 1
                        && self
                            .history
                            .samples
                            .iter()
                            .any(|&(n, t)| n == probe && t > budget)
                    {
                        current
                    } else {
                        probe
                    }
                } else {
                    largest
                };
                estimate.max(floor)
            } else if seen.blocks >= 2 && largest > 1 {
                estimate
            } else {
                0
            };
            let mut fitted = if largest > 1 && seen.elapsed_ns < rotation_ns {
                self.history.capacity(&seen, budget).unwrap_or_default()
            } else {
                0
            };
            if fitted > estimate.max(supported) {
                fitted = fitted.min(self.history.extrapolation_ceiling(estimate, fitted, budget));
            }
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
        // A rate measured through the origin charges fixed setup to each
        // input. After a cost increase, shrinking the batch saves less than
        // that rate suggests. Correct by at most one further halving.
        let next = if self.limit.is_some()
            && seen.slowest.1 > budget
            && seen.slowest.1 < budget * 2
            && let Some(recent) = self.history.recent_capacity(budget, true)
        {
            next.min(recent.max(next.div_ceil(2)))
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
    fn long_serving_follower_adopts_a_demonstrated_size_only_once() {
        // Shared recipient, height 19. Replay the unambiguous speculative
        // worker calls on the incoming leader, including both views of H16.
        // The last 2,250-input call alone supported only 324 at the cold
        // cap. Every retained execution already served at least 1,125.
        let calls = [
            (1, 19_409),
            (31, 58_145),
            (250, 91_601),
            (500, 118_017),
            (500, 113_001),
            (1000, 195_856),
            (1000, 193_917),
            (1000, 188_431),
            (2000, 326_461),
            (3935, 595_215),
            (1125, 270_708),
            (1125, 229_064),
            (3285, 490_445),
            (3087, 455_093),
            (1125, 232_226),
            (2250, 377_720),
            (2250, 384_900),
        ];
        for (busy, pending, expected) in
            [(false, 32_768, 500), (true, 32_768, 250), (false, 250, 250)]
        {
            let mut sizing = ProposalSizing::default();
            for (n, us) in calls {
                sizing.observe(n, Duration::from_micros(us));
            }
            assert_eq!(sizing.packing_limit(500, pending, busy, 0), expected);
            assert_eq!(sizing.packing_limit(500, 32_768, false, 0), expected);
        }
    }

    #[test]
    fn sustained_follower_service_needs_two_complete_windows_and_obeys_pressure() {
        let decide = |older: usize, prior_ms: u64, retained: [(usize, u64); HISTORY]| {
            let mut sizing = ProposalSizing::default();
            for _ in 0..older {
                sizing.observe(600, Duration::from_millis(prior_ms));
            }
            for (n, ms) in retained {
                sizing.observe(n, Duration::from_millis(ms));
            }
            sizing.input_limit(500, 32_768, false)
        };
        let mut samples = [(600, 300); HISTORY];
        samples[0] = (1000, 625);
        samples[HISTORY - 1] = (600, 400);
        // Without full corroboration only the final call's headroom
        // supports growth, to 250 * 500 / 400 = 312.
        assert_eq!(decide(HISTORY, 300, samples), 500);
        assert_eq!(decide(HISTORY - 1, 300, samples), 312);
        assert_eq!(decide(HISTORY, 0, samples), 312);
        assert_eq!(decide(HISTORY, 500, samples), 312);
        assert_eq!(decide(HISTORY, 501, samples), 250);
        for (index, changed, expected) in [
            (2, (499, 300), 312),           // Smaller than the proposed doubling.
            (2, (600, 0), 312),             // No elapsed time.
            (HISTORY - 2, (600, 500), 312), // No consecutive spare time.
            (2, (500, 625), 400),           // A smaller miss binds the rate.
            (2, (500, 1000), 250),          // Severe pressure.
        ] {
            let mut altered = samples;
            altered[index] = changed;
            assert_eq!(decide(HISTORY, 300, altered), expected);
        }
        let mut saturated = [(600, 400); HISTORY];
        saturated[0] = (1000, 625);
        assert_eq!(decide(HISTORY, 300, saturated), 312);
        let mut overrun = [(600, 550); HISTORY];
        overrun[0] = (1000, 625);
        overrun[HISTORY - 2] = (600, 300);
        overrun[HISTORY - 1] = (600, 400);
        assert_eq!(decide(HISTORY, 300, overrun), 312);
    }

    #[test]
    fn long_disjoint_rotation_recovers_only_the_latest_confirmed_headroom() {
        // A follower first proposed at height 13 after twelve fresh calls
        // (including two views at height 9). Use outer worker times.
        let calls = [
            (1, 21_828),
            (250, 134_959),
            (500, 253_339),
            (1000, 377_700),
            (962, 458_097),
            (1856, 530_060),
            (962, 345_658),
            (1280, 403_458),
            (1585, 400_936),
            (2523, 612_059),
            (2091, 777_448),
            (1280, 468_423),
        ];
        for (busy, pending, expected) in [
            // Floor of 250 × 500,000 / 468,423 despite two 1,280+ successes.
            (false, 32_768, 266),
            (true, 32_768, 250),
            (false, 250, 250),
        ] {
            let mut sizing = ProposalSizing::default();
            for (inputs, us) in calls {
                sizing.observe(inputs, Duration::from_micros(us));
            }
            assert_eq!(sizing.input_limit(500, pending, busy), expected);
            assert_eq!(sizing.input_limit(500, 32_768, false), expected);
        }
    }

    #[test]
    fn long_rotation_checks_evicted_pressure_and_retained_misses() {
        let decide = |evicted_ms: u64, retained: (usize, u64), latest: (usize, u64)| {
            let mut sizing = ProposalSizing::default();
            sizing.observe(600, Duration::from_millis(evicted_ms));
            sizing.observe(600, Duration::from_millis(100));
            for _ in 0..HISTORY - 3 {
                sizing.observe(600, Duration::from_millis(200));
            }
            for (n, ms) in [retained, (1000, 625), latest] {
                sizing.observe(n, Duration::from_millis(ms));
            }
            sizing.input_limit(500, 32_768, false)
        };
        // Even when a newer evicted call was fast, losing any miss bars growth.
        assert_eq!(decide(501, (352, 550), (600, 200)), 250);
        assert_eq!(decide(500, (352, 550), (600, 200)), 320);
        assert_eq!(decide(500, (600, 200), (600, 200)), 500);
        assert_eq!(decide(500, (600, 200), (280, 200)), 280);
        for last in [(600, 0), (600, 500), (600, 501), (249, 100)] {
            assert_eq!(decide(400, (600, 200), last), 250);
        }
    }

    #[test]
    fn long_rotation_cannot_reuse_misses_from_a_previous_selection() {
        let mut sizing = ProposalSizing::default();
        for _ in 0..=HISTORY {
            sizing.observe(300, Duration::from_millis(600));
        }
        assert_eq!(sizing.input_limit(500, 32_768, false), 250);
        for _ in 0..HISTORY - 1 {
            sizing.observe(600, Duration::from_millis(200));
        }
        sizing.observe(1000, Duration::from_millis(625));
        sizing.observe(600, Duration::from_millis(250));
        assert_eq!(sizing.input_limit(500, 32_768, false), 500);
    }

    #[test]
    fn recurring_long_rotations_adopt_but_do_not_exceed_confirmed_service() {
        for (earlier_ms, expected) in [(300, [416, 600, 600]), (0, [250, 250, 250])] {
            let mut sizing = ProposalSizing::default();
            for next in expected {
                for _ in 0..HISTORY {
                    sizing.observe(600, Duration::from_millis(earlier_ms));
                }
                sizing.observe(1000, Duration::from_millis(625));
                sizing.observe(600, Duration::from_millis(300));
                assert_eq!(sizing.input_limit(500, 32_768, false), next);
            }
        }
    }

    #[test]
    fn rotating_leader_recovers_only_a_corroborated_size_after_a_larger_miss() {
        // Disjoint, height 17. Use outer worker times as conservative inputs.
        let prior = [
            (820, 172_012),
            (1000, 228_973),
            (2000, 341_615),
            (3184, 544_211),
        ];
        let current = [
            (1000, 192_057),
            (1125, 231_749),
            (3184, 463_188),
            (3671, 569_908),
        ];
        let decide = |prior: &[(usize, u64)], fresh: &[(usize, u64)], pending, busy| {
            let mut sizing = ProposalSizing {
                limit: Some((1000, 500)),
                ..Default::default()
            };
            for &(n, us) in prior {
                sizing.history.record(n, Duration::from_micros(us));
            }
            for &(n, us) in fresh {
                sizing.observe(n, Duration::from_micros(us));
            }
            sizing.input_limit(500, pending, busy)
        };
        assert_eq!(decide(&prior, &current, 20_000, false), 2000);
        assert_eq!(decide(&prior, &current, 20_000, true), 1000);
        assert_eq!(decide(&prior, &current, 1000, false), 1000);
        assert_eq!(decide(&[], &current, 20_000, false), 1125);
        assert_eq!(decide(&[(2000, 0)], &current, 20_000, false), 1125);
        assert_eq!(
            decide(&[(2100, 794_000), (2000, 375_000)], &current, 20_000, false),
            1322
        );
        assert_eq!(
            decide(&[(1000, 750_000), (2000, 375_000)], &current, 20_000, false),
            1125
        );
        assert_eq!(decide(&prior, &current[2..], 20_000, false), 1000);
        // Current service has slowed. The older confirmation alone
        // cannot raise the limit past the second current service rate.
        let slower = [(1000, 420_000), (1125, 450_000), current[2], current[3]];
        assert_eq!(decide(&prior, &slower, 20_000, false), 1250);
        let mut full = vec![(1000, 200_000); 4];
        full.extend(current);
        assert_eq!(decide(&prior, &full, 20_000, false), 1125);
    }

    #[test]
    fn sustained_near_budget_service_bounds_a_flat_fit_across_a_miss() {
        // Disjoint, height 36. A very flat fit extrapolates well beyond
        // both the direct rate and every affordable observation.
        let budget = Duration::from_millis(500);
        let mut sizing = ProposalSizing {
            limit: Some((3443, 500)),
            ..Default::default()
        };
        for (n, us) in [
            (3651, 503_349),
            (3142, 490_880),
            (3142, 494_775),
            (3341, 446_212),
            (3760, 515_303),
            (3176, 476_971),
            (3176, 478_229),
        ] {
            sizing.history.record(n, Duration::from_micros(us));
        }
        sizing.observe(3443, Duration::from_micros(468_241));
        assert!(
            sizing
                .history
                .capacity(&sizing.observations, budget)
                .unwrap()
                > 5000
        );
        assert_eq!(sizing.input_limit(500, 20_000, false), 3676);
        // Replacing the oldest miss releases the two-miss bound.
        sizing.history.record(3651, Duration::from_millis(490));
        assert_eq!(
            sizing.history.extrapolation_ceiling(3676, 5455, budget),
            usize::MAX
        );
        // Two misses with a genuinely fast batch do not fill the ring
        // with near-saturation measurements.
        sizing.history.record(3700, Duration::from_millis(510));
        sizing.history.record(3000, Duration::from_millis(200));
        assert_eq!(
            sizing.history.extrapolation_ceiling(3676, 5455, budget),
            usize::MAX
        );
    }

    #[test]
    fn short_fit_requires_two_consistent_positive_slopes() {
        let budget = Duration::from_millis(500);
        for (measurements, probe, backoff) in [
            ([(300, 411), (100, 200), (200, 300)], Some(380), None),
            ([(100, 200), (200, 300), (300, 413)], None, None),
            ([(100, 200), (100, 300), (300, 400)], None, None),
            ([(100, 0), (200, 100), (300, 200)], None, None),
            ([(1, 100), (101, 200), (201, 300)], None, None),
            ([(100, 200), (200, 199), (300, 300)], None, None),
            ([(100, 390), (200, 490), (300, 590)], None, None),
            ([(100, 400), (200, 500), (300, 600)], None, Some(200)),
            ([(100, 451), (200, 551), (300, 651)], None, Some(149)),
        ] {
            let mut history = ServiceHistory::default();
            for (n, ms) in measurements {
                history.record(n, Duration::from_millis(ms));
            }
            assert_eq!(history.recent_capacity(budget, false), probe);
            assert_eq!(history.recent_capacity(budget, true), backoff);
        }
    }

    #[test]
    fn warm_leader_can_estimate_setup_before_five_batches() {
        for (busy, pending, expected) in
            [(false, 20_000, 200), (false, 125, 125), (true, 20_000, 125)]
        {
            let mut sizing = ProposalSizing::default();
            sizing.observe(100, Duration::from_millis(400));
            assert_eq!(sizing.input_limit(500, 20_000, false), 125);
            // The worker can afford 200 inputs at 300 ms plus 1 ms per input.
            sizing.observe(111, Duration::from_millis(411));
            sizing.observe(120, Duration::from_millis(420));
            assert_eq!(sizing.input_limit(500, pending, busy), expected);
            assert_eq!(sizing.input_limit(500, 20_000, false), expected);
        }
    }

    #[test]
    fn repeated_overruns_account_for_fixed_work_without_an_unbounded_cut() {
        let mut sizing = ProposalSizing {
            limit: Some((1000, 500)),
            ..Default::default()
        };
        let elapsed = |n: usize| Duration::from_micros(470_000 + 120 * n as u64);
        // Four fifths of the cost cannot be saved by dropping inputs.
        for n in [1000, 956, 909] {
            sizing.observe(n, elapsed(n));
        }
        let seen = &sizing.observations;
        let rate = capacity(seen.inputs, seen.elapsed_ns, Duration::from_millis(500));
        let first = sizing.input_limit(500, 20_000, false);
        assert_eq!(first, rate.div_ceil(2));
        sizing.observe(first, elapsed(first));
        assert_eq!(sizing.input_limit(500, 20_000, false), 250);
        sizing.observe(250, elapsed(250));
        assert_eq!(sizing.input_limit(500, 20_000, false), 250);
    }

    #[test]
    fn a_failed_rounding_probe_expires_and_never_blocks_measured_growth() {
        let mut sizing = ProposalSizing {
            limit: Some((9999, 500)),
            ..Default::default()
        };
        for recover in [false, true] {
            sizing.observe(9999, Duration::from_micros(499_963));
            assert_eq!(sizing.input_limit(500, 20_000, false), 10000);
            sizing.observe(10000, Duration::from_micros(500_003));
            assert_eq!(sizing.input_limit(500, 20_000, false), 9999);
            if recover {
                sizing.observe(9999, Duration::from_millis(450));
                assert!(sizing.input_limit(500, 20_000, false) >= 10000);
            } else {
                for _ in 1..HISTORY {
                    sizing.observe(9999, Duration::from_micros(499_963));
                    assert_eq!(sizing.input_limit(500, 20_000, false), 9999);
                }
            }
        }
    }

    #[test]
    fn first_batch_can_separate_setup_from_marginal_service() {
        // At 20 ms setup plus 3 ms per input, exactly 160 fit. The rate
        // alone would suggest 147 or 156 depending on leader rotation.
        for consume_singleton in [false, true] {
            let mut sizing = ProposalSizing::default();
            sizing.observe(1, Duration::from_millis(23));
            if consume_singleton {
                assert_eq!(sizing.input_limit(500, 20_000, false), 250);
            }
            sizing.observe(100, Duration::from_millis(320));
            assert_eq!(sizing.input_limit(500, 20_000, false), 160);
            assert_eq!(sizing.input_limit(500, 20_000, false), 160);
        }
    }

    #[test]
    fn uncertain_startup_requires_backlog_and_a_measurable_increment() {
        for (singleton_ms, pending, busy, expected) in [
            (140, 20_000, false, 200), // Even a high fit can only double 100.
            (140, 250, false, 166),
            (140, 20_000, true, 166),
            (150, 20_000, false, 166), // Half the elapsed time is setup.
            (0, 20_000, false, 166),
        ] {
            let mut sizing = ProposalSizing::default();
            sizing.observe(1, Duration::from_millis(singleton_ms));
            assert_eq!(sizing.input_limit(500, 20_000, false), 250);
            sizing.observe(100, Duration::from_millis(300));
            assert_eq!(sizing.input_limit(500, pending, busy), expected);
        }
    }

    #[test]
    fn extrapolation_needs_two_rates_after_repeated_smaller_misses() {
        let mut history = ServiceHistory::default();
        let budget = Duration::from_millis(500);
        for (n, ms) in [(180, 100), (400, 300), (1, 1), (500, 0), (480, 501)] {
            history.record(n, Duration::from_millis(ms));
        }
        assert_eq!(history.extrapolation_ceiling(500, 1000, budget), usize::MAX);
        history.record(500, Duration::from_millis(510));
        assert_eq!(history.extrapolation_ceiling(499, 1000, budget), usize::MAX);
        assert_eq!(history.extrapolation_ceiling(500, 1000, budget), 666);
        assert_eq!(history.extrapolation_ceiling(700, 1000, budget), 700);
        history.record(600, Duration::from_millis(375));
        assert_eq!(history.extrapolation_ceiling(500, 1000, budget), 800);
    }

    #[test]
    fn a_large_miss_bounds_only_fits_that_cross_it_until_it_expires() {
        let mut history = ServiceHistory::default();
        let budget = Duration::from_millis(500);
        history.record(3000, Duration::from_millis(625));
        assert_eq!(
            history.extrapolation_ceiling(2000, 4000, budget),
            usize::MAX
        );
        history.record(3000, Duration::from_millis(626));
        assert_eq!(
            history.extrapolation_ceiling(2000, 2999, budget),
            usize::MAX
        );
        assert_eq!(history.extrapolation_ceiling(2000, 3000, budget), 2500);
        for _ in 0..HISTORY {
            history.record(2000, Duration::from_millis(350));
        }
        assert_eq!(
            history.extrapolation_ceiling(2000, 4000, budget),
            usize::MAX
        );
    }

    #[test]
    fn cheap_large_batch_after_misses_cannot_double_on_an_uncorroborated_fit() {
        // Rounded leader samples from the shared-recipient run. The setup
        // fit alone predicts a doubling after the first 1,162-input batch.
        let mut sizing = ProposalSizing {
            limit: Some((1162, 500)),
            ..Default::default()
        };
        for (n, ms) in [
            (665, 755),
            (460, 514),
            (460, 468),
            (465, 324),
            (719, 371),
            (460, 268),
            (460, 235),
        ] {
            sizing.history.record(n, Duration::from_millis(ms));
        }
        sizing.observe(1162, Duration::from_millis(330));
        assert!(
            sizing
                .history
                .capacity(&sizing.observations, Duration::from_millis(500))
                .is_some_and(|n| n >= 2324)
        );
        assert_eq!(sizing.input_limit(500, 20_000, false), 1760);
    }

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
    fn a_warm_leader_can_escape_repeated_at_limit_batches_despite_a_larger_miss() {
        // Rounded disjoint-pair rotation. The old count-only rule held at
        // 200 each turn, even though the two 200-input batches had headroom.
        for (learned, busy, pending, expected) in [
            (true, false, 20_000, 225),
            (true, true, 20_000, 200),
            (true, false, 200, 200),
            (false, false, 20_000, 250),
        ] {
            let mut sizing = ProposalSizing {
                limit: learned.then_some((200, 500)),
                ..Default::default()
            };
            for (n, ms) in [(200, 232), (243, 236), (486, 513), (200, 209)] {
                sizing.observe(n, Duration::from_millis(ms));
            }
            assert_eq!(sizing.input_limit(500, pending, busy), expected);
            assert_eq!(sizing.input_limit(500, 20_000, false), expected);
        }
    }

    #[test]
    fn a_probe_requires_two_measured_rates_and_respects_every_miss() {
        for (n, ms, miss, expected) in [
            (200, 400, 486, 206), // Second rate 250. Spend 50 / 8.
            (200, 200, 240, 204), // Miss rate 233. Spend 33 / 8.
            (199, 100, 486, 200), // Only one batch at the limit.
            (200, 500, 486, 200), // Only one batch with headroom.
            (200, 0, 486, 200),   // No measurable second rate.
        ] {
            let mut sizing = ProposalSizing {
                limit: Some((200, 500)),
                ..Default::default()
            };
            for (inputs, elapsed) in [(200, 200), (n, ms), (miss, 513), (800, 550)] {
                sizing.observe(inputs, Duration::from_millis(elapsed));
            }
            assert_eq!(sizing.input_limit(500, 20_000, false), expected);
        }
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
