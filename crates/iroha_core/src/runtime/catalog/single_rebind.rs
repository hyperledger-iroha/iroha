//! Native additions that replace one owner and its rules without changing
//! the selected interface, custody records or access declarations.

use super::*;
use additions::{INROU_WATERMARKS, NPOS_ELECTION, STAKING_COMMISSION};

fn failure(module: &str, reason: &'static str) -> CatalogError {
    CatalogError::Addition {
        module: module.into(),
        reason: reason.into(),
    }
}

impl ReleaseCatalog {
    /// Compose the rule before and after the services additions so either
    /// activation order retains the predecessor's exact access and services.
    pub(super) fn compile_single_rebind(&mut self, rule: Addition) -> Result<(), CatalogError> {
        let module = rule.module;
        if rule.rebinds.is_empty() {
            return Err(failure(module, "expected at least one rebound interface"));
        }
        if !rule.instructions.is_empty() || !rule.storage.is_empty() {
            return Err(failure(module, "unexpected new interfaces or storage"));
        }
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
            return Err(failure(module, "missing declared implementation"));
        };
        let mut composed = Vec::new();
        'owners: for (id, descriptor) in &self.definitions {
            let source = self.native_module(id);
            // The child can reserve custody first, then activate sponsorship,
            // and after all obligations drain return to custody-only bindings.
            let custody_pair = (module == additions::PRIVATE_SPONSORSHIP.module
                && source == Some(additions::PRIVATE_FEE_CUSTODY.module))
                || (module == additions::PRIVATE_FEE_CUSTODY.module
                    && source == Some(additions::PRIVATE_SPONSORSHIP.module));
            if self.single_rebinds.contains_key(&(module, *id))
                || !(custody_pair
                    || matches!(
                        source,
                        Some(BASELINE_MODULE | LIFECYCLE_MODULE | "iroha.ironwood.v1")
                    ))
            {
                continue;
            }
            let DefinitionDescriptorV1::Implementation(owner) = descriptor else {
                continue;
            };
            let EntrypointV1::Instructions(interfaces) = &owner.entrypoint else {
                continue;
            };
            let mut addition = base.clone();
            for (wire, binding) in &mut addition.rebinds {
                let Some(&interface) = interfaces.iter().find(|id| {
                    matches!(
                        self.definitions.get(*id),
                        Some(DefinitionDescriptorV1::Interface(entry)) if entry.wire_id == *wire
                    )
                }) else {
                    continue 'owners;
                };
                *binding = interface;
            }
            let mut successor = owner.clone();
            successor.code = declared.code.clone();
            successor.entrypoint =
                EntrypointV1::Instructions(sorted(addition.rebinds.values().copied().collect()));
            composed.push((*id, addition, successor));
        }
        for (predecessor, mut addition, successor) in composed {
            addition.implementation =
                self.publish(DefinitionDescriptorV1::Implementation(successor))?;
            self.single_rebinds.insert((module, predecessor), addition);
        }
        Ok(())
    }

    /// Resolve only the selected binding. Publishing an unbound
    /// implementation or copying a genesis parameter cannot opt a root in.
    fn checked_binding<'a>(
        &self,
        current: &'a RootSelectionV1,
        rule: Addition,
    ) -> Result<&'a BindingV1, CatalogError> {
        let wire = rule.rebinds[0];
        let module = rule.module;
        let at = current
            .bindings
            .binary_search_by(|binding| binding.wire_id.as_str().cmp(wire))
            .map_err(|_| failure(module, "missing instruction binding"))?;
        let binding = &current.bindings[at];
        let Some(DefinitionDescriptorV1::Implementation(owner)) =
            self.definitions.get(&binding.implementation)
        else {
            return Err(failure(module, "unknown instruction owner"));
        };
        if current
            .active
            .binary_search(&binding.implementation)
            .is_err()
            || current.active.binary_search(&binding.interface).is_err()
            || current.services_profile != owner.services_profile
            || !matches!(
                self.definitions.get(&binding.interface),
                Some(DefinitionDescriptorV1::Interface(entry)) if entry.wire_id == wire
            )
            || !matches!(&owner.entrypoint, EntrypointV1::Instructions(ids)
                if ids.binary_search(&binding.interface).is_ok())
        {
            return Err(failure(module, "inconsistent instruction binding"));
        }
        Ok(binding)
    }

    /// The successor of the selected bundle. A second activation cannot rebind it again.
    pub(super) fn single_rebind_for(
        &self,
        current: &RootSelectionV1,
        rule: Addition,
    ) -> Result<&AdditionDefinitions, CatalogError> {
        let binding = self.checked_binding(current, rule)?;
        self.single_rebinds
            .get(&(rule.module, binding.implementation))
            .filter(|addition| {
                addition.rebinds.iter().all(|(wire, interface)| {
                    current
                        .bindings
                        .binary_search_by(|b| b.wire_id.as_str().cmp(wire))
                        .is_ok_and(|at| {
                            current.bindings[at].implementation == binding.implementation
                                && current.bindings[at].interface == *interface
                        })
                })
            })
            .ok_or_else(|| failure(rule.module, "unsupported or already selected owner"))
    }
}

