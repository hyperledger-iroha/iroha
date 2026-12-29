//! Attributes the time that the relay runs to incentive epochs.
use super::{
    IncentiveLogger, Mutex, RelayId, RelayPerformanceAccumulator, SnapshotKind,
    measurement::write_snapshot, shutdown::ShutdownSignal,
};
use std::{
    num::NonZeroU64,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tracing::warn;

/// Length of an incentive epoch.
pub(super) const INCENTIVE_EPOCH: NonZeroU64 =
    NonZeroU64::new(60 * 60).expect("an hour is not empty");
/// Longest time between two samples, and between two attempts to write a snapshot. A crash loses
/// at most this much uptime from `/metrics`. It loses the running epoch from the snapshot log, and
/// the epochs that the disk has refused so far.
const SAMPLE_INTERVAL: Duration = Duration::from_secs(60);

/// What one sample adds to an epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EpochShare {
    epoch: u32,
    /// Seconds that the relay ran in this epoch since the last sample.
    uptime: u64,
    /// Seconds of this epoch that have passed.
    elapsed: u64,
}

/// Measures uptime on the monotonic clock and places it on the wall clock.
///
/// Each sample covers the time that ends now. A wall clock that is set in
/// between therefore moves uptime to another epoch, but cannot create or lose
/// any.
struct UptimeMeter {
    epoch_secs: NonZeroU64,
    sampled_at: Instant,
    /// Time that does not fill a second yet.
    remainder: Duration,
}

impl UptimeMeter {
    fn new(epoch_secs: NonZeroU64, now: Instant) -> Self {
        Self {
            epoch_secs,
            sampled_at: now,
            remainder: Duration::ZERO,
        }
    }

    /// Time until the next sample is due. An epoch always ends with a sample.
    fn until_next(&self, wall: SystemTime) -> Duration {
        let into_epoch = unix_secs(wall) % self.epoch_secs;
        SAMPLE_INTERVAL.min(Duration::from_secs(self.epoch_secs.get() - into_epoch))
    }

    fn sample(&mut self, now: Instant, wall: SystemTime) -> Vec<EpochShare> {
        let ran = now.saturating_duration_since(self.sampled_at) + self.remainder;
        self.sampled_at = now;
        self.remainder = Duration::from_nanos(u64::from(ran.subsec_nanos()));
        let window = self.epoch_secs.get();
        let end = unix_secs(wall);
        let mut from = end.saturating_sub(ran.as_secs());
        let mut shares = Vec::new();
        while from < end {
            let epoch = from / window;
            let started = epoch * window;
            let until = started.saturating_add(window).min(end);
            shares.push(EpochShare {
                epoch: u32::try_from(epoch).unwrap_or(u32::MAX),
                uptime: until - from,
                elapsed: until - started,
            });
            from = until;
        }
        shares
    }
}

