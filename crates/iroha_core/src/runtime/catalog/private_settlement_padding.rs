//! The public capsule class and both predecessor refusals move together. No public
//! projection can reconstruct the class of a retained digest-only policy.

use super::*;
use crate::state::WorldReadOnly;
use additions::PRIVATE_SETTLEMENT_PADDING as ADDITION;
use mv::storage::StorageReadOnly as _;

fn failure(reason: &'static str) -> CatalogError {
    CatalogError::Addition {
        module: ADDITION.module.into(),
        reason: reason.into(),
    }
}

impl ReleaseCatalog {
    /// Compile before and after services composition. Each predecessor supplies its own
    /// immutable event interfaces and access declarations, including on Ironwood.
    pub(super) fn compile_private_settlement_padding(&mut self) -> Result<(), CatalogError> {
        let Some(base) = self
            .additions
            .iter()
            .find(|a| a.module == ADDITION.module)
            .cloned()
        else {
            return Ok(());
        };
        let DefinitionDescriptorV1::Implementation(template) =
            &self.definitions[&base.implementation]
        else {
            return Err(failure("missing pool policy successor"));
        };
        let mut projection = single_rebind::BundleProjection::new(&base, &template.code);
        let owners: Vec<_> = self
            .native_bundles()
            .filter(|id| !self.padding_compositions.contains_key(id))
            .collect();
        for id in owners {
            let addition = projection.publish(self, id, |catalog, interfaces, events| {
                let mut addition = base.clone();
                if single_rebind::bind_first(&catalog.definitions, interfaces, &mut addition)
                    .is_none()
                {
                    return Ok(None);
                }
                for interface in addition.interfaces.values_mut() {
                    let Some(DefinitionDescriptorV1::Interface(mut descriptor)) =
                        catalog.definitions.get(interface).cloned()
                    else {
                        return Err(failure("missing public capsule class interface"));
                    };
                    descriptor.events.clone_from(events);
                    *interface = catalog.publish(DefinitionDescriptorV1::Interface(descriptor))?;
                }
                Ok(Some(addition))
            })?;
            if let Some(addition) = addition {
                self.padding_compositions.insert(id, addition);
            }
        }
        Ok(())
    }

    /// A new selection must replace both actual bindings of the same native owner.
    pub(super) fn padding_for(
        &self,
        current: &RootSelectionV1,
    ) -> Result<&AdditionDefinitions, CatalogError> {
        let owner = current
            .bindings
            .iter()
            .find(|b| b.wire_id == ADDITION.rebinds[0])
            .ok_or_else(|| failure("missing pool policy predecessor"))?
            .implementation;
        let addition = self
            .padding_compositions
            .get(&owner)
            .ok_or_else(|| failure("unrecognized or already replaced pool policy owner"))?;
        if !addition.rebinds.iter().all(|(wire, interface)| {
            current.bindings.iter().any(|b| {
                b.wire_id == *wire && b.interface == *interface && b.implementation == owner
            })
        }) {
            return Err(failure("mixed pool policy predecessors"));
        }
        Ok(addition)
    }
}

/// Whether the selected root requires public capsule classes. Refuse a partial
/// installation even if the particular instruction being executed is bound.
pub(crate) fn private_settlement_padding_enabled(
    selection: &RootSelectionV1,
) -> Result<bool, CatalogError> {
    let catalog = release_catalog()?;
    if !catalog
        .additions
        .iter()
        .any(|a| a.module == ADDITION.module)
    {
        return Ok(false);
    }
    let installed = catalog
        .world_storage
        .get(ADDITION.storage[0].field())
        .is_some_and(|id| selection.installed_storage.binary_search(id).is_ok());
    let binding = |wire: &str| {
        selection
            .bindings
            .binary_search_by(|b| b.wire_id.as_str().cmp(wire))
            .ok()
            .map(|i| &selection.bindings[i])
    };
    if !installed
        && ADDITION
            .instructions
            .iter()
            .all(|wire| binding(wire).is_none())
        && ADDITION.rebinds.iter().all(|wire| {
            binding(wire)
                .is_none_or(|b| catalog.native_module(&b.implementation) != Some(ADDITION.module))
        })
    {
        return Ok(false);
    }
    let owner = binding(ADDITION.instructions[0])
        .ok_or_else(|| failure("missing public capsule class binding"))?
        .implementation;
    let addition = catalog
        .padding_compositions
        .values()
        .find(|a| a.implementation == owner)
        .ok_or_else(|| failure("unrecognized public capsule class owner"))?;
    if !installed
        || selection.active.binary_search(&owner).is_err()
        || !matches!(catalog.definitions.get(&owner), Some(DefinitionDescriptorV1::Implementation(native))
            if native.services_profile == selection.services_profile)
        || !addition
            .interfaces
            .iter()
            .chain(&addition.rebinds)
            .all(|(wire, interface)| {
                selection.active.binary_search(interface).is_ok()
                    && binding(wire)
                        .is_some_and(|b| b.implementation == owner && b.interface == *interface)
            })
    {
        return Err(failure("incomplete public capsule class selection"));
    }
    Ok(true)
}

