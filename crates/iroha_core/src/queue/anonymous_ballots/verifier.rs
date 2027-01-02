//! Node-local proof scheduling. An admission caller may hold a lane lifecycle fence or
//! a State view. Never park it waiting for work, or retain its view across a retry.
//! Backpressure is retryable. Neither a retry preference nor an active verifier owns a
//! nullifier, and block execution never consults this cache.

use std::{
    cmp::Reverse,
    collections::{BTreeSet, VecDeque},
    sync::Arc,
};

use iroha_config::parameters::actual::QueueAnonymousBallots;
use iroha_data_model::governance::anonymous_ballot::{
    AnonymousBallotAuthorizationV1, CanonicalAnonymousBallotEnvelopeV1, Digest512,
};
use iroha_parliament_ballot::{
    application::Error as ApplicationError,
    ballot::{AdmittedBallotV1, BallotProofErrorV1, BlockInvalidReasonV1, VerifiedBallotV1},
    context::ScopedBallotContextV1,
};
use parking_lot::Mutex;

use super::{Queue, VerificationRateV1};

type Verdict = Result<Arc<VerifiedBallotV1>, BallotProofErrorV1>;

// More work first, then lower payload and canonical envelope digests.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Priority(u32, Reverse<Digest512>, Reverse<Digest512>);

struct Cached {
    digest: Digest512,
    context: Arc<ScopedBallotContextV1>,
    result: Verdict,
    // Successful verification already owns the exact frame.
    refused_frame: Option<CanonicalAnonymousBallotEnvelopeV1>,
    charge: u64,
}

impl Cached {
    fn lookup(&self, ballot: &AdmittedBallotV1) -> Option<Verdict> {
        if self.digest != *ballot.envelope_digest() {
            return None;
        }
        let frame = match &self.result {
            Ok(verified) => verified.canonical(),
            Err(_) => self.refused_frame.as_ref()?,
        };
        // Digests only narrow the search. Compare all bytes and the full authenticated
        // context, including the sealed list, body instance, policy and proof profile.
        (frame.as_bytes() == ballot.canonical().as_bytes() && self.context == *ballot.context())
            .then(|| self.result.clone())
    }
}

/// The work stamp is checked afresh each time. A new nonce cannot turn
/// identical proof bytes and statement inputs into fresh proof work.
struct ApplicationRefusal {
    payload: Digest512,
    authorization: AnonymousBallotAuthorizationV1,
    roster: Vec<[u8; 128]>,
    charge: u64,
}

trait CachedOutcome: Sized {
    fn charge(&self) -> u64;
    fn select(pools: &mut Pools) -> &mut Pool<Self>;
}

impl CachedOutcome for Cached {
    fn charge(&self) -> u64 {
        self.charge
    }
    fn select(pools: &mut Pools) -> &mut Pool<Self> {
        &mut pools.parliament
    }
}

impl CachedOutcome for ApplicationRefusal {
    fn charge(&self) -> u64 {
        self.charge
    }
    fn select(pools: &mut Pools) -> &mut Pool<Self> {
        &mut pools.applications
    }
}

struct Pool<T> {
    active: BTreeSet<Digest512>,
    rate: Option<VerificationRateV1>,
    retry: Option<(Priority, u64)>,
    recent: VecDeque<T>,
    charged: u64,
}

impl<T> Default for Pool<T> {
    fn default() -> Self {
        Self {
            active: BTreeSet::new(),
            rate: None,
            retry: None,
            recent: VecDeque::new(),
            charged: 0,
        }
    }
}

impl<T: CachedOutcome> Pool<T> {
    #[cfg(test)]
    fn reserve(&mut self, bounds: &QueueAnonymousBallots, priority: Priority, now: u64) -> bool {
        self.reserve_if(bounds, priority, now, true)
    }

