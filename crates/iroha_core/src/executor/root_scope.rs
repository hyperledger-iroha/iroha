//! Immutable execution scope at actual instruction boundaries, including VM-produced effects.

use iroha_data_model::{
    ValidationFail,
    account::AccountId,
    block::consensus::SumeragiRootScope,
    isi::{GrantBox, InstructionBox, Log, RevokeBox, SetParameter},
    permission::Permission,
};
use iroha_executor_data_model::isi::multisig::MultisigInstructionBox;
use mv::storage::StorageReadOnly as _;

use crate::{
    state::{StateReadOnly, StateStorageAdmissionError, StateTransaction},
    sumeragi::lanes::routing::read_routing_root_scope,
};

/// Read execution authority from the original genesis capability or immutable committed metadata.
/// A header-shaped bootstrap overlay has no authority on its own.
pub fn execution_root_scope(
    state: &mut StateTransaction<'_, '_>,
) -> Result<SumeragiRootScope, ValidationFail> {
    if let Some(genesis) = state.genesis_execution_scope.as_ref() {
        return genesis
            .for_transaction(state)
            .ok_or_else(|| denied("genesis instruction scope lost its original source"));
    }
    if super::is_initial_genesis_context(state) {
        return Err(denied(
            "genesis instruction execution requires its authenticated source capability",
        ));
    }
    match read_routing_root_scope(&state.world) {
        Ok(Some(scope)) => Ok(scope),
        Ok(None) => Err(denied(
            "instruction execution requires immutable root scope",
        )),
        Err(refusal) => {
            if cfg!(all(test, sumeragi_core_mutation = "HC27")) {
                return Err(ValidationFail::InternalError(
                    "local execution-root read did not complete".into(),
                ));
            }
            // The canonical root reader returns only original decoder refusals.
            // Retain its opaque scope and exact resource values in both existing
            // non-wire latches; never reconstruct a cause from its reason.
            let original = refusal
                .decode_refusal()
                .expect("canonical root reader retains its original decoder refusal")
                .clone();
            state.arm_local_storage_refusal(StateStorageAdmissionError::RootScopeDecode(original));
            Err(state.defer_execution(refusal))
        }
    }
}

/// Bind an unbound code hash to the actual source's already-captured execution dataspace.
pub fn captured_artifact_id(
    state: &mut StateTransaction<'_, '_>,
    code_hash: iroha_crypto::Hash,
) -> Result<iroha_data_model::smart_contract::ContractArtifactId, ValidationFail> {
    Ok(iroha_data_model::smart_contract::ContractArtifactId::new(
        captured_dataspace(state)?,
        code_hash,
    ))
}

/// Exact source-owned native execution dataspace, without an implicit universal default.
pub fn captured_dataspace(
    state: &mut StateTransaction<'_, '_>,
) -> Result<iroha_model_base::topology::DataSpaceId, ValidationFail> {
    let scope = execution_root_scope(state)?;
    let dataspace = state
        .current_dataspace_id
        .filter(|dataspace| state.world.current_dataspace_id == Some(*dataspace))
        .ok_or_else(|| denied("artifact lookup requires its captured execution dataspace"))?;
    if let SumeragiRootScope::Dataspace { dataspace_id, .. } = scope
        && dataspace != dataspace_id
    {
        return Err(denied(
            "artifact lookup differs from its signed root dataspace",
        ));
    }
    Ok(dataspace)
}

/// Why a private root executes no raw or proved IVM. Queue admission and execution say the same.
pub const ADDRESS_BOUND_EXECUTION_REQUIRED: &str =
    "private roots require address-bound contract execution";

/// Whether a root of `scope` refuses `executable` because it names no contract address.
pub const fn requires_address_bound_execution(
    scope: SumeragiRootScope,
    executable: &iroha_data_model::transaction::Executable,
) -> bool {
    matches!(scope, SumeragiRootScope::Dataspace { .. })
        && matches!(
            executable,
            iroha_data_model::transaction::Executable::Ivm(_)
                | iroha_data_model::transaction::Executable::IvmProved(_)
        )
}