/// Check again at block start. A registration or policy may have landed after the
/// draft. No local sidecar, external key or unverified digest opening is consulted.
pub(crate) fn check_transition(
    world: &impl WorldReadOnly,
    current: &RootSelectionV1,
    next: &RootSelectionV1,
) -> Result<(), CatalogError> {
    let before = private_settlement_padding_enabled(current)?;
    let after = private_settlement_padding_enabled(next)?;
    if before && !after {
        return Err(failure(
            "cannot remove public capsule classes without a governed successor",
        ));
    }
    if !before && after {
        release_catalog()?.padding_for(current)?;
        if !world.private_settlement_staged_locks().is_empty()
            || !world.private_settlement_governance().is_empty()
            || !world.private_settlement_padding().is_empty()
        {
            return Err(failure(
                "pool policy activation requires an empty predecessor or a verified continuity transition",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{activate_additions_for_testing, draft_addition};
    use crate::state::World;
    use iroha_crypto::{Hash, HashOf};

    fn network() -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([0x37; 32])))
    }

    #[test]
    fn padding_shares_repeated_lists_without_copying_another_owners_access() {
        let mut catalog = ReleaseCatalog::build_from(&[ADDITION]).unwrap();
        let base = catalog.additions[0].clone();
        let DefinitionDescriptorV1::Implementation(mut owner) =
            catalog.definitions[&catalog.baseline.bindings[0].implementation].clone()
        else {
            panic!("native bundle");
        };
        // Without the build memo, only the projection itself can share the widened lists.
        assert!(catalog.memo.is_none());
        let mut predecessors = Vec::new();
        for profile in [
            catalog.baseline.services_profile,
            catalog.lifecycle.services_profile,
        ] {
            owner.services_profile = profile;
            owner.limits.max_effects -= 1;
            owner.entrypoint =
                EntrypointV1::Instructions(sorted(base.rebinds.values().copied().collect()));
            owner.scans.remove(0);
            let id = catalog
                .publish(DefinitionDescriptorV1::Implementation(owner.clone()))
                .unwrap();
            predecessors.push((id, owner.clone()));
        }
        catalog.compile_private_settlement_padding().unwrap();
        let mut successors = Vec::new();
        for (id, mut expected) in predecessors {
            let addition = &catalog.padding_compositions[&id];
            assert_eq!(addition.rebinds, base.rebinds);
            let DefinitionDescriptorV1::Implementation(template) =
                &catalog.definitions[&base.implementation]
            else {
                panic!("declared addition");
            };
            expected.code.clone_from(&template.code);
            expected.entrypoint = EntrypointV1::Instructions(sorted(
                base.rebinds
                    .values()
                    .chain(base.interfaces.values())
                    .copied()
                    .collect(),
            ));
            declare(&mut expected.invokes, base.interfaces.values().copied());
            for access in [
                &mut expected.reads,
                &mut expected.writes,
                &mut expected.scans,
            ] {
                declare(access, base.storage.values().copied());
            }
            let DefinitionDescriptorV1::Implementation(actual) =
                &catalog.definitions[&addition.implementation]
            else {
                panic!("composed addition");
            };
            assert_eq!(actual, &expected);
            successors.push(actual);
        }
        assert!(
            successors[0]
                .reads
                .shares_storage_with(&successors[1].reads)
        );
        assert!(
            successors[0]
                .invokes
                .shares_storage_with(&successors[1].invokes)
        );
        assert_ne!(successors[0].scans, successors[1].scans);
    }

    #[test]
    fn private_settlement_padding_moves_both_policy_writers_and_storage_together() {
        let catalog = release_catalog().unwrap();
        let mut families = vec![catalog.baseline.clone(), catalog.lifecycle.clone()];
        if let Some(ironwood) = &catalog.ironwood {
            let predecessor = ironwood.selection.clone();
            // The combined profile has Ironwood's event family and Time's service
            // dependency. It must already exist in the immutable release catalog.
            families.push(catalog.clone().lifecycle_successor(&predecessor).unwrap());
            families.push(predecessor);
        }
        let activate = |before: &RootSelectionV1, module: &str| {
            catalog
                .activation(module, before, &catalog.definitions, network(), 50, [1; 32])
                .unwrap()
                .apply(before, &catalog.definitions)
                .unwrap()
                .selection
        };
        for before in &families {
            assert!(!private_settlement_padding_enabled(before).unwrap());
            let addition = catalog.padding_for(before).unwrap();
            let after = activate(before, ADDITION.module);
            assert!(private_settlement_padding_enabled(&after).unwrap());
            assert_eq!(catalog.unsupported(&after), None);
            assert_eq!(after.services_profile, before.services_profile);
            assert_eq!(after.kernel, before.kernel);
            assert_eq!(after.commitment_profile, before.commitment_profile);
            assert_eq!(
                after.installed_storage,
                sorted::<Vec<DefinitionId>>(
                    before
                        .installed_storage
                        .iter()
                        .chain(addition.storage.values())
                        .copied()
                        .collect()
                )
            );
            for original in &before.bindings {
                if !ADDITION.rebinds.contains(&original.wire_id.as_str()) {
                    assert!(after.bindings.contains(original), "{}", original.wire_id);
                }
            }
            assert!(catalog.padding_for(&after).is_err());
            assert!(check_transition(&World::default().view(), &after, before).is_err());
            for wire in ADDITION.rebinds.iter().chain(ADDITION.instructions) {
                let mut partial = after.clone();
                if let Some(old) = before.bindings.iter().find(|b| b.wire_id == *wire) {
                    let binding = partial
                        .bindings
                        .iter_mut()
                        .find(|b| b.wire_id == *wire)
                        .unwrap();
                    assert_eq!(old.interface, binding.interface);
                    *binding = old.clone();
                } else {
                    partial.bindings.retain(|b| b.wire_id != *wire);
                }
                assert!(
                    private_settlement_padding_enabled(&partial).is_err(),
                    "{wire}"
                );
            }
            let mut partial = after.clone();
            partial
                .installed_storage
                .clone_from(&before.installed_storage);
            assert!(private_settlement_padding_enabled(&partial).is_err());
            let mut storage_only = before.clone();
            storage_only
                .installed_storage
                .clone_from(&after.installed_storage);
            storage_only.check_closure(&catalog.definitions).unwrap();
            assert!(
                check_transition(&World::default().view(), before, &storage_only).is_err(),
                "storage installation alone is a closed but incomplete transition"
            );
            let mut swapped = after.clone();
            swapped
                .bindings
                .iter_mut()
                .find(|b| b.wire_id == ADDITION.instructions[0])
                .unwrap()
                .interface = addition.interfaces[ADDITION.instructions[1]];
            assert!(private_settlement_padding_enabled(&swapped).is_err());
            let mut mixed = before.clone();
            mixed
                .bindings
                .iter_mut()
                .find(|b| b.wire_id == ADDITION.rebinds[1])
                .unwrap()
                .implementation = addition.implementation;
            assert!(catalog.padding_for(&mixed).is_err());
            assert!(private_settlement_padding_enabled(&mixed).is_err());
            let services = additions::DEFERRED_CONSENT.module;
            let combined = activate(&after, services);
            assert_eq!(
                combined,
                activate(&activate(before, services), ADDITION.module)
            );
            assert!(private_settlement_padding_enabled(&combined).unwrap());
            for selection in [&after, &combined] {
                for wire in ADDITION.rebinds.iter().chain(ADDITION.instructions) {
                    let binding = selection
                        .bindings
                        .iter()
                        .find(|b| b.wire_id == *wire)
                        .unwrap();
                    assert_eq!(
                        catalog.native_module(&binding.implementation),
                        Some(ADDITION.module)
                    );
                }
            }
        }
    }

    #[test]
    fn stock_replay_keeps_exact_padding_owners_in_both_orders() {
        use crate::runtime::{catalog::MigrationStep, stock_replay};

        let catalog = release_catalog().unwrap();
        let activate = |current: &RootSelectionV1, module: &str| {
            catalog
                .activation(
                    module,
                    current,
                    &catalog.definitions,
                    network(),
                    10,
                    [1; 32],
                )
                .unwrap()
                .apply(current, &catalog.definitions)
                .unwrap()
                .selection
        };
        let migrate = |mut current: RootSelectionV1| {
            for (height, step) in [
                (11, MigrationStep::Start),
                (12, MigrationStep::CutOver),
                (13, MigrationStep::Retire),
            ] {
                let change = catalog
                    .migration_step(
                        stock_replay::MIGRATION,
                        step,
                        &current,
                        &catalog.definitions,
                        network(),
                        height,
                        [1; 32],
                    )
                    .unwrap();
                let next = change
                    .apply(&current, &catalog.definitions)
                    .unwrap()
                    .selection;
                check_transition(&World::default().view(), &current, &next).unwrap();
                current = next;
            }
            current
        };
        let root = activate(&catalog.lifecycle, additions::RUNTIME_LIFECYCLE.module);
        let predecessor = catalog.padding_for(&root).unwrap();
        let padding_first = migrate(activate(&root, ADDITION.module));
        let stock_first = migrate(root);
        let successor = catalog.padding_for(&stock_first).unwrap();
        assert_eq!(
            successor.implementation,
            catalog.stock.replacements[&predecessor.implementation]
        );
        assert_eq!(predecessor.interfaces, successor.interfaces);
        assert_eq!(predecessor.rebinds, successor.rebinds);
        assert_eq!(activate(&stock_first, ADDITION.module), padding_first);
        assert!(private_settlement_padding_enabled(&padding_first).unwrap());
        assert_eq!(catalog.unsupported(&padding_first), None);
        let mut wrong = padding_first;
        wrong
            .bindings
            .iter_mut()
            .find(|binding| binding.wire_id == ADDITION.rebinds[0])
            .unwrap()
            .implementation = predecessor.implementation;
        assert!(private_settlement_padding_enabled(&wrong).is_err());
    }

    #[test]
    fn private_settlement_padding_inherits_the_replaced_owners_restriction() {
        use iroha_data_model::runtime::definition::RestrictionV1;

        let catalog = release_catalog().unwrap();
        let mut before = catalog.baseline.clone();
        let previous = before
            .bindings
            .iter()
            .find(|b| b.wire_id == ADDITION.rebinds[0])
            .unwrap()
            .implementation;
        before.restrictions.push(RestrictionEntryV1 {
            definition: previous,
            restriction: RestrictionV1::AdmissionClosed(20),
        });
        let draft = |height| {
            catalog.activation(
                ADDITION.module,
                &before,
                &catalog.definitions,
                network(),
                height,
                [1; 32],
            )
        };
        assert!(draft(19).is_err());
        let after = draft(50)
            .unwrap()
            .apply(&before, &catalog.definitions)
            .unwrap()
            .selection;
        assert!(after.restrictions.contains(&RestrictionEntryV1 {
            definition: catalog.padding_for(&before).unwrap().implementation,
            restriction: RestrictionV1::AdmissionClosed(50),
        }));
    }

    #[test]
    fn private_settlement_padding_refuses_retained_policies_and_outstanding_registration() {
        use crate::private_settlement::global_state::tests::{
            finalized_world_fixture, prepared_world_fixture,
        };
        for fixture in [prepared_world_fixture, finalized_world_fixture] {
            let world = fixture();
            let before = world.runtime_selection.view().get().clone();
            assert!(
                draft_addition(&world.view(), network(), ADDITION.module, 150, [1; 32]).is_err()
            );
            assert!(activate_additions_for_testing(&world, ADDITION.module).is_err());
            assert_eq!(world.runtime_selection.view().get(), &before);
            assert!(world.private_settlement_padding.view().is_empty());
        }
        // A prepared fixture also has governance. Isolate its outstanding
        // registration so the retained-policy refusal cannot mask this check.
        let mut locks = prepared_world_fixture();
        locks.private_settlement_governance = Default::default();
        assert!(!locks.private_settlement_staged_locks.view().is_empty());
        assert!(draft_addition(&locks.view(), network(), ADDITION.module, 150, [1; 32]).is_err());
        let world = World::default();
        let change =
            draft_addition(&world.view(), network(), ADDITION.module, 150, [1; 32]).unwrap();
        for _ in 0..2 {
            activate_additions_for_testing(&world, ADDITION.module).unwrap();
            assert_eq!(
                world.runtime_selection.view().get().id().unwrap(),
                change.successor
            );
        }
    }
}
