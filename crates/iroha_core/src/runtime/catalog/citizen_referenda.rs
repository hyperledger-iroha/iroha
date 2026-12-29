//! The governed module of referenda that citizens create (`specs/governance_pipeline.md`).
//!
//! The addition answers both public ballot instructions of its predecessor and adds the creation
//! of a citizen referendum. Its handlers keep the baseline rules for every other selector, so a
//! root can select it while other referenda are open.

use super::*;
use additions::{CITIZEN_REFERENDA, CITIZEN_REFERENDA_KEYLESS};
use iroha_config::profile::{KeylessRole, ProfileId, keyless_role_account};
use iroha_data_model::account::AccountId;

fn failure(reason: &'static str) -> CatalogError {
    CatalogError::Addition {
        module: CITIZEN_REFERENDA.module.into(),
        reason: reason.into(),
    }
}

impl ReleaseCatalog {
    /// Compose the addition over every native bundle that answers both public ballot instructions.
    ///
    /// Each composition keeps its predecessor's interfaces, events, services and access
    /// declarations. It adds the creation interface and the two tables. It runs before and after
    /// the service compositions, so both activation orders reach the same implementation.
    pub(super) fn compile_citizen_referenda(&mut self) -> Result<(), CatalogError> {
        self.compile_referendum_module(CITIZEN_REFERENDA.module)?;
        self.compile_referendum_module(CITIZEN_REFERENDA_KEYLESS.module)
    }

    fn compile_referendum_module(&mut self, module: &'static str) -> Result<(), CatalogError> {
        let Some(base) = self
            .additions
            .iter()
            .find(|addition| addition.module == module)
            .cloned()
        else {
            return Ok(());
        };
        let Some(DefinitionDescriptorV1::Implementation(declared)) =
            self.definitions.get(&base.implementation)
        else {
            return Err(failure("the citizen referendum implementation is absent"));
        };
        let code = declared.code.clone();
        let predecessors: Vec<_> = self
            .definitions
            .keys()
            .filter(|id| {
                !self
                    .citizen_referendum_compositions
                    .contains_key(&(module, **id))
                    && matches!(
                        self.native_module(id),
                        Some(BASELINE_MODULE | LIFECYCLE_MODULE | "iroha.ironwood.v1")
                    )
            })
            .copied()
            .collect();
        for id in predecessors {
            let Some(DefinitionDescriptorV1::Implementation(owner)) = self.definitions.get(&id)
            else {
                continue;
            };
            let EntrypointV1::Instructions(interfaces) = &owner.entrypoint else {
                continue;
            };
            let mut successor = owner.clone();
            let mut addition = base.clone();
            addition.rebinds.clear();
            for interface in interfaces {
                if let Some(DefinitionDescriptorV1::Interface(value)) =
                    self.definitions.get(interface)
                    && let Some(&wire) = CITIZEN_REFERENDA
                        .rebinds
                        .iter()
                        .find(|wire| **wire == value.wire_id)
                {
                    addition.rebinds.insert(wire, *interface);
                }
            }
            if addition.rebinds.len() != CITIZEN_REFERENDA.rebinds.len() {
                continue;
            }
            // A bundle can publish its own event descriptor. The new instruction emits the same
            // events as the ones it joins.
            for interface in addition.interfaces.values_mut() {
                let Some(DefinitionDescriptorV1::Interface(mut descriptor)) =
                    self.definitions.get(interface).cloned()
                else {
                    return Err(failure("a citizen referendum interface is absent"));
                };
                if descriptor.events != successor.events {
                    descriptor.events.clone_from(&successor.events);
                    *interface = self.publish(DefinitionDescriptorV1::Interface(descriptor))?;
                }
            }
            successor.entrypoint = EntrypointV1::Instructions(sorted(
                addition
                    .rebinds
                    .values()
                    .chain(addition.interfaces.values())
                    .copied()
                    .collect(),
            ));
            declare(
                &mut successor.invokes,
                addition.interfaces.values().copied(),
            );
            successor.code = code.clone();
            for touched in [
                &mut successor.reads,
                &mut successor.writes,
                &mut successor.scans,
            ] {
                declare(touched, addition.storage.values().copied());
            }
            addition.implementation =
                self.publish(DefinitionDescriptorV1::Implementation(successor))?;
            self.citizen_referendum_compositions
                .insert((module, id), addition);
        }
        Ok(())
    }

