//! Immutable service compositions for certified native game-transfer completion custody.

use super::*;
use iroha_data_model::runtime::definition::DefinitionKind;
use iroha_data_model::runtime::native_game::{SERVICE, SERVICE_CLOSURE};

#[derive(Clone, Debug)]
pub(super) struct Composition {
    pub(super) services: DefinitionId,
    pub(super) replacements: BTreeMap<DefinitionId, DefinitionId>,
    pub(super) addition: AdditionDefinitions,
    pub(super) prerequisites: Vec<AdditionDefinitions>,
}

fn failure(reason: impl Into<String>) -> CatalogError {
    CatalogError::Addition {
        module: additions::NATIVE_GAME_CAPTURE.module.into(),
        reason: reason.into(),
    }
}

/// Recompose a touched-storage list compiled over the baseline family for another family: keep
/// the storage the definition adds itself, take every namespace the family's bundle provides from
/// that bundle (Ironwood replaces several storage owners), and add the capture's own storage, so
/// the selection never installs one namespace twice.
fn recompose_touched(
    definitions: &BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    touched: &mut Vec<DefinitionId>,
    inherited: &[DefinitionId],
    capture: DefinitionId,
) {
    let inherited_namespaces: BTreeSet<&str> = inherited
        .iter()
        .filter_map(|id| storage_namespace(definitions, id))
        .collect();
    touched.retain(|id| {
        storage_namespace(definitions, id)
            .is_none_or(|namespace| !inherited_namespaces.contains(namespace))
    });
    touched.extend(inherited.iter().copied().chain([capture]));
    *touched = sorted(core::mem::take(touched));
}

/// Rebind interfaces invoked by a definition compiled over the baseline family to the interface
/// the family's bundle provides for the same wire ID (Ironwood republishes several), keeping the
/// invoked wire set unchanged, so the selection never activates two interfaces for one wire.
fn rebind_invokes(
    definitions: &BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    invokes: &mut Vec<DefinitionId>,
    family: &[DefinitionId],
) {
    let by_wire: BTreeMap<&str, DefinitionId> = family
        .iter()
        .filter_map(|id| interface_wire(definitions, id).map(|wire| (wire, *id)))
        .collect();
    for id in invokes.iter_mut() {
        if let Some(replacement) =
            interface_wire(definitions, id).and_then(|wire| by_wire.get(wire))
        {
            *id = *replacement;
        }
    }
    *invokes = sorted(core::mem::take(invokes));
}

/// Wire ID of a compiled interface definition; `None` for every other definition kind.
fn interface_wire<'a>(
    definitions: &'a BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    id: &DefinitionId,
) -> Option<&'a str> {
    match definitions.get(id) {
        Some(DefinitionDescriptorV1::Interface(interface)) => Some(interface.wire_id.as_str()),
        _ => None,
    }
}

/// Namespace of a compiled storage definition; `None` for every other definition kind.
fn storage_namespace<'a>(
    definitions: &'a BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    id: &DefinitionId,
) -> Option<&'a str> {
    match definitions.get(id) {
        Some(DefinitionDescriptorV1::Storage(storage)) => Some(storage.namespace.as_str()),
        _ => None,
    }
}