fn selected(selection: &RootSelectionV1, rule: Addition) -> Result<bool, CatalogError> {
    let catalog = release_catalog()?;
    let binding = catalog.checked_binding(selection, rule)?;
    match catalog.native_module(&binding.implementation) {
        Some(BASELINE_MODULE | LIFECYCLE_MODULE | "iroha.ironwood.v1") => Ok(false),
        Some(module) if module == rule.module => Ok(true),
        _ => Err(failure(rule.module, "unsupported instruction owner")),
    }
}

/// Whether a new validator can opt into delegation with a commission alone.
/// Both direct registrations and candidates share the validator registration owner.
pub(crate) fn commission_only_registration(
    selection: &RootSelectionV1,
) -> Result<bool, CatalogError> {
    selected(selection, STAKING_COMMISSION)
}

/// Whether the selected host advert owner retains timestamps after expiry.
pub(crate) fn inrou_watermarks_enabled(selection: &RootSelectionV1) -> Result<bool, CatalogError> {
    selected(selection, INROU_WATERMARKS)
}

/// Whether the authenticated selection uses nomination-weighted sequential Phragmén.
/// Unknown candidate owners must stop the draw, even when only four seats are eligible.
pub(crate) fn nomination_weighted_election(
    selection: &RootSelectionV1,
) -> Result<bool, CatalogError> {
    selected(selection, NPOS_ELECTION)
}

#[cfg(test)]
mod tests {
    use super::*;
    const CANDIDATE: &str = NPOS_ELECTION.rebinds[0];

    #[test]
    fn commission_only_registration_requires_the_selected_validator_owner() {
        let catalog = release_catalog().unwrap();
        let before = &catalog.baseline;
        let marker = crate::runtime::commission_only_genesis_parameter().unwrap();
        let founded = catalog.global_foundation(marker.id()).unwrap();
        let (after, published) = catalog
            .build_foundation(&[STAKING_COMMISSION.module])
            .unwrap();
        assert_eq!(after, founded.selection);
        assert_eq!(published, founded.definitions);
        assert_eq!(catalog.unsupported(&after), None);
        assert!(commission_only_registration(&after).unwrap());
        assert!(!nomination_weighted_election(&after).unwrap());
        assert!(
            catalog
                .single_rebind_for(&after, STAKING_COMMISSION)
                .is_err()
        );
        for other in catalog.global_foundations() {
            assert_eq!(
                commission_only_registration(&other.selection).unwrap(),
                other.parameter.id() == marker.id(),
            );
        }

        let at = before
            .bindings
            .iter()
            .position(|b| b.wire_id == STAKING_COMMISSION.rebinds[0])
            .unwrap();
        let mut unbound = before.clone();
        let owner = after.bindings[at].implementation;
        unbound.active.push(owner);
        unbound.active.sort_unstable();
        unbound.check_closure(&published).unwrap();
        assert!(!commission_only_registration(&unbound).unwrap());
        unbound.bindings[at].implementation = owner;
        assert_eq!(unbound, after);

        let mut inactive = before.clone();
        inactive.bindings[at].implementation = owner;
        assert!(commission_only_registration(&inactive).is_err());
        let mut mismatched = after;
        mismatched.bindings[at].interface = catalog
            .checked_binding(before, NPOS_ELECTION)
            .unwrap()
            .interface;
        assert!(commission_only_registration(&mismatched).is_err());
    }

