//! Governed audit of a priced payment before its committee signs Prepare.
//!
//! The ordinary approval signature covers the priced bundle identifier and
//! the exact local proof, statement, delta, capsule and committee. The APZ1
//! opening check uses the priced intent, including the order and predecessor.
//! Availability certification and proof verification remain committee duties.

use iroha_data_model::{
    account::AccountId,
    nexus::{
        ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PRIVATE_SETTLEMENT_MAX_PROOF_BYTES_V1,
        PricedPrivateSettlementV1, PrivateSettlementAuditAadV1,
        PrivateSettlementAuditApprovalBodyV1, PrivateSettlementAuditApprovalV1,
        PrivateSettlementAuditCapsuleV1, PrivateSettlementAuditPlaintextV1,
        PrivateSettlementAuditPolicyV1, PrivateSettlementCommitteeAuthorityV1,
        PrivateSettlementPoolGovernanceProjectionV1, PrivateSettlementPoolGovernanceV1,
        private_settlement_proof_digest_v1, private_settlement_sidecar_material_digest_v1,
        validate_private_settlement_authority_cryptography_v1,
    },
};

use super::committee::{PricedLocalLegV1, check_shared_statement_v1, slot_zero_of_v1};
use crate::{
    privacy_engines::atomic_private_settlement::validate_priced_audit_openings_v1,
    private_settlement::{
        PrivateSettlementAuditorApprovalErrorV1 as Error,
        PrivateSettlementAuditorCredentialProviderV1,
        state::PrivateSettlementPoolGovernanceExtV1 as _,
    },
};

/// Derive the same approval body at the auditor and at the committee.
///
/// Both callers check the capsule against the governed policy and authenticate
/// the authority. Here we bind their exact bytes to the note-funded payment.
pub(crate) fn priced_approval_body_v1(
    local: &PricedLocalLegV1,
    capsule: &PrivateSettlementAuditCapsuleV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    auditor_id: &AccountId,
) -> Result<PrivateSettlementAuditApprovalBodyV1, Error> {
    let statement = &local.statement;
    if statement.account_funding.is_some()
        || local.apz_proof.is_empty()
        || local.apz_proof.len() > PRIVATE_SETTLEMENT_MAX_PROOF_BYTES_V1
        || authority.route != statement.route
    {
        return Err(Error::InvalidView);
    }
    local
        .delta
        .validate_against(statement)
        .map_err(|_| Error::InvalidView)?;
    let authority_digest = authority.digest().map_err(|_| Error::InvalidView)?;
    let aad = PrivateSettlementAuditAadV1 {
        network_id: statement.network_id,
        bundle_id: statement.bundle_id,
        leg_ordinal: statement.leg_ordinal,
        route: statement.route,
        authority_digest,
        authority_context_height: statement.authority_context_height,
        audit_policy_digest: statement.audit_policy_digest,
        audit_key_epoch: statement.audit_key_epoch,
        plaintext_commitment: statement.audit_plaintext_commitment,
    };
    if capsule.aad != aad
        || capsule.digest().map_err(|_| Error::InvalidView)? != statement.audit_capsule_digest
        || private_settlement_proof_digest_v1(&local.apz_proof) != local.delta.proof_digest
    {
        return Err(Error::InvalidView);
    }
    Ok(PrivateSettlementAuditApprovalBodyV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: statement.network_id,
        bundle_id: statement.bundle_id,
        leg_ordinal: statement.leg_ordinal,
        route: statement.route,
        auditor_id: auditor_id.clone(),
        audit_policy_digest: statement.audit_policy_digest,
        audit_key_epoch: statement.audit_key_epoch,
        statement_digest: local.delta.statement_digest,
        proof_digest: local.delta.proof_digest,
        capsule_digest: statement.audit_capsule_digest,
        delta_digest: local.delta.digest().map_err(|_| Error::InvalidView)?,
        anchor_root: statement.anchor_root,
        authority_digest,
        authority_context_height: statement.authority_context_height,
        expiry_height: statement.expiry_height,
    })
}

