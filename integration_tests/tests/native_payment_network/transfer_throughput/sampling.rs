//! Bounded observations beside dispatch and ordered authentication. Queue and RSS
//! peaks are sampled lower bounds. No observation supplies payment or finality evidence.

use std::{
    collections::BTreeMap,
    process::Command,
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime},
};

use eyre::{Result, eyre};
use iroha::blocking::Client;
use iroha_data_model::account::address::{ChainDiscriminantGuard, chain_discriminant};
use iroha_test_network::Network;

/// Nominal interval between diagnostics sweeps, with at most one outstanding per validator.
const PERIOD: Duration = Duration::from_millis(200);
/// The wall clock may be slewed by less than this between two sweeps.
const CLOCK_SLACK: Duration = Duration::from_millis(1);

/// One wall clock reading between two readings of the monotonic clock. All validators read the
/// same host's wall clock, and setting it back would shorten the lag of a late record.
#[derive(Clone, Copy)]
struct ClockReading {
    /// Read before the wall clock.
    before: Instant,
    /// The clock that stamps headers and log records.
    wall: SystemTime,
    /// Read after the wall clock.
    after: Instant,
}

impl ClockReading {
    /// Read both clocks now.
    fn take() -> Self {
        let before = Instant::now();
        let wall = SystemTime::now();
        Self {
            before,
            wall,
            after: Instant::now(),
        }
    }

    /// Whether the wall clock advanced at least as much as the time that certainly passed
    /// since `earlier`. A forward step only lengthens lags, so it needs no check.
    fn kept_up_since(&self, earlier: &Self) -> bool {
        let passed = self.before.saturating_duration_since(earlier.after);
        match self.wall.duration_since(earlier.wall) {
            Ok(advanced) => advanced.saturating_add(CLOCK_SLACK) >= passed,
            Err(set_back) => set_back.duration().saturating_add(passed) <= CLOCK_SLACK,
        }
    }
}

/// Read the same operator-authenticated queue snapshot used in the terminal diagnostics.
pub(super) fn queue(
    client: &Client,
    deadline: Instant,
) -> Result<iroha_data_model::block::consensus::SumeragiDiagnosticsStatus> {
    let reader = client.with_request_deadline(deadline)?;
    let key = reader
        .client()
        .operator_key_pair()
        .cloned()
        .ok_or_else(|| eyre!("test peer has no diagnostics operator"))?;
    Ok(reader.operator_client(key)?.consensus().diagnostics()?)
}

/// Observed maxima and explicit coverage for a single validator.
#[derive(Default)]
struct Samples {
    /// Number of valid snapshots.
    polls: usize,
    /// Number of unavailable snapshots.
    errors: usize,
    /// Maximum queued entry count.
    depth: u64,
    /// Maximum retained queue charge in bytes.
    bytes: u64,
    /// Oldest observed queued transaction in milliseconds.
    age: u64,
    /// First and most recent process CPU counter.
    cpu: Option<(Duration, Duration)>,
    /// Count failed reads too, so a missing first or last endpoint cannot shorten the delta.
    attempts: usize,
    /// Whether the latest process table included this PID.
    latest: bool,
    /// Sampled resident set peak in KiB.
    rss: Option<u64>,
    /// Number of valid process reads.
    processes: usize,
}

impl Samples {
    /// Compute independent peaks, which can occur in different sweeps.
    fn record_queue(&mut self, depth: u64, bytes: u64, age: u64) {
        self.polls += 1;
        self.depth = self.depth.max(depth);
        self.bytes = self.bytes.max(bytes);
        self.age = self.age.max(age);
    }

    /// Keep the startup reading for a delta. Refuse a regressing process counter.
    fn record_process(&mut self, row: Option<(Duration, u64)>) {
        self.attempts += 1;
        self.latest = row.is_some();
        let Some((cpu, rss)) = row else {
            return;
        };
        self.processes += 1;
        self.rss = Some(self.rss.unwrap_or_default().max(rss));
        if self.attempts == 1 {
            self.cpu = Some((cpu, cpu));
        } else {
            self.cpu = self
                .cpu
                .and_then(|(first, last)| (cpu >= last).then_some((first, cpu)));
        }
    }

    /// Delta requires both endpoints, a continuous process identity and monotone counters.
    fn cpu_delta(&self, valid: bool) -> Option<Duration> {
        self.cpu
            .filter(|_| valid && self.latest && self.processes >= 2)
            .and_then(|(first, last)| last.checked_sub(first))
    }
}

