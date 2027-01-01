//! Signed committee, monetary staking, SCCP debit and selected SoraFS authority across
//! opaque execution boundaries.
//!
//! Validator committee preparation commands, monetary staking plans and SCCP debits
//! (outbound, reconciliation and registration fees)
//! must be signed instructions. An opaque deferred
//! executable (a trigger body, an IVM or contract output, an IVM-proved overlay, or a multisig
//! approval that such an executable derives) may not derive them. A multisig proposal is not
//! opaque when signed transactions approve it: its instructions execute inside the signed
//! approval, so a quorum-approved `RecordSccpMessage` records from the multisig account. This
//! authority check is independent of native fee accounting and runs before any deferred group
//! executes.
//!
//! The selected nondelegable SoraFS service also requires its three protected operating
//! effects to originate in signed instructions. A trigger's stored authority, or an opaque
//! output produced under that identity, must not act as a transferable proxy for its holder.
//! This additional boundary does not grant authority or replace either completion check.

use crate::{
    execution_attempt::ExecutionAttemptError as Attempt,
    smartcontracts::isi::multisig::live_proposal_instructions_for_approval,
    state::StateTransaction,
};
use core::fmt;
use iroha_data_model::{
    ValidationFail,
    account::AccountId,
    isi::{
        InstructionBox, RegisterBox, SetParameter,
        runtime_deferred::{ProposeCurrentBindingMultisigV1, RegisterCurrentBindingTriggerV1},
        sccp::{FundSccpReconciliationV1, RecordSccpMessage, RegisterSccpTokenV1},
    },
    parameter::Parameter,
    transaction::{Executable, ExecutableBatchItem},
};
use iroha_executor_data_model::isi::multisig::{MultisigApprove, MultisigInstructionBox};

/// Maximum nested proposal/trigger depth traversed for one deferred group.
const MAX_OPAQUE_DEFERRED_PROPOSAL_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
enum OpaqueDeferredAuthorityError {
    CommitteeOperation {
        instruction_index: usize,
    },
    StakingOperation {
        instruction_index: usize,
        instruction_wire_id: &'static str,
    },
    SccpTokenRegistration {
        instruction_index: usize,
    },
    SccpFunding {
        instruction_index: usize,
    },
    SccpOutboundRecord {
        instruction_index: usize,
    },
    SorafsOperatingAuthority {
        instruction_index: usize,
        instruction_wire_id: &'static str,
    },
    UnsupportedSorafsServices(String),
    UnresolvedMultisigApproval {
        account_id: String,
        proposal_id: String,
        instructions_hash_hex: String,
    },
    ProposalDepthExceeded,
    ProposalReadFailed(String),
}

impl fmt::Display for OpaqueDeferredAuthorityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CommitteeOperation { instruction_index } => write!(
                f,
                "opaque deferred executable derived a validator committee operation at instruction {instruction_index}; the complete preparation command must be a signed instruction"
            ),
            Self::StakingOperation {
                instruction_index,
                instruction_wire_id,
            } => write!(
                f,
                "opaque deferred executable derived monetary staking operation `{instruction_wire_id}` at instruction {instruction_index}; the exact monetary plan must be a signed instruction"
            ),
            Self::SccpTokenRegistration { instruction_index } => write!(
                f,
                "SCCP token registration at instruction {instruction_index} requires a signed instruction to charge the registration fee"
            ),
            Self::SccpFunding { instruction_index } => write!(
                f,
                "opaque deferred executable derived FundSccpReconciliationV1 at instruction {instruction_index}. Funding requires a signed transaction or a multisig proposal approved by signed transactions"
            ),
            Self::SccpOutboundRecord { instruction_index } => write!(
                f,
                "opaque deferred executable derived `RecordSccpMessage` at instruction {instruction_index}; an outbound SCCP record must be a signed transaction instruction or an instruction of a multisig proposal approved by signed transactions"
            ),
            Self::SorafsOperatingAuthority {
                instruction_index,
                instruction_wire_id,
            } => write!(
                f,
                "opaque deferred executable derived `{instruction_wire_id}` at instruction {instruction_index}; nondelegable SoraFS operating authority requires a signed transaction instruction or an instruction of a multisig proposal approved by signed transactions"
            ),
            Self::UnsupportedSorafsServices(reason) => {
                write!(f, "unsupported SoraFS authority services: {reason}")
            }
            Self::UnresolvedMultisigApproval {
                account_id,
                proposal_id,
                instructions_hash_hex,
            } => write!(
                f,
                "opaque deferred executable contains a multisig approval that cannot be resolved before execution for account {account_id}, occurrence {proposal_id} and instructions hash {instructions_hash_hex}"
            ),
            Self::ProposalDepthExceeded => write!(
                f,
                "opaque deferred proposal graph exceeds the maximum traversal depth"
            ),
            Self::ProposalReadFailed(reason) => {
                write!(f, "live multisig proposal read failed: {reason}")
            }
        }
    }
}

/// Validate the actual effects produced by an opaque host.
///
/// Borrow the original ordered effects so every consumption boundary applies the
/// same recursive signed-plan rule before executing its first instruction.
/// Deferred multisig approvals are resolved against this execution overlay, so a live
/// proposal cannot smuggle a command that its signers never reviewed as an instruction.
///
/// # Errors
/// Rejects nested committee, monetary staking or signed-only SCCP debits and, under
/// the selected nondelegable SoraFS service, protected SoraFS operating instructions. Also
/// rejects unsupported service selections, unresolved live multisig approvals, and proposal
/// graphs exceeding the traversal bound.
pub fn reject_opaque_instruction_authority<'a>(
    instructions: impl IntoIterator<Item = &'a InstructionBox>,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<(), Attempt<ValidationFail>> {
    if cfg!(all(test, sumeragi_core_mutation = "HC66")) {
        return Ok(());
    }
    let mut visited = std::collections::BTreeSet::new();
    reject_opaque_committee_operations_with(
        instructions,
        &mut visited,
        0,
        &mut |approve| live_proposal_instructions_for_approval(state_transaction, approve),
        state_transaction.world.runtime_selection.get(),
    )
    .map_err(|error| {
        error.map_rejection(|error| {
            ValidationFail::NotPermitted(format!(
                "deferred execution authority rejected transaction: {error}"
            ))
        })
    })
}