/// Open one priced payment, apply local policy and sign its exact approval.
///
/// The caller supplies the committed pool projection and committee at the
/// authority context. The evaluator may inspect the validated plaintext only
/// during this call and must keep the opened material confidential. The
/// committee checks availability and requires its own verification of both
/// proofs before it signs Prepare.
///
/// # Errors
///
/// Returns a redacted error for any invalid public or restricted binding,
/// stale policy, credential mismatch, policy refusal or signature failure.
#[allow(clippy::too_many_arguments)]
pub fn approve_priced_leg_v1<P: PrivateSettlementAuditorCredentialProviderV1 + ?Sized>(
    manifest: &PricedPrivateSettlementV1,
    local: &PricedLocalLegV1,
    capsule: &PrivateSettlementAuditCapsuleV1,
    policy: &PrivateSettlementAuditPolicyV1,
    governance: &PrivateSettlementPoolGovernanceProjectionV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    auditor_id: &AccountId,
    provider: &P,
    evaluator: impl FnOnce(&PrivateSettlementAuditPlaintextV1) -> bool,
    height: u64,
) -> Result<PrivateSettlementAuditApprovalV1, Error> {
    manifest.validate().map_err(|_| Error::InvalidView)?;
    let statement = &local.statement;
    let index = usize::from(statement.leg_ordinal);
    check_shared_statement_v1(manifest, index, statement).map_err(|_| Error::InvalidView)?;
    let leg = manifest.legs.get(index).ok_or(Error::InvalidView)?;
    let slot = if statement.leg_ordinal == manifest.intent.swap.paying_ordinal {
        manifest.swap_statement.paying
    } else {
        manifest.swap_statement.delivering
    };
    #[expect(
        clippy::suspicious_operation_groupings,
        reason = "the first output of the local statement must match the selected swap slot"
    )]
    if slot_zero_of_v1(statement) != Some(slot)
        || governance.route != statement.route
        || governance.pool_id != statement.pool_id
        || governance.asset_binding_commitment != statement.asset_binding_commitment
    {
        return Err(Error::InvalidView);
    }
    governance
        .validate_against_policy_at(policy, statement.authority_context_height)
        .map_err(|_| Error::InvalidView)?;
    if !(statement.authority_context_height..=statement.expiry_height).contains(&height)
        || !governance.lifecycle.is_active_at(statement.expiry_height)
        || !policy.is_active_at(height)
    {
        return Err(Error::Stale);
    }
    validate_private_settlement_authority_cryptography_v1(authority)
        .map_err(|_| Error::InvalidView)?;
    capsule
        .validate_against(policy)
        .map_err(|_| Error::InvalidView)?;
    let body = priced_approval_body_v1(local, capsule, authority, auditor_id)?;
    if !policy.signing_keys_are_disjoint_from(authority)
        || leg.delta_digest != body.delta_digest
        || leg.payload_digest
            != private_settlement_sidecar_material_digest_v1(
                statement,
                &local.apz_proof,
                &local.delta,
                capsule,
            )
            .map_err(|_| Error::InvalidView)?
    {
        return Err(Error::InvalidView);
    }
    let auditor = policy
        .body
        .auditors
        .iter()
        .find(|entry| &entry.auditor_id == auditor_id)
        .ok_or(Error::UnauthorizedAuditor)?;
    if provider.approval_public_key() != &auditor.signing_key {
        return Err(Error::SigningKeyMismatch);
    }
    if !provider.supports_capsule_public_key(&auditor.encryption_key) {
        return Err(Error::CapsuleAuthenticationFailed);
    }
    let bytes = provider
        .open_capsule(capsule, policy, auditor_id)
        .map_err(|_| Error::CapsuleAuthenticationFailed)?;
    let plaintext = norito::decode_canonical::<PrivateSettlementAuditPlaintextV1>(bytes.as_slice())
        .map_err(|_| Error::InvalidPlaintext)?;
    validate_priced_audit_openings_v1(&manifest.intent, statement, &plaintext)
        .map_err(|_| Error::InvalidPlaintext)?;
    // Reconstruct the restricted mapping only inside the auditor. This checks
    // the asset and salt against the entire committed governance revision.
    let mapping = PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
        plaintext.route,
        plaintext.pool_id,
        plaintext.asset_definition_id.clone(),
        plaintext.asset_binding_salt,
        policy,
        governance.lifecycle,
    )
    .map_err(|_| Error::InvalidPlaintext)?;
    if mapping.governance_digest != governance.governance_digest
        || plaintext
            .policy_references
            .binary_search(&governance.governance_digest)
            .is_err()
    {
        return Err(Error::InvalidPlaintext);
    }
    if !evaluator(&plaintext) {
        return Err(Error::PolicyRejected);
    }
    let approval = PrivateSettlementAuditApprovalV1 {
        signature: provider
            .sign_approval(&body)
            .map_err(|_| Error::SigningFailed)?,
        body,
    };
    approval
        .verify(policy, height)
        .map_err(|_| Error::SigningFailed)?;
    Ok(approval)
}
