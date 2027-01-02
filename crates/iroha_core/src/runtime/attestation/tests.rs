//! Release support and node-owned attestation of executable runtime transitions.

use iroha_crypto::{Algorithm, Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    runtime::{
        definition::{DefinitionDescriptorV1, ImplementationDescriptorV1},
        lifecycle::{ChangeSetV1, RuntimeNoticeV1},
    },
};

use super::*;
use crate::runtime::change_set::{check_attestation, successor, test_support};

#[test]
fn migration_refusals_identify_the_committed_status_and_only_its_own_height() {
    use MigrationStatusV1::*;
    let migration = DefinitionId([0xab; 32]);
    let hex = "ab".repeat(32);
    assert_eq!(
        NodeAttestationError::MigrationPredecessorMismatch(migration).to_string(),
        format!("migration_predecessor_mismatch migration={hex}")
    );
    for (status, expected) in [
        (None, "Absent height=-"),
        (Some(Running), "Running height=-"),
        (Some(Complete(98)), "Complete height=98"),
        (Some(CutOver(122)), "CutOver height=122"),
        (Some(Drained(123)), "Drained height=123"),
        (Some(Faulted(99)), "Faulted height=99"),
        (Some(StaleWrite(125)), "StaleWrite height=125"),
        (Some(Replaced(126)), "Replaced height=126"),
    ] {
        assert_eq!(
            migration_not_ready(migration, status).to_string(),
            format!("migration_not_ready migration={hex} status={expected}")
        );
    }
}

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([0x11; 32])))
}

fn validators() -> Vec<KeyPair> {
    (1..=4)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519))
        .collect()
}

fn keys(pairs: &[KeyPair]) -> Vec<PublicKey> {
    pairs.iter().map(|pair| pair.public_key().clone()).collect()
}

/// A State whose committee is `committee` and whose World records `change` with `status`.
fn state_with(
    change: &ChangeSetV1,
    committee: &[PublicKey],
    status: ChangeSetStatusV1,
) -> crate::state::State {
    state_with_window(change, committee, status, std::num::NonZeroU64::MIN)
}

fn state_with_window(
    change: &ChangeSetV1,
    committee: &[PublicKey],
    status: ChangeSetStatusV1,
    support_window_blocks: std::num::NonZeroU64,
) -> crate::state::State {
    let state = crate::state::State::new_for_testing(
        crate::state::World::default(),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    );
    {
        let mut topology = state.commit_topology.block();
        topology.clear();
        topology.extend(
            committee
                .iter()
                .cloned()
                .map(iroha_model_base::peer::PeerId::new),
        );
        topology.commit();
    }
    let mut change_sets = state.world.runtime_change_sets.block();
    change_sets.insert(
        change.id().expect("change-set identity"),
        ChangeSetRecordV1 {
            support_window_blocks,
            change_set: change.clone(),
            status,
            proposed_ms: 0,
            approved_height: 10,
            approved_ms: 0,
            notice: RuntimeNoticeV1 {
                blocks: 100,
                ms: 0,
                approval_cushion_ms: 0,
            },
            attestations: Vec::new(),
        },
    );
    change_sets.commit();
    state
}

#[test]
fn a_supported_change_set_is_attested_with_the_node_key_for_its_committee() {
    let change = test_support::deprecate_baseline_bundle(network(), 150);
    let id = change.id().expect("change-set identity");
    let pairs = validators();
    let committee = keys(&pairs);
    let state = state_with(&change, &committee, ChangeSetStatusV1::Scheduled);
    let world = state.world_view();

    let signed = sign_support(&world, &committee, 42, id, &pairs[2], [0x55; 32])
        .expect("this release executes the successor");

    let attestation = &signed.attestation;
    assert_eq!(attestation.validator, *pairs[2].public_key());
    assert_eq!(attestation.successor, change.successor);
    assert_eq!(attestation.predecessor, change.predecessor);
    assert_eq!(attestation.release, [0x55; 32]);
    assert_eq!(attestation.tested_checkpoint, 42);
    assert_eq!(
        (attestation.valid_from, attestation.valid_until),
        (150, 151)
    );
    let record = world
        .runtime_change_sets()
        .get(&id)
        .expect("recorded change set");
    check_attestation(record, id, &signed, &committee)
        .expect("Core accepts the node's attestation");
}

