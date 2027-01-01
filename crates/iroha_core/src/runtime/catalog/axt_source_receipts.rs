//! Governed AXT receipt capture for a keyed root's existing native implementations.

use super::*;
use iroha_data_model::runtime::axt_source_receipts as receipts;

impl ReleaseCatalog {
    /// A source receipt is produced by Network execution. It introduces no
    /// instruction binding, account authority or storage installation.
    pub(super) fn compile_axt_source_receipts(&mut self) -> Result<(), CatalogError> {
        self.axt_receipt_compositions = self.compose_service_profiles(
            receipts::MODULE,
            ServiceEntryV1 {
                name: receipts::SERVICE.into(),
                reference_closure: iroha_crypto::Hash::new(receipts::SERVICE_CLOSURE).into(),
            },
            None,
        )?;
        self.compose_native_amx_after_receipts()
    }

    /// Determine whether this compiled profile captures AXT source receipts.
    ///
    /// # Errors
    /// The profile is unknown or incompatible with the selected commitment.
    pub fn axt_source_receipts_enabled(
        &self,
        selection: &RootSelectionV1,
    ) -> Result<bool, CatalogError> {
        receipts::selected(selection, &self.definitions)
            .map_err(|_| CatalogError::UnsupportedServices(selection.services_profile))
    }

    pub(super) fn draft_axt_source_receipts(
        &self,
        current: &RootSelectionV1,
        published: &impl DefinitionLookup,
        network: NetworkId,
        effective_height: u64,
        qualification: [u8; 32],
    ) -> Result<ChangeSetV1, CatalogError> {
        if !crate::runtime::keyed_state::selected(current) {
            return Err(CatalogError::Addition {
                module: receipts::MODULE.into(),
                reason: format!(
                    "source receipts require keyed State. Govern the remaining {} adoption steps first",
                    iroha_data_model::runtime::keyed_state::PROFILE_NAME
                ),
            });
        }
        if self.axt_source_receipts_enabled(current)? {
            return Err(CatalogError::Addition {
                module: receipts::MODULE.into(),
                reason: "AXT source receipts are already selected".into(),
            });
        }
        let projection = self
            .axt_receipt_compositions
            .get(&current.services_profile)
            .ok_or_else(|| CatalogError::Addition {
                module: receipts::MODULE.into(),
                reason: "no AXT source receipt successor for the selected services".into(),
            })?;
        self.draft_service_change(
            service_addition::ServiceChange {
                module: receipts::MODULE,
                services: projection.services,
                replacements: &projection.replacements,
                active: &[],
                addition: None,
            },
            current,
            published,
            network,
            effective_height,
            qualification,
            &[],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network() -> NetworkId {
        NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed([9; 32]),
        ))
    }

    #[test]
    fn operator_can_draft_source_receipts_only_after_selecting_keyed_state() {
        use crate::{
            runtime,
            state::{World, WorldReadOnly as _},
        };
        let modules = runtime::draftable_modules().unwrap();
        assert_eq!(
            modules
                .iter()
                .filter(|&&module| module == receipts::MODULE)
                .count(),
            1
        );
        let mut world = World::new();
        let draft = |world: &World| {
            runtime::draft_addition(&world.view(), network(), receipts::MODULE, 5, [0x83; 32])
        };
        assert!(
            draft(&world)
                .unwrap_err()
                .to_string()
                .contains(iroha_data_model::runtime::keyed_state::PROFILE_NAME)
        );
        runtime::keyed_state::install_for_test(&mut world);
        let change = draft(&world).unwrap();
        let view = world.view();
        let current = view.runtime_selection();
        let published = runtime::change_set::PublishedDefinitions(view.runtime_definitions());
        let next = change.apply(current, &published).unwrap().selection;
        assert_eq!(change.root, RootScopeV1::Universal);
        assert_eq!(change.network, network());
        assert!(!receipts::selected(current, &published).unwrap());
        assert!(
            release_catalog()
                .unwrap()
                .axt_source_receipts_enabled(&next)
                .unwrap()
        );
    }