impl ReleaseCatalog {
    /// Compile every currently supported native service family before publishing migrations.
    pub(super) fn compile_native_game_capture(&mut self) -> Result<(), CatalogError> {
        let Some(base) = self
            .additions
            .iter()
            .find(|addition| addition.module == additions::NATIVE_GAME_CAPTURE.module)
            .cloned()
        else {
            return Ok(());
        };
        let prerequisites: Vec<_> = self
            .additions
            .iter()
            .take_while(|addition| addition.module != additions::GAME_PARTITIONS.module)
            .chain(
                self.additions
                    .iter()
                    .filter(|addition| addition.module == additions::GAME_PARTITIONS.module),
            )
            .cloned()
            .collect();
        let original = self.definitions.clone();
        let storage = base.storage["world.runtime_game_transfers"];
        for (profile, descriptor) in &original {
            let DefinitionDescriptorV1::ServicesProfile(services) = descriptor else {
                continue;
            };
            if services.services.iter().any(|entry| entry.name == SERVICE) {
                continue;
            }
            let Some(bundle) = original.values().find_map(|descriptor| {
                let DefinitionDescriptorV1::Implementation(implementation) = descriptor else {
                    return None;
                };
                (implementation.services_profile == *profile
                    && matches!(&implementation.code, ImplementationCodeV1::Native { module, .. }
                        if matches!(module.as_str(), BASELINE_MODULE | LIFECYCLE_MODULE | "iroha.ironwood.v1")))
                    .then(|| implementation.clone())
            }) else {
                continue;
            };
            let mut services = services.clone();
            services.services.push(ServiceEntryV1 {
                name: SERVICE.into(),
                reference_closure: iroha_crypto::Hash::new(SERVICE_CLOSURE).into(),
            });
            services.services.sort_by(|a, b| a.name.cmp(&b.name));
            let services = self.publish(DefinitionDescriptorV1::ServicesProfile(services))?;
            let mut replacements = BTreeMap::new();
            for (id, descriptor) in &original {
                let DefinitionDescriptorV1::Implementation(implementation) = descriptor else {
                    continue;
                };
                if implementation.services_profile != *profile {
                    continue;
                }
                if !matches!(implementation.code, ImplementationCodeV1::Native { .. }) {
                    continue;
                }
                let mut implementation = implementation.clone();
                implementation.services_profile = services;
                for touched in [
                    &mut implementation.reads,
                    &mut implementation.writes,
                    &mut implementation.scans,
                ] {
                    declare(touched, [storage]);
                }
                replacements.insert(
                    *id,
                    self.publish(DefinitionDescriptorV1::Implementation(implementation))?,
                );
            }
            let mut selected_prerequisites = Vec::new();
            for prerequisite in &prerequisites {
                let Some(DefinitionDescriptorV1::Implementation(mut implementation)) =
                    original.get(&prerequisite.implementation).cloned()
                else {
                    return Err(failure("game prerequisite implementation is not compiled"));
                };
                implementation.services_profile = services;
                for (touched, inherited) in [
                    (&mut implementation.reads, &bundle.reads),
                    (&mut implementation.writes, &bundle.writes),
                    (&mut implementation.scans, &bundle.scans),
                ] {
                    recompose_touched(&original, touched, inherited, storage);
                }
                rebind_invokes(&original, &mut implementation.invokes, &bundle.invokes);
                let mut prerequisite = prerequisite.clone();
                prerequisite.implementation =
                    self.publish(DefinitionDescriptorV1::Implementation(implementation))?;
                selected_prerequisites.push(prerequisite);
            }
            let mut interfaces = BTreeMap::new();
            for (wire, id) in &base.interfaces {
                let Some(DefinitionDescriptorV1::Interface(mut interface)) =
                    original.get(id).cloned()
                else {
                    return Err(failure("native-game interface is not compiled"));
                };
                interface.events.clone_from(&bundle.events);
                interfaces.insert(
                    *wire,
                    self.publish(DefinitionDescriptorV1::Interface(interface))?,
                );
            }
            let rebinds = base.rebinds.clone();
            let Some(DefinitionDescriptorV1::Implementation(mut implementation)) =
                original.get(&base.implementation).cloned()
            else {
                return Err(failure("native-game implementation is not compiled"));
            };
            implementation.entrypoint = EntrypointV1::Instructions(sorted(
                interfaces
                    .values()
                    .chain(rebinds.values())
                    .copied()
                    .collect(),
            ));
            implementation.services_profile = services;
            for (touched, inherited) in [
                (&mut implementation.reads, &bundle.reads),
                (&mut implementation.writes, &bundle.writes),
                (&mut implementation.scans, &bundle.scans),
            ] {
                recompose_touched(&original, touched, inherited, storage);
            }
            implementation.events = bundle.events;
            implementation.permissions = bundle.permissions;
            implementation.parameters = bundle.parameters;
            implementation
                .invokes
                .retain(|id| !base.interfaces.values().any(|old| old == id));
            rebind_invokes(&original, &mut implementation.invokes, &bundle.invokes);
            implementation.invokes.extend(bundle.invokes);
            implementation.invokes.extend(interfaces.values().copied());
            implementation.invokes = sorted(implementation.invokes.into_vec());
            let implementation =
                self.publish(DefinitionDescriptorV1::Implementation(implementation))?;
            self.native_game_capture_compositions.insert(
                *profile,
                Composition {
                    services,
                    replacements,
                    prerequisites: selected_prerequisites,
                    addition: AdditionDefinitions {
                        module: base.module,
                        implementation,
                        interfaces,
                        rebinds,
                        storage: base.storage.clone(),
                        kernel: None,
                    },
                },
            );
        }
        Ok(())
    }