    /// The composition for the bundle that answers both public ballot instructions of `current`.
    pub(super) fn citizen_referenda_for(
        &self,
        current: &RootSelectionV1,
        module: &'static str,
    ) -> Result<&AdditionDefinitions, CatalogError> {
        let owner = current
            .bindings
            .iter()
            .find(|binding| binding.wire_id == CITIZEN_REFERENDA.rebinds[0])
            .ok_or_else(|| failure("missing public ballot predecessor"))?
            .implementation;
        let addition = self
            .citizen_referendum_compositions
            .get(&(module, owner))
            .ok_or_else(|| failure("unsupported or already selected public ballot owner"))?;
        if !addition.rebinds.iter().all(|(wire, interface)| {
            current.bindings.iter().any(|binding| {
                binding.wire_id == *wire
                    && binding.interface == *interface
                    && binding.implementation == owner
            })
        }) {
            return Err(failure("the public ballot bindings have different owners"));
        }
        Ok(addition)
    }
}

/// Whether `selection` lets citizens create referenda.
///
/// The answer covers the whole addition: one implementation of the module must answer all three
/// instructions, and both tables must be installed.
///
/// # Errors
/// Refuses a selection that contains only a part of the addition.
pub fn citizen_referenda_enabled(selection: &RootSelectionV1) -> Result<bool, CatalogError> {
    Ok(selected_referenda_module(selection)?.is_some())
}

/// The protocol escrow and slash receiver for new citizen referenda, in that order.
///
/// The keyless implementation fixes the two Sora Nexus roles irrespective of local configuration.
/// An inactive root or the original implementation has no override. Existing ballots always use
/// the custody saved in their referendum and lock.
///
/// # Errors
/// Refuses an incomplete or mixed selection.
pub fn citizen_referenda_keyless_custody(
    selection: &RootSelectionV1,
) -> Result<Option<(AccountId, AccountId)>, CatalogError> {
    if selected_referenda_module(selection)? != Some(CITIZEN_REFERENDA_KEYLESS.module) {
        return Ok(None);
    }
    Ok(Some((
        keyless_role_account(ProfileId::SoraNexusV1, KeylessRole::BondEscrow),
        keyless_role_account(ProfileId::SoraNexusV1, KeylessRole::SlashReceiver),
    )))
}

