//! One original Queue's native SCCP ingress: cheap source checks, state and queue dedup,
//! charged LRU4096, 8/s burst32, then exactly one native pairing (§4.9).
//!
//! Cache membership is local denial-of-service state, never recorded evidence or
//! execution authority. The cache key binds the aggregate signature, so a submission
//! with a refused signature never shadows the genuine certificate of the same
//! `(g, m, signers)`. A key is remembered only once a pairing token is taken, and
//! forgotten again after a local refusal: neither a rate refusal nor local resource
//! exhaustion is a verdict on the evidence, so neither may deny a later genuine retry.
//!
//! A key is also forgotten once its signature verifies, so the cache keeps only pairings
//! in flight and refused signatures. Genuine evidence is then dropped by state that lives
//! exactly as long as its reason: the pending claim of a queued transaction carrying it
//! (§4.19) while that transaction stays queued, and step 7 once it commits. A transaction
//! that expires, is evicted or is refused after the pairing leaves nothing behind, so no
//! number of repeats can keep a later genuine submission from the pairing.
//!
//! The cache and the bucket throttle remote submissions only. A distributed flood of
//! fabricated evidence passes the cheap checks and could keep the shared bucket empty;
//! the node's own keeper, which verifies each certificate before it submits, therefore
//! skips both and still pays the full pairing ([`SubmissionOrigin::LocalKeeper`]).

use std::{net::IpAddr, time::Instant};

use super::{
    Error, Queue,
    pairing_bucket::{PairingBucket, TOKEN_NS},
};
use crate::{
    smartcontracts::isi::sccp::{
        admission::{SccpAdmissionKeysV1, SccpExemptClassV1},
        forgery::{self, ForgeryVerificationError},
    },
    state::{StateReadOnly, StateView, sccp_forgery_custody::ForgeryStorageError},
};
use iroha_allocation::{AllocationBudget, AllocationRefusal, ChargedBuffer, ChargedBufferError};
use iroha_crypto::HashOf;
use iroha_data_model::{
    isi::sccp::SubmitSccpForgeryEvidenceV1,
    transaction::{Executable, SignedTransaction},
};
use iroha_model_base::peer::PeerId;

const CACHE_CAPACITY: usize = 4_096;