#[test]
fn late_signing_covers_the_entire_frozen_window_through_the_last_representable_end() {
    let pairs = validators();
    let committee = keys(&pairs);
    let key = &pairs[0];
    for start in [150, u64::MAX - 4] {
        let change = test_support::deprecate_baseline_bundle(network(), start);
        let id = change.id().unwrap();
        let state = state_with_window(
            &change,
            &committee,
            ChangeSetStatusV1::Scheduled,
            std::num::NonZeroU64::new(4).unwrap(),
        );
        let world = state.world_view();
        let record = world.runtime_change_sets().get(&id).unwrap();
        let signed = sign_support(&world, &committee, start + 1, id, key, [0x55; 32]).unwrap();
        let statement = &signed.attestation;
        assert_eq!(statement.tested_checkpoint, start + 1);
        assert_eq!(
            (statement.valid_from, statement.valid_until),
            (start, start + 4)
        );
        check_attestation(record, id, &signed, &committee).unwrap();

        // Both narrower signatures cover the current height, but neither binds every retry.
        for (from, until) in [(start + 1, start + 4), (start, start + 3)] {
            let partial = SupportAttestationV1 {
                valid_from: from,
                valid_until: until,
                ..statement.clone()
            }
            .sign(key.private_key())
            .unwrap();
            assert!(partial.attestation.counts_for(id, start + 1));
            assert!(check_attestation(record, id, &partial, &committee).is_err());
        }
    }
}

#[test]
fn signing_requires_a_carrier_before_the_last_possible_activation() {
    let pairs = validators();
    let committee = keys(&pairs);
    for (start, width) in [
        (150, 1),
        (150, 3),
        (150, 4),
        (u64::MAX - 1, 1),
        (u64::MAX - 3, 3),
        (u64::MAX - 4, 4),
    ] {
        let change = test_support::deprecate_baseline_bundle(network(), start);
        let id = change.id().unwrap();
        let state = state_with_window(
            &change,
            &committee,
            ChangeSetStatusV1::Scheduled,
            std::num::NonZeroU64::new(width).unwrap(),
        );
        let world = state.world_view();
        let record = world.runtime_change_sets().get(&id).unwrap();
        let end = record.support_window_end().unwrap();
        let draft = |height| sign_support(&world, &committee, height, id, &pairs[0], [1; 32]);
        // A transaction at end − 2 can count at the last start, end − 1.
        let signed = draft(end - 3).unwrap();
        check_attestation(record, id, &signed, &committee).unwrap();
        assert!(signed.attestation.counts_for(id, end - 1));
        for height in [end - 2, end - 1, end, u64::MAX] {
            assert!(
                matches!(
                    draft(height),
                    Err(ExecutionAttemptError::Rejected(NodeAttestationError::NoLongerApplies(reason)))
                        if reason.contains("carrier")
                ),
                "the next carrier leaves no activation start"
            );
        }
    }
}

#[test]
fn signing_respects_the_retained_support_order_including_ties() {
    use crate::runtime::change_set::record_attestation;
    let pairs = validators();
    let committee = keys(&pairs);
    let change = test_support::deprecate_baseline_bundle(network(), 150);
    let id = change.id().unwrap();
    let state = state_with(&change, &committee, ChangeSetStatusV1::Scheduled);
    let draft = |height| {
        sign_support(
            &state.world_view(),
            &committee,
            height,
            id,
            &pairs[0],
            [1; 32],
        )
    };
    let retain = |signed| {
        let mut records = state.world.runtime_change_sets.block();
        let mut record = records.get(&id).unwrap().clone();
        check_attestation(&record, id, &signed, &committee).unwrap();
        record_attestation(&mut record, signed);
        records.insert(id, record);
        records.commit();
    };
    let original = draft(42).unwrap();
    retain(original.clone());
    assert!(draft(42).is_ok());
    assert!(draft(43).is_ok());
    let mut extended = original.attestation;
    extended.valid_until += 1;
    retain(extended.sign(pairs[0].private_key()).unwrap());
    assert!(
        matches!(
            draft(43),
            Err(ExecutionAttemptError::Rejected(NodeAttestationError::NoLongerApplies(reason)))
                if reason.contains("older support")
        ),
        "a locally drafted statement would be rejected by admission"
    );
}