/// Private contracts execute through exact on-chain addresses, including atomic batches.
/// Unbound raw IVM/proved overlays cannot acquire a root-local durable-state namespace.
pub fn ensure_executable_scope(
    state: &mut StateTransaction<'_, '_>,
    executable: &iroha_data_model::transaction::Executable,
) -> Result<(), ValidationFail> {
    if requires_address_bound_execution(execution_root_scope(state)?, executable) {
        return Err(denied(ADDRESS_BOUND_EXECUTION_REQUIRED));
    }
    Ok(())
}

/// Require an address-bound call to stay in the signed private root, including its native route.
pub fn ensure_contract_scope(
    state: &mut StateTransaction<'_, '_>,
    address: &iroha_data_model::smart_contract::ContractAddress,
) -> Result<(), ValidationFail> {
    let scope = execution_root_scope(state)?;
    ensure_address_scope(scope, address)?;
    if let SumeragiRootScope::Dataspace { dataspace_id, .. } = scope
        && (state.current_dataspace_id != Some(dataspace_id)
            || state.world.current_dataspace_id != Some(dataspace_id))
    {
        return Err(denied(
            "private contract invocation differs from its signed root dataspace",
        ));
    }
    Ok(())
}

/// Check a live nested lookup or retained durable-effect authorization against immutable World.
pub fn ensure_committed_contract_scope(
    world: &impl crate::state::WorldReadOnly,
    address: &iroha_data_model::smart_contract::ContractAddress,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    use crate::execution_attempt::ExecutionAttemptError;
    let scope = match read_routing_root_scope(world) {
        Ok(Some(scope)) => scope,
        Err(refusal) if !cfg!(all(test, sumeragi_core_mutation = "HC30")) => {
            return Err(ExecutionAttemptError::Deferred(refusal));
        }
        Ok(None) | Err(_) => {
            return Err(denied("contract execution requires immutable root scope").into());
        }
    };
    ensure_address_scope(scope, address).map_err(Into::into)
}

/// Require registry reads to belong to the immutable root's exact dataspace.
/// Global roots may read any explicitly addressed artifact; scope is never inferred.
pub fn ensure_committed_artifact_scope(
    world: &impl crate::state::WorldReadOnly,
    artifact: &iroha_data_model::smart_contract::ContractArtifactId,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    ensure_committed_artifact_scope_with(world, || Ok(artifact.dataspace_id))
}

/// Borrow the same root owner without allocating an artifact identifier on Global.
/// Address dataspace derivation occurs only when the existing private scope needs it.
pub fn ensure_committed_address_artifact_scope(
    world: &impl crate::state::WorldReadOnly,
    address: &iroha_data_model::smart_contract::ContractAddress,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    ensure_committed_artifact_scope_with(world, || {
        address
            .dataspace_id()
            .map_err(|_| denied("artifact access requires an exact valid contract address"))
    })
}

fn ensure_committed_artifact_scope_with(
    world: &impl crate::state::WorldReadOnly,
    artifact_dataspace: impl FnOnce() -> Result<iroha_model_base::topology::DataSpaceId, ValidationFail>,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    use crate::execution_attempt::ExecutionAttemptError;
    let scope = match read_routing_root_scope(world) {
        Ok(Some(scope)) => scope,
        Err(refusal)
            if !cfg!(all(
                test,
                any(
                    sumeragi_core_mutation = "HC28",
                    sumeragi_core_mutation = "HC30"
                )
            )) =>
        {
            return Err(ExecutionAttemptError::Deferred(refusal));
        }
        Ok(None) | Err(_) => {
            return Err(denied("artifact access requires immutable root scope").into());
        }
    };
    if let SumeragiRootScope::Dataspace { dataspace_id, .. } = scope
        && artifact_dataspace()? != dataspace_id
    {
        return Err(denied("private root cannot access a foreign artifact dataspace").into());
    }
    Ok(())
}
fn ensure_address_scope(
    scope: SumeragiRootScope,
    address: &iroha_data_model::smart_contract::ContractAddress,
) -> Result<(), ValidationFail> {
    if let SumeragiRootScope::Dataspace { dataspace_id, .. } = scope
        && address.dataspace_id().ok() != Some(dataspace_id)
    {
        return Err(denied(
            "private root cannot invoke a foreign contract dataspace",
        ));
    }
    Ok(())
}