/// Parse BSD `M:SS.cc` and Linux `[days-]HH:MM:SS` cumulative user + system CPU.
fn cpu_time(raw: &str) -> Option<Duration> {
    let (days, time) = match raw.split_once('-') {
        Some((days, rest)) => (days.parse::<u64>().ok()?, rest),
        None => (0, raw),
    };
    let (prefix, seconds) = time.rsplit_once(':')?;
    let minutes = match prefix.split_once(':') {
        Some((hours, minutes)) => {
            let hours = hours.parse::<u64>().ok()?;
            let minutes = minutes.parse::<u64>().ok()?;
            if minutes >= 60 {
                return None;
            }
            hours.checked_mul(60)?.checked_add(minutes)?
        }
        None => prefix.parse::<u64>().ok()?,
    };
    let (seconds, fraction) = seconds.split_once('.').unwrap_or((seconds, "0"));
    let seconds = seconds.parse::<u64>().ok()?;
    if seconds >= 60
        || !(1..=9).contains(&fraction.len())
        || !fraction.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let nanos = fraction.parse::<u32>().ok()? * 10u32.pow(9 - u32::try_from(fraction.len()).ok()?);
    Some(Duration::new(
        days.checked_mul(86400)?
            .checked_add(minutes.checked_mul(60)?)?
            .checked_add(seconds)?,
        nanos,
    ))
}

/// Restrict the process-table request to the test network's own validator PIDs.
fn processes(pids: &[Option<u32>]) -> BTreeMap<u32, (Duration, u64)> {
    let ids = pids
        .iter()
        .flatten()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let mut found = BTreeMap::new();
    if ids.is_empty() {
        return found;
    }
    let Ok(output) = Command::new("ps")
        .args(["-p", &ids, "-o", "pid=", "-o", "time=", "-o", "rss="])
        .output()
    else {
        return found;
    };
    if output.status.success() {
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let mut fields = line.split_whitespace();
            if let (Some(pid), Some(cpu), Some(rss), None) = (
                fields.next().and_then(|s| s.parse().ok()),
                fields.next().and_then(cpu_time),
                fields.next().and_then(|s| s.parse().ok()),
                fields.next(),
            ) {
                found.insert(pid, (cpu, rss));
            }
        }
    }
    found
}

/// Collect one process snapshot per second and at both ends of the load interval.
fn sample_processes(pids: &[Option<u32>], samples: &mut [Samples]) {
    let rows = processes(pids);
    for (pid, sample) in pids.iter().zip(samples) {
        sample.record_process(pid.and_then(|id| rows.get(&id)).copied());
    }
}

/// Scope polling to dispatch and authentication. Stop even on observer refusal or panic.
/// Also returns whether the host's wall clock was never set back between two sweeps.
pub(super) fn during<T>(
    network: &Network,
    runtime: &tokio::runtime::Runtime,
    clients: &[Client],
    start: Instant,
    work: impl FnOnce() -> T,
) -> (T, bool) {
    let pids: Vec<_> = network
        .validators()
        .iter()
        .map(|peer| runtime.block_on(peer.process_id()))
        .collect();
    let mut samples: Vec<_> = clients.iter().map(|_| Samples::default()).collect();
    let discriminant = chain_discriminant();
    let (result, (span, steady)) = thread::scope(|scope| {
        let (stop, done) = mpsc::channel::<()>();
        let samples = &mut samples;
        let pids = &pids;
        let sampler = scope.spawn(move || {
            let _chain = ChainDiscriminantGuard::enter(discriminant);
            let began = Instant::now();
            let mut clock = ClockReading::take();
            let mut steady = true;
            let mut read_clock = || {
                let now = ClockReading::take();
                steady &= now.kept_up_since(&clock);
                clock = now;
            };
            sample_processes(pids, samples);
            let mut next_process = start + Duration::from_secs(1);
            let mut next = start;
            let mut first = 0;
            while done.recv_timeout(next.saturating_duration_since(Instant::now()))
                == Err(mpsc::RecvTimeoutError::Timeout)
            {
                read_clock();
                let now = Instant::now();
                next = now + PERIOD;
                if now >= next_process {
                    sample_processes(pids, samples);
                    next_process = now + Duration::from_secs(1);
                }
                // Bound each sweep to one deadline. Rotate priority so a stalled
                // peer cannot make all following validators permanently invisible.
                for offset in 0..clients.len() {
                    let index = (first + offset) % clients.len();
                    let sample = &mut samples[index];
                    match queue(&clients[index], next) {
                        Ok(q) => sample.record_queue(
                            q.tx_queue_depth,
                            q.tx_queue_retained_bytes,
                            q.tx_queue_oldest_queued_age_ms,
                        ),
                        Err(err) => {
                            sample.errors += 1;
                            if sample.errors == 1 {
                                eprintln!(
                                    "validator_index={index} first_queue_sampling_error={err}"
                                );
                            }
                        }
                    }
                }
                first = (first + 1) % clients.len();
            }
            sample_processes(pids, samples);
            read_clock();
            (began.elapsed(), steady)
        });
        let result = work();
        drop(stop);
        (result, sampler.join().expect("validator sampler panicked"))
    });
    for ((peer, pid), sample) in network.validators().iter().zip(pids).zip(samples) {
        let valid =
            pid.is_some() && runtime.block_on(peer.process_id()) == pid && peer.is_running();
        let cpu = sample.cpu_delta(valid);
        let present = |value| (sample.polls > 0).then_some(value);
        eprintln!(
            "validator={} pid={pid:?} queue_sample_period_ms={} queue_samples={} queue_sample_errors={} sampled_queue_depth_max={:?} sampled_queue_retained_bytes_max={:?} sampled_queue_age_ms_max={:?} process_samples={} process_attempts={} sampling_span_ms={} process_cpu_delta={cpu:?} sampled_rss_kib_max={:?}",
            peer.mnemonic(),
            PERIOD.as_millis(),
            sample.polls,
            sample.errors,
            present(sample.depth),
            present(sample.bytes),
            present(sample.age),
            sample.processes,
            sample.attempts,
            span.as_millis(),
            sample.rss.filter(|_| valid)
        );
    }
    eprintln!("host_wall_clock_never_set_back={steady}");
    (result, steady)
}

