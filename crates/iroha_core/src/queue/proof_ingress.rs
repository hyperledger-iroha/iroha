//! Pacing of the proof checks that fee-exempt SCCP transactions cause at admission
//! (`specs/sccp.md` §4.19), separately for each submission source.
//!
//! An exempt transaction is verified before it is queued and pays nothing, whether it passes
//! or fails. Anyone may sign one, so without a bound a single sender could keep every verifier
//! busy. This node prices proof bytes and verification work against each source's configured
//! allowance. The shared light-client budget also limits the total work clients can start,
//! even when the set of clients outgrows this table.
//!
//! This is back-pressure of this node alone. It never decides whether a proof, a transaction or
//! a block is valid, and it does not apply to a transaction that pays the ordinary fee, nor to
//! this node's own keeper.
//!
//! **Allowance.** A source with credit may start one transaction of any size, and its whole
//! work is then taken, below zero if need be. A large catch-up claim is thus never refused
//! half-way with its checks already done, and the long-run rate still holds because the source
//! waits until the debt is refilled.

use std::{
    net::{IpAddr, Ipv6Addr},
    time::{Duration, Instant},
};

use iroha_config::parameters::actual::QueueSccpProofs;
use iroha_sccp::light_client::SccpVerifierWorkV1;

use super::{Error, Queue, SubmissionOrigin, SubmissionSource, state_view_height_for_routing};
use crate::{
    smartcontracts::isi::sccp::{
        admission::{SccpAdmissionRejectV1, SccpAdmissionView as _},
        fees, hold, verifier_budget,
    },
    state::State,
    tx::AcceptedTransaction,
};

impl SubmissionOrigin {
    /// The origin that shares this one's allowance. One IPv6 subscriber holds a whole `/64`.
    fn source(self) -> Self {
        let Self::Client(address) = self else {
            return self;
        };
        Self::Client(match address.to_canonical() {
            IpAddr::V6(address) => {
                let [a, b, c, d, ..] = address.segments();
                IpAddr::V6(Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
            }
            address @ IpAddr::V4(_) => address,
        })
    }
}

/// Thousandths of one Ethereum light-client update: two passes over 512 public keys and one
/// pairing check, the dearest single check.
const UPDATE: i64 = 1_000;
/// One BSC vote attestation: at most 64 public keys and one pairing check.
const ATTESTATION: i64 = 100;
/// One TON validator signature.
const ED25519_CHECK: i64 = 1;
/// Decoding and hashing 4 KiB of a frame.
const PAGE: i64 = 1;
/// What every frame costs, however small.
const FRAME: i64 = 50;
/// How many times a source pays for a proof that this node only passes on. The next node charges
/// this one the single price, from an allowance that all of its sources share, so it takes this
/// many of them to use that up.
const FORWARDED: i64 = 4;

/// The work of one frame in thousandths of an Ethereum light-client update.
fn cost(work: &SccpVerifierWorkV1) -> i64 {
    let bytes = i64::try_from(work.proof_bytes).unwrap_or(i64::MAX);
    [
        (i64::from(work.ethereum_light_client_updates), UPDATE),
        (i64::from(work.bls_vote_attestations), ATTESTATION),
        (i64::from(work.ed25519_signature_checks), ED25519_CHECK),
        (bytes >> 12, PAGE),
    ]
    .into_iter()
    .fold(FRAME, |total, (count, weight)| {
        total.saturating_add(count.saturating_mul(weight))
    })
}

/// The allowance of one source.
#[derive(Clone, Copy, Debug)]
struct Allowance {
    source: SubmissionOrigin,
    /// Thousandths of an update left; negative while the source owes work already done.
    credit: i64,
    refilled_at: Instant,
}

/// The allowances of recently seen sources, least recently used first.
#[derive(Debug, Default)]
pub(super) struct ProofIngress(Vec<Allowance>);

impl ProofIngress {
    fn full(bounds: &QueueSccpProofs) -> i64 {
        i64::from(bounds.verification_burst.get()).saturating_mul(UPDATE)
    }

    /// The refilled allowance of `source`, now the most recently used one.
    fn allowance(
        &mut self,
        bounds: &QueueSccpProofs,
        source: SubmissionOrigin,
        now: Instant,
    ) -> &mut Allowance {
        if let Some(index) = self.0.iter().position(|known| known.source == source) {
            self.0[index..].rotate_left(1);
            let known = self.0.last_mut().expect("the found source is last");
            // One update per second is one thousandth per millisecond. Keep the part of a
            // millisecond that is not refilled yet.
            let elapsed = now.saturating_duration_since(known.refilled_at).as_millis();
            let elapsed = u64::try_from(elapsed).unwrap_or(u64::MAX);
            let refill = elapsed.saturating_mul(bounds.verification_rate_per_sec.get().into());
            known.refilled_at += Duration::from_millis(elapsed);
            known.credit = known
                .credit
                .saturating_add(i64::try_from(refill).unwrap_or(i64::MAX))
                .min(Self::full(bounds));
        } else {
            if self.0.len() >= bounds.tracked_sources.get() {
                self.0.remove(0);
            }
            self.0.push(Allowance {
                source,
                credit: Self::full(bounds),
                refilled_at: now,
            });
        }
        self.0.last_mut().expect("the source was just used")
    }
}

/// The proof work of one admission attempt, charged to its source frame by frame.
#[derive(Debug)]
pub(super) struct ProofCharge {
    origin: SubmissionOrigin,
    /// How many times the work is charged.
    times: i64,
    charged: i64,
    /// The last frame alone, for a verifier that ran out of local memory before starting.
    last_frame: i64,
}

impl ProofCharge {
    /// An attempt from `origin` that has done no work yet.
    pub(super) const fn new(origin: SubmissionOrigin) -> Self {
        Self {
            origin,
            times: 1,
            charged: 0,
            last_frame: 0,
        }
    }

