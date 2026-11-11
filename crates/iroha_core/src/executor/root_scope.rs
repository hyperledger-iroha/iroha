//! Immutable execution scope at actual instruction boundaries, including VM-produced effects.

use iroha_data_model::{
    ValidationFail,
    block::consensus::SumeragiRootScope,
    isi::{GrantBox, InstructionBox, Log, RevokeBox, SetParameter},
};
use iroha_executor_data_model::isi::multisig::MultisigInstructionBox;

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

/// Private contracts execute through exact on-chain addresses, including atomic batches.
/// Unbound raw IVM/proved overlays cannot acquire a root-local durable-state namespace.
pub fn ensure_executable_scope(
    state: &mut StateTransaction<'_, '_>,
    executable: &iroha_data_model::transaction::Executable,
) -> Result<(), ValidationFail> {
    if matches!(
        execution_root_scope(state)?,
        SumeragiRootScope::Dataspace { .. }
    ) && matches!(
        executable,
        iroha_data_model::transaction::Executable::Ivm(_)
            | iroha_data_model::transaction::Executable::IvmProved(_)
    ) {
        return Err(denied(
            "private roots require address-bound contract execution",
        ));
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
    state: &mut StateTransaction<'_, '_>,
) -> Result<(), ValidationFail> {
    let scope = execution_root_scope(state)?;
    let SumeragiRootScope::Dataspace { dataspace_id, .. } = scope else {
        return Ok(());
    };
    if state.current_dataspace_id != Some(dataspace_id)
        || state.world.current_dataspace_id != Some(dataspace_id)
    {
        return Err(denied(
            "private instruction execution differs from its signed root dataspace",
        ));
    }
    ensure_private_instruction(instruction, state, scope, dataspace_id, 0)
}

fn ensure_private_instruction(
    instruction: &InstructionBox,
    state: &mut StateTransaction<'_, '_>,
    scope: SumeragiRootScope,
    dataspace: iroha_model_base::topology::DataSpaceId,
    depth: usize,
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
    let bootstrap = state.genesis_execution_scope.is_some();
    if !bootstrap
        && !cfg!(all(test, sumeragi_core_mutation = "HC341"))
        && is_exact_local_amx_approval(instruction, state, scope)?
    {
        // Scope ownership only: normal Grant/Revoke execution still requires the
        // debit owner's authorization and forbids holder redelegation. The relay's
        // universal account or aliases do not determine the consent's root.
        return Ok(());
    }
    // Genesis keeps its authenticated bootstrap projection. Committed execution applies the
    // reviewed private-root ownership rules (own alias leases, unlabeled accounts, roles,
    // root-scoped grants and the parameter allowlist) before the ordinary native target.
    let target = if bootstrap {
        crate::queue::private_genesis_instruction_target(
            &**instruction,
            &state.nexus.dataspace_catalog,
            &state.world,
            state.block_unix_timestamp_ms(),
        )
    } else {
        crate::queue::private_root_instruction_execution_target(
            &**instruction,
            dataspace,
            &state.nexus.dataspace_catalog,
            &state.world,
            state.block_unix_timestamp_ms(),
        )
    }
    .map_err(|error| match error {
        crate::queue::RoutingResolveError::Deferred(reason) => state.defer_execution(reason),
        _ => denied("private instruction has no exact native dataspace target"),
    })?;
    let parameter = instruction.as_any().downcast_ref::<SetParameter>();
    let local_parameter =
        parameter.is_some_and(|set| crate::queue::private_root_parameter_is_local(set.inner()));
    if target.dataspace.is_some_and(|target| target != dataspace)
        || target.global && parameter.is_none()
        || !bootstrap && parameter.is_some() && !local_parameter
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
    let multisig = match crate::runtime::ironwood::admission::multisig_instruction(
        instruction,
        state.world.runtime_selection.get(),
    ) {
        Ok(multisig) => Some(multisig),
        Err(error) => {
            match crate::smartcontracts::isi::multisig::multisig_instruction_decode_attempt(
                error,
                |_| (),
            ) {
                crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
                    return Err(state.defer_execution(reason));
                }
                crate::execution_attempt::ExecutionAttemptError::Rejected(()) => None,
            }
        }
    };
    if let Some(multisig) = multisig {
        match multisig {
            MultisigInstructionBox::Propose(propose) => {
                for nested in &propose.instructions {
                    ensure_private_instruction(nested, state, scope, dataspace, depth + 1)?;
                }
            }
            MultisigInstructionBox::Approve(approve) => {
                if let Some((_, instructions)) =
                    crate::smartcontracts::isi::multisig::live_proposal_instructions_for_approval(
                        state, &approve,
                    )
                    .map_err(|error| state.attempt_error_to_validation_fail(error))?
                {
                    for nested in &instructions {
                        ensure_private_instruction(nested, state, scope, dataspace, depth + 1)?;
                    }
                }
            }
            MultisigInstructionBox::Register(_)
            | MultisigInstructionBox::Cancel(_)
            | MultisigInstructionBox::InvalidateOutstanding(_) => {}
        }
        return Ok(());
    }
    if target.dataspace == Some(dataspace) || is_reviewed_root_local_instruction(instruction) {
        return Ok(());
    }
    // TODO: Extend this typed private-root profile only with an explicit scope owner
    // (`crate::queue::private_root_instruction_execution_target`) and execution tests.
    // Opaque Custom/native operations, peers, governance and beacon controls must not
    // acquire local authority merely because routing returns None.
    Err(denied(
        "instruction has no reviewed private-root scope owner",
    ))
}

