//! Limits the light-client verification that fee-exempt keeper advances and self-claims make
//! this node run at admission (`specs/sccp.md` §4.19).
//!
//! An advance carries up to 16 signed steps of a source chain and costs its sender nothing. The
//! pending limits alone do not bound that work: they are checked per authority, and a sender can
//! make up authorities. So admission first refuses a submission whose keys a queued transaction
//! already holds, and then asks a bucket that counts every source on its own: each registered
//! peer, and all clients together. A client is a Torii address, which a sender can have many of,
//! so the clients also share one limit. No sender can make up a source outside that limit.
//!
//! A refusal says nothing about the advance. The submission leaves nothing behind here, and the
//! same bytes are admitted once the source has repaid its earlier work.

use std::time::Instant;

use iroha_sccp::light_client::SccpVerifierWorkV1;

use super::{
    Error, ForgeryIngressError, ProofCharge, Queue, SubmissionOrigin,
    pairing_bucket::{BURST_NS, Debts, PairingBucket, SOURCE_SHARE_NS, TOKEN_NS},
};
use crate::smartcontracts::isi::sccp::admission::{
    LightClientIngress, SccpAdmissionKeysV1, SccpAdmissionRejectV1,
};

/// Light-client verification that is still owed.
///
/// Time repays the sources in equal parts. The clients are one of these sources, and its part
/// repays them in equal parts again, so their number does not slow the repayment of a peer.
#[derive(Debug)]
pub(super) struct LightClientBucket {
    /// What each registered peer owes, and all clients together as [`SubmissionOrigin::Remote`].
    sources: PairingBucket<SubmissionOrigin>,
    /// What each client owes of that. A sender without a name is the client `Remote`.
    clients: Debts<SubmissionOrigin>,
}

impl Default for LightClientBucket {
    fn default() -> Self {
        Self {
            sources: PairingBucket::default(),
            clients: Debts::none(),
        }
    }
}

const fn is_client(origin: SubmissionOrigin) -> bool {
    matches!(
        origin,
        SubmissionOrigin::Remote | SubmissionOrigin::Client(_)
    )
}

impl LightClientBucket {
    fn refill(&mut self, now: Instant) {
        let owed = self.sources.owed_by(&SubmissionOrigin::Remote);
        self.sources.refill(now);
        self.clients
            .repay(owed - self.sources.owed_by(&SubmissionOrigin::Remote));
    }

    /// Whether `origin` may start work of a size that only its submission names.
    ///
    /// A peer is limited on its own ([`PairingBucket::may_start`]). A client also starts nothing
    /// while the clients together use up the burst. Each of them counts there with its debt, but
    /// with a quarter of the burst at most, so one client cannot keep another out. It counts with
    /// one token at least, so nobody starts while 32 clients are in the table. Only a claim that
    /// already runs can add its client to a full table, if that client's debt was repaid between
    /// two of its frames. The running claims, and so these entries, are bounded by the workers.
    fn may_start(&self, origin: SubmissionOrigin) -> bool {
        if !is_client(origin) {
            return self.sources.may_start(&origin);
        }
        self.clients.of(&origin) < SOURCE_SHARE_NS
            && self
                .clients
                .amounts()
                .map(|debt| debt.clamp(TOKEN_NS, SOURCE_SHARE_NS))
                .sum::<u64>()
                < BURST_NS
    }

    /// Charge `tokens` to `origin`.
    fn owe(&mut self, origin: SubmissionOrigin, tokens: u32) {
        if is_client(origin) {
            self.clients.add(origin, tokens);
            self.sources.owe(SubmissionOrigin::Remote, tokens);
        } else {
            self.sources.owe(origin, tokens);
        }
    }

    /// Take back a charge of `tokens` for work that was never done.
    fn refund(&mut self, origin: SubmissionOrigin, tokens: u32) {
        let charged = u64::from(tokens).saturating_mul(TOKEN_NS);
        if is_client(origin) {
            // The clients together owe the sum of what each of them owes.
            let forgiven = self.clients.forgive(&origin, charged);
            self.sources.forgive(&SubmissionOrigin::Remote, forgiven);
        } else {
            self.sources.forgive(&origin, charged);
        }
    }
}

/// Ed25519 checks that one token pays for: at most 1,024 validators sign one TON block, and one
/// Ethereum update costs about as many key decodings.
const ED25519_CHECKS_PER_TOKEN: u32 = 1_024;

/// Tokens for one frame: one for each aggregate signature or signed TON block, and at least one.
fn tokens(work: &SccpVerifierWorkV1) -> u32 {
    work.ethereum_light_client_updates
        .saturating_add(work.bls_vote_attestations)
        .saturating_add(
            work.ed25519_signature_checks
                .div_ceil(ED25519_CHECKS_PER_TOKEN),
        )
        .max(1)
}

/// The limits of one submission.
pub(super) struct LightClientAdmission<'queue> {
    queue: &'queue Queue,
    proof: &'queue mut ProofCharge,
    /// The bucket let this submission start. Later frames of a self-claim only add to its cost,
    /// because a claim that stops halfway wastes the work already done.
    started: bool,
    /// What the last frame was charged, until a refund takes it back.
    charged: u32,
    refused: Option<Error>,
}

impl<'queue> LightClientAdmission<'queue> {
    pub(super) const fn new(queue: &'queue Queue, proof: &'queue mut ProofCharge) -> Self {
        Self {
            queue,
            proof,
            started: false,
            charged: 0,
            refused: None,
        }
    }

    /// The limit that ended pre-verification, if one did.
    pub(super) fn into_refusal(self) -> Option<Error> {
        self.refused
    }

    fn refuse(&mut self, error: Error) -> SccpAdmissionRejectV1 {
        let reject = SccpAdmissionRejectV1::new(error.to_string());
        self.refused = Some(error);
        reject
    }
}

impl LightClientIngress for LightClientAdmission<'_> {
    fn claim(&mut self, keys: &SccpAdmissionKeysV1) -> Result<(), SccpAdmissionRejectV1> {
        // The claim itself is made under the queue's mutation lock, which checks again.
        let held = self.queue.pending_sccp_exempt.lock().validate_keys(keys);
        held.map_err(|error| self.refuse(Queue::sccp_pending_claim_error(error)))
    }

    fn verify(&mut self, work: &SccpVerifierWorkV1) -> Result<(), SccpAdmissionRejectV1> {
        let origin = self.proof.origin();
        if origin == SubmissionOrigin::LocalKeeper {
            return Ok(());
        }
        // No lock spans the verification: the cost is charged before it starts.
        let mut bucket = self.queue.light_client_ingress.lock();
        let now = Instant::now();
        bucket.refill(now);
        if !self.started && !bucket.may_start(origin) {
            return Err(self.refuse(Error::SccpForgeryIngress(
                ForgeryIngressError::LightClientRateLimited,
            )));
        }
        // Reserve the configured per-source allowance before taking shared capacity.
        // Neither limit charges a submission that the other refuses.
        if let Err(reject) = self.queue.charge_sccp_proof(self.proof, work, now) {
            self.refused = Some(Error::Full);
            return Err(reject);
        }
        self.started = true;
        self.charged = tokens(work);
        bucket.owe(origin, self.charged);
        Ok(())
    }

    fn unused(&mut self) {
        let charged = core::mem::take(&mut self.charged);
        self.queue
            .light_client_ingress
            .lock()
            .refund(self.proof.origin(), charged);
        self.queue
            .refund_unused_sccp_frame(self.proof, Instant::now());
    }
}

#[cfg(test)]
mod tests;
