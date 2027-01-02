//! Child or universal runtime foundation selected solely from the original signed-genesis recipe.
//!
//! Ordinary parameter writes never enter this module. Source validation and candidate construction
//! finish before the combined genesis installer mutates its pristine unpublished overlay.

use std::collections::BTreeMap;

use iroha_data_model::{
    NetworkId,
    block::{BlockHeader, SignedBlock, consensus::SumeragiRootScope},
    isi::SetParameter,
    parameter::{CustomParameter, Parameter},
    runtime::{
        child_admin::{
            ChildAdminErrorV1, ChildRootIdentityV1, ChildRuntimeAdminStateV1,
            foundation::ChildRuntimeFoundationV1,
        },
        definition::{
            DefinitionDescriptorV1, DefinitionId, RootSelectionV1, SELECTION_ID_DOMAIN, SelectionId,
        },
    },
    transaction::Executable,
};

use super::{AuthenticatedGenesisOutputSource, BlockValidationError, InvalidGenesisError};
use crate::runtime::catalog::{GlobalFoundation, has_foundation_form};
use crate::state::{State, StateBlock};

#[derive(Debug, PartialEq, Eq)]
enum Recipe {
    Child(ChildRuntimeFoundationV1),
    /// One compiled universal foundation, named by the signed parameter.
    Global(SelectionId),
}

impl Recipe {
    fn selection(&self) -> SelectionId {
        match self {
            Self::Child(child) => child.selection,
            Self::Global(selection) => *selection,
        }
    }
}

/// Private selection of the exact original signed recipe, retained through genesis execution.
#[derive(Debug)]
pub(crate) struct GenesisRuntimeFoundation {
    header: BlockHeader,
    coordinate: (usize, usize),
    parameter: CustomParameter,
    recipe: Recipe,
    scope: SumeragiRootScope,
}

/// Candidate prepared before the first pristine-overlay write. It exposes no public constructor.
pub(super) struct PreparedRuntimeFoundation {
    selection: RootSelectionV1,
    definitions: BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    authority: Option<ChildRuntimeAdminStateV1>,
}

/// The compiled recipe that one exact signed parameter commits to.
fn compiled_foundation(parameter: &CustomParameter) -> Result<&'static GlobalFoundation, String> {
    let found = crate::runtime::release_catalog()
        .and_then(|catalog| catalog.global_foundation(parameter.id()))
        .map_err(|error| error.to_string())?;
    if &found.parameter != parameter {
        return Err("a global foundation requires its exact signed selection".into());
    }
    Ok(found)
}

fn invalid(message: impl Into<String>) -> BlockValidationError {
    InvalidGenesisError::CryptoPolicy(format!("runtime foundation: {}", message.into())).into()
}

fn decoding(error: norito::core::DecodeAttemptError) -> BlockValidationError {
    use crate::execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error};
    match canonical_decode_attempt_error(error, |error| invalid(error.to_string())) {
        ExecutionAttemptError::Rejected(error) => error,
        ExecutionAttemptError::Deferred(original) => {
            BlockValidationError::ExecutionDeferred(original)
        }
    }
}

fn child_admin_error(error: ChildAdminErrorV1) -> BlockValidationError {
    match error {
        ChildAdminErrorV1::Resource(original) => decoding(original),
        ChildAdminErrorV1::CryptoUnavailable(original) => BlockValidationError::ExecutionDeferred(
            ivm::ExecutionDeferral::CryptoImplementationUnavailable(original).into(),
        ),
        ChildAdminErrorV1::Json(original) => {
            use crate::execution_attempt::{ExecutionAttemptError, json_decode_attempt_error};
            match json_decode_attempt_error(original, |error| invalid(error.to_string())) {
                ExecutionAttemptError::Rejected(error) => error,
                ExecutionAttemptError::Deferred(original) => {
                    BlockValidationError::ExecutionDeferred(original)
                }
            }
        }
        error => invalid(error.to_string()),
    }
}

fn original_genesis_read<T>(
    read: impl FnOnce() -> Result<T, iroha_data_model::sumeragi_finality::GenesisReadError>,
) -> Result<T, BlockValidationError> {
    use crate::execution_attempt::{ExecutionAttemptError, genesis_read_attempt_error};
    use iroha_data_model::sumeragi_finality::GenesisReadError;

    // Only the original JSON decoder error belongs to this decode scope. Preserve the
    // other typed failures for the same genesis classifier used by startup and replay.
    norito::core::classify_decode_attempt(|| match read() {
        Err(GenesisReadError::Json(original)) => Err(original.into_core_error()),
        result => Ok(result),
    })
    .map_err(decoding)?
    .map_err(|error| {
        match genesis_read_attempt_error(error, |error| invalid(error.to_string())) {
            ExecutionAttemptError::Rejected(error) => error,
            ExecutionAttemptError::Deferred(reason) => {
                BlockValidationError::ExecutionDeferred(reason)
            }
        }
    })
}

