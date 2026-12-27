//! Fee sponsor definitions selected by the installed root (5046773326).
//!
//! Only the installed instruction ID and storage definition select these types.
//! The six installed selectors exclude private payments and beneficiary limits.

use iroha_model_base::name::Name;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use crate::{
    DeriveJsonDeserialize, DeriveJsonSerialize,
    nexus::{
        FeeSponsorAssetBudget, FeeSponsorContractSelector, FeeSponsorEligibility,
        FeeSponsorIvmSelector, FeeSponsorMultisigSelector, FeeSponsorNativeInstructionSelector,
        FeeSponsorProgramId, FeeSponsorRuleEffect,
    },
};

/// Exact selector for one class of signed transaction operation.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::fee_sponsor_program::FeeSponsorRuleSelector")]
pub enum FeeSponsorRuleSelector {
    /// One native instruction wire ID, optionally restricted to an asset definition.
    NativeInstruction(FeeSponsorNativeInstructionSelector),
    /// Explicit multisig operations restricted to exact target accounts.
    Multisig(FeeSponsorMultisigSelector),
    /// One deployed contract and code version, optionally restricted to entrypoints.
    ContractCall(FeeSponsorContractSelector),
    /// One exact raw IVM program hash.
    Ivm(FeeSponsorIvmSelector),
    /// One exact proved-IVM program hash.
    IvmProved(FeeSponsorIvmSelector),
    /// Propose or approve the exact canonical native multisig contract-call envelope.
    ///
    /// Both the submitting beneficiary and the registered target controller must be
    /// explicitly enrolled in this program. The complete inner envelope must bind
    /// this exact live contract, code hash, and one enumerated entrypoint. Arbitrary
    /// instructions, nested multisig, cancellation, and registration are excluded.
    EnrolledMultisigContractCall(FeeSponsorContractSelector),
}

/// One stable, ordered sponsor-program rule.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::fee_sponsor_program::FeeSponsorRule")]
pub struct FeeSponsorRule {
    /// Revision-local stable rule identifier used in diagnostics.
    pub id: Name,
    /// Allow or deny effect.
    pub effect: FeeSponsorRuleEffect,
    /// Exact signed-intent selectors matched by this rule.
    pub selectors: Vec<FeeSponsorRuleSelector>,
}

/// Immutable rules and budgets for one sponsor-program revision.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::fee_sponsor_program::FeeSponsorProgramRevision")]
pub struct FeeSponsorProgramRevision {
    /// Program owning this revision.
    pub program_id: FeeSponsorProgramId,
    /// Monotonically increasing revision number; zero is invalid.
    pub revision: u64,
    /// Beneficiary eligibility mode.
    pub eligibility: FeeSponsorEligibility,
    /// Ordered signed-intent rules. Deny matches override allow matches.
    pub rules: Vec<FeeSponsorRule>,
    /// Per-asset deterministic spending limits.
    pub asset_budgets: Vec<FeeSponsorAssetBudget>,
}

iroha_data_model_derive::model_single! {
    #[derive(Debug, Clone, PartialEq, Eq)]
    #[derive(getset::Getters)]
    #[derive(Decode, Encode)]
    #[derive(iroha_schema::IntoSchema)]
    #[getset(get = "pub")]
    /// Stage one immutable fee sponsor program revision.
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::isi::nexus::StageFeeSponsorProgramRevision")]
    pub struct StageFeeSponsorProgramRevision {
        /// Immutable revision to validate and stage.
        pub revision: FeeSponsorProgramRevision,
    }
}

impl crate::seal::Instruction for StageFeeSponsorProgramRevision {}

impl PartialOrd for StageFeeSponsorProgramRevision {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.encode().cmp(&other.encode()))
    }
}