    /// Draft an ordinary governed transition to the compiled game service, preserving the
    /// current root's other selections. Game prerequisites enter atomically with captured transfer semantics.
    pub(super) fn draft_native_game_capture(
        &self,
        current: &RootSelectionV1,
        published: &impl DefinitionLookup,
        network: NetworkId,
        effective_height: u64,
        qualification: [u8; 32],
    ) -> Result<ChangeSetV1, CatalogError> {
        current.check_closure(&self.definitions)?;
        let composition = self
            .native_game_capture_compositions
            .get(&current.services_profile)
            .ok_or_else(|| failure("no compiled native-game successor for this profile"))?;
        let addition = &composition.addition;
        let mut successor = current.clone();
        successor.services_profile = composition.services;
        let mut transitions = Vec::new();
        for storage in addition.storage.values() {
            if current.installed_storage.binary_search(storage).is_ok() {
                return Err(failure("native-game storage is already installed"));
            }
            successor.installed_storage.push(*storage);
            transitions.push(SelectionTransitionV1::InstallStorage(*storage));
        }
        successor.installed_storage = sorted(successor.installed_storage);
        for id in &mut successor.active {
            if matches!(
                self.definitions.get(id),
                Some(DefinitionDescriptorV1::Implementation(_))
            ) {
                if current
                    .restrictions
                    .iter()
                    .any(|entry| entry.definition == *id)
                {
                    return Err(failure(
                        "resolve restrictions on replaced implementations before the custody transition",
                    ));
                }
                let replacement = composition.replacements.get(id).ok_or_else(|| {
                    failure("selected implementation has no compiled custody successor")
                })?;
                transitions.push(SelectionTransitionV1::Restrict {
                    definition: *id,
                    restriction: RestrictionKindV1::Disabled,
                });
                transitions.push(SelectionTransitionV1::Deactivate(*id));
                transitions.push(SelectionTransitionV1::Activate(*replacement));
                *id = *replacement;
            }
        }
        for prerequisite in &composition.prerequisites {
            for storage in prerequisite.storage.values() {
                if successor.installed_storage.binary_search(storage).is_err() {
                    successor.installed_storage.push(*storage);
                    successor.installed_storage.sort_unstable();
                    transitions.push(SelectionTransitionV1::InstallStorage(*storage));
                }
            }
            for id in prerequisite
                .interfaces
                .values()
                .chain([&prerequisite.implementation])
            {
                if !successor.active.contains(id) {
                    successor.active.push(*id);
                    transitions.push(SelectionTransitionV1::Activate(*id));
                }
            }
        }
        successor.active.extend(
            addition
                .interfaces
                .values()
                .chain([&addition.implementation])
                .copied(),
        );
        successor.active = sorted(successor.active);
        for id in addition
            .interfaces
            .values()
            .chain([&addition.implementation])
        {
            transitions.push(SelectionTransitionV1::Activate(*id));
        }
        for binding in &mut successor.bindings {
            binding.implementation = *composition
                .replacements
                .get(&binding.implementation)
                .ok_or_else(|| failure("selected binding has no compiled custody successor"))?;
        }
        for prerequisite in &composition.prerequisites {
            for (wire, interface) in &prerequisite.interfaces {
                if let Some(binding) = successor
                    .bindings
                    .iter()
                    .find(|binding| binding.wire_id == *wire)
                {
                    if binding.interface != *interface {
                        return Err(failure(
                            "selected game prerequisite has a different immutable interface",
                        ));
                    }
                } else {
                    successor.bindings.push(BindingV1 {
                        wire_id: (*wire).into(),
                        interface: *interface,
                        implementation: prerequisite.implementation,
                    });
                }
            }
        }
        for (wire, interface) in addition.interfaces.iter().chain(&addition.rebinds) {
            successor
                .bindings
                .retain(|binding| binding.wire_id != *wire);
            successor.bindings.push(BindingV1 {
                wire_id: (*wire).into(),
                interface: *interface,
                implementation: addition.implementation,
            });
        }
        successor.bindings.sort_by(|a, b| a.wire_id.cmp(&b.wire_id));
        transitions.extend(
            successor
                .bindings
                .iter()
                .cloned()
                .map(SelectionTransitionV1::Bind),
        );
        transitions.push(SelectionTransitionV1::SetServicesProfile(
            composition.services,
        ));
        let mut pending: Vec<_> = successor
            .active
            .iter()
            .chain(&successor.installed_storage)
            .copied()
            .chain([
                successor.kernel,
                successor.commitment_profile,
                successor.services_profile,
            ])
            .collect();
        let mut needed = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !needed.insert(id) {
                continue;
            }
            let descriptor = self
                .definitions
                .get(&id)
                .ok_or_else(|| failure("game completion dependency is absent"))?;
            for (kind, dependency) in descriptor.typed_dependencies() {
                // The original game interfaces keep their immutable event and codec
                // definitions even when the selected native family has newer ones.
                // Retain that exact declared closure instead of rewriting the interfaces.
                if kind == DefinitionKind::Storage {
                    if !successor.installed_storage.contains(&dependency) {
                        successor.installed_storage.push(dependency);
                        transitions.push(SelectionTransitionV1::InstallStorage(dependency));
                    }
                } else if kind == DefinitionKind::ServicesProfile {
                    if dependency != successor.services_profile {
                        return Err(failure(
                            "game completion depends on a foreign services profile",
                        ));
                    }
                } else if !successor.active.contains(&dependency) {
                    successor.active.push(dependency);
                    transitions.push(SelectionTransitionV1::Activate(dependency));
                }
                pending.push(dependency);
            }
        }
        successor.active = sorted(successor.active);
        successor.installed_storage = sorted(successor.installed_storage);
        successor.check_closure(&self.definitions)?;
        let publish = needed
            .into_iter()
            .filter(|id| published.definition(id).is_none())
            .map(|id| self.definitions[&id].clone())
            .collect();
        let change = ChangeSetV1 {
            network,
            root: RootScopeV1::Universal,
            predecessor: current.id()?,
            successor: successor.id()?,
            effective_height,
            publish,
            transitions,
            qualification,
        };
        change
            .apply(current, published)
            .map_err(|error| failure(error.to_string()))?;
        Ok(change)
    }
}