    /// At saturation remember only the strongest retry. It has first refusal at the
    /// next free opportunity for at most one second. Even if that caller disappears,
    /// only one weaker offer can be deferred. Duplicates cannot extend the preference.
    fn reserve_if(
        &mut self,
        bounds: &QueueAnonymousBallots,
        priority: Priority,
        now: u64,
        aggregate_ready: bool,
    ) -> bool {
        let Priority(_, _, Reverse(digest)) = priority;
        if self.active.contains(&digest) {
            return false;
        }
        if self
            .retry
            .is_some_and(|(_, at)| !matches!(now.checked_sub(at), Some(0..=1_000)))
        {
            self.retry = None;
        }
        let mut rate = self
            .rate
            .unwrap_or_else(|| VerificationRateV1::full(bounds.verification_burst, now));
        if !aggregate_ready
            || self.active.len() >= bounds.verifier_concurrency.get()
            || !rate.take(
                bounds.verification_rate_per_sec,
                bounds.verification_burst,
                now,
            )
        {
            if self.retry.is_none_or(|(best, _)| priority > best) {
                self.retry = Some((priority, now));
            }
            return false;
        }
        if self.retry.take().is_some_and(|(best, _)| priority < best) {
            return false;
        }
        self.rate = Some(rate);
        self.active.insert(digest);
        // Active work always displaces cache entries. One slot can own at most one
        // retained verdict or one active proof, even while all verifiers are busy.
        while self.recent.len() > bounds.verifier_concurrency.get() - self.active.len() {
            self.evict();
        }
        true
    }

    fn evict(&mut self) {
        if let Some(oldest) = self.recent.pop_front() {
            self.charged -= oldest.charge();
        }
    }

    fn remember(&mut self, bounds: &QueueAnonymousBallots, outcome: T) {
        let Some(room) = bounds
            .max_retained_bytes
            .get()
            .checked_sub(outcome.charge())
        else {
            return;
        };
        while self.charged > room || self.recent.len() >= bounds.pending_limit.get() {
            self.evict();
        }
        self.charged += outcome.charge();
        self.recent.push_back(outcome);
    }
}

/// One short critical section for the aggregate ceiling, independent class
/// buckets, retry priorities and cache membership. Never hold it over proof work.
#[derive(Default)]
struct Pools {
    parliament: Pool<Cached>,
    applications: Pool<ApplicationRefusal>,
    rate: Option<VerificationRateV1>,
}

impl Pools {
    fn reserve<T: CachedOutcome>(
        &mut self,
        (total, class): (&QueueAnonymousBallots, &QueueAnonymousBallots),
        priority: Priority,
        now: u64,
    ) -> bool {
        // Keep the original queue-wide limits even across a selection change
        // while work admitted under the previous policy is still running.
        let mut rate = self
            .rate
            .unwrap_or_else(|| VerificationRateV1::full(total.verification_burst, now));
        let aggregate_ready = self.parliament.active.len() + self.applications.active.len()
            < total.verifier_concurrency.get()
            && rate.take(
                total.verification_rate_per_sec,
                total.verification_burst,
                now,
            );
        // Even an aggregate refusal participates in the class's retry policy.
        if !T::select(self).reserve_if(class, priority, now, aggregate_ready) {
            return false;
        }
        self.rate = Some(rate);
        self.trim(total);
        true
    }

    // On a transition, reclaim excess application cache before any Parliament
    // slots. At steady state the two class ceilings already sum to the total.
    fn trim(&mut self, total: &QueueAnonymousBallots) {
        let slots = total.verifier_concurrency.get()
            - self.parliament.active.len()
            - self.applications.active.len();
        while self.parliament.recent.len() + self.applications.recent.len()
            > slots.min(total.pending_limit.get())
            || self.parliament.charged
                > total
                    .max_retained_bytes
                    .get()
                    .saturating_sub(self.applications.charged)
        {
            if self.applications.recent.is_empty() {
                self.parliament.evict();
            } else {
                self.applications.evict();
            }
        }
    }
}

/// Per-queue proof slots shared by every ingress source.
#[derive(Default)]
pub(in crate::queue) struct BallotVerifiers(Mutex<Pools>);

struct Permit<'a, T: CachedOutcome> {
    pool: &'a BallotVerifiers,
    bounds: &'a QueueAnonymousBallots,
    total: &'a QueueAnonymousBallots,
    digest: Digest512,
    completed: Option<T>,
}

impl<T: CachedOutcome> Drop for Permit<'_, T> {
    fn drop(&mut self) {
        // One transition, without an interval in which a second verification can start.
        let mut pools = self.pool.0.lock();
        let pool = T::select(&mut pools);
        pool.active.remove(&self.digest);
        if let Some(outcome) = self.completed.take() {
            pool.remember(self.bounds, outcome);
            pools.trim(self.total);
        }
    }
}

