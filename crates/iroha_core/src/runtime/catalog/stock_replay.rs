//! Bind the replay instruction and move every reader and writer in the same cutover.
use super::*;
use crate::runtime::stock_replay::{MIGRATION, selected};
use iroha_data_model::runtime::{STOCK_REPLAY_WIRE_IDS, definition::RestrictionV1};

#[derive(Clone, Debug, Default)]
pub(super) struct StockReplay {
    pub(super) replacements: BTreeMap<DefinitionId, DefinitionId>,
    pub(super) owners: BTreeMap<DefinitionId, AdditionDefinitions>,
}

fn fail(reason: &str) -> CatalogError {
    CatalogError::Addition {
        module: additions::STOCK_REPLAY.module.into(),
        reason: reason.into(),
    }
}

impl ReleaseCatalog {
    /// Compile after the other families. Their original closures and IDs stay fixed.
    pub(super) fn compile_stock_replay(&mut self) -> Result<(), CatalogError> {
        let Some(addition) = self
            .additions
            .iter()
            .find(|a| a.module == additions::STOCK_REPLAY.module)
        else {
            return Ok(());
        };
        let addition = addition.clone();
        let stock = addition.implementation;
        let source = self.world_storage["world.game_sessions"];
        let target = self.world_storage["world.replay_game_sessions"];
        let DefinitionDescriptorV1::Implementation(mut base) = self.definitions[&stock].clone()
        else {
            return Err(fail("missing Stock implementation"));
        };
        // All native bundles conservatively declare World storage. Replacing only the game
        // binding would strand other readers on the drained table and prevent retirement.
        let candidates: Vec<_> = self
            .definitions
            .iter()
            .filter_map(|(id, desc)| {
                let DefinitionDescriptorV1::Implementation(implementation) = desc else {
                    return None;
                };
                (self
                    .runtime_lifecycle_compositions
                    .contains_key(&implementation.services_profile)
                    && matches!(&implementation.code, ImplementationCodeV1::Native { module, .. }
                        if module != additions::STOCK_REPLAY.module)
                    && [
                        &implementation.reads,
                        &implementation.writes,
                        &implementation.scans,
                    ]
                    .iter()
                    .any(|ids| ids.binary_search(&source).is_ok()))
                .then_some(*id)
            })
            .collect();
        let mut access = build_memo::AccessProjection::cutover(source, target);
        // Bound transient descriptors while retaining one frozen inventory of owners.
        for owners in candidates.chunks(build_memo::PROJECTION_BATCH) {
            let mut projections = Vec::with_capacity(owners.len());
            for id in owners {
                let DefinitionDescriptorV1::Implementation(mut implementation) =
                    self.definitions[id].clone()
                else {
                    unreachable!()
                };
                for ids in [
                    &mut implementation.reads,
                    &mut implementation.writes,
                    &mut implementation.scans,
                ] {
                    // A replacement preserves lists that did not access the old table.
                    if ids.binary_search(&source).is_ok() {
                        *ids = access.project(ids, &mut self.memo);
                    }
                }
                projections.push(DefinitionDescriptorV1::Implementation(implementation));
            }
            let replacements = self.publish_projections(projections)?;
            self.stock
                .replacements
                .extend(owners.iter().copied().zip(replacements));
        }
        self.index_stock_rebindings()?;
        // Preserve profile order without copying the lifecycle additions' interface,
        // storage and rebind maps. The replay code makes no nested calls.
        let families: Vec<_> = self
            .runtime_lifecycle_compositions
            .iter()
            .map(|(&profile, lifecycle)| (profile, lifecycle.implementation))
            .collect();
        base.code = ImplementationCodeV1::Native {
            module: additions::STOCK_REPLAY.module.into(),
            reference_closure: addition_digest(
                additions::STOCK_REPLAY.module,
                &[
                    b"checkpoint",
                    iroha_data_model::game::stock::STOCK_PROFILE_DESCRIPTOR_V1,
                ],
            ),
        };
        base.invokes = DefinitionIds::default();
        let mut by_events = BTreeMap::<DefinitionIds, (AdditionDefinitions, EntrypointV1)>::new();
        for (profile, lifecycle) in families {
            let DefinitionDescriptorV1::Implementation(family) =
                self.definitions[&lifecycle].clone()
            else {
                unreachable!()
            };
            // Only events vary on the two Stock interfaces. Publish them on first
            // use of each exact event list. Each profile still publishes its own
            // implementation with its actual inherited access and permissions.
            let (mut local, entrypoint) = if let Some(held) = by_events.get(&family.events) {
                held.clone()
            } else {
                let mut local = addition.clone();
                for id in local.interfaces.values_mut() {
                    let DefinitionDescriptorV1::Interface(mut interface) =
                        self.definitions[id].clone()
                    else {
                        return Err(fail("missing Stock replay interface"));
                    };
                    interface.events.clone_from(&family.events);
                    *id = self.publish(DefinitionDescriptorV1::Interface(interface))?;
                }
                let entrypoint = EntrypointV1::Instructions(sorted(
                    local.interfaces.values().copied().collect(),
                ));
                by_events.insert(family.events.clone(), (local.clone(), entrypoint.clone()));
                (local, entrypoint)
            };
            let mut implementation = base.clone();
            implementation.events = family.events;
            implementation.entrypoint = entrypoint;
            implementation.services_profile = profile;
            for (ids, inherited) in [
                (&mut implementation.reads, &family.reads),
                (&mut implementation.writes, &family.writes),
                (&mut implementation.scans, &family.scans),
            ] {
                // The new replay owner always needs the target, even when it
                // inherits a list without the source table.
                *ids = access.project(inherited, &mut self.memo);
            }
            implementation.permissions = family.permissions;
            implementation.parameters = family.parameters;
            local.implementation =
                self.publish(DefinitionDescriptorV1::Implementation(implementation))?;
            self.stock.owners.insert(profile, local);
        }
        Ok(())
    }

