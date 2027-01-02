//! Proposer pacing of source-chain verification (`specs/sccp.md` §4.12.1 step 5).
//!
//! Execution refuses a verifier call that would take the block over a `[zk.sccp]` limit, and a
//! refused transaction is still committed as a failure. A proposer therefore leaves the
//! transactions that no longer fit in the queue for the next block, instead of letting a
//! genuine claim fail because others were ahead of it. A share of every block is kept for
//! keeper advances. Otherwise anyone who pays for proofs could fill the blocks and let a light
//! client age out of its window. This is local packing policy: it never decides whether a
//! received block is valid.

use iroha_allocation::AllocationBudget;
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
    transaction::TransactionEntrypoint,
};
use iroha_sccp::light_client::{
    SccpVerifierWorkV1,
    prepared::{PreparedLcEvidencePairV1, PreparedLcFrameV1, SccpLcAttemptErrorV1},
};

use super::{
    admission::{SccpAdmissionRejectV1, SccpExemptClassV1},
    light_clients::exceeded_verifier_limit,
};

/// The verifier work of the transactions one proposal has selected.
pub struct SccpVerifierBudgetV1<'a> {
    limits: &'a VerifierLimits,
    budget: AllocationBudget,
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
    /// work cannot pass it for ever and one pass decodes at most one frame in vain.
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
    pub fn new(limits: &'a VerifierLimits, budget: AllocationBudget) -> Self {
        Self {
            limits,
            budget,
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
            let work = match call.work(self.limits, &self.budget) {
                Ok(work) => work,
                // Local capacity can return, so the transaction stays queued. A malformed
                // frame fails at execution and pays for it.
                Err(error) => {
                    return SccpAdmissionRejectV1::from_attempt(error)
                        .deferred
                        .is_none();
                }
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

/// One verifier call that a signed instruction makes.
enum Call<'a> {
    Advance(&'a [u8]),
    Proof(&'a [u8]),
    Evidence(&'a [u8], &'a [u8]),
}

impl Call<'_> {
    fn frame_bytes(&self) -> u64 {
        let bytes = match self {
            Self::Advance(frame) | Self::Proof(frame) => frame.len(),
            Self::Evidence(a, b) => a.len().saturating_add(b.len()),
        };
        u64::try_from(bytes).unwrap_or(u64::MAX)
    }

    fn work(
        &self,
        limits: &VerifierLimits,
        budget: &AllocationBudget,
    ) -> Result<SccpVerifierWorkV1, SccpLcAttemptErrorV1> {
        let maximum = usize::try_from(limits.max_proof_bytes_per_proof.get()).unwrap_or(usize::MAX);
        match self {
            Self::Advance(frame) => {
                PreparedLcFrameV1::advance(frame, maximum, budget).map(|frame| frame.work())
            }
            Self::Proof(frame) => {
                PreparedLcFrameV1::proof(frame, maximum, budget).map(|frame| frame.work())
            }
            Self::Evidence(a, b) => PreparedLcEvidencePairV1::new(a, b, maximum, budget)?.work(),
        }
    }
}

/// The verifier calls that `transaction`'s authority signed directly. Contract calls are not
/// foreseen here; execution still bounds them.
fn calls(transaction: &TransactionEntrypoint) -> impl Iterator<Item = Call<'_>> {
    signed_instructions(transaction).filter_map(call)
}

/// The instructions that the authority of `transaction` signed directly, also in a batch.
pub(crate) fn signed_instructions(
    transaction: &TransactionEntrypoint,
) -> impl Iterator<Item = &InstructionBox> {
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
}

/// Whether `class` is the exempt class whose share of every block is kept.
pub(crate) fn is_keeper_advance(class: Option<SccpExemptClassV1>) -> bool {
    matches!(class, Some(SccpExemptClassV1::KeeperAdvance { .. }))
}

/// Whether executing `transaction` verifies source-chain data that its authority signed directly.
pub(crate) fn verifies(transaction: &TransactionEntrypoint) -> bool {
    calls(transaction).next().is_some()
}

/// The work of each verifier call of `transaction`, before anything is verified.
///
/// A frame that `limits` or `budget` refuses asks for no check, because no verifier gets past
/// decoding it here. Its bytes still count.
pub(crate) fn signed_work<'a>(
    transaction: &'a TransactionEntrypoint,
    limits: &'a VerifierLimits,
    budget: &'a AllocationBudget,
) -> impl Iterator<Item = SccpVerifierWorkV1> + 'a {
    calls(transaction).map(move |call| {
        call.work(limits, budget)
            .unwrap_or_else(|_| SccpVerifierWorkV1 {
                proof_bytes: call.frame_bytes(),
                ..SccpVerifierWorkV1::default()
            })
    })
}

fn call(instruction: &InstructionBox) -> Option<Call<'_>> {
    fn as_type<T: iroha_data_model::isi::Instruction>(instruction: &InstructionBox) -> Option<&T> {
        instruction.as_any().downcast_ref::<T>()
    }
    if let Some(advance) = as_type::<AdvanceSccpLightClientV1>(instruction) {
        return Some(Call::Advance(advance.advance.as_bytes()));
    }
    if let Some(submit) = as_type::<SubmitSccpInboundMessageV1>(instruction) {
        return Some(Call::Proof(submit.proof.as_bytes()));
    }
    if let Some(void) = as_type::<SubmitSccpOutboundVoidV1>(instruction) {
        return Some(Call::Proof(void.proof.as_bytes()));
    }
    if let Some(rotation) = as_type::<ProveSccpRotationV1>(instruction) {
        return Some(Call::Proof(rotation.proof.as_bytes()));
    }
    if let Some(mint) = as_type::<ProveSccpForgedMintV1>(instruction) {
        return Some(Call::Proof(mint.proof.source.as_bytes()));
    }
    as_type::<ReportSccpLightClientEquivocationV1>(instruction)
        .map(|report| Call::Evidence(report.a.as_bytes(), report.b.as_bytes()))
}

#[cfg(test)]
mod tests;