#[test]
fn signer_refuses_an_overflowing_window_instead_of_signing_a_shorter_interval() {
    let pairs = validators();
    let committee = keys(&pairs);
    let change = test_support::deprecate_baseline_bundle(network(), u64::MAX - 2);
    let id = change.id().unwrap();
    let state = state_with_window(
        &change,
        &committee,
        ChangeSetStatusV1::Scheduled,
        std::num::NonZeroU64::new(3).unwrap(),
    );
    let world = state.world_view();
    assert!(matches!(
        sign_support(&world, &committee, 42, id, &pairs[0], [0x55; 32]),
        Err(ExecutionAttemptError::Rejected(NodeAttestationError::NoLongerApplies(reason)))
            if reason == "support window end overflows"
    ));
}

#[test]
fn unfinished_game_export_is_not_drafted_or_signed_without_rewriting_frozen_consensus() {
    use crate::runtime::catalog::additions::{ENDORSED_RUNTIME_UPGRADE_PROPOSAL, GAME_PARTITIONS};
    let catalog = release_catalog().unwrap();
    let world = crate::state::World::new();
    crate::runtime::activate_additions_for_testing(
        &world,
        ENDORSED_RUNTIME_UPGRADE_PROPOSAL.module,
    )
    .unwrap();
    let change = {
        let view = world.view();
        assert!(matches!(
            crate::runtime::draft_addition(&view, network(), GAME_PARTITIONS.module, 200, [1; 32])
                .unwrap_err(),
            CatalogError::Addition { module, reason }
                if module == GAME_PARTITIONS.module
                    && reason == crate::runtime::catalog::UNQUALIFIED_NATIVE_REASON
        ));
        catalog
            .activation(
                GAME_PARTITIONS.module,
                view.runtime_selection(),
                &PublishedDefinitions(view.runtime_definitions()),
                network(),
                200,
                [1; 32],
            )
            .unwrap()
    };
    let id = change.id().unwrap();
    {
        let mut block = world.block();
        block.runtime_change_sets.insert(
            id,
            ChangeSetRecordV1 {
                support_window_blocks: std::num::NonZeroU64::MIN,
                change_set: change.clone(),
                status: ChangeSetStatusV1::Scheduled,
                proposed_ms: 0,
                approved_height: 10,
                approved_ms: 0,
                notice: RuntimeNoticeV1 {
                    blocks: 100,
                    ms: 0,
                    approval_cushion_ms: 0,
                },
                attestations: Vec::new(),
            },
        );
        block.commit();
    }
    let world = world.view();
    let pairs = validators();
    let committee = keys(&pairs);
    assert!(matches!(
        successor_selection(&world, id),
        Err(NodeAttestationError::Unqualified { .. })
    ));
    assert!(matches!(
        sign_support(&world, &committee, 42, id, &pairs[0], [1; 32]),
        Err(ExecutionAttemptError::Rejected(
            NodeAttestationError::Unqualified { .. }
        ))
    ));
    let selection = successor(
        &change,
        id,
        world.runtime_selection(),
        &BTreeMap::new(),
        &PublishedDefinitions(world.runtime_definitions()),
    )
    .expect("the frozen consensus kernel retains its original transition semantics");
    assert_eq!(
        release_support(catalog, &selection),
        ReleaseSupport::Supported,
        "local qualification must not relabel historical code as missing at startup"
    );
    assert!(
        super::super::catalog::unqualified_native_activation(
            &selection,
            &selection,
            &catalog.definitions
        )
        .is_none(),
        "retained historical definitions do not become newly activated"
    );
}