    #[test]
    fn axt_source_receipts_require_a_governed_keyed_selection() {
        let catalog = release_catalog().unwrap();
        let known = &catalog.definitions;
        let draft = |current: &RootSelectionV1| {
            catalog.activation(receipts::MODULE, current, known, network(), 50, [1; 32])
        };
        assert!(draft(&catalog.baseline).is_err());
        let foundation = catalog.keyed_genesis_foundation().unwrap();
        let current = &foundation.selection;
        assert!(!catalog.axt_source_receipts_enabled(current).unwrap());
        let published = GenesisDefinitionLookup {
            catalog,
            ids: &foundation.definition_ids,
        };
        let change = catalog
            .activation(
                receipts::MODULE,
                current,
                &published,
                network(),
                50,
                [1; 32],
            )
            .unwrap();
        assert!(!change.publish.is_empty());
        let mut next = change.apply(current, &published).unwrap().selection;
        assert!(catalog.axt_source_receipts_enabled(&next).unwrap());
        assert!(
            draft(&next)
                .unwrap_err()
                .to_string()
                .contains("already selected")
        );
        assert_eq!(next.installed_storage, current.installed_storage);
        assert_eq!(next.commitment_profile, current.commitment_profile);
        assert_eq!(next.kernel, current.kernel);
        assert_eq!(catalog.unsupported(&next), None);
        next.commitment_profile = catalog.baseline.commitment_profile;
        assert!(next.check_closure(known).is_err());
        assert!(catalog.axt_source_receipts_enabled(&next).is_err());
        assert_eq!(catalog.unsupported(&next), Some(next.services_profile));
    }

    #[test]
    fn axt_governed_adoption_reaches_the_signed_global_selection() {
        use iroha_data_model::runtime::keyed_state::PROFILE_NAME;

        let catalog = release_catalog().unwrap();
        let mut current = catalog.baseline.clone();
        let mut published: BTreeMap<_, _> = catalog
            .baseline_definitions
            .iter()
            .map(|id| (*id, catalog.definitions[id].clone()))
            .collect();
        let steps = [
            PROFILE_NAME,
            PROFILE_NAME,
            additions::RUNTIME_LIFECYCLE.module,
            additions::NATIVE_AMX_CAPTURE.module,
            receipts::MODULE,
        ];
        for (height, module) in (100_u64..).step_by(100).zip(steps) {
            let qualification = iroha_crypto::Hash::new(height.to_le_bytes()).into();
            let change = if module == PROFILE_NAME {
                crate::runtime::keyed_state::next_change_set(
                    network(),
                    &current,
                    &published,
                    height,
                    qualification,
                )
                .unwrap()
            } else {
                catalog
                    .activation(
                        module,
                        &current,
                        &published,
                        network(),
                        height,
                        qualification,
                    )
                    .unwrap()
            };
            assert!(!receipts::selected(&current, &published).unwrap());
            let applied = change.apply(&current, &published).unwrap();
            published.extend(applied.published);
            current = applied.selection;
            current.check_closure(&published).unwrap();
            assert_eq!(catalog.unsupported(&current), None);
        }
        let marker = axt_source_receipts_genesis_parameter_v1().unwrap();
        let original = catalog.global_foundation(marker.id()).unwrap();
        assert_eq!(current, original.selection);
        assert!(receipts::selected(&current, &published).unwrap());
    }

    /// The first three steps are the change sets that public Taira activated, at their original
    /// heights, and must reproduce the selection its operator route reported on 31 December 2026.
    /// Each later step has to draft from the previous one and leave the Parliament that approves
    /// it able to approve the next.
    #[test]
    fn public_taira_enables_every_axt_service_through_its_own_parliament() {
        use super::super::parliament_runtime_enactment::require_production_support;
        use iroha_data_model::runtime::keyed_state::PROFILE_NAME;

        let catalog = release_catalog().unwrap();
        let mut current = catalog.baseline.clone();
        // The predecessor in specs/runtime/owner-authorization-parliament-bootstrap-2536-20261228.json.
        assert_eq!(
            current.id().unwrap().to_string(),
            "65da3500a8b7d850c0f6b302c592c29ae86e731cd244356bbacf5261539af291"
        );
        let mut published: BTreeMap<_, _> = catalog
            .baseline_definitions
            .iter()
            .map(|id| (*id, catalog.definitions[id].clone()))
            .collect();
        let steps = [
            (2_291_u64, additions::PARLIAMENT_ANONYMOUS.module),
            (3_720, additions::ACCOUNT_SIGNING_KEYS.module),
            (19_000, additions::CITIZEN_REFERENDA_KEYLESS.module),
            (30_000, PROFILE_NAME),
            (31_000, PROFILE_NAME),
            (32_000, additions::RUNTIME_LIFECYCLE.module),
            (33_000, additions::NATIVE_AMX_CAPTURE.module),
            (34_000, receipts::MODULE),
            (35_000, crate::runtime::AXT_PAIR_MODULE),
        ];
        for (height, module) in steps {
            let qualification = iroha_crypto::Hash::new(height.to_le_bytes()).into();
            let change = if module == PROFILE_NAME {
                crate::runtime::keyed_state::next_change_set(
                    network(),
                    &current,
                    &published,
                    height,
                    qualification,
                )
                .unwrap_or_else(|error| panic!("{module} at {height}: {error}"))
            } else {
                catalog
                    .activation(
                        module,
                        &current,
                        &published,
                        network(),
                        height,
                        qualification,
                    )
                    .unwrap_or_else(|error| panic!("{module} at {height}: {error}"))
            };
            assert_eq!(change.root, RootScopeV1::Universal);
            let applied = change.apply(&current, &published).unwrap();
            published.extend(applied.published);
            current = applied.selection;
            current.check_closure(&published).unwrap();
            assert_eq!(catalog.unsupported(&current), None, "{module}");
            require_production_support(&current)
                .unwrap_or_else(|error| panic!("no Parliament after {module}: {error}"));
            if height == 19_000 {
                assert_eq!(
                    current.id().unwrap().to_string(),
                    "e29912b914a80f6ae1f9bd12824e1ddf63398198c6956621b3ca9ca1a12f45bf"
                );
                assert!(!receipts::selected(&current, &published).unwrap());
            }
        }
        assert!(crate::runtime::keyed_state::selected(&current));
        assert!(crate::runtime::native_amx_capture::enabled(&current).unwrap());
        assert!(receipts::selected(&current, &published).unwrap());
        let pair = crate::smartcontracts::ivm::profile::ResolvedIvmProfile::of_id(
            ivm::IvmProfileId::C10_AXT_PAIR,
        );
        assert!(current.active.contains(&pair.definition_id()));
    }

