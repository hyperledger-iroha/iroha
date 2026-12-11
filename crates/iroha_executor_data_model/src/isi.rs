//! Types for custom instructions
use iroha_data_model::{
    isi::{CustomInstruction, InstructionBox},
    prelude::{Json, *},
};
use iroha_schema::IntoSchema;
use std::{collections::BTreeMap, string::String, vec::Vec};
macro_rules! impl_custom_instruction {
    ($box:ty, $($instruction:ty)|+) => {
        impl From<$box> for CustomInstruction {
            fn from(value: $box) -> Self {
                let payload = norito::json::to_value(&value)
                    .expect(concat!("INTERNAL BUG: Couldn't serialize ", stringify!($box)));
                Self::new(payload)
            }
        }
        impl From<$box> for InstructionBox {
            fn from(value: $box) -> Self {
                InstructionBox::from(CustomInstruction::from(value))
            }
        }
        impl TryFrom<&Json> for $box {
            type Error = norito::Error;
            fn try_from(payload: &Json) -> Result<Self, norito::Error> {
                norito::json::from_str::<Self>(payload.as_ref())
                    .map_err(norito::json::Error::into_core_error)
            }
        }
        $(
            impl From<$instruction> for InstructionBox {
                fn from(value: $instruction) -> Self {
                    InstructionBox::from(<$box>::from(value))
                }
            }
        )+
    };
}
/// Types for multisig instructions
pub mod multisig {
    use super::*;
    use crate::json_macros::{
        JsonDeserialize as DeriveJsonDeserialize, JsonSerialize as DeriveJsonSerialize,
    };
    use core::num::{NonZeroU16, NonZeroU64};
    use iroha_crypto::HashOf;
    use iroha_data_model::account::{MultisigMember, MultisigPolicy, MultisigPolicyError};
    use iroha_model_base::domain::DomainId;
    use norito::json::{self, JsonDeserialize, JsonSerialize};
    use std::{borrow::ToOwned, collections::BTreeSet};
    #[cfg(test)]
    mod constructor_tests;
    mod occurrence;
    pub use occurrence::{MultisigProposalId, MultisigProposalNonce};
    /// Multisig-related instructions
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        norito::NoritoSchema,
    )]
    #[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigInstructionBox")]
    pub enum MultisigInstructionBox {
        /// Register a multisig account, which is a prerequisite of multisig transactions
        Register(MultisigRegister),
        /// Propose a multisig transaction and initialize approvals with the proposer's one
        Propose(MultisigPropose),
        /// Approve a certain multisig transaction
        Approve(MultisigApprove),
        /// Cancel a certain multisig transaction before it reaches quorum
        Cancel(MultisigCancel),
        /// Atomically invalidate every outstanding proposal owned by a multisig account
        InvalidateOutstanding(MultisigInvalidateOutstanding),
    }
    impl From<MultisigRegister> for MultisigInstructionBox {
        #[inline]
        fn from(value: MultisigRegister) -> Self {
            Self::Register(value)
        }
    }
    impl From<MultisigPropose> for MultisigInstructionBox {
        #[inline]
        fn from(value: MultisigPropose) -> Self {
            Self::Propose(value)
        }
    }
    impl From<MultisigApprove> for MultisigInstructionBox {
        #[inline]
        fn from(value: MultisigApprove) -> Self {
            Self::Approve(value)
        }
    }
    impl From<MultisigCancel> for MultisigInstructionBox {
        #[inline]
        fn from(value: MultisigCancel) -> Self {
            Self::Cancel(value)
        }
    }
    impl From<MultisigInvalidateOutstanding> for MultisigInstructionBox {
        #[inline]
        fn from(value: MultisigInvalidateOutstanding) -> Self {
            Self::InvalidateOutstanding(value)
        }
    }
    impl JsonSerialize for MultisigInstructionBox {
        fn json_serialize(&self, out: &mut String) {
            out.push('{');
            match self {
                Self::Register(value) => {
                    norito::json::write_json_string("Register", out);
                    out.push(':');
                    value.json_serialize(out);
                }
                Self::Propose(value) => {
                    norito::json::write_json_string("Propose", out);
                    out.push(':');
                    value.json_serialize(out);
                }
                Self::Approve(value) => {
                    norito::json::write_json_string("Approve", out);
                    out.push(':');
                    value.json_serialize(out);
                }
                Self::Cancel(value) => {
                    norito::json::write_json_string("Cancel", out);
                    out.push(':');
                    value.json_serialize(out);
                }
                Self::InvalidateOutstanding(value) => {
                    norito::json::write_json_string("InvalidateOutstanding", out);
                    out.push(':');
                    value.json_serialize(out);
                }
            }
            out.push('}');
        }

        fn json_serialize_to(
            &self,
            out: &mut dyn json::JsonWriteSink,
        ) -> Result<(), json::BoundedJsonError> {
            out.begin_container()?;
            let result = (|| -> Result<(), norito::json::BoundedJsonError> {
                out.push('{')?;
                match self {
                    Self::Register(value) => {
                        json::write_json_string_to("Register", out)?;
                        out.push(':')?;
                        value.json_serialize_to(out)?;
                    }
                    Self::Propose(value) => {
                        json::write_json_string_to("Propose", out)?;
                        out.push(':')?;
                        value.json_serialize_to(out)?;
                    }
                    Self::Approve(value) => {
                        json::write_json_string_to("Approve", out)?;
                        out.push(':')?;
                        value.json_serialize_to(out)?;
                    }
                    Self::Cancel(value) => {
                        json::write_json_string_to("Cancel", out)?;
                        out.push(':')?;
                        value.json_serialize_to(out)?;
                    }
                    Self::InvalidateOutstanding(value) => {
                        json::write_json_string_to("InvalidateOutstanding", out)?;
                        out.push(':')?;
                        value.json_serialize_to(out)?;
                    }
                }
                out.push('}')?;
                Ok(())
            })();
            out.end_container();
            result?;
            Ok(())
        }
    }
    impl JsonDeserialize for MultisigInstructionBox {
        fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
            let mut visitor = json::MapVisitor::new(parser)?;
            let mut variant: Option<Self> = None;
            while let Some(key) = visitor.next_key()? {
                let name = key.as_str().to_owned();
                match name.as_str() {
                    "Register" => {
                        if variant.is_some() {
                            visitor.skip_value()?;
                            return Err(json::Error::duplicate_field(name));
                        }
                        let value = visitor.parse_value::<MultisigRegister>()?;
                        variant = Some(Self::Register(value));
                    }
                    "Propose" => {
                        if variant.is_some() {
                            visitor.skip_value()?;
                            return Err(json::Error::duplicate_field(name));
                        }
                        let value = visitor.parse_value::<MultisigPropose>()?;
                        variant = Some(Self::Propose(value));
                    }
                    "Approve" => {
                        if variant.is_some() {
                            visitor.skip_value()?;
                            return Err(json::Error::duplicate_field(name));
                        }
                        let value = visitor.parse_value::<MultisigApprove>()?;
                        variant = Some(Self::Approve(value));
                    }
                    "Cancel" => {
                        if variant.is_some() {
                            visitor.skip_value()?;
                            return Err(json::Error::duplicate_field(name));
                        }
                        let value = visitor.parse_value::<MultisigCancel>()?;
                        variant = Some(Self::Cancel(value));
                    }
                    "InvalidateOutstanding" => {
                        if variant.is_some() {
                            visitor.skip_value()?;
                            return Err(json::Error::duplicate_field(name));
                        }
                        let value = visitor.parse_value::<MultisigInvalidateOutstanding>()?;
                        variant = Some(Self::InvalidateOutstanding(value));
                    }
                    other => {
                        visitor.skip_value()?;
                        return Err(json::Error::unknown_field(other));
                    }
                }
            }
            visitor.finish()?;
            variant.ok_or_else(|| json::Error::missing_field("variant"))
        }
    }
    /// Register a multisig account, which is a prerequisite of multisig transactions
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        DeriveJsonSerialize,
        norito::NoritoSchema,
    )]
    #[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigRegister")]
    pub struct MultisigRegister {
        /// Identity to register: the one [`MultisigSpec::account_id`] derives from `spec`.
        ///
        /// A root that has not activated `iroha.multisig.derived_registration.v1` also accepts
        /// another unregistered identity, registers it and rekeys it to the derived one. Under
        /// the addition any other identity is refused.
        pub account: AccountId,
        /// Optional home domain used for registration authorization, linking, and RBAC namespacing.
        pub home_domain: Option<DomainId>,
        /// Specification of the multisig account
        pub spec: MultisigSpec,
        /// Immutable universal identity established with the new account.
        /// Explicit `None` registers an account without a universal identity.
        pub uaid: Option<iroha_data_model::nexus::UniversalAccountId>,
    }
    impl MultisigRegister {
        /// Construct a multisig registration.
        pub fn new(
            account: AccountId,
            home_domain: impl Into<Option<DomainId>>,
            spec: MultisigSpec,
        ) -> Self {
            Self {
                account,
                home_domain: home_domain.into(),
                spec,
                uaid: None,
            }
        }
        /// Bind the immutable universal identity to fresh registration.
        /// Existing accounts must already have this exact value; this never
        /// assigns or changes an existing account's universal identity.
        #[must_use]
        pub fn with_uaid(
            mut self,
            uaid: Option<iroha_data_model::nexus::UniversalAccountId>,
        ) -> Self {
            self.uaid = uaid;
            self
        }
        /// Construct a multisig registration using an explicit account id.
        pub fn with_account(
            account: AccountId,
            home_domain: impl Into<Option<DomainId>>,
            spec: MultisigSpec,
        ) -> Self {
            Self::new(account, home_domain, spec)
        }
        /// Construct the registration of the identity `spec` derives.
        ///
        /// # Errors
        ///
        /// Returns an error if the specification derives no multisig identity.
        pub fn from_spec(
            home_domain: impl Into<Option<DomainId>>,
            spec: MultisigSpec,
        ) -> Result<Self, MultisigSpecAccountError> {
            let account = spec.account_id()?;
            Ok(Self::new(account, home_domain, spec))
        }
    }
    impl JsonDeserialize for MultisigRegister {
        fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
            let mut visitor = json::MapVisitor::new(parser)?;
            let mut account: Option<AccountId> = None;
            let mut home_domain: Option<Option<DomainId>> = None;
            let mut spec: Option<MultisigSpec> = None;
            let mut uaid: Option<Option<iroha_data_model::nexus::UniversalAccountId>> = None;
            while let Some(key) = visitor.next_key()? {
                match key.as_str() {
                    "account" => {
                        let value = visitor.parse_value::<AccountId>()?;
                        account = Some(value);
                    }
                    "home_domain" => {
                        let value = visitor.parse_value::<Option<DomainId>>()?;
                        home_domain = Some(value);
                    }
                    "uaid" => {
                        if uaid.is_some() {
                            return Err(json::Error::duplicate_field("uaid"));
                        }
                        uaid = Some(
                            visitor
                                .parse_value::<Option<iroha_data_model::nexus::UniversalAccountId>>(
                                )?,
                        );
                    }
                    "spec" => {
                        let value = visitor.parse_value::<MultisigSpec>()?;
                        spec = Some(value);
                    }
                    _ => {
                        visitor.skip_value()?;
                    }
                }
            }
            visitor.finish()?;
            let spec = spec.ok_or_else(|| json::Error::missing_field("spec"))?;
            let account = account.ok_or_else(|| json::Error::missing_field("account"))?;
            Ok(Self {
                account,
                home_domain: home_domain.unwrap_or(None),
                spec,
                uaid: uaid.ok_or_else(|| json::Error::missing_field("uaid"))?,
            })
        }
    }
    /// Relative weight of responsibility for the multisig account.
    /// 0 is allowed for observers who don't join governance
    type Weight = u8;
    /// Default multisig transaction time-to-live in milliseconds based on block timestamps
    pub const DEFAULT_MULTISIG_TTL_MS: u64 = 60 * 60 * 1_000; // 1 hour
    /// Propose a multisig transaction and initialize approvals with the proposer's one
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        DeriveJsonSerialize,
        DeriveJsonDeserialize,
        norito::NoritoSchema,
    )]
    #[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigPropose")]
    #[norito(deny_unknown_fields)]
    pub struct MultisigPropose {
        /// Multisig account to propose
        pub account: AccountId,
        /// Nonzero nonce identifying this proposal occurrence.
        pub proposal_nonce: MultisigProposalNonce,
        /// Proposal contents
        pub instructions: Vec<InstructionBox>,
        /// Optional TTL to override the account default. Cannot be longer than the account default.
        /// The JSON field is required; explicit null selects the account default.
        #[norito(required)]
        pub transaction_ttl_ms: Option<NonZeroU64>,
    }
    impl MultisigPropose {
        /// Construct a proposal with its original occurrence nonce, contents, and TTL choice.
        #[inline]
        pub const fn new(
            account: AccountId,
            proposal_nonce: MultisigProposalNonce,
            instructions: Vec<InstructionBox>,
            transaction_ttl_ms: Option<NonZeroU64>,
        ) -> Self {
            Self {
                account,
                proposal_nonce,
                instructions,
                transaction_ttl_ms,
            }
        }
    }
    /// Approve a certain multisig transaction
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        DeriveJsonSerialize,
        DeriveJsonDeserialize,
        norito::NoritoSchema,
    )]
    #[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigApprove")]
    #[norito(deny_unknown_fields)]
    pub struct MultisigApprove {
        /// Multisig account to approve
        pub account: AccountId,
        /// Exact proposal occurrence, distinct from its instruction fingerprint.
        pub proposal_id: MultisigProposalId,
        /// Proposal to approve
        pub instructions_hash: HashOf<Vec<InstructionBox>>,
    }
    impl MultisigApprove {
        /// Construct an approval for one exact proposal occurrence and instruction hash.
        #[inline]
        pub const fn new(
            account: AccountId,
            proposal_id: MultisigProposalId,
            instructions_hash: HashOf<Vec<InstructionBox>>,
        ) -> Self {
            Self {
                account,
                proposal_id,
                instructions_hash,
            }
        }
    }
    /// Cancel a certain multisig transaction before it reaches quorum
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        DeriveJsonSerialize,
        DeriveJsonDeserialize,
        norito::NoritoSchema,
    )]
    #[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigCancel")]
    #[norito(deny_unknown_fields)]
    pub struct MultisigCancel {
        /// Multisig account that owns the target proposal
        pub account: AccountId,
        /// Exact proposal occurrence, distinct from its instruction fingerprint.
        pub proposal_id: MultisigProposalId,
        /// Proposal to cancel
        pub instructions_hash: HashOf<Vec<InstructionBox>>,
    }
    impl MultisigCancel {
        /// Construct a cancellation for one exact proposal occurrence and instruction hash.
        #[inline]
        pub const fn new(
            account: AccountId,
            proposal_id: MultisigProposalId,
            instructions_hash: HashOf<Vec<InstructionBox>>,
        ) -> Self {
            Self {
                account,
                proposal_id,
                instructions_hash,
            }
        }
    }
    /// Atomically invalidate every outstanding proposal owned by a multisig account.
    ///
    /// This instruction must execute as `account` itself, normally as the first instruction in an
    /// approved multisig policy-change proposal. The proposal executing this instruction is already
    /// terminal before its payload runs, so only other outstanding proposals are invalidated.
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        DeriveJsonSerialize,
        DeriveJsonDeserialize,
        norito::NoritoSchema,
    )]
    #[norito_schema(
        name = "iroha_executor_data_model::isi::multisig::MultisigInvalidateOutstanding"
    )]
    pub struct MultisigInvalidateOutstanding {
        /// Multisig account whose outstanding proposals must be invalidated.
        pub account: AccountId,
    }
    impl MultisigInvalidateOutstanding {
        /// Construct an invalidation for the supplied multisig account.
        #[inline]
        pub const fn new(account: AccountId) -> Self {
            Self { account }
        }
    }
    impl_custom_instruction!(
        MultisigInstructionBox,
        MultisigRegister
            | MultisigPropose
            | MultisigApprove
            | MultisigCancel
            | MultisigInvalidateOutstanding
    );
    impl TryFrom<&InstructionBox> for MultisigInstructionBox {
        type Error = norito::Error;
        fn try_from(instruction: &InstructionBox) -> Result<Self, norito::Error> {
            if let Some(multisig) = instruction
                .as_any()
                .downcast_ref::<MultisigInstructionBox>()
            {
                return Ok(multisig.clone());
            }
            let custom = instruction
                .as_any()
                .downcast_ref::<CustomInstruction>()
                .ok_or_else(|| {
                    norito::Error::Message("instruction is not CustomInstruction".into())
                })?;
            Self::try_from(custom.payload())
        }
    }
    /// Native ledger value for a multisig account state entry.
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        norito::NoritoSchema,
    )]
    #[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigAccountState")]
    pub struct MultisigAccountState {
        /// Canonical multisig account id for this state entry.
        pub account_id: AccountId,
        /// Optional home domain used to materialize missing signatory accounts and roles.
        pub home_domain: Option<DomainId>,
        /// Multisig policy specification.
        pub spec: MultisigSpec,
    }
    impl MultisigAccountState {
        /// Construct a multisig account state snapshot.
        pub fn new(
            account_id: AccountId,
            home_domain: impl Into<Option<DomainId>>,
            spec: MultisigSpec,
        ) -> Self {
            Self {
                account_id,
                home_domain: home_domain.into(),
                spec,
            }
        }
    }
    /// Native ledger value for a multisig proposal state entry.
    ///
    /// Construct with named fields to keep the original occurrence identity, TTL choice,
    /// and instruction fingerprint explicit.
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        norito::NoritoSchema,
    )]
    #[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigProposalState")]
    pub struct MultisigProposalState {
        /// Original native network identity.
        pub network_id: NetworkId,
        /// Immutable concrete account which owns this occurrence.
        pub multisig_account_id: AccountId,
        /// Original caller nonce.
        pub proposal_nonce: MultisigProposalNonce,
        /// Derived network/account/nonce occurrence identity.
        pub proposal_id: MultisigProposalId,
        /// Independent fingerprint of the exact instruction vector.
        pub instructions_hash: HashOf<Vec<InstructionBox>>,
        /// Original signed TTL choice; never renewed on retry.
        pub transaction_ttl_ms: Option<NonZeroU64>,
        /// Exact proposal instructions.
        pub instructions: Vec<InstructionBox>,
        /// First committed proposal time.
        pub proposed_at_ms: u64,
        /// Immutable deadline selected at creation.
        pub expires_at_ms: u64,
        /// Approvals granted under this original controller.
        pub approvals: BTreeSet<AccountId>,
    }
    /// Terminal lifecycle states persisted for top-level multisig proposals.
    #[derive(
        Debug,
        Clone,
        Copy,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        norito::NoritoSchema,
    )]
    #[norito_schema(
        name = "iroha_executor_data_model::isi::multisig::MultisigProposalTerminalStatus"
    )]
    pub enum MultisigProposalTerminalStatus {
        /// Proposal executed after reaching quorum.
        Finalized,
        /// Proposal was canceled by a separate multisig action.
        Canceled,
        /// Proposal expired before reaching quorum.
        Expired,
    }
    /// Native ledger value for a persisted terminal multisig proposal entry.
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        norito::NoritoSchema,
    )]
    #[norito_schema(
        name = "iroha_executor_data_model::isi::multisig::MultisigProposalTerminalState"
    )]
    pub struct MultisigProposalTerminalState {
        /// Canonical multisig account id that owns this proposal.
        pub multisig_account_id: AccountId,
        /// Exact immutable proposal occurrence.
        pub proposal_id: MultisigProposalId,
        /// Hash of the proposed instruction list.
        pub instructions_hash: HashOf<Vec<InstructionBox>>,
        /// Proposal contents and collected approvals at the time it became terminal.
        pub proposal: MultisigProposalValue,
        /// Terminal lifecycle state.
        pub status: MultisigProposalTerminalStatus,
        /// Time in milliseconds at which the proposal became terminal.
        pub terminal_at_ms: u64,
    }
    impl MultisigProposalTerminalState {
        /// Construct the terminal proposal record from its captured fields.
        #[inline]
        pub const fn new(
            multisig_account_id: AccountId,
            proposal_id: MultisigProposalId,
            instructions_hash: HashOf<Vec<InstructionBox>>,
            proposal: MultisigProposalValue,
            status: MultisigProposalTerminalStatus,
            terminal_at_ms: u64,
        ) -> Self {
            Self {
                multisig_account_id,
                proposal_id,
                instructions_hash,
                proposal,
                status,
                terminal_at_ms,
            }
        }
    }
    /// Immutable transaction-bound evidence that a multisig proposal became terminal.
    ///
    /// This evidence binds the terminal proposal to the exact transaction entrypoint and
    /// finalized height, in addition to the proposal payload in [`MultisigProposalTerminalState`].
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        norito::NoritoSchema,
    )]
    #[norito_schema(
        name = "iroha_executor_data_model::isi::multisig::MultisigProposalTerminalExecutionStateV1"
    )]
    pub struct MultisigProposalTerminalExecutionStateV1 {
        /// Terminal proposal payload captured at execution time.
        pub terminal: MultisigProposalTerminalState,
        /// Exact multisig account identifier carried by the entrypoint instruction.
        ///
        /// Current native approval admission requires this to resolve to the existing canonical
        /// account in `terminal.multisig_account_id`; persisting both makes that signed-to-resolved
        /// binding independently verifiable.
        pub entrypoint_account_id: AccountId,
        /// Finalised block height at which the proposal became terminal.
        pub terminal_block_height: u64,
        /// Hash of the block entrypoint that made the proposal terminal.
        pub terminal_entrypoint_hash: [u8; 32],
    }
    impl MultisigProposalTerminalExecutionStateV1 {
        /// Construct terminal execution evidence from its captured fields.
        #[inline]
        pub const fn new(
            terminal: MultisigProposalTerminalState,
            entrypoint_account_id: AccountId,
            terminal_block_height: u64,
            terminal_entrypoint_hash: [u8; 32],
        ) -> Self {
            Self {
                terminal,
                entrypoint_account_id,
                terminal_block_height,
                terminal_entrypoint_hash,
            }
        }
    }
    /// Whether one successful multisig approval entrypoint executed its proposal.
    #[derive(
        Debug,
        Clone,
        Copy,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        norito::NoritoSchema,
    )]
    #[norito_schema(
        name = "iroha_executor_data_model::isi::multisig::MultisigApprovalOutcomeStatusV1"
    )]
    pub enum MultisigApprovalOutcomeStatusV1 {
        /// The approval reached quorum and executed the concrete proposal instructions.
        Executed,
        /// The approval succeeded but did not execute proposal instructions.
        NotExecuted,
    }
    /// Immutable transaction-bound classification of one successful multisig approval.
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        norito::NoritoSchema,
    )]
    #[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigApprovalOutcomeV1")]
    pub struct MultisigApprovalOutcomeV1 {
        /// Exact account identifier carried by the signed approval instruction.
        pub entrypoint_account_id: AccountId,
        /// Canonical multisig account to which the entrypoint resolved during execution.
        pub resolved_multisig_account_id: AccountId,
        /// Exact occurrence carried by the signed approval.
        pub proposal_id: MultisigProposalId,
        /// Hash carried by the signed approval instruction.
        pub instructions_hash: HashOf<Vec<InstructionBox>>,
        /// Whether this approval actually executed its concrete proposal instructions.
        pub status: MultisigApprovalOutcomeStatusV1,
        /// Finalised block height at which the approval entrypoint ran.
        pub block_height: u64,
        /// Hash of the block entrypoint containing the signed approval.
        pub entrypoint_hash: [u8; 32],
    }
    impl MultisigApprovalOutcomeV1 {
        /// Construct an approval outcome from its captured entrypoint fields.
        #[inline]
        pub const fn new(
            entrypoint_account_id: AccountId,
            resolved_multisig_account_id: AccountId,
            proposal_id: MultisigProposalId,
            instructions_hash: HashOf<Vec<InstructionBox>>,
            status: MultisigApprovalOutcomeStatusV1,
            block_height: u64,
            entrypoint_hash: [u8; 32],
        ) -> Self {
            Self {
                entrypoint_account_id,
                resolved_multisig_account_id,
                proposal_id,
                instructions_hash,
                status,
                block_height,
                entrypoint_hash,
            }
        }
    }
    /// Metadata value for a multisig account specification
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        norito::JsonDeserialize,
        norito::NoritoSchema,
    )]
    #[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigSpec")]
    pub struct MultisigSpec {
        /// List of signatories and their relative weights of responsibility for the multisig account
        pub signatories: BTreeMap<AccountId, Weight>,
        /// Threshold of total weight at which the multisig account is considered authenticated
        pub quorum: NonZeroU16,
        /// Multisig transaction time-to-live in milliseconds based on block timestamps. Defaults to [`DEFAULT_MULTISIG_TTL_MS`]
        pub transaction_ttl_ms: NonZeroU64,
    }
    impl MultisigSpec {
        /// Construct a specification with the supplied weights, quorum, and TTL.
        #[inline]
        pub const fn new(
            signatories: BTreeMap<AccountId, Weight>,
            quorum: NonZeroU16,
            transaction_ttl_ms: NonZeroU64,
        ) -> Self {
            Self {
                signatories,
                quorum,
                transaction_ttl_ms,
            }
        }
        /// The specification of the multisig account `policy` controls, with the
        /// transaction TTL `transaction_ttl_ms` (`specs/account_id_commitment.md`
        /// section 7.3).
        ///
        /// TODO(account-id cutover): the specification is `{ policy,
        /// transaction_ttl_ms }`, this stores `policy` as it is and cannot fail,
        /// and callers drop the `?`, as for [`Self::account_id`]. Until then each
        /// member becomes the signatory `AccountId::new(key)` with its weight,
        /// which the signatory map holds only up to `u8::MAX`.
        ///
        /// # Errors
        ///
        /// [`MultisigSpecPolicyError::WeightAboveSpecLimit`] for a member whose
        /// weight exceeds `u8::MAX`.
        ///
        /// # Panics
        ///
        /// For a policy wiped by `MultisigPolicy::zeroize_for_confidential_discard`,
        /// whose threshold is zero; a validated policy never has one.
        pub fn from_policy(
            policy: MultisigPolicy,
            transaction_ttl_ms: NonZeroU64,
        ) -> Result<Self, MultisigSpecPolicyError> {
            let mut signatories = BTreeMap::new();
            for member in policy.members() {
                let weight = Weight::try_from(member.weight())
                    .map_err(|_| MultisigSpecPolicyError::WeightAboveSpecLimit(member.weight()))?;
                signatories.insert(AccountId::new(member.public_key().clone()), weight);
            }
            let quorum = NonZeroU16::new(policy.threshold())
                .expect("a validated multisig policy has a non-zero threshold");
            Ok(Self::new(signatories, quorum, transaction_ttl_ms))
        }
        /// The multisig policy this specification describes: one member per
        /// signatory, with its key and weight, and the quorum as threshold. The
        /// transaction TTL is not part of it.
        ///
        /// TODO(account-id cutover): returns the stored `&MultisigPolicy` and
        /// cannot fail, and callers drop the `?`, as for [`Self::account_id`].
        /// Until then the policy is built from the keys embedded in the
        /// signatory IDs.
        ///
        /// # Errors
        ///
        /// Returns an error if a signatory is not controlled by a single key, or if the members
        /// and the quorum do not form a multisig policy.
        pub fn policy(&self) -> Result<MultisigPolicy, MultisigSpecAccountError> {
            let mut members = Vec::with_capacity(self.signatories.len());
            for (account, weight) in &self.signatories {
                let signatory = account.try_signatory().ok_or_else(|| {
                    MultisigSpecAccountError::Signatory(Box::new(account.clone()))
                })?;
                members.push(MultisigMember::new(signatory.clone(), u16::from(*weight))?);
            }
            Ok(MultisigPolicy::new(self.quorum.get(), members)?)
        }
        /// The canonical identity of the multisig account this specification describes.
        ///
        /// The identity commits to the signatories, their weights and the quorum; the transaction
        /// TTL is not part of it. It is `AccountId::new_multisig` of [`Self::policy`].
        ///
        /// TODO(account-id cutover): cannot fail (`specs/account_id_commitment.md`
        /// section 7.3).
        ///
        /// # Errors
        ///
        /// Returns an error if a signatory is not controlled by a single key, or if the members
        /// and the quorum do not form a multisig policy.
        pub fn account_id(&self) -> Result<AccountId, MultisigSpecAccountError> {
            self.policy().map(AccountId::new_multisig)
        }
    }
    /// Why a multisig policy has no [`MultisigSpec`] until the account-ID cutover.
    ///
    /// TODO(account-id cutover): deleted with the signatory map, when
    /// [`MultisigSpec::from_policy`] stores any policy.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum MultisigSpecPolicyError {
        /// This member weight exceeds `u8::MAX`, the largest signatory weight.
        WeightAboveSpecLimit(u16),
    }
    impl core::fmt::Display for MultisigSpecPolicyError {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            match self {
                Self::WeightAboveSpecLimit(weight) => write!(
                    f,
                    "multisig member weight {weight} exceeds the signatory weight limit {}",
                    u8::MAX
                ),
            }
        }
    }
    impl core::error::Error for MultisigSpecPolicyError {}
    /// Why a specification derives no multisig identity.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum MultisigSpecAccountError {
        /// This signatory is not controlled by a single key.
        Signatory(Box<AccountId>),
        /// The members and the quorum do not form a multisig policy.
        Policy(MultisigPolicyError),
    }
    impl From<MultisigPolicyError> for MultisigSpecAccountError {
        fn from(error: MultisigPolicyError) -> Self {
            Self::Policy(error)
        }
    }
    impl core::fmt::Display for MultisigSpecAccountError {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            match self {
                Self::Signatory(account) => write!(
                    f,
                    "multisig signatory `{account}` must be a single-key account"
                ),
                Self::Policy(error) => error.fmt(f),
            }
        }
    }
    impl core::error::Error for MultisigSpecAccountError {}
    /// Metadata value for a multisig transaction proposal.
    ///
    /// Construct with named fields to keep the original occurrence identity, TTL choice,
    /// and proposal contents explicit.
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        PartialOrd,
        Ord,
        Decode,
        Encode,
        IntoSchema,
        norito::JsonDeserialize,
        norito::NoritoSchema,
    )]
    #[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigProposalValue")]
    #[norito(deny_unknown_fields)]
    pub struct MultisigProposalValue {
        /// Immutable original network.
        pub network_id: NetworkId,
        /// Original caller nonce.
        pub proposal_nonce: MultisigProposalNonce,
        /// Native occurrence identity.
        pub proposal_id: MultisigProposalId,
        /// Original signed TTL selection; JSON retains an explicit null for the account default.
        #[norito(required)]
        pub transaction_ttl_ms: Option<NonZeroU64>,
        /// Exact proposal contents.
        pub instructions: Vec<InstructionBox>,
        /// First committed creation time.
        pub proposed_at_ms: u64,
        /// Non-sliding expiry.
        pub expires_at_ms: u64,
        /// Approvers under the original controller.
        pub approvals: BTreeSet<AccountId>,
    }
    impl JsonSerialize for MultisigSpec {
        fn json_serialize(&self, out: &mut String) {
            out.push('{');
            norito::json::write_json_string("signatories", out);
            out.push(':');
            self.signatories.json_serialize(out);
            out.push(',');
            norito::json::write_json_string("quorum", out);
            out.push(':');
            self.quorum.json_serialize(out);
            out.push(',');
            norito::json::write_json_string("transaction_ttl_ms", out);
            out.push(':');
            self.transaction_ttl_ms.json_serialize(out);
            out.push('}');
        }

        fn json_serialize_to(
            &self,
            out: &mut dyn json::JsonWriteSink,
        ) -> Result<(), json::BoundedJsonError> {
            out.begin_container()?;
            let result = (|| -> Result<(), norito::json::BoundedJsonError> {
                out.push('{')?;
                json::write_json_string_to("signatories", out)?;
                out.push(':')?;
                self.signatories.json_serialize_to(out)?;
                out.push(',')?;
                json::write_json_string_to("quorum", out)?;
                out.push(':')?;
                self.quorum.json_serialize_to(out)?;
                out.push(',')?;
                json::write_json_string_to("transaction_ttl_ms", out)?;
                out.push(':')?;
                self.transaction_ttl_ms.json_serialize_to(out)?;
                out.push('}')?;
                Ok(())
            })();
            out.end_container();
            result?;
            Ok(())
        }
    }
    impl JsonSerialize for MultisigProposalValue {
        fn json_serialize(&self, out: &mut String) {
            out.push('{');
            norito::json::write_json_string("instructions", out);
            out.push(':');
            self.instructions.json_serialize(out);
            out.push(',');
            norito::json::write_json_string("proposed_at_ms", out);
            out.push(':');
            self.proposed_at_ms.json_serialize(out);
            out.push(',');
            norito::json::write_json_string("expires_at_ms", out);
            out.push(':');
            self.expires_at_ms.json_serialize(out);
            out.push(',');
            norito::json::write_json_string("approvals", out);
            out.push(':');
            self.approvals.json_serialize(out);
            out.push(',');
            norito::json::write_json_string("network_id", out);
            out.push(':');
            self.network_id.json_serialize(out);
            out.push(',');
            json::write_json_string("proposal_nonce", out);
            out.push(':');
            self.proposal_nonce.json_serialize(out);
            out.push(',');
            json::write_json_string("proposal_id", out);
            out.push(':');
            self.proposal_id.json_serialize(out);
            out.push(',');
            json::write_json_string("transaction_ttl_ms", out);
            out.push(':');
            self.transaction_ttl_ms.json_serialize(out);
            out.push('}');
        }

        fn json_serialize_to(
            &self,
            out: &mut dyn json::JsonWriteSink,
        ) -> Result<(), json::BoundedJsonError> {
            out.begin_container()?;
            let result = (|| -> Result<(), norito::json::BoundedJsonError> {
                out.push('{')?;
                json::write_json_string_to("instructions", out)?;
                out.push(':')?;
                self.instructions.json_serialize_to(out)?;
                out.push(',')?;
                json::write_json_string_to("proposed_at_ms", out)?;
                out.push(':')?;
                self.proposed_at_ms.json_serialize_to(out)?;
                out.push(',')?;
                json::write_json_string_to("expires_at_ms", out)?;
                out.push(':')?;
                self.expires_at_ms.json_serialize_to(out)?;
                out.push(',')?;
                json::write_json_string_to("approvals", out)?;
                out.push(':')?;
                self.approvals.json_serialize_to(out)?;
                out.push(',')?;
                json::write_json_string_to("network_id", out)?;
                out.push(':')?;
                self.network_id.json_serialize_to(out)?;
                out.push(',')?;
                json::write_json_string_to("proposal_nonce", out)?;
                out.push(':')?;
                self.proposal_nonce.json_serialize_to(out)?;
                out.push(',')?;
                json::write_json_string_to("proposal_id", out)?;
                out.push(':')?;
                self.proposal_id.json_serialize_to(out)?;
                out.push(',')?;
                json::write_json_string_to("transaction_ttl_ms", out)?;
                out.push(':')?;
                self.transaction_ttl_ms.json_serialize_to(out)?;
                out.push('}')?;
                Ok(())
            })();
            out.end_container();
            result?;
            Ok(())
        }
    }
    impl From<MultisigSpec> for Json {
        fn from(details: MultisigSpec) -> Self {
            Json::new(details)
        }
    }
    impl TryFrom<&Json> for MultisigSpec {
        type Error = norito::Error;
        fn try_from(payload: &Json) -> Result<Self, norito::Error> {
            norito::json::from_str::<Self>(payload.as_ref())
                .map_err(norito::json::Error::into_core_error)
        }
    }
    impl From<MultisigProposalValue> for Json {
        fn from(details: MultisigProposalValue) -> Self {
            Json::new(details)
        }
    }
    impl TryFrom<&Json> for MultisigProposalValue {
        type Error = norito::Error;
        fn try_from(payload: &Json) -> Result<Self, norito::Error> {
            norito::json::from_str::<Self>(payload.as_ref())
                .map_err(norito::json::Error::into_core_error)
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        use iroha_crypto::{Algorithm, KeyPair};
        use std::{
            collections::BTreeMap,
            num::{NonZeroU16, NonZeroU64},
        };

        fn fixture_network() -> NetworkId {
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
                iroha_crypto::Hash::prehashed([0x49; 32]),
            ))
        }
        fn fixture_nonce() -> MultisigProposalNonce {
            MultisigProposalNonce::new([0x71; 32]).unwrap()
        }
        fn fixture_id(account: &AccountId) -> MultisigProposalId {
            MultisigProposalId::derive(&fixture_network(), account, &fixture_nonce())
        }
        fn fixture_key_pair(seed: u8) -> KeyPair {
            assert_ne!(seed, 0, "multisig fixture seeds must be nonzero");
            KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
                .expect("derive multisig fixture key")
        }
        fn fixture_account(seed: u8) -> AccountId {
            AccountId::of(fixture_key_pair(seed).public_key().clone())
        }
        fn sample_spec() -> MultisigSpec {
            let mut signatories = BTreeMap::new();
            signatories.insert(fixture_account(1), 1);
            signatories.insert(fixture_account(2), 1);
            MultisigSpec::new(
                signatories,
                NonZeroU16::new(2).expect("nonzero quorum"),
                NonZeroU64::new(DEFAULT_MULTISIG_TTL_MS).expect("nonzero ttl"),
            )
        }
        fn sample_instruction_box() -> InstructionBox {
            let domain: DomainId =
                DomainId::try_new("multisig", "universal").expect("valid domain");
            let multisig_account = fixture_account(3);
            let spec = sample_spec();
            let register = MultisigRegister::with_account(multisig_account, Some(domain), spec);
            InstructionBox::from(register)
        }
        #[test]
        fn multisig_instruction_batch_hash_matches_sdk_golden() {
            let fixture: norito::json::Value = norito::json::from_str(include_str!(
                "../../../fixtures/multisig/instruction_batch_hash_v1.json"
            ))
            .expect("shared Rust/Kotlin/Java instruction batch fixture");
            assert_eq!(
                fixture["schema"].as_str(),
                Some("iroha.multisig.instruction-batch-hash.v1")
            );
            assert_eq!(fixture["layout_flags"].as_u64(), Some(2));
            let fixture_bytes = |key: &str| {
                let value = fixture[key].as_str().expect("fixture hex string");
                assert_eq!(value.len() % 2, 0, "complete fixture hex bytes");
                value
                    .as_bytes()
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| {
                        u8::from_str_radix(std::str::from_utf8(pair).expect("ASCII hex"), 16)
                            .expect("valid fixture hex byte")
                    })
                    .collect::<Vec<_>>()
            };
            let instructions = vec![InstructionBox::from(CustomInstruction::new(Json::new(())))];
            assert_eq!(
                norito::codec::Encode::encode(&instructions),
                fixture_bytes("instruction_batch_hex"),
                "the complete canonical vector must match the shared Rust-produced bytes",
            );
            assert_eq!(
                HashOf::new(&instructions).as_ref().as_slice(),
                fixture_bytes("instruction_batch_hash_hex"),
                "HashOf<Vec<InstructionBox>> must match the independently checked shared hash",
            );
        }
        #[test]
        fn fixture_account_uses_checked_seed_derivation() {
            let account = fixture_account(42);
            let expected = AccountId::of(fixture_key_pair(42).public_key().clone());
            assert_eq!(account, expected);
            assert!(KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err());
        }

        #[test]
        fn multisig_spec_rejects_every_duplicate_field_before_replacement() {
            let source = json::to_json(&sample_spec()).unwrap();
            for (name, value) in [
                ("signatories", "{}"),
                ("quorum", "1"),
                ("transaction_ttl_ms", "1"),
            ] {
                let duplicate = format!("{{\"{name}\":{value},{}", &source[1..]);
                let error = json::from_str::<MultisigSpec>(&duplicate)
                    .expect_err("duplicate multisig spec field must not replace authority");
                assert!(matches!(error, json::Error::DuplicateField { field } if field == name));
            }
            let escaped = format!("{{\"\\u0071uorum\":1,{}", &source[1..]);
            assert!(matches!(json::from_str::<MultisigSpec>(&escaped),
                Err(json::Error::DuplicateField { field }) if field == "quorum"));
        }

        #[test]
        fn multisig_proposal_rejects_every_duplicate_field_including_null() {
            let expected = MultisigProposalValue {
                network_id: fixture_network(),
                proposal_nonce: fixture_nonce(),
                proposal_id: fixture_id(&fixture_account(3)),
                transaction_ttl_ms: None,
                instructions: vec![sample_instruction_box()],
                proposed_at_ms: 1,
                expires_at_ms: 2,
                approvals: BTreeSet::from([fixture_account(4)]),
            };
            let source = json::to_json(&expected).unwrap();
            for (name, value) in [
                ("instructions", "[]"),
                ("proposed_at_ms", "0"),
                ("expires_at_ms", "0"),
                ("approvals", "[]"),
                ("transaction_ttl_ms", "null"),
            ] {
                let duplicate = format!("{{\"{name}\":{value},{}", &source[1..]);
                let error = json::from_str::<MultisigProposalValue>(&duplicate)
                    .expect_err("duplicate multisig proposal field must not replace authority");
                assert!(matches!(error, json::Error::DuplicateField { field } if field == name));
            }
        }

        #[test]
        fn canonical_multisig_readers_require_nullable_ttl_and_preserve_explicit_null() {
            let spec = sample_spec();
            let source = json::to_json(&spec).unwrap();
            let decoded = json::from_str::<MultisigSpec>(&source).unwrap();
            assert_eq!(decoded, spec);
            assert_eq!(json::to_json(&decoded).unwrap(), source);
            assert!(matches!(json::from_str::<MultisigSpec>("{}"),
                Err(json::Error::MissingField { field }) if field == "signatories"));
            let expected = MultisigProposalValue {
                network_id: fixture_network(),
                proposal_nonce: fixture_nonce(),
                proposal_id: fixture_id(&fixture_account(3)),
                transaction_ttl_ms: None,
                instructions: vec![sample_instruction_box()],
                proposed_at_ms: 1,
                expires_at_ms: 2,
                approvals: BTreeSet::from([fixture_account(4)]),
            };
            let source = json::to_json(&expected).unwrap();
            assert!(source.contains(",\"transaction_ttl_ms\":null"));
            let omitted = source.replace(",\"transaction_ttl_ms\":null", "");
            let decoded = json::from_str::<MultisigProposalValue>(&source).unwrap();
            assert_eq!(decoded, expected);
            assert_eq!(json::to_json(&decoded).unwrap(), source);
            assert!(matches!(json::from_str::<MultisigProposalValue>(&omitted),
                Err(json::Error::MissingField { field }) if field == "transaction_ttl_ms"));
            let propose = MultisigPropose::new(
                fixture_account(3),
                fixture_nonce(),
                vec![sample_instruction_box()],
                None,
            );
            let source = json::to_json(&propose).unwrap();
            assert!(source.contains(",\"transaction_ttl_ms\":null"));
            let decoded = json::from_str::<MultisigPropose>(&source).unwrap();
            assert_eq!(decoded, propose);
            assert_eq!(json::to_json(&decoded).unwrap(), source);
            let omitted = source.replace(",\"transaction_ttl_ms\":null", "");
            assert!(matches!(json::from_str::<MultisigPropose>(&omitted),
                Err(json::Error::MissingField { field }) if field == "transaction_ttl_ms"));
            assert!(matches!(json::from_str::<MultisigProposalValue>("{}"),
                Err(json::Error::MissingField { field }) if field == "network_id"));
        }

        fn allocation_limits(bytes: usize) -> norito::DecodeLimits {
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, usize::MAX)
        }

        #[test]
        fn multisig_signatory_json_preserves_original_refusal_at_every_allocation_limit() {
            let expected = sample_spec();
            let source = json::to_json(&expected).unwrap();
            let (baseline, usage) =
                norito::core::with_decode_limits_measured(allocation_limits(usize::MAX), || {
                    json::from_str::<MultisigSpec>(&source)
                });
            assert_eq!(baseline.unwrap(), expected);
            let demand = usage.total_allocated_bytes();
            assert!(demand > 0);
            for limit in 0..demand {
                let error =
                    norito::core::with_decode_limits_measured(allocation_limits(limit), || {
                        json::from_str::<MultisigSpec>(&source)
                    })
                    .0
                    .expect_err("every smaller original allocation limit must refuse");
                let original = error.into_core_error();
                let Some(norito::core::DecodeResourceError::TotalAllocationExceeded {
                    attempted,
                    limit: actual_limit,
                }) = original.decode_resource_error()
                else {
                    panic!(
                        "signatory account decoding erased original refusal at {limit}: {original:?}"
                    );
                };
                assert_eq!(actual_limit, u64::try_from(limit).unwrap());
                assert!(attempted > actual_limit);
            }
            let (retry, usage) =
                norito::core::with_decode_limits_measured(allocation_limits(demand), || {
                    json::from_str::<MultisigSpec>(&source)
                });
            assert_eq!(retry.unwrap(), expected);
            assert_eq!(usage.total_allocated_bytes(), demand);
            let malformed = source.replacen(&fixture_account(1).to_string(), "invalid-account", 1);
            let error = json::from_str::<MultisigSpec>(&malformed).unwrap_err();
            assert!(!error.is_decode_resource_limit());
        }

        fn assert_metadata_refusal_and_retry<T: std::fmt::Debug + PartialEq>(
            payload: &Json,
            expected: &T,
            decode: impl Fn(&Json) -> Result<T, norito::Error>,
        ) {
            let source_pointer = payload.as_ref().as_ptr();
            let (baseline, usage) =
                norito::core::with_decode_limits_measured(allocation_limits(usize::MAX), || {
                    decode(payload)
                });
            assert_eq!(&baseline.unwrap(), expected);
            let demand = usage.total_allocated_bytes();
            assert!(demand > 0);
            for limit in [0, 1, demand - 1] {
                let context = norito::core::DecodeBudgetContext::new(allocation_limits(
                    demand.checked_mul(4).unwrap(),
                ));
                let error = context
                    .with(|| {
                        norito::core::with_decode_limits_measured(allocation_limits(limit), || {
                            decode(payload)
                        })
                    })
                    .0
                    .expect_err("actual metadata reader must refuse its original inner limit");
                let Some(norito::core::DecodeResourceError::TotalAllocationExceeded {
                    attempted,
                    limit: actual_limit,
                }) = error.decode_resource_error()
                else {
                    panic!("metadata conversion erased original resource fields: {error:?}");
                };
                assert_eq!(actual_limit, u64::try_from(limit).unwrap());
                assert!(attempted > actual_limit);
                let before_retry = context.consumed_allocated_bytes();
                assert_eq!(&context.with(|| decode(payload)).unwrap(), expected);
                assert_eq!(
                    context.consumed_allocated_bytes() - before_retry,
                    u64::try_from(demand).unwrap()
                );
                assert_eq!(payload.as_ref().as_ptr(), source_pointer);
            }
        }

        #[test]
        fn multisig_spec_metadata_keeps_original_resource_fields_and_same_context_retry() {
            let expected = sample_spec();
            let payload = Json::try_new(expected.clone()).unwrap();
            assert_metadata_refusal_and_retry(&payload, &expected, |value| {
                MultisigSpec::try_from(value)
            });
        }

        #[test]
        fn multisig_proposal_metadata_keeps_original_resource_fields_and_same_context_retry() {
            let expected = MultisigProposalValue {
                network_id: fixture_network(),
                proposal_nonce: fixture_nonce(),
                proposal_id: fixture_id(&fixture_account(3)),
                transaction_ttl_ms: None,
                instructions: vec![sample_instruction_box()],
                proposed_at_ms: 1,
                expires_at_ms: 2,
                approvals: BTreeSet::from([fixture_account(4)]),
            };
            let payload = Json::try_new(expected.clone()).unwrap();
            assert_metadata_refusal_and_retry(&payload, &expected, |value| {
                MultisigProposalValue::try_from(value)
            });
        }

        #[test]
        fn multisig_metadata_values_support_bounded_json() {
            let spec = sample_spec();
            let encoded_spec = Json::try_new(spec.clone()).expect("bounded multisig spec JSON");
            assert_eq!(
                MultisigSpec::try_from(&encoded_spec).expect("decode bounded multisig spec JSON"),
                spec
            );

            let proposal = MultisigProposalValue {
                network_id: fixture_network(),
                proposal_nonce: fixture_nonce(),
                proposal_id: fixture_id(&fixture_account(3)),
                transaction_ttl_ms: None,
                instructions: vec![sample_instruction_box()],
                proposed_at_ms: 1,
                expires_at_ms: 2,
                approvals: BTreeSet::from([fixture_account(4)]),
            };
            let encoded_proposal =
                Json::try_new(proposal.clone()).expect("bounded multisig proposal JSON");
            assert_eq!(
                MultisigProposalValue::try_from(&encoded_proposal)
                    .expect("decode bounded multisig proposal JSON"),
                proposal
            );
        }

        #[test]
        fn try_from_instruction_box_roundtrip() {
            let instruction_box = sample_instruction_box();
            let decoded = MultisigInstructionBox::try_from(&instruction_box)
                .expect("decode multisig instruction");
            match decoded {
                MultisigInstructionBox::Register(register) => {
                    assert_eq!(register.spec.signatories.len(), 2);
                }
                _ => panic!("expected register variant"),
            }
        }
        #[test]
        fn custom_multisig_conversion_preserves_decode_resource_identity() {
            let instruction = sample_instruction_box();
            let expected = MultisigInstructionBox::try_from(&instruction).unwrap();
            norito::with_decode_limits_scope(
                norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
                || {
                    let error = MultisigInstructionBox::try_from(&instruction)
                        .expect_err("the actual JSON decoder must honor its zero-allocation scope");
                    assert!(
                        matches!(
                            error.decode_resource_error(),
                            Some(norito::core::DecodeResourceError::TotalAllocationExceeded {
                                limit: 0,
                                ..
                            })
                        ),
                        "original JSON refusal was erased: {error:?}",
                    );
                },
            );
            assert_eq!(
                MultisigInstructionBox::try_from(&instruction).unwrap(),
                expected
            );
            let malformed = Json::new(norito::json!({"UnknownMultisigVariant": {}}));
            let error = MultisigInstructionBox::try_from(&malformed)
                .expect_err("unknown variants remain deterministic errors");
            assert!(error.decode_resource_error().is_none());
            assert!(!norito::core::decode_error_matches_active_limits(&error));
        }
        #[test]
        fn multisig_register_json_includes_account_field() {
            let domain: DomainId =
                DomainId::try_new("multisig", "universal").expect("valid domain");
            let multisig_account = fixture_account(42);
            let spec = sample_spec();
            let register = MultisigRegister::with_account(multisig_account, Some(domain), spec);
            let rendered =
                norito::json::to_json(&register).expect("multisig register should serialize");
            assert!(
                rendered.contains("\"account\""),
                "account field missing from serialized json: {rendered}"
            );
            assert!(
                rendered.contains("\"home_domain\""),
                "home_domain field missing from serialized json: {rendered}"
            );
        }
        #[test]
        fn multisig_register_uaid_is_explicit_and_roundtrips_exact_native_frames() {
            use iroha_data_model::nexus::UniversalAccountId;
            let uaid =
                UniversalAccountId::from_hash(iroha_crypto::Hash::new(b"multisig-register-uaid"));
            for uaid in [None, Some(uaid)] {
                let register =
                    MultisigRegister::with_account(fixture_account(47), None, sample_spec())
                        .with_uaid(uaid);
                let encoded = norito::to_bytes(&register).expect("typed wire");
                let decoded: MultisigRegister = norito::decode_from_bytes(&encoded).unwrap();
                assert_eq!(decoded, register);
                let json = norito::json::to_json(&register).unwrap();
                assert!(json.contains("\"uaid\":"));
                assert_eq!(
                    norito::json::from_str::<MultisigRegister>(&json).unwrap(),
                    register
                );
                let outer = InstructionBox::from(register.clone());
                assert_eq!(
                    MultisigInstructionBox::try_from(&outer).unwrap(),
                    MultisigInstructionBox::Register(register.clone())
                );
                let duplicate = format!("{{\"uaid\":null,{}", &json[1..]);
                assert!(norito::json::from_str::<MultisigRegister>(&duplicate).is_err());
                let missing = norito::json!({
                    "account": (register.account.clone()),
                    "home_domain": null,
                    "spec": (register.spec.clone())
                });
                assert!(norito::json::from_value::<MultisigRegister>(missing).is_err());
            }
        }
        #[test]
        fn multisig_register_json_requires_account_field() {
            let spec = sample_spec();
            let spec_json = norito::json::to_json(&spec).expect("spec should serialize");
            let payload = format!(r#"{{"spec": {spec_json}}}"#);
            let err = norito::json::from_str::<MultisigRegister>(&payload)
                .expect_err("missing account should be rejected");
            let rendered = err.to_string();
            assert!(
                rendered.contains("account"),
                "missing account error should mention account field: {rendered}"
            );
        }
        #[test]
        fn multisig_register_from_spec_names_the_derived_identity() {
            let domain: DomainId = DomainId::try_new("derived", "universal").expect("valid domain");
            let spec = sample_spec();
            let register = MultisigRegister::from_spec(Some(domain.clone()), spec.clone())
                .expect("the sample specification derives an identity");
            assert_eq!(register.home_domain.as_ref(), Some(&domain));
            assert_eq!(register.account, spec.account_id().expect("identity"));
            let policy = spec
                .policy()
                .expect("the sample specification forms a policy");
            assert_eq!(register.account, AccountId::new_multisig(policy.clone()));
            assert_eq!(policy.threshold(), spec.quorum.get());
            assert_eq!(policy.members().len(), spec.signatories.len());
            // The TTL is not part of the identity; a signatory weight is.
            let mut slower = spec.clone();
            slower.transaction_ttl_ms = NonZeroU64::new(1).expect("nonzero TTL");
            assert_eq!(slower.account_id(), spec.account_id());
            let mut heavier = spec.clone();
            *heavier.signatories.values_mut().next().expect("signatory") += 1;
            assert_ne!(heavier.account_id(), spec.account_id());
        }
        #[test]
        fn multisig_spec_without_a_policy_derives_no_identity() {
            let spec = sample_spec();
            let nested = MultisigSpec::new(
                BTreeMap::from([(spec.account_id().expect("identity"), 1)]),
                NonZeroU16::new(1).expect("nonzero quorum"),
                spec.transaction_ttl_ms,
            );
            assert!(matches!(
                nested.account_id(),
                Err(MultisigSpecAccountError::Signatory(_))
            ));
            let unreachable = MultisigSpec::new(
                spec.signatories.clone(),
                NonZeroU16::MAX,
                spec.transaction_ttl_ms,
            );
            assert!(matches!(
                unreachable.account_id(),
                Err(MultisigSpecAccountError::Policy(
                    MultisigPolicyError::ThresholdExceedsTotal { .. }
                ))
            ));
            assert!(MultisigRegister::from_spec(None, unreachable).is_err());
        }
        #[test]
        fn multisig_register_json_defaults_home_domain_to_none() {
            let account = fixture_account(7);
            let account_json = norito::json::to_json(&account).expect("account json");
            let spec = sample_spec();
            let spec_json = norito::json::to_json(&spec).expect("spec json");
            let payload =
                format!(r#"{{"account": {account_json}, "spec": {spec_json}, "uaid": null}}"#);
            let register = norito::json::from_str::<MultisigRegister>(&payload)
                .expect("missing home_domain should default to none");
            assert_eq!(register.home_domain, None);
        }
        #[test]
        fn multisig_cancel_instruction_roundtrip_preserves_target_hash() {
            let multisig_account = fixture_account(11);
            let instructions_hash = HashOf::new(&vec![sample_instruction_box()]);
            let cancel = MultisigCancel::new(
                multisig_account.clone(),
                fixture_id(&multisig_account.clone()),
                instructions_hash,
            );
            let instruction_box = InstructionBox::from(cancel.clone());
            let decoded = MultisigInstructionBox::try_from(&instruction_box)
                .expect("decode multisig cancel instruction");
            match decoded {
                MultisigInstructionBox::Cancel(decoded_cancel) => {
                    assert_eq!(decoded_cancel.account, multisig_account);
                    assert_eq!(decoded_cancel.instructions_hash, cancel.instructions_hash);
                }
                _ => panic!("expected cancel variant"),
            }
        }
        #[test]
        fn multisig_invalidate_outstanding_instruction_roundtrips_exact_account() {
            let multisig_account = fixture_account(13);
            let invalidate = MultisigInvalidateOutstanding::new(multisig_account.clone());
            let instruction_box = InstructionBox::from(invalidate);
            let decoded = MultisigInstructionBox::try_from(&instruction_box)
                .expect("decode multisig invalidation instruction");
            match &decoded {
                MultisigInstructionBox::InvalidateOutstanding(decoded) => {
                    assert_eq!(decoded.account, multisig_account);
                }
                _ => panic!("expected invalidate-outstanding variant"),
            }
            let json = norito::json::to_json(&decoded)
                .expect("encode multisig invalidation instruction JSON");
            assert_eq!(
                norito::json::to_json_bounded(&decoded, json.len())
                    .expect("encode bounded multisig invalidation instruction JSON"),
                json
            );
            assert!(json.contains("\"InvalidateOutstanding\""));
            let decoded_json = norito::json::from_str::<MultisigInstructionBox>(&json)
                .expect("decode multisig invalidation instruction JSON");
            assert_eq!(decoded_json, decoded);
        }
        #[test]
        fn multisig_terminal_state_roundtrip_preserves_status() {
            let multisig_account = fixture_account(12);
            let instructions = vec![sample_instruction_box()];
            let instructions_hash = HashOf::new(&instructions);
            let proposal = MultisigProposalValue {
                network_id: fixture_network(),
                proposal_nonce: fixture_nonce(),
                proposal_id: fixture_id(&fixture_account(3)),
                transaction_ttl_ms: None,
                instructions,
                proposed_at_ms: 1_700_000_000_000,
                expires_at_ms: 1_700_000_060_000,
                approvals: BTreeSet::from([multisig_account.clone()]),
            };
            let terminal = MultisigProposalTerminalState::new(
                multisig_account.clone(),
                fixture_id(&multisig_account.clone()),
                instructions_hash,
                proposal.clone(),
                MultisigProposalTerminalStatus::Canceled,
                1_700_000_010_000,
            );
            let bytes = norito::to_bytes(&terminal).expect("encode terminal state");
            let decoded = norito::decode_from_bytes::<MultisigProposalTerminalState>(&bytes)
                .expect("decode terminal state");
            assert_eq!(decoded.multisig_account_id, multisig_account);
            assert_eq!(decoded.instructions_hash, instructions_hash);
            assert_eq!(decoded.proposal, proposal);
            assert_eq!(decoded.status, MultisigProposalTerminalStatus::Canceled);
            assert_eq!(decoded.terminal_at_ms, 1_700_000_010_000);
        }
        #[test]
        fn multisig_terminal_execution_state_roundtrip_preserves_binding() {
            let multisig_account = fixture_account(13);
            let instructions = vec![sample_instruction_box()];
            let instructions_hash = HashOf::new(&instructions);
            let terminal = MultisigProposalTerminalState::new(
                multisig_account.clone(),
                fixture_id(&multisig_account.clone()),
                instructions_hash,
                MultisigProposalValue {
                    network_id: fixture_network(),
                    proposal_nonce: fixture_nonce(),
                    proposal_id: fixture_id(&fixture_account(3)),
                    transaction_ttl_ms: None,
                    instructions,
                    proposed_at_ms: 1_700_000_000_000,
                    expires_at_ms: 1_700_000_060_000,
                    approvals: BTreeSet::new(),
                },
                MultisigProposalTerminalStatus::Finalized,
                1_700_000_010_000,
            );
            let execution = MultisigProposalTerminalExecutionStateV1::new(
                terminal.clone(),
                multisig_account.clone(),
                42,
                [0xabu8; 32],
            );
            let bytes = norito::to_bytes(&execution).expect("encode terminal execution state");
            let decoded =
                norito::decode_from_bytes::<MultisigProposalTerminalExecutionStateV1>(&bytes)
                    .expect("decode terminal execution state");
            assert_eq!(decoded.terminal, terminal);
            assert_eq!(decoded.entrypoint_account_id, multisig_account);
            assert_eq!(decoded.terminal_block_height, 42);
            assert_eq!(decoded.terminal_entrypoint_hash, [0xabu8; 32]);
        }
        #[test]
        fn multisig_approval_outcome_roundtrip_preserves_resolution_and_binding() {
            let entrypoint_account = fixture_account(14);
            let resolved_account = fixture_account(15);
            let instructions_hash = HashOf::new(&vec![sample_instruction_box()]);
            let outcome = MultisigApprovalOutcomeV1::new(
                entrypoint_account.clone(),
                resolved_account.clone(),
                fixture_id(&resolved_account.clone()),
                instructions_hash,
                MultisigApprovalOutcomeStatusV1::Executed,
                43,
                [0xcdu8; 32],
            );
            let bytes = norito::to_bytes(&outcome).expect("encode approval outcome");
            let decoded = norito::decode_from_bytes::<MultisigApprovalOutcomeV1>(&bytes)
                .expect("decode approval outcome");
            assert_eq!(decoded.entrypoint_account_id, entrypoint_account);
            assert_eq!(decoded.resolved_multisig_account_id, resolved_account);
            assert_eq!(decoded.instructions_hash, instructions_hash);
            assert_eq!(decoded.status, MultisigApprovalOutcomeStatusV1::Executed);
            assert_eq!(decoded.block_height, 43);
            assert_eq!(decoded.entrypoint_hash, [0xcdu8; 32]);
        }

        mod checked_refusal_oracle {
            // Test-only refusal oracle over the sole ordinary writer and original borrowed graph.

            use norito::json::{BoundedJsonError, JsonSerialize, JsonWriteSink};

            pub const ORIGINAL_DEPTH: usize = 7;
            pub struct OriginalSink {
                pub(crate) text: String,
                pub(crate) depth: usize,
                cap: usize,
                deny_entry: Option<usize>,
                entries: usize,
            }
            impl OriginalSink {
                pub(crate) fn new(cap: usize) -> Self {
                    Self {
                        text: String::new(),
                        depth: ORIGINAL_DEPTH,
                        cap,
                        deny_entry: None,
                        entries: 0,
                    }
                }
            }
            impl JsonWriteSink for OriginalSink {
                fn push(&mut self, value: char) -> Result<(), BoundedJsonError> {
                    self.push_str(value.encode_utf8(&mut [0; 4]))
                }
                fn push_str(&mut self, value: &str) -> Result<(), BoundedJsonError> {
                    if self
                        .text
                        .len()
                        .checked_add(value.len())
                        .is_none_or(|len| len > self.cap)
                    {
                        return Err(BoundedJsonError::BodyTooLarge);
                    }
                    self.text.push_str(value);
                    Ok(())
                }
                fn begin_container(&mut self) -> Result<(), BoundedJsonError> {
                    self.entries += 1;
                    if self.deny_entry == Some(self.entries) {
                        return Err(BoundedJsonError::Unsupported);
                    }
                    self.depth += 1;
                    Ok(())
                }
                fn end_container(&mut self) {
                    assert!(
                        self.depth > ORIGINAL_DEPTH,
                        "writer cannot release inherited caller depth"
                    );
                    self.depth -= 1;
                }
            }
            /// Retain exact bytes/errors/depth on every byte cap and every actual entry refusal.
            pub fn audit_write(
                ordinary: &str,
                write: impl Fn(&mut dyn JsonWriteSink) -> Result<(), BoundedJsonError>,
            ) {
                for cap in 0..ordinary.len() {
                    let mut sink = OriginalSink::new(cap);
                    assert_eq!(
                        write(&mut sink),
                        Err(BoundedJsonError::BodyTooLarge),
                        "exact byte refusal at {cap}"
                    );
                    assert_eq!(
                        sink.depth, ORIGINAL_DEPTH,
                        "original inherited depth at byte cap {cap}"
                    );
                    assert!(
                        ordinary.starts_with(&sink.text),
                        "unchanged canonical prefix at {cap}"
                    );
                }
                let mut sink = OriginalSink::new(ordinary.len());
                assert_eq!(write(&mut sink), Ok(()));
                assert_eq!(sink.text, ordinary);
                assert_eq!(sink.depth, ORIGINAL_DEPTH);
                for denied in 1..=sink.entries {
                    let mut refused = OriginalSink::new(usize::MAX);
                    refused.deny_entry = Some(denied);
                    assert_eq!(
                        write(&mut refused),
                        Err(BoundedJsonError::Unsupported),
                        "actual entry {denied}"
                    );
                    assert_eq!(
                        refused.depth, ORIGINAL_DEPTH,
                        "every entered level must release on child admission refusal {denied}"
                    );
                    assert!(ordinary.starts_with(&refused.text));
                }
                // Retry the same borrowed graph with a fresh test sink; no decode or copied source.
                let mut retry = OriginalSink::new(ordinary.len());
                assert_eq!(write(&mut retry), Ok(()));
                assert_eq!(retry.text, ordinary);
                assert_eq!(retry.depth, ORIGINAL_DEPTH);
            }
            /// Observe the same owning object via ordinary and checked canonical writers.
            pub fn audit<T: JsonSerialize + ?Sized>(value: &T) {
                let original = std::ptr::from_ref(value);
                let mut ordinary = String::new();
                value.json_serialize(&mut ordinary);
                audit_write(&ordinary, |out| value.json_serialize_to(out));
                assert!(std::ptr::eq(std::ptr::from_ref(value), original));
            }
        }
        use checked_refusal_oracle::audit;

        #[test]
        fn original_multisig_spec_checked_container_retains_original_signers_and_depth() {
            let value = sample_spec();
            audit(&value);
        }
        #[test]
        fn original_multisig_proposal_checked_container_retains_original_instructions_and_depth() {
            let value = MultisigProposalValue {
                instructions: vec![
                    iroha_data_model::isi::Log::new(
                        iroha_data_model::Level::INFO,
                        "original".into(),
                    )
                    .into(),
                ],
                proposed_at_ms: 17,
                expires_at_ms: 23,
                approvals: [fixture_account(1), fixture_account(2)].into(),
                network_id: fixture_network(),
                proposal_nonce: fixture_nonce(),
                proposal_id: fixture_id(&fixture_account(3)),
                transaction_ttl_ms: None,
            };
            let pointer = value.instructions.as_ptr();
            audit(&value);
            assert_eq!(value.instructions.as_ptr(), pointer);
        }
        #[test]
        fn original_multisig_instruction_checked_container_retains_every_variant_and_depth() {
            let account = fixture_account(3);
            let instructions: Vec<InstructionBox> = vec![
                iroha_data_model::isi::Log::new(iroha_data_model::Level::INFO, "original".into())
                    .into(),
            ];
            let hash = HashOf::new(&instructions);
            audit(&MultisigInstructionBox::Register(MultisigRegister::new(
                account.clone(),
                None::<DomainId>,
                sample_spec(),
            )));
            audit(&MultisigInstructionBox::Propose(MultisigPropose {
                proposal_nonce: fixture_nonce(),
                account: account.clone(),
                instructions,
                transaction_ttl_ms: NonZeroU64::new(17),
            }));
            audit(&MultisigInstructionBox::Approve(MultisigApprove {
                proposal_id: fixture_id(&account),
                account: account.clone(),
                instructions_hash: hash,
            }));
            audit(&MultisigInstructionBox::Cancel(MultisigCancel {
                proposal_id: fixture_id(&account),
                account: account.clone(),
                instructions_hash: hash,
            }));
            audit(&MultisigInstructionBox::InvalidateOutstanding(
                MultisigInvalidateOutstanding { account },
            ));
        }
    }
}
