//! Public and restricted originals of the governed capsule-padding addition.
//!
//! One append-only row per revision preserves the original pool projection and
//! makes the class separately authenticatable in the same complete World cut.

use super::*;

/// Exact key of one public padding revision. Revisions start at one.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::nexus::PrivateSettlementPaddingKeyV1")]
pub struct PrivateSettlementPaddingKeyV1 {
    /// Route and pool, including the lane incarnation.
    pub pool: PrivateSettlementPoolKeyV1,
    /// The revision of this pool's governance record.
    pub revision: u64,
}

/// Public class and the exact revision it accompanies, current or archived.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::nexus::PrivateSettlementPaddingRevisionV1")]
pub struct PrivateSettlementPaddingRevisionV1 {
    /// Digest, policy, epoch and original lifecycle, unchanged at rotation.
    pub governance: PrivateSettlementPoolGovernanceRevisionV1,
    /// The class fixed in the authenticated audit policy.
    pub capsule_padding: PrivateSettlementCapsulePaddingV1,
}

/// Restricted successor record. The embedded opening keeps its redacted Debug and Drop.
#[derive(
    Clone,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::nexus::PrivateSettlementPaddedPoolGovernanceV1")]
pub struct PrivateSettlementPaddedPoolGovernanceV1 {
    /// Exact confidential mapping. Its audit-policy digest commits to the class.
    pub governance: PrivateSettlementPoolGovernanceV1,
    /// Explicit class, checked against the authenticated body at every opening.
    pub capsule_padding: PrivateSettlementCapsulePaddingV1,
}

impl fmt::Debug for PrivateSettlementPaddedPoolGovernanceV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PrivateSettlementPaddedPoolGovernanceV1(<restricted>)")
    }
}

impl PrivateSettlementPaddedPoolGovernanceV1 {
    /// Bind a restricted mapping to the class of its exact authenticated policy.
    ///
    /// # Errors
    /// Invalid mapping, digest, class, key epoch or policy lifetime.
    pub fn new(
        governance: PrivateSettlementPoolGovernanceV1,
        policy: &PrivateSettlementAuditPolicyV1,
    ) -> Result<Self, PrivateSettlementValidationError> {
        let record = Self {
            governance,
            capsule_padding: policy.body.capsule_padding,
        };
        record.validate(policy)?;
        Ok(record)
    }

    /// Authenticate the entire record before publishing either projection.
    ///
    /// # Errors
    /// Refuses a substituted class even when the mapping itself is unchanged.
    pub fn validate(
        &self,
        policy: &PrivateSettlementAuditPolicyV1,
    ) -> Result<(), PrivateSettlementValidationError> {
        self.governance
            .validate_against_policy_at(policy, self.governance.body.lifecycle.activation_height)?;
        if self.capsule_padding != policy.body.capsule_padding {
            return Err(PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch);
        }
        Ok(())
    }
}