#[test]
fn observation_and_signing_require_capacity_for_the_projected_result_profile() {
    use iroha_data_model::{
        block::output_budget::{ExecutionOutputPhase as Phase, ExecutionOutputTerminalCeilings},
        parameter::{ExecutionOutputPolicyV1, Parameter, system::BlockParameter},
    };

    let catalog = release_catalog().unwrap();
    let published: BTreeMap<_, _> = catalog
        .baseline_definitions
        .iter()
        .map(|id| (*id, catalog.definitions[id].clone()))
        .collect();
    let c10 = catalog
        .activation(
            crate::runtime::catalog::additions::IVM_C10.module,
            &catalog.baseline,
            &published,
            network(),
            150,
            [0xc1; 32],
        )
        .unwrap();
    let lifecycle = crate::runtime::lifecycle_activation::from_selection(
        catalog.clone(),
        &catalog.baseline,
        &published,
        network(),
        150,
        [0x19; 32],
    )
    .unwrap();
    let pairs = validators();
    let committee = keys(&pairs);
    let ordinary = ExecutionOutputTerminalCeilings::derive().unwrap();
    let mut tight = ExecutionOutputPolicyV1::bootstrap();
    tight.max_pipeline_triggers = 0;
    tight.max_time_triggers = 1;
    tight.max_time_invocations = 1;
    tight.max_outputs = 2;
    tight.max_output_bytes = ordinary
        .for_phase(Phase::Network)
        .max(ordinary.for_phase(Phase::Time));
    tight.validate().unwrap();

    for change in [c10, lifecycle] {
        let id = change.id().unwrap();
        let state = state_with(&change, &committee, ChangeSetStatusV1::Scheduled);
        {
            let world = state.world_view();
            let (record, projected, support) = successor_release_support(&world, id).unwrap();
            assert_eq!(support, ReleaseSupport::Supported);
            assert_eq!(projected.id().unwrap(), change.successor);
            let signed = sign_support(&world, &committee, 42, id, &pairs[0], [0x55; 32]).unwrap();
            check_attestation(&record, id, &signed, &committee).unwrap();
        }

        let mut parameters = crate::state::parameter_cell_block_for_testing(&state.world).unwrap();
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            Parameter::Block(BlockParameter::ExecutionOutput(tight)),
            state.world.sccp_committee_generations.allocation_budget(),
        )
        .unwrap();
        parameters.commit();
        let world = state.world_view();
        assert_eq!(world.runtime_selection(), &catalog.baseline);
        assert_eq!(
            committed_release_support(catalog, &world).unwrap(),
            ReleaseSupport::Supported
        );
        let (_, projected) = successor_selection(&world, id).expect("still structurally valid");
        assert_eq!(projected.id().unwrap(), change.successor);
        let observed = successor_release_support(&world, id).unwrap_err();
        let signing = sign_support(&world, &committee, 42, id, &pairs[0], [0x55; 32]).unwrap_err();
        for error in [observed, signing] {
            assert!(
                matches!(
                    error,
                    ExecutionAttemptError::Rejected(NodeAttestationError::OutputSupport(ref reason))
                        if reason == "execution output envelope has invalid terminal ceilings"
                ),
                "{error:?}"
            );
        }
        drop(world);
        // A restored selection must meet the same capacity requirement as a signed successor.
        let mut selection = state.world.runtime_selection.block();
        *selection.get_mut() = projected;
        selection.commit();
        assert!(matches!(
            committed_release_support(catalog, &state.world_view()),
            Err(ReleaseSupportError::OutputSupport(reason))
                if reason == "execution output envelope has invalid terminal ceilings"
        ));
    }
}