    #[test]
    fn commission_and_election_rules_compose_independently_across_services() {
        let catalog = release_catalog().unwrap();
        let commission = STAKING_COMMISSION.module;
        let election = NPOS_ELECTION.module;
        let service = additions::DEFERRED_CONSENT.module;
        let (first, _) = catalog
            .build_foundation(&[commission, service, election])
            .unwrap();
        let (last, _) = catalog
            .build_foundation(&[election, service, commission])
            .unwrap();
        assert_eq!(first, last);
        assert!(commission_only_registration(&first).unwrap());
        assert!(nomination_weighted_election(&first).unwrap());
        assert!(!inrou_watermarks_enabled(&first).unwrap());
    }

    #[test]
    fn inrou_watermarks_require_the_selected_advert_owner() {
        let catalog = release_catalog().unwrap();
        let before = &catalog.baseline;
        assert!(!inrou_watermarks_enabled(before).unwrap());
        let wire = INROU_WATERMARKS.rebinds[0];
        let (after, published) = catalog
            .build_foundation(&[INROU_WATERMARKS.module])
            .unwrap();
        after.check_closure(&published).unwrap();
        assert!(inrou_watermarks_enabled(&after).unwrap());
        assert!(!nomination_weighted_election(&after).unwrap());
        assert!(catalog.single_rebind_for(&after, INROU_WATERMARKS).is_err());
        assert_eq!(after.installed_storage, before.installed_storage);
        assert_eq!(after.bindings.len(), before.bindings.len());
        let at = after
            .bindings
            .iter()
            .position(|b| b.wire_id == wire)
            .unwrap();
        assert_eq!(after.bindings[at].interface, before.bindings[at].interface);
        let mut unbound = after.clone();
        unbound.bindings[at] = before.bindings[at].clone();
        assert_eq!(unbound.bindings, before.bindings);
        assert!(!inrou_watermarks_enabled(&unbound).unwrap());

        let mut inactive = before.clone();
        inactive.bindings[at] = after.bindings[at].clone();
        assert!(inrou_watermarks_enabled(&inactive).is_err());
        let mut wrong_wire = after;
        wrong_wire.bindings[at].interface = catalog
            .checked_binding(before, NPOS_ELECTION)
            .unwrap()
            .interface;
        assert!(inrou_watermarks_enabled(&wrong_wire).is_err());
    }

    #[test]
    fn inrou_watermarks_and_elections_compose_independently_across_services() {
        let catalog = release_catalog().unwrap();
        let election = NPOS_ELECTION.module;
        let adverts = INROU_WATERMARKS.module;
        let service = additions::DEFERRED_CONSENT.module;
        let (first, _) = catalog
            .build_foundation(&[adverts, service, election])
            .unwrap();
        let (last, _) = catalog
            .build_foundation(&[election, service, adverts])
            .unwrap();
        assert_eq!(first, last);
        assert!(inrou_watermarks_enabled(&first).unwrap());
        assert!(nomination_weighted_election(&first).unwrap());
    }

    #[test]
    fn citizen_referenda_preserve_the_selected_election_and_advert_rules() {
        let catalog = release_catalog().unwrap();
        let referenda = additions::CITIZEN_REFERENDA.module;
        let election = NPOS_ELECTION.module;
        let adverts = INROU_WATERMARKS.module;
        let (first, published) = catalog
            .build_foundation(&[referenda, election, adverts])
            .unwrap();
        let (last, _) = catalog
            .build_foundation(&[adverts, election, referenda])
            .unwrap();
        assert_eq!(first, last);
        first.check_closure(&published).unwrap();
        assert!(crate::runtime::citizen_referenda_enabled(&first).unwrap());
        assert!(nomination_weighted_election(&first).unwrap());
        assert!(inrou_watermarks_enabled(&first).unwrap());
    }

