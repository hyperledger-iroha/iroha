//! Fail-closed in-memory replay protection shared by Torii authentication paths.
use iroha_crypto::Hash;
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap, hash_map::Entry},
    fmt,
    num::NonZeroUsize,
    sync::Mutex,
    time::{Duration, Instant},
};
#[cfg(test)]
const REPLAY_KEY_DIGEST_DOMAIN_V1: &[u8] = b"iroha:torii:replay-cache:v1\0";
/// Reason a nonce could not be admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InsertError {
    /// The nonce is already live in the cache.
    Replay,
    /// All configured slots contain live nonces, or slot storage is unavailable.
    Capacity,
    /// The configured lifetime cannot be represented by the monotonic clock.
    LifetimeOverflow,
}
/// Smallest number of live nonces one owner may always hold when the cache has room.
const MIN_OWNER_CAPACITY: usize = 256;
/// Owners that must cooperate before their nonces can fill a cache.
const OWNER_SHARE_DIVISOR: usize = 8;
/// The identity whose share of a cache a nonce uses.
///
/// A cache never evicts live evidence, so whoever fills it refuses everybody else. Each owner is
/// therefore limited to one eighth of the capacity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ReplayOwner {
    /// Every identity that the ledger does not know. Such keys are free, so they share one limit.
    Unregistered,
    /// One registered account, named by a digest of its canonical ID.
    Registered(Hash),
}
impl ReplayOwner {
    /// Name the owner of an authenticated request by `account`.
    pub(crate) fn of(
        account: &iroha_data_model::account::AccountId,
        registered: bool,
    ) -> Result<Self, norito::core::Error> {
        if !registered {
            return Ok(Self::Unregistered);
        }
        let mut result = Ok(());
        let digest = Hash::new_from_writer(|mut writer| {
            std::io::Write::write_all(&mut writer, b"iroha:torii:replay-owner:v1\0")?;
            result = norito::core::write_canonical_to_writer(account, &mut writer);
            Ok(())
        })?;
        result.map(|()| Self::Registered(digest))
    }
}
struct Inner {
    ttl: Duration,
    capacity: NonZeroUsize,
    entries: HashMap<Hash, ReplayEntry>,
    /// Live entries of each owner that has any.
    owners: HashMap<ReplayOwner, usize>,
    expirations: BinaryHeap<Reverse<(Instant, Hash)>>,
    has_discarded_evidence: bool,
    admission_gate: AdmissionGate,
}
#[derive(Clone, Copy, Debug)]
struct ReplayEntry {
    inserted_at: Instant,
    expires_at: Option<Instant>,
    owner: Option<ReplayOwner>,
}
#[derive(Clone, Copy, Debug)]
enum AdmissionGate {
    Open,
    QuarantinedUntil(Instant),
    Closed,
}
impl Inner {
    fn prune_expired(&mut self, now: Instant) {
        while let Some(Reverse((expires_at, _))) = self.expirations.peek() {
            if *expires_at > now {
                break;
            }
            let Some(Reverse((expires_at, key))) = self.expirations.pop() else {
                break;
            };
            if let Entry::Occupied(entry) = self.entries.entry(key)
                && entry.get().expires_at == Some(expires_at)
            {
                let removed = entry.remove();
                self.has_discarded_evidence = true;
                if let Some(owner) = removed.owner
                    && let Entry::Occupied(mut live) = self.owners.entry(owner)
                {
                    *live.get_mut() -= 1;
                    if *live.get() == 0 {
                        live.remove();
                    }
                }
            }
        }
    }

    fn reserve_for_insert(&mut self, additional: usize) -> Result<(), InsertError> {
        self.entries
            .try_reserve(additional)
            .map_err(|_| InsertError::Capacity)?;
        self.owners
            .try_reserve(additional)
            .map_err(|_| InsertError::Capacity)?;
        self.expirations
            .try_reserve(additional)
            .map_err(|_| InsertError::Capacity)
    }

