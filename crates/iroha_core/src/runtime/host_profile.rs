//! Resolve an admitted artifact's exact host identity through its root's committed selection.
//! No current-build ABI default grants activation or changes a predecessor's semantics.

use crate::state::{StateReadOnly, WorldReadOnly};
use iroha_data_model::{
    isi::error::InstructionExecutionError,
    runtime::{definition::RestrictionV1, lifecycle::RuntimeRejectionV1},
};
use mv::storage::StorageReadOnly;

/// The semantic use for which the selected host must remain available.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HostProfileUse {
    /// Publish a new artifact/deployment or dependent binding.
    Publish,
    /// Execute an admitted artifact, including a view or nested invocation.
    Execute,
}

/// Require the exact compiled, published, selected and unrestricted artifact host.
///
/// Existing completion capabilities must use their own authenticated captured closure;
/// this boundary never invents one from an entrypoint name or an unsigned caller flag.
/// # Errors
/// Unknown ABI, missing/substituted definition, inactive selection or an effective restriction.
pub(crate) fn require_host_profile(
    world: &impl WorldReadOnly,
    abi_hash: [u8; 32],
    height: u64,
    usage: HostProfileUse,
) -> Result<ivm::HostProfileV1, InstructionExecutionError> {
    let mismatch = || {
        InstructionExecutionError::from(RuntimeRejectionV1::ExpectationMismatch { wire_id: None })
    };
    let profile = ivm::HostProfileV1::from_abi_hash(&abi_hash).ok_or_else(mismatch)?;
    let catalog = super::release_catalog().map_err(|_| mismatch())?;
    let definition = catalog
        .host_profile_definition(profile)
        .ok_or_else(mismatch)?;
    let expected = catalog.definitions.get(&definition).ok_or_else(mismatch)?;
    if world.runtime_definitions().get(&definition) != Some(expected) {
        return Err(mismatch());
    }
    let selected = world.runtime_selection();
    if selected.active.binary_search(&definition).is_err() {
        return Err(mismatch());
    }
    if let Ok(index) = selected
        .restrictions
        .binary_search_by_key(&definition, |entry| entry.definition)
    {
        let restriction = selected.restrictions[index].restriction;
        let (since, blocks) = match restriction {
            RestrictionV1::Deprecated(since) => (since, usage == HostProfileUse::Publish),
            RestrictionV1::AdmissionClosed(since)
            | RestrictionV1::CompletionOnly(since)
            | RestrictionV1::Disabled(since) => (since, true),
        };
        if blocks && height >= since {
            return Err(RuntimeRejectionV1::DefinitionRestricted {
                definition,
                restriction,
            }
            .into());
        }
    }
    Ok(profile)
}

/// Apply the exact root and height of this native execution or committed view.
pub(crate) fn require_execution_profile(
    state: &impl StateReadOnly,
    abi_hash: [u8; 32],
) -> Result<ivm::HostProfileV1, iroha_data_model::ValidationFail> {
    require_host_profile(
        state.world(),
        abi_hash,
        state.runtime_execution_height(),
        HostProfileUse::Execute,
    )
    .map_err(iroha_data_model::ValidationFail::InstructionFailed)
}

#[cfg(test)]
#[path = "host_profile_tests.rs"]
mod tests;
