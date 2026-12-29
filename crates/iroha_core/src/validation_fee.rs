//! Validator-side enforcement for chain-level validation-fee policy.

use core::fmt;

use hex;
use iroha_crypto::{Hash, HashOf, blake2::Blake2b512};
#[cfg(test)]
use iroha_data_model::validation_fee::{
    VALIDATION_FEE_PLAIN_MAX_MEMBERS_V1, ValidationFeePlainElectorateEligibilityRuleV1,
    ValidationFeePlainElectorateMemberV1, ValidationFeePlainElectorateRulesV1,
    ValidationFeePlainElectorateSnapshotV1,
};
use iroha_data_model::{
    ValidationFail,
    account::AccountId,
    asset::AssetDefinitionId,
    block::BlockHeader,
    isi::{
        InstructionBox, TransferAssetBatch, TransferBox,
        governance::{
            ApproveGovernanceProposal, CastParliamentBallot, EnactReferendum, FinalizeReferendum,
            ProposeValidationFeePayoutLifecycle, ProposeValidationFeePolicy,
        },
        register::RegisterBox,
        repo::{RepoInstructionBox, RepoIsi, ReverseRepoIsi},
        settlement::{
            DvpIsi, PvpIsi, SetFxCorridorPolicy, SettleFxCorridor, SettlementInstructionBox,
        },
    },
    metadata::Metadata,
    prelude::*,
    transaction::{Executable, ExecutableBatchItem, SignedTransaction},
    validation_fee::{
        VALIDATION_FEE_INSTRUCTION_INDEX_METADATA_KEY, VALIDATION_FEE_POLICY_HASH_METADATA_KEY,
        VALIDATION_FEE_POLICY_VERSION_METADATA_KEY,
        VALIDATION_FEE_TRANSFER_ENTRY_INDEX_METADATA_KEY, ValidationFeeChargingMode,
        ValidationFeeFinalizationEvidenceV1, ValidationFeeGovernanceVotingModeV1,
        ValidationFeeMultisigMarkerV1, ValidationFeeParliamentAuthorizationV1,
        ValidationFeePolicyRegistryEntryV1, ValidationFeePolicyRegistryV1, ValidationFeePolicyV1,
        ValidationFeeTreasuryPayoutBindingV1,
    },
};
use iroha_executor_data_model::isi::multisig::MultisigInstructionBox;
use iroha_primitives::numeric::{Numeric, NumericSpec, Quantity};
use ivm::state_value::{
    MAX_STATE_VALUE_RECORD_BYTES, StateValueAtomV1, StateValueKindV1, StateValueNodeV1,
    StateValueRecordV1, StateValueSchemaV1, state_value_schema_hash_v1,
};
use mv::storage::StorageReadOnly;
use sha2::{Digest as _, Sha256};

use crate::{
    smartcontracts::isi::triggers::{
        set::{ExecutableRef, SetReadOnly as _},
        specialized::LoadedActionTrait as _,
        trigger_is_enabled,
    },
    state::{StateTransaction, WorldReadOnly},
    tx::TransactionRejectionReason,
};

const VALIDATION_FEE_TREASURY_PAYOUT_EXEMPTION_CLASS: &str = "TREASURY_PAYOUT";
/// Contract-visible, consensus-owned nominal fee-credit balance.
///
/// The leaf is stored below the immutable contract-address scope used by the IVM host:
/// `sc/{Hash(contract_address_string)}/AvailableValidationFeeCredit`.
pub(crate) const VALIDATION_FEE_CREDIT_STATE_LEAF: &str = "AvailableValidationFeeCredit";
pub(crate) const VALIDATION_FEE_CREDIT_ASSET_STATE_LEAF: &str =
    "AvailableValidationFeeAssetDefinitionId";
pub(crate) const VALIDATION_FEE_PAYOUT_WRAPPER_ENTRYPOINT_PERMISSION: &str =
    "CanInvokeContractEntrypoint";
pub(crate) const VALIDATION_FEE_POOL_SWAP_ENTRYPOINT: &str = "swap_exact_in_quote_public";

fn enacted_payout_binding_for_contract<'a>(
    state_transaction: &'a StateTransaction<'_, '_>,
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
) -> Option<&'a ValidationFeeTreasuryPayoutBindingV1> {
    state_transaction
        .world
        .governance_proposals
        .iter()
        .filter(|(_, proposal)| proposal.status == crate::state::GovernanceProposalStatus::Enacted)
        .find_map(|(_, proposal)| {
            let iroha_data_model::governance::types::ProposalKind::ValidationFeePayoutLifecycle(
                lifecycle,
            ) = &proposal.kind
            else {
                return None;
            };
            (&lifecycle.payout_binding.contract_address == contract_address)
                .then_some(&lifecycle.payout_binding)
        })
}

/// Whether an enacted payout lifecycle pins this active contract address.
pub(crate) fn is_enacted_validation_fee_payout_contract(
    state_transaction: &StateTransaction<'_, '_>,
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
) -> bool {
    enacted_payout_binding_for_contract(state_transaction, contract_address).is_some()
}

/// Whether an enacted payout lifecycle pins this exact scheduled trigger.
pub(crate) fn is_enacted_validation_fee_payout_trigger(
    state_transaction: &StateTransaction<'_, '_>,
    trigger_id: &iroha_data_model::trigger::TriggerId,
) -> bool {
    let Some(action) = state_transaction
        .world
        .triggers
        .time_triggers()
        .get(trigger_id)
    else {
        return false;
    };
    let ExecutableRef::ContractCall(invocation) = action.executable() else {
        return false;
    };
    let Some(binding) =
        enacted_payout_binding_for_contract(state_transaction, &invocation.contract_address)
    else {
        return false;
    };
    action.authority() == &binding.treasury_account_id
        && invocation.entrypoint == binding.entrypoint.as_ref()
        && trigger_is_enabled(action.metadata())
}

/// Whether a new scheduled invocation would duplicate an enacted payout path.
pub(crate) fn is_enacted_validation_fee_payout_invocation(
    state_transaction: &StateTransaction<'_, '_>,
    invocation: &iroha_data_model::transaction::executable::ContractInvocation,
) -> bool {
    let Some(binding) =
        enacted_payout_binding_for_contract(state_transaction, &invocation.contract_address)
    else {
        return false;
    };
    let Some(active_code_hash) = state_transaction
        .world
        .contract_instances
        .get(&invocation.contract_address)
        .copied()
    else {
        return false;
    };
    invocation.expected_code_hash == active_code_hash
        && invocation.entrypoint == binding.entrypoint.as_ref()
        && invocation.arguments.is_none()
}

fn trigger_id_from_permission(
    permission: &iroha_data_model::permission::Permission,
) -> Option<iroha_data_model::trigger::TriggerId> {
    iroha_executor_data_model::permission::trigger::CanUnregisterTrigger::try_from(permission)
        .map(|token| token.trigger)
        .or_else(|_| {
            iroha_executor_data_model::permission::trigger::CanModifyTrigger::try_from(permission)
                .map(|token| token.trigger)
        })
        .or_else(|_| {
            iroha_executor_data_model::permission::trigger::CanExecuteTrigger::try_from(permission)
                .map(|token| token.trigger)
        })
        .or_else(|_| {
            iroha_executor_data_model::permission::trigger::CanModifyTriggerMetadata::try_from(
                permission,
            )
            .map(|token| token.trigger)
        })
        .ok()
}

/// Whether a permission would delegate control of an enacted payout trigger.
pub(crate) fn permission_targets_enacted_validation_fee_payout_trigger(
    state_transaction: &StateTransaction<'_, '_>,
    permission: &iroha_data_model::permission::Permission,
) -> bool {
    trigger_id_from_permission(permission).is_some_and(|trigger_id| {
        is_enacted_validation_fee_payout_trigger(state_transaction, &trigger_id)
    })
}

/// Return the sole direct account allowed to hold one of an enacted payout
/// lifecycle's exact wrapper, pool-selector, or typed asset-effect tokens.
pub(crate) fn enacted_validation_fee_payout_runtime_permission_owner(
    state_transaction: &StateTransaction<'_, '_>,
    permission: &iroha_data_model::permission::Permission,
) -> Option<AccountId> {
    if let Ok(scoped) =
        iroha_executor_data_model::permission::smart_contract::CanInvokeContractEntrypoint::try_from(
            permission,
        )
    {
        return state_transaction
            .world
            .governance_proposals
            .iter()
            .filter(|(_, proposal)| {
                proposal.status == crate::state::GovernanceProposalStatus::Enacted
            })
            .find_map(|(_, proposal)| {
                let iroha_data_model::governance::types::ProposalKind::ValidationFeePayoutLifecycle(
                    lifecycle,
                ) = &proposal.kind
                else {
                    return None;
                };
                let binding = &lifecycle.payout_binding;
                let wrapper_selector = scoped.contract == binding.contract_address
                    && scoped.entrypoint == binding.entrypoint.as_ref();
                let pool_selector = scoped.contract.subject_id() == binding.pool_vault_account_id
                    && scoped.entrypoint == VALIDATION_FEE_POOL_SWAP_ENTRYPOINT;
                (wrapper_selector || pool_selector).then(|| binding.treasury_account_id.clone())
            });
    }
    let transfer =
        iroha_executor_data_model::permission::asset::CanTransferAsset::try_from(permission)
            .ok()?;
    state_transaction
        .world
        .governance_proposals
        .iter()
        .filter(|(_, proposal)| proposal.status == crate::state::GovernanceProposalStatus::Enacted)
        .find_map(|(_, proposal)| {
            let iroha_data_model::governance::types::ProposalKind::ValidationFeePayoutLifecycle(
                lifecycle,
            ) = &proposal.kind
            else {
                return None;
            };
            let binding = &lifecycle.payout_binding;
            let wrapper_sbd_asset = iroha_data_model::asset::AssetId::new(
                binding.sbd_asset_id.clone(),
                binding.treasury_account_id.clone(),
            );
            (transfer.asset == wrapper_sbd_asset).then(|| binding.pool_vault_account_id.clone())
        })
}

/// Exact nominal protocol-fee value validated from a signed transaction payload.
///
/// This is an admission fact, not a balance mutation. Callers persist it only after the signed
/// transaction and all of its data triggers have completed successfully.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidationFeeCredit {
    treasury_account_id: AccountId,
    fee_asset_definition_id: AssetDefinitionId,
    asset_scale: u8,
    amount: Quantity,
}

impl ValidationFeeCredit {
    fn from_policy_minor_units(
        treasury_account_id: AccountId,
        fee_asset_definition_id: AssetDefinitionId,
        asset_scale: u8,
        minor_units: u64,
    ) -> Result<Self, ValidationFeeAdmissionError> {
        Ok(Self {
            treasury_account_id,
            fee_asset_definition_id,
            asset_scale,
            amount: quantity_from_policy_minor_units(minor_units, asset_scale)?,
        })
    }
}

