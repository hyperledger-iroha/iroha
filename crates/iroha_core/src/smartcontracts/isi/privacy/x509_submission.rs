//! Refusal of X.509 certificate presentations, which have no native verifier.
//!
//! The instruction stays in the governed catalog, so its handler still checks the original
//! signed attachment and then returns the selected implementation's exact refusal. No State
//! is read or written for the presentation itself.

use super::*;
use crate::executor::attachment_custody::x509::X509Binding;
use iroha_core_privacy::privacy_dispatch::{
    PrivacyRoleLimitationV1, PrivacyUnsupportedOperationV1,
};
use iroha_data_model::isi::privacy::SubmitPrivacyZkX509CertificateV1;

/// Refuse an already-authorized request after checking its original signed attachment binding.
///
/// # Errors
/// Returns the binding failure, or the refusal of the X.509 protocol. It never succeeds.
pub fn execute_x509_submission(
    request: &SubmitPrivacyZkX509CertificateV1,
    binding: &X509Binding,
    proof: &[u8],
    authority: &AccountId,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    binding.require_original_execution(request, proof, authority, state_transaction)?;
    resolve_admitted_privacy_protocol_v1(
        &state_transaction.world.privacy_protocol_policies,
        PrivacyRuntimeProtocolIdV1::IrohaZkX509StarkP256V1,
        state_transaction.block_height(),
    )
    .map_err(|error| invalid_privacy_parameter(error.to_string()))?;
    // Admission has no X.509 profile to select. Refuse here as well, so that adding one
    // cannot turn this handler into an acceptance.
    Err(
        state_transaction.attempt_error_to_instruction_error(privacy_verification_error(
            PrivacyVerificationErrorV1::UnsupportedOperation(Box::new(
                PrivacyUnsupportedOperationV1::new(
                    PrivacyActionRoleV1::ZkX509CertificatePresentation,
                    PrivacyRoleLimitationV1::ZkX509JointSecurityReductionIncomplete,
                ),
            )),
        )),
    )
}

impl Execute for SubmitPrivacyZkX509CertificateV1 {
    fn execute(
        self,
        _authority: &AccountId,
        _state: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        Err(invalid_privacy_parameter(
            "X.509 request requires its original signed attachment owner",
        ))
    }
}