/// Monetary staking instructions whose exact plan must be signed.
fn monetary_staking_wire_id(instruction: &InstructionBox) -> Option<&'static str> {
    use iroha_data_model::isi::staking::{
        BondPublicLaneStake, ClaimPublicLaneRewards, FinalizePublicLaneUnbond,
        RegisterPublicLaneCandidate, RegisterPublicLaneValidator, SlashPublicLaneValidator,
    };
    macro_rules! classify {
        ($($ty:ty),+ $(,)?) => {$(
            if instruction.as_any().downcast_ref::<$ty>().is_some() {
                return iroha_data_model::isi::wire_id_of::<$ty>();
            }
        )+};
    }
    classify!(
        RegisterPublicLaneCandidate,
        RegisterPublicLaneValidator,
        BondPublicLaneStake,
        FinalizePublicLaneUnbond,
        SlashPublicLaneValidator,
        ClaimPublicLaneRewards,
    );
    None
}

/// Exact native effects protected by the selected nondelegable SoraFS service.
fn sorafs_operating_wire_id(instruction: &InstructionBox) -> Option<&'static str> {
    use iroha_data_model::isi::sorafs::{
        CompleteReplicationOrder, SetSorafsReservePolicy, UpsertProviderCredit,
    };
    // Classify the native type, not a caller-provided wire label. Keep these identifiers in
    // parity with the native registry; a missing registry entry must never turn a protected
    // native instruction into an unclassified effect.
    macro_rules! classify {
        ($($ty:ty => $wire_id:literal),+ $(,)?) => {$(
            if instruction.as_any().downcast_ref::<$ty>().is_some() {
                return Some($wire_id);
            }
        )+};
    }
    classify!(
        CompleteReplicationOrder => "iroha.instruction.v1::sorafs::CompleteReplicationOrder",
        SetSorafsReservePolicy => "iroha.instruction.v1::sorafs::SetSorafsReservePolicy",
        UpsertProviderCredit => "iroha.instruction.v1::sorafs::UpsertProviderCredit",
    );
    None
}

fn reject_opaque_committee_operation(
    instruction: &InstructionBox,
    instruction_index: usize,
) -> Result<(), OpaqueDeferredAuthorityError> {
    if instruction
        .as_any()
        .downcast_ref::<SetParameter>()
        .is_some_and(|set| {
            matches!(set.inner(), Parameter::Custom(custom)
                if custom.id() == &iroha_data_model::nexus::ValidatorCommitteeOperationV1::parameter_id())
        })
    {
        // Match the reserved identifier before decoding: malformed commands may
        // not evade the signed-envelope requirement by failing deserialization.
        return Err(OpaqueDeferredAuthorityError::CommitteeOperation { instruction_index });
    }
    if let Some(instruction_wire_id) = monetary_staking_wire_id(instruction) {
        return Err(OpaqueDeferredAuthorityError::StakingOperation {
            instruction_index,
            instruction_wire_id,
        });
    }
    if instruction.as_any().is::<RegisterSccpTokenV1>() {
        return Err(OpaqueDeferredAuthorityError::SccpTokenRegistration { instruction_index });
    }
    if instruction.as_any().is::<FundSccpReconciliationV1>() {
        return Err(OpaqueDeferredAuthorityError::SccpFunding { instruction_index });
    }
    if instruction.as_any().is::<RecordSccpMessage>() {
        return Err(OpaqueDeferredAuthorityError::SccpOutboundRecord { instruction_index });
    }
    Ok(())
}

/// All SCCP operations that can debit a signer require signed instructions.
fn is_sccp_signed_debit(instruction: &InstructionBox) -> bool {
    let any = instruction.as_any();
    any.is::<RecordSccpMessage>()
        || any.is::<FundSccpReconciliationV1>()
        || any.is::<RegisterSccpTokenV1>()
}

/// Explicit consent to current runtime bindings leaves the trigger's authority unchanged.
fn registered_trigger_executable(instruction: &InstructionBox) -> Option<&Executable> {
    let any = instruction.as_any();
    let trigger = match any.downcast_ref::<RegisterBox>() {
        Some(RegisterBox::Trigger(register)) => &register.object,
        _ => {
            &any.downcast_ref::<RegisterCurrentBindingTriggerV1>()?
                .trigger
        }
    };
    Some(trigger.action().executable())
}

/// Return whether registering `executable` as a trigger action would derive a signed-only SCCP debit.
///
/// This is the static, state-free part of the signed-only rule (`specs/sccp.md` §4.4): it finds
/// both debits directly in the action's instructions, IVM-proved overlay or batch, in a trigger
/// those instructions register, and in a multisig proposal they create. Trigger registration and
/// the IVM `CREATE_TRIGGER` syscall refuse such an action before it is stored or queued. A live
/// multisig approval needs ledger state to resolve; the execution-time check
/// ([`reject_opaque_instruction_authority`]) covers it. Graphs deeper than the traversal bound
/// return `false` here and are refused by that check.
///
/// # Errors
/// A local refusal (the allocator or a node-local decode scope) while parsing a multisig
/// instruction defers: it is no verdict on the bytes, so the caller records the deferral and
/// stores or queues nothing, instead of treating the proposal as no multisig instruction.
pub fn trigger_executable_derives_sccp_outbound_record(
    executable: &Executable,
    selection: &iroha_data_model::runtime::definition::RootSelectionV1,
) -> Result<bool, crate::execution_attempt::ExecutionDeferred> {
    executable_derives_sccp_outbound_record(executable, 0, selection)
}

