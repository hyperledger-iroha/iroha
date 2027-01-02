//! Compose native additions with one predecessor at a time. A rule-only
//! replacement keeps all of the predecessor's access declarations.

use std::collections::btree_map::Entry;

use super::*;
use additions::{APPLICATION_POLLS, INROU_WATERMARKS, NPOS_ELECTION, STAKING_COMMISSION};
use build_memo::AccessProjection;
use iroha_data_model::runtime::definition::RestrictionV1;

fn failure(module: &str, reason: &'static str) -> CatalogError {
    CatalogError::Addition {
        module: module.into(),
        reason: reason.into(),
    }
}

/// One addition over a frozen set of native owners. The same instruction
/// list can occur with different event families and different access lists.
pub(super) struct BundleProjection {
    code: ImplementationCodeV1,
    storage: AccessProjection,
    families: BTreeMap<(DefinitionIds, DefinitionIds), Option<ResolvedFamily>>,
}

struct ResolvedFamily {
    addition: AdditionDefinitions,
    entrypoint: EntrypointV1,
    invokes: AccessProjection,
}

impl BundleProjection {
    pub(super) fn new(base: &AdditionDefinitions, code: &ImplementationCodeV1) -> Self {
        Self {
            code: code.clone(),
            storage: AccessProjection::new(base.storage.values().copied()),
            families: BTreeMap::new(),
        }
    }

    /// Resolve interfaces (including misses) once per exact input pair. Keep
    /// publication in owner order and widen each owner's own access lists.
    pub(super) fn publish(
        &mut self,
        catalog: &mut ReleaseCatalog,
        id: DefinitionId,
        resolve: impl FnOnce(
            &mut ReleaseCatalog,
            &DefinitionIds,
            &DefinitionIds,
        ) -> Result<Option<AdditionDefinitions>, CatalogError>,
    ) -> Result<Option<AdditionDefinitions>, CatalogError> {
        let DefinitionDescriptorV1::Implementation(mut successor) =
            catalog.definitions[&id].clone()
        else {
            return Ok(None);
        };
        let EntrypointV1::Instructions(interfaces) = &successor.entrypoint else {
            return Ok(None);
        };
        let key = (interfaces.clone(), successor.events.clone());
        let family = match self.families.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let resolved = resolve(catalog, interfaces, &successor.events)?;
                entry.insert(resolved.map(|addition| {
                    ResolvedFamily {
                        entrypoint: EntrypointV1::Instructions(sorted(
                            addition
                                .interfaces
                                .values()
                                .chain(addition.rebinds.values())
                                .copied()
                                .collect(),
                        )),
                        invokes: AccessProjection::new(addition.interfaces.values().copied()),
                        addition,
                    }
                }))
            }
        };
        let Some(family) = family else {
            return Ok(None);
        };
        successor.code.clone_from(&self.code);
        successor.entrypoint.clone_from(&family.entrypoint);
        successor.invokes = family
            .invokes
            .project(&successor.invokes, &mut catalog.memo);
        for access in [
            &mut successor.reads,
            &mut successor.writes,
            &mut successor.scans,
        ] {
            *access = self.storage.project(access, &mut catalog.memo);
        }
        let mut addition = family.addition.clone();
        addition.implementation =
            catalog.publish(DefinitionDescriptorV1::Implementation(successor))?;
        Ok(Some(addition))
    }
}

/// Resolve all the wires in one walk. If two interfaces answer the same wire,
/// the first in the owner's original instruction order wins.
pub(super) fn bind_first(
    definitions: &BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    interfaces: &DefinitionIds,
    addition: &mut AdditionDefinitions,
) -> Option<()> {
    let mut found = BTreeMap::new();
    for id in interfaces {
        if let Some(DefinitionDescriptorV1::Interface(interface)) = definitions.get(id)
            && let Some((&wire, _)) = addition.rebinds.get_key_value(interface.wire_id.as_str())
        {
            found.entry(wire).or_insert(*id);
            if found.len() == addition.rebinds.len() {
                break;
            }
        }
    }
    if found.len() != addition.rebinds.len() {
        return None;
    }
    addition.rebinds = found;
    Some(())
}

