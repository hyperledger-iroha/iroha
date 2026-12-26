//! New wire identities for class-bound pool writes. No installed layout changes.

use super::*;
use crate::nexus::{
    PrivateSettlementAuditPolicyV1, PrivateSettlementCapsulePaddingV1,
    PrivateSettlementPaddedPoolGovernanceV1,
};

isi! {
    /// Activate a pool with the explicit padding class of its initial audit policy.
    #[derive(DeriveJsonSerialize, DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name = "iroha_data_model::isi::private_settlement::ActivatePaddedPrivateSettlementPoolV1")]
    pub struct ActivatePaddedPrivateSettlementPoolV1 {
        /// Public mapping, policy commitments and origin commitments.
        pub activation: ActivatePrivateSettlementPoolV1,
        /// Public class bound by the signed instruction.
        pub capsule_padding: PrivateSettlementCapsulePaddingV1,
    }
}

impl crate::seal::Instruction for ActivatePaddedPrivateSettlementPoolV1 {}

impl ActivatePaddedPrivateSettlementPoolV1 {
    /// Sole wire identity under the padding addition.
    pub const WIRE_ID: &'static str = "iroha.private_settlement.activate_padded_pool.v1";

    /// Publish the class of the authenticated restricted record.
    ///
    /// # Errors
    /// Invalid opening, conflicting policy or malformed origin commitments.
    pub fn from_restricted(
        record: &PrivateSettlementPaddedPoolGovernanceV1,
        policy: &PrivateSettlementAuditPolicyV1,
        initial_commitments: Vec<PrivacyCommitmentV1>,
    ) -> Result<Self, PrivateSettlementPoolActivationValidationErrorV1> {
        record.validate(policy).map_err(|_| {
            PrivateSettlementPoolActivationValidationErrorV1::InvalidRestrictedGovernance
        })?;
        Ok(Self {
            activation: ActivatePrivateSettlementPoolV1::from_restricted(
                &record.governance,
                initial_commitments,
            )?,
            capsule_padding: record.capsule_padding,
        })
    }
}

isi! {
    /// Rotate a pool to the explicit class of its replacement audit policy.
    #[derive(DeriveJsonSerialize, DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name = "iroha_data_model::isi::private_settlement::RotatePaddedPrivateSettlementPoolPolicyV1")]
    pub struct RotatePaddedPrivateSettlementPoolPolicyV1 {
        /// Expected predecessor digest and public replacement fields.
        pub rotation: RotatePrivateSettlementPoolPolicyV1,
        /// Public class bound by the signed instruction.
        pub capsule_padding: PrivateSettlementCapsulePaddingV1,
    }
}

impl crate::seal::Instruction for RotatePaddedPrivateSettlementPoolPolicyV1 {}

impl RotatePaddedPrivateSettlementPoolPolicyV1 {
    /// Sole wire identity under the padding addition.
    pub const WIRE_ID: &'static str = "iroha.private_settlement.rotate_padded_pool_policy.v1";

    /// Project the validated restricted replacement with its predecessor binding.
    ///
    /// # Errors
    /// Invalid opening, conflicting policy or invalid rotation.
    pub fn from_restricted(
        expected_governance_digest: iroha_crypto::Hash,
        record: &PrivateSettlementPaddedPoolGovernanceV1,
        policy: &PrivateSettlementAuditPolicyV1,
    ) -> Result<Self, PrivateSettlementPoolRotationValidationErrorV1> {
        record.validate(policy).map_err(|_| {
            PrivateSettlementPoolRotationValidationErrorV1::InvalidRestrictedGovernance
        })?;
        Ok(Self {
            rotation: RotatePrivateSettlementPoolPolicyV1::from_restricted(
                expected_governance_digest,
                &record.governance,
            )?,
            capsule_padding: record.capsule_padding,
        })
    }
}
