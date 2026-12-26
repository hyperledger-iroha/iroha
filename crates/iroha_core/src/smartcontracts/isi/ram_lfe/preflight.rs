//! Public checks for a fresh canonical RAM-LFE receipt and a retail phone claim.
//!
//! These checks neither authenticate an execution or opening nor authorize a write.
//! They produce inputs for the proof verifier. An evaluator could commit to arbitrary
//! output bytes and pass every public check here.
//!
//! TODO(R.2/R.3/R.4/R.8/R.12): implement the committed view and consume these inputs
//! in the same transaction as proof verification, replay recording and charging.
//! Until the private relations are registered, Core rejects proof-mode transactions.

use iroha_crypto::{PhoneControlError, RamLfeError, RamLfeFunctionIdV1, RamLfePolicyV1};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    phone_control::{
        PhoneControlAdmissionV1, PhoneControlChallengeIdV1, PhoneControlContextV1,
        PhoneControlEvidenceV1, PhoneControlProviderPolicyV1,
    },
    ram_lfe::{
        RamLfeExecutionContextV1, RamLfeOpeningCommitmentV1, RamLfeOpeningV1, RamLfeProgramId,
        RamLfeReceiptCommitmentV1, RamLfeReceiptV1, RamLfeReplayDomainV1, RamLfeRequestV1,
    },
};

/// Read-only authority for one transaction on a single network.
///
/// All lookups use the same State snapshot, including the effects of earlier
/// transactions in this block. Values must never be sourced from proof bytes.
pub trait RequestView {
    /// Genesis-derived deployment identity.
    fn network(&self) -> &NetworkId;
    /// Consensus timestamp of the admitting block.
    fn now_ms(&self) -> u64;
    /// Authenticated transaction authority.
    fn authority(&self) -> &AccountId;
    /// Complete, active policy registered under this program ID.
    fn policy(&self, program: &RamLfeProgramId) -> Option<&RamLfePolicyV1>;
    /// Whether this network has consumed this program, replay domain and nonce.
    fn consumed(&self, context: &RamLfeExecutionContextV1) -> bool;
    /// Lifetime count across registrations, key rotations and replay domains.
    fn receipts(&self, function: &RamLfeFunctionIdV1) -> u64;
    /// Lifetime count for one beneficiary of that same function.
    fn openings(&self, function: &RamLfeFunctionIdV1, beneficiary: &AccountId) -> u32;
    /// Provider registry of the active PhoneE164 namespace bound to this program.
    fn phone_providers(&self, program: &RamLfeProgramId) -> Option<&PhoneControlProviderPolicyV1>;
    /// Expiry stored for a consumed challenge on this network.
    fn challenge_expiry(&self, challenge: &PhoneControlChallengeIdV1) -> Option<u64>;
    /// Applicable opening, key and policy expiries in the original request's lease.
    fn expiry_bounds_ms(&self, context: &RamLfeExecutionContextV1) -> &[u64];
}