    fn owner_has_room(&self, owner: Option<ReplayOwner>) -> bool {
        let share = (self.capacity.get() / OWNER_SHARE_DIVISOR).max(MIN_OWNER_CAPACITY);
        owner.is_none_or(|owner| self.owners.get(&owner).is_none_or(|live| *live < share))
    }

    fn extend_live_expirations(&mut self, ttl: Duration) {
        if ttl <= self.ttl {
            return;
        }
        // There is one queued deadline per finite entry and widening can
        // only reduce that count. Reuse its storage and heapify once.
        let mut deadlines = std::mem::take(&mut self.expirations).into_vec();
        deadlines.clear();
        for (&key, entry) in &mut self.entries {
            let Some(current) = entry.expires_at else {
                continue;
            };
            // If the monotonic clock cannot represent the widened deadline,
            // retain the evidence indefinitely rather than expiring it early.
            let Some(widened) = entry.inserted_at.checked_add(ttl) else {
                entry.expires_at = None;
                continue;
            };
            let expires_at = current.max(widened);
            entry.expires_at = Some(expires_at);
            deadlines.push(Reverse((expires_at, key)));
        }
        self.expirations = BinaryHeap::from(deadlines);
    }

    fn quarantine_for_ttl_widening(&mut self, ttl: Duration, now: Instant) {
        if ttl <= self.ttl || !self.has_discarded_evidence {
            return;
        }
        // A wider window could otherwise make a nonce whose evidence was
        // already pruned admissible again. Reject all unknown nonces for the
        // newly exposed interval; live keys still take the Replay path.
        let extension = ttl.checked_sub(self.ttl).unwrap();
        let base = match self.admission_gate {
            AdmissionGate::QuarantinedUntil(until) if until > now => until,
            AdmissionGate::Closed => return,
            AdmissionGate::Open | AdmissionGate::QuarantinedUntil(_) => now,
        };
        self.admission_gate = base
            .checked_add(extension)
            .map_or(AdmissionGate::Closed, AdmissionGate::QuarantinedUntil);
    }

    fn admits_new_nonce_at(&mut self, now: Instant) -> bool {
        match self.admission_gate {
            AdmissionGate::Open => true,
            AdmissionGate::QuarantinedUntil(until) if now >= until => {
                self.admission_gate = AdmissionGate::Open;
                true
            }
            AdmissionGate::QuarantinedUntil(_) | AdmissionGate::Closed => false,
        }
    }
}
/// Bounded replay cache that never evicts an unexpired nonce.
pub struct ReplayCache {
    inner: Mutex<Inner>,
}
impl fmt::Debug for ReplayCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Formatting an enclosing auth service must not dump replay digests,
        // reveal request timings, or contend with admission for the lock.
        f.debug_struct("ReplayCache").finish_non_exhaustive()
    }
}
impl ReplayCache {
    /// Create a cache with a fixed nonce lifetime and capacity.
    pub(crate) fn new(ttl: Duration, capacity: NonZeroUsize) -> Self {
        debug_assert!(!ttl.is_zero());
        Self {
            inner: Mutex::new(Inner {
                ttl,
                capacity,
                entries: HashMap::new(),
                owners: HashMap::new(),
                expirations: BinaryHeap::new(),
                has_discarded_evidence: false,
                admission_gate: AdmissionGate::Open,
            }),
        }
    }
    /// Reconfigure future inserts without discarding live replay evidence.
    ///
    /// Widening after any evidence was pruned temporarily fails closed for the
    /// TTL delta so that discarded history cannot become admissible again.
    pub(crate) fn configure(&self, ttl: Duration, capacity: NonZeroUsize) {
        self.configure_at(ttl, capacity, Instant::now);
    }