impl BallotVerifiers {
    /// Cache a deterministic refusal only. Local unavailability never becomes
    /// evidence against a ballot. Compare the full proof and authenticated
    /// roster after a digest hit, including the session and scope in the authorization.
    pub(super) fn with_application_slot(
        &self,
        (total, bounds): (&QueueAnonymousBallots, &QueueAnonymousBallots),
        now: u64,
        (payload, bits): (Digest512, u32),
        authorization: AnonymousBallotAuthorizationV1,
        roster: Vec<[u8; 128]>,
        verify: impl FnOnce() -> Result<(), ApplicationError>,
    ) -> Option<Result<(), ApplicationError>> {
        let mut pools = self.0.lock();
        if pools.applications.recent.iter().any(|entry| {
            entry.payload == payload
                && entry.authorization == authorization
                && entry.roster == roster
        }) {
            return Some(Err(ApplicationError::Invalid(
                BlockInvalidReasonV1::ProofRejected,
            )));
        }
        let priority = Priority(bits, Reverse(payload), Reverse(payload));
        if !pools.reserve::<ApplicationRefusal>((total, bounds), priority, now) {
            return None;
        }
        drop(pools);
        let mut permit = Permit {
            pool: self,
            bounds,
            total,
            digest: payload,
            completed: None,
        };
        let result = verify();
        if matches!(
            &result,
            Err(ApplicationError::Invalid(
                BlockInvalidReasonV1::ProofRejected
            ))
        ) {
            let charge = Queue::retained_byte_cost(
                authorization
                    .proof
                    .as_bytes()
                    .len()
                    .saturating_add(std::mem::size_of::<ApplicationRefusal>())
                    .saturating_add(std::mem::size_of_val(roster.as_slice())),
            );
            permit.completed = Some(ApplicationRefusal {
                payload,
                authorization,
                roster,
                charge,
            });
        }
        drop(permit);
        Some(result)
    }

    /// A missing result is backpressure, including a coalesced submission whose
    /// proof is still in flight. Never tell Torii a ballot is resident on that basis.
    pub(super) fn verify(
        &self,
        ballot: AdmittedBallotV1,
        frame: &CanonicalAnonymousBallotEnvelopeV1,
        (total, bounds): (&QueueAnonymousBallots, &QueueAnonymousBallots),
        now: u64,
    ) -> Option<Verdict> {
        if frame.as_bytes() != ballot.canonical().as_bytes() {
            return None;
        }
        let digest = *ballot.envelope_digest();
        let priority = Priority(
            ballot.work_bits(),
            Reverse(*ballot.payload_digest()),
            Reverse(digest),
        );
        let mut pool = self.0.lock();
        if let Some(hit) = pool
            .parliament
            .recent
            .iter()
            .find_map(|entry| entry.lookup(&ballot))
        {
            return Some(hit);
        }
        if !pool.reserve::<Cached>((total, bounds), priority, now) {
            return None;
        }
        drop(pool);
        let mut permit = Permit {
            pool: self,
            bounds,
            total,
            digest,
            completed: None,
        };
        let context = Arc::clone(ballot.context());
        let result = ballot.verify_proof().map(Arc::new);
        if matches!(
            &result,
            Ok(_) | Err(BallotProofErrorV1::Rejected | BallotProofErrorV1::ProofLength { .. })
        ) {
            let charge = Queue::retained_byte_cost(
                frame
                    .as_bytes()
                    .len()
                    .saturating_add(context.encoded_context().as_bytes().len()),
            );
            if charge <= bounds.max_retained_bytes.get() {
                permit.completed = Some(Cached {
                    digest,
                    context,
                    result: result.clone(),
                    refused_frame: result.is_err().then(|| frame.clone()),
                    charge,
                });
            }
        }
        drop(permit);
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        governance::parliament_anonymous::ballot_input::{
            ScopeBoardV1,
            tests::{AYE_0, AYE_1, CastingFixtureV1, envelope},
        },
        state::{StateReadOnly as _, WorldReadOnly as _},
    };
    use iroha_parliament_ballot::{ballot::precheck_admission_v1, board::BoardsAtAdmissionV1};
    use std::num::{NonZeroU32, NonZeroUsize};

    fn rank(work: u32, payload: u8, nonce: u8) -> Priority {
        Priority(
            work,
            Reverse(Digest512::new([payload; 64])),
            Reverse(Digest512::new([nonce; 64])),
        )
    }

