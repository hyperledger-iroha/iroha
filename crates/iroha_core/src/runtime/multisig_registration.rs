//! Governed successor of native multisig registration (`specs/runtime_upgrades.md`).
//!
//! A baseline registration names any unregistered account as its anchor, registers it without
//! consulting its controller, and rekeys everything recorded under it to the identity derived
//! from the specification. Under the successor the anchor must be that derived identity, so a
//! registration never moves the state of another identity, and only the account itself may
//! change the transaction TTL of an existing registration.
//!
//! The successor rebinds `iroha.custom`, the wire ID that carries the multisig instructions. Every
//! other instruction in that envelope keeps its predecessor's rules.

use iroha_data_model::{
    account::AccountId,
    isi::CustomInstruction,
    runtime::definition::{
        DefinitionDescriptorV1, DefinitionId, EntrypointV1, ImplementationCodeV1, RootSelectionV1,
    },
};

use super::catalog::{
    AdditionDefinitions, BASELINE_MODULE, CatalogError, LIFECYCLE_MODULE, ReleaseCatalog,
    additions::MULTISIG_REGISTRATION,
};

fn failure(reason: &str) -> CatalogError {
    CatalogError::Addition {
        module: MULTISIG_REGISTRATION.module.into(),
        reason: reason.into(),
    }
}

/// The interface of `iroha.custom` a native bundle answers, if `descriptor` is such a bundle.
fn bundle_interface(
    catalog: &ReleaseCatalog,
    descriptor: &DefinitionDescriptorV1,
) -> Option<DefinitionId> {
    let DefinitionDescriptorV1::Implementation(implementation) = descriptor else {
        return None;
    };
    let ImplementationCodeV1::Native { module, .. } = &implementation.code else {
        return None;
    };
    if !matches!(
        module.as_str(),
        BASELINE_MODULE | LIFECYCLE_MODULE | "iroha.ironwood.v1"
    ) {
        return None;
    }
    let EntrypointV1::Instructions(interfaces) = &implementation.entrypoint else {
        return None;
    };
    interfaces.iter().copied().find(|id| {
        matches!(
            catalog.definitions.get(id),
            Some(DefinitionDescriptorV1::Interface(interface))
                if interface.wire_id == CustomInstruction::WIRE_ID
        )
    })
}

/// Compile one successor for every native bundle of this release that answers `iroha.custom`.
///
/// A successor keeps its predecessor's services, storage, permissions, events and limits and
/// differs only in its code and entry point. The services additions therefore compose it like
/// the bundle itself, and either activation order reaches the same definition. The catalog calls
/// this before it composes those additions and again once every bundle exists.
pub(super) fn compile(catalog: &mut ReleaseCatalog) -> Result<(), CatalogError> {
    let Some(base) = catalog
        .additions
        .iter()
        .find(|addition| addition.module == MULTISIG_REGISTRATION.module)
        .cloned()
    else {
        return Ok(());
    };
    let Some(DefinitionDescriptorV1::Implementation(declared)) =
        catalog.definitions.get(&base.implementation).cloned()
    else {
        return Err(failure("the declared implementation is not compiled"));
    };
    let bundles: Vec<(DefinitionId, DefinitionId)> = catalog
        .definitions
        .iter()
        .filter_map(|(id, descriptor)| {
            bundle_interface(catalog, descriptor).map(|interface| (*id, interface))
        })
        .collect();
    for (predecessor, interface) in bundles {
        if catalog
            .multisig_registration_compositions
            .contains_key(&predecessor)
        {
            continue;
        }
        let Some(DefinitionDescriptorV1::Implementation(mut implementation)) =
            catalog.definitions.get(&predecessor).cloned()
        else {
            return Err(failure("the predecessor bundle is not compiled"));
        };
        implementation.code = declared.code.clone();
        implementation.entrypoint = EntrypointV1::Instructions(vec![interface]);
        let mut addition = base.clone();
        addition.implementation =
            catalog.publish(DefinitionDescriptorV1::Implementation(implementation))?;
        addition
            .rebinds
            .insert(CustomInstruction::WIRE_ID, interface);
        catalog
            .multisig_registration_compositions
            .insert(predecessor, addition);
    }
    Ok(())
}

/// The compiled successor of the bundle `selection` binds `iroha.custom` to; an unknown
/// predecessor fails closed.
pub(super) fn for_selection(
    catalog: &ReleaseCatalog,
    selection: &RootSelectionV1,
) -> Result<AdditionDefinitions, CatalogError> {
    let binding = selection
        .bindings
        .iter()
        .find(|binding| binding.wire_id == CustomInstruction::WIRE_ID)
        .ok_or_else(|| failure("the selection does not bind the multisig instructions"))?;
    let addition = catalog
        .multisig_registration_compositions
        .get(&binding.implementation)
        .ok_or_else(|| failure("no successor is compiled for the bound multisig bundle"))?;
    if addition.rebinds.get(CustomInstruction::WIRE_ID) != Some(&binding.interface) {
        return Err(failure(
            "the bound multisig interface differs from the compiled predecessor",
        ));
    }
    Ok(addition.clone())
}

/// Whether the root executes multisig registrations under the successor.
pub(crate) fn selected(selection: &RootSelectionV1) -> bool {
    let Ok(catalog) = super::release_catalog() else {
        return false;
    };
    selection.bindings.iter().any(|binding| {
        binding.wire_id == CustomInstruction::WIRE_ID
            && catalog.native_module(&binding.implementation) == Some(MULTISIG_REGISTRATION.module)
    })
}

/// The rejection of a registration anchored at `account` although its specification derives
/// `derived`.
pub(crate) fn foreign_anchor(account: &AccountId, derived: &AccountId) -> String {
    format!(
        "multisig registration must name the identity its specification derives: expected `{derived}`, got `{account}`"
    )
}

#[cfg(test)]
mod tests;
