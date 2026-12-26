//! Bounded nonce retention for the app and operator request verifiers.
//!
//! Each verifier owns its own cache. A single lock covers policy, live digests
//! and deadlines. Insertion order can differ from expiry order after a reload.

use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
    num::NonZeroUsize,
    sync::Mutex,
    time::{Duration, Instant},
};

// The verifier supplies an iroha_crypto::Hash of its canonical replay identity.
type Key = [u8; 32];

/// Outcome of recording a verified request nonce.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NonceCheck {
    /// The nonce is now retained.
    Fresh,
    /// The nonce is already live.
    Replayed,
    /// The cache cannot safely retain or admit another nonce.
    CacheFull,
}

#[derive(Debug)]
struct Entry {
    inserted_at: Instant,
    // A widened deadline beyond the monotonic clock stays live indefinitely.
    expires_at: Option<Instant>,
}

#[derive(Debug)]
struct Inner {
    ttl: Duration,
    capacity: NonZeroUsize,
    entries: HashMap<Key, Entry>,
    expirations: BinaryHeap<Reverse<(Instant, Key)>>,
    // The newest insertion for which we have already discarded evidence.
    latest_discarded: Option<Instant>,
}

impl Inner {
    fn prune_expired(&mut self, now: Instant) {
        while let Some(Reverse((deadline, key))) = self.expirations.peek().copied() {
            if deadline > now {
                break;
            }
            self.expirations.pop();
            if let Some(entry) = self.entries.remove(&key) {
                self.latest_discarded = self.latest_discarded.max(Some(entry.inserted_at));
            }
        }
    }

    fn extend_live_expirations(&mut self, ttl: Duration) {
        // Rebuild the heap so each finite entry has exactly one deadline.
        self.expirations.clear();
        for (&key, entry) in &mut self.entries {
            let Some(current) = entry.expires_at else {
                continue;
            };
            entry.expires_at = entry
                .inserted_at
                .checked_add(ttl)
                .map(|end| current.max(end));
            if let Some(deadline) = entry.expires_at {
                self.expirations.push(Reverse((deadline, key)));
            }
        }
    }
}

/// A bounded cache that never evicts live evidence to free a slot.
#[derive(Debug)]
pub(crate) struct ReplayCache {
    inner: Mutex<Inner>,
}

impl ReplayCache {
    /// Create an empty cache with the validated retention policy.
    pub(crate) fn new(ttl: Duration, capacity: NonZeroUsize) -> Self {
        debug_assert!(!ttl.is_zero());
        Self {
            inner: Mutex::new(Inner {
                ttl,
                capacity,
                entries: HashMap::new(),
                expirations: BinaryHeap::new(),
                latest_discarded: None,
            }),
        }
    }

    /// Update future admissions and extend, but never shorten, existing deadlines.
    pub(crate) fn configure(&self, ttl: Duration, capacity: NonZeroUsize) {
        self.configure_at(ttl, capacity, Instant::now);
    }

    fn configure_at(&self, ttl: Duration, capacity: NonZeroUsize, clock: impl FnOnce() -> Instant) {
        debug_assert!(!ttl.is_zero());
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.prune_expired(clock());
        if ttl > inner.ttl {
            inner.extend_live_expirations(ttl);
        }
        inner.ttl = ttl;
        inner.capacity = capacity;
    }

    /// Inspect a finite entry lifetime without advancing the shared cache's clock.
    #[cfg(test)]
    pub(crate) fn retained_for(&self, key: Key) -> Option<Duration> {
        let inner = self.inner.lock().expect("replay cache test lock");
        let entry = inner.entries.get(&key)?;
        entry.expires_at?.checked_duration_since(entry.inserted_at)
    }

    /// Honor the verifier's policy snapshot even if a reload shortened the TTL.
    pub(crate) fn check_and_insert(&self, key: Key, minimum_ttl: Duration) -> NonceCheck {
        self.check_and_insert_at(key, minimum_ttl, Instant::now)
    }

