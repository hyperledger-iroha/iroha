//! Proposer pacing of source-chain verification (`specs/sccp.md` §4.12.1 step 5).
//!
//! Execution refuses a verifier call that would take the block over a `[zk.sccp]` limit, and a
//! refused transaction is still committed as a failure. A proposer therefore leaves the
//! transactions that no longer fit in the queue for the next block, instead of letting a
//! genuine claim fail because others were ahead of it. A share of every block is kept for
//! keeper advances. Otherwise anyone who pays for proofs could fill the blocks and let a light
//! client age out of its window. This is local packing policy: it never decides whether a
//! received block is valid.

use iroha_config::parameters::actual::Sccp as VerifierLimits;
use iroha_data_model::{
    isi::{
        InstructionBox,
        sccp::{
            AdvanceSccpLightClientV1, ProveSccpForgedMintV1, ProveSccpRotationV1,
            ReportSccpLightClientEquivocationV1, SubmitSccpInboundMessageV1,
            SubmitSccpOutboundVoidV1,
        },
    },
    sccp::{
        inbound::SccpSourceProofBytesV1,
        light_client::{SccpLcAdvanceBytesV1, SccpLcEvidenceBytesV1},
    },
    transaction::TransactionEntrypoint,
};
use iroha_sccp::light_client::{SccpVerifierWorkV1, frame_work};

use super::{admission::SccpExemptClassV1, light_clients::exceeded_verifier_limit};

/// The verifier work of the transactions one proposal has selected.
pub struct SccpVerifierBudgetV1<'a> {
    limits: &'a VerifierLimits,
    /// Everything selected, against the block limits.
    all: Share,
    /// What is no keeper advance, against the block limits less the kept share.
    ordinary: Share,
}

/// A part of the block's verifier work.
struct Share {
    limits: VerifierLimits,
    selected: SccpVerifierWorkV1,
    /// A transaction was left for the next block. Later ones wait behind it, so that smaller
    /// work cannot pass it for ever.
    full: bool,
}

impl Share {
    fn new(limits: VerifierLimits) -> Self {
        Self {
            limits,
            selected: SccpVerifierWorkV1::default(),
            full: false,
        }
    }

    /// The selected work together with `own`, if it fits.
    fn with(&self, own: &SccpVerifierWorkV1) -> Option<SccpVerifierWorkV1> {
        let one = SccpVerifierWorkV1::default();
        self.selected
            .checked_add(own)
            .filter(|sum| exceeded_verifier_limit(&self.limits, &one, own, sum).is_none())
    }
}

/// `limits` with block limits that leave room for one transaction of keeper advances, but always
/// admit one transaction of any other kind. Advances carry no source event proofs.
fn ordinary_limits(limits: &VerifierLimits) -> VerifierLimits {
    macro_rules! keep {
        ($($block:ident - $transaction:ident),* $(,)?) => {
            VerifierLimits {
                $($block: {
                    let one = limits.$transaction.min(limits.$block);
                    let rest = limits.$block.get() - one.get();
                    one.max(rest.try_into().unwrap_or(one))
                },)*
                ..*limits
            }
        };
    }
    keep!(
        max_proof_bytes_per_block - max_proof_bytes_per_transaction,
        max_native_headers_per_block - max_native_headers_per_transaction,
        max_native_header_bytes_per_block - max_native_header_bytes_per_transaction,
        max_ethereum_light_client_updates_per_block
            - max_ethereum_light_client_updates_per_transaction,
        max_bls_vote_attestations_per_block - max_bls_vote_attestations_per_transaction,
        max_ed25519_signature_checks_per_block - max_ed25519_signature_checks_per_transaction,
    )
}

impl<'a> SccpVerifierBudgetV1<'a> {
    /// Start one selection pass under the committed `limits`.
    #[must_use]
    pub fn new(limits: &'a VerifierLimits) -> Self {
        Self {
            limits,
            all: Share::new(*limits),
            ordinary: Share::new(ordinary_limits(limits)),
        }
    }