    pub(super) fn stock_cutover(
        &self,
        successor: &mut RootSelectionV1,
        transitions: &mut Vec<SelectionTransitionV1>,
        published: &impl DefinitionLookup,
    ) -> Result<Vec<DefinitionDescriptorV1>, CatalogError> {
        if selected(successor) {
            return Err(fail("Stock replay has already cut over"));
        }
        let owner = self
            .stock
            .owners
            .get(&successor.services_profile)
            .ok_or_else(|| fail("no Stock replay owner for this services profile"))?;
        let new = || {
            owner
                .interfaces
                .values()
                .copied()
                .chain([owner.implementation])
        };
        let mut added: Vec<_> = new().collect();
        for id in &mut successor.active {
            if let Some(replacement) = self.stock.replacements.get(id) {
                if successor
                    .restrictions
                    .iter()
                    .any(|entry| entry.definition == *id)
                {
                    return Err(fail(
                        "resolve implementation restrictions before Stock cutover",
                    ));
                }
                transitions.push(SelectionTransitionV1::Restrict {
                    definition: *id,
                    restriction: RestrictionKindV1::Disabled,
                });
                transitions.push(SelectionTransitionV1::Deactivate(*id));
                added.push(*replacement);
                *id = *replacement;
            }
        }
        let added: Vec<DefinitionId> = sorted(added);
        transitions.extend(added.iter().copied().map(SelectionTransitionV1::Activate));
        successor.active.extend(new());
        successor.active.sort_unstable();
        for binding in &mut successor.bindings {
            if let Some(replacement) = self.stock.replacements.get(&binding.implementation) {
                binding.implementation = *replacement;
                transitions.push(SelectionTransitionV1::Bind(binding.clone()));
            }
        }
        for (&wire, &interface) in &owner.interfaces {
            let binding = BindingV1 {
                wire_id: wire.into(),
                interface,
                implementation: owner.implementation,
            };
            transitions.push(SelectionTransitionV1::Bind(binding.clone()));
            successor.bindings.push(binding);
        }
        successor.bindings.sort_by(|a, b| a.wire_id.cmp(&b.wire_id));
        Ok(added
            .into_iter()
            .filter(|id| published.definition(id).is_none())
            .map(|id| self.definitions[&id].clone())
            .collect())
    }