    /// Sample the monotonic clock once while admission is serialized.
    pub(crate) fn check_and_insert_at(
        &self,
        key: Key,
        minimum_ttl: Duration,
        clock: impl FnOnce() -> Instant,
    ) -> NonceCheck {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Time waiting for this lock must not reduce the retention interval.
        let now = clock();
        inner.prune_expired(now);
        if inner.entries.contains_key(&key) {
            return NonceCheck::Replayed;
        }
        let retention = inner.ttl.max(minimum_ttl);
        // After widening, unknown nonces must wait until the newest discarded
        // evidence is outside the widened window. A long-idle cache needs no wait.
        if inner
            .latest_discarded
            .is_some_and(|at| now.saturating_duration_since(at) < retention)
            || inner.entries.len() >= inner.capacity.get()
        {
            return NonceCheck::CacheFull;
        }
        let Some(deadline) = now.checked_add(retention) else {
            return NonceCheck::CacheFull;
        };
        if inner.entries.try_reserve(1).is_err() || inner.expirations.try_reserve(1).is_err() {
            return NonceCheck::CacheFull;
        }
        inner.entries.insert(
            key,
            Entry {
                inserted_at: now,
                expires_at: Some(deadline),
            },
        );
        inner.expirations.push(Reverse((deadline, key)));
        NonceCheck::Fresh
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use NonceCheck::{CacheFull, Fresh, Replayed};

    const TWO: NonZeroUsize = NonZeroUsize::new(2).unwrap();
    const LONG: Duration = Duration::from_secs(300);
    const SHORT: Duration = Duration::from_secs(121);

    #[test]
    fn shorter_later_deadline_releases_capacity_before_the_first() {
        let cache = ReplayCache::new(LONG, TWO);
        let start = Instant::now();
        let later = start + Duration::from_secs(1);
        assert_eq!(cache.check_and_insert_at([1; 32], LONG, || start), Fresh);
        cache.configure_at(SHORT, TWO, || later);
        assert_eq!(cache.check_and_insert_at([2; 32], SHORT, || later), Fresh);
        assert_eq!(
            cache.check_and_insert_at([3; 32], SHORT, || later),
            CacheFull
        );
        let end = later + SHORT;
        assert_eq!(cache.check_and_insert_at([3; 32], SHORT, || end), Fresh);
        assert_eq!(cache.check_and_insert_at([1; 32], SHORT, || end), Replayed);
    }

    #[test]
    fn widening_preserves_live_entries_and_rebuilds_deadlines() {
        let cache = ReplayCache::new(SHORT, TWO);
        let start = Instant::now();
        assert_eq!(cache.check_and_insert_at([1; 32], SHORT, || start), Fresh);
        assert_eq!(cache.retained_for([1; 32]), Some(SHORT));
        cache.configure_at(LONG, TWO, || start + Duration::from_secs(1));
        assert_eq!(cache.retained_for([1; 32]), Some(LONG));
        assert_eq!(
            cache.check_and_insert_at([1; 32], LONG, || start + SHORT),
            Replayed
        );
        assert_eq!(
            cache.check_and_insert_at([1; 32], LONG, || start + LONG),
            Fresh
        );
    }

    #[test]
    fn widening_after_pruning_waits_only_for_the_uncovered_interval() {
        let cache = ReplayCache::new(SHORT, TWO);
        let start = Instant::now();
        assert_eq!(cache.check_and_insert_at([1; 32], SHORT, || start), Fresh);
        let reload = start + SHORT + Duration::from_secs(10);
        cache.configure_at(LONG, TWO, || reload);
        assert_eq!(
            cache.check_and_insert_at([2; 32], LONG, || reload),
            CacheFull
        );
        assert_eq!(
            cache.check_and_insert_at([2; 32], LONG, || start + LONG),
            Fresh
        );
    }

    #[test]
    fn in_flight_verifier_retains_its_original_window() {
        let cache = ReplayCache::new(LONG, TWO);
        let start = Instant::now();
        cache.configure_at(SHORT, TWO, || start);
        assert_eq!(cache.check_and_insert_at([1; 32], LONG, || start), Fresh);
        assert_eq!(
            cache.check_and_insert_at([1; 32], SHORT, || start + SHORT),
            Replayed
        );
        assert_eq!(
            cache.check_and_insert_at([1; 32], SHORT, || start + LONG),
            Fresh
        );
    }

    #[test]
    fn shrinking_capacity_does_not_evict_live_entries() {
        let cache = ReplayCache::new(LONG, TWO);
        assert_eq!(cache.check_and_insert([1; 32], LONG), Fresh);
        assert_eq!(cache.check_and_insert([2; 32], LONG), Fresh);
        cache.configure(LONG, NonZeroUsize::MIN);
        assert_eq!(cache.check_and_insert([1; 32], LONG), Replayed);
        assert_eq!(cache.check_and_insert([2; 32], LONG), Replayed);
        assert_eq!(cache.check_and_insert([3; 32], LONG), CacheFull);
    }

    #[test]
    fn concurrent_verifiers_admit_the_same_nonce_only_once() {
        let cache = ReplayCache::new(SHORT, TWO);
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let verify = || {
                barrier.wait();
                cache.check_and_insert([1; 32], SHORT)
            };
            let other = scope.spawn(verify);
            let results = (verify(), other.join().expect("verifier"));
            assert!(matches!(results, (Fresh, Replayed) | (Replayed, Fresh)));
        });
    }

    #[test]
    fn unrepresentable_lifetime_preserves_evidence_and_refuses_insertions() {
        let cache = ReplayCache::new(SHORT, TWO);
        let start = Instant::now();
        assert_eq!(cache.check_and_insert_at([1; 32], SHORT, || start), Fresh);
        cache.configure_at(Duration::MAX, TWO, || start);
        assert_eq!(
            cache.check_and_insert_at([1; 32], SHORT, || start + LONG),
            Replayed
        );
        assert_eq!(
            cache.check_and_insert_at([2; 32], SHORT, || start + LONG),
            CacheFull
        );
    }
}