fn executable_derives_sccp_outbound_record(
    executable: &Executable,
    depth: usize,
    selection: &iroha_data_model::runtime::definition::RootSelectionV1,
) -> Result<bool, crate::execution_attempt::ExecutionDeferred> {
    match executable {
        Executable::Instructions(instructions) => {
            instructions_derive_sccp_outbound_record(instructions.iter(), depth, selection)
        }
        Executable::IvmProved(proved) => {
            instructions_derive_sccp_outbound_record(proved.overlay.iter(), depth, selection)
        }
        Executable::Batch(items) => instructions_derive_sccp_outbound_record(
            items.iter().filter_map(|item| match item {
                ExecutableBatchItem::Instruction(instruction) => Some(instruction),
                ExecutableBatchItem::ContractCall(_) => None,
            }),
            depth,
            selection,
        ),
        // Contract and raw IVM outputs are checked when the host's effects are consumed.
        Executable::ContractCall(_) | Executable::Ivm(_) => Ok(false),
    }
}

fn instructions_derive_sccp_outbound_record<'a>(
    instructions: impl IntoIterator<Item = &'a InstructionBox>,
    depth: usize,
    selection: &iroha_data_model::runtime::definition::RootSelectionV1,
) -> Result<bool, crate::execution_attempt::ExecutionDeferred> {
    if depth > MAX_OPAQUE_DEFERRED_PROPOSAL_DEPTH {
        return Ok(false);
    }
    for instruction in instructions {
        if is_sccp_signed_debit(instruction) {
            return Ok(true);
        }
        if let Some(proposal) = instruction
            .as_any()
            .downcast_ref::<ProposeCurrentBindingMultisigV1>()
        {
            if instructions_derive_sccp_outbound_record(
                proposal.instructions.iter(),
                depth + 1,
                selection,
            )? {
                return Ok(true);
            }
            continue;
        }
        // One observer covers the parse and its classification (B15b). A local refusal used to
        // count as "not a multisig instruction", so the scan missed the proposal's record and
        // the trigger was stored on the node that was short of memory.
        match crate::tx::multisig_instruction_attempt(instruction, selection) {
            Ok(MultisigInstructionBox::Propose(proposal)) => {
                if instructions_derive_sccp_outbound_record(
                    proposal.instructions.iter(),
                    depth + 1,
                    selection,
                )? {
                    return Ok(true);
                }
            }
            Ok(_) | Err(Attempt::Rejected(_)) => {}
            Err(Attempt::Deferred(reason)) => return Err(reason),
        }
        if let Some(executable) = registered_trigger_executable(instruction)
            && executable_derives_sccp_outbound_record(executable, depth + 1, selection)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn reject_opaque_committee_operations_with<'a, F>(
    instructions: impl IntoIterator<Item = &'a InstructionBox>,
    visited: &mut std::collections::BTreeSet<String>,
    depth: usize,
    resolve: &mut F,
    selection: &iroha_data_model::runtime::definition::RootSelectionV1,
) -> Result<(), Attempt<OpaqueDeferredAuthorityError>>
where
    F: FnMut(
        &MultisigApprove,
    ) -> Result<Option<(AccountId, Vec<InstructionBox>)>, Attempt<ValidationFail>>,
{
    if depth > MAX_OPAQUE_DEFERRED_PROPOSAL_DEPTH {
        return Err(OpaqueDeferredAuthorityError::ProposalDepthExceeded.into());
    }
    let sorafs_authority_selected =
        crate::runtime::sorafs_authority_enabled(selection).map_err(|error| {
            OpaqueDeferredAuthorityError::UnsupportedSorafsServices(error.to_string())
        })?;
    for (index, instruction) in instructions.into_iter().enumerate() {
        reject_opaque_committee_operation(instruction, index)?;
        if sorafs_authority_selected
            && let Some(instruction_wire_id) = sorafs_operating_wire_id(instruction)
        {
            return Err(OpaqueDeferredAuthorityError::SorafsOperatingAuthority {
                instruction_index: index,
                instruction_wire_id,
            }
            .into());
        }
        // Current-binding proposals are typed instructions, separate from the opaque
        // multisig codec. Creating either kind records the proposer's first approval.
        if let Some(proposal) = instruction
            .as_any()
            .downcast_ref::<ProposeCurrentBindingMultisigV1>()
        {
            reject_opaque_committee_operations_with(
                proposal.instructions.iter(),
                visited,
                depth + 1,
                resolve,
                selection,
            )?;
            continue;
        }
        // One observer covers the parse and its classification (B15): a local refusal inside a
        // nested tolerant envelope defers instead of skipping the proposal's instructions.
        let multisig = match crate::tx::multisig_instruction_attempt(instruction, selection) {
            Ok(multisig) => Some(multisig),
            Err(Attempt::Deferred(reason)) => return Err(Attempt::Deferred(reason)),
            Err(Attempt::Rejected(_)) => None,
        };
        if let Some(multisig) = multisig {
            match multisig {
                MultisigInstructionBox::Propose(proposal) => {
                    reject_opaque_committee_operations_with(
                        proposal.instructions.iter(),
                        visited,
                        depth + 1,
                        resolve,
                        selection,
                    )?;
                }
                MultisigInstructionBox::Approve(approval) => {
                    let Some((authority, instructions)) = resolve(&approval).map_err(|error| {
                        error.map_rejection(|error| {
                            OpaqueDeferredAuthorityError::ProposalReadFailed(error.to_string())
                        })
                    })?
                    else {
                        return Err(OpaqueDeferredAuthorityError::UnresolvedMultisigApproval {
                            account_id: approval.account.to_string(),
                            proposal_id: approval.proposal_id.to_string(),
                            instructions_hash_hex: hex::encode(approval.instructions_hash.as_ref()),
                        }
                        .into());
                    };
                    let identity = format!("{}:{}", authority, approval.proposal_id);
                    if visited.insert(identity) {
                        reject_opaque_committee_operations_with(
                            instructions.iter(),
                            visited,
                            depth + 1,
                            resolve,
                            selection,
                        )?;
                    }
                }
                MultisigInstructionBox::Register(_)
                | MultisigInstructionBox::Cancel(_)
                | MultisigInstructionBox::InvalidateOutstanding(_) => {}
            }
        }
        let Some(executable) = registered_trigger_executable(instruction) else {
            continue;
        };
        match executable {
            Executable::Instructions(nested) => {
                reject_opaque_committee_operations_with(
                    nested.iter(),
                    visited,
                    depth + 1,
                    resolve,
                    selection,
                )?;
            }
            Executable::IvmProved(proved) => {
                reject_opaque_committee_operations_with(
                    proved.overlay.iter(),
                    visited,
                    depth + 1,
                    resolve,
                    selection,
                )?;
            }
            Executable::Batch(items) => {
                for item in items {
                    if let ExecutableBatchItem::Instruction(instruction) = item {
                        reject_opaque_committee_operations_with(
                            std::slice::from_ref(instruction),
                            visited,
                            depth + 1,
                            resolve,
                            selection,
                        )?;
                    }
                }
            }
            Executable::ContractCall(_) | Executable::Ivm(_) => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::isi::staking::{
        BondPublicLaneStake, ClaimPublicLaneRewards, FinalizePublicLaneUnbond,
        RegisterPublicLaneCandidate, RegisterPublicLaneValidator, SlashPublicLaneValidator,
    };

    #[test]
    fn staking_wire_ids_match_the_canonical_registry() {
        let registry = iroha_data_model::instruction_registry::default();
        macro_rules! check {
            ($($ty:ty => $wire_id:literal),+ $(,)?) => {$(
                assert_eq!(registry.wire_id(core::any::type_name::<$ty>()), Some($wire_id));
            )+};
        }
        check!(
            RegisterPublicLaneCandidate => "iroha.staking.register_public_lane_candidate",
            RegisterPublicLaneValidator => "iroha.instruction.v1::staking::RegisterPublicLaneValidator",
            BondPublicLaneStake => "iroha.instruction.v1::staking::BondPublicLaneStake",
            FinalizePublicLaneUnbond => "iroha.instruction.v1::staking::FinalizePublicLaneUnbond",
            SlashPublicLaneValidator => "iroha.instruction.v1::staking::SlashPublicLaneValidator",
            ClaimPublicLaneRewards => "iroha.instruction.v1::staking::ClaimPublicLaneRewards",
        );
    }

    fn sccp_record() -> InstructionBox {
        crate::smartcontracts::isi::sccp::test_support::SampleInstructions::record().into()
    }

    fn log(message: &str) -> InstructionBox {
        iroha_data_model::isi::Log::new(iroha_data_model::Level::INFO, message.to_owned()).into()
    }

    fn by_call_trigger(
        name: &str,
        executable: impl Into<Executable>,
    ) -> iroha_data_model::trigger::Trigger {
        use iroha_data_model::{
            events::execute_trigger::ExecuteTriggerEventFilter,
            trigger::{
                Trigger, TriggerId,
                action::{Action, Repeats},
            },
        };
        let authority = iroha_test_samples::ALICE_ID.clone();
        let id: TriggerId = name.parse().expect("trigger id");
        let action = Action::new(
            executable,
            Repeats::Exactly(1),
            authority.clone(),
            ExecuteTriggerEventFilter::new()
                .for_trigger(id.clone())
                .under_authority(authority),
        )
        .expect("by-call trigger action");
        Trigger::new(id, action)
    }

    fn register_by_call_trigger(name: &str, executable: impl Into<Executable>) -> InstructionBox {
        iroha_data_model::isi::Register::trigger(by_call_trigger(name, executable)).into()
    }

    fn propose(instructions: Vec<InstructionBox>) -> InstructionBox {
        iroha_executor_data_model::isi::multisig::MultisigPropose::new(
            iroha_test_samples::ALICE_ID.clone(),
            iroha_executor_data_model::isi::multisig::MultisigProposalNonce::new(
                *iroha_crypto::HashOf::new(&instructions).as_ref(),
            )
            .unwrap(),
            instructions,
            None,
        )
        .into()
    }

    fn check(
        instructions: &[InstructionBox],
        proposal: Option<&[InstructionBox]>,
    ) -> Result<(), Attempt<OpaqueDeferredAuthorityError>> {
        check_selection(
            instructions,
            proposal,
            &crate::runtime::release_catalog().unwrap().baseline,
        )
    }

    fn check_selection(
        instructions: &[InstructionBox],
        proposal: Option<&[InstructionBox]>,
        selection: &iroha_data_model::runtime::definition::RootSelectionV1,
    ) -> Result<(), Attempt<OpaqueDeferredAuthorityError>> {
        reject_opaque_committee_operations_with(
            instructions,
            &mut std::collections::BTreeSet::new(),
            0,
            &mut |_| Ok(proposal.map(|body| (iroha_test_samples::ALICE_ID.clone(), body.to_vec()))),
            selection,
        )
    }

    mod sorafs_authority {
        use super::*;
        use crate::state::{World, WorldReadOnly};
        use iroha_data_model::{
            asset::AssetDefinitionId,
            isi::sorafs::{CompleteReplicationOrder, SetSorafsReservePolicy, UpsertProviderCredit},
            runtime::definition::{DefinitionId, RootSelectionV1},
            sorafs::{
                capacity::ProviderId,
                pin_registry::{
                    ProviderIngestCompletionAuthorityV1, ProviderIngestCompletionSignerPolicyV1,
                    ProviderIngestFinalizedAnchorV1, ReplicationOrderId,
                },
                pricing::ProviderCreditRecord,
                reserve::{
                    RESERVE_AUTHORITY_POLICY_VERSION_V1, ReserveAuthorityPolicyV1, ReservePolicyV1,
                },
            },
            transaction::{IvmBytecode, IvmProved},
        };
        use iroha_model_base::{domain::DomainId, metadata::Metadata};
        use iroha_primitives::numeric::Quantity;
        use iroha_test_samples::{ALICE_ID, BOB_ID};
        use sorafs_manifest::deal::XorQuantity;

        fn selected() -> RootSelectionV1 {
            let world = World::new();
            crate::runtime::activate_additions_for_testing(
                &world,
                "iroha.sorafs.authority_governance.v1",
            )
            .unwrap();
            let selection = world.view().runtime_selection().clone();
            assert!(crate::runtime::sorafs_authority_enabled(&selection).unwrap());
            selection
        }

        fn operating_effects() -> Vec<InstructionBox> {
            let provider = ProviderId::new([2; 32]);
            let completion = CompleteReplicationOrder::new(
                ReplicationOrderId::new([1; 32]),
                provider,
                1,
                ProviderIngestCompletionAuthorityV1::new(
                    ALICE_ID.clone(),
                    ALICE_ID.clone(),
                    ProviderIngestCompletionSignerPolicyV1 {
                        policy_id: [3; 32],
                        revision: 1,
                        predecessor_digest: None,
                        policy_digest: [4; 32],
                    },
                ),
                1,
                ProviderIngestFinalizedAnchorV1 {
                    height: 1,
                    block_hash: [5; 32],
                },
            );
            let policy = ReserveAuthorityPolicyV1 {
                version: RESERVE_AUTHORITY_POLICY_VERSION_V1,
                revision: 1,
                predecessor_policy_digest: None,
                economics: ReservePolicyV1::default(),
                asset_definition: AssetDefinitionId::derive_from_components(
                    DomainId::try_new("sora", "universal").unwrap(),
                    "xor".parse().unwrap(),
                ),
                custody_account: ALICE_ID.clone(),
                treasury_account: BOB_ID.clone(),
                operations_authority: ALICE_ID.clone(),
                decision_authority: ALICE_ID.clone(),
                grace_period_days: 7,
                default_after_days: 30,
                max_provider_debt: XorQuantity::try_from_micro(1_000_000_000).unwrap(),
                max_pending_movements_per_provider: 4,
                max_open_appeals_per_provider: 2,
            };
            policy.validate().unwrap();
            let credit = UpsertProviderCredit::new(
                None,
                ProviderCreditRecord::new(
                    provider,
                    Quantity::zero(),
                    Quantity::zero(),
                    Quantity::zero(),
                    Quantity::zero(),
                    1,
                    1,
                    Metadata::default(),
                ),
            );
            vec![
                completion.into(),
                SetSorafsReservePolicy::new(policy).into(),
                credit.into(),
            ]
        }

        fn approve(body: &[InstructionBox]) -> InstructionBox {
            use iroha_executor_data_model::isi::multisig::{
                MultisigProposalId, MultisigProposalNonce,
            };
            MultisigApprove::new(
                ALICE_ID.clone(),
                MultisigProposalId::derive(
                    &iroha_data_model::NetworkId::from_genesis_hash(
                        iroha_crypto::HashOf::from_untyped_unchecked(
                            iroha_crypto::Hash::prehashed([0x41; 32]),
                        ),
                    ),
                    &ALICE_ID.clone(),
                    &MultisigProposalNonce::new([0x51; 32]).unwrap(),
                ),
                iroha_crypto::HashOf::new(&body.to_vec()),
            )
            .into()
        }

        fn assert_refused(
            instructions: &[InstructionBox],
            proposal: Option<&[InstructionBox]>,
            selection: &RootSelectionV1,
            instruction_index: usize,
            instruction_wire_id: &'static str,
        ) {
            let error = OpaqueDeferredAuthorityError::SorafsOperatingAuthority {
                instruction_index,
                instruction_wire_id,
            };
            assert_eq!(
                check_selection(instructions, proposal, selection)
                    .map_err(crate::execution_attempt::expect_completed_rejection),
                Err(error.clone())
            );
            assert!(
                error
                    .to_string()
                    .contains("nondelegable SoraFS operating authority")
            );
        }

        #[test]
        fn protected_native_types_match_canonical_wire_ids() {
            let registry = iroha_data_model::instruction_registry::default();
            let native_types = [
                core::any::type_name::<CompleteReplicationOrder>(),
                core::any::type_name::<SetSorafsReservePolicy>(),
                core::any::type_name::<UpsertProviderCredit>(),
            ];
            for (effect, native_type) in operating_effects().iter().zip(native_types) {
                let wire_id = sorafs_operating_wire_id(effect).expect("protected native effect");
                assert_eq!(registry.wire_id(native_type), Some(wire_id));
            }
            assert_eq!(sorafs_operating_wire_id(&log("ordinary")), None);
            assert_eq!(sorafs_operating_wire_id(&sccp_record()), None);
        }

        #[test]
        fn selected_operating_effects_are_refused_and_predecessor_is_unchanged() {
            let selection = selected();
            for effect in operating_effects() {
                let wire_id = sorafs_operating_wire_id(&effect).unwrap();
                let body = vec![log("first"), effect];
                assert!(check(&body, None).is_ok());
                assert_refused(&body, None, &selection, 1, wire_id);
            }
            let ordinary = vec![register_by_call_trigger(
                "ordinary",
                vec![propose(vec![log("ok")])],
            )];
            assert!(check_selection(&ordinary, None, &selection).is_ok());
            let body = vec![log("ordinary approval")];
            assert!(check_selection(&[approve(&body)], Some(&body), &selection).is_ok());
        }

        #[test]
        fn selected_operating_effects_cannot_hide_in_trigger_or_multisig_graphs() {
            let selection = selected();
            for effect in operating_effects() {
                let wire_id = sorafs_operating_wire_id(&effect).unwrap();
                let body = vec![log("first"), effect];
                let cases = [
                    (vec![register_by_call_trigger("nested", body.clone())], None),
                    (vec![propose(body.clone())], None),
                    (vec![approve(&body)], Some(body.as_slice())),
                    (vec![propose(vec![approve(&body)])], Some(body.as_slice())),
                    (
                        vec![register_by_call_trigger(
                            "proposal",
                            vec![propose(body.clone())],
                        )],
                        None,
                    ),
                ];
                for (instructions, proposal) in cases {
                    assert!(check(&instructions, proposal).is_ok());
                    assert_refused(&instructions, proposal, &selection, 1, wire_id);
                }
            }
        }

        #[test]
        fn selected_trigger_batches_and_proved_overlays_are_scanned() {
            let selection = selected();
            for effect in operating_effects() {
                let wire_id = sorafs_operating_wire_id(&effect).unwrap();
                let batch = Executable::Batch(
                    vec![ExecutableBatchItem::Instruction(effect.clone())].into(),
                );
                let proved = Executable::IvmProved(IvmProved {
                    bytecode: IvmBytecode::from_compiled(Vec::new()),
                    overlay: vec![effect].into(),
                    events_commitment: iroha_crypto::Hash::new(b"events"),
                    gas_policy_commitment: iroha_crypto::Hash::new(b"gas"),
                });
                for executable in [batch, proved] {
                    let instructions = vec![register_by_call_trigger("overlay", executable)];
                    assert!(check(&instructions, None).is_ok());
                    assert_refused(&instructions, None, &selection, 0, wire_id);
                }
            }
        }

        #[test]
        fn unsupported_services_never_fall_back_to_predecessor_authority() {
            let mut selection = selected();
            selection.services_profile = DefinitionId([0xF3; 32]);
            for body in [Vec::new(), vec![log("ordinary")], operating_effects()] {
                assert!(matches!(
                    check_selection(&body, None, &selection)
                        .map_err(crate::execution_attempt::expect_completed_rejection),
                    Err(OpaqueDeferredAuthorityError::UnsupportedSorafsServices(_))
                ));
            }
        }
    }

    #[test]
    fn envelopes_kept_opaque_are_no_deferred_authority_operation() {
        // An envelope this release keeps opaque is none of this release's staking, committee or
        // SCCP operations; execution refuses it as `definition_inactive`
        // (`specs/live_runtime_upgrades.md` §5.2).
        let opaque: InstructionBox = iroha_data_model::isi::OpaqueInstructionV1::new(
            "test.unreleased.instruction.v1",
            vec![0xA5; 8],
        )
        .expect("well-formed wire id")
        .into();
        assert_eq!(monetary_staking_wire_id(&opaque), None);
        assert_eq!(monetary_staking_wire_id(&log("ordinary")), None);
        for instructions in [
            vec![log("first"), opaque.clone()],
            vec![propose(vec![opaque.clone()])],
            vec![register_by_call_trigger("opaque_body", vec![opaque])],
        ] {
            assert_eq!(
                check(&instructions, None)
                    .map_err(crate::execution_attempt::expect_completed_rejection),
                Ok(())
            );
        }
    }

    #[test]
    fn opaque_sccp_outbound_record_requires_a_signed_instruction() {
        let refused = |instruction_index| {
            Err(OpaqueDeferredAuthorityError::SccpOutboundRecord { instruction_index })
        };
        // Directly derived (a trigger body, contract output or proved overlay).
        assert_eq!(
            (check(&[log("first"), sccp_record()], None))
                .map_err(crate::execution_attempt::expect_completed_rejection),
            refused(1)
        );
        // In a trigger that the opaque group registers.
        assert_eq!(
            (check(
                &[register_by_call_trigger(
                    "nested_record",
                    vec![log("a"), sccp_record()]
                )],
                None,
            ))
            .map_err(crate::execution_attempt::expect_completed_rejection),
            refused(1)
        );
        // In a multisig proposal that the opaque group creates.
        assert_eq!(
            (check(&[propose(vec![sccp_record()])], None))
                .map_err(crate::execution_attempt::expect_completed_rejection),
            refused(0)
        );
        // In a live proposal that an opaque multisig approval would execute.
        let approval: InstructionBox = MultisigApprove::new(
            iroha_test_samples::ALICE_ID.clone().clone(),
            iroha_executor_data_model::isi::multisig::MultisigProposalId::derive(
                &iroha_data_model::NetworkId::from_genesis_hash(
                    iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed(
                        [0x41; 32],
                    )),
                ),
                &iroha_test_samples::ALICE_ID.clone(),
                &iroha_executor_data_model::isi::multisig::MultisigProposalNonce::new([0x51; 32])
                    .unwrap(),
            ),
            iroha_crypto::HashOf::new(&vec![sccp_record()]),
        )
        .into();
        assert_eq!(
            (check(core::slice::from_ref(&approval), Some(&[sccp_record()])))
                .map_err(crate::execution_attempt::expect_completed_rejection),
            refused(0)
        );
        // This static outbound-value scan accepts other SCCP instructions. Public
        // panel operations separately require their exact direct signed execution frame.
        assert!(matches!(
            check(&[approval], Some(&[log("ordinary")])),
            Ok(())
        ));
        let others: Vec<InstructionBox> =
            crate::smartcontracts::isi::sccp::test_support::SampleInstructions::all()
                .into_iter()
                .filter(|instruction| !is_sccp_signed_debit(instruction))
                .collect();
        assert_eq!(
            others.len(),
            11,
            "every current SCCP instruction except the three signed debits"
        );
        assert!(matches!(check(&others, None), Ok(())));
        assert!(
            OpaqueDeferredAuthorityError::SccpOutboundRecord {
                instruction_index: 3
            }
            .to_string()
            .contains("derived `RecordSccpMessage` at instruction 3; an outbound SCCP record must be a signed transaction instruction")
        );
    }

    // B15: the scan classifies a proposal's parse under one observer that covers it. A local
    // refusal inside the tolerant envelope the proposal carries used to count as "not a multisig
    // instruction", so the scan skipped the proposal and its outbound record.
    #[test]
    fn nested_tolerant_refusal_defers_the_proposal_scan_at_every_ceiling() {
        use crate::tx::parse_fixtures::{ceilings, tolerant_instruction, within};
        let instructions = [propose(vec![sccp_record(), tolerant_instruction()])];
        let mut deferred = 0_usize;
        let ceiling = ceilings()
            .find(
                |ceiling| match within(*ceiling, || check(&instructions, None)) {
                    Err(Attempt::Deferred(_)) => {
                        deferred += 1;
                        false
                    }
                    Err(Attempt::Rejected(OpaqueDeferredAuthorityError::SccpOutboundRecord {
                        instruction_index: 0,
                    })) => true,
                    other => {
                        panic!("a local refusal at allocation ceiling {ceiling} became {other:?}")
                    }
                },
            )
            .expect("the proposal never parsed");
        assert!(
            deferred > 0,
            "the sweep never reached the parse (first complete at {ceiling})"
        );
    }

    // B15b: the trigger registration scan parses a proposal the same way. A local refusal inside
    // the proposal's tolerant envelope used to count as "not a multisig instruction", so the scan
    // missed the proposal's outbound record and the trigger was stored.
    #[test]
    fn nested_tolerant_refusal_defers_the_trigger_registration_scan_at_every_ceiling() {
        use crate::tx::parse_fixtures::{ceilings, tolerant_instruction, within};
        let catalog = crate::runtime::release_catalog().unwrap();
        let selection = &catalog.baseline;
        let executable = Executable::Instructions(
            vec![propose(vec![sccp_record(), tolerant_instruction()])].into(),
        );
        let mut deferred = 0_usize;
        let first_complete = ceilings()
            .find(|ceiling| {
                match within(*ceiling, || {
                    trigger_executable_derives_sccp_outbound_record(&executable, selection)
                }) {
                    Err(_) => {
                        deferred += 1;
                        false
                    }
                    Ok(true) => true,
                    Ok(false) => panic!(
                        "a local refusal at allocation ceiling {ceiling} hid the proposal's outbound record"
                    ),
                }
            })
            .expect("the proposal never parsed");
        assert!(
            deferred > 0,
            "the sweep never reached the parse (first complete at {first_complete})"
        );
    }

    #[test]
    fn registration_charge_requires_a_signed_instruction() {
        use crate::smartcontracts::isi::sccp::test_support::SampleInstructions;

        let register = || InstructionBox::from(SampleInstructions::register_token());
        for instruction in [register(), propose(vec![register()])] {
            assert_eq!(
                check(&[instruction], None)
                    .map_err(crate::execution_attempt::expect_completed_rejection),
                Err(OpaqueDeferredAuthorityError::SccpTokenRegistration {
                    instruction_index: 0
                })
            );
        }
    }

    #[test]
    fn funding_requires_a_signed_instruction_even_under_nested_proposals() {
        use crate::smartcontracts::isi::sccp::test_support::SampleInstructions;
        let fund = || InstructionBox::from(SampleInstructions::fund());
        for instruction in [fund(), propose(vec![fund()])] {
            assert_eq!(
                check(core::slice::from_ref(&instruction), None)
                    .map_err(crate::execution_attempt::expect_completed_rejection),
                Err(OpaqueDeferredAuthorityError::SccpFunding {
                    instruction_index: 0
                })
            );
            assert!(
                trigger_executable_derives_sccp_outbound_record(
                    &Executable::Instructions(vec![instruction].into()),
                    &crate::runtime::release_catalog().unwrap().baseline,
                )
                .unwrap()
            );
        }
        assert!(check(&[SampleInstructions::rotation().into()], None).is_ok());
    }

    #[test]
    fn current_binding_consent_cannot_delegate_any_sccp_debit() {
        use crate::{
            runtime::catalog::additions::{DEFERRED_CONSENT, SCCP_RISK, SCCP_TOKEN_REGISTRATION},
            smartcontracts::isi::sccp::test_support::SampleInstructions,
            state::{World, WorldReadOnly},
        };
        let world = World::new();
        for addition in [DEFERRED_CONSENT, SCCP_RISK, SCCP_TOKEN_REGISTRATION] {
            crate::runtime::activate_additions_for_testing(&world, addition.module).unwrap();
        }
        let selection = world.view().runtime_selection().clone();
        let proposal = |instruction| {
            InstructionBox::from(ProposeCurrentBindingMultisigV1 {
                account: iroha_test_samples::ALICE_ID.clone(),
                proposal_nonce: [1; 32],
                instructions: vec![instruction],
                transaction_ttl_ms: None,
            })
        };
        let registration = |instruction: InstructionBox| {
            InstructionBox::from(RegisterCurrentBindingTriggerV1 {
                trigger: by_call_trigger("current_debit", vec![instruction]),
            })
        };
        for (instruction, expected) in [
            (
                sccp_record(),
                Err(OpaqueDeferredAuthorityError::SccpOutboundRecord {
                    instruction_index: 0,
                }),
            ),
            (
                SampleInstructions::fund().into(),
                Err(OpaqueDeferredAuthorityError::SccpFunding {
                    instruction_index: 0,
                }),
            ),
            (
                SampleInstructions::register_token().into(),
                Err(OpaqueDeferredAuthorityError::SccpTokenRegistration {
                    instruction_index: 0,
                }),
            ),
            (SampleInstructions::rotation().into(), Ok(())),
        ] {
            for wrapper in [
                proposal(instruction.clone()),
                registration(instruction.clone()),
                registration(proposal(instruction.clone())),
                propose(vec![proposal(instruction)]),
            ] {
                assert_eq!(
                    check_selection(core::slice::from_ref(&wrapper), None, &selection)
                        .map_err(crate::execution_attempt::expect_completed_rejection),
                    expected,
                );
                assert_eq!(
                    trigger_executable_derives_sccp_outbound_record(
                        &Executable::Instructions(vec![wrapper].into()),
                        &selection,
                    )
                    .unwrap(),
                    expected.is_err(),
                );
            }
        }
        let nested = [proposal(registration(sccp_record()))];
        assert!(
            !instructions_derive_sccp_outbound_record(
                nested.iter(),
                MAX_OPAQUE_DEFERRED_PROPOSAL_DEPTH - 1,
                &selection,
            )
            .unwrap()
        );
        assert_eq!(
            reject_opaque_committee_operations_with(
                nested.iter(),
                &mut std::collections::BTreeSet::new(),
                MAX_OPAQUE_DEFERRED_PROPOSAL_DEPTH - 1,
                &mut |_| unreachable!("no live approvals"),
                &selection,
            )
            .map_err(crate::execution_attempt::expect_completed_rejection),
            Err(OpaqueDeferredAuthorityError::ProposalDepthExceeded),
        );
    }

    #[test]
    fn trigger_registration_scan_finds_nested_sccp_outbound_records() {
        use iroha_data_model::transaction::{IvmBytecode, IvmProved};
        let derives = |executable: Executable| {
            trigger_executable_derives_sccp_outbound_record(
                &executable,
                &crate::runtime::release_catalog().unwrap().baseline,
            )
            .expect("no scope refuses the scan")
        };
        assert!(derives(Executable::Instructions(
            vec![sccp_record()].into()
        )));
        assert!(!derives(Executable::Instructions(
            vec![log("plain")].into()
        )));
        assert!(derives(Executable::Batch(
            vec![
                ExecutableBatchItem::Instruction(log("first")),
                ExecutableBatchItem::Instruction(sccp_record()),
            ]
            .into()
        )));
        assert!(derives(Executable::IvmProved(IvmProved {
            bytecode: IvmBytecode::from_compiled(Vec::new()),
            overlay: vec![sccp_record()].into(),
            events_commitment: iroha_crypto::Hash::new(b"events"),
            gas_policy_commitment: iroha_crypto::Hash::new(b"gas"),
        })));
        assert!(derives(Executable::Instructions(
            vec![register_by_call_trigger("inner", vec![sccp_record()])].into()
        )));
        assert!(derives(Executable::Instructions(
            vec![propose(vec![sccp_record()])].into()
        )));
        // An approval needs live state; the execution-time check resolves it.
        let approval: InstructionBox = MultisigApprove::new(
            iroha_test_samples::ALICE_ID.clone().clone(),
            iroha_executor_data_model::isi::multisig::MultisigProposalId::derive(
                &iroha_data_model::NetworkId::from_genesis_hash(
                    iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed(
                        [0x41; 32],
                    )),
                ),
                &iroha_test_samples::ALICE_ID.clone(),
                &iroha_executor_data_model::isi::multisig::MultisigProposalNonce::new([0x51; 32])
                    .unwrap(),
            ),
            iroha_crypto::HashOf::new(&vec![sccp_record()]),
        )
        .into();
        assert!(!derives(Executable::Instructions(vec![approval].into())));
        assert!(!derives(Executable::Ivm(IvmBytecode::from_compiled(
            Vec::new()
        ))));
        // Other SCCP instructions are outside this outbound-value scan. Panel
        // operations enforce their own direct signed execution frame.
        let others: Vec<InstructionBox> =
            crate::smartcontracts::isi::sccp::test_support::SampleInstructions::all()
                .into_iter()
                .filter(|instruction| !is_sccp_signed_debit(instruction))
                .collect();
        assert!(!derives(Executable::Instructions(others.into())));
        // Beyond the traversal bound the scan stops; execution refuses the depth instead.
        let mut nested = vec![sccp_record()];
        for depth in 0..=MAX_OPAQUE_DEFERRED_PROPOSAL_DEPTH {
            nested = vec![register_by_call_trigger(&format!("depth_{depth}"), nested)];
        }
        assert!(!derives(Executable::Instructions(nested.into())));
    }
}