    fn configure_at(&self, ttl: Duration, capacity: NonZeroUsize, clock: impl FnOnce() -> Instant) {
        debug_assert!(!ttl.is_zero());
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = clock();
        inner.prune_expired(now);
        inner.extend_live_expirations(ttl);
        inner.quarantine_for_ttl_widening(ttl, now);
        inner.ttl = ttl;
        inner.capacity = capacity;
    }
    /// Admit a new nonce, rejecting replay and saturated live state.
    #[cfg(test)]
    pub(crate) fn check_and_insert(&self, key: &str) -> Result<(), InsertError> {
        self.check_and_insert_at(key, Instant::now())
    }
    /// Admit a caller-domain-separated fixed-size replay digest against the whole capacity.
    ///
    /// Protocol paths that can stream their structured replay identity should
    /// use this seam instead of first formatting an attacker-sized `String`. Only callers that
    /// already restricted their identities, such as operator keys, may omit the owner.
    pub(crate) fn check_and_insert_digest(&self, key: Hash) -> Result<(), InsertError> {
        self.insert(key, None, Instant::now, |ttl| ttl)
    }

    /// Admit a fixed-size replay digest of `owner` while retaining it for at least the
    /// freshness-policy lifetime captured by the caller.
    ///
    /// A verifier snapshots freshness policy before doing signature work. If
    /// configuration shrinks concurrently, the mutable cache TTL must not
    /// shorten evidence for that already-admitted timestamp window.
    pub(crate) fn check_and_insert_with_minimum_ttl(
        &self,
        key: Hash,
        owner: ReplayOwner,
        minimum_ttl: Duration,
    ) -> Result<(), InsertError> {
        self.insert(key, Some(owner), Instant::now, |ttl| ttl.max(minimum_ttl))
    }

    /// Admit a fixed-size replay digest of `owner` whose request expires by itself.
    ///
    /// `lifetime` must cover the time until every node refuses the request as expired. The
    /// evidence is useless afterwards and leaves its slot, at the latest after the cache TTL.
    pub(crate) fn check_and_insert_for(
        &self,
        key: Hash,
        owner: ReplayOwner,
        lifetime: Duration,
    ) -> Result<(), InsertError> {
        self.insert(key, Some(owner), Instant::now, |ttl| ttl.min(lifetime))
    }
    /// The owner whose share holds the live evidence for `key`.
    #[cfg(test)]
    pub(crate) fn owner_of(&self, key: Hash) -> Option<ReplayOwner> {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.entries.get(&key).and_then(|entry| entry.owner)
    }
    #[cfg(test)]
    fn check_and_insert_at(&self, key: &str, now: Instant) -> Result<(), InsertError> {
        // Callers may include an attacker-sized authority representation in
        // this key. Retain only a domain-separated fixed-size digest; keeping
        // the original String in both indices would turn the count cap into a
        // large variable-byte cache.
        let key = Hash::new_from_chunks(&[REPLAY_KEY_DIGEST_DOMAIN_V1, key.as_bytes()]);
        self.check_and_insert_digest_at(key, now)
    }
    #[cfg(test)]
    fn check_and_insert_digest_at(&self, key: Hash, now: Instant) -> Result<(), InsertError> {
        self.insert(key, None, || now, |ttl| ttl)
    }