#[test]
fn a_node_refuses_to_attest_a_submitted_change_that_misuses_the_vault_deposit_query() {
    use crate::runtime::vault_deposit_query as query;

    let pairs = validators();
    let committee = keys(&pairs);
    for (root, change, allowed) in query::submitted_changes_for_testing(network(), 150) {
        let id = change.id().expect("change-set identity");
        let state = state_with(&change, &committee, ChangeSetStatusV1::Scheduled);
        query::install_root_for_testing(&state.world, &root);
        let world = state.world_view();
        let signed = sign_support(&world, &committee, 42, id, &pairs[0], [0x55; 32]);
        if allowed {
            signed.expect("this release implements the query");
            continue;
        }
        let error = signed.expect_err("a node must not support this change");
        let ExecutionAttemptError::Rejected(NodeAttestationError::NoLongerApplies(reason)) = error
        else {
            panic!("{error:?}");
        };
        assert!(reason.contains("signed vault deposit"), "{reason}");
    }
}

#[test]
fn a_release_that_lacks_a_successor_definition_refuses_to_attest() {
    let change = test_support::add_instruction(network(), 150);
    let id = change.id().expect("change-set identity");
    let pairs = validators();
    let committee = keys(&pairs);
    let state = state_with(&change, &committee, ChangeSetStatusV1::Scheduled);
    let world = state.world_view();

    let error = sign_support(&world, &committee, 42, id, &pairs[0], [0x55; 32])
        .expect_err("this release does not implement the added instruction");
    let ExecutionAttemptError::Rejected(NodeAttestationError::Unsupported {
        selection,
        definition,
    }) = error
    else {
        panic!("{error:?}");
    };
    assert_eq!(selection, change.successor);
    let (_, successor) = successor_selection(&world, id).expect("the change set applies");
    assert_eq!(
        successor.id().expect("successor identity"),
        change.successor
    );
    assert_eq!(
        release_support(release_catalog().expect("catalog"), &successor),
        ReleaseSupport::Missing(definition)
    );
    assert!(
        change
            .publish
            .iter()
            .any(|descriptor| descriptor.id().expect("identity") == definition),
        "the missing definition is one the change set publishes"
    );
}

#[test]
fn a_release_refuses_to_attest_unimplemented_storage_effects() {
    let pairs = validators();
    let committee = keys(&pairs);
    for (change, operation) in [
        (
            test_support::retire_baseline_storage(network(), 150),
            "storage migration cutover",
        ),
        (
            test_support::activate_migration(network(), 150),
            "migration execution",
        ),
    ] {
        let id = change.id().expect("identity");
        let state = state_with(&change, &committee, ChangeSetStatusV1::Scheduled);
        let world = state.world_view();
        let error = sign_support(&world, &committee, 42, id, &pairs[0], [0x55; 32])
            .expect_err("understanding the successor's definitions is insufficient");
        assert!(
            matches!(
                error,
                ExecutionAttemptError::Rejected(NodeAttestationError::NoLongerApplies(_))
            ),
            "{error}"
        );
        assert!(error.to_string().contains(operation), "{error}");
    }
    // Installing storage is an effect this release performs; it still attests only storage its
    // release implements.
    for cell in [false, true] {
        let change = test_support::install_storage(network(), 150, cell);
        let id = change.id().expect("identity");
        let state = state_with(&change, &committee, ChangeSetStatusV1::Scheduled);
        let world = state.world_view();
        let error = sign_support(&world, &committee, 42, id, &pairs[0], [0x55; 32])
            .expect_err("this release does not implement the installed storage");
        assert!(
            matches!(
                error,
                ExecutionAttemptError::Rejected(NodeAttestationError::Unsupported { .. })
            ),
            "{error}"
        );
    }
    let retirement = test_support::retire_baseline_storage(network(), 150);
    let catalog = release_catalog().expect("catalog");
    let applied = retirement
        .apply(&catalog.baseline, &catalog.definitions)
        .expect("closed selection");
    assert_eq!(
        release_support(catalog, &applied.selection),
        ReleaseSupport::Supported,
        "the regression needs no unknown definition: it removes compiled storage"
    );
}

