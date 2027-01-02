//! Scheduled offers, authenticated completion timestamps and steady-window acceptance.

use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    Missing,
    Rejected,
    Applied(Duration),
}

#[derive(Clone, Copy)]
pub(super) struct Schedule {
    pub offer_tps: usize,
    pub target_tps: usize,
    pub warmup_secs: usize,
    pub window_secs: usize,
    pub windows: usize,
    pub latency_limit: Duration,
}

impl Schedule {
    pub fn offers(self) -> usize {
        (self.warmup_secs + self.window_secs * self.windows) * self.offer_tps
    }

    pub fn arrival(self, index: usize) -> Duration {
        Duration::from_nanos((index as u64 * 1_000_000_000) / self.offer_tps as u64)
    }

    pub fn observation_limit(self) -> Duration {
        self.arrival(self.offers()) + Duration::from_secs(30)
    }

    fn window(self, time: Duration) -> Option<usize> {
        let elapsed = time.as_secs().checked_sub(self.warmup_secs as u64)?;
        let index = usize::try_from(elapsed / self.window_secs as u64).ok()?;
        (index < self.windows).then_some(index)
    }

    /// Count completion windows and compute latency ranks over the full steady arrival set.
    pub fn report(self, completions: &[Outcome]) -> Result<Report, &'static str> {
        if completions.len() != self.offers() {
            return Err("offer set changed after scheduling");
        }
        let warmup = Duration::from_secs(self.warmup_secs as u64);
        let limit = self.observation_limit();
        let mut latencies = Vec::new();
        let mut buckets = vec![0; self.windows];
        let mut warmup_arrivals_per_window = vec![0; self.windows];
        let mut steady_arrivals_per_window = vec![0; self.windows];
        let mut steady_arrivals_in_drain = 0;
        let mut missing_per_arrival_window = vec![0; self.windows];
        let mut missing = 0;
        let mut rejected = 0;
        for (index, completed) in completions.iter().enumerate() {
            let completed = match completed {
                Outcome::Missing => {
                    missing += 1;
                    if let Some(window) = self.window(self.arrival(index)) {
                        missing_per_arrival_window[window] += 1;
                    }
                    continue;
                }
                Outcome::Rejected => {
                    rejected += 1;
                    continue;
                }
                Outcome::Applied(completed) => completed,
            };
            if *completed >= limit {
                return Err("completion outside observation deadline");
            }
            let arrival = self.arrival(index);
            let latency = completed
                .checked_sub(arrival)
                .ok_or("completion before scheduled arrival")?;
            if arrival >= warmup {
                latencies.push(latency);
            }
            // Count outcomes observed in each fixed wall-clock interval. Draining later
            // reconciles outstanding offers and affects latency, but cannot boost throughput.
            if let Some(window) = self.window(*completed) {
                buckets[window] += 1;
                if arrival < warmup {
                    warmup_arrivals_per_window[window] += 1;
                } else {
                    steady_arrivals_per_window[window] += 1;
                }
            } else if arrival >= warmup {
                // The checked latency excludes completions before the offer.
                steady_arrivals_in_drain += 1;
            }
        }
        latencies.sort_unstable();
        // Unreconciled steady arrivals have infinite latency. The rank is over *all* offers.
        let arrivals = self.window_secs * self.windows * self.offer_tps;
        let percentile = |percent: usize| {
            let rank = (arrivals * percent).div_ceil(100);
            latencies.get(rank.checked_sub(1)?).copied()
        };
        Ok(Report {
            p50: percentile(50),
            p90: percentile(90),
            p95: percentile(95),
            p99: percentile(99),
            maximum: percentile(100),
            steady_arrivals_applied: latencies.len(),
            warmup_arrivals_per_window,
            steady_arrivals_per_window,
            steady_arrivals_in_drain,
            missing_per_arrival_window,
            missing,
            rejected,
            buckets,
        })
    }
}

/// Thread-local counts for one submission stage, attributed at its observed time.
pub(super) struct SubmissionCounts {
    pub total: usize,
    pub per_window: Vec<usize>,
}

impl SubmissionCounts {
    pub fn new(schedule: Schedule) -> Self {
        Self {
            total: 0,
            per_window: vec![0; schedule.windows],
        }
    }

    pub fn record(&mut self, schedule: Schedule, elapsed: Duration, count: usize) {
        self.total += count;
        if let Some(window) = schedule.window(elapsed) {
            self.per_window[window] += count;
        }
    }

    /// Record the accepted entries in an SDK-validated partial batch at reply time.
    pub fn record_partial(
        &mut self,
        schedule: Schedule,
        elapsed: Duration,
        statuses: impl Iterator<Item = u16>,
    ) {
        self.record(
            schedule,
            elapsed,
            statuses.filter(|&status| status == 202).count(),
        );
    }