/// Accept the old game's dependencies only inside the complete immutable capture composition.
pub(super) fn selected_capture(
    selection: &RootSelectionV1,
    definitions: &impl DefinitionLookup,
) -> bool {
    if selection.check_closure(definitions).is_err() {
        return false;
    }
    let Some(DefinitionDescriptorV1::ServicesProfile(services)) =
        definitions.definition(&selection.services_profile)
    else {
        return false;
    };
    if !services.services.iter().any(|entry| {
        entry.name == SERVICE
            && entry.reference_closure == <[u8; 32]>::from(iroha_crypto::Hash::new(SERVICE_CLOSURE))
    }) {
        return false;
    }
    for (module, namespace) in [
        (additions::GAME_PARTITIONS.module, "world.game_partitions"),
        (
            additions::NATIVE_GAME_CAPTURE.module,
            "world.runtime_game_transfers",
        ),
    ] {
        if !selection.installed_storage.iter().any(|id| matches!(definitions.definition(id), Some(DefinitionDescriptorV1::Storage(storage)) if storage.namespace == namespace && storage.invariants == addition_digest(module, &[b"storage", namespace.as_bytes()]))) {
            return false;
        }
    }
    let expected_code = ImplementationCodeV1::Native {
        module: additions::NATIVE_GAME_CAPTURE.module.into(),
        reference_closure: addition_digest(
            additions::NATIVE_GAME_CAPTURE.module,
            &[b"implementation"],
        ),
    };
    let mut owner = None;
    for wire in additions::NATIVE_GAME_CAPTURE
        .instructions
        .iter()
        .chain(additions::NATIVE_GAME_CAPTURE.rebinds)
    {
        let Some(binding) = selection
            .bindings
            .iter()
            .find(|binding| binding.wire_id == *wire)
        else {
            return false;
        };
        if owner.is_some_and(|id| id != binding.implementation) {
            return false;
        }
        owner = Some(binding.implementation);
        if !matches!(definitions.definition(&binding.implementation), Some(DefinitionDescriptorV1::Implementation(implementation)) if implementation.code == expected_code && implementation.services_profile == selection.services_profile)
        {
            return false;
        }
    }
    // Partition installation, seeding and stepping keep the original native owner under the
    // selected service, which enforces the transfer lock. No foreign handler qualifies here.
    additions::GAME_PARTITIONS.instructions.iter()
        .filter(|wire| !additions::NATIVE_GAME_CAPTURE.rebinds.contains(wire))
        .all(|wire| selection.bindings.iter().find(|binding| binding.wire_id == *wire).is_some_and(|binding| {
            matches!(definitions.definition(&binding.implementation), Some(DefinitionDescriptorV1::Implementation(implementation))
                if implementation.code == ImplementationCodeV1::Native {
                    module: additions::GAME_PARTITIONS.module.into(),
                    reference_closure: addition_digest(additions::GAME_PARTITIONS.module, &[b"implementation"]),
                } && implementation.services_profile == selection.services_profile)
        }))
}