fn signed_scope(block: &SignedBlock) -> Result<SumeragiRootScope, BlockValidationError> {
    let metadata = original_genesis_read(|| {
        iroha_data_model::sumeragi_finality::signed_genesis_consensus_metadata(block)
    })?;
    Ok(metadata.sumeragi_context.root_scope)
}

fn require_poll_roster(block: &SignedBlock) -> Result<(), BlockValidationError> {
    let signed = original_genesis_read(|| {
        iroha_data_model::sumeragi_finality::authenticated_genesis(block)
    })?;
    // The authenticated reader has already checked one authority across the
    // complete block and bound each XMSS key to its ML-DSA committee seat.
    let global = signed.metadata().sumeragi_context.root_scope == SumeragiRootScope::Global;
    let has_xmss = signed.xmss_roster().is_some();
    let epoch = signed.into_parts().0;
    if !global
        || !has_xmss
        || !block.external_transactions().next().is_some_and(|tx| {
            tx.authority().single_key_algorithm() == Ok(iroha_crypto::Algorithm::MlDsa)
        })
        || !crate::governance::application_poll::mldsa::eligible_strict_poll_epoch(
            &epoch,
            &NetworkId::from_genesis_hash(block.hash()),
        )
    {
        return Err(invalid(
            "strict polls require global ML-DSA genesis, NPoS and the signed XMSS roster for its beacon",
        ));
    }
    Ok(())
}

fn selection_identity(selection: &RootSelectionV1) -> Result<SelectionId, BlockValidationError> {
    // Use the frozen selection preimage/domain while preserving the original local refusal;
    // RootSelectionV1::id's public SelectionError::Encoding stores only a diagnostic string.
    // The decode classifier keeps an allocation or enclosing-scope refusal. An exhausted
    // encode-work allowance is read while its scope is still live (unit B9): it is this
    // node's refusal, never an invalid selection.
    norito::core::classify_decode_attempt(|| {
        let mut encoded = Ok(());
        let hash = iroha_crypto::Hash::new_from_writer(|writer| {
            writer.write_all(SELECTION_ID_DOMAIN)?;
            encoded = norito::core::write_canonical_to_writer(selection, writer);
            Ok(())
        })
        .map_err(norito::Error::Io)?;
        match encoded {
            Ok(()) => Ok(Ok(SelectionId(hash.into()))),
            Err(
                error @ (norito::Error::AllocationFailed { .. }
                | norito::Error::ScopedDecodeResource(_)),
            ) => Err(error),
            Err(error) => {
                let refusal =
                    iroha_data_model::transaction::signed::EncodeRefusal::classify(&error);
                match crate::tx::encode_refusal_deferral(refusal) {
                    Some(reason) => Ok(Err(reason)),
                    None => Err(error),
                }
            }
        }
    })
    .map_err(decoding)?
    .map_err(|reason| BlockValidationError::ExecutionDeferred(reason.into()))
}

impl AuthenticatedGenesisOutputSource {
    /// Select an optional founding recipe after configured-root signature authentication.
    pub(super) fn initial_runtime_foundation(
        &self,
        block: &SignedBlock,
    ) -> Result<Option<GenesisRuntimeFoundation>, BlockValidationError> {
        self.account_for(block).map_err(invalid)?;
        let mut selected = None;
        for (tx_index, transaction) in block.external_transactions().enumerate() {
            let Executable::Instructions(instructions) = transaction.instructions() else {
                continue;
            };
            for (isi_index, instruction) in instructions.iter().enumerate() {
                let Some(set) = instruction.as_any().downcast_ref::<SetParameter>() else {
                    continue;
                };
                let Parameter::Custom(custom) = set.inner() else {
                    continue;
                };
                if !has_foundation_form(custom.id()) {
                    continue;
                }
                if selected.is_some() {
                    return Err(invalid("repeated original recipe"));
                }
                selected = Some(((tx_index, isi_index), custom));
            }
        }
        let Some((coordinate, parameter)) = selected else {
            return Ok(None);
        };
        let scope = signed_scope(block)?;
        let recipe = if parameter.id() == ChildRuntimeFoundationV1::parameter_id() {
            if !matches!(scope, SumeragiRootScope::Dataspace { .. }) {
                return Err(invalid(
                    "a global genesis cannot select child administrator authority",
                ));
            }
            Recipe::Child(
                ChildRuntimeFoundationV1::from_custom_parameter(parameter)
                    .map_err(child_admin_error)?,
            )
        } else {
            let foundation = compiled_foundation(parameter).map_err(invalid)?;
            if scope != SumeragiRootScope::Global {
                return Err(invalid("a child genesis cannot select a global foundation"));
            }
            if crate::runtime::catalog::single_rebind::threshold_poll_owner(&foundation.selection)
                .map_err(|error| invalid(error.to_string()))?
            {
                require_poll_roster(block)?;
            }
            Recipe::Global(foundation.identity)
        };
        Ok(Some(GenesisRuntimeFoundation {
            header: block.header(),
            coordinate,
            parameter: parameter.clone(),
            recipe,
            scope,
        }))
    }
}

