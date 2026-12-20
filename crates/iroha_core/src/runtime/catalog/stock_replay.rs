//! Bind the replay instruction and move every reader and writer in the same cutover.
use super::*;
use crate::runtime::stock_replay::{MIGRATION, selected};
use iroha_data_model::{isi::game::CommitStockCheckpointV1, runtime::definition::RestrictionV1};

#[derive(Clone, Debug, Default)]
pub(super) struct StockReplay {
    pub(super) replacements: BTreeMap<DefinitionId, DefinitionId>,
    pub(super) owners: BTreeMap<DefinitionId, BindingV1>,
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
        let stock = addition.implementation;
        let wire = CommitStockCheckpointV1::WIRE_ID;
        let DefinitionDescriptorV1::Interface(interface) =
            self.definitions[&addition.interfaces[wire]].clone()
        else {
            return Err(fail("missing Stock replay interface"));
        };
        let source = self.world_storage["world.game_sessions"];
        let target = self.world_storage["world.replay_game_sessions"];
        let DefinitionDescriptorV1::Implementation(base) = self.definitions[&stock].clone() else {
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
                    && self
                        .native_module(id)
                        .is_some_and(|name| name != additions::STOCK_REPLAY.module)
                    && [
                        &implementation.reads,
                        &implementation.writes,
                        &implementation.scans,
                    ]
                    .iter()
                    .any(|ids| ids.contains(&source)))
                .then_some(*id)
            })
            .collect();
        for id in candidates {
            let DefinitionDescriptorV1::Implementation(mut implementation) =
                self.definitions[&id].clone()
            else {
                unreachable!()
            };
            for ids in [
                &mut implementation.reads,
                &mut implementation.writes,
                &mut implementation.scans,
            ] {
                if let Ok(i) = ids.binary_search(&source) {
                    ids[i] = target;
                    ids.sort_unstable();
                    ids.dedup();
                }
            }
            let replacement =
                self.publish(DefinitionDescriptorV1::Implementation(implementation))?;
            self.stock.replacements.insert(id, replacement);
        }
        for (profile, lifecycle) in self.runtime_lifecycle_compositions.clone() {
            let DefinitionDescriptorV1::Implementation(family) =
                self.definitions[&lifecycle.implementation].clone()
            else {
                unreachable!()
            };
            // C10 and other execution services have their own immutable event schemas.
            let mut local = interface.clone();
            local.events.clone_from(&family.events);
            let interface = self.publish(DefinitionDescriptorV1::Interface(local))?;
            let mut implementation = base.clone();
            implementation.events.clone_from(&family.events);
            implementation.entrypoint = EntrypointV1::Instructions(vec![interface]);
            implementation.services_profile = profile;
            implementation.code = ImplementationCodeV1::Native {
                module: additions::STOCK_REPLAY.module.into(),
                reference_closure: addition_digest(
                    additions::STOCK_REPLAY.module,
                    &[
                        b"checkpoint",
                        iroha_data_model::game::stock::STOCK_PROFILE_DESCRIPTOR_V1,
                    ],
                ),
            };
            // No nested instruction calls. Inherit the family's actual World identities.
            implementation.invokes.clear();
            for (ids, inherited) in [
                (&mut implementation.reads, &family.reads),
                (&mut implementation.writes, &family.writes),
                (&mut implementation.scans, &family.scans),
            ] {
                *ids = sorted(
                    inherited
                        .iter()
                        .copied()
                        .filter(|id| *id != source)
                        .chain([target])
                        .collect(),
                );
            }
            implementation.permissions.clone_from(&family.permissions);
            implementation.parameters.clone_from(&family.parameters);
            let owner = self.publish(DefinitionDescriptorV1::Implementation(implementation))?;
            self.stock.owners.insert(
                profile,
                BindingV1 {
                    wire_id: wire.into(),
                    interface,
                    implementation: owner,
                },
            );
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
        let binding = self
            .stock
            .owners
            .get(&successor.services_profile)
            .cloned()
            .ok_or_else(|| fail("no Stock checkpoint owner for this services profile"))?;
        let owner = binding.implementation;
        let interface = binding.interface;
        let mut added = vec![interface, owner];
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
        let added = sorted(added);
        transitions.extend(added.iter().copied().map(SelectionTransitionV1::Activate));
        successor.active.extend([interface, owner]);
        successor.active.sort_unstable();
        for binding in &mut successor.bindings {
            if let Some(replacement) = self.stock.replacements.get(&binding.implementation) {
                binding.implementation = *replacement;
                transitions.push(SelectionTransitionV1::Bind(binding.clone()));
            }
        }
        transitions.push(SelectionTransitionV1::Bind(binding.clone()));
        successor.bindings.push(binding);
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
        if installed(target) != (selected || migration.is_some())
            || (installed(source) && selected != cut)
            || (!installed(source) && installed(target) && (!selected || migration.is_some()))
        {
            return Some(target);
        }
        let owner = self.stock.owners.get(&selection.services_profile);
        if selected && !owner.is_some_and(|binding| selection.bindings.contains(binding)) {
            return Some(target);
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