/// Enforce the signed root's authority on each actual instruction before native or custom execution.
/// Static transaction routing is insufficient for generated instructions and deferred multisig.
pub fn ensure_instruction_scope(
    instruction: &InstructionBox,
    authority: &AccountId,
    state: &mut StateTransaction<'_, '_>,
) -> Result<(), ValidationFail> {
    let scope = execution_root_scope(state)?;
    if (state.genesis_execution_scope.is_some() || scope == SumeragiRootScope::Global)
        && direct_amx_permission(instruction).is_some()
    {
        return Err(denied(
            "AMX debit approval requires a post-genesis grant on its private root",
        ));
    }
    let SumeragiRootScope::Dataspace { dataspace_id, .. } = scope else {
        return crate::state::dataspace_retirement::ensure_instruction_outside_retired_dataspaces(
            instruction,
            state,
        );
    };
    if state.current_dataspace_id != Some(dataspace_id)
        || state.world.current_dataspace_id != Some(dataspace_id)
    {
        return Err(denied(
            "private instruction execution differs from its signed root dataspace",
        ));
    }
    ensure_private_instruction(instruction, authority, state, scope, dataspace_id, 0)
}

fn ensure_private_instruction(
    instruction: &InstructionBox,
    authority: &AccountId,
    state: &mut StateTransaction<'_, '_>,
    scope: SumeragiRootScope,
    dataspace: iroha_model_base::topology::DataSpaceId,
    depth: usize,
) -> Result<(), ValidationFail> {
    review_private_instruction(instruction, authority, state, scope, dataspace, depth, None)
}

