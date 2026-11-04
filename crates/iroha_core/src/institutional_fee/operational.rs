//! Exact current registration for ordinary operational review, independent of fee eligibility.
use crate::{
    execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error},
    state::WorldReadOnly,
};
use iroha_data_model::{
    account::AccountId,
    institutional_fee::InstitutionalFeeProposalV1,
    institutional_fee_projection::MAX_INSTITUTIONAL_MULTISIG_SPEC_BYTES_V1,
    isi::{InstructionBox, institutional_fee::CancelInstitutionalPaymentV1},
};

use iroha_executor_data_model::isi::multisig::MultisigProposalId;

/// Read the exact current registered native controller without consulting selector, pricing,
/// retail enrollment, proposal deadline or mutable admission restrictions.
/// # Errors
/// Invalid registration, native resource deferral or an oversized spec for this bounded corridor.
pub fn operational_registered_spec(
    world: &impl WorldReadOnly,
    account: &AccountId,
) -> Result<Option<Vec<u8>>, ExecutionAttemptError<String>> {
    let Some(state) =
        crate::smartcontracts::isi::multisig::read_registered_account_state(world, account)
            .map_err(|e| e.map_rejection(|e| e.to_string()))?
    else {
        return Ok(None);
    };
    let length = norito::core::encoded_frame_len(&state.spec)
        .map_err(|e| ExecutionAttemptError::Rejected(e.to_string()))?;
    if length > MAX_INSTITUTIONAL_MULTISIG_SPEC_BYTES_V1 {
        return Err(ExecutionAttemptError::Rejected(
            "current multisig spec exceeds bounded operational review".into(),
        ));
    }
    norito::core::classify_decode_attempt(|| norito::encode_canonical(&state.spec))
        .map(Some)
        .map_err(|original| {
            canonical_decode_attempt_error(original, |error| error.into_error().to_string())
        })
}

/// Read one exact cancellation wrapper through the native multisig point lookup.
/// It remains an ordinary observation, including after its signing lifetime has elapsed.
/// # Errors
/// Oversized/deferred/malformed native state or a wrapper targeting any other operation.
pub fn operational_cancellation_original(
    world: &impl WorldReadOnly,
    original: &InstitutionalFeeProposalV1,
    wrapper_id: &MultisigProposalId,
) -> Result<Option<Vec<u8>>, ExecutionAttemptError<String>> {
    const MAX_BYTES: usize = 64 * 1024;
    let Some(wrapper) = crate::smartcontracts::isi::multisig::read_proposal_value_bounded(
        world,
        &original.terms.account_id,
        wrapper_id,
        MAX_BYTES,
    )
    .map_err(|e| e.map_rejection(|e| e.to_string()))?
    else {
        return Ok(None);
    };
    let sole: InstructionBox = CancelInstitutionalPaymentV1 {
        account_id: original.terms.account_id.clone(),
        proposal_id: original.proposal_id,
        terms_hash: original.terms_hash,
    }
    .into();
    if wrapper.network_id != original.terms.network_id || wrapper.instructions != vec![sole] {
        return Err(ExecutionAttemptError::Rejected(
            "native wrapper does not cancel the exact institutional original".into(),
        ));
    }
    let length = norito::core::encoded_frame_len(&wrapper)
        .map_err(|e| ExecutionAttemptError::Rejected(e.to_string()))?;
    if length > MAX_BYTES {
        return Err(ExecutionAttemptError::Rejected(
            "native wrapper frame exceeds operational bound".into(),
        ));
    }
    norito::core::classify_decode_attempt(|| norito::encode_canonical(&wrapper))
        .map(Some)
        .map_err(|original| {
            canonical_decode_attempt_error(original, |error| error.into_error().to_string())
        })
}

#[cfg(test)]
mod tests {
    #[test]
    fn retained_pending_registration_is_exact_without_fresh_quote() {
        crate::institutional_fee::with_pending_original(|stx, original| {
            assert_eq!(
                super::operational_registered_spec(&stx.world, &original.terms.account_id)
                    .unwrap()
                    .unwrap(),
                original.original_multisig_spec
            );
        });
    }
}