fn selected_referenda_module(
    selection: &RootSelectionV1,
) -> Result<Option<&'static str>, CatalogError> {
    let catalog = super::super::release_catalog()?;
    if !catalog
        .additions
        .iter()
        .any(|addition| addition.module == CITIZEN_REFERENDA.module)
    {
        return Ok(None);
    }
    let owner = |wire: &str| {
        selection
            .bindings
            .binary_search_by(|binding| binding.wire_id.as_str().cmp(wire))
            .ok()
            .map(|index| selection.bindings[index].implementation)
            .filter(|id| {
                let module = catalog.native_module(id);
                module == Some(CITIZEN_REFERENDA.module)
                    || module == Some(CITIZEN_REFERENDA_KEYLESS.module)
            })
    };
    let wires = || {
        CITIZEN_REFERENDA
            .rebinds
            .iter()
            .chain(CITIZEN_REFERENDA.instructions)
    };
    let installed = CITIZEN_REFERENDA
        .storage
        .iter()
        .filter(|storage| {
            catalog
                .world_storage
                .get(storage.field())
                .is_some_and(|id| selection.installed_storage.binary_search(id).is_ok())
        })
        .count();
    let selected = owner(CITIZEN_REFERENDA.rebinds[0]);
    if selected.is_none() && installed == 0 && wires().all(|wire| owner(wire).is_none()) {
        return Ok(None);
    }
    if selected.is_none()
        || installed != CITIZEN_REFERENDA.storage.len()
        || wires().any(|wire| owner(wire) != selected)
    {
        return Err(failure(
            "the root selects only a part of the referendum module",
        ));
    }
    Ok(selected.and_then(|id| catalog.native_module(&id)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_addition_composes_over_the_baseline_and_only_as_a_whole() {
        let catalog = super::super::super::release_catalog().expect("release catalog");
        let baseline = catalog.baseline.clone();
        assert!(!citizen_referenda_enabled(&baseline).expect("baseline"));
        let addition = catalog
            .citizen_referenda_for(&baseline, CITIZEN_REFERENDA.module)
            .expect("composition");
        assert_eq!(addition.rebinds.len(), 2);
        assert_eq!(addition.interfaces.len(), 1);
        assert_eq!(addition.storage.len(), 2);
        let DefinitionDescriptorV1::Implementation(implementation) =
            &catalog.definitions[&addition.implementation]
        else {
            panic!("the composition publishes an implementation");
        };
        for storage in addition.storage.values() {
            for touched in [
                &implementation.reads,
                &implementation.writes,
                &implementation.scans,
            ] {
                assert!(touched.binary_search(storage).is_ok());
            }
        }

        // Install the tables without their handlers: a node must refuse the root, not guess.
        let mut partial = baseline.clone();
        partial
            .installed_storage
            .extend(addition.storage.values().copied());
        partial.installed_storage = sorted(partial.installed_storage);
        assert!(citizen_referenda_enabled(&partial).is_err());

        let mut mixed = baseline;
        mixed
            .bindings
            .iter_mut()
            .find(|binding| binding.wire_id == CITIZEN_REFERENDA.rebinds[1])
            .expect("a public ballot binding")
            .implementation = addition.implementation;
        assert!(
            catalog
                .citizen_referenda_for(&mixed, CITIZEN_REFERENDA.module)
                .is_err()
        );
        assert!(citizen_referenda_enabled(&mixed).is_err());
    }

    #[test]
    fn keyless_custody_is_one_governed_choice_over_the_same_tables_and_interfaces() {
        let catalog = crate::runtime::release_catalog().expect("release catalog");
        let ordinary = CITIZEN_REFERENDA.module;
        let keyless = CITIZEN_REFERENDA_KEYLESS.module;
        assert_eq!(
            citizen_referenda_keyless_custody(&catalog.baseline).unwrap(),
            None
        );
        let (original, _) = catalog.build_foundation(&[ordinary]).unwrap();
        let (selected, definitions) = catalog.build_foundation(&[keyless]).unwrap();
        selected.check_closure(&definitions).unwrap();
        assert!(citizen_referenda_enabled(&selected).unwrap());
        assert_eq!(citizen_referenda_keyless_custody(&original).unwrap(), None);
        let (escrow, receiver) = citizen_referenda_keyless_custody(&selected)
            .unwrap()
            .unwrap();
        assert_ne!(escrow, receiver);
        for account in [escrow, receiver] {
            assert_eq!(
                account.class(),
                iroha_data_model::account::AccountClass::Protocol
            );
        }
        assert_eq!(selected.installed_storage, original.installed_storage);
        assert_ne!(selected.id().unwrap(), original.id().unwrap());
        assert_eq!(selected.bindings.len(), original.bindings.len());
        let mut changed = 0;
        for (new, old) in selected.bindings.iter().zip(&original.bindings) {
            assert_eq!(new.wire_id, old.wire_id);
            assert_eq!(new.interface, old.interface);
            if new.implementation != old.implementation {
                changed += 1;
                assert_eq!(catalog.native_module(&new.implementation), Some(keyless));
                assert_eq!(catalog.native_module(&old.implementation), Some(ordinary));
                let mut mixed = selected.clone();
                mixed
                    .bindings
                    .iter_mut()
                    .find(|binding| binding.wire_id == new.wire_id)
                    .expect("selected wire")
                    .implementation = old.implementation;
                assert!(citizen_referenda_enabled(&mixed).is_err());
                assert!(citizen_referenda_keyless_custody(&mixed).is_err());
            }
        }
        assert_eq!(changed, 3);
        for order in [[ordinary, keyless], [keyless, ordinary], [keyless, keyless]] {
            assert!(catalog.build_foundation(&order).is_err(), "{order:?}");
        }
    }

    #[test]
    fn parliament_then_keyless_referenda_never_activates_the_original_implementation() {
        let catalog = crate::runtime::release_catalog().expect("release catalog");
        let parliament = additions::PARLIAMENT_ANONYMOUS.module;
        let (first, published) = catalog.build_foundation(&[parliament]).unwrap();
        first.check_closure(&published).unwrap();
        assert!(crate::runtime::parliament_anonymous_installed(&first).unwrap());
        assert!(!citizen_referenda_enabled(&first).unwrap());
        assert_eq!(citizen_referenda_keyless_custody(&first).unwrap(), None);

        let (second, published) = catalog
            .build_foundation(&[parliament, CITIZEN_REFERENDA_KEYLESS.module])
            .expect("keyless activation after anonymous Parliament");
        second.check_closure(&published).unwrap();
        assert!(crate::runtime::parliament_anonymous_installed(&second).unwrap());
        assert!(citizen_referenda_enabled(&second).unwrap());
        assert!(
            citizen_referenda_keyless_custody(&second)
                .unwrap()
                .is_some()
        );
        assert_eq!(catalog.unsupported(&second), None);
        assert_eq!(second.services_profile, first.services_profile);
        assert_eq!(second.restrictions, first.restrictions);
        for step in [&first, &second] {
            assert!(
                !step
                    .active
                    .iter()
                    .any(|id| { catalog.native_module(id) == Some(CITIZEN_REFERENDA.module) })
            );
        }
    }

    /// The authority services bind the owners of a root again. They know the tables of this
    /// addition, so a running network can adopt the two in either order.
    #[test]
    fn a_root_adopts_the_addition_and_the_authority_services_in_either_order() {
        let catalog = super::super::super::release_catalog().expect("release catalog");
        let network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0; 32])),
        );
        let select = |modules: [&str; 2]| {
            let mut current = catalog.baseline.clone();
            let mut published: BTreeMap<_, _> = catalog
                .baseline_definitions
                .iter()
                .map(|id| (*id, catalog.definitions[id].clone()))
                .collect();
            for module in modules {
                let applied = catalog
                    .activation(module, &current, &published, network, 1, [0; 32])
                    .map_err(|error| format!("{module}: {error}"))?
                    .apply(&current, &published)
                    .map_err(|error| format!("{module}: {error}"))?;
                published.extend(applied.published);
                current = applied.selection;
            }
            Ok::<_, String>(current)
        };
        let authority = super::super::additions::SORAFS_AUTHORITY.module;
        let referenda = CITIZEN_REFERENDA.module;
        let mut schemas = Vec::new();
        for order in [[authority, referenda], [referenda, authority]] {
            let both = select(order).unwrap_or_else(|error| panic!("{order:?}: {error}"));
            assert!(citizen_referenda_enabled(&both).expect("a complete selection"));
            assert!(catalog.unsupported(&both).is_none(), "{order:?}");
            schemas.push(
                iroha_data_model::sumeragi_finality::world_state_selection_schema_v1(&both)
                    .expect("World schema"),
            );
        }
        assert_eq!(schemas[0], schemas[1]);
    }
}