impl ReleaseCatalog {
    /// Kernel lifecycle tables compose after game exactly as their already compiled predecessors.
    pub(super) fn compile_runtime_lifecycle_after_native_game(
        &mut self,
    ) -> Result<(), CatalogError> {
        let previous = self.runtime_lifecycle_compositions.clone();
        for (profile, composition) in &self.native_game_capture_compositions {
            let Some(mut lifecycle) = previous.get(profile).cloned() else {
                continue;
            };
            lifecycle.implementation = *composition
                .replacements
                .get(&lifecycle.implementation)
                .ok_or_else(|| failure("kernel lifecycle has no compiled native-game successor"))?;
            self.runtime_lifecycle_compositions
                .insert(composition.services, lifecycle);
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn network() -> NetworkId {
        NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed([72; 32]),
        ))
    }

    fn select(catalog: &ReleaseCatalog, before: &RootSelectionV1, module: &str) -> RootSelectionV1 {
        catalog
            .activation(module, before, &catalog.definitions, network(), 50, [2; 32])
            .unwrap_or_else(|error| panic!("{module}: {error}"))
            .apply(before, &catalog.definitions)
            .unwrap()
            .selection
    }

    #[test]
    fn game_capture_installs_both_tables_atomically_without_changing_baseline() {
        let catalog = release_catalog().unwrap();
        let baseline = catalog.baseline.clone();
        for wire in additions::NATIVE_GAME_CAPTURE.instructions {
            assert!(
                !baseline
                    .bindings
                    .iter()
                    .any(|binding| binding.wire_id == *wire)
            );
        }
        assert!(!selected_capture(&baseline, &catalog.definitions));
        let selected = select(catalog, &baseline, additions::NATIVE_GAME_CAPTURE.module);
        assert_eq!(catalog.baseline, baseline);
        assert_eq!(catalog.unsupported(&selected), None);
        assert!(selected_capture(&selected, &catalog.definitions));
        assert_eq!(
            unqualified_native_activation(&baseline, &selected, &catalog.definitions),
            None
        );
        let game = catalog
            .additions
            .iter()
            .find(|addition| addition.module == additions::GAME_PARTITIONS.module)
            .unwrap();
        let captures = catalog
            .additions
            .iter()
            .find(|addition| addition.module == additions::NATIVE_GAME_CAPTURE.module)
            .unwrap();
        for id in game.storage.values().chain(captures.storage.values()) {
            assert!(baseline.installed_storage.binary_search(id).is_err());
            assert!(selected.installed_storage.binary_search(id).is_ok());
        }
        assert!(
            catalog
                .activation(
                    additions::NATIVE_GAME_CAPTURE.module,
                    &selected,
                    &catalog.definitions,
                    network(),
                    51,
                    [2; 32]
                )
                .is_err()
        );
    }