// Only the immediate proposal body can give a by-call trigger an address during review.
// Never carry that context into a nested proposal or a VM-produced instruction.
fn review_private_instruction(
    instruction: &InstructionBox,
    authority: &AccountId,
    state: &mut StateTransaction<'_, '_>,
    scope: SumeragiRootScope,
    dataspace: iroha_model_base::topology::DataSpaceId,
    depth: usize,
    proposal_body: Option<&[InstructionBox]>,
) -> Result<(), ValidationFail> {
    if depth >= 64 {
        return Err(denied(
            "private instruction nesting exceeds the bounded scope review",
        ));
    }
    // These are the global coordinator's operations, including at genesis. The
    // private bootstrap exception below grants local initialization authority only.
    if !cfg!(all(test, sumeragi_core_mutation = "HC26"))
        && is_global_amx_coordinator_instruction(instruction)
    {
        return Err(denied(
            "AMX coordinator requires the authenticated global root",
        ));
    }
    if let Some(result) = crate::runtime::child_admin::review_scope(instruction, state) {
        return result;
    }
    let bootstrap = state.genesis_execution_scope.is_some();
    if !bootstrap
        && !cfg!(all(test, sumeragi_core_mutation = "HC341"))
        && is_exact_local_amx_approval(instruction, authority, state, scope)?
    {
        // The debit owner and root must agree even for an installed executor.
        return Ok(());
    }
    let resolve = if bootstrap {
        crate::queue::private_genesis_instruction_target
    } else {
        crate::queue::native_instruction_execution_target
    };
    let target = resolve(
        &**instruction,
        &state.nexus.dataspace_catalog,
        &state.world,
        state.block_unix_timestamp_ms(),
    )
    .map_err(|error| match error {
        crate::queue::RoutingResolveError::Deferred(reason) => state.defer_execution(reason),
        _ => denied("private instruction has no exact native dataspace target"),
    })?;
    let parameter = instruction.as_any().is::<SetParameter>();
    if target.dataspace.is_some_and(|target| target != dataspace)
        || target.global && !parameter
        || !bootstrap && parameter
    {
        return Err(denied(
            "private root cannot execute foreign or global-control instructions",
        ));
    }
    if bootstrap {
        // The opaque capability authenticates this original genesis input. Private
        // bootstrap initializes its own alias registry, never a foreign dataspace or parent registry.
        return Ok(());
    }
    if let Some((account, definition)) = transfer_control_target(instruction) {
        // A control changes a local account's policy for every balance bucket of
        // this definition. Neither an account alias nor the signer's route can
        // prove that all those buckets belong to this root. Review the immutable
        // home again at proposal, approval and execution. Native owner/delegate
        // authorization and the availability revision are still mandatory.
        let asset = crate::state::stored_asset_definition(&state.world, definition)
            .map_err(|_| denied("transfer control requires a registered asset definition"))?;
        let home = crate::read_scope::confined_home(&state.world, asset)
            .map_err(|_| denied("transfer control requires a valid asset definition home"))?;
        if home != Some(dataspace) || state.world.accounts.get(account).is_none() {
            return Err(denied(
                "transfer control requires a local account and an asset confined to this private root",
            ));
        }
        return Ok(());
    }
    // One observer covers the parse and its classification (B15): a local refusal inside a
    // nested tolerant envelope defers instead of skipping the proposal's private-root review.
    let multisig = match crate::tx::multisig_instruction_attempt(
        instruction,
        state.world.runtime_selection.get(),
    ) {
        Ok(multisig) => Some(multisig),
        Err(crate::execution_attempt::ExecutionAttemptError::Deferred(reason)) => {
            return Err(state.defer_execution(reason));
        }
        Err(crate::execution_attempt::ExecutionAttemptError::Rejected(_)) => None,
    };
    if let Some(multisig) = multisig {
        match multisig {
            MultisigInstructionBox::Propose(propose) => {
                for nested in &propose.instructions {
                    review_private_instruction(
                        nested,
                        &propose.account,
                        state,
                        scope,
                        dataspace,
                        depth + 1,
                        Some(&propose.instructions),
                    )?;
                }
            }
            MultisigInstructionBox::Approve(approve) => {
                if let Some((account, instructions)) =
                    crate::smartcontracts::isi::multisig::live_proposal_instructions_for_approval(
                        state, &approve,
                    )
                    .map_err(|error| state.attempt_error_to_validation_fail(error))?
                {
                    for nested in &instructions {
                        review_private_instruction(
                            nested,
                            &account,
                            state,
                            scope,
                            dataspace,
                            depth + 1,
                            Some(&instructions),
                        )?;
                    }
                }
            }
            MultisigInstructionBox::Register(_)
            | MultisigInstructionBox::Cancel(_)
            | MultisigInstructionBox::InvalidateOutstanding(_) => {}
        }
        return Ok(());
    }
    if depth == 0
        && state.private_sponsor_registration.as_ref() == Some(authority)
        && super::bare_private_registration(instruction, authority)
        && state.world.accounts.get(authority).is_none()
    {
        // Both the executor and native dispatcher review this instruction.
        // The dispatcher consumes the binding only after its own review.
        return Ok(());
    }
    if target.dataspace == Some(dataspace)
        || (crate::runtime::catalog::private_sponsorship::local_instruction(instruction)
            && super::private_sponsorship_enabled(&*state.world))
        || is_reviewed_root_local_instruction(instruction)
        || is_selected_root_history_instruction(instruction, state)
    {
        return Ok(());
    }
    if let Some(execute) = instruction
        .as_any()
        .downcast_ref::<iroha_data_model::isi::ExecuteTrigger>()
        && private_multisig_call_scope(execute, authority, state, scope, proposal_body)?
    {
        return Ok(());
    }
    // TODO: Extend this typed private-root profile only with an explicit scope owner
    // and execution tests. Opaque Custom/native operations, governance and beacon
    // controls must not acquire local authority merely because routing returns None.
    Err(denied(
        "instruction has no reviewed private-root scope owner",
    ))
}