    pub fn merge(&mut self, other: Self) {
        self.total += other.total;
        for (window, count) in self.per_window.iter_mut().zip(other.per_window) {
            *window += count;
        }
    }
}

#[derive(Debug)]
pub(super) struct Report {
    /// Median scheduled-to-authenticated latency over all steady offers.
    pub p50: Option<Duration>,
    /// Nearest rank over all steady offers, including non-completions at infinity.
    pub p90: Option<Duration>,
    /// The existing latency gate uses this same population.
    pub p95: Option<Duration>,
    /// Tail latency, infinite if the rank falls among unsuccessful offers.
    pub p99: Option<Duration>,
    /// Infinite unless every steady offer succeeded.
    pub maximum: Option<Duration>,
    pub steady_arrivals_applied: usize,
    /// Warmup offers authenticated in each measurement window, by completion time.
    pub warmup_arrivals_per_window: Vec<usize>,
    /// Measured offers authenticated in each measurement window, by completion time.
    pub steady_arrivals_per_window: Vec<usize>,
    /// Measured offers authenticated after the last measurement window.
    pub steady_arrivals_in_drain: usize,
    pub missing_per_arrival_window: Vec<usize>,
    pub missing: usize,
    pub rejected: usize,
    pub buckets: Vec<usize>,
}