    #[test]
    fn game_capture_qualification_requires_every_exact_binding_and_service() {
        let catalog = release_catalog().unwrap();
        let endorsed = select(
            catalog,
            &catalog.baseline,
            additions::ENDORSED_RUNTIME_UPGRADE_PROPOSAL.module,
        );
        let legacy = select(catalog, &endorsed, additions::GAME_PARTITIONS.module);
        assert!(unqualified_native_activation(&endorsed, &legacy, &catalog.definitions).is_some());
        let selected = select(
            catalog,
            &catalog.baseline,
            additions::NATIVE_GAME_CAPTURE.module,
        );
        for wire in additions::NATIVE_GAME_CAPTURE
            .instructions
            .iter()
            .chain(additions::NATIVE_GAME_CAPTURE.rebinds)
        {
            let mut incomplete = selected.clone();
            incomplete
                .bindings
                .retain(|binding| binding.wire_id != *wire);
            assert!(
                !selected_capture(&incomplete, &catalog.definitions),
                "missing {wire}"
            );
            assert!(
                unqualified_native_activation(&catalog.baseline, &incomplete, &catalog.definitions)
                    .is_some()
            );
        }
        let mut wrong = selected.clone();
        wrong.services_profile = catalog.baseline.services_profile;
        assert!(!selected_capture(&wrong, &catalog.definitions));
        let mut changed = catalog.definitions.clone();
        let Some(DefinitionDescriptorV1::ServicesProfile(profile)) =
            changed.get_mut(&selected.services_profile)
        else {
            panic!("services");
        };
        profile
            .services
            .iter_mut()
            .find(|entry| entry.name == SERVICE)
            .unwrap()
            .reference_closure = [91; 32];
        assert!(!selected_capture(&selected, &changed));
    }

    #[test]
    fn consent_escrow_and_game_rebind_original_native_owners_with_their_storage() {
        let catalog = release_catalog().unwrap();
        for family in [&catalog.baseline, &catalog.lifecycle] {
            let profile = family.services_profile;
            let consent = &catalog.deferred_consent_compositions[&profile];
            let escrow = &catalog.native_escrow_capture_compositions[&profile];
            let game = &catalog.native_game_capture_compositions[&profile];
            let owners: BTreeSet<_> = family.bindings.iter().map(|b| b.implementation).collect();
            assert!(!owners.is_empty());
            for (services, replacements, storage) in [
                (
                    consent.services,
                    &consent.replacements,
                    consent.addition.storage["world.runtime_deferred_consents"],
                ),
                (
                    escrow.services,
                    &escrow.replacements,
                    escrow.addition.storage["world.runtime_escrow_captures"],
                ),
                (
                    game.services,
                    &game.replacements,
                    game.addition.storage["world.runtime_game_transfers"],
                ),
            ] {
                assert_ne!(services, profile);
                for id in &owners {
                    let DefinitionDescriptorV1::Implementation(owner) = &catalog.definitions[id]
                    else {
                        panic!("expected a native instruction owner");
                    };
                    assert!(matches!(owner.code, ImplementationCodeV1::Native { .. }));
                    assert_eq!(owner.services_profile, profile);
                    let mut expected = owner.clone();
                    expected.services_profile = services;
                    for touched in [
                        &mut expected.reads,
                        &mut expected.writes,
                        &mut expected.scans,
                    ] {
                        *touched = sorted(touched.iter().copied().chain([storage]).collect());
                    }
                    assert_eq!(
                        catalog.definitions[&replacements[id]],
                        DefinitionDescriptorV1::Implementation(expected)
                    );
                }
            }
        }
    }

