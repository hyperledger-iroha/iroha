//! Governed ML-DSA-87 transaction verification and original-controller key management.

use iroha_crypto::Hash;
use iroha_data_model::{
    account::AccountId,
    isi::{
        InstructionBox, error::InstructionExecutionError as Error,
        mldsa87_transaction_key::SetMlDsa87TransactionKeyV1,
    },
    runtime::definition::{DefinitionId, RootSelectionV1},
    transaction::{
        Executable, SignedTransaction, mldsa87, mldsa87_enrollment::MlDsa87TransactionKeyRecordV1,
    },
};
use mv::storage::StorageReadOnly as _;

use super::catalog::{CatalogError, release_catalog};
use crate::{
    smartcontracts::Execute,
    state::{StateReadOnly, StateTransaction, WorldReadOnly},
};

/// Resolve the implementation which authenticates new transactions at this root and height.
pub(crate) fn selected_definition(
    selection: &RootSelectionV1,
    height: u64,
) -> Result<Option<DefinitionId>, CatalogError> {
    Ok(selected_definition_at(selection)?(height))
}

/// Resolve the independent public-lane hook at the certified anchor's post-state and height.
pub(crate) fn public_lane_definition(
    selection: &RootSelectionV1,
    height: u64,
) -> Result<Option<DefinitionId>, CatalogError> {
    let Some(signing) = selected_definition(selection, height)? else {
        return Ok(None);
    };
    let hook = release_catalog()?.public_lane_signing_hook(signing);
    Ok(hook
        .filter(|id| {
            selection.active.binary_search(id).is_ok()
                && super::blocking_restriction(selection, id, height).is_none()
        })
        .map(|_| signing))
}

/// Resolve the immutable binding once, retaining its effective-height restriction checks.
pub(crate) fn selected_definition_at(
    selection: &RootSelectionV1,
) -> Result<impl Fn(u64) -> Option<DefinitionId> + '_, CatalogError> {
    // Most roots do not bind this wire, and have no need to initialize the release catalog.
    let binding = if selection
        .bindings
        .binary_search_by(|candidate| {
            candidate
                .wire_id
                .as_str()
                .cmp(SetMlDsa87TransactionKeyV1::WIRE_ID)
        })
        .is_ok()
    {
        release_catalog()?.mldsa87_enrollment_binding(selection)?
    } else {
        None
    };
    Ok(move |height| {
        let binding = binding?;
        let restricted = [binding.interface, binding.implementation]
            .iter()
            .any(|id| super::blocking_restriction(selection, id, height).is_some());
        (!restricted).then_some(binding.implementation)
    })
}

/// Signature geometry for a new private-settlement carrier at the root's effective height.
///
/// # Errors
/// Propagates failure to resolve the compiled definition catalog.
pub fn transaction_authorization_geometry(
    selection: &RootSelectionV1,
    height: u64,
) -> Result<
    iroha_data_model::parameter::system::resource_coherence::TransactionAuthorizationGeometry,
    CatalogError,
> {
    use iroha_data_model::parameter::system::resource_coherence::TransactionAuthorizationGeometry;
    Ok(selected_definition(selection, height)?.map_or(
        TransactionAuthorizationGeometry::Original,
        TransactionAuthorizationGeometry::MlDsa87,
    ))
}

/// A one-use key operation signed directly by its original controller.
#[derive(Debug)]
pub(crate) struct DirectEnrollment {
    operation: SetMlDsa87TransactionKeyV1,
    member: AccountId,
}

impl DirectEnrollment {
    /// Return the original signer only for this exact, authenticated operation.
    pub(crate) fn original_member(
        &self,
        operation: &SetMlDsa87TransactionKeyV1,
    ) -> Option<&AccountId> {
        (&self.operation == operation).then_some(&self.member)
    }
}