impl Report {
    pub fn passes(&self, schedule: Schedule) -> bool {
        self.missing == 0
            && self.rejected == 0
            && self.p95.is_some_and(|p95| p95 <= schedule.latency_limit)
            && self
                .buckets
                .iter()
                .all(|count| *count >= schedule.target_tps * schedule.window_secs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Schedule = Schedule {
        offer_tps: 20,
        target_tps: 19,
        warmup_secs: 1,
        window_secs: 1,
        windows: 2,
        latency_limit: Duration::from_millis(40),
    };

    #[test]
    fn partial_acknowledgements_count_only_matched_202_responses_in_their_reply_window() {
        let mut partial = SubmissionCounts::new(S);
        for (ms, rows) in [
            (999, vec![202, 429]),
            (1000, vec![202, 503, 202]),
            (2000, vec![429, 422]),
            (3000, vec![429, 202]),
        ] {
            partial.record_partial(S, Duration::from_millis(ms), rows.into_iter());
        }
        assert_eq!(partial.total, 4);
        assert_eq!(partial.per_window, [2, 0]);
    }

    #[test]
    fn submissions_count_actual_start_and_reply_windows_across_workers() {
        let mut starts = SubmissionCounts::new(S);
        let mut replies = SubmissionCounts::new(S);
        for (start_ms, reply_ms, count) in [(999, 1000, 3), (1999, 2000, 5), (2999, 3000, 7)] {
            let mut worker_starts = SubmissionCounts::new(S);
            let mut worker_replies = SubmissionCounts::new(S);
            worker_starts.record(S, Duration::from_millis(start_ms), count);
            worker_replies.record(S, Duration::from_millis(reply_ms), count);
            starts.merge(worker_starts);
            replies.merge(worker_replies);
        }
        assert_eq!((starts.total, replies.total), (15, 15));
        assert_eq!(starts.per_window, [5, 7]);
        assert_eq!(replies.per_window, [3, 5]);
    }

    #[test]
    fn covers_arrival_pacing_half_open_windows_and_nearest_rank_latency() {
        let mut rows: Vec<_> = (0..S.offers())
            .map(|i| Outcome::Applied(S.arrival(i)))
            .collect();
        // Exactly 5% of 40 measured arrivals can be slower than the 95th percentile.
        rows[38] = Outcome::Applied(Duration::from_millis(2100));
        rows[39] = Outcome::Applied(Duration::from_millis(2150));
        let r = S.report(&rows).unwrap();
        assert_eq!(r.p95, Some(Duration::ZERO));
        assert_eq!(r.buckets, [18, 22]);
        assert!(!r.passes(S)); // A later burst cannot make an earlier interval pass.
        rows[38] = Outcome::Applied(S.arrival(38));
        assert!(S.report(&rows).unwrap().passes(S));
        rows[57] = Outcome::Applied(Duration::from_secs(3));
        rows[58] = Outcome::Applied(Duration::from_secs(3));
        assert_eq!(
            S.report(&rows).unwrap().p95,
            Some(Duration::from_millis(100))
        );
        assert!(!S.report(&rows).unwrap().passes(S));
    }

    /// Compare the compact finite-only vector with a full population including infinities.
    #[test]
    fn steady_ranks_include_rejections_missing_and_drain_but_exclude_warmup() {
        let schedule = Schedule {
            offer_tps: 100,
            ..S
        };
        let mut rows: Vec<_> = (0..schedule.offers())
            .map(|i| {
                Outcome::Applied(schedule.arrival(i) + Duration::from_millis((300 - i) as u64))
            })
            .collect();
        rows[299] = Outcome::Applied(Duration::from_secs(4));
        for unresolved in 0..=200 {
            let report = schedule.report(&rows).unwrap();
            let mut reference: Vec<_> = rows
                .iter()
                .enumerate()
                .skip(schedule.offer_tps)
                .map(|(i, row)| match row {
                    Outcome::Applied(time) => time
                        .checked_sub(schedule.arrival(i))
                        .expect("fixture application must follow its scheduled arrival"),
                    Outcome::Missing | Outcome::Rejected => Duration::MAX,
                })
                .collect();
            reference.sort_unstable();
            for (rank, actual) in [
                (100, report.p50),
                (180, report.p90),
                (190, report.p95),
                (198, report.p99),
                (200, report.maximum),
            ] {
                assert_eq!(actual.unwrap_or(Duration::MAX), reference[rank - 1]);
            }
            if unresolved < 200 {
                rows[299 - unresolved] = if unresolved % 2 == 0 {
                    Outcome::Rejected
                } else {
                    Outcome::Missing
                };
            }
        }
    }

    #[test]
    fn missing_warmup_and_steady_arrivals_have_distinct_percentile_effects() {
        let mut rows: Vec<_> = (0..S.offers())
            .map(|index| Outcome::Applied(S.arrival(index)))
            .collect();
        rows[..S.offer_tps].fill(Outcome::Missing);
        let report = S.report(&rows).unwrap();
        assert_eq!(report.missing, 20);
        assert_eq!(report.steady_arrivals_applied, 40);
        assert_eq!(report.missing_per_arrival_window, [0, 0]);
        assert_eq!(report.p95, Some(Duration::ZERO));

        rows[20] = Outcome::Missing;
        rows[40] = Outcome::Missing;
        assert_eq!(S.report(&rows).unwrap().p95, Some(Duration::ZERO));
        rows[59] = Outcome::Missing;
        let report = S.report(&rows).unwrap();
        assert_eq!(report.steady_arrivals_applied, 37);
        assert_eq!(report.missing_per_arrival_window, [1, 2]);
        assert_eq!(report.p95, None);
    }

    #[test]
    fn completion_windows_split_delayed_warmup_from_measured_offers_and_drain() {
        let mut rows = vec![Outcome::Missing; S.offers()];
        for (index, millis) in [
            (0, 999),
            (1, 1_000),
            (18, 2_999),
            (19, 3_000),
            (20, 1_000),
            (21, 1_999),
            (22, 2_000),
            (40, 2_999),
            (41, 3_000),
            (59, 32_999),
        ] {
            rows[index] = Outcome::Applied(Duration::from_millis(millis));
        }
        rows[42] = Outcome::Rejected;
        let report = S.report(&rows).unwrap();
        assert_eq!(report.buckets, [3, 3]);
        assert_eq!(report.warmup_arrivals_per_window, [1, 1]);
        assert_eq!(report.steady_arrivals_per_window, [2, 2]);
        assert_eq!(report.steady_arrivals_in_drain, 2);
        assert_eq!(report.steady_arrivals_applied, 6);
        assert_eq!(report.missing_per_arrival_window, [17, 16]);
        assert_eq!(report.rejected, 1);
        assert_eq!(report.p95, None);
        assert!(!report.passes(S));
    }

    #[test]
    fn missing_ingress_only_results_drain_and_time_travel_fail_closed() {
        let mut rows = vec![Outcome::Missing; S.offers()];
        let r = S.report(&rows).unwrap();
        assert_eq!(r.missing, S.offers());
        assert_eq!(r.p95, None);
        assert!(!r.passes(S));
        for (i, row) in rows.iter_mut().enumerate() {
            *row = Outcome::Applied(S.arrival(i));
        }
        assert!(S.report(&rows).unwrap().passes(S));
        rows[0] = Outcome::Rejected;
        let rejected = S.report(&rows).unwrap();
        assert_eq!(rejected.rejected, 1);
        assert_eq!(rejected.missing, 0);
        assert!(!rejected.passes(S));
        rows[0] = Outcome::Missing;
        assert!(!S.report(&rows).unwrap().passes(S));
        assert_eq!(S.observation_limit(), Duration::from_secs(33));
        rows[59] = Outcome::Applied(
            S.observation_limit()
                .checked_sub(Duration::from_nanos(1))
                .unwrap(),
        );
        assert!(S.report(&rows).is_ok());
        rows[59] = Outcome::Applied(S.observation_limit());
        assert!(S.report(&rows).is_err());
        rows[59] = Outcome::Applied(Duration::ZERO);
        assert!(S.report(&rows).is_err());
        assert!(S.report(&rows[..59]).is_err());
    }
}
