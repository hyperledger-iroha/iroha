//! Authenticate native runtime anchors without enumerating unrelated World entries.
//!
//! The selected service commits its execution and final selection IDs at a
//! guest-unforgeable ordinary-witness key. Each bounded sparse branch joins the
//! same certified execution result as the complete block's lifecycle coverage.
//! Neither a V2 tag nor an algebraic remainder of the World LtHash is authority.

use super::*;
use iroha_data_model::{
    runtime::{
        TRIGGER_LIFECYCLE_SERVICE_CLOSURE,
        definition::{DefinitionDescriptorV1, ImplementationCodeV1, RootSelectionV1, SelectionId},
        lifecycle_binding_owners,
    },
    sumeragi_finality::{VerifiedSumeragiBlock, lifecycle_runtime::LifecycleRuntimeProofV1},
};

#[cfg(test)]
use iroha_data_model::runtime::definition::{ServiceEntryV1, ServicesProfileDescriptorV1};

const MAX_ACTIVATION_BYTES: usize = 32 * 1024 * 1024;

// Exact portable identities emitted from the compiled merged release catalog.
// No Core dependency is linked into the Python extension's production verifier.
include!("scheduled_lifecycle_supported_pairs.rs");

#[derive(norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct ActivationWitness {
    runtime_proof: LifecycleRuntimeProofV1,
    continuation_proofs: Vec<LifecycleRuntimeProofV1>,
    selection: RootSelectionV1,
    services: DefinitionDescriptorV1,
    implementation: DefinitionDescriptorV1,
}

impl ActivationWitness {
    pub(super) fn parse(input: Option<&str>) -> PyResult<Option<Self>> {
        input
            .map(|input| {
                if input.is_empty() || input.len() > MAX_ACTIVATION_BYTES {
                    return Err(refusal("lifecycle activation witness exceeds its bounds"));
                }
                json::preflight_slice(
                    input.as_bytes(),
                    json::JsonPreflightLimits::new(
                        MAX_ACTIVATION_BYTES,
                        1_200_000,
                        4096,
                        4096,
                        MAX_ACTIVATION_BYTES,
                        131_072,
                        400_000,
                        800_000,
                        1_200_000,
                        48,
                    ),
                )
                .map_err(refusal)?;
                let witness: Self = json::from_json(input).map_err(refusal)?;
                if witness.continuation_proofs.len() >= MAX_PROOFS
                    || std::iter::once(&witness.runtime_proof)
                        .chain(&witness.continuation_proofs)
                        .any(|proof| proof.siblings.len() > 256)
                {
                    return Err(refusal(
                        "lifecycle activation branch count exceeds its bounds",
                    ));
                }
                Ok(witness)
            })
            .transpose()
    }

    pub(super) fn require_continuation_count(&self, count: usize) -> PyResult<()> {
        if count >= MAX_PROOFS || self.continuation_proofs.len() != count {
            return Err(refusal(
                "lifecycle activation needs exactly one native branch per continuation block",
            ));
        }
        Ok(())
    }

    /// Hash the shared typed originals once, before the bounded per-cut branch walk.
    pub(super) fn selected_identity(&self) -> PyResult<SelectionId> {
        let bytes = norito::canonical_frame_len(&self.selection)
            .map_err(refusal)?
            .checked_add(norito::canonical_frame_len(&self.services).map_err(refusal)?)
            .and_then(|n| n.checked_add(norito::canonical_frame_len(&self.implementation).ok()?));
        if !bytes.is_some_and(|n| n <= MAX_ACTIVATION_BYTES) {
            return Err(refusal(
                "lifecycle activation originals exceed their hashing bound",
            ));
        }
        let services_id = self.services.id().map_err(refusal)?;
        let implementation_id = self.implementation.id().map_err(refusal)?;
        let DefinitionDescriptorV1::ServicesProfile(services) = &self.services else {
            return Err(refusal("activation witness has no services profile"));
        };
        let DefinitionDescriptorV1::Implementation(implementation) = &self.implementation else {
            return Err(refusal("activation witness has no native implementation"));
        };
        // A service name or closure alone cannot qualify a native implementation.
        // Accept only complete services/implementation pairs compiled into this SDK;
        // the certified native branch below still authenticates the full selection.
        let closure: [u8; 32] = Hash::new(TRIGGER_LIFECYCLE_SERVICE_CLOSURE).into();
        let mut lifecycle = services
            .services
            .iter()
            .filter(|service| service.name == "trigger_lifecycle");
        let supported_lifecycle = lifecycle
            .next()
            .is_some_and(|service| service.reference_closure == closure)
            && lifecycle.next().is_none();
        // Pin every wire, interface and owner. A Stock cutover replaces the native
        // bundle and adds a separate replay owner under the same services profile.
        let bindings = iroha_crypto::HashOf::try_new(&self.selection.bindings).map_err(refusal)?;
        let supported_owners = lifecycle_binding_owners(&self.selection).is_some_and(|owners| {
            owners.lifecycle == implementation_id
                && SUPPORTED_LIFECYCLE_PAIRS.contains(&(
                    services_id.0,
                    owners.lifecycle.0,
                    *bindings.as_ref(),
                ))
        });
        if self.selection.services_profile != services_id
            || implementation.services_profile != services_id
            || !supported_owners
            || !supported_lifecycle
            || !matches!(&implementation.code, ImplementationCodeV1::Native { .. })
        {
            return Err(refusal(
                "registration did not select the supported lifecycle runtime",
            ));
        }
        self.selection.id().map_err(refusal)
    }