impl super::AuthenticatedGenesisTransaction {
    /// Only an original input of the signed global AXT foundation can observe
    /// the interval before its fee instruction has executed.
    pub(crate) fn owns_axt_genesis_receipt(
        &self,
        fields: &crate::state::StateBlockFields<'_>,
    ) -> bool {
        let Some(source) = fields.genesis_runtime_foundation.as_ref() else {
            return false;
        };
        if fields._curr_block != self.header
            || !self.header.is_genesis()
            || !fields.block_hashes.is_empty()
        {
            return false;
        }
        if source.header != self.header || source.scope != SumeragiRootScope::Global {
            return false;
        }
        fields.network_id == NetworkId::from_genesis_hash(self.header.hash())
            && compiled_foundation(&source.parameter).is_ok_and(|found| {
                fields.world.runtime_selection.get() == &found.selection
                    && crate::runtime::release_catalog().is_ok_and(|catalog| {
                        matches!(
                            catalog.axt_source_receipts_enabled(&found.selection),
                            Ok(true)
                        )
                    })
            })
    }
}

impl GenesisRuntimeFoundation {
    /// Admit only the unchanged parameter in its original authenticated genesis transaction.
    /// The installed authority and scoped transaction capability must still share this source.
    pub(crate) fn require_parameter(
        &self,
        state: &crate::state::StateTransaction<'_, '_>,
        parameter: &CustomParameter,
    ) -> Result<(), String> {
        if state._curr_block != self.header
            || !state.block_hashes.is_empty()
            || state.current_entrypoint_index != u64::try_from(self.coordinate.0).ok()
            || parameter != &self.parameter
            || state
                .genesis_execution_scope
                .as_ref()
                .and_then(|scope| scope.for_transaction(state))
                != Some(self.scope)
        {
            return Err("runtime foundation parameter lost its original signed transaction".into());
        }
        let Recipe::Child(recipe) = &self.recipe else {
            let foundation = compiled_foundation(parameter)?;
            if state.network_id != NetworkId::from_genesis_hash(self.header.hash())
                || state.world.runtime_child_admin_state.get().is_some()
                || state.world.runtime_selection.get() != &foundation.selection
            {
                return Err("global foundation lost its installed selection".into());
            }
            return Ok(());
        };
        let Some(authority) = state.world.runtime_child_admin_state.get().as_ref() else {
            return Err("child foundation parameter has no installed initial authority".into());
        };
        let instance = self
            .scope
            .instance_id(
                &crate::sumeragi::crypto::BlsCrypto::new(),
                state.network_id,
                state.chain_id.as_str(),
            )
            .map_err(|error| error.to_string())?
            .0;
        if authority.root.network != state.network_id
            || authority.root.network != NetworkId::from_genesis_hash(self.header.hash())
            || authority.root.scope() != self.scope
            || authority.root.instance != instance
            || authority.policy != recipe.policy
            || authority.next_nonce != 0
        {
            return Err("child foundation parameter differs from its installed authority".into());
        }
        Ok(())
    }

    fn root(&self, state: &StateBlock<'_>) -> Result<ChildRootIdentityV1, BlockValidationError> {
        let SumeragiRootScope::Dataspace {
            parent_network_id,
            dataspace_id,
        } = self.scope
        else {
            return Err(invalid("foundation source has no child scope"));
        };
        let instance = self
            .scope
            .instance_id(
                &crate::sumeragi::crypto::BlsCrypto::new(),
                state.network_id,
                state.chain_id.as_str(),
            )
            .map_err(|error| invalid(error.to_string()))?
            .0;
        let root = ChildRootIdentityV1 {
            network: state.network_id,
            parent_network: parent_network_id,
            dataspace: dataspace_id,
            instance,
        };
        root.validate().map_err(child_admin_error)?;
        Ok(root)
    }

