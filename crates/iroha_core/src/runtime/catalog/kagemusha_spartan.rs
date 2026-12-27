//! Bind the Spartan reserve guard to the exact existing native KAGEMUSHA ledger owner.
use super::*;
use iroha_data_model::isi::kagemusha_wallet::KagemushaWalletLedgerV1;

fn failure(reason: &str) -> CatalogError {
    CatalogError::Addition {
        module: additions::KAGEMUSHA_SPARTAN.module.into(),
        reason: reason.into(),
    }
}

impl ReleaseCatalog {
    pub(super) fn compile_kagemusha_spartan(&mut self) -> Result<(), CatalogError> {
        let Some(addition) = self
            .additions
            .iter()
            .find(|a| a.module == additions::KAGEMUSHA_SPARTAN.module)
        else {
            return Ok(());
        };
        let addition = addition.clone();
        let wire = KagemushaWalletLedgerV1::WIRE_ID;
        let compiled_ledger = addition.rebinds[wire];
        let baseline = self
            .baseline
            .bindings
            .iter()
            .find(|b| b.wire_id == wire)
            .ok_or_else(|| failure("missing baseline ledger"))?
            .implementation;
        let Some(DefinitionDescriptorV1::Implementation(template)) =
            self.definitions.get(&addition.implementation).cloned()
        else {
            return Err(failure("missing compiled Spartan implementation"));
        };
        // Ironwood republishes foundation interfaces under distinct definition IDs.
        let mut ledger_interfaces = vec![compiled_ledger];
        if let Some(ironwood) = &self.ironwood {
            let binding = ironwood
                .selection
                .bindings
                .iter()
                .find(|b| b.wire_id == wire)
                .ok_or_else(|| failure("missing Ironwood ledger"))?;
            ledger_interfaces.push(binding.interface);
        }
        let owners: Vec<_> = self
            .definitions
            .iter()
            .filter_map(|(id, descriptor)| {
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
                let EntrypointV1::Instructions(ref interfaces) = implementation.entrypoint else {
                    return None;
                };
                let ledger = ledger_interfaces
                    .iter()
                    .copied()
                    .find(|interface| interfaces.binary_search(interface).is_ok())?;
                Some((*id, ledger))
            })
            .collect();
        // The compiled owners share dependencies across service profiles.
        // Keep exact ordered inputs as the key. Ironwood can supply interfaces
        // in wire order, so even the first list must be sorted on a miss.
        let mut unions = BTreeMap::<(DefinitionIds, DefinitionIds), DefinitionIds>::new();
        for (id, ledger) in owners {
            let mut composed = addition.clone();
            composed.rebinds.insert(wire, ledger);
            if id != baseline {
                let Some(DefinitionDescriptorV1::Implementation(predecessor)) =
                    self.definitions.get(&id).cloned()
                else {
                    return Err(failure("missing compiled ledger owner"));
                };
                let mut successor = template.clone();
                successor.code = ImplementationCodeV1::Native {
                    module: additions::KAGEMUSHA_SPARTAN.module.into(),
                    reference_closure: addition_digest(
                        additions::KAGEMUSHA_SPARTAN.module,
                        &[b"ledger-predecessor", &id.0],
                    ),
                };
                successor.services_profile = predecessor.services_profile;
                successor.host_profile = predecessor.host_profile;
                successor.limits = predecessor.limits;
                if ledger != compiled_ledger {
                    // Ironwood republishes the ledger's event and replaces foundation storage.
                    // The new handlers must use those same dependencies.
                    let Some(DefinitionDescriptorV1::Interface(interface)) =
                        self.definitions.get(&ledger)
                    else {
                        return Err(failure("missing Ironwood ledger interface"));
                    };
                    let ledger_events = interface.events.clone();
                    for interface in composed.interfaces.values_mut() {
                        let Some(DefinitionDescriptorV1::Interface(mut descriptor)) =
                            self.definitions.get(&*interface).cloned()
                        else {
                            return Err(failure("missing compiled Spartan interface"));
                        };
                        descriptor.events.clone_from(&ledger_events);
                        *interface = self.publish(DefinitionDescriptorV1::Interface(descriptor))?;
                    }
                    successor.entrypoint = EntrypointV1::Instructions(sorted(
                        composed
                            .interfaces
                            .values()
                            .copied()
                            .chain([ledger])
                            .collect(),
                    ));
                    let storage: DefinitionIds = composed.storage.values().copied().collect();
                    successor.reads.clone_from(&storage);
                    successor.writes.clone_from(&storage);
                    successor.scans = storage;
                    successor.permissions.clear();
                    successor.events.clear();
                    successor.parameters.clear();
                    successor.invokes = composed.interfaces.values().copied().collect();
                }
                for (target, source) in [
                    (&mut successor.reads, predecessor.reads),
                    (&mut successor.writes, predecessor.writes),
                    (&mut successor.scans, predecessor.scans),
                    (&mut successor.permissions, predecessor.permissions),
                    (&mut successor.events, predecessor.events),
                    (&mut successor.parameters, predecessor.parameters),
                    (&mut successor.invokes, predecessor.invokes),
                ] {
                    *target = unions
                        .entry((target.clone(), source))
                        .or_insert_with_key(|(left, right)| {
                            let mut ids: Vec<_> = left.iter().chain(right).copied().collect();
                            ids.sort_unstable();
                            ids.dedup();
                            ids.into()
                        })
                        .clone();
                }
                composed.implementation =
                    self.publish(DefinitionDescriptorV1::Implementation(successor))?;
            }
            self.spartan_predecessors.insert(id, composed);
        }
        Ok(())
    }

