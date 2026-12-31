//! Pacing of the proof checks that fee-exempt SCCP transactions cause at admission
//! (`specs/sccp.md` §4.19), separately for each submission source.
//!
//! An exempt transaction is verified before it is queued and pays nothing, whether it passes
//! or fails. Anyone may sign one, so without a bound a single sender could keep every verifier
//! busy. The bound is per source: one shared allowance would let that same sender use up what
//! honest claims need.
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
use iroha_model_base::peer::PeerId;
use iroha_sccp::light_client::SccpVerifierWorkV1;

use super::{Error, Queue, state_view_height_for_routing};
use crate::{
    smartcontracts::isi::sccp::{admission::SccpAdmissionRejectV1, fees, hold, verifier_budget},
    state::State,
    tx::AcceptedTransaction,
};

/// Who submits a transaction to this node's queue. Only the SCCP ingress limits read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmissionOrigin {
    /// A source this node cannot tell apart. All of them share one allowance.
    Unattributed,
    /// An API client at this address.
    Client(IpAddr),
    /// The authenticated peer that gossiped or forwarded the transaction ([`Self::peer`]).
    Peer([u8; 32]),
    /// This node's own SCCP keeper (`Queue::push_local_keeper_with_state`). Its bounded watch
    /// paces it and it verifies what it submits first, so neither the forgery repeat cache and
    /// pairing bucket nor the proof allowance applies. Every other check stays.
    LocalKeeper,
}

impl SubmissionOrigin {
    /// The origin of a transaction that the authenticated `peer` handed to this node.
    #[must_use]
    pub fn peer(peer: &PeerId) -> Self {
        let (_, key) = peer.public_key().to_bytes();
        Self::Peer(iroha_crypto::sha256(key))
    }

    /// The origin of a request from the client at `address`, if it is known.
    #[must_use]
    pub fn client(address: Option<IpAddr>) -> Self {
        address.map_or(Self::Unattributed, Self::Client)
    }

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
    refused: bool,
}

impl ProofCharge {
    /// An attempt from `origin` that has done no work yet.
    pub(super) const fn new(origin: SubmissionOrigin) -> Self {
        Self {
            origin,
            times: 1,
            charged: 0,
            refused: false,
        }
    }

    /// Who submits the transaction.
    pub(super) const fn origin(&self) -> SubmissionOrigin {
        self.origin
    }

    /// Whether the source had no credit when the attempt began its first check.
    pub(super) const fn is_refused(&self) -> bool {
        self.refused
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
            charge.refused = true;
            return Err(SccpAdmissionRejectV1::new(
                "this source has used up its fee-exempt proof checks for now",
            ));
        }
        let cost = cost(work).saturating_mul(charge.times);
        allowance.credit = allowance.credit.saturating_sub(cost);
        charge.charged = charge.charged.saturating_add(cost);
        Ok(())
    }

    /// Charge `origin`, a client or another node, for the fee-exempt proofs of a transaction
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
        origin: SubmissionOrigin,
        transaction: &AcceptedTransaction<'_>,
        state: &State,
    ) -> Result<(), Error> {
        let mut works = verifier_budget::signed_work(transaction.entrypoint()).peekable();
        let (Some(signed), Some(_)) = (transaction.external(), works.peek()) else {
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
            ..ProofCharge::new(origin)
        };
        let now = Instant::now();
        works
            .try_for_each(|work| self.charge_sccp_proof(&mut charge, &work, now))
            .map_err(|_| Error::Full)
    }

    /// Return the work of an attempt that its source is not to blame for.
    pub(super) fn refund_sccp_proof(&self, charge: &ProofCharge, now: Instant) {
        if charge.charged != 0 {
            let full = ProofIngress::full(&self.sccp_proof_bounds);
            let mut sources = self.sccp_proof_ingress.lock();
            let allowance = sources.allowance(&self.sccp_proof_bounds, charge.origin.source(), now);
            allowance.credit = allowance.credit.saturating_add(charge.charged).min(full);
        }
    }
}

#[cfg(test)]
mod tests;