    /// Whether `transaction` of exempt class `class` fits the block beside those already
    /// selected, taking its share if it does. A transaction without source-chain verification
    /// always fits, and so does one that no block could execute: it fails for its own reason
    /// and must not wait for ever.
    pub fn admit(
        &mut self,
        transaction: &TransactionEntrypoint,
        class: Option<SccpExemptClassV1>,
    ) -> bool {
        let mut calls = calls(transaction).peekable();
        if calls.peek().is_none() {
            return true;
        }
        let ordinary = !is_keeper_advance(class);
        let waiting = if ordinary { &self.ordinary } else { &self.all };
        if waiting.full {
            return false;
        }
        let mut own = SccpVerifierWorkV1::default();
        for call in calls {
            let Some(work) = call.work() else {
                return true;
            };
            match own.checked_add(&work) {
                Some(sum) if exceeded_verifier_limit(self.limits, &work, &sum, &sum).is_none() => {
                    own = sum;
                }
                _ => return true,
            }
        }
        let all = self.all.with(&own);
        if !ordinary {
            match all {
                Some(sum) => self.all.selected = sum,
                None => self.all.full = true,
            }
            return all.is_some();
        }
        match (all, self.ordinary.with(&own)) {
            (Some(all), Some(ordinary)) => {
                self.all.selected = all;
                self.ordinary.selected = ordinary;
                true
            }
            _ => {
                self.ordinary.full = true;
                false
            }
        }
    }
}

/// Whether `class` is the exempt class whose share of every block is kept.
pub(crate) fn is_keeper_advance(class: Option<SccpExemptClassV1>) -> bool {
    matches!(class, Some(SccpExemptClassV1::KeeperAdvance { .. }))
}

/// Whether executing `transaction` verifies source-chain data.
pub(crate) fn verifies(transaction: &TransactionEntrypoint) -> bool {
    calls(transaction).next().is_some()
}

/// The work of each verifier call that `transaction` signs, read from its frames alone.
pub(crate) fn signed_work(
    transaction: &TransactionEntrypoint,
) -> impl Iterator<Item = SccpVerifierWorkV1> {
    calls(transaction).filter_map(|call| call.work())
}

/// One verifier call that a signed instruction makes.
enum Call<'a> {
    Advance(&'a SccpLcAdvanceBytesV1),
    Proof(&'a SccpSourceProofBytesV1),
    Evidence(&'a SccpLcEvidenceBytesV1, &'a SccpLcEvidenceBytesV1),
}

impl Call<'_> {
    /// The work that the signed frames ask for, or `None` if it cannot be summed.
    fn work(&self) -> Option<SccpVerifierWorkV1> {
        match self {
            Self::Advance(frame) => Some(frame_work::advance(frame)),
            Self::Proof(frame) => Some(frame_work::source_proof(frame)),
            Self::Evidence(a, b) => frame_work::evidence(a).checked_add(&frame_work::evidence(b)),
        }
    }
}

/// The verifier calls of the instructions that `transaction` signs, alone or in a batch.
/// Contract calls are not foreseen here; execution still bounds them.
fn calls(transaction: &TransactionEntrypoint) -> impl Iterator<Item = Call<'_>> {
    let signed = match transaction {
        TransactionEntrypoint::External(signed) => Some(signed),
        TransactionEntrypoint::SealedReveal(reveal) => Some(reveal.signed_transaction()),
        TransactionEntrypoint::SealedCommitment(_) | TransactionEntrypoint::AnonymousBallot(_) => {
            None
        }
    };
    signed
        .into_iter()
        .flat_map(|signed| signed.instructions().explicit_instructions())
        .filter_map(call)
}

fn call(instruction: &InstructionBox) -> Option<Call<'_>> {
    fn as_type<T: iroha_data_model::isi::Instruction>(instruction: &InstructionBox) -> Option<&T> {
        instruction.as_any().downcast_ref::<T>()
    }
    if let Some(advance) = as_type::<AdvanceSccpLightClientV1>(instruction) {
        return Some(Call::Advance(&advance.advance));
    }
    if let Some(submit) = as_type::<SubmitSccpInboundMessageV1>(instruction) {
        return Some(Call::Proof(&submit.proof));
    }
    if let Some(void) = as_type::<SubmitSccpOutboundVoidV1>(instruction) {
        return Some(Call::Proof(&void.proof));
    }
    if let Some(rotation) = as_type::<ProveSccpRotationV1>(instruction) {
        return Some(Call::Proof(&rotation.proof));
    }
    if let Some(mint) = as_type::<ProveSccpForgedMintV1>(instruction) {
        return Some(Call::Proof(&mint.proof.source));
    }
    as_type::<ReportSccpLightClientEquivocationV1>(instruction)
        .map(|report| Call::Evidence(&report.a, &report.b))
}

#[cfg(test)]
mod tests;