/// Typed native ingress refusal. This local result never certifies an offence.
#[derive(Debug, thiserror::Error)]
#[allow(
    variant_size_differences,
    reason = "retain original resource refusal owners inline"
)]
pub enum ForgeryIngressError {
    /// Ordered claim/generation/window/mismatch or native pairing refusal.
    #[error(transparent)]
    Verification(#[from] ForgeryVerificationError),
    /// The original permanent-offence query could not complete.
    #[error(transparent)]
    Offence(#[from] ForgeryStorageError),
    /// Original finite allocation pool refused the cache or scratch.
    #[error(transparent)]
    Allocation(#[from] AllocationRefusal),
    /// Physical cache backing allocation failed after original admission.
    #[error("SCCP ingress cache allocation unavailable ({bytes} bytes)")]
    Allocator {
        /// Exact requested backing bytes.
        bytes: usize,
    },
    /// A Queue cannot inherit a second State's finite allocation pool.
    #[error("SCCP ingress cache belongs to a different original State pool")]
    PoolMismatch,
    /// No selected slashable G6 member is new and recorded evidence names the generation.
    #[error("SCCP evidence duplicate")]
    Duplicate,
    /// The exact (generation, message, signer bitmap, signature) is being paired or its
    /// signature was refused, or a queued transaction already carries this
    /// (generation, message, signer bitmap).
    #[error("SCCP forgery submission already seen")]
    Seen,
    /// The node-wide pairing token bucket has no token.
    #[error("SCCP forgery pairing rate limit")]
    RateLimited,
    /// The source of a keeper advance or self-claim, or all sources together, still owe for
    /// earlier light-client verification (§4.19).
    #[error("SCCP light-client verification rate limit")]
    LightClientRateLimited,
}

impl ForgeryIngressError {
    /// Whether this is local availability/custody failure, not bad evidence.
    #[must_use]
    pub fn is_local(&self) -> bool {
        matches!(
            self,
            Self::Allocation(_)
                | Self::Allocator { .. }
                | Self::PoolMismatch
                | Self::Offence(_)
                | Self::Verification(
                    ForgeryVerificationError::Unavailable(_)
                        | ForgeryVerificationError::UnsupportedScope
                        | ForgeryVerificationError::Allocation(_)
                        | ForgeryVerificationError::PhysicalAllocation(_)
                        | ForgeryVerificationError::Cancelled
                        | ForgeryVerificationError::Deadline
                )
        )
    }

    /// Whether node-local repeat/rate state refused this attempt.
    #[must_use]
    pub const fn is_throttled(&self) -> bool {
        matches!(
            self,
            Self::Seen | Self::RateLimited | Self::LightClientRateLimited
        )
    }

    fn into_queue(self) -> Error {
        match self {
            Self::Allocation(original @ AllocationRefusal::Capacity { .. })
            | Self::Verification(ForgeryVerificationError::Allocation(
                original @ AllocationRefusal::Capacity { .. },
            ))
            | Self::Offence(ForgeryStorageError::Storage(
                mv::storage::AdmittedStorageError::Allocation(
                    original @ AllocationRefusal::Capacity { .. },
                ),
            )) => Error::Deferred(original.into()),
            other => Error::SccpForgeryIngress(other),
        }
    }
}

/// Who submits a transaction to this node's queue. Only the SCCP ingress limits read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum SubmissionOrigin {
    /// Gossip of unregistered peers, Torii submissions without a known address and every other
    /// source outside this node: the repeat cache and the pairing buckets apply. The light-client
    /// bucket counts all of it as one client.
    Remote,
    /// A submission of the Torii client at this address: as `Remote`, but the light-client bucket
    /// counts each address on its own, within one limit for all clients.
    Client(IpAddr),
    /// A submission that this registered peer forwards for one of its own Torii clients. The
    /// light-client bucket counts it apart from the gossip of the same peer.
    Forwarder(HashOf<PeerId>),
    /// Gossip that this registered peer produced, whoever relayed it: as `Remote`, but the
    /// light-client bucket counts each registered peer on its own.
    Peer(HashOf<PeerId>),
    /// This node's own SCCP keeper (`Queue::push_local_keeper_with_state`). Its bounded
    /// watch paces it and it verifies each certificate and advance first, so its submissions
    /// skip the cache and the buckets that remote floods share. Every other check stays.
    LocalKeeper,
}

/// Who sent a transaction to this node's Torii, as far as Torii knows.
///
/// The default is a sender without a name. All of these share one allowance. This only selects
/// whose allowance the light-client work of a fee-exempt submission uses (`specs/sccp.md` §4.19).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubmissionSource(pub(super) SubmissionOrigin);

impl Default for SubmissionSource {
    fn default() -> Self {
        Self(SubmissionOrigin::Remote)
    }
}

impl SubmissionSource {
    /// The client at `address`. The caller names a client that has many addresses, such as an
    /// IPv6 prefix, by one of them.
    #[must_use]
    pub const fn client(address: IpAddr) -> Self {
        Self(SubmissionOrigin::Client(address))
    }

    /// The registered peer that forwards the submission of one of its own Torii clients. The
    /// caller has authenticated `peer` and checked that it is registered.
    #[must_use]
    pub fn forwarder(peer: &PeerId) -> Self {
        Self(SubmissionOrigin::Forwarder(HashOf::new(peer)))
    }
}

/// The LRU key of one submission: the `(g, m, signers)` triple of spec §4.9 and the
/// SHA-256 of its aggregate signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct IngressKey {
    generation: u64,
    message: [u8; 32],
    signers: u32,
    signature: [u8; 32],
}

impl IngressKey {
    /// The `(g, m, signers)` parts of the admission keys, and thus of the pending claim.
    const fn triple(&self) -> (u64, [u8; 32], u32) {
        (self.generation, self.message, self.signers)
    }
}

/// The inline Queue mutex owns this exact charged fixed backing until Queue drop.
/// No route, peer, `StateView`, queue clear or tip change resets it.
pub(super) struct ForgeryIngressState {
    seen: ChargedBuffer<IngressKey>,
    /// Every remote source together.
    pairings: PairingBucket<()>,
}

impl ForgeryIngressState {
    fn new(budget: &AllocationBudget, now: Instant) -> Result<Self, ForgeryIngressError> {
        let seen = ChargedBuffer::new(CACHE_CAPACITY, budget).map_err(|error| match error {
            ChargedBufferError::Admission(original) => ForgeryIngressError::Allocation(original),
            ChargedBufferError::Allocator { requested_bytes } => ForgeryIngressError::Allocator {
                bytes: requested_bytes,
            },
        })?;
        Ok(Self {
            seen,
            pairings: PairingBucket::full(now),
        })
    }

    fn observe(&mut self, key: IngressKey, now: Instant) -> Result<(), ForgeryIngressError> {
        if let Some(index) = self.position(&key) {
            // Touching a repeat is an LRU access, but never consumes a pairing token.
            self.seen.as_mut_slice()[index..].rotate_left(1);
            return Err(ForgeryIngressError::Seen);
        }
        // Take the token BEFORE remembering the key: a rate refusal is no verdict on the
        // evidence, so it stays unseen and a later retry reaches the pairing.
        self.pairings.refill(now);
        if self.pairings.free_ns() < TOKEN_NS {
            return Err(ForgeryIngressError::RateLimited);
        }
        self.pairings.owe((), 1);
        // Remember the key before the pairing, so concurrent exact repeats share this one
        // pairing while it runs. A refused signature stays seen under its own digest only.
        if self.seen.as_slice().len() == CACHE_CAPACITY {
            self.seen.as_mut_slice().rotate_left(1);
            self.seen.as_mut_slice()[CACHE_CAPACITY - 1] = key;
        } else {
            self.seen.push_reserved(key);
        }
        Ok(())
    }