/// Capture only the native external controller-signed enrollment under the current root.
/// The ordinary transaction signature is checked again only for this operation.
pub(crate) fn capture_enrollment(
    state: &mut StateTransaction<'_, '_>,
    signed: &SignedTransaction,
    authority: &AccountId,
    instruction: &InstructionBox,
    index: usize,
    direct: bool,
) -> Result<Option<DirectEnrollment>, iroha_data_model::ValidationFail> {
    let Some(operation) = instruction
        .as_any()
        .downcast_ref::<SetMlDsa87TransactionKeyV1>()
    else {
        return Ok(None);
    };
    let Executable::Instructions(rows) = signed.instructions() else {
        return Ok(None);
    };
    if !direct
        || index != 0
        || rows.as_ref() != std::slice::from_ref(instruction)
        || authority != signed.authority()
        || authority.try_signatory().is_none()
        || signed.multisig_signatures().is_some()
        || signed.attachments().is_some()
        || signed.network_id() != Some(state.network_id())
        || state.execution_callback_active()
        || state.genesis_execution_scope.is_some()
        || crate::executor::is_initial_genesis_context(state)
        || state.completing_obligation.is_some()
        || state.native_execution.is_some()
        || !state.deferred_expectations.is_empty()
        || state.world.runtime_selection.get() != state.world.runtime_selection.canonical()
        || state.current_entrypoint_index.is_none()
        || state.current_tx_hash != Some(signed.hash())
        || state.current_network_entrypoint_hash != Some(signed.hash_as_entrypoint())
        || state.tx_call_hash != Some(Hash::from(signed.hash_as_entrypoint()))
    {
        return Ok(None);
    }
    if let Err(error) = signed.verify_signature() {
        let failed = crate::tx::AcceptedTransaction::signature_admission_failure(signed, &error);
        return match failed.into_execution_deferred() {
            Ok(reason) => Err(state.defer_execution(reason)),
            Err(_) => Ok(None),
        };
    }
    Ok(Some(DirectEnrollment {
        operation: operation.clone(),
        member: authority.clone(),
    }))
}

fn refused(reason: &'static str) -> Error {
    Error::InvariantViolation(reason.into())
}

impl Execute for SetMlDsa87TransactionKeyV1 {
    fn execute(
        self,
        authority: &AccountId,
        state: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let source = state.mldsa87_enrollment.take().ok_or_else(|| {
            refused(
                "ML-DSA-87 enrollment requires the original controller's sole signed instruction",
            )
        })?;
        if source.original_member(&self) != Some(authority) || state.execution_callback_active() {
            return Err(refused(
                "ML-DSA-87 enrollment differs from its signed operation",
            ));
        }
        if state.world.account(authority).is_err() {
            return Err(refused(
                "ML-DSA-87 transaction enrollment requires a registered member",
            ));
        }
        let selection = state.world.runtime_selection.get();
        let binding = release_catalog()
            .and_then(|catalog| catalog.mldsa87_enrollment_binding(selection))
            .map_err(|error| Error::InvariantViolation(error.to_string().into()))?
            .ok_or_else(|| {
                refused("ML-DSA-87 enrollment requires its governed service, binding and storage")
            })?;
        for definition in [binding.interface, binding.implementation] {
            if let Some(restriction) = super::blocking_restriction(
                selection,
                &definition,
                state._curr_block.height().get(),
            ) && (self.key_digest.is_some()
                || !super::obligations::Step::Complete.runs_under(restriction))
            {
                return Err(iroha_data_model::runtime::lifecycle::RuntimeRejectionV1::DefinitionRestricted { definition, restriction }.into());
            }
        }
        if self.key_digest.is_some()
            && !super::mldsa87_transaction_key_state::original_algorithm_allowed(
                authority,
                state.world.parameters.get().crypto_policy(),
            )
        {
            return Err(refused(
                "an active ML-DSA-87 enrollment requires its original member algorithm in the successor ordinary crypto policy",
            ));
        }
        let previous = state.world.mldsa87_transaction_keys.get(authority).copied();
        let next = MlDsa87TransactionKeyRecordV1::successor(
            previous,
            self.expected_generation,
            self.key_digest,
        )
        .ok_or_else(|| {
            refused("invalid ML-DSA-87 transaction enrollment generation or transition")
        })?;
        state
            .world
            .mldsa87_transaction_keys
            .insert(authority.clone(), next);
        Ok(())
    }
}

/// Check the verified original members against the current generation in this exact world cut.
pub(crate) fn enrolled(
    authorization: &mldsa87::VerifiedAuthorization<'_>,
    world: &impl WorldReadOnly,
) -> bool {
    authorization.bindings().all(|member| {
        let account = AccountId::new(member.signer.clone());
        world.account(&account).is_ok()
            && world
                .mldsa87_transaction_keys()
                .get(&account)
                .is_some_and(|record| {
                    record.generation == member.generation
                        && record.key_digest == Some(mldsa87::public_key_digest(member.public_key))
                })
    })
}
