//! Selection of the distinct G3 runtime enactment result owner (N14), and the one
//! activation of the anonymous Parliament family that composes it.
//!
//! A root selects the owner only when its selection installs the anonymous Parliament family
//! together with its committed receipt table (`world.parliament_anonymous_runtime_enactments`)
//! and its exact compiled services profile names
//! [`RUNTIME_ENACTMENT_RESULT_SERVICE_V1`] with exactly the reference closure of
//! [`RUNTIME_ENACTMENT_RESULT_SERVICE_CLOSURE_V1`]. A matching name with another closure is
//! refused, never treated as absence.
//!
//! The release composes the service with the family over every compiled native services
//! profile ([`ReleaseCatalog::compose_service_addition`]), and the family's only activation
//! ([`ReleaseCatalog::activation`]) moves the root to that composition: the family is never
//! active without its result owner. The same change set closes admission of new timed-OVN
//! work on the two baseline Parliament interfaces the predecessor binds
//! (`specs/parliament_private_ballot_design.md` §12.3, "Retirement is governed"). Production
//! authority for an attempt is separate (its purpose), so selecting the owner enacts nothing
//! by itself.

use iroha_data_model::{
    governance::anonymous_ballot::{
        RUNTIME_ENACTMENT_RESULT_SERVICE_CLOSURE_V1, RUNTIME_ENACTMENT_RESULT_SERVICE_V1,
    },
    isi::governance::{CreateParliamentGovernanceAttemptV1, SubmitParliamentLifecycleTransitionV1},
};

use super::*;

/// The baseline wire IDs of timed-OVN Parliament admission, which the family's activation
/// closes.
pub(crate) const TIMED_OVN_ADMISSION_WIRE_IDS: [&str; 2] = [
    CreateParliamentGovernanceAttemptV1::WIRE_ID,
    SubmitParliamentLifecycleTransitionV1::WIRE_ID,
];

fn failure(reason: &str) -> CatalogError {
    CatalogError::Addition {
        module: additions::PARLIAMENT_ANONYMOUS.module.into(),
        reason: reason.into(),
    }
}

impl ReleaseCatalog {
    /// Compose the family with its G3 result service over every compiled native services
    /// profile. It runs before the Spartan compilation, so a root that activated the family
    /// can still draft the Spartan addition.
    pub(super) fn compile_parliament_anonymous(&mut self) -> Result<(), CatalogError> {
        self.parliament_anonymous_compositions = self.compose_service_addition(
            additions::PARLIAMENT_ANONYMOUS.module,
            ServiceEntryV1 {
                name: RUNTIME_ENACTMENT_RESULT_SERVICE_V1.into(),
                reference_closure: reference_closure(),
            },
            None,
            // Economic attempt creation declares the same tables explicitly.
            // Other native owners do not acquire access to Parliament storage.
            false,
        )?;
        // Select the same owner as the reverse order (install keys, then Parliament).
        // Neither ordering adds signing keys to the Parliament bootstrap itself.
        let baseline = self.baseline.services_profile;
        if let Some(composition) = self.parliament_anonymous_compositions.get(&baseline)
            && let Some((mut storage, mut keys)) =
                self.signing_key_compositions.get(&baseline).cloned()
        {
            keys.implementation = *composition
                .replacements
                .get(&keys.implementation)
                .ok_or_else(|| failure("missing Parliament signing-key implementation"))?;
            storage.extend(composition.addition.storage.values().copied());
            storage.sort_unstable();
            self.signing_key_compositions
                .insert(composition.services, (storage, keys));
        }
        Ok(())
    }

