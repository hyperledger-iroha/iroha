//! Governed successor of native multisig registration (`specs/runtime_upgrades.md`).
//!
//! Under every selection a registration names the ID its policy commits to, or it is refused
//! with `AccountControllerMismatch` before it writes anything; no registration rekeys
//! (`specs/account_id_commitment.md` section 7.3). The successor adds one rule: only the
//! account itself may change the transaction TTL of an existing registration, which any
//! authority may change under the baseline.
//!
//! The successor rebinds `iroha.custom`, the wire ID that carries the multisig instructions. Every
//! other instruction in that envelope keeps its predecessor's rules.

use std::collections::BTreeMap;

use iroha_data_model::{
    isi::CustomInstruction,
    runtime::definition::{
        DefinitionDescriptorV1, DefinitionId, DefinitionIds, EntrypointV1, ImplementationCodeV1,
        RootSelectionV1,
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
fn bundle_interface<'a>(
    catalog: &ReleaseCatalog,
    descriptor: &'a DefinitionDescriptorV1,
    openings: &mut BTreeMap<&'a DefinitionIds, Option<DefinitionId>>,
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
    // The first matching interface (or its absence) depends only on this exact ordered
    // list within the immutable scan. Bundle eligibility is checked for every owner.
    *openings.entry(interfaces).or_insert_with(|| {
        interfaces.iter().copied().find(|id| {
            matches!(
                catalog.definitions.get(id),
                Some(DefinitionDescriptorV1::Interface(interface))
                    if interface.wire_id == CustomInstruction::WIRE_ID
            )
        })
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
    let mut openings = BTreeMap::new();
    let bundles: Vec<(DefinitionId, DefinitionId)> = catalog
        .definitions
        .iter()
        .filter_map(|(id, descriptor)| {
            bundle_interface(catalog, descriptor, &mut openings).map(|interface| (*id, interface))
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
        implementation.entrypoint = EntrypointV1::Instructions(vec![interface].into());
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

#[test]
fn multisig_openings_reuse_only_equal_inherited_lists() {
    let catalog = super::release_catalog().unwrap();
    let mut openings = BTreeMap::new();
    let [baseline, lifecycle, ironwood] = [
        &catalog.baseline,
        &catalog.lifecycle,
        &catalog.ironwood.as_ref().unwrap().selection,
    ]
    .map(|family| {
        let binding = family
            .bindings
            .iter()
            .find(|binding| binding.wire_id == CustomInstruction::WIRE_ID)
            .unwrap();
        let owner = &catalog.definitions[&binding.implementation];
        assert_eq!(
            bundle_interface(catalog, owner, &mut openings),
            Some(binding.interface)
        );
        let addition = &catalog.multisig_registration_compositions[&binding.implementation];
        assert_eq!(
            addition.rebinds[CustomInstruction::WIRE_ID],
            binding.interface
        );
        binding.interface
    });
    assert_eq!(baseline, lifecycle);
    assert_ne!(baseline, ironwood);
    assert_eq!(openings.len(), 2);
}

#[cfg(test)]
mod tests;