    #[test]
    fn native_amx_after_axt_source_receipts_selects_the_same_published_owners() {
        let catalog = release_catalog().unwrap();
        let foundation = catalog.keyed_genesis_foundation().unwrap();
        let amx = additions::NATIVE_AMX_CAPTURE.module;
        let select = |prefix: &[&str], order: [&str; 2]| {
            // This root has only its original definitions and each actual publication.
            let mut published: BTreeMap<_, _> = foundation
                .definition_ids
                .iter()
                .map(|id| (*id, catalog.definitions[id].clone()))
                .collect();
            let mut current = foundation.selection.clone();
            for (height, module) in (2_u64..).zip(prefix.iter().copied().chain(order)) {
                let change = catalog
                    .activation(module, &current, &published, network(), height, [0x52; 32])
                    .unwrap();
                if module == amx && receipts::selected(&current, &published).unwrap() {
                    assert!(crate::runtime::change_set::needs_disable_notice(&change));
                    assert!(!crate::runtime::native_amx_capture::enabled(&current).unwrap());
                    assert!(!change.publish.is_empty());
                }
                let applied = change.apply(&current, &published).unwrap();
                if module == receipts::MODULE && prefix.contains(&additions::CHILD_ADMIN.module) {
                    // The child retains its exact lifecycle interfaces. Its old
                    // implementation is no longer a valid witness for this profile.
                    assert!(catalog.supports_lifecycle_bindings(&current));
                    let mut wrong = applied.selection.clone();
                    let wire = additions::RUNTIME_LIFECYCLE.instructions[0];
                    let before = current
                        .bindings
                        .iter()
                        .find(|binding| binding.wire_id == wire)
                        .unwrap();
                    let after = wrong
                        .bindings
                        .iter_mut()
                        .find(|binding| binding.wire_id == wire)
                        .unwrap();
                    assert_eq!(after.interface, before.interface);
                    assert_ne!(after.implementation, before.implementation);
                    after.implementation = before.implementation;
                    assert!(!catalog.supports_lifecycle_bindings(&wrong));
                }
                published.extend(applied.published);
                current = applied.selection;
                current.check_closure(&published).unwrap();
            }
            assert!(receipts::selected(&current, &published).unwrap());
            assert!(crate::runtime::native_amx_capture::enabled(&current).unwrap());
            assert!(
                current
                    .installed_storage
                    .contains(&catalog.world_storage["world.runtime_amx_captures"])
            );
            for wire in additions::NATIVE_AMX_CAPTURE.rebinds {
                let binding = current
                    .bindings
                    .iter()
                    .find(|binding| binding.wire_id == *wire)
                    .unwrap();
                assert_eq!(catalog.native_module(&binding.implementation), Some(amx));
            }
            assert_eq!(catalog.unsupported(&current), None);
            assert!(
                catalog.supports_lifecycle_bindings(&current),
                "{prefix:?} then {order:?}"
            );
            assert!(
                catalog
                    .activation(amx, &current, &published, network(), 50, [0x53; 32])
                    .is_err()
            );
            current
        };
        let (verifier, _, _) = catalog
            .sccp_verifiers()
            .find(|(_, services, _)| *services == foundation.selection.services_profile)
            .expect("compiled SCCP verifier");
        let prefixes: &[&[&str]] = &[
            &[],
            &[
                additions::RUNTIME_LIFECYCLE.module,
                additions::CHILD_ADMIN.module,
            ],
            &[
                additions::RUNTIME_LIFECYCLE.module,
                additions::PARLIAMENT_ANONYMOUS.module,
                additions::IVM_C10.module,
                verifier,
            ],
        ];
        for prefix in prefixes {
            let amx_first = select(prefix, [amx, receipts::MODULE]);
            let receipts_first = select(prefix, [receipts::MODULE, amx]);
            assert_eq!(receipts_first, amx_first, "{prefix:?}");
        }
    }