    /// Derive the economic interface from each native anonymous owner. General
    /// profiles can replace events, permissions, storage and callable interfaces
    /// in addition to changing the services ID. Inherit those exact dependencies
    /// and grant access to the economic table only to this additional handler.
    pub(super) fn compile_parliament_economics(&mut self) -> Result<(), CatalogError> {
        let Some(base) = self
            .additions
            .iter()
            .find(|a| a.module == additions::PARLIAMENT_ECONOMICS.module)
            .cloned()
        else {
            return Ok(());
        };
        let Some(DefinitionDescriptorV1::Implementation(template)) =
            self.definitions.get(&base.implementation)
        else {
            return Err(failure("missing economic implementation template"));
        };
        let code = template.code.clone();
        let mut access = build_memo::AccessProjection::new(base.storage.values().copied());
        let mut owners = Vec::new();
        for (id, item) in &self.definitions {
            if let DefinitionDescriptorV1::Implementation(owner) = item
                && matches!(&owner.code, ImplementationCodeV1::Native { module, .. }
                    if module == additions::PARLIAMENT_ANONYMOUS.module)
                && self.service_enabled(
                    owner.services_profile,
                    RUNTIME_ENACTMENT_RESULT_SERVICE_V1,
                    reference_closure(),
                )?
            {
                owners.push(*id);
            }
        }
        for id in owners {
            let DefinitionDescriptorV1::Implementation(mut owner) = self.definitions[&id].clone()
            else {
                return Err(failure("missing compiled Parliament owner"));
            };
            let mut economic = base.clone();
            for interface in economic.interfaces.values_mut() {
                let DefinitionDescriptorV1::Interface(mut desc) =
                    self.definitions[interface].clone()
                else {
                    return Err(failure("missing economic interface"));
                };
                desc.events.clone_from(&owner.events);
                *interface = self.publish(DefinitionDescriptorV1::Interface(desc))?;
            }
            owner.code = code.clone();
            owner.entrypoint =
                EntrypointV1::Instructions(sorted(economic.interfaces.values().copied().collect()));
            owner.reads = access.project(&owner.reads, &mut self.memo);
            owner.writes = access.project(&owner.writes, &mut self.memo);
            owner.scans = access.project(&owner.scans, &mut self.memo);
            owner.invokes = sorted(
                owner
                    .invokes
                    .iter()
                    .chain(economic.interfaces.values())
                    .copied()
                    .collect(),
            );
            economic.implementation =
                self.publish(DefinitionDescriptorV1::Implementation(owner))?;
            self.parliament_economic_owners.insert(id, economic);
        }
        Ok(())
    }

    /// A root cannot borrow another profile's economic authority. All
    /// anonymous wires must still name the same compiled servicing family.
    pub(super) fn parliament_economics_for(
        &self,
        current: &RootSelectionV1,
    ) -> Result<&AdditionDefinitions, CatalogError> {
        let missing = || CatalogError::Addition {
            module: additions::PARLIAMENT_ECONOMICS.module.into(),
            reason:
                "economic operations require the compiled Parliament result service and storage"
                    .into(),
        };
        let owner = |wire: &str| {
            current
                .bindings
                .iter()
                .find(|entry| entry.wire_id == wire)
                .map(|entry| entry.implementation)
        };
        let wires = additions::PARLIAMENT_ANONYMOUS.instructions;
        let id = wires
            .first()
            .and_then(|wire| owner(wire))
            .ok_or_else(missing)?;
        if !wires.iter().all(|wire| owner(wire) == Some(id)) {
            return Err(missing());
        }
        self.parliament_economic_owners.get(&id).ok_or_else(missing)
    }

    /// The family's one activation from `current`: the composition for its services profile,
    /// then `AdmissionClosed` from `effective_height` on each interface `current` binds to a
    /// timed-OVN admission wire ID, preserving stronger existing restrictions.
    pub(super) fn draft_parliament_anonymous(
        &self,
        current: &RootSelectionV1,
        published: &impl DefinitionLookup,
        network: NetworkId,
        effective_height: u64,
        qualification: [u8; 32],
    ) -> Result<ChangeSetV1, CatalogError> {
        let composition = self
            .parliament_anonymous_compositions
            .get(&current.services_profile)
            .ok_or_else(|| {
                failure("no compiled anonymous Parliament successor for the selected services")
            })?;
        self.draft_service_addition(
            composition,
            current,
            published,
            network,
            effective_height,
            qualification,
            &TIMED_OVN_ADMISSION_WIRE_IDS,
        )
    }
}

/// The exact reference closure digest of the G3 result service.
fn reference_closure() -> [u8; 32] {
    iroha_crypto::Hash::new(RUNTIME_ENACTMENT_RESULT_SERVICE_CLOSURE_V1).into()
}

/// Whether `selection` selects the G3 result owner under `catalog`.
///
/// # Errors
/// The selection installs storage this release does not implement, its services profile is
/// not a compiled services descriptor, or the profile names the service with another closure.
pub(crate) fn selected_in(
    catalog: &ReleaseCatalog,
    selection: &RootSelectionV1,
) -> Result<bool, String> {
    let uninstalled = crate::runtime::uninstalled_world_members(selection)?.members;
    if crate::state::parliament_anonymous_tables::MEMBERS
        .iter()
        .any(|member| uninstalled.contains(member))
    {
        return Ok(false);
    }
    catalog
        .service_enabled(
            selection.services_profile,
            RUNTIME_ENACTMENT_RESULT_SERVICE_V1,
            reference_closure(),
        )
        .map_err(|error| error.to_string())
}