/// Bind the otherwise unscoped ExecuteTrigger to the exact single-use contract call
/// approved by the multisig. This only classifies scope. The trigger and contract
/// executors still check deployment, current code, authority, permissions and arguments.
fn private_multisig_call_scope(
    execute: &iroha_data_model::isi::ExecuteTrigger,
    authority: &AccountId,
    state: &mut StateTransaction<'_, '_>,
    scope: SumeragiRootScope,
    proposal_body: Option<&[InstructionBox]>,
) -> Result<bool, ValidationFail> {
    use crate::smartcontracts::isi::multisig::{
        executing_proposal_instructions, multisig_instruction_decode_attempt,
    };
    use iroha_data_model::smart_contract::multisig_call::{
        MultisigContractCallRecognitionError, recognize_multisig_contract_call,
    };

    let retained;
    let body = if let Some(body) = proposal_body {
        body
    } else {
        // execute_approve has already removed the pending row at the actual ISI boundary.
        // Neither a standalone trigger nor a historical receipt confers an execution scope.
        let Some(instructions) = executing_proposal_instructions(state, authority)
            .map_err(|error| state.attempt_error_to_validation_fail(error))?
        else {
            return Ok(false);
        };
        retained = instructions;
        &retained
    };
    let [_, approved] = body else {
        return Ok(false);
    };
    if approved
        .as_any()
        .downcast_ref::<iroha_data_model::isi::ExecuteTrigger>()
        != Some(execute)
    {
        return Ok(false);
    }
    let call = recognize_multisig_contract_call(authority, body).map_err(|error| {
        let failure = match error {
            MultisigContractCallRecognitionError::Json(error) => {
                crate::execution_attempt::json_decode_attempt_error(error, |_| {
                    denied("invalid private multisig contract payload")
                })
            }
            MultisigContractCallRecognitionError::Encoding(error) => {
                multisig_instruction_decode_attempt(error, |_| {
                    denied("invalid private multisig contract envelope")
                })
            }
        };
        state.attempt_error_to_validation_fail(failure)
    })?;
    let Some(call) = call else {
        return Ok(false);
    };
    ensure_address_scope(scope, &call.invocation.contract_address)?;
    Ok(true)
}

// Only the canonical direct account wrappers can convey a debit owner's consent.
fn direct_amx_permission(instruction: &InstructionBox) -> Option<&Permission> {
    let any = instruction.as_any();
    let permission = match (
        any.downcast_ref::<GrantBox>(),
        any.downcast_ref::<RevokeBox>(),
    ) {
        (Some(GrantBox::Permission(grant)), _) => &grant.object,
        (_, Some(RevokeBox::Permission(revoke))) => &revoke.object,
        _ => return None,
    };
    (permission.name() == "CanPrepareAmx").then_some(permission)
}

fn is_exact_local_amx_approval(
    instruction: &InstructionBox,
    authority: &AccountId,
    state: &mut StateTransaction<'_, '_>,
    scope: SumeragiRootScope,
) -> Result<bool, ValidationFail> {
    let Some(permission) = direct_amx_permission(instruction) else {
        return Ok(false);
    };
    let token = super::decode_exact_amx_approval_permission(permission)
        .map_err(|error| state.attempt_error_to_validation_fail(error))?;
    let instance = scope
        .instance_id(
            &crate::sumeragi::crypto::BlsCrypto::new(),
            *state.network_id(),
            state.chain_id().as_str(),
        )
        .map_err(|_| denied("AMX approval requires the authenticated participant instance"))?;
    token
        .approval
        .validate_root(*state.network_id(), scope, instance.0)
        .map_err(|_| denied("AMX approval belongs to another private root"))?;
    if !cfg!(all(test, sumeragi_core_mutation = "HC879"))
        && token.approval.debited_asset.account() != authority
    {
        return Err(denied(
            "only the AMX debit owner may grant or revoke its exact approval",
        ));
    }
    Ok(true)
}