    /// Reject mismatched layouts even for hand-built proposals and imported selections.
    pub(crate) fn unsupported_stock(&self, selection: &RootSelectionV1) -> Option<DefinitionId> {
        self.additions
            .iter()
            .find(|a| a.module == additions::STOCK_REPLAY.module)?;
        let source = self.world_storage["world.game_sessions"];
        let target = self.world_storage["world.replay_game_sessions"];
        let installed = |id| selection.installed_storage.binary_search(&id).is_ok();
        let selected = selected(selection);
        let migration = self
            .migration_definition(MIGRATION, selection)
            .ok()
            .map(|(id, _)| id)
            .filter(|id| selection.active.binary_search(id).is_ok());
        let cut = migration.is_some_and(|id| {
            selection.restrictions.iter().any(|entry| {
                entry.definition == id
                    && matches!(entry.restriction, RestrictionV1::CompletionOnly(_))
            })
        });
        if (installed(target) && !self.stock.owners.contains_key(&selection.services_profile))
            || installed(target) != (selected || migration.is_some())
            || (installed(source) && selected != cut)
            || (!installed(source) && installed(target) && (!selected || migration.is_some()))
        {
            return Some(target);
        }
        let owner = self.stock.owners.get(&selection.services_profile);
        for wire in STOCK_REPLAY_WIRE_IDS {
            let binding = selection.bindings.iter().find(|b| b.wire_id == wire);
            if binding.is_some() != selected
                || binding.is_some_and(|b| {
                    !owner.is_some_and(|expected| {
                        b.implementation == expected.implementation
                            && expected.interfaces.get(wire) == Some(&b.interface)
                    })
                })
            {
                return Some(target);
            }
        }
        selection.active.iter().copied().find(|id| {
            let Some(DefinitionDescriptorV1::Implementation(imp)) = self.definitions.get(id) else {
                return false;
            };
            let forbidden = if selected { source } else { target };
            [&imp.reads, &imp.writes, &imp.scans]
                .iter()
                .any(|ids| ids.binary_search(&forbidden).is_ok())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_owners_keep_their_family_events_and_exact_entrypoints() {
        let catalog = release_catalog().unwrap();
        let code = ImplementationCodeV1::Native {
            module: additions::STOCK_REPLAY.module.into(),
            reference_closure: addition_digest(
                additions::STOCK_REPLAY.module,
                &[
                    b"checkpoint",
                    iroha_data_model::game::stock::STOCK_PROFILE_DESCRIPTOR_V1,
                ],
            ),
        };
        let mut by_events = BTreeMap::new();
        for (profile, lifecycle) in &catalog.runtime_lifecycle_compositions {
            let local = &catalog.stock.owners[profile];
            let DefinitionDescriptorV1::Implementation(family) =
                &catalog.definitions[&lifecycle.implementation]
            else {
                panic!("expected a lifecycle implementation")
            };
            let DefinitionDescriptorV1::Implementation(owner) =
                &catalog.definitions[&local.implementation]
            else {
                panic!("expected a Stock implementation")
            };
            assert_eq!(owner.code, code);
            assert!(owner.invokes.is_empty());
            assert_eq!(owner.services_profile, *profile);
            assert_eq!(owner.permissions, family.permissions);
            assert_eq!(owner.parameters, family.parameters);
            assert_eq!(owner.events, family.events);
            let slots = by_events.entry(&family.events).or_insert(&local.interfaces);
            assert_eq!(*slots, &local.interfaces);
            for wire in STOCK_REPLAY_WIRE_IDS {
                let DefinitionDescriptorV1::Interface(interface) =
                    &catalog.definitions[&local.interfaces[wire]]
                else {
                    panic!("expected a Stock interface")
                };
                assert_eq!(interface.wire_id, wire);
                assert_eq!(interface.events, family.events);
            }
            assert_eq!(
                owner.entrypoint,
                EntrypointV1::Instructions(sorted(local.interfaces.values().copied().collect()))
            );
        }
        assert!(by_events.len() < catalog.stock.owners.len());
    }

    #[test]
    fn stock_access_projection_shares_only_equal_lists_within_one_cutover() {
        let id = |tag| DefinitionId([tag; 32]);
        let mut access = build_memo::AccessProjection::cutover(id(2), id(4));
        let mut memo = build_memo::BuildMemo::default();
        let mut expected: DefinitionIds = vec![id(1), id(3), id(4)].into();
        memo.share(&mut expected);
        let mut memo = Some(memo);
        let mut project = |ids: &DefinitionIds| access.project(ids, &mut memo);
        let original: DefinitionIds = vec![id(1), id(2), id(3)].into();
        let first = project(&original);
        assert_eq!(first, vec![id(1), id(3), id(4)]);
        assert!(first.shares_storage_with(&expected));
        assert_eq!(original, vec![id(1), id(2), id(3)]);
        assert!(first.shares_storage_with(&project(&original.to_vec().into())));
        assert_eq!(project(&vec![id(2), id(4)].into()), vec![id(4)]);
        assert_eq!(project(&DefinitionIds::default()), vec![id(4)]);
        assert_eq!(project(&vec![id(5)].into()), vec![id(4), id(5)]);
        let mut other = build_memo::AccessProjection::cutover(id(2), id(0));
        let mut changed = original.clone();
        let projected = other.project(&changed, &mut None);
        assert_eq!(projected, vec![id(0), id(1), id(3)]);
        assert!(projected.shares_storage_with(&other.project(&original, &mut None)));
        changed.push(id(5));
        assert_eq!(project(&changed), vec![id(1), id(3), id(4), id(5)]);
        assert!(first.shares_storage_with(&project(&original)));
        assert_eq!(
            other.project(&changed, &mut None),
            vec![id(0), id(1), id(3), id(5)]
        );
        assert_eq!(projected, vec![id(0), id(1), id(3)]);
    }

    #[test]
    fn stock_replay_and_governed_services_converge_without_reopening_the_old_table() {
        let catalog = release_catalog().unwrap();
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed([7; 32]),
        ));
        let known = &catalog.definitions;
        let activate = |current: &RootSelectionV1, module, height| {
            let change = catalog
                .activation(module, current, known, network, height, [3; 32])
                .unwrap();
            let next = change.apply(current, known).unwrap().selection;
            assert_eq!(catalog.unsupported(&next), None);
            next
        };
        let migrate = |mut current: RootSelectionV1| {
            for (step, height) in [
                (MigrationStep::Start, 10),
                (MigrationStep::CutOver, 20),
                (MigrationStep::Retire, 30),
            ] {
                let change = catalog
                    .migration_step(MIGRATION, step, &current, known, network, height, [3; 32])
                    .unwrap();
                current = change.apply(&current, known).unwrap().selection;
                assert_eq!(catalog.unsupported(&current), None);
            }
            current
        };
        assert!(
            catalog
                .migration_step(
                    MIGRATION,
                    MigrationStep::Start,
                    &catalog.baseline,
                    known,
                    network,
                    1,
                    [3; 32]
                )
                .is_err()
        );
        let lifecycle = activate(&catalog.baseline, additions::RUNTIME_LIFECYCLE.module, 1);
        for module in [
            additions::IVM_C10.module,
            additions::PARLIAMENT_ANONYMOUS.module,
            additions::RUNTIME_RETIREMENT.module,
            additions::NATIVE_AMX_CAPTURE.module,
        ] {
            let before = migrate(activate(&lifecycle, module, 5));
            let after = activate(&migrate(lifecycle.clone()), module, 5);
            assert_eq!(before.id().unwrap(), after.id().unwrap(), "{module}");
            assert!(catalog.supports_lifecycle_bindings(&after));
            assert!(selected(&after));
            assert!(
                !after
                    .installed_storage
                    .contains(&catalog.world_storage["world.game_sessions"])
            );
        }
    }
}