/// A successor must keep what every nonterminal production attempt needs to reach its terminal
/// G3 receipt: the family's tables, the selected result owner, and its own unrestricted
/// handlers of transitions and credential registrations. Such an attempt is a live
/// obligation, so a change set that would drop any of these lapses instead of stalling block
/// start at the attempt's G3 item.
///
/// # Errors
/// The first requirement `selection` breaks, or a selection this release cannot decide.
pub(crate) fn check_transition(
    world: &impl crate::state::WorldReadOnly,
    previous: &RootSelectionV1,
    selection: &RootSelectionV1,
) -> Result<(), String> {
    use mv::storage::StorageReadOnly as _;
    if !crate::runtime::parliament_anonymous_installed(previous)? {
        return Ok(());
    }
    let mut pending = false;
    for (id, _) in world.parliament_anonymous_due().iter() {
        let Some(attempt) = world
            .parliament_anonymous_attempts()
            .get(id)
            .filter(|attempt| attempt.purpose().is_production() && !attempt.is_terminal())
        else {
            continue;
        };
        pending = true;
        if matches!(
            attempt.proposal(),
            iroha_data_model::governance::types::ProposalKind::EconomicMandate(_)
        ) && !crate::governance::economic_authority::selected(selection)
        {
            return Err(
                "a pending economic decision requires its unrestricted facility handler".into(),
            );
        }
    }
    if pending {
        require_production_support(selection)?;
    }
    Ok(())
}

/// Check the G3 result owner and every resource needed to finish a production attempt.
/// Admission and activation use the same rule, regardless of which happens first.
pub(crate) fn require_production_support(selection: &RootSelectionV1) -> Result<(), String> {
    if !selected(selection)? {
        return Err(
            "a production anonymous Parliament attempt requires the family and its selected G3 result owner"
                .into(),
        );
    }
    let catalog = release_catalog().map_err(|error| error.to_string())?;
    for wire in [
        iroha_data_model::governance::anonymous_ballot::SubmitAnonymousParliamentTransitionV1::WIRE_ID,
        iroha_data_model::governance::anonymous_ballot::RegisterParliamentCredentialV1::WIRE_ID,
    ] {
        let handled = selection.bindings.iter().any(|binding| {
            binding.wire_id == wire
                && catalog.native_module(&binding.implementation)
                    == Some(additions::PARLIAMENT_ANONYMOUS.module)
                && [binding.interface, binding.implementation]
                    .iter()
                    .all(|definition| {
                        selection.restrictions.iter().all(|entry| {
                            entry.definition != *definition
                                || matches!(
                                    entry.restriction,
                                    iroha_data_model::runtime::definition::RestrictionV1::Deprecated(_)
                                )
                        })
                    })
        });
        if !handled {
            return Err(format!(
                "a nonterminal production Parliament attempt needs its unrestricted {wire} handler"
            ));
        }
    }
    Ok(())
}