// Only the direct account wrappers have this reviewed scope owner. Role grants
// and every other permission continue through the existing private-root profile.
fn is_exact_local_amx_approval(
    instruction: &InstructionBox,
    state: &mut StateTransaction<'_, '_>,
    scope: SumeragiRootScope,
) -> Result<bool, ValidationFail> {
    let any = instruction.as_any();
    let permission = match (
        any.downcast_ref::<GrantBox>(),
        any.downcast_ref::<RevokeBox>(),
    ) {
        (Some(GrantBox::Permission(grant)), _) => &grant.object,
        (_, Some(RevokeBox::Permission(revoke))) => &revoke.object,
        _ => return Ok(false),
    };
    if permission.name() != "CanPrepareAmx" {
        return Ok(false);
    }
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

fn denied(message: &'static str) -> ValidationFail {
    ValidationFail::NotPermitted(message.into())
}

/// The signed private data space of committed execution, or `None` on the Global root.
///
/// # Errors
/// Returns the original local decoding refusal; no root authority is inferred from failure.
pub(crate) fn committed_private_root(
    world: &impl crate::state::WorldReadOnly,
) -> Result<
    Option<iroha_model_base::topology::DataSpaceId>,
    crate::execution_attempt::ExecutionDeferred,
> {
    Ok(match read_routing_root_scope(world)? {
        Some(SumeragiRootScope::Dataspace { dataspace_id, .. }) => Some(dataspace_id),
        _ => None,
    })
}

fn sns_authority_error(
    error: crate::sns::SnsError,
) -> crate::execution_attempt::ExecutionAttemptError<ValidationFail> {
    error.into_attempt_error(|error| ValidationFail::NotPermitted(error.to_string()))
}

/// Whether `authority` is the current namespace owner of a committed private root.
///
/// The owner is the active holder of the root's own data space name in the root's World. Signed
/// genesis seeds that lease without expiry, and it anchors root-wide local control after
/// genesis: role management, root-scoped capability delegation, the parameter allowlist and
/// new names in the root namespace. Always `false` on the Global root.
///
/// # Errors
/// Returns the original local read refusal or a malformed name record.
pub(crate) fn is_private_root_owner(
    world: &impl crate::state::WorldReadOnly,
    authority: &iroha_data_model::account::AccountId,
    now_ms: u64,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    let Some(root) = committed_private_root(world)
        .map_err(crate::execution_attempt::ExecutionAttemptError::Deferred)?
    else {
        return Ok(false);
    };
    Ok(
        crate::sns::active_dataspace_owner_by_id(world, world.dataspace_catalog(), root, now_ms)
            .map_err(sns_authority_error)?
            .as_ref()
            == Some(authority),
    )
}

/// Authority to create a new alias lease in a committed private root, or `None` on the Global
/// root, whose public registration rule is unchanged.
///
/// A private root governs its own namespace: owning the requested resource is not enough there.
/// A new domain requires the root's namespace owner or `CanRegisterDomain`. A new account alias
/// requires the root's namespace owner or exact alias-management authority for that alias (its
/// domain, the exact alias, or the data space root for a domainless alias). Data space names
/// belong to the parent registry and are never created locally.
///
/// # Errors
/// Returns the original local read refusal or a malformed name record.
pub(crate) fn private_root_alias_creation_authority(
    world: &impl crate::state::WorldReadOnly,
    authority: &iroha_data_model::account::AccountId,
    intent: &iroha_data_model::alias_setup::AliasIntentV1,
    now_ms: u64,
) -> Result<Option<bool>, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    use iroha_data_model::alias_setup::AliasIntentV1;
    if committed_private_root(world)
        .map_err(crate::execution_attempt::ExecutionAttemptError::Deferred)?
        .is_none()
    {
        return Ok(None);
    }
    if matches!(intent, AliasIntentV1::Dataspace(_)) {
        return Ok(Some(false));
    }
    if is_private_root_owner(world, authority, now_ms)? {
        return Ok(Some(true));
    }
    Ok(Some(match intent {
        AliasIntentV1::Dataspace(_) => false,
        AliasIntentV1::Domain(_) => super::authority_has_permission(
            world,
            authority,
            &iroha_executor_data_model::permission::domain::CanRegisterDomain.into(),
        )?,
        AliasIntentV1::AccountAlias(value) => {
            crate::alias::authority_can_manage_resolved_account_alias(
                world,
                authority,
                &value.alias,
            )
            .map_err(sns_authority_error)?
        }
    }))
}

#[cfg(test)]
mod tests;