    fn insert(
        &self,
        key: Hash,
        owner: Option<ReplayOwner>,
        clock: impl FnOnce() -> Instant,
        retention: impl FnOnce(Duration) -> Duration,
    ) -> Result<(), InsertError> {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Time spent waiting behind a prune or reconfiguration must not
        // consume any of the verifier's requested retention interval.
        let now = clock();
        inner.prune_expired(now);
        if inner.entries.contains_key(&key) {
            return Err(InsertError::Replay);
        }
        if !inner.admits_new_nonce_at(now) {
            return Err(InsertError::Capacity);
        }
        if inner.entries.len() >= inner.capacity.get() || !inner.owner_has_room(owner) {
            return Err(InsertError::Capacity);
        }
        let expires_at = now
            .checked_add(retention(inner.ttl))
            .ok_or(InsertError::LifetimeOverflow)?;
        inner.reserve_for_insert(1)?;
        inner.entries.insert(
            key,
            ReplayEntry {
                inserted_at: now,
                expires_at: Some(expires_at),
                owner,
            },
        );
        if let Some(owner) = owner {
            *inner.owners.entry(owner).or_default() += 1;
        }
        inner.expirations.push(Reverse((expires_at, key)));
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn admission_and_configuration_sample_time_under_the_lock_and_redact_debug() {
        let capacity = NonZeroUsize::MIN;
        let ttl = Duration::from_secs(10);
        let cache = ReplayCache::new(ttl, capacity);
        let start = Instant::now();
        let clock = || {
            assert!(matches!(
                cache.inner.try_lock(),
                Err(std::sync::TryLockError::WouldBlock)
            ));
            start
        };
        cache.configure_at(ttl, capacity, clock);
        let key = Hash::new(b"private-replay-identity");
        cache
            .insert(key, None, clock, |current| current.max(ttl))
            .unwrap();
        assert_eq!(format!("{cache:?}"), "ReplayCache { .. }");
        assert_eq!(
            cache.check_and_insert_digest_at(key, start),
            Err(InsertError::Replay)
        );
    }

    #[test]
    fn widened_heap_reuses_storage_and_keeps_longer_verifier_deadlines() {
        let capacity = NonZeroUsize::new(3).unwrap();
        let cache = ReplayCache::new(Duration::from_secs(10), capacity);
        let start = Instant::now();
        let first = Hash::new(b"first");
        let second = Hash::new(b"second");
        let third = Hash::new(b"third");
        cache
            .insert(first, None, || start, |_| Duration::from_secs(60))
            .unwrap();
        cache
            .check_and_insert_digest_at(second, start + Duration::from_secs(1))
            .unwrap();
        cache
            .check_and_insert_digest_at(third, start + Duration::from_secs(2))
            .unwrap();
        let storage = cache.inner.lock().unwrap().expirations.as_slice().as_ptr();
        cache.configure_at(Duration::from_secs(20), capacity, || {
            start + Duration::from_secs(3)
        });
        let mut inner = cache.inner.lock().unwrap();
        assert_eq!(inner.expirations.as_slice().as_ptr(), storage);
        assert_eq!(inner.expirations.len(), 3);
        inner.prune_expired(start + Duration::from_secs(21));
        assert!(!inner.entries.contains_key(&second));
        assert!(inner.entries.contains_key(&third));
        inner.prune_expired(start + Duration::from_secs(22));
        assert_eq!(inner.entries.len(), 1);
        assert!(inner.entries.contains_key(&first));
        inner.prune_expired(start + Duration::from_secs(60));
        assert!(inner.entries.is_empty());
        assert!(inner.expirations.is_empty());
    }

    #[test]
    fn full_cache_preserves_every_live_nonce() {
        let cache = ReplayCache::new(
            Duration::from_secs(300),
            NonZeroUsize::new(2).expect("non-zero"),
        );
        cache.check_and_insert("protected-a").expect("first nonce");
        cache.check_and_insert("protected-b").expect("second nonce");
        assert_eq!(
            cache.check_and_insert("overflow"),
            Err(InsertError::Capacity)
        );
        assert_eq!(
            cache.check_and_insert("protected-a"),
            Err(InsertError::Replay)
        );
        assert_eq!(
            cache.check_and_insert("protected-b"),
            Err(InsertError::Replay)
        );
    }
    #[test]
    fn expired_nonce_releases_capacity_without_sleeping() {
        let cache = ReplayCache::new(
            Duration::from_secs(1),
            NonZeroUsize::new(1).expect("non-zero"),
        );
        let start = Instant::now();
        cache
            .check_and_insert_at("expired", start)
            .expect("first nonce");
        cache
            .check_and_insert_at("replacement", start + Duration::from_secs(1))
            .expect("expired nonce must release its slot");
        assert_eq!(
            cache.check_and_insert_at("expired", start + Duration::from_secs(1)),
            Err(InsertError::Capacity)
        );
    }
    #[test]
    fn shrinking_capacity_never_evicts_live_evidence() {
        let cache = ReplayCache::new(
            Duration::from_secs(300),
            NonZeroUsize::new(2).expect("non-zero"),
        );
        cache.check_and_insert("protected-a").expect("first nonce");
        cache.check_and_insert("protected-b").expect("second nonce");
        cache.configure(
            Duration::from_secs(300),
            NonZeroUsize::new(1).expect("non-zero"),
        );
        assert_eq!(
            cache.check_and_insert("protected-a"),
            Err(InsertError::Replay)
        );
        assert_eq!(
            cache.check_and_insert("protected-b"),
            Err(InsertError::Replay)
        );
        assert_eq!(cache.check_and_insert("new"), Err(InsertError::Capacity));
    }

    #[test]
    fn reservation_failure_does_not_publish_partial_replay_evidence() {
        let cache = ReplayCache::new(
            Duration::from_secs(300),
            NonZeroUsize::new(1).expect("non-zero"),
        );
        {
            let mut inner = cache
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            assert_eq!(
                inner.reserve_for_insert(usize::MAX),
                Err(InsertError::Capacity)
            );
            assert!(inner.entries.is_empty());
            assert!(inner.expirations.is_empty());
        }
        cache
            .check_and_insert("admitted-after-reservation-failure")
            .expect("a failed reservation must not poison cache state");
    }

    #[test]
    fn widening_ttl_extends_live_evidence_to_the_widened_deadline() {
        let cache = ReplayCache::new(
            Duration::from_secs(10),
            NonZeroUsize::new(1).expect("non-zero"),
        );
        let start = Instant::now();
        cache
            .check_and_insert_at("protected", start)
            .expect("first nonce");

        cache.configure_at(
            Duration::from_secs(30),
            NonZeroUsize::new(1).expect("non-zero"),
            || start + Duration::from_secs(5),
        );

        assert_eq!(
            cache.check_and_insert_at("protected", start + Duration::from_secs(10)),
            Err(InsertError::Replay),
            "the old deadline must not discard evidence after widening"
        );
        assert_eq!(
            cache.check_and_insert_at("protected", start + Duration::from_secs(29)),
            Err(InsertError::Replay),
            "evidence must remain live until the widened deadline"
        );
        cache
            .check_and_insert_at("protected", start + Duration::from_secs(31))
            .expect("the nonce may be admitted again after the widened deadline");
    }

    #[test]
    fn widening_ttl_quarantines_unknown_nonces_until_pruned_history_is_stale() {
        let cache = ReplayCache::new(
            Duration::from_secs(10),
            NonZeroUsize::new(1).expect("non-zero"),
        );
        let start = Instant::now();
        cache
            .check_and_insert_at("already-pruned", start)
            .expect("first nonce");
        {
            let mut inner = cache
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.prune_expired(start + Duration::from_secs(11));
            assert!(inner.entries.is_empty());
        }

        cache.configure_at(
            Duration::from_secs(30),
            NonZeroUsize::new(1).expect("non-zero"),
            || start + Duration::from_secs(11),
        );

        assert_eq!(
            cache.check_and_insert_at("already-pruned", start + Duration::from_secs(12)),
            Err(InsertError::Capacity),
            "widening must fail closed while pruned history could become fresh again"
        );
        assert_eq!(
            cache.check_and_insert_at("new", start + Duration::from_secs(30)),
            Err(InsertError::Capacity),
            "the widening quarantine applies to every unknown nonce"
        );
        cache
            .check_and_insert_at("new", start + Duration::from_secs(32))
            .expect("admission resumes after the TTL-delta quarantine");
    }

    #[test]
    fn shrinking_ttl_does_not_shorten_live_evidence() {
        let cache = ReplayCache::new(
            Duration::from_secs(30),
            NonZeroUsize::new(1).expect("non-zero"),
        );
        let start = Instant::now();
        cache
            .check_and_insert_at("protected", start)
            .expect("first nonce");

        cache.configure_at(
            Duration::from_secs(10),
            NonZeroUsize::new(1).expect("non-zero"),
            || start + Duration::from_secs(5),
        );

        assert_eq!(
            cache.check_and_insert_at("protected", start + Duration::from_secs(29)),
            Err(InsertError::Replay),
            "shrinking the TTL must not shorten existing evidence"
        );
    }

    #[test]
    fn in_flight_snapshot_ttl_survives_concurrent_shrink() {
        let cache = ReplayCache::new(
            Duration::from_secs(30),
            NonZeroUsize::new(1).expect("non-zero"),
        );
        let start = Instant::now();
        let verifier_snapshot_ttl = Duration::from_secs(30);

        cache.configure_at(
            Duration::from_secs(10),
            NonZeroUsize::new(1).expect("non-zero"),
            || start,
        );
        let key = Hash::new(b"in-flight-before-shrink");
        cache
            .insert(
                key,
                None,
                || start + Duration::from_secs(1),
                |current| current.max(verifier_snapshot_ttl),
            )
            .expect("in-flight verifier retains its snapshotted lifetime");

        assert_eq!(
            cache.check_and_insert_digest_at(key, start + Duration::from_secs(30)),
            Err(InsertError::Replay),
            "the new shorter cache TTL must not truncate in-flight evidence"
        );
        cache
            .check_and_insert_digest_at(key, start + Duration::from_secs(32))
            .expect("evidence expires after the snapshotted lifetime");
    }

    #[test]
    fn retained_replay_keys_are_fixed_size_digests() {
        let cache = ReplayCache::new(
            Duration::from_secs(300),
            NonZeroUsize::new(1).expect("non-zero"),
        );
        cache
            .check_and_insert(&("x".repeat(1024 * 1024)))
            .expect("large transient key should hash into one cache slot");
        let inner = cache
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let retained_key = inner.entries.keys().next().expect("one retained digest");
        assert_eq!(std::mem::size_of_val(retained_key), Hash::LENGTH);
        let Reverse((_expires_at, queued_key)) = inner
            .expirations
            .peek()
            .expect("one retained expiration digest");
        assert_eq!(std::mem::size_of_val(queued_key), Hash::LENGTH);
    }
    #[test]
    fn structured_digest_admission_preserves_one_shot_semantics() {
        let cache = ReplayCache::new(
            Duration::from_secs(300),
            NonZeroUsize::new(2).expect("non-zero"),
        );
        let first = Hash::new(b"structured-a");
        let second = Hash::new(b"structured-b");
        cache
            .check_and_insert_digest(first)
            .expect("first structured digest");
        assert_eq!(
            cache.check_and_insert_digest(first),
            Err(InsertError::Replay)
        );
        cache
            .check_and_insert_digest(second)
            .expect("a distinct structured digest uses the second slot");
    }

    #[test]
    fn one_owner_cannot_refuse_the_others() {
        let capacity = NonZeroUsize::new(4 * MIN_OWNER_CAPACITY).expect("non-zero");
        let ttl = Duration::from_secs(300);
        let cache = ReplayCache::new(ttl, capacity);
        let start = Instant::now();
        let insert = |owner, seed: usize, now| {
            let key = Hash::new(seed.to_le_bytes());
            cache.insert(key, Some(owner), || now, |ttl| ttl)
        };
        for seed in 0..MIN_OWNER_CAPACITY {
            insert(ReplayOwner::Unregistered, seed, start).expect("within the shared limit");
        }
        assert_eq!(
            insert(ReplayOwner::Unregistered, MIN_OWNER_CAPACITY, start),
            Err(InsertError::Capacity)
        );
        assert_eq!(
            insert(ReplayOwner::Unregistered, 0, start),
            Err(InsertError::Replay),
            "a full owner still learns about its replays"
        );
        let account = ReplayOwner::Registered(Hash::new(b"account"));
        insert(account, MIN_OWNER_CAPACITY, start).expect("another owner has its own limit");
        insert(
            ReplayOwner::Unregistered,
            MIN_OWNER_CAPACITY + 1,
            start + ttl,
        )
        .expect("expired evidence returns the owner's room");
        let inner = cache.inner.lock().unwrap();
        assert_eq!(
            inner.owners.len(),
            1,
            "an owner without evidence is forgotten"
        );
        assert_eq!(inner.owners.values().sum::<usize>(), inner.entries.len());
    }

    #[test]
    fn owner_share_grows_with_the_cache_and_never_exceeds_it() {
        let room = |capacity: usize, live: usize| {
            let cache = ReplayCache::new(
                Duration::from_secs(300),
                NonZeroUsize::new(capacity).expect("non-zero"),
            );
            let mut inner = cache.inner.lock().unwrap();
            inner.owners.insert(ReplayOwner::Unregistered, live);
            inner.owner_has_room(Some(ReplayOwner::Unregistered))
        };
        assert!(room(65_536, 8_191));
        assert!(!room(65_536, 8_192));
        assert!(
            room(16, MIN_OWNER_CAPACITY - 1),
            "a small cache is not divided"
        );
        let cache = ReplayCache::new(Duration::from_secs(300), NonZeroUsize::MIN);
        cache
            .check_and_insert_for(Hash::new(b"a"), ReplayOwner::Unregistered, Duration::MAX)
            .expect("the lifetime is limited by the cache TTL");
        assert_eq!(
            cache.check_and_insert_for(Hash::new(b"b"), ReplayOwner::Unregistered, Duration::MAX),
            Err(InsertError::Capacity),
            "the total capacity still binds"
        );
    }

    #[test]
    fn evidence_leaves_with_the_request_it_protects() {
        let cache = ReplayCache::new(Duration::from_secs(300), NonZeroUsize::MIN);
        let key = Hash::new(b"short-lived");
        cache
            .check_and_insert_for(key, ReplayOwner::Unregistered, Duration::from_secs(70))
            .expect("first use");
        let mut inner = cache.inner.lock().unwrap();
        let entry = inner.entries[&key];
        assert_eq!(
            entry.expires_at,
            Some(entry.inserted_at + Duration::from_secs(70))
        );
        inner.prune_expired(entry.inserted_at + Duration::from_secs(69));
        assert_eq!(inner.entries.len(), 1);
        inner.prune_expired(entry.inserted_at + Duration::from_secs(70));
        assert!(inner.entries.is_empty() && inner.owners.is_empty());
    }

    #[test]
    fn a_nonce_stays_consumed_when_its_owner_changes() {
        let cache = ReplayCache::new(
            Duration::from_secs(300),
            NonZeroUsize::new(8).expect("non-zero"),
        );
        let registered = ReplayOwner::Registered(Hash::new(b"account"));
        for (label, first, second) in [
            (
                "registered-between-uses",
                ReplayOwner::Unregistered,
                registered,
            ),
            (
                "removed-between-uses",
                registered,
                ReplayOwner::Unregistered,
            ),
        ] {
            let key = Hash::new(label.as_bytes());
            cache
                .check_and_insert_with_minimum_ttl(key, first, Duration::ZERO)
                .expect("first use of the nonce");
            assert_eq!(cache.owner_of(key), Some(first));
            assert_eq!(
                cache.check_and_insert_with_minimum_ttl(key, second, Duration::ZERO),
                Err(InsertError::Replay)
            );
        }
    }

    #[test]
    fn owners_are_named_by_registration_and_account() {
        use iroha_test_samples::{ALICE_ID, BOB_ID};
        let alice = ReplayOwner::of(&ALICE_ID, true).expect("canonical account");
        assert_eq!(
            alice,
            ReplayOwner::of(&ALICE_ID, true).expect("canonical account")
        );
        assert_ne!(
            alice,
            ReplayOwner::of(&BOB_ID, true).expect("canonical account")
        );
        assert_eq!(
            ReplayOwner::of(&ALICE_ID, false).expect("no encoding"),
            ReplayOwner::of(&BOB_ID, false).expect("no encoding"),
        );
    }
}