/// [`selected_in`] under this release's catalog.
///
/// # Errors
/// The release catalog cannot be built, or as [`selected_in`].
pub(crate) fn selected(selection: &RootSelectionV1) -> Result<bool, String> {
    selected_in(
        release_catalog().map_err(|error| error.to_string())?,
        selection,
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;

    use iroha_crypto::{Hash, HashOf};

    use super::*;
    use crate::state::{World, WorldReadOnly as _};

    fn network() -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([0x25; 32])))
    }

    /// The selection of a World on which the anonymous Parliament family is active.
    fn family_selection() -> RootSelectionV1 {
        let world = World::new();
        crate::runtime::activate_additions_for_testing(
            &world,
            additions::PARLIAMENT_ANONYMOUS.module,
        )
        .expect("activate the anonymous family");
        world.view().runtime_selection().clone()
    }

    /// `catalog` with a copy of `profile` whose G3 result service has `closure`, and that
    /// copy's identity.
    fn reclosed(
        catalog: &ReleaseCatalog,
        profile: DefinitionId,
        closure: [u8; 32],
    ) -> (ReleaseCatalog, DefinitionId) {
        let mut catalog = catalog.clone();
        let Some(DefinitionDescriptorV1::ServicesProfile(mut services)) =
            catalog.definitions.get(&profile).cloned()
        else {
            panic!("the selection's services profile is compiled");
        };
        let entry = services
            .services
            .iter_mut()
            .find(|entry| entry.name == RUNTIME_ENACTMENT_RESULT_SERVICE_V1)
            .expect("the composed profile names the result service");
        entry.reference_closure = closure;
        let id = catalog
            .publish(DefinitionDescriptorV1::ServicesProfile(services))
            .expect("publish the altered profile");
        (catalog, id)
    }

    /// Compose the candidate's Time and Ironwood activation over a synthetic
    /// SoraFS repair, retaining all published definitions.
    fn taira_like(
        catalog: &ReleaseCatalog,
    ) -> (
        RootSelectionV1,
        BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    ) {
        let mut published: BTreeMap<_, _> = catalog
            .baseline_definitions
            .iter()
            .map(|id| (*id, catalog.definitions[id].clone()))
            .collect();
        let mut selection = catalog.baseline.clone();
        let repair = catalog
            .sorafs_repair_activation(&selection, &published, network(), 2, [0x26; 32])
            .expect("repair successor");
        let applied = repair.apply(&selection, &published).expect("apply repair");
        published.extend(applied.published);
        selection = applied.selection;
        let activation = crate::runtime::ironwood::taira_time_ironwood_change_set(
            network(),
            100,
            [0x27; 32],
            &selection,
            &published,
        )
        .expect("Time and Ironwood");
        let applied = activation
            .apply(&selection, &published)
            .expect("apply Time and Ironwood");
        published.extend(applied.published);
        (applied.selection, published)
    }

    /// Replay the candidate's keyed and scoped transitions with its published definitions.
    /// A compiled catalog cannot authorize a deployed selection.
    pub(crate) fn candidate_scoped(
        catalog: &ReleaseCatalog,
    ) -> (
        RootSelectionV1,
        RootSelectionV1,
        BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    ) {
        use crate::runtime::{keyed_state, state_scope_permission};
        let (mut keyed, mut published) = taira_like(catalog);
        for height in [101, 102] {
            let applied =
                keyed_state::next_change_set(network(), &keyed, &published, height, [1; 32])
                    .unwrap()
                    .apply(&keyed, &published)
                    .unwrap();
            published.extend(applied.published);
            keyed = applied.selection;
        }
        keyed.check_closure(&published).unwrap();
        assert!(keyed_state::selected(&keyed));
        assert!(!state_scope_permission::selected(&keyed));
        let scoped =
            state_scope_permission::activation(&keyed, &published, network(), 103, [1; 32])
                .unwrap()
                .apply(&keyed, &published)
                .unwrap();
        published.extend(scoped.published);
        scoped.selection.check_closure(&published).unwrap();
        assert!(catalog.unsupported(&scoped.selection).is_none());
        let mut expected = keyed.clone();
        expected
            .active
            .push(iroha_data_model::runtime::taira_read_scope::SCOPED_PERMISSION);
        expected.active.sort_unstable();
        assert_eq!(scoped.selection, expected);
        (keyed, scoped.selection, published)
    }

    #[test]
    fn candidate_selections_are_distinct_from_the_certified_taira_pair() {
        use crate::runtime::catalog::tests::{CANDIDATE_KEYED, CANDIDATE_SCOPED};
        use iroha_data_model::runtime::taira_read_scope::{KEYED_PREDECESSOR, SCOPED_SUCCESSOR};

        let (keyed, scoped, _) = candidate_scoped(release_catalog().unwrap());
        let keyed_id = keyed.id().unwrap();
        let scoped_id = scoped.id().unwrap();
        assert_eq!(keyed_id.to_string(), CANDIDATE_KEYED);
        assert_eq!(scoped_id.to_string(), CANDIDATE_SCOPED);
        assert_ne!(keyed_id, KEYED_PREDECESSOR);
        assert_ne!(scoped_id, SCOPED_SUCCESSOR);
    }

    fn timed_ovn_interfaces(selection: &RootSelectionV1) -> Vec<DefinitionId> {
        TIMED_OVN_ADMISSION_WIRE_IDS
            .iter()
            .map(|wire| {
                selection
                    .bindings
                    .iter()
                    .find(|binding| binding.wire_id == *wire)
                    .expect("the predecessor binds timed-OVN admission")
                    .interface
            })
            .collect()
    }

    /// Check the family's activation from `previous` and return its successor and the
    /// definitions published after it.
    fn activate_family(
        catalog: &ReleaseCatalog,
        previous: &RootSelectionV1,
        published: &BTreeMap<DefinitionId, DefinitionDescriptorV1>,
        height: u64,
    ) -> (
        RootSelectionV1,
        BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    ) {
        let change = catalog
            .activation(
                additions::PARLIAMENT_ANONYMOUS.module,
                previous,
                published,
                network(),
                height,
                [0x28; 32],
            )
            .expect("the family's activation");
        let applied = change.apply(previous, published).expect("it applies");
        let successor = applied.selection.clone();
        let mut definitions = published.clone();
        definitions.extend(applied.published);
        successor
            .check_closure(&definitions)
            .expect("closed successor");
        assert_eq!(catalog.unsupported(&successor), None);
        assert_eq!(selected_in(catalog, &successor), Ok(true));
        assert!(crate::runtime::parliament_anonymous_installed(&successor).unwrap());
        assert_eq!(successor.kernel, previous.kernel);
        assert_eq!(successor.commitment_profile, previous.commitment_profile);
        // The predecessor's services stay, joined by the result service alone.
        let (
            Some(DefinitionDescriptorV1::ServicesProfile(before)),
            Some(DefinitionDescriptorV1::ServicesProfile(after)),
        ) = (
            definitions.get(&previous.services_profile),
            definitions.get(&successor.services_profile),
        )
        else {
            panic!("services profiles");
        };
        let mut expected = before.services.clone();
        expected.push(ServiceEntryV1 {
            name: RUNTIME_ENACTMENT_RESULT_SERVICE_V1.into(),
            reference_closure: reference_closure(),
        });
        expected.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(after.services, expected);
        // Exactly the family's tables are installed.
        let family_tables: Vec<_> = [
            "world.parliament_anonymous_attempts",
            "world.parliament_anonymous_boards",
            "world.parliament_anonymous_due",
            "world.parliament_anonymous_registrations",
            "world.parliament_anonymous_runtime_enactments",
        ]
        .iter()
        .map(|field| catalog.world_storage[field])
        .collect();
        let mut installed = previous.installed_storage.clone();
        installed.extend(&family_tables);
        installed.sort_unstable();
        assert_eq!(successor.installed_storage, installed);
        assert_eq!(
            change
                .transitions
                .iter()
                .filter(|transition| matches!(transition, SelectionTransitionV1::InstallStorage(_)))
                .count(),
            family_tables.len()
        );
        // Every native implementation is replaced, never restricted in place.
        for binding in &previous.bindings {
            let replaced = successor
                .bindings
                .iter()
                .find(|other| other.wire_id == binding.wire_id)
                .expect("no binding is dropped");
            assert_ne!(replaced.implementation, binding.implementation);
            assert!(!successor.active.contains(&binding.implementation));
            // A replacement keeps exactly its predecessor's code and dependencies.
            let (
                Some(DefinitionDescriptorV1::Implementation(before)),
                Some(DefinitionDescriptorV1::Implementation(after)),
            ) = (
                definitions.get(&binding.implementation),
                definitions.get(&replaced.implementation),
            )
            else {
                panic!("native implementations");
            };
            assert_eq!(after.code, before.code);
            assert_eq!(
                (&after.reads, &after.writes, &after.scans),
                (&before.reads, &before.writes, &before.scans)
            );
            assert_eq!(after.services_profile, successor.services_profile);
        }
        // Timed-OVN admission closes at the effective height on the interfaces it binds.
        let closed = timed_ovn_interfaces(previous);
        for interface in &closed {
            assert!(
                change
                    .transitions
                    .contains(&SelectionTransitionV1::Restrict {
                        definition: *interface,
                        restriction: RestrictionKindV1::AdmissionClosed,
                    })
            );
            assert!(successor.restrictions.contains(&RestrictionEntryV1 {
                definition: *interface,
                restriction: RestrictionKindV1::AdmissionClosed.at(height),
            }));
        }
        assert_eq!(
            successor.restrictions.len(),
            previous.restrictions.len() + closed.len()
        );
        // Nothing of Spartan is part of it.
        for descriptor in &change.publish {
            if let DefinitionDescriptorV1::Implementation(implementation) = descriptor {
                assert!(
                    !matches!(&implementation.code, ImplementationCodeV1::Native { module, .. }
                    if module == additions::KAGEMUSHA_SPARTAN.module)
                );
            }
        }
        // A second activation does not apply.
        assert!(
            catalog
                .activation(
                    additions::PARLIAMENT_ANONYMOUS.module,
                    &successor,
                    &definitions,
                    network(),
                    height + 10,
                    [0x28; 32],
                )
                .is_err()
        );
        (successor, definitions)
    }

    #[test]
    fn only_the_family_activation_selects_the_g3_result_owner() {
        let catalog = release_catalog().expect("release catalog");
        let mut profiles = 0;
        for descriptor in catalog.definitions.values() {
            let DefinitionDescriptorV1::ServicesProfile(services) = descriptor else {
                continue;
            };
            for entry in &services.services {
                if entry.name == RUNTIME_ENACTMENT_RESULT_SERVICE_V1 {
                    profiles += 1;
                    assert_eq!(entry.reference_closure, reference_closure());
                }
            }
        }
        assert!(profiles >= catalog.parliament_anonymous_compositions.len());
        assert!(catalog.parliament_anonymous_compositions.len() > 1);
        assert_eq!(selected(&catalog.baseline), Ok(false));
        assert_eq!(selected(&catalog.lifecycle), Ok(false));
        let family = family_selection();
        assert!(crate::runtime::parliament_anonymous_installed(&family).unwrap());
        assert_eq!(selected(&family), Ok(true));
        // The fixture World took the release's own activation.
        let published: BTreeMap<_, _> = catalog
            .baseline_definitions
            .iter()
            .map(|id| (*id, catalog.definitions[id].clone()))
            .collect();
        let (successor, _) = activate_family(catalog, &catalog.baseline, &published, 1);
        assert_eq!(successor, family);
    }

    #[test]
    fn a_composed_profile_without_the_family_tables_selects_nothing() {
        let release = release_catalog().expect("release catalog");
        let family = family_selection();
        // The same profile on a root without the anonymous family selects nothing.
        let mut baseline = release.baseline.clone();
        baseline.services_profile = family.services_profile;
        assert!(!crate::runtime::parliament_anonymous_installed(&baseline).unwrap());
        assert_eq!(selected_in(release, &baseline), Ok(false));
        for field in additions::PARLIAMENT_ANONYMOUS.storage {
            let mut partial = family.clone();
            let table = release.world_storage[field.field()];
            partial
                .installed_storage
                .retain(|storage| *storage != table);
            assert_eq!(
                selected_in(release, &partial),
                Ok(false),
                "missing {}",
                field.field()
            );
        }
    }

    #[test]
    fn another_closure_or_an_uncompiled_profile_is_refused_never_absent() {
        let release = release_catalog().expect("release catalog");
        let mut family = family_selection();
        let original = family.services_profile;
        let (catalog, profile) = reclosed(release, original, [0x5a; 32]);
        family.services_profile = profile;
        assert!(selected_in(&catalog, &family).is_err());
        // The real catalog never compiled that profile.
        assert!(selected(&family).is_err());
        // A kernel identity is not a services descriptor.
        family.services_profile = family.kernel;
        assert!(selected_in(release, &family).is_err());
        family.services_profile = original;
        assert_eq!(selected_in(release, &family), Ok(true));
    }

    #[test]
    fn a_taira_like_root_activates_the_family_then_still_drafts_spartan() {
        let catalog = release_catalog().expect("release catalog");
        let (previous, published) = taira_like(catalog);
        assert_eq!(selected_in(catalog, &previous), Ok(false));
        assert!(previous.restrictions.is_empty());
        let (successor, definitions) = activate_family(catalog, &previous, &published, 200);
        // Parliament can later schedule the Spartan addition against the new selection.
        let spartan = catalog
            .activation(
                additions::KAGEMUSHA_SPARTAN.module,
                &successor,
                &definitions,
                network(),
                400,
                [0x29; 32],
            )
            .expect("Spartan drafts over the post-bootstrap selection");
        let after = spartan
            .apply(&successor, &definitions)
            .expect("the Spartan draft applies")
            .selection;
        assert_eq!(catalog.unsupported(&after), None);
        assert_eq!(selected_in(catalog, &after), Ok(true));
        assert_eq!(after.restrictions, successor.restrictions);
        assert_eq!(after.services_profile, successor.services_profile);
        assert!(
            after.bindings.iter().any(|binding| {
                binding.wire_id
                    == iroha_data_model::isi::kagemusha_wallet::KagemushaWalletLedgerV1::WIRE_ID
                    && catalog.native_module(&binding.implementation)
                        == Some(additions::KAGEMUSHA_SPARTAN.module)
            }),
            "Spartan owns the ledger after its own activation"
        );
    }

    #[test]
    fn parliament_registration_preserves_the_candidate_foundation_and_scoped_owners() {
        let catalog = release_catalog().expect("release catalog");
        let (_, scoped, _) = candidate_scoped(catalog);
        // Baseline selection and implementation from runtime_baseline_catalog.json.
        // The merged lifecycle verifier independently checks the second owner.
        assert_eq!(
            hex::encode(catalog.baseline.id().unwrap().0),
            "65da3500a8b7d850c0f6b302c592c29ae86e731cd244356bbacf5261539af291"
        );
        for (selection, pinned) in [
            (
                &catalog.baseline,
                "0626be0b2c5b186b2a58d7ec114efb88c4882fa00659a0b7d472ca31fc633e37",
            ),
            (
                &scoped,
                "195ebc2c41c7fa9f9bf38d4e7c9bad8a39ac3e6f435e35ea0e16ea5885cf22f7",
            ),
        ] {
            let owner = selection
                .bindings
                .first()
                .expect("candidate bindings")
                .implementation;
            assert_eq!(hex::encode(owner.0), pinned);
            assert!(
                selection
                    .bindings
                    .iter()
                    .all(|binding| binding.implementation == owner)
            );
            assert_eq!(catalog.definitions[&owner].id().unwrap(), owner);
        }
    }

    #[test]
    fn the_candidate_scoped_keyed_selection_activates_the_family_then_still_drafts_spartan() {
        let catalog = release_catalog().expect("release catalog");
        let (_, previous, published) = candidate_scoped(catalog);
        assert!(crate::runtime::keyed_state::selected(&previous));
        let (successor, definitions) = activate_family(catalog, &previous, &published, 300);
        assert!(crate::runtime::keyed_state::selected(&successor));
        assert!(crate::runtime::state_scope_permission::selected(&successor));
        let spartan = catalog
            .activation(
                additions::KAGEMUSHA_SPARTAN.module,
                &successor,
                &definitions,
                network(),
                500,
                [0x29; 32],
            )
            .expect("Spartan drafts over the post-bootstrap selection");
        let after = spartan
            .apply(&successor, &definitions)
            .expect("the Spartan draft applies")
            .selection;
        assert_eq!(catalog.unsupported(&after), None);
        assert_eq!(selected_in(catalog, &after), Ok(true));
    }

    #[test]
    fn economic_operations_follow_the_scoped_parliament_owner() {
        let catalog = release_catalog().unwrap();
        let (_, scoped, published) = candidate_scoped(catalog);
        let (parliament, mut definitions) = activate_family(catalog, &scoped, &published, 300);
        let change = catalog
            .activation(
                additions::PARLIAMENT_ECONOMICS.module,
                &parliament,
                &definitions,
                network(),
                310,
                [0x35; 32],
            )
            .expect("draft economic operations against the scoped root");
        let applied = change.apply(&parliament, &definitions).unwrap();
        definitions.extend(applied.published);
        let successor = applied.selection;
        successor.check_closure(&definitions).unwrap();
        assert_eq!(catalog.unsupported(&successor), None);
        assert_eq!(successor.services_profile, parliament.services_profile);
        assert!(crate::runtime::keyed_state::selected(&successor));
        assert!(crate::runtime::state_scope_permission::selected(&successor));
        assert!(crate::governance::economic_authority::selected(&successor));
        require_production_support(&successor).unwrap();
    }

    #[test]
    fn scoped_parliament_root_can_select_c10_and_kernel_lifecycle_in_either_order() {
        let catalog = release_catalog().unwrap();
        let (_, scoped, published) = candidate_scoped(catalog);
        let (parliament, definitions) = activate_family(catalog, &scoped, &published, 300);
        let c10 = additions::IVM_C10.module;
        let kernel = additions::RUNTIME_LIFECYCLE.module;
        let bridge = additions::CONTRACT_LIFECYCLE.module;
        let mut results = Vec::new();
        for modules in [[c10, kernel, bridge], [kernel, bridge, c10]] {
            let mut current = parliament.clone();
            let mut known = definitions.clone();
            assert!(!ivm_c10::selected(&current));
            assert!(!crate::runtime::migration::lifecycle_installed(&current));
            assert!(
                catalog
                    .activation(bridge, &current, &known, network(), 350, [1; 32])
                    .is_err()
            );
            for (index, module) in modules.into_iter().enumerate() {
                let height = 400 + index as u64 * 100;
                let change = catalog
                    .activation(module, &current, &known, network(), height, [1; 32])
                    .unwrap_or_else(|error| panic!("{module}: {error}"));
                assert_eq!(change.root, RootScopeV1::Universal);
                assert_eq!(change.predecessor, current.id().unwrap());
                let applied = change.apply(&current, &known).unwrap();
                for (id, descriptor) in applied.published {
                    assert_eq!(descriptor, catalog.definitions[&id]);
                    assert!(known.insert(id, descriptor).is_none());
                }
                let next = applied.selection;
                next.check_closure(&known).unwrap();
                ivm_c10::validate_transition(&current, &next).unwrap();
                require_production_support(&next).unwrap();
                assert_eq!(catalog.unsupported(&next), None);
                assert_eq!(next.restrictions, parliament.restrictions);
                assert_eq!(next.kernel, scoped.kernel);
                assert_eq!(next.commitment_profile, scoped.commitment_profile);
                assert_eq!(ivm_c10::selected(&next), modules[..=index].contains(&c10));
                assert_eq!(
                    crate::runtime::migration::lifecycle_installed(&next),
                    modules[..=index].contains(&kernel)
                );
                eprintln!(
                    "N14_DRAFT root=universal module={module} predecessor={} successor={}",
                    change.predecessor, change.successor
                );
                current = next;
            }
            results.push(current);
        }
        assert_eq!(results[0], results[1]);
    }

    #[test]
    fn signing_keys_on_native_profiles_install_only_their_own_state() {
        let catalog = release_catalog().unwrap();
        let baseline = &catalog.baseline;
        let published = catalog
            .baseline_definitions
            .iter()
            .map(|id| (*id, catalog.definitions[id].clone()))
            .collect::<BTreeMap<_, _>>();
        let (parliament, after) = activate_family(catalog, baseline, &published, 300);
        let keys = additions::ACCOUNT_SIGNING_KEYS;
        let [wire] = keys.instructions else {
            panic!("one signing-key instruction expected");
        };
        let mut owners = Vec::new();
        for (before, known) in [(baseline, &published), (&parliament, &after)] {
            let mut world = World::new();
            world.runtime_selection = mv::cell::Cell::new(before.clone());
            for (id, definition) in known {
                world.runtime_definitions.insert(*id, definition.clone());
            }
            assert!(
                before
                    .bindings
                    .iter()
                    .all(|binding| binding.wire_id != *wire)
            );
            let draft = crate::runtime::draft_addition(
                &world.view(),
                network(),
                keys.module,
                500,
                [0x42; 32],
            )
            .expect("standalone signing keys must pass the node's qualification checks");
            let applied = draft.apply(before, known).unwrap();
            assert_eq!(
                applied.published.len(),
                4,
                "two tables, interface and owner"
            );
            let next = applied.selection;
            let mut definitions = known.clone();
            definitions.extend(applied.published);
            next.check_closure(&definitions).unwrap();
            assert_eq!(catalog.unsupported(&next), None);
            assert_eq!(next.services_profile, before.services_profile);
            assert_eq!(next.restrictions, before.restrictions);
            assert_eq!(next.bindings.len(), before.bindings.len() + 1);
            assert!(before.bindings.iter().all(|b| next.bindings.contains(b)));
            let mut tables = before.installed_storage.clone();
            tables.extend(
                keys.storage
                    .iter()
                    .map(|entry| catalog.world_storage[entry.field()]),
            );
            tables.sort_unstable();
            assert_eq!(next.installed_storage, tables);
            let owner = next
                .bindings
                .iter()
                .find(|b| b.wire_id == *wire)
                .unwrap()
                .implementation;
            assert_eq!(catalog.native_module(&owner), Some(keys.module));
            owners.push(owner);
            if before == &parliament {
                require_production_support(&next).unwrap();
            }
            assert!(
                catalog
                    .activation(keys.module, &next, &definitions, network(), 600, [0; 32])
                    .is_err()
            );
        }
        assert_ne!(owners[0], owners[1]);
        assert_eq!(
            catalog.parliament_anonymous_compositions[&baseline.services_profile].replacements
                [&owners[0]],
            owners[1]
        );
    }

    #[test]
    fn node_draft_uses_definitions_published_but_inactive_at_the_scoped_cut() {
        let catalog = release_catalog().unwrap();
        let (_, previous, published) = candidate_scoped(catalog);
        let mut world = World::new();
        world.runtime_selection = mv::cell::Cell::new(previous);
        for (id, definition) in published {
            world.runtime_definitions.insert(id, definition);
        }
        let draft = |world: &World| {
            crate::runtime::draft_addition(
                &world.view(),
                network(),
                additions::PARLIAMENT_ANONYMOUS.module,
                300,
                [0x28; 32],
            )
            .expect("the node drafts against its current World")
        };
        let initial = draft(&world);
        let table = catalog.world_storage["world.parliament_anonymous_boards"];
        let existing = catalog.definitions[&table].clone();
        assert!(initial.publish.contains(&existing));
        world.runtime_definitions.insert(table, existing.clone());
        let incremental = draft(&world);
        let mut expected = initial.clone();
        expected
            .publish
            .retain(|definition| definition != &existing);
        assert_eq!(incremental, expected);
        assert_ne!(incremental.id().unwrap(), initial.id().unwrap());
    }

    #[test]
    fn timed_ovn_closure_strengthens_deprecation_and_preserves_disabled() {
        let catalog = release_catalog().expect("release catalog");
        let published: BTreeMap<_, _> = catalog
            .baseline_definitions
            .iter()
            .map(|id| (*id, catalog.definitions[id].clone()))
            .collect();
        let [create, submit] = timed_ovn_interfaces(&catalog.baseline)[..] else {
            panic!("two interfaces");
        };
        let mut previous = catalog.baseline.clone();
        previous.restrictions.push(RestrictionEntryV1 {
            definition: create,
            restriction: RestrictionKindV1::Disabled.at(7),
        });
        previous.restrictions.push(RestrictionEntryV1 {
            definition: submit,
            restriction: RestrictionKindV1::Deprecated.at(9),
        });
        previous.restrictions.sort_by_key(|entry| entry.definition);
        let change = catalog
            .activation(
                additions::PARLIAMENT_ANONYMOUS.module,
                &previous,
                &published,
                network(),
                50,
                [0x28; 32],
            )
            .expect("the family's activation");
        let successor = change
            .apply(&previous, &published)
            .expect("applies")
            .selection;
        assert!(successor.restrictions.contains(&RestrictionEntryV1 {
            definition: create,
            restriction: RestrictionKindV1::Disabled.at(7),
        }));
        assert!(successor.restrictions.contains(&RestrictionEntryV1 {
            definition: submit,
            restriction: RestrictionKindV1::AdmissionClosed.at(50),
        }));
        assert_eq!(successor.restrictions.len(), 2);
    }
}