    /// Who submits the transaction.
    pub(super) const fn origin(&self) -> SubmissionOrigin {
        self.origin
    }
}

impl Queue {
    /// Charge `work` to the source of `charge` before it is done.
    ///
    /// # Errors
    /// Refuses the first frame of an attempt whose source has no credit left. Later frames of
    /// an attempt that has started always proceed.
    #[expect(
        clippy::result_large_err,
        reason = "the SCCP gate returns the admission refusal its verifiers return"
    )]
    pub(super) fn charge_sccp_proof(
        &self,
        charge: &mut ProofCharge,
        work: &SccpVerifierWorkV1,
        now: Instant,
    ) -> Result<(), SccpAdmissionRejectV1> {
        if charge.origin == SubmissionOrigin::LocalKeeper {
            return Ok(());
        }
        let mut sources = self.sccp_proof_ingress.lock();
        let allowance = sources.allowance(&self.sccp_proof_bounds, charge.origin.source(), now);
        if charge.charged == 0 && allowance.credit <= 0 {
            return Err(SccpAdmissionRejectV1::new(
                "this source has used up its fee-exempt proof checks for now",
            ));
        }
        let cost = cost(work).saturating_mul(charge.times);
        charge.last_frame = cost;
        allowance.credit = allowance.credit.saturating_sub(cost);
        charge.charged = charge.charged.saturating_add(cost);
        Ok(())
    }

    /// Charge `source`, a client or another node, for the fee-exempt proofs of a transaction
    /// that this node hands to another one instead of its own queue.
    ///
    /// The receiver charges this node for the work and cannot tell its sources apart. Each of
    /// them therefore pays [`FORWARDED`] times the price here, so that one source cannot use up
    /// what the others need there. Nothing is verified here, and a transaction that pays the
    /// ordinary fee is not charged.
    ///
    /// # Errors
    /// [`Error::Full`] if the source has no credit left; the same bytes may be sent again
    /// later. Returns the original error if the committed time cannot be read.
    pub fn charge_forwarded_proofs(
        &self,
        source: SubmissionSource,
        transaction: &AcceptedTransaction<'_>,
        state: &State,
    ) -> Result<(), Error> {
        let Some(signed) = transaction
            .external()
            .filter(|_| verifier_budget::verifies(transaction.entrypoint()))
        else {
            return Ok(());
        };
        let view = state.view();
        let committed_time =
            hold::committed_time_ms(&view).map_err(|error| Error::AdmissionInvariant {
                reason: error.to_string(),
            })?;
        let next_height = state_view_height_for_routing(&view).saturating_add(1);
        if fees::exempt_class(view.world(), signed.payload(), committed_time, next_height).is_none()
        {
            return Ok(());
        }
        let mut charge = ProofCharge {
            times: FORWARDED,
            ..ProofCharge::new(source.0)
        };
        let now = Instant::now();
        let limits = view.sccp_verifier_limits();
        let budget = view.sccp_execution_budget();
        verifier_budget::signed_work(transaction.entrypoint(), limits, &budget)
            .try_for_each(|work| self.charge_sccp_proof(&mut charge, &work, now))
            .map_err(|_| Error::Full)
    }

    /// Refund only the last frame if its verifier never started.
    pub(super) fn refund_unused_sccp_frame(&self, charge: &mut ProofCharge, now: Instant) {
        let unused = core::mem::take(&mut charge.last_frame);
        charge.charged = charge.charged.saturating_sub(unused);
        self.refund_sccp_work(charge.origin, unused, now);
    }

    /// Return the work of a genuine self-claim to the peer that delivered it.
    pub(super) fn refund_sccp_proof(&self, charge: &ProofCharge, now: Instant) {
        self.refund_sccp_work(charge.origin, charge.charged, now);
    }

    fn refund_sccp_work(&self, origin: SubmissionOrigin, amount: i64, now: Instant) {
        if amount != 0 {
            let full = ProofIngress::full(&self.sccp_proof_bounds);
            let mut sources = self.sccp_proof_ingress.lock();
            let allowance = sources.allowance(&self.sccp_proof_bounds, origin.source(), now);
            allowance.credit = allowance.credit.saturating_add(amount).min(full);
        }
    }
}

#[cfg(test)]
mod tests;
