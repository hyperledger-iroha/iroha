//! Immediate class limits within the physical transport budgets.
//!
//! These counters have no waiter queue or reserved safety share. Each check
//! succeeds in full or leaves the counter unchanged. Physical byte budgets
//! retain their FIFO and safety rules, and the grant ledger owns release wakes.
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Debug)]
pub(super) struct Partition {
    pub(super) limit: usize,
    used: AtomicUsize,
}

impl Partition {
    pub(super) fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            limit,
            used: AtomicUsize::new(0),
        })
    }

    pub(super) fn try_reserve(self: &Arc<Self>, units: usize) -> Option<Charge> {
        self.used
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(units).filter(|&n| n <= self.limit)
            })
            .ok()?;
        Some(Charge {
            owner: Arc::clone(self),
            units,
        })
    }

    #[cfg(test)]
    pub(super) fn retained_total(&self) -> usize {
        self.used.load(Ordering::Acquire)
    }
}

/// Exclusive ownership of a count or byte charge through final consumption.
#[derive(Debug)]
pub(super) struct Charge {
    owner: Arc<Partition>,
    units: usize,
}

impl Charge {
    pub(super) fn matches(&self, owner: &Arc<Partition>, units: usize) -> bool {
        self.units == units && Arc::ptr_eq(&self.owner, owner)
    }

    /// Transfer part of a successful group reservation without reopening capacity.
    pub(super) fn split(&mut self, units: usize) -> Self {
        self.units = self.units.checked_sub(units).expect("exact group charge");
        Self {
            owner: Arc::clone(&self.owner),
            units,
        }
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        // Only a successful reservation creates units. Splitting conserves
        // their sum, and no charge can be cloned or released twice.
        let prior = self.owner.used.fetch_sub(self.units, Ordering::Release);
        debug_assert!(prior >= self.units);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_partition_rejects_overflow_and_releases_splits_independently() {
        let limit = Partition::new(usize::MAX);
        let mut all = limit.try_reserve(usize::MAX).unwrap();
        assert!(all.matches(&limit, usize::MAX));
        assert!(!all.matches(&Partition::new(usize::MAX), usize::MAX));
        assert!(limit.try_reserve(1).is_none());
        let part = all.split(3);
        assert!(!all.matches(&limit, usize::MAX));
        assert!(part.matches(&limit, 3));
        assert_eq!(limit.retained_total(), usize::MAX);
        drop(part);
        assert!(limit.try_reserve(4).is_none());
        let replacement = limit.try_reserve(3).unwrap();
        drop(all);
        assert_eq!(limit.retained_total(), 3);
        drop(replacement);
        assert_eq!(limit.retained_total(), 0);
    }

    #[test]
    fn concurrent_group_reservations_never_overbook_a_partition() {
        let limit = Partition::new(8);
        let start = std::sync::Barrier::new(8);
        let held = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        limit.try_reserve(3)
                    })
                })
                .collect();
            threads
                .into_iter()
                .filter_map(|thread| {
                    thread
                        .join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(held.len(), 2);
        assert_eq!(limit.retained_total(), 6);
        let last = limit.try_reserve(2).unwrap();
        assert!(limit.try_reserve(1).is_none());
        drop((held, last));
        assert_eq!(limit.retained_total(), 0);
    }
}
