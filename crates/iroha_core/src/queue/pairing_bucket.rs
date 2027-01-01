//! The token bucket for signature checks that fee-exempt SCCP submissions make this node run
//! before they have paid anything (`specs/sccp.md` §4.9, §4.19): 8 per second with a burst
//! of 32.
//!
//! A bucket stores what each source still owes, not the credit that is left. Time repays all
//! sources in equal parts, so a bucket never grants more than its rate for long, however many
//! sources share it, and one source that owes much does not slow the repayment of the others to a
//! stop.

use std::{collections::BTreeMap, time::Instant};

/// Time that repays one token.
pub(super) const TOKEN_NS: u64 = 125_000_000;
/// What a bucket without debts lends at once.
pub(super) const BURST_NS: u64 = 32 * TOKEN_NS;
/// A source that owes this much starts nothing more until time has repaid a part.
pub(super) const SOURCE_SHARE_NS: u64 = BURST_NS / 4;

/// The nanoseconds that each source still owes. A source without debt has no entry, so the table
/// holds only sources that a recent submission named.
#[derive(Debug)]
pub(super) struct Debts<S>(BTreeMap<S, u64>);

impl<S> Debts<S> {
    pub(super) const fn none() -> Self {
        Self(BTreeMap::new())
    }

    /// Every debt, without its source.
    pub(super) fn amounts(&self) -> impl Iterator<Item = u64> {
        self.0.values().copied()
    }
}

impl<S: Ord> Debts<S> {
    pub(super) fn of(&self, source: &S) -> u64 {
        self.0.get(source).copied().unwrap_or_default()
    }

    /// Charge `tokens` to `source`.
    pub(super) fn add(&mut self, source: S, tokens: u32) {
        let debt = self.0.entry(source).or_insert(0);
        *debt = debt.saturating_add(u64::from(tokens).saturating_mul(TOKEN_NS));
    }

    /// Drop up to `amount` nanoseconds of what `source` owes, and return how much it was.
    pub(super) fn forgive(&mut self, source: &S, amount: u64) -> u64 {
        let owed = self.of(source);
        let forgiven = amount.min(owed);
        if forgiven == owed {
            self.0.remove(source);
        } else if let Some(debt) = self.0.get_mut(source) {
            *debt -= forgiven;
        }
        forgiven
    }

    /// Spend `credit` nanoseconds on all sources in equal parts. Only credit that nobody owes
    /// is left over, and it is lost.
    pub(super) fn repay(&mut self, mut credit: u64) {
        // Each pass clears a source, or leaves less than one nanosecond for each of them.
        while credit > 0 && !self.0.is_empty() {
            let part = (credit / self.0.len() as u64).max(1);
            self.0.retain(|_, debt| {
                let paid = part.min(*debt).min(credit);
                *debt -= paid;
                credit -= paid;
                *debt > 0
            });
        }
    }
}

/// One token bucket that several sources share.
#[derive(Debug)]
pub(super) struct PairingBucket<S> {
    pub(super) last_refill: Instant,
    owed: Debts<S>,
}

impl<S: Ord> Default for PairingBucket<S> {
    /// A bucket to which nobody owes anything now.
    fn default() -> Self {
        Self::full(Instant::now())
    }
}

impl<S: Ord> PairingBucket<S> {
    /// A bucket to which nobody owes anything.
    pub(super) const fn full(now: Instant) -> Self {
        Self {
            last_refill: now,
            owed: Debts::none(),
        }
    }