fn quantity_from_policy_minor_units(
    minor_units: u64,
    asset_scale: u8,
) -> Result<Quantity, ValidationFeeAdmissionError> {
    // V1 policy arithmetic is explicitly a u64 minor-unit protocol. Convert once at that
    // boundary; the consensus-owned durable balance remains a nominal Quantity thereafter.
    let value = Numeric::try_new(minor_units, u32::from(asset_scale)).map_err(|_| {
        ValidationFeeAdmissionError::InvalidPolicyInvariant(
            "validation-fee policy minor-unit scalar is outside the nominal Quantity domain",
        )
    })?;
    Quantity::from_canonical_numeric(value).map_err(|_| {
        ValidationFeeAdmissionError::InvalidPolicyInvariant(
            "validation-fee policy minor-unit scalar is negative",
        )
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ValidationFeeAdmissionError {
    MalformedPolicyRegistryParameter,
    InvalidPolicyRegistry(String),
    InvalidPolicyInvariant(&'static str),
    WrongPolicyNetwork {
        expected: String,
        found: String,
    },
    MissingPolicyGenesis,
    WrongPolicyGenesis {
        expected_hash_hex: String,
        found_hash_hex: String,
    },
    PolicyExpired {
        expires_after_height: u64,
        current_height: u64,
    },
    TreasuryPayoutRequiresActiveContractSubject {
        treasury_account_id: String,
    },
    MalformedCreditBalance {
        state_key: String,
    },
    MalformedCreditAssetBinding {
        state_key: String,
    },
    CreditAssetBindingMismatch {
        expected_asset_definition_id: String,
        observed_asset_definition_id: String,
    },
    MissingCreditAssetDefinition {
        asset_definition_id: String,
    },
    CreditAssetNumericSpecMismatch {
        asset_definition_id: String,
        expected_scale: u8,
        observed_scale: Option<u32>,
    },
    CreditAmountOutsideAssetSpec {
        asset_definition_id: String,
        amount: Quantity,
        allowed_scale: u8,
    },
    CreditBalanceOverflow {
        current: Quantity,
        additional: Quantity,
    },
    InsufficientCreditBalance {
        available: Quantity,
        requested: Quantity,
    },
    PolicyHashFailed,
    UnsupportedExecutable,
    NonMinorUnitAmount {
        instruction_index: usize,
        scale: u32,
        policy_scale: u8,
    },
    AmountTooLarge {
        instruction_index: usize,
    },
    RequiredFeeOverflow,
    MissingFee {
        required_minor_units: u64,
    },
    MissingFeeInstructionCoordinate,
    DuplicateFeeInstructions {
        count: usize,
    },
    WrongFeeAmount {
        expected_minor_units: u64,
        observed_minor_units: u64,
    },
    FeeInstructionNotFound {
        instruction_index: usize,
        entry_index: Option<usize>,
    },
    AmbiguousFeeInstructionCoordinate {
        instruction_index: usize,
        entry_index: Option<usize>,
    },
    OpaqueDeferredFeeAssetTransfer {
        execution_account_id: String,
        instruction_index: usize,
        entry_index: Option<usize>,
    },
    TreasuryPayoutRuntimeBindingMismatch {
        reason: &'static str,
    },
    TreasuryPayoutEffectPlanMismatch {
        reason: &'static str,
    },
    TreasuryPayoutArithmeticFailure,
    UnsupportedNativeFeeAssetMovement {
        context_index: usize,
        instruction_index: usize,
        instruction_wire_id: &'static str,
    },
    InvalidKagemushaOfflineConversion {
        context_index: usize,
        instruction_index: usize,
        instruction_wire_id: &'static str,
    },
    UnclassifiedNativeInstruction {
        context_index: usize,
        instruction_index: usize,
        registered_type_name: Option<&'static str>,
    },
    PotentialImplicitAccountAdmissionFee {
        context_index: usize,
        instruction_index: usize,
        entry_index: Option<usize>,
        destination_account_id: String,
    },
    UnresolvedOpaqueDeferredMultisigApproval {
        account_id: String,
        instructions_hash_hex: String,
    },
    OpaqueDeferredProposalDepthExceeded,
    OpaqueIvmProvedAxtEffects {
        completed_envelopes: usize,
    },
    MalformedMultisigFeeMarker {
        context_index: usize,
        instruction_index: usize,
    },
    MissingMultisigFeeMarker {
        context_index: usize,
    },
    DuplicateMultisigFeeMarkers {
        context_index: usize,
        count: usize,
    },
    UnexpectedMultisigFeeMarker {
        context_index: usize,
    },
    WrongMultisigFeeMarkerPolicyVersion {
        expected_version: u64,
        observed_version: u64,
    },
    WrongMultisigFeeMarkerPolicyHash {
        expected_hash_hex: String,
        observed_hash_hex: String,
    },
    ConflictingMultisigFeeCoordinate {
        context_index: usize,
    },
    WrongFeeSource {
        instruction_index: usize,
        entry_index: Option<usize>,
    },
    WrongFeeAsset {
        instruction_index: usize,
        entry_index: Option<usize>,
    },
    WrongFeeBeneficiary {
        instruction_index: usize,
        entry_index: Option<usize>,
        expected_account_id: String,
        observed_account_id: String,
    },
    MalformedFeeInstructionMetadata,
    MissingPolicyVersionMetadata,
    MalformedPolicyVersionMetadata,
    WrongPolicyVersionMetadata {
        expected_version: u64,
        observed_version: u64,
    },
    MissingPolicyHashMetadata,
    MalformedPolicyHashMetadata,
    WrongPolicyHashMetadata {
        expected_hash_hex: String,
        observed_hash_hex: String,
    },
}

impl fmt::Display for ValidationFeeAdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MalformedPolicyRegistryParameter => {
                write!(f, "validation-fee policy registry parameter is malformed")
            }
            Self::InvalidPolicyRegistry(reason) => {
                write!(f, "validation-fee policy registry is invalid: {reason}")
            }
            Self::InvalidPolicyInvariant(reason) => {
                write!(f, "validation-fee policy is invalid: {reason}")
            }
            Self::WrongPolicyNetwork { expected, found } => write!(
                f,
                "validation-fee policy network mismatch: expected {expected}, found {found}"
            ),
            Self::MissingPolicyGenesis => {
                write!(
                    f,
                    "validation-fee policy cannot be genesis-bound because no committed genesis hash is available"
                )
            }
            Self::WrongPolicyGenesis {
                expected_hash_hex,
                found_hash_hex,
            } => write!(
                f,
                "validation-fee policy genesis mismatch: expected {expected_hash_hex}, found {found_hash_hex}"
            ),
            Self::PolicyExpired {
                expires_after_height,
                current_height,
            } => write!(
                f,
                "validation-fee policy expired at height {expires_after_height}; current height is {current_height}"
            ),
            Self::TreasuryPayoutRequiresActiveContractSubject {
                treasury_account_id,
            } => write!(
                f,
                "Parliament-enacted TREASURY_PAYOUT requires treasury {treasury_account_id} to be an active immutable non-signable contract subject in world state"
            ),
            Self::MalformedCreditBalance { state_key } => write!(
                f,
                "validation-fee credit balance at reserved state key `{state_key}` is malformed"
            ),
            Self::MalformedCreditAssetBinding { state_key } => write!(
                f,
                "validation-fee credit asset binding at reserved state key `{state_key}` is malformed"
            ),
            Self::CreditAssetBindingMismatch {
                expected_asset_definition_id,
                observed_asset_definition_id,
            } => write!(
                f,
                "validation-fee credit belongs to asset {observed_asset_definition_id}, not active policy asset {expected_asset_definition_id}"
            ),
            Self::MissingCreditAssetDefinition {
                asset_definition_id,
            } => write!(
                f,
                "validation-fee credit asset definition {asset_definition_id} is missing"
            ),
            Self::CreditAssetNumericSpecMismatch {
                asset_definition_id,
                expected_scale,
                observed_scale,
            } => write!(
                f,
                "validation-fee credit asset {asset_definition_id} must have numeric scale {expected_scale}, found {}",
                observed_scale
                    .map_or_else(|| "unconstrained".to_owned(), |scale| scale.to_string())
            ),
            Self::CreditAmountOutsideAssetSpec {
                asset_definition_id,
                amount,
                allowed_scale,
            } => write!(
                f,
                "validation-fee credit amount {amount} does not satisfy asset {asset_definition_id} scale {allowed_scale}"
            ),
            Self::CreditBalanceOverflow {
                current,
                additional,
            } => write!(
                f,
                "validation-fee credit balance overflow: current {current}, additional {additional}"
            ),
            Self::InsufficientCreditBalance {
                available,
                requested,
            } => write!(
                f,
                "TREASURY_PAYOUT exceeds validation-fee credit balance: available {available}, requested {requested}"
            ),
            Self::PolicyHashFailed => write!(f, "validation-fee policy hash failed"),
            Self::UnsupportedExecutable => {
                write!(
                    f,
                    "validation-fee policy rejects raw contract and IVM executables; use an instruction list or a proof-bound IVM overlay"
                )
            }
            Self::NonMinorUnitAmount {
                instruction_index,
                scale,
                policy_scale,
            } => write!(
                f,
                "fee-asset transfer instruction {instruction_index} uses scale {scale}, above policy scale {policy_scale}"
            ),
            Self::AmountTooLarge { instruction_index } => {
                write!(
                    f,
                    "fee-asset transfer instruction {instruction_index} amount exceeds supported minor-unit range"
                )
            }
            Self::RequiredFeeOverflow => write!(f, "validation-fee calculation overflowed"),
            Self::MissingFee {
                required_minor_units,
            } => write!(
                f,
                "missing validation-fee transfer of {required_minor_units} minor units"
            ),
            Self::MissingFeeInstructionCoordinate => {
                write!(
                    f,
                    "missing signed validation-fee instruction coordinate metadata"
                )
            }
            Self::DuplicateFeeInstructions { count } => {
                write!(f, "ambiguous validation-fee transfer count {count}")
            }
            Self::WrongFeeAmount {
                expected_minor_units,
                observed_minor_units,
            } => write!(
                f,
                "wrong validation-fee amount: expected {expected_minor_units} minor units, observed {observed_minor_units}"
            ),
            Self::FeeInstructionNotFound {
                instruction_index,
                entry_index,
            } => write!(
                f,
                "signed validation-fee instruction coordinate {instruction_index}{} does not reference a transfer",
                format_entry_index(*entry_index)
            ),
            Self::AmbiguousFeeInstructionCoordinate {
                instruction_index,
                entry_index,
            } => write!(
                f,
                "signed validation-fee instruction coordinate {instruction_index}{} matches multiple transfer contexts",
                format_entry_index(*entry_index)
            ),
            Self::OpaqueDeferredFeeAssetTransfer {
                execution_account_id,
                instruction_index,
                entry_index,
            } => write!(
                f,
                "opaque deferred executable derived a policy fee-asset transfer at {instruction_index}{} for execution authority {execution_account_id}; concrete principal and fee effects must be signed instructions",
                format_entry_index(*entry_index)
            ),
            Self::TreasuryPayoutRuntimeBindingMismatch { reason } => write!(
                f,
                "TREASURY_PAYOUT runtime does not match the enacted lifecycle binding: {reason}"
            ),
            Self::TreasuryPayoutEffectPlanMismatch { reason } => write!(
                f,
                "TREASURY_PAYOUT effect plan does not match the enacted lifecycle binding: {reason}"
            ),
            Self::TreasuryPayoutArithmeticFailure => write!(
                f,
                "TREASURY_PAYOUT output/share arithmetic is not exactly representable"
            ),
            Self::UnsupportedNativeFeeAssetMovement {
                context_index,
                instruction_index,
                instruction_wire_id,
            } => write!(
                f,
                "native instruction `{instruction_wire_id}` at instruction {instruction_index} in execution context {context_index} can move the policy DS outside an explicit asset transfer; this path is disabled while the validation-fee policy is active"
            ),
            Self::InvalidKagemushaOfflineConversion {
                context_index,
                instruction_index,
                instruction_wire_id,
            } => write!(
                f,
                "Kagemusha offline-cash conversion `{instruction_wire_id}` at instruction {instruction_index} in execution context {context_index} does not have a valid payer/recipient-signed public effect binding"
            ),
            Self::UnclassifiedNativeInstruction {
                context_index,
                instruction_index,
                registered_type_name,
            } => {
                if let Some(registered_type_name) = registered_type_name {
                    write!(
                        f,
                        "native instruction `{registered_type_name}` at instruction {instruction_index} in execution context {context_index} has no audited validation-fee DS effect disposition; it is disabled while the validation-fee policy is active"
                    )
                } else {
                    write!(
                        f,
                        "custom or unregistered instruction at instruction {instruction_index} in execution context {context_index} has no audited validation-fee DS effect disposition; it is disabled while the validation-fee policy is active"
                    )
                }
            }
            Self::PotentialImplicitAccountAdmissionFee {
                context_index,
                instruction_index,
                entry_index,
                destination_account_id,
            } => write!(
                f,
                "asset transfer at instruction {instruction_index}{} in execution context {context_index} targets unregistered account {destination_account_id}; implicit account admission can derive an unsigned DS fee and is disabled while the validation-fee policy is active",
                format_entry_index(*entry_index)
            ),
            Self::UnresolvedOpaqueDeferredMultisigApproval {
                account_id,
                instructions_hash_hex,
            } => write!(
                f,
                "opaque deferred executable contains a multisig approval that cannot be resolved before execution for account {account_id} and instructions hash {instructions_hash_hex}"
            ),
            Self::OpaqueDeferredProposalDepthExceeded => write!(
                f,
                "opaque deferred validation-fee proposal graph exceeds the maximum traversal depth"
            ),
            Self::OpaqueIvmProvedAxtEffects {
                completed_envelopes,
            } => write!(
                f,
                "IvmProved replay completed {completed_envelopes} AXT envelope(s), but those effects are not represented in the signed overlay; proof-carrying AXT is disabled while the validation-fee policy is active"
            ),
            Self::MalformedMultisigFeeMarker {
                context_index,
                instruction_index,
            } => write!(
                f,
                "multisig validation-fee marker is malformed in context {context_index} at instruction {instruction_index}"
            ),
            Self::MissingMultisigFeeMarker { context_index } => write!(
                f,
                "fee-bearing multisig context {context_index} is missing its signed validation-fee marker"
            ),
            Self::DuplicateMultisigFeeMarkers {
                context_index,
                count,
            } => write!(
                f,
                "fee-bearing multisig context {context_index} contains {count} signed validation-fee markers; exactly one is required"
            ),
            Self::UnexpectedMultisigFeeMarker { context_index } => write!(
                f,
                "multisig context {context_index} contains a validation-fee marker without a fee-asset effect"
            ),
            Self::WrongMultisigFeeMarkerPolicyVersion {
                expected_version,
                observed_version,
            } => write!(
                f,
                "wrong multisig validation-fee marker policy version: expected {expected_version}, observed {observed_version}"
            ),
            Self::WrongMultisigFeeMarkerPolicyHash {
                expected_hash_hex,
                observed_hash_hex,
            } => write!(
                f,
                "wrong multisig validation-fee marker policy hash: expected {expected_hash_hex}, observed {observed_hash_hex}"
            ),
            Self::ConflictingMultisigFeeCoordinate { context_index } => write!(
                f,
                "transaction metadata and signed multisig validation-fee marker disagree in context {context_index}"
            ),
            Self::WrongFeeSource {
                instruction_index,
                entry_index,
            } => write!(
                f,
                "signed validation-fee instruction coordinate {instruction_index}{} is not paid by the transaction authority",
                format_entry_index(*entry_index)
            ),
            Self::WrongFeeAsset {
                instruction_index,
                entry_index,
            } => write!(
                f,
                "signed validation-fee instruction coordinate {instruction_index}{} does not pay the policy fee asset",
                format_entry_index(*entry_index)
            ),
            Self::WrongFeeBeneficiary {
                instruction_index,
                entry_index,
                expected_account_id,
                observed_account_id,
            } => write!(
                f,
                "signed validation-fee instruction coordinate {instruction_index}{} pays wrong beneficiary: expected {expected_account_id}, observed {observed_account_id}",
                format_entry_index(*entry_index)
            ),
            Self::MalformedFeeInstructionMetadata => {
                write!(f, "signed validation-fee instruction metadata is malformed")
            }
            Self::MissingPolicyVersionMetadata => {
                write!(f, "missing signed validation-fee policy version metadata")
            }
            Self::MalformedPolicyVersionMetadata => {
                write!(
                    f,
                    "signed validation-fee policy version metadata is malformed"
                )
            }
            Self::WrongPolicyVersionMetadata {
                expected_version,
                observed_version,
            } => write!(
                f,
                "wrong signed validation-fee policy version: expected {expected_version}, observed {observed_version}"
            ),
            Self::MissingPolicyHashMetadata => {
                write!(f, "missing signed validation-fee policy hash metadata")
            }
            Self::MalformedPolicyHashMetadata => {
                write!(f, "signed validation-fee policy hash metadata is malformed")
            }
            Self::WrongPolicyHashMetadata {
                expected_hash_hex,
                observed_hash_hex,
            } => write!(
                f,
                "wrong signed validation-fee policy hash: expected {expected_hash_hex}, observed {observed_hash_hex}"
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FeeInstructionCoordinate {
    instruction_index: usize,
    entry_index: Option<usize>,
}

impl FeeInstructionCoordinate {
    fn matches<T: TransferLocation>(&self, transfer: &T) -> bool {
        self.instruction_index == transfer.instruction_index()
            && self.entry_index == transfer.entry_index()
    }
}

trait TransferLocation {
    fn instruction_index(&self) -> usize;
    fn entry_index(&self) -> Option<usize>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TransferCollection {
    contexts: Vec<TransferExecutionContext>,
    transfers: Vec<AssetTransferSummary>,
    multisig_fee_markers: Vec<MultisigFeeMarkerSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TransferExecutionContext {
    execution_account_id: AccountId,
    requires_multisig_fee_marker: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MultisigFeeMarkerSummary {
    context_index: usize,
    marker_instruction_index: usize,
    marker: ValidationFeeMultisigMarkerV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AssetTransferSummary {
    context_index: usize,
    instruction_index: usize,
    entry_index: Option<usize>,
    asset_definition_id: AssetDefinitionId,
    source_account_id: AccountId,
    destination_account_id: AccountId,
    amount: Quantity,
}

impl TransferLocation for AssetTransferSummary {
    fn instruction_index(&self) -> usize {
        self.instruction_index
    }

    fn entry_index(&self) -> Option<usize> {
        self.entry_index
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FeeAssetTransferSummary {
    context_index: usize,
    instruction_index: usize,
    entry_index: Option<usize>,
    source_account_id: AccountId,
    destination_account_id: AccountId,
    amount_minor_units: u64,
}

impl TransferLocation for FeeAssetTransferSummary {
    fn instruction_index(&self) -> usize {
        self.instruction_index
    }

    fn entry_index(&self) -> Option<usize> {
        self.entry_index
    }
}

pub(crate) fn enforce_validation_fee_admission(
    tx: &SignedTransaction,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<Option<ValidationFeeCredit>, TransactionRejectionReason> {
    if is_validation_fee_control_plane_transaction(tx) {
        return Ok(None);
    }
    let Some(policy) = active_policy(state_transaction)? else {
        return Ok(None);
    };

    let credited_minor_units = enforce_policy_with_credit(tx, &policy).map_err(|err| {
        TransactionRejectionReason::Validation(ValidationFail::NotPermitted(format!(
            "validation-fee admission rejected transaction: {err}"
        )))
    })?;

    let fee_asset_definition_id =
        policy_fee_asset_definition_id(&policy).map_err(admission_rejection)?;
    let collection =
        collect_asset_transfers(tx.instructions(), tx.authority(), &fee_asset_definition_id)
            .map_err(admission_rejection)?;
    reject_potential_implicit_account_admission_fee_with(&collection, |account| {
        state_transaction.world.account(account).is_ok()
    })
    .map_err(admission_rejection)?;

    if credited_minor_units == 0 || !treasury_payout_exemption_enabled(&policy) {
        return Ok(None);
    }
    let credit = ValidationFeeCredit::from_policy_minor_units(
        policy_treasury_account_id(&policy).map_err(admission_rejection)?,
        fee_asset_definition_id,
        policy.ds_scale,
        credited_minor_units,
    )
    .map_err(admission_rejection)?;
    ensure_validation_fee_credit_capacity(state_transaction, &credit)
        .map_err(admission_rejection)?;
    Ok(Some(credit))
}

fn is_validation_fee_control_plane_transaction(tx: &SignedTransaction) -> bool {
    fn is_control_plane_instruction(instruction: &InstructionBox) -> bool {
        instruction
            .as_any()
            .downcast_ref::<ProposeValidationFeePolicy>()
            .is_some()
            || instruction
                .as_any()
                .downcast_ref::<ProposeValidationFeePayoutLifecycle>()
                .is_some()
            || instruction
                .as_any()
                .downcast_ref::<CastParliamentBallot>()
                .is_some()
            || instruction
                .as_any()
                .downcast_ref::<ApproveGovernanceProposal>()
                .is_some()
            || instruction
                .as_any()
                .downcast_ref::<FinalizeReferendum>()
                .is_some()
            || instruction
                .as_any()
                .downcast_ref::<EnactReferendum>()
                .is_some()
    }

    match tx.instructions() {
        Executable::Instructions(instructions) => {
            !instructions.is_empty() && instructions.iter().all(is_control_plane_instruction)
        }
        Executable::Batch(items) => {
            !items.is_empty()
                && items.iter().all(|item| match item {
                    ExecutableBatchItem::Instruction(instruction) => {
                        is_control_plane_instruction(instruction)
                    }
                    ExecutableBatchItem::ContractCall(_) => false,
                })
        }
        Executable::Ivm(_) | Executable::IvmProved(_) | Executable::ContractCall(_) => false,
    }
}

/// Reject proof-carrying AXT completions while an active validation-fee policy cannot classify
/// their DS effects from the signed transaction payload.
///
/// An exact fee in `IvmProved.overlay` is insufficient: the completed AXT envelope may move
/// additional DS not represented by that overlay. This remains fail-closed until signed AXT
/// effects are modeled directly.
pub(crate) fn enforce_ivm_proved_completed_axt_admission(
    completed_envelopes: usize,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<(), ValidationFail> {
    if completed_envelopes == 0 {
        return Ok(());
    }
    let policy = active_policy(state_transaction).map_err(|rejection| match rejection {
        TransactionRejectionReason::Validation(fail) => fail,
        other => ValidationFail::NotPermitted(format!(
            "validation-fee policy resolution failed during IvmProved AXT admission: {other:?}"
        )),
    })?;
    if policy.is_none() {
        return Ok(());
    }
    let error = reject_ivm_proved_completed_axt_effects(completed_envelopes)
        .expect_err("non-zero completed AXT count must fail closed under active policy");
    let rejection = admission_rejection(error);
    match rejection {
        TransactionRejectionReason::Validation(fail) => Err(fail),
        _ => unreachable!("validation-fee admission rejection must be a validation failure"),
    }
}

fn reject_ivm_proved_completed_axt_effects(
    completed_envelopes: usize,
) -> Result<(), ValidationFeeAdmissionError> {
    if completed_envelopes == 0 {
        return Ok(());
    }
    Err(ValidationFeeAdmissionError::OpaqueIvmProvedAxtEffects {
        completed_envelopes,
    })
}

/// Re-evaluate a stored or derived instruction list against the policy active at execution time.
///
/// Deferred executables do not retain transaction-level fee-coordinate metadata, so each
/// execution context must contain one unambiguous authority-paid treasury transfer with the exact
/// aggregate fee. This deliberately makes pre-activation fee-free work fail closed after policy
/// activation.
pub(crate) fn enforce_deferred_instruction_list(
    authority: &AccountId,
    instructions: &[InstructionBox],
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<(), TransactionRejectionReason> {
    let Some(policy) = active_policy(state_transaction)? else {
        return Ok(());
    };

    let credited_minor_units =
        enforce_deferred_policy_with_credit(authority, instructions, &policy)
            .map_err(admission_rejection)?;

    let fee_asset_definition_id =
        policy_fee_asset_definition_id(&policy).map_err(admission_rejection)?;
    let mut collection = TransferCollection {
        contexts: vec![TransferExecutionContext {
            execution_account_id: authority.clone(),
            requires_multisig_fee_marker: true,
        }],
        transfers: Vec::new(),
        multisig_fee_markers: Vec::new(),
    };
    collect_instruction_asset_transfers(instructions, 0, &fee_asset_definition_id, &mut collection)
        .map_err(admission_rejection)?;
    reject_potential_implicit_account_admission_fee_with(&collection, |account| {
        state_transaction.world.account(account).is_ok()
    })
    .map_err(admission_rejection)?;

    if credited_minor_units > 0 && treasury_payout_exemption_enabled(&policy) {
        let credit = ValidationFeeCredit::from_policy_minor_units(
            policy_treasury_account_id(&policy).map_err(admission_rejection)?,
            fee_asset_definition_id,
            policy.ds_scale,
            credited_minor_units,
        )
        .map_err(admission_rejection)?;
        ensure_validation_fee_credit_capacity(state_transaction, &credit)
            .map_err(admission_rejection)?;
        commit_validation_fee_credit(state_transaction, Some(&credit))?;
    }
    Ok(())
}

/// Reject policy fee-asset effects derived by opaque deferred VM/contract execution.
///
/// Trigger registration signs the opaque executable, not the concrete event/state-derived
/// instruction artifacts. Consequently, permitting even an exactly balanced derived DS transfer
/// would violate the requirement that both principal and fee are covered by the user signature.
pub(crate) struct OpaqueDeferredRuntimeOrigin<'a> {
    runtime_context: &'a crate::executor::ContractRuntimeExecutionContext,
    code_bytes: &'a [u8],
    scheduled_time_trigger: bool,
}

/// Whether validated opaque effects should be atomically applied or discarded
/// as the bound payout's legitimate empty/insufficient-credit no-op.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpaqueDeferredValidationOutcome {
    Apply,
    NoOp,
}

impl<'a> OpaqueDeferredRuntimeOrigin<'a> {
    pub(crate) fn new(
        runtime_context: &'a crate::executor::ContractRuntimeExecutionContext,
        code_bytes: &'a [u8],
    ) -> Self {
        Self {
            runtime_context,
            code_bytes,
            scheduled_time_trigger: false,
        }
    }

    /// Bind opaque execution to a trigger event, admitting the payout exemption
    /// only when consensus invoked the contract from a scheduled Time trigger.
    pub(crate) fn from_trigger_event(
        runtime_context: &'a crate::executor::ContractRuntimeExecutionContext,
        code_bytes: &'a [u8],
        event: &iroha_data_model::events::EventBox,
    ) -> Self {
        Self {
            runtime_context,
            code_bytes,
            scheduled_time_trigger: matches!(event, iroha_data_model::events::EventBox::Time(_)),
        }
    }

    #[cfg(test)]
    fn scheduled_time_trigger(
        runtime_context: &'a crate::executor::ContractRuntimeExecutionContext,
        code_bytes: &'a [u8],
    ) -> Self {
        Self {
            runtime_context,
            code_bytes,
            scheduled_time_trigger: true,
        }
    }
}

pub(crate) fn enforce_opaque_deferred_instruction_groups(
    instruction_groups: &std::collections::BTreeMap<AccountId, Vec<InstructionBox>>,
    ordered_instructions: &[(AccountId, InstructionBox)],
    state_transaction: &mut StateTransaction<'_, '_>,
    runtime_origin: Option<OpaqueDeferredRuntimeOrigin<'_>>,
) -> Result<OpaqueDeferredValidationOutcome, TransactionRejectionReason> {
    let Some(policy) = active_policy(state_transaction)? else {
        return Ok(OpaqueDeferredValidationOutcome::Apply);
    };
    let treasury_payout_binding = verified_opaque_treasury_payout_binding(
        &policy,
        state_transaction,
        runtime_origin.as_ref(),
    )
    .map_err(admission_rejection)?;
    enforce_opaque_deferred_policy(
        instruction_groups,
        &policy,
        treasury_payout_binding
            .as_ref()
            .map(|binding| &binding.treasury_account_id),
    )
    .map_err(admission_rejection)?;

    let fee_asset_definition_id =
        policy_fee_asset_definition_id(&policy).map_err(admission_rejection)?;
    let mut visited_proposals = std::collections::BTreeSet::new();
    let mut resolve = |approve: &iroha_executor_data_model::isi::multisig::MultisigApprove| {
        crate::smartcontracts::isi::multisig::live_proposal_instructions_for_approval(
            state_transaction,
            approve,
        )
    };
    for (authority, instructions) in instruction_groups {
        let mut collection = TransferCollection {
            contexts: vec![TransferExecutionContext {
                execution_account_id: authority.clone(),
                requires_multisig_fee_marker: false,
            }],
            transfers: Vec::new(),
            multisig_fee_markers: Vec::new(),
        };
        collect_instruction_asset_transfers(
            instructions,
            0,
            &fee_asset_definition_id,
            &mut collection,
        )
        .map_err(admission_rejection)?;
        reject_potential_implicit_account_admission_fee_with(&collection, |account| {
            state_transaction.world.account(account).is_ok()
        })
        .map_err(admission_rejection)?;

        reject_opaque_deferred_approval_effects_with(
            authority,
            instructions,
            &fee_asset_definition_id,
            &mut visited_proposals,
            0,
            &mut resolve,
        )
        .map_err(admission_rejection)?;
    }

    if let Some(binding) = treasury_payout_binding.as_ref() {
        if ordered_instructions.is_empty() && instruction_groups.is_empty() {
            return Ok(OpaqueDeferredValidationOutcome::NoOp);
        }
        validate_treasury_payout_effect_plan(instruction_groups, ordered_instructions, binding)
            .map_err(admission_rejection)?;
        let credit = ValidationFeeCredit {
            treasury_account_id: binding.treasury_account_id.clone(),
            fee_asset_definition_id,
            asset_scale: policy.ds_scale,
            amount: binding.batch_sbd.clone(),
        };
        match consume_validation_fee_credit(state_transaction, &credit) {
            Ok(()) => {}
            Err(ValidationFeeAdmissionError::InsufficientCreditBalance { .. }) => {
                return Ok(OpaqueDeferredValidationOutcome::NoOp);
            }
            Err(error) => return Err(admission_rejection(error)),
        }
    }
    Ok(OpaqueDeferredValidationOutcome::Apply)
}

fn enforce_opaque_deferred_policy(
    instruction_groups: &std::collections::BTreeMap<AccountId, Vec<InstructionBox>>,
    policy: &ValidationFeePolicyV1,
    treasury_payout_authority: Option<&AccountId>,
) -> Result<(), ValidationFeeAdmissionError> {
    let fee_asset_definition_id = policy_fee_asset_definition_id(policy)?;
    let policy_treasury = policy_treasury_account_id(policy)?;
    let allowed_treasury_payout_authority = treasury_payout_authority.filter(|authority| {
        treasury_payout_exemption_enabled(policy) && **authority == policy_treasury
    });

    for (authority, instructions) in instruction_groups {
        let allowed_treasury =
            allowed_treasury_payout_authority.filter(|treasury| authority == *treasury);
        reject_opaque_fee_asset_effects(
            authority,
            instructions,
            &fee_asset_definition_id,
            allowed_treasury,
        )?;
    }
    Ok(())
}

fn validate_treasury_payout_effect_plan(
    instruction_groups: &std::collections::BTreeMap<AccountId, Vec<InstructionBox>>,
    ordered_instructions: &[(AccountId, InstructionBox)],
    binding: &ValidationFeeTreasuryPayoutBindingV1,
) -> Result<(), ValidationFeeAdmissionError> {
    let mismatch =
        |reason| ValidationFeeAdmissionError::TreasuryPayoutEffectPlanMismatch { reason };
    if instruction_groups.len() != 1 {
        return Err(mismatch(
            "the runtime must emit exactly one authority group",
        ));
    }
    let Some(instructions) = instruction_groups.get(&binding.treasury_account_id) else {
        return Err(mismatch(
            "the sole authority group must be the bound treasury",
        ));
    };
    if instructions.len() != 6 || ordered_instructions.len() != 6 {
        return Err(mismatch(
            "the atomic payout must contain exactly six instructions",
        ));
    }
    if ordered_instructions
        .iter()
        .any(|(authority, _)| authority != &binding.treasury_account_id)
    {
        return Err(mismatch(
            "every ordered effect must retain the bound treasury runtime authority",
        ));
    }
    if !ordered_instructions
        .iter()
        .map(|(_, instruction)| instruction)
        .eq(instructions.iter())
    {
        return Err(mismatch(
            "grouped effects do not preserve the canonical global queue order",
        ));
    }
    let mut collection = TransferCollection {
        contexts: vec![TransferExecutionContext {
            execution_account_id: binding.treasury_account_id.clone(),
            requires_multisig_fee_marker: false,
        }],
        transfers: Vec::new(),
        multisig_fee_markers: Vec::new(),
    };
    collect_instruction_asset_transfers(instructions, 0, &binding.sbd_asset_id, &mut collection)?;
    if collection.transfers.len() != 6 {
        return Err(mismatch(
            "every instruction must be one direct non-batched asset transfer",
        ));
    }
    for (index, transfer) in collection.transfers.iter().enumerate() {
        if transfer.context_index != 0
            || transfer.instruction_index != index
            || transfer.entry_index.is_some()
        {
            return Err(mismatch(
                "transfers must retain the canonical direct instruction order",
            ));
        }
    }

    let sbd_leg = &collection.transfers[0];
    if sbd_leg.asset_definition_id != binding.sbd_asset_id
        || sbd_leg.source_account_id != binding.treasury_account_id
        || sbd_leg.destination_account_id != binding.pool_vault_account_id
        || &sbd_leg.amount != &binding.batch_sbd
    {
        return Err(mismatch(
            "instruction 0 must be the exact bound SBD treasury-to-vault batch",
        ));
    }

    let xor_return = &collection.transfers[1];
    if xor_return.asset_definition_id != binding.xor_asset_id
        || xor_return.source_account_id != binding.pool_vault_account_id
        || xor_return.destination_account_id != binding.treasury_account_id
    {
        return Err(mismatch(
            "instruction 1 must return XOR from the bound vault to the treasury",
        ));
    }
    let amount_out = xor_return.amount.clone();
    if amount_out < binding.min_xor_out || amount_out > binding.max_xor_out {
        return Err(mismatch(
            "the XOR output is outside the signed slippage bounds",
        ));
    }

    let recipients = binding.recipients.as_slice();
    let payout0 = amount_out
        .try_mul_decimal(&recipients[0].share)
        .map_err(|_| ValidationFeeAdmissionError::TreasuryPayoutArithmeticFailure)?;
    let payout1 = amount_out
        .try_mul_decimal(&recipients[1].share)
        .map_err(|_| ValidationFeeAdmissionError::TreasuryPayoutArithmeticFailure)?;
    let payout2 = amount_out
        .try_mul_decimal(&recipients[2].share)
        .map_err(|_| ValidationFeeAdmissionError::TreasuryPayoutArithmeticFailure)?;
    let payout3 = amount_out
        .checked_sub(&payout0)
        .and_then(|remaining| remaining.checked_sub(&payout1))
        .and_then(|remaining| remaining.checked_sub(&payout2))
        .map_err(|_| ValidationFeeAdmissionError::TreasuryPayoutArithmeticFailure)?;
    let expected_payouts = [payout0, payout1, payout2, payout3];

    for (offset, (recipient, expected_amount)) in
        recipients.iter().zip(expected_payouts.iter()).enumerate()
    {
        if expected_amount.is_zero() {
            return Err(mismatch("every bound validator payout must be non-zero"));
        }
        let transfer = &collection.transfers[offset + 2];
        if transfer.asset_definition_id != binding.xor_asset_id
            || transfer.source_account_id != binding.treasury_account_id
            || transfer.destination_account_id != recipient.account_id
            || &transfer.amount != expected_amount
        {
            return Err(mismatch(
                "instructions 2 through 5 must match the ordered validator shares exactly",
            ));
        }
    }
    Ok(())
}

fn reject_opaque_fee_asset_effects(
    authority: &AccountId,
    instructions: &[InstructionBox],
    fee_asset_definition_id: &AssetDefinitionId,
    allowed_direct_treasury_source: Option<&AccountId>,
) -> Result<(), ValidationFeeAdmissionError> {
    let mut transfer_collection = TransferCollection {
        contexts: vec![TransferExecutionContext {
            execution_account_id: authority.clone(),
            requires_multisig_fee_marker: false,
        }],
        transfers: Vec::new(),
        multisig_fee_markers: Vec::new(),
    };
    collect_instruction_asset_transfers(
        instructions,
        0,
        fee_asset_definition_id,
        &mut transfer_collection,
    )?;
    if let Some(transfer) = transfer_collection.transfers.iter().find(|transfer| {
        if transfer.asset_definition_id != *fee_asset_definition_id {
            return false;
        }
        let allowed = allowed_direct_treasury_source.is_some_and(|treasury| {
            transfer.context_index == 0
                && transfer.source_account_id == *treasury
                && transfer_collection.contexts[transfer.context_index].execution_account_id
                    == *treasury
        });
        !allowed
    }) {
        let execution_account_id = transfer_collection.contexts[transfer.context_index]
            .execution_account_id
            .to_string();
        return Err(
            ValidationFeeAdmissionError::OpaqueDeferredFeeAssetTransfer {
                execution_account_id,
                instruction_index: transfer.instruction_index,
                entry_index: transfer.entry_index,
            },
        );
    }

    for instruction in instructions {
        if let Ok(MultisigInstructionBox::Propose(propose)) =
            MultisigInstructionBox::try_from(instruction)
        {
            reject_opaque_fee_asset_effects(
                &propose.account,
                &propose.instructions,
                fee_asset_definition_id,
                None,
            )?;
        }

        let Some(RegisterBox::Trigger(register)) =
            instruction.as_any().downcast_ref::<RegisterBox>()
        else {
            continue;
        };
        let action = register.object.action();
        match action.executable() {
            Executable::Instructions(instructions) => reject_opaque_fee_asset_effects(
                action.authority(),
                instructions,
                fee_asset_definition_id,
                None,
            )?,
            Executable::IvmProved(proved) => reject_opaque_fee_asset_effects(
                action.authority(),
                &proved.overlay,
                fee_asset_definition_id,
                None,
            )?,
            Executable::Batch(items) => {
                let nested_instructions = items
                    .iter()
                    .filter_map(|item| match item {
                        ExecutableBatchItem::Instruction(instruction) => Some(instruction.clone()),
                        ExecutableBatchItem::ContractCall(_) => None,
                    })
                    .collect::<Vec<_>>();
                reject_opaque_fee_asset_effects(
                    action.authority(),
                    &nested_instructions,
                    fee_asset_definition_id,
                    None,
                )?;
            }
            Executable::ContractCall(_) | Executable::Ivm(_) => {}
        }
    }
    Ok(())
}

const MAX_OPAQUE_DEFERRED_PROPOSAL_DEPTH: usize = 64;

fn reject_opaque_deferred_approval_effects_with<F>(
    _authority: &AccountId,
    instructions: &[InstructionBox],
    fee_asset_definition_id: &AssetDefinitionId,
    visited_proposals: &mut std::collections::BTreeSet<String>,
    depth: usize,
    resolve: &mut F,
) -> Result<(), ValidationFeeAdmissionError>
where
    F: FnMut(
        &iroha_executor_data_model::isi::multisig::MultisigApprove,
    ) -> Option<(AccountId, Vec<InstructionBox>)>,
{
    if depth > MAX_OPAQUE_DEFERRED_PROPOSAL_DEPTH {
        return Err(ValidationFeeAdmissionError::OpaqueDeferredProposalDepthExceeded);
    }

    for instruction in instructions {
        if let Ok(multisig) = MultisigInstructionBox::try_from(instruction) {
            match multisig {
                MultisigInstructionBox::Propose(propose) => {
                    reject_opaque_deferred_approval_effects_with(
                        &propose.account,
                        &propose.instructions,
                        fee_asset_definition_id,
                        visited_proposals,
                        depth + 1,
                        resolve,
                    )?;
                }
                MultisigInstructionBox::Approve(approve) => {
                    let Some((proposal_authority, proposal_instructions)) = resolve(&approve)
                    else {
                        return Err(
                            ValidationFeeAdmissionError::UnresolvedOpaqueDeferredMultisigApproval {
                                account_id: approve.account.to_string(),
                                instructions_hash_hex: hex::encode(
                                    approve.instructions_hash.as_ref(),
                                ),
                            },
                        );
                    };
                    let proposal_key = format!(
                        "{}:{}",
                        proposal_authority,
                        hex::encode(approve.instructions_hash.as_ref())
                    );
                    if !visited_proposals.insert(proposal_key) {
                        continue;
                    }
                    reject_opaque_fee_asset_effects(
                        &proposal_authority,
                        &proposal_instructions,
                        fee_asset_definition_id,
                        None,
                    )?;
                    reject_opaque_deferred_approval_effects_with(
                        &proposal_authority,
                        &proposal_instructions,
                        fee_asset_definition_id,
                        visited_proposals,
                        depth + 1,
                        resolve,
                    )?;
                }
                MultisigInstructionBox::Register(_) | MultisigInstructionBox::Cancel(_) => {}
            }
        }

        let Some(RegisterBox::Trigger(register)) =
            instruction.as_any().downcast_ref::<RegisterBox>()
        else {
            continue;
        };
        let action = register.object.action();
        match action.executable() {
            Executable::Instructions(instructions) => {
                reject_opaque_deferred_approval_effects_with(
                    action.authority(),
                    instructions,
                    fee_asset_definition_id,
                    visited_proposals,
                    depth + 1,
                    resolve,
                )?;
            }
            Executable::IvmProved(proved) => {
                reject_opaque_deferred_approval_effects_with(
                    action.authority(),
                    &proved.overlay,
                    fee_asset_definition_id,
                    visited_proposals,
                    depth + 1,
                    resolve,
                )?;
            }
            Executable::Batch(items) => {
                let nested_instructions = items
                    .iter()
                    .filter_map(|item| match item {
                        ExecutableBatchItem::Instruction(instruction) => Some(instruction.clone()),
                        ExecutableBatchItem::ContractCall(_) => None,
                    })
                    .collect::<Vec<_>>();
                reject_opaque_deferred_approval_effects_with(
                    action.authority(),
                    &nested_instructions,
                    fee_asset_definition_id,
                    visited_proposals,
                    depth + 1,
                    resolve,
                )?;
            }
            Executable::ContractCall(_) | Executable::Ivm(_) => {}
        }
    }
    Ok(())
}

#[cfg(test)]
fn enforce_deferred_policy(
    authority: &AccountId,
    instructions: &[InstructionBox],
    policy: &ValidationFeePolicyV1,
) -> Result<(), ValidationFeeAdmissionError> {
    enforce_deferred_policy_with_credit(authority, instructions, policy).map(|_| ())
}

fn enforce_deferred_policy_with_credit(
    authority: &AccountId,
    instructions: &[InstructionBox],
    policy: &ValidationFeePolicyV1,
) -> Result<u64, ValidationFeeAdmissionError> {
    let fee_asset_definition_id = policy_fee_asset_definition_id(policy)?;
    let treasury = policy_treasury_account_id(policy)?;
    let mut transfer_collection = TransferCollection {
        contexts: vec![TransferExecutionContext {
            execution_account_id: authority.clone(),
            requires_multisig_fee_marker: true,
        }],
        transfers: Vec::new(),
        multisig_fee_markers: Vec::new(),
    };
    collect_instruction_asset_transfers(
        instructions,
        0,
        &fee_asset_definition_id,
        &mut transfer_collection,
    )?;
    let fee_asset_transfers = collect_fee_asset_transfers(
        &transfer_collection.transfers,
        policy,
        &fee_asset_definition_id,
    )?;

    let mut credited_minor_units = 0_u64;
    for (context_index, context) in transfer_collection.contexts.iter().enumerate() {
        let marker_fee_coordinate = multisig_marker_coordinate_for_context(
            context_index,
            context,
            policy,
            &transfer_collection.multisig_fee_markers,
            &fee_asset_transfers,
        )?;
        let validated = enforce_context_policy(
            context_index,
            &context.execution_account_id,
            &treasury,
            policy,
            &fee_asset_definition_id,
            &transfer_collection.transfers,
            &fee_asset_transfers,
            marker_fee_coordinate,
            false,
        )?;
        if context_index == 0 {
            credited_minor_units = validated.credited_minor_units;
        }
    }
    Ok(credited_minor_units)
}

fn active_policy(
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<Option<ValidationFeePolicyV1>, TransactionRejectionReason> {
    let parameter_id = ValidationFeePolicyRegistryV1::parameter_id();
    let Some(custom) = state_transaction
        .world
        .parameters()
        .custom()
        .get(&parameter_id)
    else {
        return Ok(None);
    };
    let Some(registry) = ValidationFeePolicyRegistryV1::from_custom_parameter(custom) else {
        return Err(admission_rejection(
            ValidationFeeAdmissionError::MalformedPolicyRegistryParameter,
        ));
    };
    registry.validate().map_err(|err| {
        admission_rejection(ValidationFeeAdmissionError::InvalidPolicyRegistry(
            err.to_string(),
        ))
    })?;
    for entry in &registry.registered_policies {
        validate_registry_entry_governance(entry, state_transaction)
            .map_err(admission_rejection)?;
    }

    let current_height = state_transaction.block_height();
    let Some(entry) = registry.scheduled_entry_at_height(current_height) else {
        // The initial Parliament policy is deliberately enacted well before
        // activation so downstreams can pin its finalized proof. Until that
        // first effective height arrives there is no active validation fee.
        return Ok(None);
    };
    let policy = entry.policy.clone();
    if let Some(reason) = policy.policy_invariant_error() {
        return Err(admission_rejection(
            ValidationFeeAdmissionError::InvalidPolicyInvariant(reason),
        ));
    }
    if policy.chain_id != state_transaction.chain_id {
        return Err(admission_rejection(
            ValidationFeeAdmissionError::WrongPolicyNetwork {
                expected: state_transaction.chain_id.to_string(),
                found: policy.chain_id.to_string(),
            },
        ));
    }
    validate_policy_genesis_hash(&policy, state_transaction.block_hashes())
        .map_err(admission_rejection)?;
    if let Some(expires_after_height) = policy.expires_after_height {
        if current_height >= expires_after_height {
            return Err(admission_rejection(
                ValidationFeeAdmissionError::PolicyExpired {
                    expires_after_height,
                    current_height,
                },
            ));
        }
    }
    if policy.charging_mode == ValidationFeeChargingMode::Disabled {
        return Ok(None);
    }
    validate_treasury_payout_contract_subject(&policy, state_transaction)
        .map_err(admission_rejection)?;

    Ok(Some(policy))
}

fn validate_registry_entry_governance(
    entry: &ValidationFeePolicyRegistryEntryV1,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<(), ValidationFeeAdmissionError> {
    use iroha_data_model::governance::types::{
        ProposalKind, ValidationFeePayoutLifecycleProposal, ValidationFeePolicyProposal,
    };

    let lifecycle_id = entry
        .payout_lifecycle
        .as_ref()
        .map(|reference| reference.parliament_authorization.proposal_id);
    let policy_kind = ProposalKind::ValidationFeePolicy(ValidationFeePolicyProposal {
        policy: entry.policy.clone(),
        payout_lifecycle_proposal_id: lifecycle_id,
        plain_electorate_rules: entry.plain_electorate_rules.clone(),
    });
    validate_parliament_authorization(
        &entry.parliament_authorization,
        &policy_kind,
        state_transaction,
    )?;

    match (
        entry.policy.treasury_payout_binding.as_ref(),
        entry.payout_lifecycle.as_ref(),
    ) {
        (None, None) if entry.policy.charging_mode == ValidationFeeChargingMode::Disabled => Ok(()),
        (Some(binding), Some(reference)) => {
            let lifecycle_kind =
                ProposalKind::ValidationFeePayoutLifecycle(ValidationFeePayoutLifecycleProposal {
                    payout_binding: binding.clone(),
                    plain_electorate_rules: reference.plain_electorate_rules.clone(),
                });
            validate_parliament_authorization(
                &reference.parliament_authorization,
                &lifecycle_kind,
                state_transaction,
            )
        }
        _ => Err(ValidationFeeAdmissionError::InvalidPolicyRegistry(
            "enabled policy requires paired payout binding and Parliament lifecycle authorization"
                .to_owned(),
        )),
    }
}

fn validate_parliament_authorization(
    authorization: &ValidationFeeParliamentAuthorizationV1,
    exact_kind: &iroha_data_model::governance::types::ProposalKind,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<(), ValidationFeeAdmissionError> {
    use iroha_data_model::governance::types::ParliamentBody;

    if let Some(reason) = authorization.invariant_error() {
        return Err(ValidationFeeAdmissionError::InvalidPolicyRegistry(
            reason.to_owned(),
        ));
    }
    let fingerprint = exact_kind.fingerprint();
    if fingerprint != authorization.proposal_fingerprint || authorization.proposal_id != fingerprint
    {
        return Err(ValidationFeeAdmissionError::InvalidPolicyRegistry(
            "stored proposal id/fingerprint does not match the exact typed proposal preimage"
                .to_owned(),
        ));
    }
    let proposal = state_transaction
        .world
        .governance_proposals
        .get(&authorization.proposal_id)
        .ok_or_else(|| {
            ValidationFeeAdmissionError::InvalidPolicyRegistry(
                "authorized governance proposal is missing".to_owned(),
            )
        })?;
    if &proposal.kind != exact_kind
        || proposal.status != crate::state::GovernanceProposalStatus::Enacted
        || proposal.enacted_at_height != Some(authorization.enacted_at_height)
    {
        return Err(ValidationFeeAdmissionError::InvalidPolicyRegistry(
            "authorized governance proposal payload, status, or enactment height differs from the registry"
                .to_owned(),
        ));
    }
    let snapshot = proposal.parliament_snapshot.as_ref().ok_or_else(|| {
        ValidationFeeAdmissionError::InvalidPolicyRegistry(
            "authorized governance proposal has no Parliament snapshot".to_owned(),
        )
    })?;
    let snapshot_bytes = norito::to_bytes(&snapshot.bodies).map_err(|_| {
        ValidationFeeAdmissionError::InvalidPolicyRegistry(
            "Parliament snapshot cannot be encoded".to_owned(),
        )
    })?;
    let digest = Blake2b512::digest(snapshot_bytes);
    let mut computed_roster_root = [0; 32];
    computed_roster_root.copy_from_slice(&digest[..32]);
    if computed_roster_root != snapshot.roster_root
        || snapshot.roster_root != authorization.proposal_time_roster_root
        || snapshot.bodies.selection_epoch != snapshot.selection_epoch
    {
        return Err(ValidationFeeAdmissionError::InvalidPolicyRegistry(
            "proposal-time Parliament roster commitment differs from retained consensus state"
                .to_owned(),
        ));
    }

    const REQUIRED_BODIES: [ParliamentBody; 7] = [
        ParliamentBody::RulesCommittee,
        ParliamentBody::AgendaCouncil,
        ParliamentBody::InterestPanel,
        ParliamentBody::ReviewPanel,
        ParliamentBody::PolicyJury,
        ParliamentBody::OversightCommittee,
        ParliamentBody::FmaCommittee,
    ];
    if REQUIRED_BODIES
        .iter()
        .any(|body| !snapshot.bodies.rosters.contains_key(body))
    {
        return Err(ValidationFeeAdmissionError::InvalidPolicyRegistry(
            "proposal-time Parliament snapshot does not contain all seven required bodies"
                .to_owned(),
        ));
    }
    let referendum_id = hex::encode(authorization.proposal_id);
    let referendum = state_transaction
        .world
        .governance_referenda
        .get(&referendum_id)
        .ok_or_else(|| {
            ValidationFeeAdmissionError::InvalidPolicyRegistry(
                "authorized referendum is missing".to_owned(),
            )
        })?;
    if referendum.h_start != authorization.referendum_window.lower
        || referendum.h_end != authorization.referendum_window.upper
        || referendum.status != crate::state::GovernanceReferendumStatus::Closed
    {
        return Err(ValidationFeeAdmissionError::InvalidPolicyRegistry(
            "authorized referendum window or finalized status differs from retained consensus state"
                .to_owned(),
        ));
    }
    let approvals = state_transaction
        .world
        .governance_stage_approvals
        .get(&referendum_id)
        .ok_or_else(|| {
            ValidationFeeAdmissionError::InvalidPolicyRegistry(
                "authorized Parliament approval records are missing".to_owned(),
            )
        })?;
    if approvals.approval_gate_height.is_none()
        || REQUIRED_BODIES.iter().copied().any(|body| {
            !approvals.quorum_met(body, snapshot.selection_epoch)
                || approvals.rejection_quorum_met(body, snapshot.selection_epoch)
        })
    {
        return Err(ValidationFeeAdmissionError::InvalidPolicyRegistry(
            "all seven Parliament bodies and their immutable approval gate are not retained"
                .to_owned(),
        ));
    }
    let finalized = proposal.finalization_evidence.as_ref().ok_or_else(|| {
        ValidationFeeAdmissionError::InvalidPolicyRegistry(
            "authorized proposal finalization evidence is missing".to_owned(),
        )
    })?;
    let typed_finalization = ValidationFeeFinalizationEvidenceV1 {
        referendum_id: finalized.referendum_id,
        finalized_at_height: finalized.finalized_at_height,
        mode: match finalized.mode {
            iroha_data_model::isi::governance::VotingMode::Zk => {
                ValidationFeeGovernanceVotingModeV1::Zk
            }
            iroha_data_model::isi::governance::VotingMode::Plain => {
                ValidationFeeGovernanceVotingModeV1::Plain
            }
        },
        approve: finalized.approve,
        reject: finalized.reject,
        abstain: finalized.abstain,
        min_turnout: finalized.min_turnout,
        approval_threshold_numerator: finalized.approval_threshold_numerator,
        approval_threshold_denominator: finalized.approval_threshold_denominator,
        approved: finalized.approved,
    };
    if finalized.proposal_id != authorization.proposal_id
        || typed_finalization != authorization.finalization
    {
        return Err(ValidationFeeAdmissionError::InvalidPolicyRegistry(
            "finalized referendum evidence differs from the typed registry authorization"
                .to_owned(),
        ));
    }
    let rules = match exact_kind {
        iroha_data_model::governance::types::ProposalKind::ValidationFeePolicy(payload) => {
            &payload.plain_electorate_rules
        }
        iroha_data_model::governance::types::ProposalKind::ValidationFeePayoutLifecycle(
            payload,
        ) => &payload.plain_electorate_rules,
        _ => {
            return Err(ValidationFeeAdmissionError::InvalidPolicyRegistry(
                "validation-fee authorization references a non-validation-fee proposal".to_owned(),
            ));
        }
    };
    let electorate = approvals
        .validation_fee_plain_electorate_snapshot
        .as_ref()
        .ok_or_else(|| {
            ValidationFeeAdmissionError::InvalidPolicyRegistry(
                "authorized proposal has no frozen PLAIN electorate snapshot".to_owned(),
            )
        })?;
    if electorate
        .context_error(authorization.proposal_id, &proposal.proposer, rules)
        .is_some()
        || electorate.captured_at_height != referendum.h_start
        || approvals.approval_gate_height != Some(electorate.approval_gate_height)
        || authorization
            .plain_electorate_snapshot_anchor_error(electorate)
            .is_some()
    {
        return Err(ValidationFeeAdmissionError::InvalidPolicyRegistry(
            "frozen PLAIN electorate snapshot differs from retained governance authorization"
                .to_owned(),
        ));
    }
    if finalized.mode != iroha_data_model::isi::governance::VotingMode::Plain
        || finalized.finalized_at_height != referendum.h_end
        || finalized.min_turnout != rules.min_turnout
        || finalized.approval_threshold_numerator != rules.approval_threshold_numerator
        || finalized.approval_threshold_denominator != rules.approval_threshold_denominator
    {
        return Err(ValidationFeeAdmissionError::InvalidPolicyRegistry(
            "finalized referendum evidence differs from the proposal-bound PLAIN electorate rules"
                .to_owned(),
        ));
    }
    Ok(())
}

fn validate_treasury_payout_contract_subject(
    policy: &ValidationFeePolicyV1,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<(), ValidationFeeAdmissionError> {
    if !treasury_payout_exemption_enabled(policy) {
        return Ok(());
    }
    let treasury = policy_treasury_account_id(policy)?;
    let binding = policy.treasury_payout_binding.as_ref().ok_or(
        ValidationFeeAdmissionError::TreasuryPayoutRuntimeBindingMismatch {
            reason: "the active Parliament policy has no typed payout binding",
        },
    )?;
    let Some(record) = crate::smartcontracts::code::fetch_bound_contract_record(
        state_transaction,
        &binding.contract_address,
    ) else {
        return Err(
            ValidationFeeAdmissionError::TreasuryPayoutRequiresActiveContractSubject {
                treasury_account_id: treasury.to_string(),
            },
        );
    };
    if record.contract_address != binding.contract_address
        || record.contract_subject != treasury
        || binding.treasury_account_id != treasury
    {
        return Err(
            ValidationFeeAdmissionError::TreasuryPayoutRuntimeBindingMismatch {
                reason: "contract address or immutable subject differs from the enacted binding",
            },
        );
    }
    if <[u8; 32]>::from(Sha256::digest(&record.code_bytes)) != binding.code_hash {
        return Err(
            ValidationFeeAdmissionError::TreasuryPayoutRuntimeBindingMismatch {
                reason: "deployed code hash differs from the enacted binding",
            },
        );
    }
    let entrypoint = binding.entrypoint.as_ref();
    if !record
        .manifest
        .entrypoints
        .as_ref()
        .is_some_and(|entrypoints| entrypoints.iter().any(|item| item.name == entrypoint))
    {
        return Err(
            ValidationFeeAdmissionError::TreasuryPayoutRuntimeBindingMismatch {
                reason: "the enacted entrypoint is absent from the deployed manifest",
            },
        );
    }
    let sbd_credit = ValidationFeeCredit {
        treasury_account_id: binding.treasury_account_id.clone(),
        fee_asset_definition_id: binding.sbd_asset_id.clone(),
        asset_scale: policy.ds_scale,
        amount: binding.batch_sbd.clone(),
    };
    validation_fee_credit_asset_spec(state_transaction, &sbd_credit)?;
    let xor_definition = state_transaction
        .world
        .asset_definition(&binding.xor_asset_id)
        .map_err(
            |_| ValidationFeeAdmissionError::TreasuryPayoutRuntimeBindingMismatch {
                reason: "the bound XOR asset definition is missing",
            },
        )?;
    if xor_definition
        .spec()
        .check(binding.min_xor_out.as_numeric())
        .is_err()
        || xor_definition
            .spec()
            .check(binding.max_xor_out.as_numeric())
            .is_err()
    {
        return Err(
            ValidationFeeAdmissionError::TreasuryPayoutRuntimeBindingMismatch {
                reason: "the enacted XOR bounds do not satisfy the bound asset numeric specification",
            },
        );
    }
    Ok(())
}

fn verified_opaque_treasury_payout_binding(
    policy: &ValidationFeePolicyV1,
    state_transaction: &StateTransaction<'_, '_>,
    runtime_origin: Option<&OpaqueDeferredRuntimeOrigin<'_>>,
) -> Result<Option<ValidationFeeTreasuryPayoutBindingV1>, ValidationFeeAdmissionError> {
    if !treasury_payout_exemption_enabled(policy) {
        return Ok(None);
    }
    let binding = policy.treasury_payout_binding.as_ref().ok_or(
        ValidationFeeAdmissionError::TreasuryPayoutRuntimeBindingMismatch {
            reason: "the active Parliament policy has no typed payout binding",
        },
    )?;
    let Some(origin) = runtime_origin else {
        return Ok(None);
    };
    if !origin.scheduled_time_trigger
        || origin.runtime_context.contract_address != binding.contract_address
        || origin.runtime_context.contract_subject != binding.treasury_account_id
        || origin.runtime_context.entrypoint != binding.entrypoint.as_ref()
        || <[u8; 32]>::from(Sha256::digest(origin.code_bytes)) != binding.code_hash
    {
        return Ok(None);
    }
    let Some(record) = crate::smartcontracts::code::fetch_bound_contract_record(
        state_transaction,
        &binding.contract_address,
    ) else {
        return Ok(None);
    };
    if record.contract_address != binding.contract_address
        || record.contract_subject != binding.treasury_account_id
        || <[u8; 32]>::from(Sha256::digest(&record.code_bytes)) != binding.code_hash
        || record.code_bytes.as_slice() != origin.code_bytes
    {
        return Ok(None);
    }
    Ok(Some(binding.clone()))
}

fn validate_policy_genesis_hash(
    policy: &ValidationFeePolicyV1,
    committed_block_hashes: &[HashOf<BlockHeader>],
) -> Result<(), ValidationFeeAdmissionError> {
    let Some(genesis_hash) = committed_block_hashes.first().map(|hash| *hash.as_ref()) else {
        return Err(ValidationFeeAdmissionError::MissingPolicyGenesis);
    };
    if policy.genesis_hash != genesis_hash {
        return Err(ValidationFeeAdmissionError::WrongPolicyGenesis {
            expected_hash_hex: hex::encode(genesis_hash),
            found_hash_hex: hex::encode(policy.genesis_hash),
        });
    }
    Ok(())
}

fn admission_rejection(error: ValidationFeeAdmissionError) -> TransactionRejectionReason {
    TransactionRejectionReason::Validation(ValidationFail::NotPermitted(format!(
        "validation-fee admission rejected transaction: {error}"
    )))
}

fn policy_fee_asset_definition_id(
    policy: &ValidationFeePolicyV1,
) -> Result<AssetDefinitionId, ValidationFeeAdmissionError> {
    Ok(policy.ds_asset_id.clone())
}

fn policy_treasury_account_id(
    policy: &ValidationFeePolicyV1,
) -> Result<AccountId, ValidationFeeAdmissionError> {
    Ok(policy.treasury_account_id.clone())
}

/// Derive the exact IVM durable-state path used for the consensus-owned fee-credit counter.
pub(crate) fn validation_fee_credit_state_key_for_address(
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
) -> StatePath {
    validation_fee_credit_scoped_state_key_for_address(
        contract_address,
        VALIDATION_FEE_CREDIT_STATE_LEAF,
    )
}

fn validation_fee_credit_asset_state_key_for_address(
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
) -> StatePath {
    validation_fee_credit_scoped_state_key_for_address(
        contract_address,
        VALIDATION_FEE_CREDIT_ASSET_STATE_LEAF,
    )
}

fn validation_fee_credit_scoped_state_key_for_address(
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
    leaf: &str,
) -> StatePath {
    let digest = hex::encode(Hash::new(contract_address.to_string().as_bytes()).as_ref());
    format!("sc/{digest}/{leaf}")
        .parse()
        .expect("validation-fee credit path must be a valid StatePath")
}

/// Return whether a durable-state key is the reserved contract-visible fee-credit leaf.
pub(crate) fn is_validation_fee_credit_state_key(key: &StatePath) -> bool {
    let Some(rest) = key.as_ref().strip_prefix("sc/") else {
        return false;
    };
    let Some((digest, leaf)) = rest.split_once('/') else {
        return false;
    };
    let reserved_leaf =
        leaf == VALIDATION_FEE_CREDIT_STATE_LEAF || leaf == VALIDATION_FEE_CREDIT_ASSET_STATE_LEAF;
    digest.len() == Hash::LENGTH * 2
        && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        && reserved_leaf
}

fn validation_fee_credit_state_keys(
    state_transaction: &StateTransaction<'_, '_>,
    treasury: &AccountId,
) -> Result<(StatePath, StatePath), ValidationFeeAdmissionError> {
    let Some(record) = crate::smartcontracts::code::fetch_bound_contract_record_by_subject(
        state_transaction,
        treasury,
    ) else {
        return Err(
            ValidationFeeAdmissionError::TreasuryPayoutRequiresActiveContractSubject {
                treasury_account_id: treasury.to_string(),
            },
        );
    };
    Ok((
        validation_fee_credit_state_key_for_address(&record.contract_address),
        validation_fee_credit_asset_state_key_for_address(&record.contract_address),
    ))
}

fn validation_fee_credit_state_schema() -> StateValueSchemaV1 {
    StateValueSchemaV1 {
        nodes: vec![StateValueNodeV1::Leaf(StateValueKindV1::Quantity)],
    }
}

/// Encode the canonical schema-bound durable value for the validation-fee credit leaf.
///
/// # Errors
///
/// Returns an IVM encoding error if the quantity or schema-bound record cannot be encoded.
pub(crate) fn encode_validation_fee_credit_state_value(
    value: &Quantity,
) -> Result<Vec<u8>, ivm::VMError> {
    let schema_payload = norito::to_bytes(&validation_fee_credit_state_schema())
        .map_err(|_| ivm::VMError::NoritoInvalid)?;
    let envelope = ivm::numeric_tlv::encode_quantity(value)?;
    norito::to_bytes(&StateValueRecordV1 {
        schema_hash: state_value_schema_hash_v1(&schema_payload),
        atoms: vec![StateValueAtomV1::Pointer(envelope)],
    })
    .map_err(|_| ivm::VMError::NoritoInvalid)
}

fn decode_validation_fee_credit_state_value(bytes: &[u8]) -> Option<Quantity> {
    if bytes.len() > MAX_STATE_VALUE_RECORD_BYTES {
        return None;
    }
    let record: StateValueRecordV1 = norito::decode_from_bytes(bytes).ok()?;
    if norito::to_bytes(&record).ok()? != bytes {
        return None;
    }
    let schema_payload = norito::to_bytes(&validation_fee_credit_state_schema()).ok()?;
    if record.schema_hash != state_value_schema_hash_v1(&schema_payload) {
        return None;
    }
    let [StateValueAtomV1::Pointer(envelope)] = record.atoms.as_slice() else {
        return None;
    };
    ivm::numeric_tlv::decode_quantity_bytes(envelope).ok()
}

fn validation_fee_credit_asset_spec(
    state_transaction: &StateTransaction<'_, '_>,
    credit: &ValidationFeeCredit,
) -> Result<NumericSpec, ValidationFeeAdmissionError> {
    let expected = NumericSpec::try_fractional(u32::from(credit.asset_scale)).map_err(|_| {
        ValidationFeeAdmissionError::InvalidPolicyInvariant(
            "validation-fee policy asset scale exceeds the numeric domain",
        )
    })?;
    let definition = state_transaction
        .world
        .asset_definition(&credit.fee_asset_definition_id)
        .map_err(
            |_| ValidationFeeAdmissionError::MissingCreditAssetDefinition {
                asset_definition_id: credit.fee_asset_definition_id.to_string(),
            },
        )?;
    let observed = definition.spec();
    if observed != expected {
        return Err(
            ValidationFeeAdmissionError::CreditAssetNumericSpecMismatch {
                asset_definition_id: credit.fee_asset_definition_id.to_string(),
                expected_scale: credit.asset_scale,
                observed_scale: observed.scale(),
            },
        );
    }
    if expected.check(credit.amount.as_numeric()).is_err() {
        return Err(ValidationFeeAdmissionError::CreditAmountOutsideAssetSpec {
            asset_definition_id: credit.fee_asset_definition_id.to_string(),
            amount: credit.amount.clone(),
            allowed_scale: credit.asset_scale,
        });
    }
    Ok(expected)
}

fn read_validation_fee_credit_balance(
    state_transaction: &StateTransaction<'_, '_>,
    credit: &ValidationFeeCredit,
) -> Result<Quantity, ValidationFeeAdmissionError> {
    let (key, asset_key) =
        validation_fee_credit_state_keys(state_transaction, &credit.treasury_account_id)?;
    let value_bytes = state_transaction.world.smart_contract_state.get(&key);
    let binding_bytes = state_transaction.world.smart_contract_state.get(&asset_key);

    let (Some(value_bytes), Some(binding_bytes)) = (value_bytes, binding_bytes) else {
        if value_bytes.is_some() || binding_bytes.is_some() {
            return Err(if value_bytes.is_some() {
                ValidationFeeAdmissionError::MalformedCreditAssetBinding {
                    state_key: asset_key.to_string(),
                }
            } else {
                ValidationFeeAdmissionError::MalformedCreditBalance {
                    state_key: key.to_string(),
                }
            });
        }
        validation_fee_credit_asset_spec(state_transaction, credit)?;
        return Ok(Quantity::zero());
    };

    let value = decode_validation_fee_credit_state_value(value_bytes).ok_or_else(|| {
        ValidationFeeAdmissionError::MalformedCreditBalance {
            state_key: key.to_string(),
        }
    })?;
    let bound_asset =
        norito::decode_from_bytes::<AssetDefinitionId>(binding_bytes).map_err(|_| {
            ValidationFeeAdmissionError::MalformedCreditAssetBinding {
                state_key: asset_key.to_string(),
            }
        })?;
    if norito::to_bytes(&bound_asset)
        .map_err(
            |_| ValidationFeeAdmissionError::MalformedCreditAssetBinding {
                state_key: asset_key.to_string(),
            },
        )?
        .as_slice()
        != binding_bytes.as_slice()
    {
        return Err(ValidationFeeAdmissionError::MalformedCreditAssetBinding {
            state_key: asset_key.to_string(),
        });
    }
    if bound_asset != credit.fee_asset_definition_id {
        return Err(ValidationFeeAdmissionError::CreditAssetBindingMismatch {
            expected_asset_definition_id: credit.fee_asset_definition_id.to_string(),
            observed_asset_definition_id: bound_asset.to_string(),
        });
    }
    let spec = validation_fee_credit_asset_spec(state_transaction, credit)?;
    if spec.check(value.as_numeric()).is_err() {
        return Err(ValidationFeeAdmissionError::CreditAmountOutsideAssetSpec {
            asset_definition_id: credit.fee_asset_definition_id.to_string(),
            amount: value,
            allowed_scale: credit.asset_scale,
        });
    }
    Ok(value)
}

fn ensure_validation_fee_credit_capacity(
    state_transaction: &StateTransaction<'_, '_>,
    credit: &ValidationFeeCredit,
) -> Result<(), ValidationFeeAdmissionError> {
    let current = read_validation_fee_credit_balance(state_transaction, credit)?;
    current.checked_add(&credit.amount).map_err(|_| {
        ValidationFeeAdmissionError::CreditBalanceOverflow {
            current,
            additional: credit.amount.clone(),
        }
    })?;
    Ok(())
}

/// Persist a previously validated fee credit in the current state transaction.
///
/// The caller must invoke this only after the corresponding signed transaction and its data
/// triggers have succeeded. Dropping the state transaction rolls this mutation back.
pub(crate) fn commit_validation_fee_credit(
    state_transaction: &mut StateTransaction<'_, '_>,
    credit: Option<&ValidationFeeCredit>,
) -> Result<(), TransactionRejectionReason> {
    let Some(credit) = credit else {
        return Ok(());
    };
    let current = read_validation_fee_credit_balance(state_transaction, credit)
        .map_err(admission_rejection)?;
    let next = current.checked_add(&credit.amount).map_err(|_| {
        admission_rejection(ValidationFeeAdmissionError::CreditBalanceOverflow {
            current,
            additional: credit.amount.clone(),
        })
    })?;
    let (key, asset_key) =
        validation_fee_credit_state_keys(state_transaction, &credit.treasury_account_id)
            .map_err(admission_rejection)?;
    let bytes = encode_validation_fee_credit_state_value(&next).map_err(|_| {
        admission_rejection(ValidationFeeAdmissionError::MalformedCreditBalance {
            state_key: key.to_string(),
        })
    })?;
    let asset_bytes = norito::to_bytes(&credit.fee_asset_definition_id).map_err(|_| {
        admission_rejection(ValidationFeeAdmissionError::MalformedCreditAssetBinding {
            state_key: asset_key.to_string(),
        })
    })?;
    state_transaction
        .world
        .smart_contract_state
        .insert(asset_key, asset_bytes);
    state_transaction
        .world
        .smart_contract_state
        .insert(key, bytes);
    Ok(())
}

fn consume_validation_fee_credit(
    state_transaction: &mut StateTransaction<'_, '_>,
    credit: &ValidationFeeCredit,
) -> Result<(), ValidationFeeAdmissionError> {
    // This validator-side mutation is the single authoritative debit. The contract may read the
    // scoped counter to avoid queueing an unaffordable batch, but guest STATE_SET/DEL are denied
    // for this leaf so contract code cannot double-debit, replenish, or forge credit.
    if credit.amount.is_zero() {
        return Ok(());
    }
    let available = read_validation_fee_credit_balance(state_transaction, credit)?;
    let remaining = available.checked_sub(&credit.amount).map_err(|_| {
        ValidationFeeAdmissionError::InsufficientCreditBalance {
            available,
            requested: credit.amount.clone(),
        }
    })?;
    let (key, _) =
        validation_fee_credit_state_keys(state_transaction, &credit.treasury_account_id)?;
    let bytes = encode_validation_fee_credit_state_value(&remaining).map_err(|_| {
        ValidationFeeAdmissionError::MalformedCreditBalance {
            state_key: key.to_string(),
        }
    })?;
    state_transaction
        .world
        .smart_contract_state
        .insert(key, bytes);
    Ok(())
}

#[cfg(test)]
fn enforce_policy(
    tx: &SignedTransaction,
    policy: &ValidationFeePolicyV1,
) -> Result<(), ValidationFeeAdmissionError> {
    enforce_policy_with_credit(tx, policy).map(|_| ())
}

/// Validate all signed fee coordinates and return only the credit whose transfer executes in the
/// top-level transaction context. Nested multisig proposal contents are signed but deferred, so
/// they are deliberately excluded until [`enforce_deferred_policy_with_credit`] runs them.
fn enforce_policy_with_credit(
    tx: &SignedTransaction,
    policy: &ValidationFeePolicyV1,
) -> Result<u64, ValidationFeeAdmissionError> {
    match policy.charging_mode {
        ValidationFeeChargingMode::Disabled => return Ok(0),
        ValidationFeeChargingMode::PerQualifyingTransferInstruction => {}
    }

    let fee_asset_definition_id = policy_fee_asset_definition_id(policy)?;
    let treasury = policy_treasury_account_id(policy)?;
    let transfer_collection =
        collect_asset_transfers(tx.instructions(), tx.authority(), &fee_asset_definition_id)?;
    let fee_asset_transfers = collect_fee_asset_transfers(
        &transfer_collection.transfers,
        policy,
        &fee_asset_definition_id,
    )?;
    let metadata_contains_validation_fee = has_validation_fee_metadata(tx.metadata());
    if metadata_contains_validation_fee {
        validate_policy_metadata(tx.metadata(), policy)?;
    }
    let fee_coordinate = validation_fee_coordinate(tx.metadata())?;
    let explicit_fee_context_index = fee_coordinate
        .map(|coordinate| {
            resolve_fee_coordinate_context(coordinate, &transfer_collection.transfers)
        })
        .transpose()?;
    let mut requires_policy_metadata = false;
    let mut credited_minor_units = 0_u64;

    for (context_index, context) in transfer_collection.contexts.iter().enumerate() {
        let transaction_fee_coordinate = if explicit_fee_context_index == Some(context_index) {
            fee_coordinate
        } else {
            None
        };
        let marker_fee_coordinate = multisig_marker_coordinate_for_context(
            context_index,
            context,
            policy,
            &transfer_collection.multisig_fee_markers,
            &fee_asset_transfers,
        )?;
        if transaction_fee_coordinate.is_some()
            && marker_fee_coordinate.is_some()
            && transaction_fee_coordinate != marker_fee_coordinate
        {
            return Err(
                ValidationFeeAdmissionError::ConflictingMultisigFeeCoordinate { context_index },
            );
        }
        let context_fee_coordinate = marker_fee_coordinate.or(transaction_fee_coordinate);
        let validated = enforce_context_policy(
            context_index,
            &context.execution_account_id,
            &treasury,
            policy,
            &fee_asset_definition_id,
            &transfer_collection.transfers,
            &fee_asset_transfers,
            context_fee_coordinate,
            false,
        )?;
        requires_policy_metadata |= validated.requires_policy_metadata;
        if context_index == 0 {
            credited_minor_units = validated.credited_minor_units;
        }
    }

    if requires_policy_metadata && !metadata_contains_validation_fee {
        validate_policy_metadata(tx.metadata(), policy)?;
    }
    Ok(credited_minor_units)
}

fn multisig_marker_coordinate_for_context(
    context_index: usize,
    context: &TransferExecutionContext,
    policy: &ValidationFeePolicyV1,
    markers: &[MultisigFeeMarkerSummary],
    fee_asset_transfers: &[FeeAssetTransferSummary],
) -> Result<Option<FeeInstructionCoordinate>, ValidationFeeAdmissionError> {
    let context_markers: Vec<_> = markers
        .iter()
        .filter(|marker| marker.context_index == context_index)
        .collect();
    if !context.requires_multisig_fee_marker {
        if context_markers.is_empty() {
            return Ok(None);
        }
        return Err(ValidationFeeAdmissionError::UnexpectedMultisigFeeMarker { context_index });
    }

    let has_fee_asset_effect = fee_asset_transfers
        .iter()
        .any(|transfer| transfer.context_index == context_index);
    if !has_fee_asset_effect {
        if context_markers.is_empty() {
            return Ok(None);
        }
        return Err(ValidationFeeAdmissionError::UnexpectedMultisigFeeMarker { context_index });
    }
    if context_markers.is_empty() {
        return Err(ValidationFeeAdmissionError::MissingMultisigFeeMarker { context_index });
    }
    if context_markers.len() != 1 {
        return Err(ValidationFeeAdmissionError::DuplicateMultisigFeeMarkers {
            context_index,
            count: context_markers.len(),
        });
    }

    let marker = context_markers[0].marker;
    if marker.policy_version != policy.policy_version {
        return Err(
            ValidationFeeAdmissionError::WrongMultisigFeeMarkerPolicyVersion {
                expected_version: policy.policy_version,
                observed_version: marker.policy_version,
            },
        );
    }
    let policy_hash = policy
        .policy_hash()
        .map_err(|_| ValidationFeeAdmissionError::PolicyHashFailed)?;
    if marker.policy_hash != policy_hash {
        return Err(
            ValidationFeeAdmissionError::WrongMultisigFeeMarkerPolicyHash {
                expected_hash_hex: hex::encode(policy_hash),
                observed_hash_hex: hex::encode(marker.policy_hash),
            },
        );
    }
    let instruction_index = usize::try_from(marker.instruction_index).map_err(|_| {
        ValidationFeeAdmissionError::MalformedMultisigFeeMarker {
            context_index,
            instruction_index: context_markers[0].marker_instruction_index,
        }
    })?;
    let entry_index = marker
        .transfer_entry_index
        .map(|entry_index| {
            usize::try_from(entry_index).map_err(|_| {
                ValidationFeeAdmissionError::MalformedMultisigFeeMarker {
                    context_index,
                    instruction_index: context_markers[0].marker_instruction_index,
                }
            })
        })
        .transpose()?;
    Ok(Some(FeeInstructionCoordinate {
        instruction_index,
        entry_index,
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ValidatedContextFee {
    requires_policy_metadata: bool,
    credited_minor_units: u64,
}

impl ValidatedContextFee {
    const NONE: Self = Self {
        requires_policy_metadata: false,
        credited_minor_units: 0,
    };
}

fn enforce_context_policy(
    context_index: usize,
    execution_account_id: &AccountId,
    treasury: &AccountId,
    policy: &ValidationFeePolicyV1,
    fee_asset_definition_id: &AssetDefinitionId,
    transfers: &[AssetTransferSummary],
    fee_asset_transfers: &[FeeAssetTransferSummary],
    fee_coordinate: Option<FeeInstructionCoordinate>,
    allow_implicit_context_fee: bool,
) -> Result<ValidatedContextFee, ValidationFeeAdmissionError> {
    let mut qualifying_transfer_count = 0usize;
    let mut uncoordinated_fee_candidates = Vec::new();
    if let Some(fee_coordinate) = fee_coordinate {
        let fee_transfer = validate_explicit_fee_coordinate(
            fee_coordinate,
            context_index,
            transfers,
            fee_asset_transfers,
            execution_account_id,
            treasury,
            fee_asset_definition_id,
        )?;

        for transfer in fee_asset_transfers
            .iter()
            .filter(|transfer| transfer.context_index == context_index)
        {
            if fee_coordinate.matches(transfer) {
                continue;
            }
            qualifying_transfer_count += 1;
        }

        if qualifying_transfer_count == 0 {
            if fee_transfer.amount_minor_units != 0 {
                return Err(ValidationFeeAdmissionError::WrongFeeAmount {
                    expected_minor_units: 0,
                    observed_minor_units: fee_transfer.amount_minor_units,
                });
            }
            return Ok(ValidatedContextFee::NONE);
        }

        let required_fee_minor_units = required_fee_minor_units(qualifying_transfer_count, policy)?;
        if fee_transfer.amount_minor_units != required_fee_minor_units {
            return Err(ValidationFeeAdmissionError::WrongFeeAmount {
                expected_minor_units: required_fee_minor_units,
                observed_minor_units: fee_transfer.amount_minor_units,
            });
        }

        return Ok(ValidatedContextFee {
            requires_policy_metadata: true,
            credited_minor_units: required_fee_minor_units,
        });
    }

    for transfer in fee_asset_transfers
        .iter()
        .filter(|transfer| transfer.context_index == context_index)
    {
        if allow_implicit_context_fee
            && &transfer.source_account_id == execution_account_id
            && &transfer.destination_account_id == treasury
        {
            uncoordinated_fee_candidates.push(transfer);
        } else {
            qualifying_transfer_count += 1;
        }
    }

    if qualifying_transfer_count == 0 {
        if uncoordinated_fee_candidates.is_empty() {
            return Ok(ValidatedContextFee::NONE);
        }
        if uncoordinated_fee_candidates.len() > 1 {
            return Err(ValidationFeeAdmissionError::DuplicateFeeInstructions {
                count: uncoordinated_fee_candidates.len(),
            });
        }
        return Err(ValidationFeeAdmissionError::MissingFeeInstructionCoordinate);
    }

    if !allow_implicit_context_fee {
        let uncoordinated_fee_candidate_count = fee_asset_transfers
            .iter()
            .filter(|transfer| transfer.context_index == context_index)
            .filter(|transfer| {
                &transfer.source_account_id == execution_account_id
                    && &transfer.destination_account_id == treasury
            })
            .count();
        if uncoordinated_fee_candidate_count > 1 {
            return Err(ValidationFeeAdmissionError::DuplicateFeeInstructions {
                count: uncoordinated_fee_candidate_count,
            });
        }
        if uncoordinated_fee_candidate_count == 1 {
            return Err(ValidationFeeAdmissionError::MissingFeeInstructionCoordinate);
        }
    }

    if uncoordinated_fee_candidates.is_empty() {
        let required_fee_minor_units = required_fee_minor_units(qualifying_transfer_count, policy)?;
        return Err(ValidationFeeAdmissionError::MissingFee {
            required_minor_units: required_fee_minor_units,
        });
    }
    if uncoordinated_fee_candidates.len() > 1 {
        return Err(ValidationFeeAdmissionError::DuplicateFeeInstructions {
            count: uncoordinated_fee_candidates.len(),
        });
    }

    let required_fee_minor_units = required_fee_minor_units(qualifying_transfer_count, policy)?;
    let fee_transfer = &uncoordinated_fee_candidates[0];
    if fee_transfer.amount_minor_units != required_fee_minor_units {
        return Err(ValidationFeeAdmissionError::WrongFeeAmount {
            expected_minor_units: required_fee_minor_units,
            observed_minor_units: fee_transfer.amount_minor_units,
        });
    }

    Ok(ValidatedContextFee {
        requires_policy_metadata: true,
        credited_minor_units: required_fee_minor_units,
    })
}

fn treasury_payout_exemption_enabled(policy: &ValidationFeePolicyV1) -> bool {
    policy
        .exemption_classes
        .iter()
        .any(|class| class == VALIDATION_FEE_TREASURY_PAYOUT_EXEMPTION_CLASS)
}

fn validate_explicit_fee_coordinate<'a>(
    fee_coordinate: FeeInstructionCoordinate,
    context_index: usize,
    transfers: &'a [AssetTransferSummary],
    fee_asset_transfers: &'a [FeeAssetTransferSummary],
    execution_account_id: &AccountId,
    treasury: &AccountId,
    fee_asset_definition_id: &AssetDefinitionId,
) -> Result<&'a FeeAssetTransferSummary, ValidationFeeAdmissionError> {
    let Some(raw_fee_transfer) = transfers.iter().find(|transfer| {
        transfer.context_index == context_index && fee_coordinate.matches(*transfer)
    }) else {
        return Err(ValidationFeeAdmissionError::FeeInstructionNotFound {
            instruction_index: fee_coordinate.instruction_index,
            entry_index: fee_coordinate.entry_index,
        });
    };
    if &raw_fee_transfer.source_account_id != execution_account_id {
        return Err(ValidationFeeAdmissionError::WrongFeeSource {
            instruction_index: fee_coordinate.instruction_index,
            entry_index: fee_coordinate.entry_index,
        });
    }
    if &raw_fee_transfer.asset_definition_id != fee_asset_definition_id {
        return Err(ValidationFeeAdmissionError::WrongFeeAsset {
            instruction_index: fee_coordinate.instruction_index,
            entry_index: fee_coordinate.entry_index,
        });
    }
    if &raw_fee_transfer.destination_account_id != treasury {
        return Err(ValidationFeeAdmissionError::WrongFeeBeneficiary {
            instruction_index: fee_coordinate.instruction_index,
            entry_index: fee_coordinate.entry_index,
            expected_account_id: treasury.to_string(),
            observed_account_id: raw_fee_transfer.destination_account_id.to_string(),
        });
    }

    fee_asset_transfers
        .iter()
        .find(|transfer| {
            transfer.context_index == context_index && fee_coordinate.matches(*transfer)
        })
        .ok_or(ValidationFeeAdmissionError::FeeInstructionNotFound {
            instruction_index: fee_coordinate.instruction_index,
            entry_index: fee_coordinate.entry_index,
        })
}

fn resolve_fee_coordinate_context(
    fee_coordinate: FeeInstructionCoordinate,
    transfers: &[AssetTransferSummary],
) -> Result<usize, ValidationFeeAdmissionError> {
    let mut matched_context_index = None;
    for transfer in transfers
        .iter()
        .filter(|transfer| fee_coordinate.matches(*transfer))
    {
        match matched_context_index {
            None => matched_context_index = Some(transfer.context_index),
            Some(context_index) if context_index == transfer.context_index => {}
            Some(_) => {
                return Err(
                    ValidationFeeAdmissionError::AmbiguousFeeInstructionCoordinate {
                        instruction_index: fee_coordinate.instruction_index,
                        entry_index: fee_coordinate.entry_index,
                    },
                );
            }
        }
    }
    matched_context_index.ok_or(ValidationFeeAdmissionError::FeeInstructionNotFound {
        instruction_index: fee_coordinate.instruction_index,
        entry_index: fee_coordinate.entry_index,
    })
}

fn required_fee_minor_units(
    qualifying_transfer_count: usize,
    policy: &ValidationFeePolicyV1,
) -> Result<u64, ValidationFeeAdmissionError> {
    let per_transfer_minor_units =
        quantity_to_minor_units(&policy.fee, policy.ds_scale, usize::MAX)
            .map_err(|_| ValidationFeeAdmissionError::RequiredFeeOverflow)?;
    u64::try_from(
        (qualifying_transfer_count as u128)
            .checked_mul(u128::from(per_transfer_minor_units))
            .ok_or(ValidationFeeAdmissionError::RequiredFeeOverflow)?,
    )
    .map_err(|_| ValidationFeeAdmissionError::RequiredFeeOverflow)
}

fn validation_fee_coordinate(
    metadata: &Metadata,
) -> Result<Option<FeeInstructionCoordinate>, ValidationFeeAdmissionError> {
    let Some(instruction_index_value) = metadata.get(VALIDATION_FEE_INSTRUCTION_INDEX_METADATA_KEY)
    else {
        if metadata
            .get(VALIDATION_FEE_TRANSFER_ENTRY_INDEX_METADATA_KEY)
            .is_some()
        {
            return Err(ValidationFeeAdmissionError::MalformedFeeInstructionMetadata);
        }
        return Ok(None);
    };
    let instruction_index = instruction_index_value
        .try_into_any_norito::<u64>()
        .map_err(|_| ValidationFeeAdmissionError::MalformedFeeInstructionMetadata)?;
    let instruction_index = usize::try_from(instruction_index)
        .map_err(|_| ValidationFeeAdmissionError::MalformedFeeInstructionMetadata)?;

    let entry_index = metadata
        .get(VALIDATION_FEE_TRANSFER_ENTRY_INDEX_METADATA_KEY)
        .map(|value| {
            value
                .try_into_any_norito::<u64>()
                .map_err(|_| ValidationFeeAdmissionError::MalformedFeeInstructionMetadata)
                .and_then(|entry_index| {
                    usize::try_from(entry_index)
                        .map_err(|_| ValidationFeeAdmissionError::MalformedFeeInstructionMetadata)
                })
        })
        .transpose()?;

    Ok(Some(FeeInstructionCoordinate {
        instruction_index,
        entry_index,
    }))
}

fn validate_policy_metadata(
    metadata: &Metadata,
    policy: &ValidationFeePolicyV1,
) -> Result<(), ValidationFeeAdmissionError> {
    let observed_version = metadata
        .get(VALIDATION_FEE_POLICY_VERSION_METADATA_KEY)
        .ok_or(ValidationFeeAdmissionError::MissingPolicyVersionMetadata)?
        .try_into_any_norito::<u64>()
        .map_err(|_| ValidationFeeAdmissionError::MalformedPolicyVersionMetadata)?;
    if observed_version != policy.policy_version {
        return Err(ValidationFeeAdmissionError::WrongPolicyVersionMetadata {
            expected_version: policy.policy_version,
            observed_version,
        });
    }

    let observed_hash_hex = metadata
        .get(VALIDATION_FEE_POLICY_HASH_METADATA_KEY)
        .ok_or(ValidationFeeAdmissionError::MissingPolicyHashMetadata)?
        .try_into_any_norito::<String>()
        .map_err(|_| ValidationFeeAdmissionError::MalformedPolicyHashMetadata)?;
    let observed_hash = decode_hash_hex(&observed_hash_hex)
        .ok_or(ValidationFeeAdmissionError::MalformedPolicyHashMetadata)?;
    let policy_hash = policy
        .policy_hash()
        .map_err(|_| ValidationFeeAdmissionError::PolicyHashFailed)?;
    if observed_hash != policy_hash {
        return Err(ValidationFeeAdmissionError::WrongPolicyHashMetadata {
            expected_hash_hex: hex::encode(policy_hash),
            observed_hash_hex,
        });
    }

    Ok(())
}

fn has_validation_fee_metadata(metadata: &Metadata) -> bool {
    metadata
        .get(VALIDATION_FEE_POLICY_VERSION_METADATA_KEY)
        .is_some()
        || metadata
            .get(VALIDATION_FEE_POLICY_HASH_METADATA_KEY)
            .is_some()
        || metadata
            .get(VALIDATION_FEE_INSTRUCTION_INDEX_METADATA_KEY)
            .is_some()
        || metadata
            .get(VALIDATION_FEE_TRANSFER_ENTRY_INDEX_METADATA_KEY)
            .is_some()
}

/// Return whether a signed transaction advertises validation-fee policy/coordinate metadata.
/// Such transactions require consensus credit post-processing and must not use detached batch
/// merge paths that commit effects before admission facts.
pub(crate) fn transaction_has_validation_fee_metadata(tx: &SignedTransaction) -> bool {
    has_validation_fee_metadata(tx.metadata())
}

fn collect_asset_transfers(
    executable: &Executable,
    authority: &AccountId,
    fee_asset_definition_id: &AssetDefinitionId,
) -> Result<TransferCollection, ValidationFeeAdmissionError> {
    let batch_instructions;
    let instructions = match executable {
        Executable::Instructions(instructions) => instructions.as_ref(),
        // The overlay is part of the signed transaction payload and is bound to the bytecode by
        // the proved-IVM attachment. Proof verification still runs before the overlay executes.
        Executable::IvmProved(proved) => proved.overlay.as_ref(),
        Executable::Batch(items) => {
            if items
                .iter()
                .any(|item| matches!(item, ExecutableBatchItem::ContractCall(_)))
            {
                return Err(ValidationFeeAdmissionError::UnsupportedExecutable);
            }
            batch_instructions = items
                .iter()
                .filter_map(|item| match item {
                    ExecutableBatchItem::Instruction(instruction) => Some(instruction.clone()),
                    ExecutableBatchItem::ContractCall(_) => None,
                })
                .collect::<Vec<_>>();
            &batch_instructions
        }
        Executable::ContractCall(_) | Executable::Ivm(_) => {
            return Err(ValidationFeeAdmissionError::UnsupportedExecutable);
        }
    };

    let mut collection = TransferCollection {
        contexts: vec![TransferExecutionContext {
            execution_account_id: authority.clone(),
            requires_multisig_fee_marker: false,
        }],
        transfers: Vec::new(),
        multisig_fee_markers: Vec::new(),
    };
    collect_instruction_asset_transfers(instructions, 0, fee_asset_definition_id, &mut collection)?;
    Ok(collection)
}

fn repo_touches_fee_asset(
    cash_asset_definition_id: &AssetDefinitionId,
    collateral_asset_definition_id: &AssetDefinitionId,
    fee_asset_definition_id: &AssetDefinitionId,
) -> bool {
    cash_asset_definition_id == fee_asset_definition_id
        || collateral_asset_definition_id == fee_asset_definition_id
}

fn native_fee_asset_movement_wire_id(
    instruction: &InstructionBox,
    fee_asset_definition_id: &AssetDefinitionId,
) -> Option<&'static str> {
    if let Some(repo) = instruction.as_any().downcast_ref::<RepoInstructionBox>() {
        match repo {
            RepoInstructionBox::Initiate(isi)
                if repo_touches_fee_asset(
                    isi.cash_leg.asset_definition_id(),
                    isi.collateral_leg.asset_definition_id(),
                    fee_asset_definition_id,
                ) =>
            {
                return Some(RepoIsi::WIRE_ID);
            }
            // Reversal terms are loaded from the immutable on-chain agreement rather than
            // committed in the signed instruction. Without a signed effect plan, admission
            // cannot prove that the policy asset is untouched, so this path must fail closed.
            RepoInstructionBox::Reverse(_) => {
                return Some(ReverseRepoIsi::WIRE_ID);
            }
            RepoInstructionBox::Initiate(_) | RepoInstructionBox::MarginCall(_) => {}
        }
    }

    if let Some(isi) = instruction.as_any().downcast_ref::<RepoIsi>()
        && repo_touches_fee_asset(
            isi.cash_leg.asset_definition_id(),
            isi.collateral_leg.asset_definition_id(),
            fee_asset_definition_id,
        )
    {
        return Some(RepoIsi::WIRE_ID);
    }

    if instruction
        .as_any()
        .downcast_ref::<ReverseRepoIsi>()
        .is_some()
    {
        return Some(ReverseRepoIsi::WIRE_ID);
    }

    if let Some(settlement) = instruction
        .as_any()
        .downcast_ref::<SettlementInstructionBox>()
    {
        match settlement {
            SettlementInstructionBox::Dvp(isi)
                if isi.delivery_leg.asset_definition_id() == fee_asset_definition_id
                    || isi.payment_leg.asset_definition_id() == fee_asset_definition_id =>
            {
                return Some(DvpIsi::WIRE_ID);
            }
            SettlementInstructionBox::Pvp(isi)
                if isi.primary_leg.asset_definition_id() == fee_asset_definition_id
                    || isi.counter_leg.asset_definition_id() == fee_asset_definition_id =>
            {
                return Some(PvpIsi::WIRE_ID);
            }
            SettlementInstructionBox::SettleFxCorridor(isi)
                if isi.source_asset_definition_id == *fee_asset_definition_id
                    || isi.destination_asset_definition_id == *fee_asset_definition_id =>
            {
                return Some(SettleFxCorridor::WIRE_ID);
            }
            SettlementInstructionBox::Dvp(_)
            | SettlementInstructionBox::Pvp(_)
            | SettlementInstructionBox::SetFxCorridorPolicy(_)
            | SettlementInstructionBox::SettleFxCorridor(_) => {}
        }
    }

    if let Some(isi) = instruction.as_any().downcast_ref::<DvpIsi>()
        && (isi.delivery_leg.asset_definition_id() == fee_asset_definition_id
            || isi.payment_leg.asset_definition_id() == fee_asset_definition_id)
    {
        return Some(DvpIsi::WIRE_ID);
    }

    if let Some(isi) = instruction.as_any().downcast_ref::<PvpIsi>()
        && (isi.primary_leg.asset_definition_id() == fee_asset_definition_id
            || isi.counter_leg.asset_definition_id() == fee_asset_definition_id)
    {
        return Some(PvpIsi::WIRE_ID);
    }

    if let Some(isi) = instruction.as_any().downcast_ref::<SettleFxCorridor>()
        && (isi.source_asset_definition_id == *fee_asset_definition_id
            || isi.destination_asset_definition_id == *fee_asset_definition_id)
    {
        return Some(SettleFxCorridor::WIRE_ID);
    }

    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NativeInstructionDsEffectDisposition {
    /// A transparent transfer whose signed source, destination, asset, and amount are collected.
    ExplicitAssetTransfer,
    /// A multisig proposal whose signed nested instructions are collected recursively.
    RecursiveMultisigProposal,
    /// A payer/recipient-signed conversion between a transparent balance and protocol escrow.
    AuditedKagemushaOfflineConversion,
    /// Deferred execution is guarded again when the stored trigger/proposal is materialized.
    GuardedDeferredEffect,
    /// Audited not to change numeric asset balances or supply.
    AuditedNoDsEffect,
    /// Known to be able to move, mint, burn, delete, lock, or derive an DS effect.
    RejectKnownDsCapable(&'static str),
    /// Present in the actual native dispatch table, but not yet classified by this guard.
    UnclassifiedDispatchable(&'static str),
    /// Custom or otherwise absent from the native dispatch table.
    Unknown,
}

fn native_instruction_ds_effect_disposition(
    instruction: &InstructionBox,
    fee_asset_definition_id: &AssetDefinitionId,
) -> NativeInstructionDsEffectDisposition {
    macro_rules! reject_known {
        ($($ty:ty),+ $(,)?) => {
            $(
                if instruction.as_any().downcast_ref::<$ty>().is_some() {
                    return NativeInstructionDsEffectDisposition::RejectKnownDsCapable(
                        core::any::type_name::<$ty>(),
                    );
                }
            )+
        };
    }

    macro_rules! audited_no_ds_effect {
        ($($ty:ty),+ $(,)?) => {
            $(
                if instruction.as_any().downcast_ref::<$ty>().is_some() {
                    return NativeInstructionDsEffectDisposition::AuditedNoDsEffect;
                }
            )+
        };
    }

    if instruction
        .as_any()
        .downcast_ref::<TransferAssetBatch>()
        .is_some()
        || instruction
            .as_any()
            .downcast_ref::<Transfer<Asset, Quantity, Account>>()
            .is_some()
    {
        return NativeInstructionDsEffectDisposition::ExplicitAssetTransfer;
    }

    if let Some(transfer) = instruction.as_any().downcast_ref::<TransferBox>() {
        return match transfer {
            TransferBox::Asset(_) => NativeInstructionDsEffectDisposition::ExplicitAssetTransfer,
            TransferBox::Domain(_) | TransferBox::AssetDefinition(_) => {
                NativeInstructionDsEffectDisposition::AuditedNoDsEffect
            }
            // NFT receipt can implicitly create an account and charge an account-admission fee.
            TransferBox::Nft(_) => {
                NativeInstructionDsEffectDisposition::RejectKnownDsCapable(core::any::type_name::<
                    TransferBox,
                >())
            }
        };
    }

    if let Ok(multisig) = MultisigInstructionBox::try_from(instruction) {
        return match multisig {
            MultisigInstructionBox::Propose(_) => {
                NativeInstructionDsEffectDisposition::RecursiveMultisigProposal
            }
            MultisigInstructionBox::Approve(_) => {
                NativeInstructionDsEffectDisposition::GuardedDeferredEffect
            }
            MultisigInstructionBox::Register(_) | MultisigInstructionBox::Cancel(_) => {
                NativeInstructionDsEffectDisposition::AuditedNoDsEffect
            }
        };
    }

    if let Some(register) = instruction.as_any().downcast_ref::<RegisterBox>() {
        return match register {
            // Trigger artifacts are traversed by the opaque-deferred guards and checked again
            // immediately before their concrete instruction groups execute.
            RegisterBox::Trigger(_) => NativeInstructionDsEffectDisposition::GuardedDeferredEffect,
            RegisterBox::Peer(_)
            | RegisterBox::Domain(_)
            | RegisterBox::Account(_)
            | RegisterBox::AssetDefinition(_)
            | RegisterBox::Nft(_)
            | RegisterBox::Role(_) => NativeInstructionDsEffectDisposition::AuditedNoDsEffect,
        };
    }

    if let Some(unregister) = instruction.as_any().downcast_ref::<UnregisterBox>() {
        return match unregister {
            // Removing these containers can delete policy-DS balances or total supply without a
            // transparent transfer/burn instruction.
            UnregisterBox::Domain(_)
            | UnregisterBox::Account(_)
            | UnregisterBox::AssetDefinition(_) => {
                NativeInstructionDsEffectDisposition::RejectKnownDsCapable(core::any::type_name::<
                    UnregisterBox,
                >())
            }
            UnregisterBox::Peer(_)
            | UnregisterBox::Nft(_)
            | UnregisterBox::Role(_)
            | UnregisterBox::Trigger(_) => NativeInstructionDsEffectDisposition::AuditedNoDsEffect,
        };
    }

    if let Some(mint) = instruction.as_any().downcast_ref::<MintBox>() {
        return match mint {
            // Quantity mint is supply-changing and can also charge an implicit account fee.
            MintBox::Asset(_) => {
                NativeInstructionDsEffectDisposition::RejectKnownDsCapable(core::any::type_name::<
                    MintBox,
                >())
            }
            MintBox::TriggerRepetitions(_) => {
                NativeInstructionDsEffectDisposition::AuditedNoDsEffect
            }
        };
    }
    if let Some(burn) = instruction.as_any().downcast_ref::<BurnBox>() {
        return match burn {
            BurnBox::Asset(_) => {
                NativeInstructionDsEffectDisposition::RejectKnownDsCapable(core::any::type_name::<
                    BurnBox,
                >())
            }
            BurnBox::TriggerRepetitions(_) => {
                NativeInstructionDsEffectDisposition::AuditedNoDsEffect
            }
        };
    }
    reject_known!(Mint<Quantity, Asset>, Burn<Quantity, Asset>);

    if let Some(instruction_wire_id) =
        native_fee_asset_movement_wire_id(instruction, fee_asset_definition_id)
    {
        return NativeInstructionDsEffectDisposition::RejectKnownDsCapable(instruction_wire_id);
    }

    // Kagemusha does not expose an arbitrary transparent account-to-account transfer. A top-up
    // can only debit the payer authenticated inside the request and reserve the exact amount in
    // protocol escrow; a redemption can only debit provenance-bound protocol escrow and credit
    // the recipient authenticated inside the request. The offline peer-to-peer value transition
    // is proof-bound and does not execute a ledger transfer instruction. Keep this distinct from
    // `AuditedNoDsEffect`: the operations do change transparent balances, but they are closed
    // custody conversions rather than qualifying `Transfer<Asset, Quantity, Account>` principal
    // instructions under `PerQualifyingTransferInstruction`.
    if let Some(top_up) = instruction
        .as_any()
        .downcast_ref::<iroha_data_model::isi::offline::TopUpKagemushaRecursiveV4>(
    ) {
        return if top_up.request.asset.definition() == fee_asset_definition_id {
            NativeInstructionDsEffectDisposition::AuditedKagemushaOfflineConversion
        } else {
            NativeInstructionDsEffectDisposition::AuditedNoDsEffect
        };
    }
    if let Some(redeem) = instruction
        .as_any()
        .downcast_ref::<iroha_data_model::isi::offline::RedeemKagemushaRecursiveV4>(
    ) {
        return if &redeem.request.bundle.statement.asset == fee_asset_definition_id {
            NativeInstructionDsEffectDisposition::AuditedKagemushaOfflineConversion
        } else {
            NativeInstructionDsEffectDisposition::AuditedNoDsEffect
        };
    }

    // Repo initiation and settlement paths with signed non-policy-DS legs were audited above.
    // Reverse-repo settlement is always rejected because its legs are state-derived. Margin calls
    // do not move assets. Any signed policy-DS leg was already rejected.
    audited_no_ds_effect!(
        RepoInstructionBox,
        RepoIsi,
        iroha_data_model::isi::repo::RepoMarginCallIsi,
        SettlementInstructionBox,
        DvpIsi,
        PvpIsi,
        SetFxCorridorPolicy,
        SettleFxCorridor,
    );

    macro_rules! reject_fee_asset_transfer_control {
        ($ty:ty) => {
            if let Some(control) = instruction.as_any().downcast_ref::<$ty>() {
                return if control.asset_definition_id == *fee_asset_definition_id {
                    NativeInstructionDsEffectDisposition::RejectKnownDsCapable(
                        core::any::type_name::<$ty>(),
                    )
                } else {
                    NativeInstructionDsEffectDisposition::AuditedNoDsEffect
                };
            }
        };
    }
    // Availability, blacklists, and limits do not change balances, but applying them to the policy DS
    // would encumber treasury/user holdings outside the signed transfer-and-fee effect.
    reject_fee_asset_transfer_control!(iroha_data_model::isi::SetAssetTransferAvailability);
    reject_fee_asset_transfer_control!(iroha_data_model::isi::SetAssetTransferBlacklist);
    reject_fee_asset_transfer_control!(iroha_data_model::isi::SetAssetTransferControl);
    reject_fee_asset_transfer_control!(iroha_data_model::isi::SetAssetHoldingLimit);

    // These families have native, state-derived balance/supply/custody effects that cannot be
    // represented faithfully as a signed transparent transfer coordinate. Keep them disabled
    // until they have an effect-plan representation covered by the user signature.
    if let Some(commit) = instruction
        .as_any()
        .downcast_ref::<iroha_data_model::isi::smart_contract_code::CommitContractDeployment>(
    ) {
        return if commit.expected_previous_contract_address().is_some() {
            // Rotation deactivates the exact prior target and therefore has the same policy-era
            // rebinding risk as an explicit DeactivateContractInstance.
            NativeInstructionDsEffectDisposition::RejectKnownDsCapable(core::any::type_name::<
                iroha_data_model::isi::smart_contract_code::CommitContractDeployment,
            >())
        } else {
            NativeInstructionDsEffectDisposition::AuditedNoDsEffect
        };
    }
    reject_known!(
        // Active-policy deployments are intentionally one-way: registration and first
        // activation are balance-neutral (and allowed below), while removal/deactivation
        // would make a contract subject re-bindable and could redirect assets sent to that
        // subject after its code identity was reviewed.
        iroha_data_model::isi::smart_contract_code::DeactivateContractInstance,
        iroha_data_model::isi::smart_contract_code::RemoveSmartContractBytes,
        iroha_data_model::isi::SetAssetDefinitionBalancePolicy,
        iroha_data_model::isi::rwa::RwaInstructionBox,
        iroha_data_model::isi::rwa::RegisterRwa,
        iroha_data_model::isi::rwa::TransferRwa,
        iroha_data_model::isi::rwa::MergeRwas,
        iroha_data_model::isi::rwa::RedeemRwa,
        iroha_data_model::isi::rwa::FreezeRwa,
        iroha_data_model::isi::rwa::UnfreezeRwa,
        iroha_data_model::isi::rwa::HoldRwa,
        iroha_data_model::isi::rwa::ReleaseRwa,
        iroha_data_model::isi::rwa::ForceTransferRwa,
        iroha_data_model::isi::rwa::SetRwaControls,
        iroha_data_model::isi::sorafs::RegisterPinManifest,
        iroha_data_model::isi::account_recovery::ReplaceAccountController,
        iroha_data_model::isi::account_recovery::FinalizeAccountRecovery,
        iroha_data_model::isi::alias_setup::EnsureAlias,
        iroha_data_model::isi::alias_setup::RenewAliasLease,
        iroha_data_model::isi::social::ClaimTwitterFollowReward,
        iroha_data_model::isi::social::SendToTwitter,
        iroha_data_model::isi::social::CancelTwitterEscrow,
        iroha_data_model::isi::escrow::OpenAssetEscrow,
        iroha_data_model::isi::escrow::ReleaseAssetEscrow,
        iroha_data_model::isi::escrow::CancelAssetEscrow,
        iroha_data_model::isi::escrow::ResolveEscrowDispute,
        iroha_data_model::isi::escrow::OpenAssetLock,
        iroha_data_model::isi::escrow::OpenConditionalEscrow,
        iroha_data_model::isi::escrow::AttestEscrowCondition,
        iroha_data_model::isi::escrow::ExpireConditionalEscrow,
        iroha_data_model::isi::escrow::DrawdownAssetLock,
        iroha_data_model::isi::escrow::CancelAssetLock,
        iroha_data_model::isi::escrow::ExpireAssetLock,
        iroha_data_model::isi::escrow::OpenAnonymousAssetEscrow,
        iroha_data_model::isi::escrow::ReleaseAnonymousAssetEscrow,
        iroha_data_model::isi::escrow::CancelAnonymousAssetEscrow,
        iroha_data_model::isi::escrow::ResolveAnonymousEscrowDispute,
        iroha_data_model::isi::vpn::OpenVpnLeaseEscrow,
        iroha_data_model::isi::vpn::SettleVpnLease,
        iroha_data_model::isi::vpn::RefundExpiredVpnLease,
        iroha_data_model::isi::oracle::SubmitOracleObservation,
        iroha_data_model::isi::oracle::AggregateOracleFeed,
        iroha_data_model::isi::oracle::OpenOracleDispute,
        iroha_data_model::isi::oracle::ResolveOracleDispute,
        iroha_data_model::isi::staking::RegisterPublicLaneValidator,
        iroha_data_model::isi::staking::BondPublicLaneStake,
        iroha_data_model::isi::staking::SchedulePublicLaneUnbond,
        iroha_data_model::isi::staking::FinalizePublicLaneUnbond,
        iroha_data_model::isi::staking::SlashPublicLaneValidator,
        iroha_data_model::isi::staking::RecordPublicLaneRewards,
        iroha_data_model::isi::staking::ClaimPublicLaneRewards,
        iroha_data_model::isi::privacy::SubmitPrivacyProofV1,
        iroha_data_model::isi::zk::RegisterZkAsset,
        iroha_data_model::isi::zk::ScheduleConfidentialPolicyTransition,
        iroha_data_model::isi::zk::CancelConfidentialPolicyTransition,
        iroha_data_model::isi::zk::Shield,
        iroha_data_model::isi::zk::ZkTransfer,
        iroha_data_model::isi::zk::Unshield,
        iroha_data_model::isi::governance::CastZkBallot,
        iroha_data_model::isi::governance::CastPlainBallot,
        iroha_data_model::isi::governance::RecordCitizenServiceOutcome,
        iroha_data_model::isi::governance::RegisterCitizen,
        iroha_data_model::isi::governance::UnregisterCitizen,
        iroha_data_model::isi::governance::SlashGovernanceLock,
        iroha_data_model::isi::governance::RestituteGovernanceLock,
    );

    // Narrow allowlist of native families whose handlers only mutate metadata, permissions,
    // control-plane records, or deferred-execution bookkeeping.
    audited_no_ds_effect!(
        iroha_data_model::isi::register::RegisterPeerWithPop,
        // These lifecycle steps only register content-addressed artifacts or create an
        // initially absent address -> code-hash binding. The executor rejects activation
        // over an address already bound to a different hash. Deactivation/removal remain
        // rejected above while the validation-fee policy is active, so ordinary users can
        // deploy permissionless contracts without creating a policy-era rebind path.
        iroha_data_model::isi::smart_contract_code::RegisterSmartContractCode,
        iroha_data_model::isi::smart_contract_code::RegisterSmartContractBytes,
        iroha_data_model::isi::smart_contract_code::UploadSmartContractCodeChunk,
        iroha_data_model::isi::smart_contract_code::FinalizeSmartContractCodeUpload,
        iroha_data_model::isi::smart_contract_code::CancelSmartContractCodeUpload,
        iroha_data_model::isi::smart_contract_code::ActivateContractInstance,
        // Privacy governance and bootstrap instructions affect only typed
        // privacy state and rollback-safe privacy budgets. Proof admission is
        // classified above because ZK-ACE can authorize a transparent transfer.
        iroha_data_model::isi::privacy::RegisterPrivacyProtocolActivationV1,
        iroha_data_model::isi::privacy::TransitionPrivacyProtocolLifecycleV1,
        iroha_data_model::isi::privacy::PublishPrivacyRootV1,
        iroha_data_model::isi::privacy::BootstrapPrivacyOrchardPoolV1,
        iroha_data_model::isi::privacy::BootstrapPrivacyProofManagedPoolV1,
        iroha_data_model::isi::privacy::BootstrapPrivacyPgcAccountsV1,
        iroha_data_model::isi::privacy::BootstrapPrivacyZkAmsRegistryV1,
        iroha_data_model::isi::privacy::RegisterPrivacyZkAcePolicyV1,
        iroha_data_model::isi::privacy::RotatePrivacyZkAcePolicyV1,
        iroha_data_model::isi::privacy::RevokePrivacyZkAcePolicyV1,
        SetKeyValueBox,
        RemoveKeyValueBox,
        iroha_data_model::isi::SetAssetKeyValue,
        iroha_data_model::isi::RemoveAssetKeyValue,
        iroha_data_model::isi::AddSignatory,
        iroha_data_model::isi::RemoveSignatory,
        iroha_data_model::isi::SetAccountQuorum,
        iroha_data_model::isi::alias_setup::ConfigureAliasAutoRenew,
        iroha_data_model::isi::alias_setup::RebindAccountAlias,
        iroha_data_model::isi::alias_setup::CompareAndSetPrimaryAccountAlias,
        GrantBox,
        RevokeBox,
        ExecuteTrigger,
        SetParameter,
        Upgrade,
        Log,
        iroha_data_model::isi::SetAssetDefinitionAlias,
        SetKeyValue<Trigger>,
    );

    match crate::smartcontracts::isi::registered_native_instruction_type_name(instruction) {
        Some(type_name) => {
            NativeInstructionDsEffectDisposition::UnclassifiedDispatchable(type_name)
        }
        None => NativeInstructionDsEffectDisposition::Unknown,
    }
}

fn collect_instruction_asset_transfers(
    instructions: &[InstructionBox],
    context_index: usize,
    fee_asset_definition_id: &AssetDefinitionId,
    collection: &mut TransferCollection,
) -> Result<(), ValidationFeeAdmissionError> {
    for (instruction_index, instruction) in instructions.iter().enumerate() {
        match ValidationFeeMultisigMarkerV1::parse_instruction(instruction) {
            Ok(Some(marker)) => {
                collection
                    .multisig_fee_markers
                    .push(MultisigFeeMarkerSummary {
                        context_index,
                        marker_instruction_index: instruction_index,
                        marker,
                    });
                continue;
            }
            Ok(None) => {}
            Err(_) => {
                return Err(ValidationFeeAdmissionError::MalformedMultisigFeeMarker {
                    context_index,
                    instruction_index,
                });
            }
        }

        match native_instruction_ds_effect_disposition(instruction, fee_asset_definition_id) {
            NativeInstructionDsEffectDisposition::ExplicitAssetTransfer => {
                if let Some(batch) = instruction.as_any().downcast_ref::<TransferAssetBatch>() {
                    for (entry_index, entry) in batch.entries().iter().enumerate() {
                        collection.transfers.push(AssetTransferSummary {
                            context_index,
                            instruction_index,
                            entry_index: Some(entry_index),
                            asset_definition_id: entry.asset_definition().clone(),
                            source_account_id: entry.from().clone(),
                            destination_account_id: entry.to().clone(),
                            amount: entry.amount().clone(),
                        });
                    }
                    continue;
                }

                let transfer = instruction
                    .as_any()
                    .downcast_ref::<Transfer<Asset, Quantity, Account>>()
                    .or_else(|| {
                        instruction
                            .as_any()
                            .downcast_ref::<TransferBox>()
                            .and_then(|transfer| match transfer {
                                TransferBox::Asset(transfer) => Some(transfer),
                                TransferBox::Domain(_)
                                | TransferBox::AssetDefinition(_)
                                | TransferBox::Nft(_) => None,
                            })
                    })
                    .expect("explicit asset-transfer disposition must contain a quantity transfer");
                collection.transfers.push(AssetTransferSummary {
                    context_index,
                    instruction_index,
                    entry_index: None,
                    asset_definition_id: transfer.source.definition.clone(),
                    source_account_id: transfer.source.account.clone(),
                    destination_account_id: transfer.destination.clone(),
                    amount: transfer.object.clone(),
                });
            }
            NativeInstructionDsEffectDisposition::RecursiveMultisigProposal => {
                let Ok(MultisigInstructionBox::Propose(propose)) =
                    MultisigInstructionBox::try_from(instruction)
                else {
                    unreachable!("recursive multisig disposition must contain a proposal");
                };
                let nested_context_index = collection.contexts.len();
                collection.contexts.push(TransferExecutionContext {
                    execution_account_id: propose.account,
                    requires_multisig_fee_marker: true,
                });
                collect_instruction_asset_transfers(
                    &propose.instructions,
                    nested_context_index,
                    fee_asset_definition_id,
                    collection,
                )?;
            }
            NativeInstructionDsEffectDisposition::AuditedKagemushaOfflineConversion => {
                let (instruction_wire_id, valid_public_binding) = if let Some(top_up) = instruction
                    .as_any()
                    .downcast_ref::<iroha_data_model::isi::offline::TopUpKagemushaRecursiveV4>()
                {
                    (
                        core::any::type_name::<
                            iroha_data_model::isi::offline::TopUpKagemushaRecursiveV4,
                        >(),
                        top_up.request.validate_public_binding().is_ok(),
                    )
                } else if let Some(redeem) =
                    instruction
                        .as_any()
                        .downcast_ref::<iroha_data_model::isi::offline::RedeemKagemushaRecursiveV4>(
                        )
                {
                    (
                        core::any::type_name::<
                            iroha_data_model::isi::offline::RedeemKagemushaRecursiveV4,
                        >(),
                        redeem.request.validate_public_binding().is_ok(),
                    )
                } else {
                    unreachable!(
                        "audited Kagemusha conversion disposition must contain a V4 top-up or redemption"
                    );
                };
                if !valid_public_binding {
                    return Err(
                        ValidationFeeAdmissionError::InvalidKagemushaOfflineConversion {
                            context_index,
                            instruction_index,
                            instruction_wire_id,
                        },
                    );
                }
            }
            NativeInstructionDsEffectDisposition::GuardedDeferredEffect
            | NativeInstructionDsEffectDisposition::AuditedNoDsEffect => {}
            NativeInstructionDsEffectDisposition::RejectKnownDsCapable(instruction_wire_id) => {
                return Err(
                    ValidationFeeAdmissionError::UnsupportedNativeFeeAssetMovement {
                        context_index,
                        instruction_index,
                        instruction_wire_id,
                    },
                );
            }
            NativeInstructionDsEffectDisposition::UnclassifiedDispatchable(
                registered_type_name,
            ) => {
                return Err(ValidationFeeAdmissionError::UnclassifiedNativeInstruction {
                    context_index,
                    instruction_index,
                    registered_type_name: Some(registered_type_name),
                });
            }
            NativeInstructionDsEffectDisposition::Unknown => {
                return Err(ValidationFeeAdmissionError::UnclassifiedNativeInstruction {
                    context_index,
                    instruction_index,
                    registered_type_name: None,
                });
            }
        }
    }
    Ok(())
}

fn reject_potential_implicit_account_admission_fee_with<F>(
    collection: &TransferCollection,
    mut account_exists: F,
) -> Result<(), ValidationFeeAdmissionError>
where
    F: FnMut(&AccountId) -> bool,
{
    let Some(transfer) = collection
        .transfers
        .iter()
        .find(|transfer| !account_exists(&transfer.destination_account_id))
    else {
        return Ok(());
    };

    Err(
        ValidationFeeAdmissionError::PotentialImplicitAccountAdmissionFee {
            context_index: transfer.context_index,
            instruction_index: transfer.instruction_index,
            entry_index: transfer.entry_index,
            destination_account_id: transfer.destination_account_id.to_string(),
        },
    )
}

fn collect_fee_asset_transfers(
    transfers: &[AssetTransferSummary],
    policy: &ValidationFeePolicyV1,
    fee_asset_definition_id: &AssetDefinitionId,
) -> Result<Vec<FeeAssetTransferSummary>, ValidationFeeAdmissionError> {
    transfers
        .iter()
        .filter(|transfer| &transfer.asset_definition_id == fee_asset_definition_id)
        .map(|transfer| {
            let amount_minor_units = quantity_to_minor_units(
                &transfer.amount,
                policy.ds_scale,
                transfer.instruction_index,
            )?;
            Ok(FeeAssetTransferSummary {
                context_index: transfer.context_index,
                instruction_index: transfer.instruction_index,
                entry_index: transfer.entry_index,
                source_account_id: transfer.source_account_id.clone(),
                destination_account_id: transfer.destination_account_id.clone(),
                amount_minor_units,
            })
        })
        .collect()
}

fn quantity_to_minor_units(
    amount: &Quantity,
    policy_scale: u8,
    instruction_index: usize,
) -> Result<u64, ValidationFeeAdmissionError> {
    let mantissa = amount
        .as_numeric()
        .try_mantissa_u128()
        .ok_or(ValidationFeeAdmissionError::AmountTooLarge { instruction_index })?;
    let amount_scale = amount.scale();
    let policy_scale = u32::from(policy_scale);
    if amount_scale > policy_scale {
        return Err(ValidationFeeAdmissionError::NonMinorUnitAmount {
            instruction_index,
            scale: amount_scale,
            policy_scale: policy_scale as u8,
        });
    }
    let scaled = mantissa
        .checked_mul(pow10(policy_scale - amount_scale)?)
        .ok_or(ValidationFeeAdmissionError::AmountTooLarge { instruction_index })?;
    u64::try_from(scaled)
        .map_err(|_| ValidationFeeAdmissionError::AmountTooLarge { instruction_index })
}

fn pow10(exponent: u32) -> Result<u128, ValidationFeeAdmissionError> {
    let mut value = 1u128;
    for _ in 0..exponent {
        value = value
            .checked_mul(10)
            .ok_or(ValidationFeeAdmissionError::RequiredFeeOverflow)?;
    }
    Ok(value)
}

fn decode_hash_hex(value: &str) -> Option<[u8; 32]> {
    let bytes = hex::decode(value).ok()?;
    bytes.try_into().ok()
}

fn format_entry_index(entry_index: Option<usize>) -> String {
    entry_index.map_or_else(String::new, |entry_index| format!("/{entry_index}"))
}

#[cfg(test)]
mod tests;
