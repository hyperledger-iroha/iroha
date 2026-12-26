//! The candidate registration owner determines how the epoch boundary
//! selects eligible seats. Admission and the custody records stay unchanged.

use super::*;
use additions::NPOS_ELECTION;

const CANDIDATE: &str = NPOS_ELECTION.rebinds[0];

fn failure(reason: &'static str) -> CatalogError {
    CatalogError::Addition {
        module: NPOS_ELECTION.module.into(),
        reason: reason.into(),
    }
}

impl ReleaseCatalog {
    /// Compose the rule before and after the services additions so either
    /// activation order retains the predecessor's exact access and services.
    pub(super) fn compile_npos_election(&mut self) -> Result<(), CatalogError> {
        let Some(base) = self
            .additions
            .iter()
            .find(|addition| addition.module == NPOS_ELECTION.module)
            .cloned()
        else {
            return Ok(());
        };
        let Some(DefinitionDescriptorV1::Implementation(declared)) =
            self.definitions.get(&base.implementation)
        else {
            return Err(failure("missing election implementation"));
        };
        let mut composed = Vec::new();
        for (id, descriptor) in &self.definitions {
            if self.npos_election_compositions.contains_key(id)
                || !matches!(
                    self.native_module(id),
                    Some(BASELINE_MODULE | LIFECYCLE_MODULE | "iroha.ironwood.v1")
                )
            {
                continue;
            }
            let DefinitionDescriptorV1::Implementation(owner) = descriptor else {
                continue;
            };
            let EntrypointV1::Instructions(interfaces) = &owner.entrypoint else {
                continue;
            };
            let Some(&interface) = interfaces.iter().find(|id| {
                matches!(
                    self.definitions.get(*id),
                    Some(DefinitionDescriptorV1::Interface(entry)) if entry.wire_id == CANDIDATE
                )
            }) else {
                continue;
            };
            let mut successor = owner.clone();
            successor.code = declared.code.clone();
            successor.entrypoint = EntrypointV1::Instructions(vec![interface]);
            composed.push((*id, interface, successor));
        }
        for (predecessor, interface, successor) in composed {
            let mut addition = base.clone();
            addition.rebinds.insert(CANDIDATE, interface);
            addition.implementation =
                self.publish(DefinitionDescriptorV1::Implementation(successor))?;
            self.npos_election_compositions
                .insert(predecessor, addition);
        }
        Ok(())
    }

    /// Resolve only the selected candidate binding. Publishing an unbound
    /// implementation or copying a genesis parameter cannot opt a root in.
    fn candidate_binding<'a>(
        &self,
        current: &'a RootSelectionV1,
    ) -> Result<&'a BindingV1, CatalogError> {
        let at = current
            .bindings
            .binary_search_by(|binding| binding.wire_id.as_str().cmp(CANDIDATE))
            .map_err(|_| failure("missing candidate registration binding"))?;
        let binding = &current.bindings[at];
        let Some(DefinitionDescriptorV1::Implementation(owner)) =
            self.definitions.get(&binding.implementation)
        else {
            return Err(failure("unknown candidate registration owner"));
        };
        if current
            .active
            .binary_search(&binding.implementation)
            .is_err()
            || current.active.binary_search(&binding.interface).is_err()
            || current.services_profile != owner.services_profile
            || !matches!(
                self.definitions.get(&binding.interface),
                Some(DefinitionDescriptorV1::Interface(entry)) if entry.wire_id == CANDIDATE
            )
            || !matches!(&owner.entrypoint, EntrypointV1::Instructions(ids)
                if ids.binary_search(&binding.interface).is_ok())
        {
            return Err(failure("inconsistent candidate registration binding"));
        }
        Ok(binding)
    }

    /// The successor of the selected bundle. A second activation cannot rebind it again.
    pub(super) fn npos_election_for(
        &self,
        current: &RootSelectionV1,
    ) -> Result<&AdditionDefinitions, CatalogError> {
        let binding = self.candidate_binding(current)?;
        self.npos_election_compositions
            .get(&binding.implementation)
            .filter(|addition| addition.rebinds.get(CANDIDATE) == Some(&binding.interface))
            .ok_or_else(|| failure("unsupported or already selected election owner"))
    }
}

/// Whether the authenticated selection uses nomination-weighted sequential Phragmén.
/// Unknown candidate owners must stop the draw, even when only four seats are eligible.
pub(crate) fn nomination_weighted_election(
    selection: &RootSelectionV1,
) -> Result<bool, CatalogError> {
    let catalog = release_catalog()?;
    let binding = catalog.candidate_binding(selection)?;
    match catalog.native_module(&binding.implementation) {
        Some(BASELINE_MODULE | LIFECYCLE_MODULE | "iroha.ironwood.v1") => Ok(false),
        Some(module) if module == NPOS_ELECTION.module => Ok(true),
        _ => Err(failure("unsupported candidate registration owner")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            assert!(catalog.npos_election_for(&after).is_err());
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
            .npos_election_for(&selection)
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
        assert!(catalog.npos_election_for(&selection).is_err());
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