    #[test]
    fn axt_preserves_governed_restricted_reads_in_every_amx_order() {
        let catalog = release_catalog().unwrap();
        let amx = additions::NATIVE_AMX_CAPTURE.module;
        let axt = receipts::MODULE;
        let reads = additions::RESTRICTED_DATASPACE_READ.module;
        for (mut root, mut published) in [
            catalog
                .build_foundation(&[additions::RUNTIME_LIFECYCLE.module])
                .unwrap(),
            catalog.child_foundation().unwrap(),
        ] {
            for height in [10, 20] {
                let change = crate::runtime::keyed_state::next_change_set(
                    network(),
                    &root,
                    &published,
                    height,
                    [0x55; 32],
                )
                .unwrap();
                let applied = change.apply(&root, &published).unwrap();
                published.extend(applied.published);
                root = applied.selection;
            }
            let select = |order: [&str; 3]| {
                let mut current = root.clone();
                let mut known = published.clone();
                let mut delegated = false;
                for (height, module) in (30_u64..).zip(order) {
                    let change = catalog
                        .activation(module, &current, &known, network(), height, [0x56; 32])
                        .unwrap();
                    let applied = change.apply(&current, &known).unwrap();
                    known.extend(applied.published);
                    current = applied.selection;
                    delegated |= module == reads;
                    for wire in additions::RESTRICTED_DATASPACE_READ.rebinds {
                        let binding = current
                            .bindings
                            .iter()
                            .find(|b| b.wire_id == *wire)
                            .unwrap();
                        assert_eq!(
                            catalog.native_module(&binding.implementation) == Some(reads),
                            delegated,
                            "{wire} after {module} in {order:?}"
                        );
                    }
                }
                current.check_closure(&known).unwrap();
                assert_eq!(catalog.unsupported(&current), None);
                assert!(receipts::selected(&current, &known).unwrap());
                assert!(crate::runtime::native_amx_capture::enabled(&current).unwrap());
                current
            };
            let expected = select([reads, amx, axt]);
            for order in [
                [reads, axt, amx],
                [amx, reads, axt],
                [amx, axt, reads],
                [axt, reads, amx],
                [axt, amx, reads],
            ] {
                assert_eq!(select(order), expected, "{order:?}");
            }
        }
    }

    #[test]
    fn axt_source_receipts_preserve_native_amx_and_existing_service_bindings() {
        let catalog = release_catalog().unwrap();
        let known = &catalog.definitions;
        let activate = |current: &RootSelectionV1, module| {
            catalog
                .activation(module, current, known, network(), 50, [2; 32])
                .unwrap()
                .apply(current, known)
                .unwrap()
                .selection
        };
        let foundation = &catalog.keyed_genesis_foundation().unwrap().selection;
        let amx = activate(foundation, additions::NATIVE_AMX_CAPTURE.module);
        let lifecycle = activate(&amx, additions::RUNTIME_LIFECYCLE.module);
        let c10 = activate(&lifecycle, additions::IVM_C10.module);
        for prior in [&amx, &lifecycle, &c10] {
            let next = activate(prior, receipts::MODULE);
            assert_eq!(catalog.unsupported(&next), None);
            assert!(catalog.axt_source_receipts_enabled(&next).unwrap());
            assert!(crate::runtime::native_amx_capture::enabled(&next).unwrap());
            assert!(catalog.supports_lifecycle_bindings(&next));
            assert_eq!(next.bindings.len(), prior.bindings.len());
            for (old, new) in prior.bindings.iter().zip(&next.bindings) {
                assert_eq!(old.wire_id, new.wire_id);
                assert_eq!(old.interface, new.interface);
                assert_eq!(
                    catalog.native_module(&old.implementation),
                    catalog.native_module(&new.implementation)
                );
                assert_ne!(old.implementation, new.implementation);
            }
        }
    }
}