    #[test]
    fn recomposed_capture_and_prerequisites_touch_each_storage_namespace_once() {
        // Over Ironwood the capture and its prerequisites inherit the replaced storage owners,
        // never both copies.
        let catalog = release_catalog().unwrap();
        assert!(!catalog.native_game_capture_compositions.is_empty());
        for composition in catalog.native_game_capture_compositions.values() {
            for prerequisite in composition
                .prerequisites
                .iter()
                .chain(core::iter::once(&composition.addition))
            {
                let Some(DefinitionDescriptorV1::Implementation(implementation)) =
                    catalog.definitions.get(&prerequisite.implementation)
                else {
                    panic!(
                        "{}: recomposed prerequisite is not compiled",
                        prerequisite.module
                    );
                };
                let mut wires = BTreeSet::new();
                for id in &implementation.invokes {
                    if let Some(wire) = interface_wire(&catalog.definitions, id) {
                        assert!(
                            wires.insert(wire),
                            "{}: {wire} is invoked through two interfaces",
                            prerequisite.module
                        );
                    }
                }
                for touched in [
                    &implementation.reads,
                    &implementation.writes,
                    &implementation.scans,
                ] {
                    let mut namespaces = BTreeSet::new();
                    for id in touched {
                        if let Some(namespace) = storage_namespace(&catalog.definitions, id) {
                            assert!(
                                namespaces.insert(namespace),
                                "{}: {namespace} is touched twice",
                                prerequisite.module
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn game_capture_composes_with_existing_services_kernel_lifecycle_and_contract_profile() {
        let catalog = release_catalog().unwrap();
        let mut families = vec![catalog.baseline.clone(), catalog.lifecycle.clone()];
        if let Some(ironwood) = &catalog.ironwood {
            families.push(ironwood.selection.clone());
            let mut draft = catalog.clone();
            families.push(draft.lifecycle_successor(&ironwood.selection).unwrap());
        }
        for original in families.clone() {
            let escrow = select(catalog, &original, additions::NATIVE_ESCROW_CAPTURE.module);
            let consent = select(catalog, &escrow, additions::DEFERRED_CONSENT.module);
            families.push(escrow);
            families.push(consent.clone());
            families.push(select(
                catalog,
                &consent,
                additions::NATIVE_AMX_CAPTURE.module,
            ));
        }
        for family in families {
            let captured = select(catalog, &family, additions::NATIVE_GAME_CAPTURE.module);
            assert!(selected_capture(&captured, &catalog.definitions));
            assert_eq!(catalog.unsupported(&captured), None);
            let after = select(catalog, &captured, additions::RUNTIME_LIFECYCLE.module);
            let lifecycle = select(catalog, &family, additions::RUNTIME_LIFECYCLE.module);
            let before = select(catalog, &lifecycle, additions::NATIVE_GAME_CAPTURE.module);
            assert_eq!(after, before);
            let contract = select(catalog, &after, additions::CONTRACT_LIFECYCLE.module);
            assert_eq!(contract.services_profile, after.services_profile);
            assert!(selected_capture(&contract, &catalog.definitions));
            assert_eq!(catalog.unsupported(&contract), None);
        }
    }
}