    #[test]
    fn npos_election_preserves_installed_bundles_until_the_governed_binding_changes() {
        let catalog = release_catalog().unwrap();
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed([0x37; 32]),
        ));
        let parameter = npos_election_genesis_parameter_v1().unwrap();
        let founded = catalog.global_foundation(parameter.id()).unwrap();
        let ironwood = &catalog.ironwood.as_ref().unwrap().selection;
        for before in [&catalog.baseline, &catalog.lifecycle, ironwood] {
            assert!(!nomination_weighted_election(before).unwrap());
            let change = catalog
                .activation(
                    NPOS_ELECTION.module,
                    before,
                    &catalog.definitions,
                    network,
                    50,
                    [9; 32],
                )
                .unwrap();
            let after = change
                .apply(before, &catalog.definitions)
                .unwrap()
                .selection;
            assert!(nomination_weighted_election(&after).unwrap());
            assert!(catalog.single_rebind_for(&after, NPOS_ELECTION).is_err());
            assert_eq!(catalog.unsupported(&after), None);
            assert_eq!(before.installed_storage, after.installed_storage);
            assert_eq!(before.services_profile, after.services_profile);
            assert_eq!(before.bindings.len(), after.bindings.len());
            for (old, new) in before.bindings.iter().zip(&after.bindings) {
                if old.wire_id == CANDIDATE {
                    assert_eq!(old.interface, new.interface);
                    assert_ne!(old.implementation, new.implementation);
                } else {
                    assert_eq!(old, new);
                }
            }
            if before == &catalog.baseline {
                assert_eq!(after, founded.selection);
            }
        }
    }

    #[test]
    fn npos_election_rejects_inactive_foreign_or_mismatched_registration() {
        let catalog = release_catalog().unwrap();
        let mut selection = catalog.baseline.clone();
        let at = selection
            .bindings
            .iter()
            .position(|b| b.wire_id == CANDIDATE)
            .unwrap();
        let successor = catalog
            .single_rebind_for(&selection, NPOS_ELECTION)
            .unwrap()
            .implementation;
        let mut unbound = selection.clone();
        unbound.active.push(successor);
        unbound.active.sort_unstable();
        unbound.check_closure(&catalog.definitions).unwrap();
        assert!(!nomination_weighted_election(&unbound).unwrap());

        selection.bindings[at].implementation = successor;
        assert!(nomination_weighted_election(&selection).is_err());
        selection.bindings[at].implementation = DefinitionId([0xff; 32]);
        assert!(nomination_weighted_election(&selection).is_err());
        selection = catalog.baseline.clone();
        selection.bindings[at].interface = selection.bindings[0].interface;
        assert!(nomination_weighted_election(&selection).is_err());
        assert!(
            catalog
                .single_rebind_for(&selection, NPOS_ELECTION)
                .is_err()
        );
        selection.bindings.remove(at);
        assert!(nomination_weighted_election(&selection).is_err());
    }

    #[test]
    fn parliament_bootstrap_leaves_npos_to_a_second_decision() {
        let catalog = release_catalog().unwrap();
        let parliament = additions::PARLIAMENT_ANONYMOUS.module;
        let (first, _) = catalog.build_foundation(&[parliament]).unwrap();
        assert!(parliament_runtime_enactment::selected_in(catalog, &first).unwrap());
        assert!(!nomination_weighted_election(&first).unwrap());
        let (second, _) = catalog
            .build_foundation(&[parliament, NPOS_ELECTION.module])
            .unwrap();
        assert!(parliament_runtime_enactment::selected_in(catalog, &second).unwrap());
        assert!(nomination_weighted_election(&second).unwrap());
        assert_eq!(first.installed_storage, second.installed_storage);
        assert_eq!(first.kernel, second.kernel);
        assert_eq!(first.services_profile, second.services_profile);
        assert_eq!(catalog.unsupported(&second), None);
    }

    #[test]
    fn npos_election_services_compose_in_either_activation_order() {
        let catalog = release_catalog().unwrap();
        let election = NPOS_ELECTION.module;
        let service = additions::DEFERRED_CONSENT.module;
        let (first, _) = catalog.build_foundation(&[election, service]).unwrap();
        let (last, _) = catalog.build_foundation(&[service, election]).unwrap();
        assert_eq!(first, last);
        assert!(nomination_weighted_election(&first).unwrap());
    }
}