pub(super) fn unix_secs(wall: SystemTime) -> u64 {
    wall.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Record uptime until the relay drains. The snapshot log gets each epoch when
/// it is over, and the current one at the end. A snapshot that the disk refused
/// is written again after each sample, until its epoch leaves the accumulator.
pub(super) async fn track_uptime(
    performance: Arc<Mutex<RelayPerformanceAccumulator>>,
    relay_id: RelayId,
    log: Option<Arc<IncentiveLogger>>,
    signal: ShutdownSignal,
) {
    let mut meter = UptimeMeter::new(INCENTIVE_EPOCH, Instant::now());
    let mut current: Option<u32> = None;
    loop {
        let draining = tokio::select! {
            () = tokio::time::sleep(meter.until_next(SystemTime::now())) => false,
            () = signal.draining() => true,
        };
        for share in meter.sample(Instant::now(), SystemTime::now()) {
            if let Some(ended) = current.filter(|epoch| *epoch != share.epoch) {
                snapshot(&performance, relay_id, log.as_ref(), ended).await;
            }
            current = Some(share.epoch);
            if let Err(error) = performance.lock().await.try_record_service(
                share.epoch,
                share.uptime,
                share.elapsed,
            ) {
                warn!(epoch = share.epoch, %error, "relay uptime was not recorded");
            }
        }
        if draining && let Some(epoch) = current {
            snapshot(&performance, relay_id, log.as_ref(), epoch).await;
        }
        if let Some(log) = &log {
            let owed = performance.lock().await.owed_snapshots();
            for (epoch, kind) in owed {
                write_snapshot(&performance, relay_id, log, epoch, kind).await;
            }
        }
        if draining {
            return;
        }
    }
}

async fn snapshot(
    performance: &Mutex<RelayPerformanceAccumulator>,
    relay_id: RelayId,
    log: Option<&Arc<IncentiveLogger>>,
    epoch: u32,
) {
    if let Some(log) = log {
        write_snapshot(performance, relay_id, log, epoch, SnapshotKind::Uptime).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{measurement::tests::incentive_log_in, shutdown::Circuits};

    const HOUR: NonZeroU64 = INCENTIVE_EPOCH;

    fn wall(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }
    fn share(epoch: u32, uptime: u64, elapsed: u64) -> EpochShare {
        EpochShare {
            epoch,
            uptime,
            elapsed,
        }
    }

    #[test]
    fn uptime_is_split_where_the_epoch_ends() {
        let start = Instant::now();
        let mut meter = UptimeMeter::new(HOUR, start);
        // The relay starts 20 minutes into epoch 10 and runs for a minute.
        let minute = Duration::from_secs(60);
        assert_eq!(
            meter.sample(start + minute, wall(36_000 + 1_260)),
            [share(10, 60, 1_260)],
            "the 20 minutes that it missed count as elapsed only"
        );
        // A late sample 50 minutes later covers the end of the epoch.
        let late = start + minute + 50 * minute;
        assert_eq!(
            meter.sample(late, wall(36_000 + 1_260 + 3_000)),
            [share(10, 2_340, 3_600), share(11, 660, 660)]
        );
        assert!(
            meter.sample(late, wall(36_000 + 1_260 + 3_000)).is_empty(),
            "no time has passed"
        );
    }

    #[test]
    fn samples_lose_no_fraction_of_a_second() {
        let start = Instant::now();
        let mut meter = UptimeMeter::new(HOUR, start);
        let step = Duration::from_millis(1_700);
        let mut uptime = 0;
        for index in 1..=1_000 {
            let now = start + index * step;
            let at = wall(36_000) + index * step;
            uptime += meter
                .sample(now, at)
                .iter()
                .map(|share| share.uptime)
                .sum::<u64>();
        }
        assert_eq!(uptime, 1_700);
    }

    #[test]
    fn a_wall_clock_that_is_set_neither_creates_nor_loses_uptime() {
        let start = Instant::now();
        let mut meter = UptimeMeter::new(HOUR, start);
        let minute = Duration::from_secs(60);
        let month = 30 * 24 * 3_600;
        for (sample, at) in [
            (1, 36_000 + 600),
            (2, 36_000 + 660 + month),
            (3, 36_000 + 720),
            (4, 30),
        ] {
            let shares = meter.sample(start + sample * minute, wall(at));
            let uptime: u64 = shares.iter().map(|share| share.uptime).sum();
            assert_eq!(uptime, at.min(60), "sample {sample}: {shares:?}");
            assert!(shares.iter().all(|share| share.uptime <= share.elapsed));
        }
        let before_1970 = UNIX_EPOCH - Duration::from_secs(5);
        assert!(meter.sample(start + 5 * minute, before_1970).is_empty());
    }

    #[test]
    fn an_epoch_ends_with_a_sample() {
        let meter = UptimeMeter::new(HOUR, Instant::now());
        assert_eq!(meter.until_next(wall(36_000)), SAMPLE_INTERVAL);
        assert_eq!(
            meter.until_next(wall(36_000 + 3_593)),
            Duration::from_secs(7)
        );
    }

    #[tokio::test]
    async fn the_running_epoch_is_recorded_when_the_relay_drains() {
        let relay_id = [7; 32];
        let performance = Arc::new(Mutex::new(RelayPerformanceAccumulator::new(relay_id)));
        let circuits = Circuits::new();
        let tracker = tokio::spawn(track_uptime(
            Arc::clone(&performance),
            relay_id,
            None,
            circuits.signal(),
        ));
        tokio::time::sleep(Duration::from_millis(1_200)).await;
        circuits.drain(Duration::from_secs(60)).await;
        tracker.await.expect("tracker ends by itself");
        let uptime: u64 = performance
            .lock()
            .await
            .summaries()
            .iter()
            .map(|summary| summary.uptime_seconds)
            .sum();
        assert!(uptime >= 1, "the first sample was due after a minute");
    }

    #[tokio::test]
    async fn a_snapshot_is_written_as_soon_as_the_disk_takes_it() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let spool = directory.path().join("spool");
        let log = incentive_log_in(&spool);
        let files = |epoch: u32| {
            let name = format!("-epoch-{epoch}-");
            std::fs::read_dir(&spool)
                .expect("read spool")
                .filter(|entry| {
                    let entry = entry.as_ref().expect("spool entry");
                    entry.file_name().to_string_lossy().contains(&name)
                })
                .count()
        };
        let relay_id = [7; 32];
        let performance = Arc::new(Mutex::new(RelayPerformanceAccumulator::new(relay_id)));
        for epoch in [10, 11] {
            let recorded = performance.lock().await.try_record_service(epoch, 60, 60);
            recorded.expect("open epoch");
        }
        // The disk refuses the epoch that has just ended.
        #[cfg(not(windows))]
        std::fs::remove_dir_all(&spool).expect("remove spool");
        // Windows retains the spool and its lock for the logger's lifetime.
        // Refuse the sync after staging the actual bytes, then retry on that same spool.
        #[cfg(windows)]
        log.fail_next_snapshot_sync();
        snapshot(&performance, relay_id, Some(&log), 10).await;
        let state = async || {
            let epochs = performance.lock().await;
            let summary = epochs.summary(10).expect("summary").expect("open epoch");
            (summary.unwritten_snapshots, summary.snapshot_failures)
        };
        assert_eq!(state().await, (1, 1));

        #[cfg(windows)]
        assert!(crate::incentive_log::test_spool_entries(&spool).is_empty());
        #[cfg(not(windows))]
        std::fs::create_dir(&spool).expect("restore spool");
        let circuits = Circuits::new();
        let tracker = tokio::spawn(track_uptime(
            Arc::clone(&performance),
            relay_id,
            Some(Arc::clone(&log)),
            circuits.signal(),
        ));
        circuits.drain(Duration::from_secs(60)).await;
        tracker.await.expect("tracker ends by itself");
        assert_eq!(state().await, (0, 1));
        assert_eq!((files(10), files(11)), (1, 0), "epoch 11 owes no snapshot");
    }
}