fn is_global_amx_coordinator_instruction(instruction: &InstructionBox) -> bool {
    use iroha_data_model::isi::sumeragi_amx::{
        BeginAmxV1, ExpireAmxV1, RegisterAmxDataspaceV1, RelayAmxHandoffV1, RelayAmxPreparedV1,
    };
    let instruction = instruction.as_any();
    instruction.is::<RegisterAmxDataspaceV1>()
        || instruction.is::<BeginAmxV1>()
        || instruction.is::<ExpireAmxV1>()
        || instruction.is::<RelayAmxPreparedV1>()
        || instruction.is::<RelayAmxHandoffV1>()
}

/// The two reviewed account transfer controls share an exact account/definition target.
fn transfer_control_target(
    instruction: &InstructionBox,
) -> Option<(&AccountId, &iroha_data_model::asset::AssetDefinitionId)> {
    use iroha_data_model::isi::{SetAssetTransferAvailability, SetAssetTransferControl};
    let any = instruction.as_any();
    if let Some(control) = any.downcast_ref::<SetAssetTransferControl>() {
        return Some((&control.account_id, &control.asset_definition_id));
    }
    any.downcast_ref::<SetAssetTransferAvailability>()
        .map(|control| (&control.account_id, &control.asset_definition_id))
}

fn is_reviewed_root_local_instruction(instruction: &InstructionBox) -> bool {
    let any = instruction.as_any();
    any.is::<Log>()
        // Roles and their assignments belong to this immutable root's own World.
        // Removal cannot issue or delegate a capability. This classifies scope only:
        // ordinary executor authorization and contract-runtime gates still apply.
        // Initial requires current CanManageRoles; a committed UserProvided executor
        // retains its own authorization policy.
        || (!cfg!(all(
            test,
            feature = "mutation-testing",
            sumeragi_core_mutation = "HC343"
        )) && matches!(
            any.downcast_ref::<iroha_data_model::isi::UnregisterBox>(),
            Some(iroha_data_model::isi::UnregisterBox::Role(_))
        ))
}

/// A startup floor and a permanent retirement receipt are the executing root's own history:
/// their instructions name no data space, so routing resolves no target for them. A private root
/// owns each once its committed selection installs the State it writes, the lifecycle boundaries
/// for a floor and the retirement producer for a receipt; until then it refuses them as before.
/// This classifies scope only. A floor still needs the statement of every current validator of
/// this root over its own network and committed block, and a receipt its governed exclusion,
/// drained dependants and effective floor.
fn is_selected_root_history_instruction(
    instruction: &InstructionBox,
    state: &StateTransaction<'_, '_>,
) -> bool {
    use iroha_data_model::isi::{
        runtime_boundary::RaiseRuntimeStartupFloorV1, runtime_retirement::RetireRuntimeDefinitionV1,
    };
    let any = instruction.as_any();
    let selection = state.world.runtime_selection.get();
    (any.is::<RaiseRuntimeStartupFloorV1>()
        && crate::runtime::migration::lifecycle_installed(selection))
        || (any.is::<RetireRuntimeDefinitionV1>()
            && crate::runtime::retirement::service_enabled(selection).unwrap_or(false))
}

fn denied(message: &'static str) -> ValidationFail {
    ValidationFail::NotPermitted(message.into())
}

#[cfg(test)]
mod tests;
