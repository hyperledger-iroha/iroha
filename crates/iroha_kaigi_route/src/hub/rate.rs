//! Token bucket for one session's incoming records.
use super::SendRate;
use std::time::Duration;
use tokio::time::Instant;

/// Two buckets, for bytes and records, that go into debt by at most one record. The debt is paid
/// by waiting before that record is handled.
#[derive(Debug)]
pub(super) struct Bucket {
    rate: SendRate,
    bytes: f64,
    records: f64,
    refilled_at: Instant,
}

impl Bucket {
    /// A full bucket.
    pub(super) fn new(rate: SendRate, now: Instant) -> Self {
        Self {
            rate,
            bytes: f64::from(rate.burst_bytes),
            records: f64::from(rate.burst_records),
            refilled_at: now,
        }
    }

    /// Pay for one record of `bytes` that arrived at `now`. Returns when it can be handled.
    pub(super) fn take(&mut self, bytes: u32, now: Instant) -> Instant {
        let elapsed = now
            .saturating_duration_since(self.refilled_at)
            .as_secs_f64();
        self.refilled_at = self.refilled_at.max(now);
        let refill = |level: f64, per_second: u32, burst: u32| {
            elapsed
                .mul_add(f64::from(per_second), level)
                .min(f64::from(burst))
        };
        self.bytes = refill(
            self.bytes,
            self.rate.bytes_per_second,
            self.rate.burst_bytes,
        ) - f64::from(bytes);
        self.records = refill(
            self.records,
            self.rate.records_per_second,
            self.rate.burst_records,
        ) - 1.0;
        let debt = (-self.bytes / f64::from(self.rate.bytes_per_second))
            .max(-self.records / f64::from(self.rate.records_per_second))
            .max(0.0);
        now + Duration::from_secs_f64(debt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: SendRate = SendRate {
        bytes_per_second: 1_000,
        burst_bytes: 2_000,
        records_per_second: 10,
        burst_records: 4,
    };

    #[test]
    fn a_burst_passes_and_the_rest_waits_for_its_bytes() {
        let start = Instant::now();
        let mut bucket = Bucket::new(RATE, start);
        assert_eq!(bucket.take(1_500, start), start);
        assert_eq!(bucket.take(500, start), start);
        assert_eq!(bucket.take(250, start), start + Duration::from_millis(250));
        // The debt is paid after 250 ms and one second refills 1000 bytes.
        let later = start + Duration::from_millis(1_250);
        assert_eq!(bucket.take(1_000, later), later);
        assert_eq!(bucket.take(1, later), later + Duration::from_millis(1));
    }

    #[test]
    fn small_records_are_limited_by_their_number() {
        let start = Instant::now();
        let mut bucket = Bucket::new(RATE, start);
        for _ in 0..4 {
            assert_eq!(bucket.take(1, start), start);
        }
        assert_eq!(bucket.take(1, start), start + Duration::from_millis(100));
    }

    #[test]
    fn an_idle_session_never_saves_more_than_a_burst() {
        let start = Instant::now();
        let mut bucket = Bucket::new(RATE, start);
        let later = start + Duration::from_secs(3_600);
        assert_eq!(bucket.take(2_000, later), later);
        assert_eq!(bucket.take(1_000, later), later + Duration::from_secs(1));
    }
}