    /// Revalidate original source and pristine owner before preparing any selected State changes.
    pub(super) fn prepare_installation(
        &self,
        block: &SignedBlock,
        state: &StateBlock<'_>,
        original: &State,
        generation: u64,
    ) -> Result<PreparedRuntimeFoundation, BlockValidationError> {
        block.validate_proposal_commitments().map_err(invalid)?;
        state
            .require_original_execution_recorder()
            .map_err(invalid)?;
        state
            .validate_native_pristine_control_owner(original, generation, &self.header)
            .map_err(invalid)?;
        if block.header() != self.header
            || state._curr_block != self.header
            || !state.block_hashes.is_empty()
            || state.network_id != NetworkId::from_genesis_hash(block.hash())
            || state.world.runtime_child_admin_state.get().is_some()
        {
            return Err(invalid(
                "source, pristine network identity or empty authority changed",
            ));
        }
        let source = block
            .external_transactions()
            .nth(self.coordinate.0)
            .and_then(|tx| match tx.instructions() {
                Executable::Instructions(instructions) => instructions.get(self.coordinate.1),
                _ => None,
            })
            .and_then(|instruction| instruction.as_any().downcast_ref::<SetParameter>());
        if !matches!(source.map(SetParameter::inner), Some(Parameter::Custom(custom)) if custom == &self.parameter)
        {
            return Err(invalid("original signed recipe changed"));
        }
        let catalog =
            crate::runtime::release_catalog().map_err(|error| invalid(error.to_string()))?;
        if *state.world.runtime_selection.get() != catalog.baseline {
            return Err(invalid(
                "foundation cannot replace an already selected runtime",
            ));
        }
        let (selection, definitions, authority) = match &self.recipe {
            Recipe::Child(recipe) => {
                let (selection, definitions) = catalog
                    .signed_child_foundation(recipe.selection)
                    .map_err(|error| invalid(error.to_string()))?;
                let authority = ChildRuntimeAdminStateV1 {
                    root: self.root(state)?,
                    policy: recipe.policy.clone(),
                    next_nonce: 0,
                };
                authority.validate().map_err(child_admin_error)?;
                (selection, definitions, Some(authority))
            }
            Recipe::Global(_) => {
                let foundation = compiled_foundation(&self.parameter).map_err(invalid)?;
                if foundation.local_time_ironwood()
                    && state.chain_id.as_str() != "00000000-0000-0000-0000-000000000000"
                {
                    return Err(invalid(
                        "the local Time and Ironwood foundation requires the disposable chain identifier",
                    ));
                }
                if self.scope != SumeragiRootScope::Global {
                    return Err(invalid("a global foundation has another scope"));
                }
                (
                    foundation.selection.clone(),
                    foundation.definitions.clone(),
                    None,
                )
            }
        };
        if selection_identity(&selection)? != self.recipe.selection() {
            return Err(invalid(
                "signed foundation selection differs from the compiled recipe",
            ));
        }
        Ok(PreparedRuntimeFoundation {
            selection,
            definitions,
            authority,
        })
    }

    /// Genesis instructions may not replace the signed foundation or mutate its initial authority.
    pub(crate) fn require_unchanged(
        &self,
        state: &StateBlock<'_>,
    ) -> Result<(), BlockValidationError> {
        let authority = match &self.recipe {
            Recipe::Child(child) => Some(ChildRuntimeAdminStateV1 {
                root: self.root(state)?,
                policy: child.policy.clone(),
                next_nonce: 0,
            }),
            Recipe::Global(_) => None,
        };
        if state._curr_block != self.header
            || selection_identity(state.world.runtime_selection.get())? != self.recipe.selection()
            || state.world.runtime_child_admin_state.get() != &authority
            || state
                .world
                .parameters
                .get()
                .custom()
                .get(self.parameter.id())
                != Some(&self.parameter)
        {
            return Err(invalid(
                "executed genesis changed its signed runtime foundation",
            ));
        }
        crate::runtime::catalog::private_sponsorship::check_foundation(&state.world)
            .map_err(|error| invalid(error.to_string()))?;
        Ok(())
    }
}

impl PreparedRuntimeFoundation {
    /// Publish only the already authenticated and fully checked pristine candidate.
    pub(super) fn install(self, state: &mut StateBlock<'_>) {
        for (id, descriptor) in self.definitions {
            state.world.runtime_definitions.insert(id, descriptor);
        }
        *state.world.runtime_selection.get_mut() = self.selection;
        if let Some(authority) = self.authority {
            *state.world.runtime_child_admin_state.get_mut() = Some(authority);
        }
    }
}

#[cfg(test)]
mod tests;