    pub(super) fn authenticate(
        &self,
        block: &VerifiedSumeragiBlock,
        offset: usize,
        network: NetworkId,
        selection: SelectionId,
    ) -> PyResult<()> {
        let proof = if offset == 0 {
            &self.runtime_proof
        } else {
            self.continuation_proofs
                .get(offset - 1)
                .ok_or_else(|| refusal("lifecycle continuation native branch is missing"))?
        };
        if proof.height != block.height() {
            return Err(refusal("lifecycle runtime height differs at certified cut"));
        }
        if proof.execution_selection != selection || proof.post_selection != selection {
            return Err(refusal(
                "lifecycle runtime selection differs at certified cut",
            ));
        }
        if !proof.verify(
            network,
            block.height(),
            selection,
            block.execution().ordinary_writes_root,
        ) {
            return Err(refusal("lifecycle runtime root differs at certified cut"));
        }
        Ok(())
    }
}

/// Baseline-derived reference profile for the catalog identity regression.
/// Both standalone and composed profiles additionally require their exact supported pair.
#[cfg(test)]
fn supported_services() -> DefinitionDescriptorV1 {
    let mut services = [
        "authorization",
        "events",
        "fees",
        "hooks",
        "metering",
        "queries",
        "recursion",
    ]
    .into_iter()
    .map(|name| ServiceEntryV1 {
        name: name.into(),
        reference_closure: Hash::new_from_chunks(&[
            b"iroha:runtime:baseline:v1\0",
            b"service",
            name.as_bytes(),
        ])
        .into(),
    })
    .collect::<Vec<_>>();
    services.push(ServiceEntryV1 {
        name: "trigger_lifecycle".into(),
        reference_closure: Hash::new(TRIGGER_LIFECYCLE_SERVICE_CLOSURE).into(),
    });
    DefinitionDescriptorV1::ServicesProfile(ServicesProfileDescriptorV1 { services })
}

/// Derive both actual compiled compositions with the production current-selection builders.
/// Publication maps contain only the definitions available at each predecessor.
#[cfg(test)]
pub(super) fn merged_selections_for_testing() -> [RootSelectionV1; 2] {
    use iroha_core::runtime::ironwood::{
        activation_change_set_for_selection, service_change_set_for_selection,
    };
    use std::collections::BTreeMap;
    let catalog = iroha_core::runtime::release_catalog().unwrap();
    let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        Hash::new(b"SDK merged lifecycle selection"),
    ));
    let baseline_published: BTreeMap<_, _> = catalog
        .baseline_definitions
        .iter()
        .map(|id| (*id, catalog.definitions[id].clone()))
        .collect();
    [true, false].map(|time_first| {
        let mut selection = catalog.baseline.clone();
        let mut published = baseline_published.clone();
        for (offset, is_time) in [time_first, !time_first].into_iter().enumerate() {
            let height = 10 + offset as u64;
            let change = if is_time {
                service_change_set_for_selection(
                    network,
                    height,
                    [0x71; 32],
                    &selection,
                    &catalog.lifecycle,
                    &published,
                )
                .unwrap()
            } else {
                activation_change_set_for_selection(
                    network, height, [0x72; 32], &selection, &published,
                )
                .unwrap()
            };
            let applied = change.apply(&selection, &published).unwrap();
            published.extend(applied.published);
            selection = applied.selection;
            selection.check_closure(&published).unwrap();
            assert!(catalog.unsupported(&selection).is_none());
        }
        selection
    })
}

#[cfg(test)]
pub(super) fn activate_for_testing(module: &str, selection: &RootSelectionV1) -> RootSelectionV1 {
    let catalog = iroha_core::runtime::release_catalog().unwrap();
    let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        Hash::new(b"SDK post-bootstrap lifecycle selection"),
    ));
    catalog
        .activation(
            module,
            selection,
            &catalog.definitions,
            network,
            20,
            [0x73; 32],
        )
        .unwrap()
        .apply(selection, &catalog.definitions)
        .unwrap()
        .selection
}

#[cfg(test)]
mod tests {
    use super::*;