    #[test]
    fn application_slots_and_rate_never_consume_the_parliament_share() {
        let total = QueueAnonymousBallots {
            verifier_concurrency: 2.try_into().unwrap(),
            verification_burst: 2.try_into().unwrap(),
            ..QueueAnonymousBallots::default()
        };
        let half = super::super::BallotAdmission::Mixed
            .bounds(&total, true)
            .unwrap();
        let mut pools = Pools::default();
        let limits = (&total, &half);
        let active = rank(22, 0, 0);
        let other = rank(22, 1, 1);
        assert!(pools.reserve::<ApplicationRefusal>(limits, active, 0));
        assert!(!pools.reserve::<ApplicationRefusal>(limits, other, 0));
        assert!(pools.reserve::<Cached>(limits, active, 0));
        assert_eq!(pools.parliament.active.len(), 1);
        assert_eq!(pools.applications.active.len(), 1);
        pools.applications.active.clear();
        pools.parliament.active.clear();
        assert!(!pools.reserve::<ApplicationRefusal>(limits, other, 0));
        assert!(pools.reserve::<ApplicationRefusal>(limits, other, 1_000));
        pools.applications.active.clear();
        assert!(!pools.reserve::<ApplicationRefusal>(limits, active, 1_000));
        assert!(pools.reserve::<Cached>(limits, other, 1_000));
    }

    #[test]
    fn application_rejection_is_reused_only_for_identical_authorization_and_roster() {
        use iroha_parliament_ballot::ballot::VerificationUnavailableV1;
        let (seats, frame) = crate::governance::application_poll::test_ballot();
        let mut envelope = frame.envelope().unwrap();
        // Corrupt the public choice without changing its proof. The slot
        // owner sees a prechecked rank; work-stamp checks are in the queue.
        envelope.ballot.vote = iroha_data_model::governance::anonymous_ballot::BallotChoiceV1::Aye;
        let scope = envelope.ballot.scope.as_bytes();
        let session = scope[..32].try_into().unwrap();
        let poll = scope[32..].try_into().unwrap();
        let payload = Digest512::new([7; 64]);
        let bounds = QueueAnonymousBallots::default();
        let pool = BallotVerifiers::default();
        let run = |roster, bits, work: fn() -> Result<(), ApplicationError>| {
            pool.with_application_slot(
                (&bounds, &bounds),
                0,
                (payload, bits),
                envelope.authorization(),
                roster,
                work,
            )
            .unwrap()
        };
        let first = pool.with_application_slot(
            (&bounds, &bounds),
            0,
            (payload, 22),
            envelope.authorization(),
            seats.to_vec(),
            || iroha_parliament_ballot::application::verify(session, poll, &seats, &envelope),
        );
        assert!(matches!(
            first,
            Some(Err(ApplicationError::Invalid(
                BlockInvalidReasonV1::ProofRejected
            )))
        ));
        assert!(matches!(
            run(seats.to_vec(), 23, || panic!("repeat proof work")),
            Err(ApplicationError::Invalid(
                BlockInvalidReasonV1::ProofRejected
            ))
        ));
        let mut different = seats;
        different[0][0] ^= 1;
        assert!(
            run(different.to_vec(), 22, || Err(ApplicationError::Local(
                VerificationUnavailableV1::ScopeLookup
            )))
            .is_err()
        );
        assert!(run(different.to_vec(), 22, || Ok(())).is_ok());
        let mut other = envelope.authorization();
        other.scope = iroha_data_model::governance::anonymous_ballot::BallotScopeV1::new([4; 64]);
        assert!(
            pool.with_application_slot(
                (&bounds, &bounds),
                0,
                (payload, 22),
                other,
                seats.to_vec(),
                || Ok(())
            )
            .unwrap()
            .is_ok()
        );
    }