/// A wall clock that is set back, stands still or falls behind is found. A forward step, a
/// small slew and a pause of the reading thread are not mistaken for one.
#[test]
fn a_wall_clock_set_back_between_two_sweeps_is_found() {
    let ms = Duration::from_millis;
    let start = Instant::now();
    let wall = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
    let first = ClockReading {
        before: start,
        wall,
        after: start + ms(1),
    };
    let next = |wall, before: u64, after: u64| ClockReading {
        before: start + ms(before),
        wall,
        after: start + ms(after),
    };
    for (wall, before, after, kept) in [
        (wall + ms(200), 200, 201, true),
        (wall + ms(199), 201, 202, true),
        (wall + ms(5_000), 200, 201, true),
        // The thread paused between its own readings: only 199 ms certainly passed.
        (wall + ms(198), 200, 900, true),
        (wall + ms(197), 200, 201, false),
        (wall, 200, 201, false),
        (wall.checked_sub(ms(50)).unwrap(), 200, 201, false),
        (wall.checked_sub(ms(2)).unwrap(), 1, 2, false),
        (wall.checked_sub(ms(1)).unwrap(), 1, 2, true),
    ] {
        assert_eq!(next(wall, before, after).kept_up_since(&first), kept);
    }
    let reading = ClockReading::take();
    assert!(reading.kept_up_since(&reading));
}

/// Process counters are cumulative, independent of host uptime and scheduling delays.
#[test]
fn bsd_and_linux_cpu_times_reject_corruption_and_overflow() {
    assert_eq!(cpu_time("62:03.45"), Some(Duration::from_millis(3_723_450)));
    assert_eq!(cpu_time("01:02:03"), Some(Duration::from_secs(3723)));
    assert_eq!(cpu_time("1-01:02:03"), Some(Duration::from_secs(90123)));
    for value in [
        "1",
        "2:60",
        "1:75:02",
        "00:01.1234567890",
        "18446744073709551615:59",
    ] {
        assert_eq!(cpu_time(value), None);
    }
}

/// A low terminal queue reading cannot erase earlier occupancy or a different byte peak.
#[test]
fn independent_peaks_survive_drain_and_cpu_regression_invalidates_delta() {
    let mut samples = Samples::default();
    samples.record_queue(30, 700, 1);
    samples.record_queue(28, 800, 7);
    samples.record_queue(0, 0, 0);
    assert_eq!(
        (samples.depth, samples.bytes, samples.age, samples.polls),
        (30, 800, 7, 3)
    );
    samples.record_process(Some((Duration::from_secs(2), 800)));
    samples.record_process(None);
    samples.record_process(Some((Duration::from_secs(5), 200)));
    assert_eq!(samples.rss, Some(800));
    assert_eq!(
        samples.cpu,
        Some((Duration::from_secs(2), Duration::from_secs(5)))
    );
    assert_eq!(samples.cpu_delta(true), Some(Duration::from_secs(3)));
    assert_eq!(samples.cpu_delta(false), None);
    samples.record_process(None);
    assert_eq!(samples.cpu_delta(true), None);
    samples.record_process(Some((Duration::from_secs(1), 900)));
    samples.record_process(Some((Duration::from_secs(20), 10)));
    assert!(samples.cpu.is_none());
    assert_eq!(samples.rss, Some(900));
    let mut missing = [Samples::default()];
    sample_processes(&[None], &mut missing);
    assert_eq!(missing[0].processes, 0);
    assert_eq!(missing[0].rss, None);
    missing[0].record_process(Some((Duration::from_secs(2), 100)));
    missing[0].record_process(Some((Duration::from_secs(3), 100)));
    assert_eq!(missing[0].cpu_delta(true), None);
}