    /// These additions rebind existing interfaces on a specific predecessor. Stock
    /// moves both sides of each association to the successor table. Keep the original
    /// pairs for prior selections and preserve the exact interfaces in both orders.
    pub(super) fn index_stock_rebindings(&mut self) -> Result<(), CatalogError> {
        for index in [
            &mut self.spartan_predecessors,
            &mut self.padding_compositions,
        ] {
            let mut projected = BTreeMap::new();
            for (predecessor, addition) in index.iter() {
                let Some(&owner) = self.stock.replacements.get(predecessor) else {
                    continue;
                };
                let Some(&implementation) = self.stock.replacements.get(&addition.implementation)
                else {
                    return Err(CatalogError::Addition {
                        module: addition.module.into(),
                        reason: "missing Stock replacement for a rebound owner".into(),
                    });
                };
                let mut successor = addition.clone();
                successor.implementation = implementation;
                if index.contains_key(&owner) || projected.insert(owner, successor).is_some() {
                    return Err(CatalogError::Addition {
                        module: addition.module.into(),
                        reason: "ambiguous Stock predecessor for a rebound owner".into(),
                    });
                }
            }
            index.extend(projected);
        }
        Ok(())
    }

    /// The compiled composition whose native owner is `implementation`.
    pub(crate) fn spartan_composition(
        &self,
        implementation: &DefinitionId,
    ) -> Option<&AdditionDefinitions> {
        self.spartan_predecessors
            .values()
            .find(|composed| composed.implementation == *implementation)
    }

    /// The existing verifier may move only to its compiled storage replacement
    /// at the Stock migration's cutover. Installed programs retain their owner.
    pub(crate) fn stock_spartan_successor(
        &self,
        predecessor: DefinitionId,
        current: &RootSelectionV1,
        next: &RootSelectionV1,
    ) -> Option<DefinitionId> {
        use crate::runtime::stock_replay::{MIGRATION, selected};

        let (migration, _) = self.migration_definition(MIGRATION, current).ok()?;
        if selected(current)
            || !selected(next)
            || current.services_profile != next.services_profile
            || current.active.binary_search(&migration).is_err()
            || next.active.binary_search(&migration).is_err()
            || self.unsupported_stock(current).is_some()
            || self.unsupported_stock(next).is_some()
        {
            return None;
        }
        self.stock.replacements.get(&predecessor).copied()
    }

    /// Resolve the compiled successor of the ledger interface and owner bound by this selection.
    pub(crate) fn spartan_for_selection(
        &self,
        current: &RootSelectionV1,
    ) -> Result<&AdditionDefinitions, CatalogError> {
        let predecessor = current
            .bindings
            .iter()
            .find(|b| b.wire_id == KagemushaWalletLedgerV1::WIRE_ID)
            .ok_or_else(|| failure("no currently bound native KAGEMUSHA ledger"))?;
        let composed = self
            .spartan_predecessors
            .get(&predecessor.implementation)
            .ok_or_else(|| {
                failure("KAGEMUSHA ledger predecessor is not supported by this release")
            })?;
        if composed.rebinds.get(KagemushaWalletLedgerV1::WIRE_ID) != Some(&predecessor.interface) {
            return Err(failure(
                "KAGEMUSHA ledger predecessor answers another interface",
            ));
        }
        Ok(composed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spartan_lifecycle_keeps_the_exact_union_for_each_access_mode() {
        let catalog = release_catalog().unwrap();
        let before = &catalog.lifecycle;
        let owner = before
            .bindings
            .iter()
            .find(|b| b.wire_id == KagemushaWalletLedgerV1::WIRE_ID)
            .unwrap()
            .implementation;
        let base = catalog.spartan_for_selection(&catalog.baseline).unwrap();
        let composed = catalog.spartan_for_selection(before).unwrap();
        let implementation = |id: DefinitionId| {
            let DefinitionDescriptorV1::Implementation(value) = &catalog.definitions[&id] else {
                panic!("expected a native implementation");
            };
            value
        };
        let template = implementation(base.implementation);
        let predecessor = implementation(owner);
        let successor = implementation(composed.implementation);
        assert_ne!(base.implementation, composed.implementation);
        assert_eq!(successor.services_profile, before.services_profile);
        for (left, right, actual) in [
            (&template.reads, &predecessor.reads, &successor.reads),
            (&template.writes, &predecessor.writes, &successor.writes),
            (&template.scans, &predecessor.scans, &successor.scans),
            (
                &template.permissions,
                &predecessor.permissions,
                &successor.permissions,
            ),
            (&template.events, &predecessor.events, &successor.events),
            (
                &template.parameters,
                &predecessor.parameters,
                &successor.parameters,
            ),
            (&template.invokes, &predecessor.invokes, &successor.invokes),
        ] {
            let expected: BTreeSet<_> = left.iter().chain(right).copied().collect();
            assert!(actual.iter().copied().eq(expected));
        }
    }
}