    #[test]
    fn competing_retries_prefer_work_then_payload_without_waiting_or_spending_a_token() {
        let bounds = QueueAnonymousBallots {
            verifier_concurrency: NonZeroUsize::MIN,
            verification_burst: NonZeroU32::new(2).unwrap(),
            verification_rate_per_sec: NonZeroU32::new(8).unwrap(),
            ..QueueAnonymousBallots::default()
        };
        let mut pool = Pool::<Cached>::default();
        let active = rank(28, 0, 0);
        let weak = rank(28, 1, 1);
        let strong = rank(29, 3, 2);
        let best = rank(29, 2, 3);
        assert!(pool.reserve(&bounds, active, 10));
        assert!(!pool.reserve(&bounds, active, 11));
        assert!(pool.retry.is_none());
        for p in [weak, strong, best, strong, best] {
            assert!(!pool.reserve(&bounds, p, 12));
        }
        assert!(pool.retry == Some((best, 12)));
        pool.active.clear();
        assert!(!pool.reserve(&bounds, strong, 13));
        assert_eq!(pool.rate.unwrap().milli_tokens, 1_000);
        assert!(pool.reserve(&bounds, best, 13));
        assert_eq!(pool.active.len(), 1);
        // The second verification spent a token after three milliseconds of refill.
        assert_eq!(pool.rate.unwrap().milli_tokens, 24);
        pool.active.clear();
        assert!(!pool.reserve(&bounds, best, 14));
        assert!(!pool.reserve(&bounds, best, 15));
        assert!(pool.retry == Some((best, 14)));
        // Absent retries cannot indefinitely reserve throughput, even on a frozen clock.
        assert!(!pool.reserve(&bounds, weak, 160));
        assert!(pool.reserve(&bounds, weak, 160));
        pool.active.clear();
        pool.retry = Some((best, 20));
        assert!(pool.reserve(&bounds, weak, 1_021));
    }

    #[test]
    fn interrupted_work_releases_only_its_own_slot_and_never_creates_a_verdict() {
        let pool = BallotVerifiers::default();
        let bounds = QueueAnonymousBallots::default();
        let digest = Digest512::new([1; 64]);
        let other = Digest512::new([2; 64]);
        pool.0.lock().parliament.active.extend([digest, other]);
        drop(Permit::<Cached> {
            total: &bounds,
            pool: &pool,
            digest,
            bounds: &bounds,
            completed: None,
        });
        let remaining = pool.0.lock();
        assert_eq!(remaining.parliament.active, BTreeSet::from([other]));
        assert!(remaining.parliament.recent.is_empty());
    }

    #[test]
    fn digest_matches_cannot_replace_exact_bytes_and_cache_charges_are_bounded() {
        let fixture = CastingFixtureV1::open();
        let state = fixture.state();
        let view = state.view();
        let store = ScopeBoardV1::new(view.world().parliament_anonymous_boards());
        let admission = BoardsAtAdmissionV1::new(
            *view.network_id(),
            fixture.closing_ms() - 1,
            &store,
            |_, _| false,
        );
        let frame = envelope(AYE_0);
        let ballot = precheck_admission_v1(frame.as_bytes(), &admission).unwrap();
        let new_entry = |refused_frame, charge| Cached {
            digest: *ballot.envelope_digest(),
            context: Arc::clone(ballot.context()),
            result: Err(BallotProofErrorV1::Rejected),
            refused_frame: Some(refused_frame),
            charge,
        };
        let bounds = QueueAnonymousBallots {
            max_retained_bytes: 100.try_into().unwrap(),
            ..QueueAnonymousBallots::default()
        };
        let mut pool = Pool::<Cached>::default();
        pool.remember(&bounds, new_entry(envelope(AYE_1), 60));
        assert!(pool.recent[0].lookup(&ballot).is_none());
        pool.remember(&bounds, new_entry(frame.clone(), 50));
        assert_eq!((pool.charged, pool.recent.len()), (50, 1));
        assert!(matches!(
            pool.recent[0].lookup(&ballot),
            Some(Err(BallotProofErrorV1::Rejected))
        ));
        let mut other_instance = *ballot.context().body_instance_id().as_bytes();
        other_instance[0] ^= 1;
        pool.recent[0].context = Arc::new(
            ScopedBallotContextV1::new(
                ballot.context().context().clone(),
                iroha_data_model::governance::types::BodyInstanceId::new(other_instance),
            )
            .expect("a different body with the same roster"),
        );
        assert!(pool.recent[0].lookup(&ballot).is_none());
        pool.remember(&bounds, new_entry(frame.clone(), 101));
        assert_eq!(pool.charged, 50);
        let one = QueueAnonymousBallots {
            pending_limit: NonZeroUsize::MIN,
            verifier_concurrency: NonZeroUsize::MIN,
            ..bounds
        };
        pool.remember(&one, new_entry(frame, 5));
        assert_eq!((pool.charged, pool.recent.len()), (5, 1));
        assert!(pool.reserve(&one, rank(28, 1, 1), 1));
        assert_eq!((pool.charged, pool.recent.len()), (0, 0));
    }
}