/// Failure before verification of the private relations.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The request targets another network or operation.
    #[error("RAM-LFE request network or replay domain mismatch")]
    WrongContext,
    /// The named program has no active policy for this operation.
    #[error("RAM-LFE program or provider policy is unavailable for this operation")]
    MissingPolicy,
    /// This nonce already identifies an accepted receipt.
    #[error("RAM-LFE execution context already consumed")]
    Replay,
    /// A receipt, opening or lifetime query limit failed validation.
    #[error(transparent)]
    Statement(#[from] RamLfeError),
    /// Provider authority, credential, challenge or binding validity failed.
    #[error(transparent)]
    Phone(#[from] PhoneControlError),
}

/// Execution statement and prospective lifetime count awaiting proof verification.
#[derive(Clone, Copy, Debug)]
pub struct PendingReceipt {
    /// Identity shared by all registrations of this function.
    pub function: RamLfeFunctionIdV1,
    /// Complete receipt the execution proof must bind.
    pub receipt: RamLfeReceiptCommitmentV1,
    /// Lifetime receipt count if this transaction succeeds.
    pub next_receipts: u64,
}

/// Paired receipt and opening awaiting execution, opening, phone and PRF proofs.
#[derive(Clone, Copy, Debug)]
pub struct PendingPhoneClaim {
    /// Public inputs for the execution proof.
    pub execution: PendingReceipt,
    /// Opening statement for exactly this receipt.
    pub opening: RamLfeOpeningCommitmentV1,
    /// Provider-authenticated number commitment for the private input relation.
    pub control: PhoneControlAdmissionV1,
    /// Lifetime opening count for the authenticated beneficiary upon success.
    pub next_openings: u32,
    /// Exclusive end of the consumed challenge's retention interval.
    pub challenge_expires_at_ms: u64,
    /// Earliest expiry for this binding, including renewals.
    pub binding_expires_at_ms: u64,
}

fn fresh_receipt<'a>(
    view: &'a impl RequestView,
    request: &RamLfeRequestV1,
    receipt: &RamLfeReceiptV1,
    domain: RamLfeReplayDomainV1,
) -> Result<(&'a RamLfePolicyV1, PendingReceipt), Error> {
    let context = &request.context;
    if &context.network != view.network() || context.replay.domain != domain {
        return Err(Error::WrongContext);
    }
    let policy = view
        .policy(&context.program_id)
        .ok_or(Error::MissingPolicy)?;
    receipt.verify_request(policy, request, view.now_ms())?;
    if view.consumed(context) {
        return Err(Error::Replay);
    }
    let function = policy.function.id()?;
    let next_receipts = policy
        .function
        .query_limit
        .charge_receipt(view.receipts(&function))?;
    Ok((
        policy,
        PendingReceipt {
            function,
            receipt: receipt.commitment()?,
            next_receipts,
        },
    ))
}

/// Check a general execution receipt against the independently authenticated request.
///
/// # Errors
/// Rejects a missing policy, mismatch, expiry, replay or exhausted function.
pub fn execution(
    view: &impl RequestView,
    request: &RamLfeRequestV1,
    receipt: &RamLfeReceiptV1,
) -> Result<PendingReceipt, Error> {
    let (_, pending) = fresh_receipt(view, request, receipt, RamLfeReplayDomainV1::Execution)?;
    Ok(pending)
}

/// Check a retail claim that submits a fresh receipt and its one opening together.
///
/// The request must come from the original authenticated submission. The opening
/// requester is the current transaction's authority.
///
/// # Errors
/// Rejects a mismatched policy, request or opening, exhausted limits, a replay,
/// invalid provider evidence or any expired bound.
pub fn phone_claim(
    view: &impl RequestView,
    request: &RamLfeRequestV1,
    receipt: &RamLfeReceiptV1,
    opening: &RamLfeOpeningV1,
    evidence: &PhoneControlEvidenceV1,
) -> Result<PendingPhoneClaim, Error> {
    let (policy, execution) = fresh_receipt(
        view,
        request,
        receipt,
        RamLfeReplayDomainV1::IdentifierClaim,
    )?;
    let program = &request.context.program_id;
    let providers = view
        .phone_providers(program)
        .filter(|p| {
            program.name.as_ref() == "phone_retail" && p.identifier_policy.is_phone_retail()
        })
        .ok_or(Error::MissingPolicy)?;
    opening.verify_request(policy, receipt, view.authority())?;
    let next_openings = policy
        .function
        .query_limit
        .charge_opening(view.openings(&execution.function, view.authority()))?;

    let context = PhoneControlContextV1 {
        network: *view.network(),
        identifier_policy: providers.identifier_policy.clone(),
        policy: policy.commitment()?,
        beneficiary: view.authority().clone(),
    };
    context.verify_receipt(receipt, program)?;
    let control = evidence.verify(providers, &context, view.now_ms())?;
    let challenge_expires_at_ms =
        control.consume_challenge(view.challenge_expiry(control.challenge()))?;
    let binding_expires_at_ms = control
        .earliest_expiry_ms(view.expiry_bounds_ms(&request.context))?
        .min(receipt.expires_at_ms);
    Ok(PendingPhoneClaim {
        execution,
        opening: opening.commitment()?,
        control,
        next_openings,
        challenge_expires_at_ms,
        binding_expires_at_ms,
    })
}

#[cfg(test)]
mod tests;