    /// Repay the time since the last call, in equal parts for every source that owes.
    pub(super) fn refill(&mut self, now: Instant) {
        // Monotonic time prevents wall-clock rollback from minting tokens.
        let elapsed = now.saturating_duration_since(self.last_refill);
        self.last_refill = self.last_refill.max(now);
        self.owed
            .repay(u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX));
    }

    /// What `source` still owes.
    pub(super) fn owed_by(&self, source: &S) -> u64 {
        self.owed.of(source)
    }

    /// Credit that is left when every debt counts in full.
    pub(super) fn free_ns(&self) -> u64 {
        self.owed.amounts().fold(BURST_NS, u64::saturating_sub)
    }

    /// Whether `source` may start work of a size that only its submission names.
    ///
    /// The size counts after the start ([`Self::owe`]), because a submission can cost more than
    /// a burst. A source therefore starts nothing while it owes a share or more. What the others
    /// owe does not matter, or a few abusive sources could keep everyone out. In return the
    /// caller must not let a sender make up sources: the work that all of them can start at
    /// once grows with their number.
    pub(super) fn may_start(&self, source: &S) -> bool {
        self.owed_by(source) < SOURCE_SHARE_NS
    }

    /// Charge `tokens` to `source`.
    pub(super) fn owe(&mut self, source: S, tokens: u32) {
        self.owed.add(source, tokens);
    }

    /// Drop up to `amount` nanoseconds of what `source` owes, for work that was never done.
    pub(super) fn forgive(&mut self, source: &S, amount: u64) {
        self.owed.forgive(source, amount);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const SECOND: Duration = Duration::from_secs(1);

    fn owed(bucket: &PairingBucket<u8>, source: u8) -> u64 {
        bucket.owed_by(&source)
    }

    #[test]
    fn time_repays_every_source_in_equal_parts_and_spends_no_credit_twice() {
        let now = Instant::now();
        let mut bucket = PairingBucket::full(now);
        bucket.owe(1, 2);
        bucket.owe(2, 20);
        // Eight tokens: two clear the first source, six are left for the second.
        bucket.refill(now + SECOND);
        assert_eq!(owed(&bucket, 1), 0);
        assert_eq!(owed(&bucket, 2), 14 * TOKEN_NS);
        assert_eq!(
            bucket.owed.amounts().count(),
            1,
            "a source without debt has no entry"
        );
        assert_eq!(bucket.free_ns(), 18 * TOKEN_NS);

        // The same instant and an earlier one repay nothing.
        bucket.refill(now + SECOND);
        bucket.refill(now);
        assert_eq!(owed(&bucket, 2), 14 * TOKEN_NS);
        bucket.owe(3, 14);
        bucket.refill(now + 2 * SECOND);
        assert_eq!(owed(&bucket, 2), 10 * TOKEN_NS);
        assert_eq!(owed(&bucket, 3), 10 * TOKEN_NS);

        // Unused time is not saved beyond the burst.
        bucket.refill(now + 3_600 * SECOND);
        assert_eq!(bucket.owed.amounts().count(), 0);
        assert_eq!(bucket.free_ns(), BURST_NS);
    }

    #[test]
    fn a_forgiven_debt_never_becomes_credit() {
        let mut debts = Debts::none();
        debts.add(1_u8, 3);
        assert_eq!(debts.forgive(&1, TOKEN_NS), TOKEN_NS);
        assert_eq!(debts.of(&1), 2 * TOKEN_NS);
        assert_eq!(debts.forgive(&1, 5 * TOKEN_NS), 2 * TOKEN_NS);
        assert_eq!(debts.amounts().count(), 0, "a paid debt has no entry");
        assert_eq!(debts.forgive(&1, TOKEN_NS), 0);
        assert_eq!(debts.amounts().count(), 0);
    }

    #[test]
    fn a_remainder_smaller_than_the_number_of_sources_is_still_repaid() {
        let now = Instant::now();
        let mut bucket = PairingBucket::full(now);
        for source in 0..3 {
            bucket.owe(source, 1);
        }
        bucket.refill(now + Duration::from_nanos(4));
        let total: u64 = (0..3).map(|source| owed(&bucket, source)).sum();
        assert_eq!(total, 3 * TOKEN_NS - 4);
    }

    #[test]
    fn no_number_of_abusive_sources_takes_the_bucket_from_another() {
        let now = Instant::now();
        let mut bucket = PairingBucket::full(now);
        // Far more than a burst, for one source.
        assert!(bucket.may_start(&1));
        bucket.owe(1, 1_000);
        assert!(!bucket.may_start(&1));
        // More sources than shares fit in the burst.
        for source in 2..=10 {
            bucket.owe(source, 8);
            assert!(!bucket.may_start(&source));
        }
        assert!(bucket.may_start(&11), "another source is served at once");

        // Together they still get no more than the rate: ten sources share eight tokens.
        bucket.refill(now + SECOND);
        let total: u64 = (1..=10).map(|source| owed(&bucket, source)).sum();
        assert_eq!(total, (1_000 + 9 * 8 - 8) * TOKEN_NS);
        assert!(bucket.may_start(&2));
        assert!(!bucket.may_start(&1));
    }
}
