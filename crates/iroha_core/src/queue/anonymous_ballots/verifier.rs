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
    CanonicalAnonymousBallotEnvelopeV1, Digest512,
};
use iroha_parliament_ballot::{
    ballot::{AdmittedBallotV1, BallotProofErrorV1, VerifiedBallotV1},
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

#[derive(Default)]
struct Pool {
    active: BTreeSet<Digest512>,
    rate: Option<VerificationRateV1>,
    retry: Option<(Priority, u64)>,
    recent: VecDeque<Cached>,
    charged: u64,
}

impl Pool {
    /// At saturation remember only the strongest retry. It has first refusal at the
    /// next free opportunity for at most one second. Even if that caller disappears,
    /// only one weaker offer can be deferred. Duplicates cannot extend the preference.
    fn reserve(&mut self, bounds: &QueueAnonymousBallots, priority: Priority, now: u64) -> bool {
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
        if self.active.len() >= bounds.verifier_concurrency.get()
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
        if self.recent.len() > bounds.verifier_concurrency.get() - self.active.len() {
            self.evict();
        }
        true
    }

    fn evict(&mut self) {
        if let Some(oldest) = self.recent.pop_front() {
            self.charged -= oldest.charge;
        }
    }

    fn remember(&mut self, bounds: &QueueAnonymousBallots, outcome: Cached) {
        let Some(room) = bounds.max_retained_bytes.get().checked_sub(outcome.charge) else {
            return;
        };
        while self.charged > room || self.recent.len() >= bounds.pending_limit.get() {
            self.evict();
        }
        self.charged += outcome.charge;
        self.recent.push_back(outcome);
    }
}

/// Per-queue proof slots shared by every ingress source.
#[derive(Default)]
pub(in crate::queue) struct BallotVerifiers(Mutex<Pool>);

struct Permit<'a> {
    pool: &'a BallotVerifiers,
    bounds: &'a QueueAnonymousBallots,
    digest: Digest512,
    completed: Option<Cached>,
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        // One transition, without an interval in which a second verification can start.
        let mut pool = self.pool.0.lock();
        pool.active.remove(&self.digest);
        if let Some(outcome) = self.completed.take() {
            pool.remember(self.bounds, outcome);
        }
    }
}

impl BallotVerifiers {
    /// Application work shares the bounded admission pool. No Parliament verdict
    /// or authenticated context is ever used for an application ballot.
    pub(super) fn with_application_slot<R>(
        &self,
        bounds: &QueueAnonymousBallots,
        now: u64,
        frame: &CanonicalAnonymousBallotEnvelopeV1,
        (payload, bits): (Digest512, u32),
        verify: impl FnOnce() -> R,
    ) -> Option<R> {
        let digest = iroha_data_model::governance::anonymous_ballot::digests::envelope_digest_v1(
            frame.as_bytes(),
        )
        .ok()?;
        if !self.0.lock().reserve(
            bounds,
            Priority(bits, Reverse(payload), Reverse(digest)),
            now,
        ) {
            return None;
        }
        let _permit = Permit {
            pool: self,
            bounds,
            digest,
            completed: None,
        };
        Some(verify())
    }

    /// A missing result is backpressure, including a coalesced submission whose
    /// proof is still in flight. Never tell Torii a ballot is resident on that basis.
    pub(super) fn verify(
        &self,
        ballot: AdmittedBallotV1,
        frame: &CanonicalAnonymousBallotEnvelopeV1,
        bounds: &QueueAnonymousBallots,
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
        if let Some(hit) = pool.recent.iter().find_map(|entry| entry.lookup(&ballot)) {
            return Some(hit);
        }
        if !pool.reserve(bounds, priority, now) {
            return None;
        }
        drop(pool);
        let mut permit = Permit {
            pool: self,
            bounds,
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
    fn competing_retries_prefer_work_then_payload_without_waiting_or_spending_a_token() {
        let bounds = QueueAnonymousBallots {
            verifier_concurrency: NonZeroUsize::MIN,
            verification_burst: NonZeroU32::new(2).unwrap(),
            verification_rate_per_sec: NonZeroU32::new(8).unwrap(),
            ..QueueAnonymousBallots::default()
        };
        let mut pool = Pool::default();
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
        pool.0.lock().active.extend([digest, other]);
        drop(Permit {
            pool: &pool,
            digest,
            bounds: &bounds,
            completed: None,
        });
        let remaining = pool.0.lock();
        assert_eq!(remaining.active, BTreeSet::from([other]));
        assert!(remaining.recent.is_empty());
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
        let mut pool = Pool::default();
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