    fn witness_for_selection(selection: RootSelectionV1) -> ActivationWitness {
        let catalog = iroha_core::runtime::release_catalog().unwrap();
        let services = catalog.definitions[&selection.services_profile].clone();
        let owner = lifecycle_binding_owners(&selection).unwrap().lifecycle;
        let implementation = catalog.definitions[&owner].clone();
        let selected = selection.id().unwrap();
        ActivationWitness {
            runtime_proof: LifecycleRuntimeProofV1 {
                height: 3,
                execution_selection: selected,
                post_selection: selected,
                siblings: vec![
                    iroha_data_model::sumeragi_finality::lifecycle_runtime::LifecycleRuntimeProofStepV1 {
                        level: 255,
                        hash: Hash::new(b"composed cut ordinary writes"),
                    },
                ],
            },
            continuation_proofs: Vec::new(),
            selection,
            services,
            implementation,
        }
    }

    fn rebind(witness: &mut ActivationWitness) {
        let original = witness.selection.bindings[0].implementation;
        witness.selection.services_profile = witness.services.id().unwrap();
        let DefinitionDescriptorV1::Implementation(bundle) = &mut witness.implementation else {
            unreachable!()
        };
        bundle.services_profile = witness.selection.services_profile;
        let replacement = witness.implementation.id().unwrap();
        for active in &mut witness.selection.active {
            if *active == original {
                *active = replacement;
            }
        }
        witness.selection.active.sort_unstable();
        for binding in &mut witness.selection.bindings {
            assert_eq!(binding.implementation, original);
            binding.implementation = replacement;
        }
        let selected = witness.selection.id().unwrap();
        witness.runtime_proof.execution_selection = selected;
        witness.runtime_proof.post_selection = selected;
    }