    /// Forget `key` after a local refusal that was no verdict on the evidence, or once its
    /// signature verified.
    fn forget(&mut self, key: &IngressKey) {
        if let Some(index) = self.position(key) {
            self.seen.as_mut_slice()[index..].rotate_left(1);
            self.seen.pop();
        }
    }

    fn position(&self, key: &IngressKey) -> Option<usize> {
        self.seen.as_slice().iter().position(|seen| seen == key)
    }
}

impl Queue {
    fn observe_forgery(
        &self,
        key: IngressKey,
        budget: &AllocationBudget,
        now: Instant,
    ) -> Result<(), ForgeryIngressError> {
        // A failed allocation may refund synchronously. Keep original refund callbacks
        // deferred until this short cache guard releases, including every error path.
        budget.with_deferred_refund_notifications(|_| {
            let mut state = self.forgery_ingress.lock();
            if state.is_none() {
                *state = Some(ForgeryIngressState::new(budget, now)?);
            }
            let Some(state) = state.as_mut() else {
                return Err(ForgeryIngressError::PoolMismatch);
            };
            if !state.seen.belongs_to(budget) {
                return Err(ForgeryIngressError::PoolMismatch);
            }
            state.observe(key, now)
        })
    }

    /// Forget `key` after its pairing met a local refusal or verified it (§4.9 ingress).
    fn forget_forgery(&self, key: &IngressKey) {
        if let Some(state) = self.forgery_ingress.lock().as_mut() {
            state.forget(key);
        }
    }

    /// Whether a queued transaction holds the pending claim of `key`'s `(g, m, signers)`.
    fn forgery_queued(&self, key: &IngressKey) -> bool {
        self.pending_sccp_exempt
            .lock()
            .exclusive_holder(SccpExemptClassV1::ForgeryEvidence, &key.triple())
            .is_some()
    }

    pub(super) fn admit_forgery(
        &self,
        view: &StateView<'_>,
        transaction: &SignedTransaction,
        origin: SubmissionOrigin,
    ) -> Result<SccpAdmissionKeysV1, Error> {
        self.admit_forgery_inner(view, transaction, origin)
            .map_err(ForgeryIngressError::into_queue)
    }

    fn admit_forgery_inner(
        &self,
        view: &StateView<'_>,
        transaction: &SignedTransaction,
        origin: SubmissionOrigin,
    ) -> Result<SccpAdmissionKeysV1, ForgeryIngressError> {
        let payload = transaction.payload();
        let evidence = match &payload.instructions {
            Executable::Instructions(instructions) => match instructions.as_ref() {
                [only] => only.as_any().downcast_ref::<SubmitSccpForgeryEvidenceV1>(),
                _ => None,
            },
            _ => None,
        }
        .ok_or(ForgeryVerificationError::NotEvidence)?;
        // Typed instruction arrays have exact lengths. prepare_committed checks parsed
        // claim, original Global source, generation/root, E0 and mismatch, in that order.
        let precheck = forgery::prepare_committed(view, evidence, payload.creation_time_ms)?;
        let budget = view.execution_budget();
        // Query exact original G6 tuples through the shared permanent-state reader and the
        // shared step-7 predicate. It funds every nested AccountId query copy; no writes.
        if forgery::new_offenders(
            view.world(),
            precheck.generation(),
            precheck.qc().signers,
            &budget,
        )?
        .is_none()
        {
            return Err(ForgeryIngressError::Duplicate);
        }
        let key = IngressKey {
            generation: precheck.generation().generation,
            message: *precheck.message(),
            signers: precheck.qc().signers,
            signature: iroha_crypto::sha256(evidence.aggregate_signature),
        };
        // A queued transaction carrying this triple holds its pending claim (§4.19), so this
        // submission could add nothing, whatever its signature: refuse it before any token
        // or pairing. Like step 7 this deduplicates every origin, the keeper included.
        if self.forgery_queued(&key) {
            return Err(ForgeryIngressError::Seen);
        }
        // Forgers can flood remote ingress to keep the shared bucket empty; the node's own
        // keeper must not queue behind them, so only remote submissions are throttled.
        let throttled = origin != SubmissionOrigin::LocalKeeper;
        if throttled {
            self.observe_forgery(key, &budget, Instant::now())?;
        }
        // No cache mutex spans cryptography; all observers share its preceding atomic
        // LRU/token decision. No invented read-worker deadline or replacement pool.
        if let Err(error) = forgery::verify_prechecked(&precheck, &budget) {
            let error = ForgeryIngressError::from(error);
            if throttled && error.is_local() {
                self.forget_forgery(&key);
            }
            return Err(error);
        }
        // Verified evidence leaves the cache, so it never outlives the transaction carrying
        // it: the pending claim drops repeats while that transaction stays queued, and
        // step 7 once it commits. Nothing it left could shadow a later genuine submission.
        if throttled {
            self.forget_forgery(&key);
        }
        let parts = key.triple();
        Ok(SccpAdmissionKeysV1::new(SccpExemptClassV1::ForgeryEvidence)
            .with_exclusive(&parts)
            .with_content(&parts))
    }
}

#[cfg(test)]
mod tests;