#[test]
fn only_a_committee_member_attests_a_recorded_scheduled_change_set() {
    let change = test_support::deprecate_baseline_bundle(network(), 150);
    let id = change.id().expect("change-set identity");
    let pairs = validators();
    let committee = keys(&pairs[..3]);
    let state = state_with(&change, &committee, ChangeSetStatusV1::Scheduled);
    let world = state.world_view();
    assert!(matches!(
        sign_support(&world, &committee, 42, id, &pairs[3], [0x55; 32]),
        Err(ExecutionAttemptError::Rejected(
            NodeAttestationError::NotInCommittee
        ))
    ));
    let unknown = ChangeSetId([0xEE; 32]);
    assert!(matches!(
        sign_support(&world, &committee, 42, unknown, &pairs[0], [0x55; 32]),
        Err(ExecutionAttemptError::Rejected(NodeAttestationError::NotRecorded(actual))) if actual == unknown
    ));
    let activated = state_with(&change, &committee, ChangeSetStatusV1::Activated(150));
    assert!(matches!(
        sign_support(&activated.world_view(), &committee, 42, id, &pairs[0], [0x55; 32]),
        Err(ExecutionAttemptError::Rejected(NodeAttestationError::NotScheduled(actual))) if actual == id
    ));
}

#[test]
fn the_release_digest_binds_the_build_and_every_implemented_definition() {
    let catalog = release_catalog().expect("catalog");
    let build = BuildStatus {
        version: "3.0.0".into(),
        git_commit_sha: "0123456789abcdef0123456789abcdef01234567".into(),
        dpn_validator_release_commit: "unknown".into(),
        cargo_features: "default".into(),
        target_triple: "aarch64-apple-darwin".into(),
        wire_schema_hash: "00".repeat(32),
    };
    let digest = release_digest(&build, catalog).expect("release digest");
    assert_eq!(release_digest(&build, catalog), Ok(digest), "deterministic");

    let mut other_build = build.clone();
    other_build.cargo_features = "default,telemetry".into();
    assert_ne!(release_digest(&other_build, catalog), Ok(digest));

    let mut fewer = catalog.clone();
    let dropped = fewer
        .definitions
        .keys()
        .copied()
        .find(|id| {
            matches!(
                fewer.definitions[id],
                DefinitionDescriptorV1::Implementation(ImplementationDescriptorV1 { .. })
            )
        })
        .expect("an implementation");
    fewer.definitions.remove(&dropped);
    assert_ne!(release_digest(&build, &fewer), Ok(digest));
}

#[test]
fn the_release_advertises_dormant_profiles_while_each_root_requires_its_selection() {
    let catalog = release_catalog().expect("catalog");
    let implemented = release_host_profiles(catalog);
    assert!(
        !implemented.is_empty(),
        "the release implements the baseline host profile"
    );
    assert!(implemented.iter().all(|id| matches!(
        catalog.definitions[id],
        DefinitionDescriptorV1::HostProfile(_)
    )));
    let required = active_host_profiles(&catalog.baseline, &catalog.definitions);
    assert_eq!(required.len(), 1);
    assert!(required.iter().all(|id| implemented.contains(id)));
    let definition =
        |id| crate::smartcontracts::ivm::profile::ResolvedIvmProfile::of_id(id).definition_id();
    let ordinary = definition(ivm::IvmProfileId::C10_ABI_V1);
    let lifecycle = definition(ivm::IvmProfileId::C10_RUNTIME_LIFECYCLE);
    let pair = definition(ivm::IvmProfileId::C10_AXT_PAIR);
    assert_eq!(required, [ordinary]);
    let mut all = [ordinary, lifecycle, pair];
    all.sort();
    assert_eq!(implemented, all);
    let mut selected = catalog.baseline.clone();
    selected.active.push(lifecycle);
    selected.active.sort();
    let mut required_without_pair = [ordinary, lifecycle];
    required_without_pair.sort();
    assert_eq!(
        active_host_profiles(&selected, &catalog.definitions),
        required_without_pair
    );
    let state = crate::state::State::new_for_testing(
        crate::state::World::default(),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    );
    assert_eq!(
        committed_host_profiles(&state.world_view()),
        required,
        "a World founded on the baseline requires exactly its host profiles"
    );
}