impl ReleaseCatalog {
    /// Read the descriptor directly while walking the catalog in identity order.
    pub(super) fn native_bundles(&self) -> impl Iterator<Item = DefinitionId> + '_ {
        self.definitions.iter().filter_map(|(id, descriptor)| {
            let DefinitionDescriptorV1::Implementation(owner) = descriptor else {
                return None;
            };
            matches!(&owner.code, ImplementationCodeV1::Native { module, .. }
                if matches!(module.as_str(), BASELINE_MODULE | LIFECYCLE_MODULE | "iroha.ironwood.v1"))
                .then_some(*id)
        })
    }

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
        // Profiles often share a bundle's entire interface list. Resolve each list
        // by value once for this rule and this immutable view, including misses.
        // The successor still inherits its own predecessor's services and access.
        let mut resolved = BTreeMap::new();
        let mut composed = Vec::new();
        let mut implementations = Vec::new();
        for (id, descriptor) in &self.definitions {
            let DefinitionDescriptorV1::Implementation(owner) = descriptor else {
                continue;
            };
            let ImplementationCodeV1::Native { module: name, .. } = &owner.code else {
                continue;
            };
            let source = name.as_str();
            // The child can reserve custody first, then activate sponsorship,
            // and after all obligations drain return to custody-only bindings.
            let custody_pair = (module == additions::PRIVATE_SPONSORSHIP.module
                && source == additions::PRIVATE_FEE_CUSTODY.module)
                || (module == additions::PRIVATE_FEE_CUSTODY.module
                    && source == additions::PRIVATE_SPONSORSHIP.module);
            if !(custody_pair
                || matches!(
                    source,
                    BASELINE_MODULE | LIFECYCLE_MODULE | "iroha.ironwood.v1"
                ))
                || self.single_rebinds.contains_key(&(module, *id))
            {
                continue;
            }
            let EntrypointV1::Instructions(interfaces) = &owner.entrypoint else {
                continue;
            };
            let Some((addition, entrypoint)) = resolved.entry(interfaces).or_insert_with(|| {
                let mut addition = base.clone();
                bind_first(&self.definitions, interfaces, &mut addition)?;
                let mut ids = sorted(addition.rebinds.values().copied().collect());
                if let Some(memo) = &mut self.memo {
                    memo.share(&mut ids);
                }
                Some((addition, EntrypointV1::Instructions(ids)))
            }) else {
                continue;
            };
            let mut successor = owner.clone();
            successor.code = declared.code.clone();
            successor.entrypoint = entrypoint.clone();
            composed.push((*id, addition.clone()));
            implementations.push(DefinitionDescriptorV1::Implementation(successor));
        }
        let ids = self.publish_projections(implementations)?;
        for ((predecessor, mut addition), id) in composed.into_iter().zip(ids) {
            addition.implementation = id;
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
                // The first binding locates the predecessor. Every interface
                // in a multi-instruction family must still be selected on it.
                addition.rebinds.len() == rule.rebinds.len()
                    && rule.rebinds.iter().all(|wire| {
                        let Some(interface) = addition.rebinds.get(wire) else {
                            return false;
                        };
                        current.active.binary_search(interface).is_ok()
                            && current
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

/// Whether this root admits application poll enrollment and ballots. The
/// signerless route separately requires the anonymous ballot entrypoint.
/// Publishing an implementation alone leaves historical roots unchanged.
///
/// # Errors
/// An inconsistent binding to a known poll implementation or a broken catalog.
/// Absence and other owners simply disable polls, including in later capacity checks.
pub fn application_polls_enabled(selection: &RootSelectionV1) -> Result<bool, CatalogError> {
    let catalog = release_catalog()?;
    let Ok(at) = selection
        .bindings
        .binary_search_by(|b| b.wire_id.as_str().cmp(APPLICATION_POLLS.rebinds[0]))
    else {
        return Ok(false);
    };
    let module = catalog.native_module(&selection.bindings[at].implementation);
    let Some(owner) = [
        APPLICATION_POLLS,
        additions::MLDSA_APPLICATION_POLLS,
        additions::MLDSA_THRESHOLD_POLLS,
    ]
    .into_iter()
    .find(|owner| module == Some(owner.module)) else {
        return Ok(false);
    };
    let binding = catalog.checked_binding(selection, owner)?;
    Ok(!selection.restrictions.iter().any(|restriction| {
        (restriction.definition == binding.implementation
            || restriction.definition == binding.interface)
            && !matches!(restriction.restriction, RestrictionV1::Deprecated(_))
    }))
}

/// Resolve only the exact selected metadata owner, never an unbound publication.
/// Callers separately require the unrestricted ballot service.
pub(crate) fn mldsa_poll_owner(selection: &RootSelectionV1) -> Result<bool, CatalogError> {
    let catalog = release_catalog()?;
    let binding = catalog.checked_binding(selection, additions::MLDSA_APPLICATION_POLLS)?;
    let owner = catalog.native_module(&binding.implementation);
    Ok(owner == Some(additions::MLDSA_APPLICATION_POLLS.module)
        || owner == Some(additions::MLDSA_THRESHOLD_POLLS.module))
}

/// Determine the founding policy by the bound metadata implementation, even
/// while a restriction temporarily prevents votes. Other roots can lack it.
pub(crate) fn threshold_poll_owner(selection: &RootSelectionV1) -> Result<bool, CatalogError> {
    let catalog = release_catalog()?;
    Ok(selection.bindings.iter().any(|binding| {
        binding.wire_id == additions::MLDSA_THRESHOLD_POLLS.rebinds[0]
            && catalog.native_module(&binding.implementation)
                == Some(additions::MLDSA_THRESHOLD_POLLS.module)
    }))
}

/// V1 has no transition witness for a new XMSS roster or a new genesis.
pub(crate) fn preserves_poll_foundation(
    previous: &RootSelectionV1,
    next: &RootSelectionV1,
) -> Result<bool, CatalogError> {
    Ok(threshold_poll_owner(previous)? == threshold_poll_owner(next)?)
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
    fn equal_interface_lists_share_resolution_but_keep_each_predecessor() {
        let rule = additions::PRIVATE_SPONSORSHIP;
        let mut catalog = ReleaseCatalog::build_from(&[rule]).unwrap();
        let base = catalog.additions[0].clone();
        let DefinitionDescriptorV1::Implementation(declared) =
            catalog.definitions[&base.implementation].clone()
        else {
            panic!("declared implementation");
        };
        let DefinitionDescriptorV1::Implementation(mut owner) =
            catalog.definitions[&catalog.baseline.bindings[0].implementation].clone()
        else {
            panic!("native bundle");
        };
        // Recompile after the build memo has gone away. Only per-rule reuse
        // can share the sorted successor list for these independent allocations.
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
            let id = catalog
                .publish(DefinitionDescriptorV1::Implementation(owner.clone()))
                .unwrap();
            predecessors.push((id, owner.clone()));
        }
        catalog.compile_single_rebind(rule).unwrap();
        let mut lists = Vec::new();
        for (id, mut expected) in predecessors {
            expected.code = declared.code.clone();
            let successor = &catalog.single_rebinds[&(rule.module, id)];
            assert_eq!(successor.rebinds, base.rebinds);
            let descriptor = DefinitionDescriptorV1::Implementation(expected);
            assert_eq!(successor.implementation, descriptor.id().unwrap());
            let actual = &catalog.definitions[&successor.implementation];
            assert_eq!(actual, &descriptor);
            let DefinitionDescriptorV1::Implementation(ImplementationDescriptorV1 {
                entrypoint: EntrypointV1::Instructions(ids),
                ..
            }) = actual
            else {
                panic!("rebound instructions");
            };
            lists.push(ids);
        }
        assert!(lists[0].shares_storage_with(lists[1]));
    }

    #[test]
    fn rebind_resolution_preserves_first_match_and_skips_incomplete_families() {
        let rule = additions::PRIVATE_SPONSORSHIP;
        let mut catalog = ReleaseCatalog::build_from(&[rule]).unwrap();
        let base = catalog.additions[0].clone();
        let wire = rule.rebinds[0];
        let first = base.rebinds[wire];
        let other = catalog
            .ironwood
            .as_ref()
            .unwrap()
            .selection
            .bindings
            .iter()
            .find(|binding| binding.wire_id == wire)
            .unwrap()
            .interface;
        let unrelated = catalog
            .baseline
            .bindings
            .iter()
            .find(|binding| !base.rebinds.contains_key(binding.wire_id.as_str()))
            .unwrap()
            .interface;
        assert_ne!(first, other);
        let DefinitionDescriptorV1::Implementation(mut owner) =
            catalog.definitions[&catalog.baseline.bindings[0].implementation].clone()
        else {
            panic!("native bundle");
        };
        let mut install = |with: &[DefinitionId]| {
            owner.entrypoint = EntrypointV1::Instructions(sorted(with.to_vec()));
            catalog
                .publish(DefinitionDescriptorV1::Implementation(owner.clone()))
                .unwrap()
        };
        let mut ids: Vec<_> = base
            .rebinds
            .values()
            .copied()
            .filter(|id| *id != first)
            .collect();
        let partial = install(&ids);
        let absent = install(&[unrelated]);
        ids.push(other);
        let replaced = install(&ids);
        ids.push(first);
        let both = install(&ids);
        catalog.compile_single_rebind(rule).unwrap();
        assert!(!catalog.single_rebinds.contains_key(&(rule.module, partial)));
        assert!(!catalog.single_rebinds.contains_key(&(rule.module, absent)));
        assert_eq!(
            catalog.single_rebinds[&(rule.module, replaced)].rebinds[wire],
            other
        );
        assert_eq!(
            catalog.single_rebinds[&(rule.module, both)].rebinds[wire],
            first.min(other)
        );
    }

    #[test]
    fn family_rebind_requires_every_predecessor_interface_to_be_active() {
        let catalog = release_catalog().unwrap();
        let rule = additions::PRIVATE_SPONSORSHIP;
        let before = &catalog.baseline;
        let successor = catalog.single_rebind_for(before, rule).unwrap();
        assert_eq!(successor.rebinds.len(), rule.rebinds.len());
        assert!(rule.rebinds.len() > 1);
        for wire in rule.rebinds {
            let mut partial = before.clone();
            let interface = successor.rebinds[wire];
            let at = partial.active.binary_search(&interface).unwrap();
            partial.active.remove(at);
            assert!(catalog.single_rebind_for(&partial, rule).is_err(), "{wire}");
        }
    }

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
    fn application_polls_require_the_selected_unrestricted_metadata_owner() {
        let catalog = release_catalog().unwrap();
        let before = &catalog.baseline;
        assert!(!application_polls_enabled(before).unwrap());
        let (mut after, published) = catalog
            .build_foundation(&[APPLICATION_POLLS.module])
            .unwrap();
        after.check_closure(&published).unwrap();
        assert!(application_polls_enabled(&after).unwrap());
        assert_eq!(after.installed_storage, before.installed_storage);
        assert_eq!(after.bindings.len(), before.bindings.len());
        assert!(
            catalog
                .single_rebind_for(&after, APPLICATION_POLLS)
                .is_err()
        );

        let at = after
            .bindings
            .iter()
            .position(|b| b.wire_id == APPLICATION_POLLS.rebinds[0])
            .unwrap();
        let selected = &after.bindings[at];
        assert_eq!(selected.interface, before.bindings[at].interface);
        let mut inactive = before.clone();
        inactive.bindings[at] = selected.clone();
        assert!(application_polls_enabled(&inactive).is_err());
        for definition in [selected.interface, selected.implementation] {
            let mut closed = after.clone();
            closed.restrictions.push(RestrictionEntryV1 {
                definition,
                restriction: RestrictionV1::AdmissionClosed(2),
            });
            assert!(!application_polls_enabled(&closed).unwrap());
        }
        after.bindings[at] = before.bindings[at].clone();
        assert_eq!(after.bindings, before.bindings);
        assert!(!application_polls_enabled(&after).unwrap());
    }

    #[test]
    fn threshold_polls_are_chosen_only_at_genesis() {
        let catalog = release_catalog().unwrap();
        let (selected, definitions) = catalog
            .build_foundation(&[
                additions::PARLIAMENT_ANONYMOUS.module,
                additions::MLDSA_THRESHOLD_POLLS.module,
            ])
            .unwrap();
        selected.check_closure(&definitions).unwrap();
        assert!(application_polls_enabled(&selected).unwrap());
        assert!(mldsa_poll_owner(&selected).unwrap());
        assert!(threshold_poll_owner(&selected).unwrap());
        assert!(preserves_poll_foundation(&selected, &selected).unwrap());
        for owner in [APPLICATION_POLLS, additions::MLDSA_APPLICATION_POLLS] {
            let (other, _) = catalog.build_foundation(&[owner.module]).unwrap();
            assert!(!threshold_poll_owner(&other).unwrap());
            assert!(!preserves_poll_foundation(&selected, &other).unwrap());
            assert!(!preserves_poll_foundation(&other, &selected).unwrap());
            assert!(preserves_poll_foundation(&catalog.baseline, &other).unwrap());
        }
    }

    #[test]
    fn mldsa_poll_policy_requires_its_own_governed_owner() {
        let catalog = release_catalog().unwrap();
        let strict = additions::MLDSA_APPLICATION_POLLS;
        let (ordinary, _) = catalog
            .build_foundation(&[APPLICATION_POLLS.module])
            .unwrap();
        let (mut selected, definitions) = catalog.build_foundation(&[strict.module]).unwrap();
        selected.check_closure(&definitions).unwrap();
        assert_ne!(ordinary.id().unwrap(), selected.id().unwrap());
        assert!(!mldsa_poll_owner(&catalog.baseline).unwrap());
        assert!(!mldsa_poll_owner(&ordinary).unwrap());
        assert!(mldsa_poll_owner(&selected).unwrap());
        assert!(application_polls_enabled(&selected).unwrap());
        assert!(catalog.single_rebind_for(&ordinary, strict).is_err());
        assert!(
            catalog
                .single_rebind_for(&selected, APPLICATION_POLLS)
                .is_err()
        );
        let owner = selected
            .bindings
            .iter()
            .find(|binding| binding.wire_id == strict.rebinds[0])
            .unwrap();
        selected.restrictions.push(RestrictionEntryV1 {
            definition: owner.implementation,
            restriction: RestrictionV1::AdmissionClosed(2),
        });
        assert!(!application_polls_enabled(&selected).unwrap());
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
