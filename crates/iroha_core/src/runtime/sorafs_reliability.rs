//! Atomic, governed SoraFS behavior upgrade over existing immutable interfaces.
//!
//! Each native predecessor keeps its exact dependency closure. No node configuration,
//! wall clock or data-layout guess participates in dispatch.

mod captures;

use iroha_data_model::runtime::definition::{
    DefinitionDescriptorV1, EntrypointV1, ImplementationCodeV1, RootSelectionV1,
};

use super::catalog::{
    AdditionDefinitions, BASELINE_MODULE, CatalogError, LIFECYCLE_MODULE, ReleaseCatalog,
    additions::SORAFS_RELIABILITY as ADDITION,
};

fn failure(reason: &str) -> CatalogError {
    CatalogError::Addition {
        module: ADDITION.module.into(),
        reason: reason.into(),
    }
}

pub(super) fn compile(catalog: &mut ReleaseCatalog) -> Result<(), CatalogError> {
    let Some(base) = catalog
        .additions
        .iter()
        .find(|a| a.module == ADDITION.module)
        .cloned()
    else {
        return Ok(());
    };
    let Some(DefinitionDescriptorV1::Implementation(declared)) =
        catalog.definitions.get(&base.implementation)
    else {
        return Err(failure("missing SoraFS reliability implementation"));
    };
    let code = declared.code.clone();
    let mut compiled = Vec::new();
    for (id, descriptor) in &catalog.definitions {
        let DefinitionDescriptorV1::Implementation(owner) = descriptor else {
            continue;
        };
        let ImplementationCodeV1::Native { module, .. } = &owner.code else {
            continue;
        };
        if !matches!(
            module.as_str(),
            BASELINE_MODULE | LIFECYCLE_MODULE | "iroha.ironwood.v1"
        ) || catalog.sorafs_reliability_compositions.contains_key(id)
        {
            continue;
        }
        let EntrypointV1::Instructions(interfaces) = &owner.entrypoint else {
            continue;
        };
        let mut addition = base.clone();
        addition.rebinds.clear();
        for interface in interfaces {
            if let Some(DefinitionDescriptorV1::Interface(value)) =
                catalog.definitions.get(interface)
                && let Some(&wire) = ADDITION.rebinds.iter().find(|w| **w == value.wire_id)
            {
                addition.rebinds.insert(wire, *interface);
            }
        }
        if addition.rebinds.len() != ADDITION.rebinds.len() {
            continue;
        }
        let mut entrypoints: Vec<_> = addition.rebinds.values().copied().collect();
        entrypoints.sort_unstable();
        let mut successor = owner.clone();
        successor.code = code.clone();
        successor.entrypoint = EntrypointV1::Instructions(entrypoints.into());
        compiled.push((*id, addition, successor));
    }
    for (id, mut addition, successor) in compiled {
        addition.implementation =
            catalog.publish(DefinitionDescriptorV1::Implementation(successor))?;
        catalog.sorafs_reliability_compositions.insert(id, addition);
    }
    Ok(())
}

pub(super) fn for_selection(
    catalog: &ReleaseCatalog,
    current: &RootSelectionV1,
) -> Result<AdditionDefinitions, CatalogError> {
    let owner = current
        .bindings
        .iter()
        .find(|b| b.wire_id == ADDITION.rebinds[0])
        .ok_or_else(|| failure("missing SoraFS predecessor"))?
        .implementation;
    let successor = catalog
        .sorafs_reliability_compositions
        .get(&owner)
        .ok_or_else(|| failure("unsupported or already selected SoraFS predecessor"))?;
    for (wire, interface) in &successor.rebinds {
        if !current
            .bindings
            .iter()
            .any(|b| b.wire_id == *wire && b.interface == *interface && b.implementation == owner)
        {
            return Err(failure(
                "SoraFS predecessor bindings do not form one native bundle",
            ));
        }
    }
    Ok(successor.clone())
}

/// Does this root select the complete reliability bundle?
///
/// # Errors
/// Returns an error for an unbuildable catalog or a partial or mixed successor selection.
pub fn sorafs_reliability_enabled(selection: &RootSelectionV1) -> Result<bool, CatalogError> {
    let catalog = super::release_catalog()?;
    let mut count = 0;
    let mut owner = None;
    for wire in ADDITION.rebinds {
        if let Ok(index) = selection
            .bindings
            .binary_search_by(|b| b.wire_id.as_str().cmp(wire))
        {
            let binding = &selection.bindings[index];
            if catalog.native_module(&binding.implementation) == Some(ADDITION.module) {
                if owner.is_some_and(|id| id != binding.implementation) {
                    return Err(failure("mixed SoraFS reliability owners"));
                }
                owner = Some(binding.implementation);
                count += 1;
            }
        }
    }
    if count != 0 && count != ADDITION.rebinds.len() {
        return Err(failure("partial SoraFS reliability selection"));
    }
    Ok(count != 0)
}

pub(super) fn check_transition(
    world: &impl crate::state::WorldReadOnly,
    current: &RootSelectionV1,
    next: &RootSelectionV1,
    now_ms: u64,
) -> Result<crate::smartcontracts::isi::sorafs::reliability::Index, String> {
    let before = sorafs_reliability_enabled(current).map_err(|e| e.to_string())?;
    let after = sorafs_reliability_enabled(next).map_err(|e| e.to_string())?;
    if before && !after {
        return Err("cannot remove SoraFS reliability rules without a governed successor".into());
    }
    if !before && after {
        captures::ensure_drained(world, next, now_ms)?;
        crate::smartcontracts::isi::sorafs_orderbook::ensure_settlement_drained(world)?;
        return crate::smartcontracts::isi::sorafs::reliability::prepare_activation(world);
    }
    Ok(Default::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_atomic_activation_selects_reliability() {
        let catalog = super::super::release_catalog().unwrap();
        let before = &catalog.baseline;
        assert!(!sorafs_reliability_enabled(before).unwrap());
        let addition = for_selection(catalog, before).unwrap();
        let mut partial = before.clone();
        for (i, binding) in partial
            .bindings
            .iter_mut()
            .filter(|b| addition.rebinds.contains_key(b.wire_id.as_str()))
            .enumerate()
        {
            binding.implementation = addition.implementation;
            if i == 0 {
                break;
            }
        }
        assert!(sorafs_reliability_enabled(&partial).is_err());
        assert!(for_selection(catalog, &partial).is_err());
        let world = crate::state::World::default();
        super::super::activate_additions_for_testing(&world, ADDITION.module).unwrap();
        let after = world.runtime_selection.view();
        assert!(sorafs_reliability_enabled(after.get()).unwrap());
        assert!(for_selection(catalog, after.get()).is_err());
        assert!(check_transition(&world.view(), after.get(), before, 0).is_err());
    }
}