#[test]
fn successor_support_uses_exact_scheduled_and_target_publications() {
    use crate::runtime::change_set::successor_with_definitions;
    let catalog = release_catalog().unwrap();
    let first = test_support::add_instruction(network(), 100);
    let applied_first = first
        .apply(&catalog.baseline, &catalog.definitions)
        .unwrap();
    let mut second = test_support::install_storage(network(), 150, false);
    second.predecessor = applied_first.selection.id().unwrap();
    let storage = second.publish[0].id().unwrap();
    let mut after = applied_first.selection.clone();
    after.installed_storage.push(storage);
    after.installed_storage.sort();
    second.successor = after.id().unwrap();
    let committee = keys(&validators());
    let state = state_with(&second, &committee, ChangeSetStatusV1::Scheduled);
    let first_id = first.id().unwrap();
    {
        let mut records = state.world.runtime_change_sets.block();
        records.insert(
            first_id,
            ChangeSetRecordV1 {
                support_window_blocks: std::num::NonZeroU64::MIN,
                change_set: first.clone(),
                status: ChangeSetStatusV1::Scheduled,
                proposed_ms: 0,
                approved_height: 10,
                approved_ms: 0,
                notice: RuntimeNoticeV1 {
                    blocks: 0,
                    ms: 0,
                    approval_cushion_ms: 0,
                },
                attestations: vec![],
            },
        );
        records.commit();
    }
    let world = state.world_view();
    let scheduled: BTreeMap<_, _> = world
        .runtime_change_sets()
        .iter()
        .map(|(id, record)| (*id, record.clone()))
        .collect();
    let original = PublishedDefinitions(world.runtime_definitions());
    let projection = successor_with_definitions(
        &second,
        second.id().unwrap(),
        world.runtime_selection(),
        &scheduled,
        &original,
    )
    .unwrap();
    let definitions = projection.definitions(&original);
    for descriptor in first.publish.iter().chain(&second.publish) {
        let id = descriptor.id().unwrap();
        assert!(
            original.definition(&id).is_none(),
            "future publication is not in committed World"
        );
        assert_eq!(definitions.definition(&id), Some(descriptor));
    }
    assert_eq!(projection.selection, after);
    let (_, observed, support) = successor_release_support(&world, second.id().unwrap()).unwrap();
    assert_eq!(observed, after);
    assert_eq!(
        support,
        release_support(catalog, &after),
        "native support remains the unchanged catalog verdict"
    );
}

#[test]
fn support_schedule_preserves_local_causes_and_rejects_malformed_authority() {
    use crate::sumeragi::schedule::ScheduleError;
    let budget = iroha_allocation::AllocationBudget::new(8);
    let occupied = budget.try_reserve_bytes(8).expect("fill pool");
    let refusal = budget.try_reserve_bytes(1).expect_err("pool is full");
    let ExecutionAttemptError::Deferred(owner) =
        schedule_attempt_error(ScheduleError::Admission(refusal.clone()))
    else {
        panic!("local capacity refusal became a protocol error");
    };
    assert_eq!(owner.allocation_refusal(), Some(&refusal));
    drop(occupied);
    let ExecutionAttemptError::Deferred(owner) = schedule_attempt_error(ScheduleError::Allocator {
        requested_bytes: 42,
    }) else {
        panic!("local allocator refusal became a protocol error");
    };
    assert!(matches!(
        owner.allocator_refusal().unwrap().buffer_error(),
        Some(iroha_allocation::ChargedBufferError::Allocator {
            requested_bytes: 42
        })
    ));
    assert!(matches!(
        schedule_attempt_error(ScheduleError::Malformed),
        ExecutionAttemptError::Rejected(ScheduleError::Malformed)
    ));
}