    #[test]
    fn lifecycle_activation_recognizes_composed_native_service_and_binds_its_exact_selection() {
        pyo3::Python::initialize();
        let witness = witness_for_selection(merged_selections_for_testing()[0].clone());
        let selected = witness.selected_identity().unwrap();
        assert_eq!(selected, witness.selection.id().unwrap());
        assert_ne!(
            selected,
            iroha_core::runtime::release_catalog().unwrap().lifecycle_id
        );
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            Hash::new(b"composed lifecycle network"),
        ));
        // This is a branch-verifier unit fixture, not a manufactured certificate
        // or a claim that the composition was governed into a live network.
        let proof = &witness.runtime_proof;
        let root = proof.computed_root(network).unwrap();
        assert!(proof.verify(network, proof.height, selected, root));
        assert!(!proof.verify(
            network,
            proof.height,
            selected,
            Hash::new(b"different root")
        ));
        assert!(!proof.verify(network, proof.height, SelectionId([7; 32]), root));
    }

    #[test]
    fn lifecycle_activation_composition_refuses_arbitrary_altered_and_cross_paired_descriptors() {
        pyo3::Python::initialize();
        let catalog = iroha_core::runtime::release_catalog().unwrap();
        let combined = merged_selections_for_testing()[0].clone();
        for kind in 0..4 {
            let mut witness = witness_for_selection(combined.clone());
            let DefinitionDescriptorV1::ServicesProfile(profile) = &mut witness.services else {
                unreachable!()
            };
            match kind {
                0 => {
                    profile.services[0].reference_closure =
                        Hash::new(b"arbitrary authorization").into()
                }
                1 => {
                    profile
                        .services
                        .iter_mut()
                        .find(|service| service.name == "trigger_lifecycle")
                        .unwrap()
                        .reference_closure = Hash::new(b"changed lifecycle semantics").into()
                }
                2 => {
                    let DefinitionDescriptorV1::Implementation(bundle) =
                        &mut witness.implementation
                    else {
                        unreachable!()
                    };
                    bundle.code = ImplementationCodeV1::Native {
                        module: "iroha.lifecycle.composition.test.v1".into(),
                        reference_closure: Hash::new(b"arbitrary native implementation").into(),
                    };
                }
                3 => {
                    // Two supported originals do not authorize a newly hashed hybrid.
                    witness.implementation =
                        catalog.definitions[&catalog.lifecycle.bindings[0].implementation].clone();
                }
                _ => unreachable!(),
            }
            rebind(&mut witness);
            let error = witness.selected_identity().unwrap_err();
            assert!(
                error.to_string().contains("supported lifecycle runtime"),
                "{error}"
            );
        }
        // Also refuse a literal cross-pair with otherwise exact compiled originals.
        let mut crossed = witness_for_selection(combined.clone());
        crossed.implementation =
            catalog.definitions[&catalog.lifecycle.bindings[0].implementation].clone();
        assert!(crossed.selected_identity().is_err());

        let mut duplicate = witness_for_selection(combined);
        let DefinitionDescriptorV1::ServicesProfile(profile) = &mut duplicate.services else {
            unreachable!()
        };
        let mut entry = profile
            .services
            .iter()
            .find(|service| service.name == "trigger_lifecycle")
            .unwrap()
            .clone();
        entry.reference_closure = Hash::new(b"conflicting duplicate").into();
        profile.services.push(entry);
        let error = duplicate.selected_identity().unwrap_err();
        assert!(error.to_string().contains("services"), "{error}");
    }

    /// Pin the compiled services, implementation and complete binding hash across
    /// both activation orders and all stages of the Stock storage migration.
    #[test]
    fn lifecycle_supported_pairs_match_actual_catalog_and_both_activation_orders() {
        use iroha_core::runtime::{catalog::MigrationStep, stock_replay::MIGRATION};
        use iroha_data_model::runtime::STOCK_REPLAY_WIRE_IDS;

        pyo3::Python::initialize();
        let catalog = iroha_core::runtime::release_catalog().unwrap();
        let [time_then_ironwood, ironwood_then_time] = merged_selections_for_testing();
        let pair = |selection: &RootSelectionV1| {
            let owners = lifecycle_binding_owners(selection).unwrap();
            (
                selection.services_profile.0,
                owners.lifecycle.0,
                *iroha_crypto::HashOf::try_new(&selection.bindings)
                    .unwrap()
                    .as_ref(),
            )
        };
        let post_lifecycle = activate_for_testing(
            "iroha.governance.parliament.anonymous.v1",
            &catalog.lifecycle,
        );
        let post_combined = activate_for_testing(
            "iroha.governance.parliament.anonymous.v1",
            &time_then_ironwood,
        );
        let spartan_lifecycle = activate_for_testing("iroha.kagemusha.spartan.v1", &post_lifecycle);
        let spartan_combined = activate_for_testing("iroha.kagemusha.spartan.v1", &post_combined);
        let signing_keys = activate_for_testing("iroha.account.signing_key.v1", &post_combined);
        assert_eq!(time_then_ironwood, ironwood_then_time);
        let mut selections = vec![
            catalog.lifecycle.clone(),
            time_then_ironwood,
            post_lifecycle,
            post_combined,
            spartan_lifecycle,
            spartan_combined,
        ];
        for index in 0..4 {
            let root = &selections[index];
            let c10 = "iroha.runtime.ivm_c10.v1";
            let kernel = "iroha.runtime.lifecycle.v1";
            let bridge = "iroha.runtime.contract_lifecycle.v1";
            let registration = activate_for_testing(c10, root);
            let lifecycle = activate_for_testing(kernel, root);
            let contract = activate_for_testing(bridge, &lifecycle);
            let both = activate_for_testing(c10, &lifecycle);
            let all = activate_for_testing(c10, &contract);
            let mut crossed = witness_for_selection(all.clone());
            crossed
                .selection
                .bindings
                .iter_mut()
                .find(|binding| binding.wire_id == iroha_data_model::runtime::C10_WIRE_IDS[0])
                .unwrap()
                .interface = root.bindings[0].interface;
            assert!(lifecycle_binding_owners(&crossed.selection).is_some());
            assert!(crossed.selected_identity().is_err());
            selections.extend([registration, lifecycle, contract, both, all]);
        }
        // Include every kernel composition in the same order as the catalog generator.
        // Staging leaves all bindings unchanged. Cutover replaces the owners together,
        // and retiring the source table leaves the new binding identity intact.
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            Hash::new(b"SDK Stock lifecycle selection"),
        ));
        let migrate = |root: &RootSelectionV1| {
            let mut selected = root.clone();
            let mut cutover = None;
            for (height, step) in [
                (21, MigrationStep::Start),
                (22, MigrationStep::CutOver),
                (23, MigrationStep::Retire),
            ] {
                selected = catalog
                    .migration_step(
                        MIGRATION,
                        step,
                        &selected,
                        &catalog.definitions,
                        network,
                        height,
                        [0x73; 32],
                    )
                    .unwrap()
                    .apply(&selected, &catalog.definitions)
                    .unwrap()
                    .selection;
                let owners = lifecycle_binding_owners(&selected).unwrap();
                let witness = witness_for_selection(selected.clone());
                assert_eq!(witness.selected_identity().unwrap(), selected.id().unwrap());
                if step == MigrationStep::Start {
                    assert_eq!(pair(&selected), pair(root));
                    assert!(owners.stock.is_none());
                    continue;
                }
                let stock = owners.stock.unwrap();
                assert_ne!(owners.lifecycle, stock);
                if let Some(first) = cutover {
                    assert_eq!(pair(&selected), first);
                } else {
                    cutover = Some(pair(&selected));
                    for wire in STOCK_REPLAY_WIRE_IDS {
                        let mut partial = witness_for_selection(selected.clone());
                        partial
                            .selection
                            .bindings
                            .retain(|binding| binding.wire_id != wire);
                        assert!(lifecycle_binding_owners(&partial.selection).is_none());
                        assert!(partial.selected_identity().is_err());
                    }
                    // Preserve both owners while swapping the two distinct Stock
                    // interfaces. The complete binding hash must refuse it.
                    let mut crossed = witness;
                    let mut replay = crossed.selection.bindings.iter_mut().filter(|binding| {
                        STOCK_REPLAY_WIRE_IDS.contains(&binding.wire_id.as_str())
                    });
                    let checkpoint = replay.next().unwrap();
                    let settlement = replay.next().unwrap();
                    assert_ne!(checkpoint.interface, settlement.interface);
                    std::mem::swap(&mut checkpoint.interface, &mut settlement.interface);
                    assert_eq!(lifecycle_binding_owners(&crossed.selection), Some(owners));
                    assert!(crossed.selected_identity().is_err());
                }
            }
            selected
        };
        let mut stock: Vec<_> = selections
            .iter()
            .filter(|selection| {
                lifecycle_binding_owners(selection)
                    .unwrap()
                    .kernel
                    .is_some()
            })
            .map(migrate)
            .collect();
        let spartan_kernel = [4, 5]
            .map(|index| activate_for_testing("iroha.runtime.lifecycle.v1", &selections[index]));
        stock.extend(spartan_kernel.iter().map(migrate));
        selections.extend(stock);
        selections.extend(spartan_kernel);
        // Core applies Time and Ironwood last. Select them first here, then
        // require the same exact compact witnesses for all eight combinations.
        let reads = "iroha.dataspace.restricted_read_delegation.v1";
        let referenda = "iroha.governance.referenda.keyless.v1";
        let delegated = activate_for_testing(reads, &signing_keys);
        let keyless = activate_for_testing(referenda, &signing_keys);
        let both = activate_for_testing(reads, &keyless);
        assert_eq!(both, activate_for_testing(referenda, &delegated));
        let roots = [signing_keys, delegated, keyless, both];
        let polled = roots.each_ref().map(|selection| {
            activate_for_testing("iroha.governance.application_polls.v1", selection)
        });
        selections.extend(roots);
        selections.extend(polled);
        assert_eq!(
            SUPPORTED_LIFECYCLE_PAIRS,
            selections.iter().map(pair).collect::<Vec<_>>()
        );
        for (index, profile) in SUPPORTED_LIFECYCLE_PAIRS.iter().enumerate() {
            assert!(!SUPPORTED_LIFECYCLE_PAIRS[..index].contains(profile));
        }
        for selection in selections.into_iter().chain([ironwood_then_time]) {
            selection.check_closure(&catalog.definitions).unwrap();
            assert!(catalog.unsupported(&selection).is_none());
            let witness = witness_for_selection(selection);
            assert_eq!(
                witness.selected_identity().unwrap(),
                witness.selection.id().unwrap()
            );
        }
    }

    /// After the Taira bootstrap the family's four wires have their own owner; the lifecycle
    /// bundle still owns everything else, so the witness verifies. Any other second owner,
    /// or a family bound in part, is still refused.
    fn scoped_transition(combined: &RootSelectionV1) -> (RootSelectionV1, RootSelectionV1) {
        let catalog = iroha_core::runtime::release_catalog().unwrap();
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            Hash::new(b"scoped Taira SDK witness"),
        ));
        let mut previous = combined.clone();
        for height in [10, 11] {
            previous = iroha_core::runtime::keyed_state::next_change_set(
                network,
                &previous,
                &catalog.definitions,
                height,
                [1; 32],
            )
            .unwrap()
            .apply(&previous, &catalog.definitions)
            .unwrap()
            .selection;
        }
        let scoped = iroha_core::runtime::state_scope_permission::activation(
            &previous,
            &catalog.definitions,
            network,
            12,
            [1; 32],
        )
        .unwrap()
        .apply(&previous, &catalog.definitions)
        .unwrap()
        .selection;
        (previous, scoped)
    }

    // Account commitment, item 26. Core and the CLI pin the synthetic catalog
    // separately from the four-seat authority in taira_read_scope_v1.md.
    #[test]
    fn lifecycle_activation_matches_the_certified_taira_scope() {
        use iroha_crypto::{Algorithm, KeyPair, Signature};
        use iroha_data_model::runtime::{
            lifecycle::{ChangeSetV1, RootScopeV1, RuntimeNoticeV1, SelectionTransitionV1},
            taira_read_scope::{
                KEYED_PREDECESSOR, SCOPED_PERMISSION, SCOPED_SUCCESSOR,
                TAIRA_READ_SCOPE_VERSION_V1, TairaReadScopeCertificateV1, TairaReadScopePlanV1,
            },
        };
        use iroha_model_base::chain::ChainId;

        pyo3::Python::initialize();
        let (keyed, scoped) = scoped_transition(&merged_selections_for_testing()[0]);
        let (candidate_keyed, candidate_scoped) = (keyed.id().unwrap(), scoped.id().unwrap());
        // Core and the CLI independently derive these test-only catalog selections.
        assert_ne!(candidate_keyed, KEYED_PREDECESSOR);
        assert_ne!(candidate_scoped, SCOPED_SUCCESSOR);
        assert_eq!(
            hex::encode(candidate_keyed.0),
            "1dc0a1e04d9b646901874a4ccbd8135ffccba9e83f0c1fa6e2678d3fe6701a23"
        );
        assert_eq!(
            hex::encode(candidate_scoped.0),
            "1d92f9411b1c524583cf6295bffa2e130cea53658d713f9a9e747f4914e34ee5"
        );
        assert_eq!(
            hex::encode(KEYED_PREDECESSOR.0),
            "fdda49f61f74f9fe50344a952ccfe7c965beaa446c9c727ab20b349a05ca6b29"
        );
        assert_eq!(
            hex::encode(SCOPED_SUCCESSOR.0),
            "108d5cfd34150bd0502911564429fbd942f8048db63059fe61a2e24f89e2b1b5"
        );

        // A test committee exercises the real certificate verifier on an isolated
        // network. Neither candidate root may enter even the unsigned plan.
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            Hash::new(b"scoped Taira SDK witness"),
        ));
        let keys: [KeyPair; 4] = std::array::from_fn(|i| {
            KeyPair::try_from_seed(vec![i as u8 + 1; 32], Algorithm::Ed25519).unwrap()
        });
        let plan = TairaReadScopePlanV1 {
            version: TAIRA_READ_SCOPE_VERSION_V1,
            chain_id: ChainId::from("sdk-read-scope-test"),
            network_id: network,
            operation_id: [11; 32],
            change_set: ChangeSetV1 {
                network,
                root: RootScopeV1::Universal,
                predecessor: KEYED_PREDECESSOR,
                successor: SCOPED_SUCCESSOR,
                effective_height: 12,
                publish: vec![iroha_core::runtime::state_scope_permission::descriptor()],
                transitions: vec![SelectionTransitionV1::Activate(SCOPED_PERMISSION)],
                qualification: [1; 32],
            },
            notice: RuntimeNoticeV1 {
                blocks: 5,
                ms: 1,
                approval_cushion_ms: 1,
            },
            committee: keys.each_ref().map(|k| k.public_key().clone()),
            expires_at_unix_ms: 100_000,
            authorization_digest: [19; 32],
            release_digest: [20; 32],
            source_closure_digest: [21; 32],
        };
        let bytes = plan.signing_bytes().unwrap();
        let signatures = keys.map(|key| Signature::new(key.private_key(), &bytes));
        let certificate = TairaReadScopeCertificateV1 { plan, signatures };
        certificate.verify().unwrap();
        for (predecessor, successor) in [
            (candidate_keyed, SCOPED_SUCCESSOR),
            (KEYED_PREDECESSOR, candidate_scoped),
            (candidate_keyed, candidate_scoped),
        ] {
            let mut invalid = certificate.clone();
            invalid.plan.change_set.predecessor = predecessor;
            invalid.plan.change_set.successor = successor;
            assert!(invalid.plan.validate().is_err());
            assert!(invalid.verify().is_err());
        }
    }

    #[test]
    fn lifecycle_activation_pins_the_signing_key_owner_and_interface() {
        use iroha_data_model::isi::account_signing_key::SetAccountSigningKeyV1;
        pyo3::Python::initialize();
        let [combined, _] = merged_selections_for_testing();
        let parliament =
            activate_for_testing("iroha.governance.parliament.anonymous.v1", &combined);
        let selected = activate_for_testing("iroha.account.signing_key.v1", &parliament);
        let owners = lifecycle_binding_owners(&selected).unwrap();
        let key = owners.signing_key.unwrap();
        let index = selected
            .bindings
            .iter()
            .position(|binding| binding.wire_id == SetAccountSigningKeyV1::WIRE_ID)
            .unwrap();
        assert_eq!(selected.bindings[index].implementation, key);
        let mut crossed = witness_for_selection(selected.clone());
        assert_eq!(crossed.selected_identity().unwrap(), selected.id().unwrap());
        crossed.selection.bindings[index].interface = parliament.bindings[0].interface;
        assert_eq!(lifecycle_binding_owners(&crossed.selection), Some(owners));
        assert!(crossed.selected_identity().is_err());

        let mut crossed = witness_for_selection(selected);
        let foreign = combined.bindings[0].implementation;
        assert_ne!(key, foreign);
        crossed.selection.bindings[index].implementation = foreign;
        let slot = crossed.selection.active.binary_search(&key).unwrap();
        crossed.selection.active[slot] = foreign;
        crossed.selection.active.sort_unstable();
        assert!(lifecycle_binding_owners(&crossed.selection).is_some());
        assert!(crossed.selected_identity().is_err());
    }

    #[test]
    fn lifecycle_activation_pins_delegation_and_keyless_referendum_owners() {
        pyo3::Python::initialize();
        let [combined, _] = merged_selections_for_testing();
        let parliament =
            activate_for_testing("iroha.governance.parliament.anonymous.v1", &combined);
        let keys = activate_for_testing("iroha.account.signing_key.v1", &parliament);
        let reads = activate_for_testing("iroha.dataspace.restricted_read_delegation.v1", &keys);
        let both = activate_for_testing("iroha.governance.referenda.keyless.v1", &reads);
        let owners = lifecycle_binding_owners(&both).unwrap();
        let valid = witness_for_selection(both.clone());
        assert_eq!(valid.selected_identity().unwrap(), both.id().unwrap());
        // The alternative custody implementation uses the same wires and tables.
        let other = activate_for_testing("iroha.governance.referenda.v1", &reads);
        assert!(witness_for_selection(other).selected_identity().is_err());
        for owner in [
            owners.restricted_read.unwrap(),
            owners.citizen_referenda.unwrap(),
        ] {
            let mut wrong = witness_for_selection(both.clone());
            let index = both
                .bindings
                .iter()
                .position(|b| b.implementation == owner)
                .unwrap();
            wrong.selection.bindings[index].interface = owners.lifecycle;
            assert_eq!(lifecycle_binding_owners(&wrong.selection), Some(owners));
            assert!(wrong.selected_identity().is_err());
            let mut partial = witness_for_selection(both.clone());
            partial.selection.bindings.remove(index);
            assert!(lifecycle_binding_owners(&partial.selection).is_none());
            assert!(partial.selected_identity().is_err());
        }
    }

    #[test]
    fn lifecycle_activation_accepts_only_the_family_as_a_second_binding_owner() {
        pyo3::Python::initialize();
        let combined = merged_selections_for_testing()[0].clone();
        let catalog = iroha_core::runtime::release_catalog().unwrap();
        let (mut expected, scoped) = scoped_transition(&combined);
        expected
            .active
            .push(iroha_data_model::runtime::taira_read_scope::SCOPED_PERMISSION);
        expected.active.sort_unstable();
        assert_eq!(scoped, expected);
        let bootstrapped =
            activate_for_testing("iroha.governance.parliament.anonymous.v1", &scoped);
        assert_ne!(bootstrapped.services_profile, combined.services_profile);
        let witness = witness_for_selection(bootstrapped.clone());
        assert_eq!(
            witness.selected_identity().unwrap(),
            bootstrapped.id().unwrap()
        );
        let owners = lifecycle_binding_owners(&bootstrapped).unwrap();
        let owner = owners.lifecycle;
        let family = owners.parliament.unwrap();
        assert_ne!(family, owner);

        // A complete four-wire group taken from another valid Spartan composition
        // still has a different predecessor and therefore a different authorized owner.
        let spartan = activate_for_testing("iroha.kagemusha.spartan.v1", &bootstrapped);
        let scoped_owners = lifecycle_binding_owners(&spartan).unwrap();
        assert_eq!(
            witness_for_selection(spartan.clone())
                .selected_identity()
                .unwrap(),
            spartan.id().unwrap()
        );
        let mut crossed = witness_for_selection(spartan.clone());
        let standalone = activate_for_testing(
            "iroha.governance.parliament.anonymous.v1",
            &catalog.lifecycle,
        );
        let other = activate_for_testing("iroha.kagemusha.spartan.v1", &standalone);
        let foreign = lifecycle_binding_owners(&other).unwrap().spartan.unwrap();
        let expected = scoped_owners.spartan.unwrap();
        assert_ne!(expected, foreign);
        for binding in &mut crossed.selection.bindings {
            if binding.implementation == expected {
                binding.implementation = foreign;
            }
        }
        *crossed
            .selection
            .active
            .iter_mut()
            .find(|id| **id == expected)
            .unwrap() = foreign;
        crossed.selection.active.sort_unstable();
        assert!(lifecycle_binding_owners(&crossed.selection).is_some());
        assert!(crossed.selected_identity().is_err());
        let mut partial = witness_for_selection(spartan);
        partial.selection.bindings.retain(|binding| {
            binding.wire_id != iroha_data_model::runtime::KAGEMUSHA_SPARTAN_WIRE_IDS[0]
        });
        assert!(partial.selected_identity().is_err());
        // A different implementation owning exactly the four family wires still lacks the pin.
        let mut impostor = witness_for_selection(bootstrapped.clone());
        let foreign = catalog.lifecycle.bindings[0].implementation;
        assert_ne!(family, foreign);
        for binding in &mut impostor.selection.bindings {
            if binding.implementation == family {
                binding.implementation = foreign;
            }
        }
        *impostor
            .selection
            .active
            .iter_mut()
            .find(|id| **id == family)
            .unwrap() = foreign;
        impostor.selection.active.sort_unstable();
        assert_eq!(
            lifecycle_binding_owners(&impostor.selection),
            Some(iroha_data_model::runtime::LifecycleBindingOwners {
                parliament: Some(foreign),
                ..owners
            })
        );
        assert!(impostor.selected_identity().is_err());
        // An unrelated binding moved to the family's owner.
        let mut unrelated = witness_for_selection(bootstrapped.clone());
        let moved = unrelated
            .selection
            .bindings
            .iter_mut()
            .find(|binding| {
                !iroha_data_model::runtime::PARLIAMENT_ANONYMOUS_WIRE_IDS
                    .contains(&binding.wire_id.as_str())
            })
            .unwrap();
        moved.implementation = family;
        let error = unrelated.selected_identity().unwrap_err();
        assert!(
            error.to_string().contains("supported lifecycle runtime"),
            "{error}"
        );
        // The family bound only in part.
        let mut partial = witness_for_selection(bootstrapped);
        partial.selection.bindings.retain(|binding| {
            binding.wire_id != iroha_data_model::runtime::PARLIAMENT_ANONYMOUS_WIRE_IDS[0]
        });
        assert!(partial.selected_identity().is_err());
    }

    #[test]
    fn lifecycle_supported_services_are_exactly_the_native_successor() {
        let catalog = iroha_core::runtime::release_catalog().unwrap();
        println!(
            "M4_WIRE_SCHEMA_HASH={}",
            hex::encode(iroha_core::release_identity::wire_schema_hash())
        );
        println!(
            "M4_IVM_ABI_HASH={}",
            hex::encode(ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1))
        );
        assert_eq!(
            supported_services(),
            catalog.definitions[&catalog.lifecycle.services_profile]
        );
        let DefinitionDescriptorV1::ServicesProfile(mut altered) = supported_services() else {
            unreachable!()
        };
        altered.services[0].reference_closure = Hash::new(b"changed authorization").into();
        assert_ne!(
            DefinitionDescriptorV1::ServicesProfile(altered),
            supported_services()
        );
    }

    #[test]
    fn lifecycle_activation_json_preflight_rejects_deep_and_long_allocating_values() {
        pyo3::Python::initialize();
        assert!(
            ActivationWitness::parse(Some(&format!("{}0{}", "[".repeat(49), "]".repeat(49))))
                .is_err()
        );
        assert!(ActivationWitness::parse(Some(&format!("\"{}\"", "x".repeat(4097)))).is_err());
        assert!(ActivationWitness::parse(Some("{}")).is_err());
    }
    #[test]
    fn lifecycle_activation_accepts_thousands_of_selective_cuts_with_fixed_world_cost() {
        pyo3::Python::initialize();
        let catalog = iroha_core::runtime::release_catalog().unwrap();
        let selection = catalog.lifecycle.clone();
        let selected = selection.id().unwrap();
        let implementation = catalog.definitions[&selection.bindings[0].implementation].clone();
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            Hash::new(b"large World lineage"),
        ));
        let mut runtime_proof = LifecycleRuntimeProofV1 {
            height: 2, execution_selection: selected, post_selection: selected,
            siblings: vec![iroha_data_model::sumeragi_finality::lifecycle_runtime::LifecycleRuntimeProofStepV1 {
                level: 255, hash: Hash::new(b"other per-block write subtree"),
            }],
        };
        let mut continuations = Vec::new();
        for height in 3..=4097 {
            let mut proof = runtime_proof.clone();
            proof.height = height;
            continuations.push(proof);
        }
        let services = supported_services();
        let json = json::to_json(&norito::json!({
            "runtime_proof": runtime_proof,
            "continuation_proofs": continuations,
            "selection": selection,
            "services": services,
            "implementation": implementation,
        }))
        .unwrap();
        println!("M4_ACTIVATION_WITNESS_4096_BYTES={}", json.len());
        assert!(json.len() < 2 * 1024 * 1024, "{}", json.len());
        let witness = ActivationWitness::parse(Some(&json)).unwrap().unwrap();
        witness.require_continuation_count(4095).unwrap();
        assert_eq!(witness.selected_identity().unwrap(), selected);
        assert!(witness.require_continuation_count(4094).is_err());
        assert!(witness.require_continuation_count(4096).is_err());
        for proof in std::iter::once(&witness.runtime_proof).chain(&witness.continuation_proofs) {
            let root = proof.computed_root(network).unwrap();
            assert!(proof.verify(network, proof.height, selected, root));
        }
        // A forged branch remains untrusted regardless of any claimed World size.
        runtime_proof.siblings[0].hash = Hash::new(b"forged subtree");
        assert_ne!(
            runtime_proof.computed_root(network),
            witness.runtime_proof.computed_root(network)
        );
    }
}
