//! Governed change-set activation and read-only provenance; fixture scheduling is not governance qualification.

use std::{collections::BTreeMap, num::NonZeroU64};

use super::*;
use crate::{
    state::{StorageReadOnly, World, WorldReadOnly},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig, fixture_keys},
};
use iroha_data_model::runtime::lifecycle::{
    ChangeSetRecordV1, RuntimeNoticeV1, SupportAttestationV1,
};

/// Supply an approved record only through the test setup boundary. Its admission,
/// validator signatures, activation readiness and subsequent blocks use production code.
fn schedule(chain: &CertifiedTestChain, attest: bool) -> ChangeSetId {
    let change = prepare_lifecycle_change_set(
        chain.state().view().world(),
        chain.network_id(),
        3,
        [0x91; 32],
    )
    .unwrap();
    let (id, record) = approved_record(chain, change, &BTreeMap::new(), 0, NonZeroU64::MIN, attest);
    chain.setup_world_at(record.approved_ms + 1, |tx| {
        tx.world.runtime_change_sets.insert(id, record);
    });
    id
}

fn approved_record(
    chain: &CertifiedTestChain,
    change: ChangeSetV1,
    scheduled: &BTreeMap<ChangeSetId, ChangeSetRecordV1>,
    ms: u64,
    support_window_blocks: NonZeroU64,
    attest: bool,
) -> (ChangeSetId, ChangeSetRecordV1) {
    let view = chain.state().view();
    let notice = RuntimeNoticeV1 {
        blocks: 1,
        ms,
        approval_cushion_ms: 0,
    };
    let id = super::super::change_set::admit(
        &change,
        &chain.network_id(),
        chain.height(),
        notice,
        view.world().runtime_selection(),
        scheduled,
        &super::super::change_set::PublishedDefinitions(view.world().runtime_definitions()),
    )
    .unwrap();
    drop(view);
    let approved_ms = chain.committed(1).block_time_ms();
    let mut record = ChangeSetRecordV1 {
        support_window_blocks,
        change_set: change.clone(),
        status: ChangeSetStatusV1::Scheduled,
        proposed_ms: approved_ms,
        approved_height: 1,
        approved_ms,
        notice,
        attestations: Vec::new(),
    };
    if attest {
        for key in fixture_keys() {
            let signed = SupportAttestationV1 {
                network: change.network,
                root: change.root,
                change_set: id,
                predecessor: change.predecessor,
                successor: change.successor,
                tested_checkpoint: 1,
                valid_from: 1,
                valid_until: record.support_window_end().unwrap(),
                release: [0x92; 32],
                validator: key.public_key().clone(),
            }
            .sign(key.private_key())
            .unwrap();
            super::super::change_set::record_attestation(&mut record, signed);
        }
    }
    (id, record)
}

#[test]
fn governed_lifecycle_boundary_and_fingerprint_follow_committed_activation() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let before = chain
        .state()
        .view()
        .lifecycle_consensus_config_fingerprint()
        .unwrap();
    let id = schedule(&chain, true);
    // A proposed or scheduled activation is not a committed rollout boundary.
    let policy = chain.state().view().lifecycle_activation_policy().unwrap();
    assert!(!policy.active);
    assert_eq!(policy.activation, None);
    assert_eq!(
        chain
            .state()
            .view()
            .lifecycle_consensus_config_fingerprint()
            .unwrap(),
        before
    );
    chain.commit_at(1_002, vec![]);
    assert!(
        !chain
            .state()
            .view()
            .lifecycle_activation_policy()
            .unwrap()
            .active
    );
    assert!(
        chain
            .committed(2)
            .block()
            .execution_outputs()
            .iter()
            .all(|row| row.trigger_lifecycle().is_none())
    );
    chain.commit_at(1_003, vec![]);
    let policy = chain.state().view().lifecycle_activation_policy().unwrap();
    assert!(policy.active);
    assert_eq!(
        policy.activation,
        Some((id, std::num::NonZeroU64::new(3).unwrap()))
    );
    assert!(
        chain
            .committed(3)
            .block()
            .execution_outputs()
            .iter()
            .all(|row| row.trigger_lifecycle().is_some())
    );
    let selected = chain
        .state()
        .view()
        .lifecycle_consensus_config_fingerprint()
        .unwrap();
    assert_ne!(before, selected);
    chain.commit_at(1_004, vec![]);
    assert_eq!(
        chain.state().view().lifecycle_activation_policy().unwrap(),
        policy
    );
    assert_eq!(
        chain
            .state()
            .view()
            .lifecycle_consensus_config_fingerprint()
            .unwrap(),
        selected
    );
}

#[test]
fn delayed_lifecycle_lineage_and_fingerprint_survive_certified_replay() {
    use iroha_data_model::sumeragi_finality::consensus_configuration_fingerprint;

    let start = || CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let mut chain = start();
    // The configured timestamp starts the genesis transactions. Notice starts
    // at the committed block, which follows the last transaction in the batch.
    let genesis_ms = chain.committed(1).block_time_ms();
    let [(first_id, first), (second_id, second)] = delayed_pair(&chain);
    assert!(
        first_id > second_id,
        "the scheduled order must override identity order"
    );
    assert_eq!(genesis_ms, first.approved_ms);
    let seed = |chain: &CertifiedTestChain| {
        chain.setup_world_at(genesis_ms + 1, |tx| {
            tx.world.runtime_change_sets.insert(first_id, first.clone());
            tx.world
                .runtime_change_sets
                .insert(second_id, second.clone());
        });
    };
    seed(&chain);
    chain.commit_at(genesis_ms + 2, vec![]);
    chain.commit_at(genesis_ms + 3, vec![]);
    assert_eq!(chain.committed(3).block_time_ms(), genesis_ms + 3);
    assert!(!first.notice_elapsed(chain.committed(3).block_time_ms()));
    {
        let view = chain.state().view();
        assert_eq!(
            view.world()
                .runtime_change_sets()
                .get(&first_id)
                .unwrap()
                .status,
            ChangeSetStatusV1::Scheduled
        );
        assert!(!view.lifecycle_activation_policy().unwrap().active);
    }
    chain.commit_at(genesis_ms + 4, vec![]);
    assert_eq!(chain.committed(4).block_time_ms(), genesis_ms + 4);
    assert!(first.notice_elapsed(chain.committed(4).block_time_ms()));
    let expected = CommittedLifecyclePolicy {
        selection: second.change_set.successor,
        active: true,
        activation: Some((first_id, NonZeroU64::new(4).unwrap())),
        foundation: None,
    };
    let genesis = consensus_configuration_fingerprint(chain.committed(1).block()).unwrap();
    let fingerprint = configuration_fingerprint(genesis, &expected);
    let check = |chain: &CertifiedTestChain| {
        let view = chain.state().view();
        for id in [first_id, second_id] {
            assert_eq!(
                view.world().runtime_change_sets().get(&id).unwrap().status,
                ChangeSetStatusV1::Activated(4)
            );
        }
        assert_eq!(view.lifecycle_activation_policy().unwrap(), expected);
        assert_eq!(
            view.lifecycle_consensus_config_fingerprint().unwrap(),
            fingerprint
        );
    };
    check(&chain);
    chain.commit_at(genesis_ms + 5, vec![]);
    let mut replay = start();
    seed(&replay);
    replay.replay_from(&chain).unwrap();
    check(&replay);

    // Both heights fit their own windows, but the predecessor now follows its successor.
    // The second corruption instead puts the successor exactly at its exclusive end.
    for (id, reason) in [
        (first_id, "unordered committed runtime activation lineage"),
        (
            second_id,
            "inconsistent committed runtime activation provenance",
        ),
    ] {
        chain.setup_world_at(genesis_ms + 6, |tx| {
            for key in [first_id, second_id] {
                let mut record = tx.world.runtime_change_sets.get(&key).unwrap().clone();
                record.status = ChangeSetStatusV1::Activated(if key == id { 5 } else { 4 });
                tx.world.runtime_change_sets.insert(key, record);
            }
        });
        let view = chain.state().view();
        assert_eq!(view.lifecycle_activation_policy().unwrap_err(), reason);
        assert!(view.lifecycle_consensus_config_fingerprint().is_err());
    }
}

/// The lifecycle change waits for committed time at H=3. A restriction on its successor
/// is already due when both install at h=4. Vary qualification only to reverse their IDs.
fn delayed_pair(chain: &CertifiedTestChain) -> [(ChangeSetId, ChangeSetRecordV1); 2] {
    use iroha_data_model::runtime::definition::RestrictionEntryV1;

    let view = chain.state().view();
    let mut first =
        prepare_lifecycle_change_set(view.world(), chain.network_id(), 3, [1; 32]).unwrap();
    let mut selection = first
        .apply(
            view.world().runtime_selection(),
            &super::super::change_set::PublishedDefinitions(view.world().runtime_definitions()),
        )
        .unwrap()
        .selection;
    drop(view);
    let definition = selection.bindings[0].interface;
    selection.restrictions.push(RestrictionEntryV1 {
        definition,
        restriction: RestrictionKindV1::Deprecated.at(4),
    });
    selection.restrictions.sort_by_key(|row| row.definition);
    let mut second = ChangeSetV1 {
        network: chain.network_id(),
        root: RootScopeV1::Universal,
        predecessor: first.successor,
        successor: selection.id().unwrap(),
        effective_height: 4,
        publish: Vec::new(),
        transitions: vec![SelectionTransitionV1::Restrict {
            definition,
            restriction: RestrictionKindV1::Deprecated,
        }],
        qualification: [2; 32],
    };
    for seed in 1..=u8::MAX {
        first.qualification = [seed; 32];
        second.qualification = [!seed; 32];
        if first.id().unwrap() > second.id().unwrap() {
            break;
        }
    }
    let first = approved_record(
        chain,
        first,
        &BTreeMap::new(),
        4,
        NonZeroU64::new(3).unwrap(),
        true,
    );
    let second = approved_record(
        chain,
        second,
        &BTreeMap::from([first.clone()]),
        0,
        NonZeroU64::MIN,
        true,
    );
    [first, second]
}

#[test]
fn missing_unanimous_support_never_selects_lifecycle_boundary() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let id = schedule(&chain, false);
    chain.commit_at(1_002, vec![]);
    chain.commit_at(1_003, vec![]);
    let view = chain.state().view();
    assert_eq!(
        view.world().runtime_change_sets().get(&id).unwrap().status,
        ChangeSetStatusV1::Lapsed(3)
    );
    let policy = view.lifecycle_activation_policy().unwrap();
    assert!(!policy.active);
    assert_eq!(policy.activation, None);
}

#[test]
fn selected_lifecycle_without_original_activated_record_fails_closed() {
    for mutation in 0..3 {
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        let id = schedule(&chain, true);
        chain.commit_at(1_002, vec![]);
        chain.commit_at(1_003, vec![]);
        chain.setup_world_at(1_004, |tx| {
            let mut original = tx.world.runtime_change_sets.get(&id).unwrap().clone();
            match mutation {
                0 => {
                    tx.world.runtime_change_sets.remove(id);
                }
                1 => {
                    original.status = ChangeSetStatusV1::Lapsed(3);
                    tx.world.runtime_change_sets.insert(id, original);
                }
                _ => {
                    original.status = ChangeSetStatusV1::Activated(2);
                    tx.world.runtime_change_sets.insert(id, original);
                }
            }
        });
        assert!(chain.state().view().lifecycle_activation_policy().is_err());
        assert!(
            chain
                .state()
                .view()
                .lifecycle_consensus_config_fingerprint()
                .is_err()
        );
    }
}

#[test]
fn fingerprint_binds_genesis_selection_and_original_boundary() {
    let genesis = iroha_crypto::Hash::new(b"original signed genesis");
    let mut policy = CommittedLifecyclePolicy {
        selection: release_catalog().unwrap().lifecycle_id,
        active: true,
        activation: Some((ChangeSetId([1; 32]), std::num::NonZeroU64::new(3).unwrap())),
        foundation: None,
    };
    let original = configuration_fingerprint(genesis, &policy);
    assert_ne!(
        original,
        configuration_fingerprint(iroha_crypto::Hash::new(b"other genesis"), &policy)
    );
    policy.activation.as_mut().unwrap().0 = ChangeSetId([2; 32]);
    assert_ne!(original, configuration_fingerprint(genesis, &policy));
    policy.activation.as_mut().unwrap().0 = ChangeSetId([1; 32]);
    policy.activation.as_mut().unwrap().1 = std::num::NonZeroU64::new(4).unwrap();
    assert_ne!(original, configuration_fingerprint(genesis, &policy));
    policy.selection = release_catalog().unwrap().baseline_id;
    assert_ne!(original, configuration_fingerprint(genesis, &policy));
}

/// Seed a committed child foundation for provenance-reader tests only. This fixture grants no
/// genesis authentication, administrative approval, finality or release qualification.
fn child_foundation_fixture(
    include_recipe: bool,
) -> (
    World,
    NetworkId,
    iroha_data_model::runtime::child_admin::foundation::ChildRuntimeFoundationV1,
) {
    use iroha_data_model::{
        block::consensus::SumeragiRootScope,
        parameter::Parameter,
        runtime::child_admin::{
            ChildRootIdentityV1, ChildRuntimeAdminPolicyV1, ChildRuntimeAdminStateV1,
            foundation::ChildRuntimeFoundationV1,
        },
    };
    let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::new(b"lineage child genesis"),
    ));
    let parent_network =
        NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new(b"lineage parent genesis"),
        ));
    let dataspace = iroha_model_base::topology::DataSpaceId::new((1_u64 << 43) + 17);
    let scope = SumeragiRootScope::Dataspace {
        parent_network_id: parent_network,
        dataspace_id: dataspace,
    };
    let world = crate::sumeragi::lanes::routing::test_support::world(scope);
    let (selection, definitions) = release_catalog().unwrap().child_foundation().unwrap();
    let recipe = ChildRuntimeFoundationV1 {
        selection: selection.id().unwrap(),
        policy: ChildRuntimeAdminPolicyV1 {
            revision: 1,
            admins: vec![iroha_test_samples::ALICE_KEYPAIR.public_key().clone()],
            threshold: 1,
            notice: Default::default(),
            provenance: None,
        },
    };
    let mut block = world.block();
    for (id, definition) in definitions {
        block.runtime_definitions.insert(id, definition);
    }
    *block.runtime_selection.get_mut() = selection;
    *block.runtime_child_admin_state.get_mut() = Some(ChildRuntimeAdminStateV1 {
        root: ChildRootIdentityV1 {
            network,
            parent_network,
            dataspace,
            instance: scope
                .instance_id(
                    &crate::sumeragi::crypto::BlsCrypto::new(),
                    network,
                    "lineage-child",
                )
                .unwrap()
                .0,
        },
        policy: recipe.policy.clone(),
        next_nonce: 0,
    });
    if include_recipe {
        block
            .set_parameter_for_testing(Parameter::Custom(recipe.to_custom_parameter().unwrap()))
            .unwrap();
    }
    block.commit();
    (world, network, recipe)
}

#[test]
fn child_foundation_anchors_lineage_without_fabricating_trigger_activation_and_survives_rotation() {
    let (world, network, recipe) = child_foundation_fixture(true);
    let policy = committed_policy(&world.view(), network, 1).unwrap();
    assert_eq!(policy.selection, recipe.selection);
    assert!(!policy.active);
    assert_eq!(policy.activation, None);
    validate_child_foundation(&world.view(), network).unwrap();
    let mut block = world.block();
    let authority = block.runtime_child_admin_state.get_mut().as_mut().unwrap();
    authority.policy.revision = 2;
    authority.policy.admins = vec![iroha_test_samples::BOB_KEYPAIR.public_key().clone()];
    authority.next_nonce = 1;
    block.commit();
    assert_eq!(committed_policy(&world.view(), network, 2).unwrap(), policy);
}

#[test]
fn child_lineage_requires_its_original_recipe_root_identity_and_founded_definitions() {
    use iroha_data_model::{
        parameter::{CustomParameter, Parameter},
        runtime::child_admin::foundation::ChildRuntimeFoundationV1,
    };
    let (world, network, _) = child_foundation_fixture(false);
    assert!(committed_policy(&world.view(), network, 1).is_err());
    for mutation in 0..9 {
        let (world, network, recipe) = child_foundation_fixture(true);
        let mut block = world.block();
        match mutation {
            0 => *block.runtime_child_admin_state.get_mut() = None,
            1 => {
                block
                    .runtime_child_admin_state
                    .get_mut()
                    .as_mut()
                    .unwrap()
                    .root
                    .network =
                    NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
                        iroha_crypto::Hash::new(b"foreign child"),
                    ))
            }
            2 => {
                block
                    .runtime_child_admin_state
                    .get_mut()
                    .as_mut()
                    .unwrap()
                    .root
                    .parent_network = network
            }
            3 => {
                block
                    .runtime_child_admin_state
                    .get_mut()
                    .as_mut()
                    .unwrap()
                    .root
                    .dataspace = iroha_model_base::topology::DataSpaceId::new(17)
            }
            4 => {
                block
                    .runtime_child_admin_state
                    .get_mut()
                    .as_mut()
                    .unwrap()
                    .policy
                    .admins = vec![iroha_test_samples::BOB_KEYPAIR.public_key().clone()]
            }
            5 => {
                block
                    .set_parameter_for_testing(Parameter::Custom(CustomParameter::new(
                        ChildRuntimeFoundationV1::parameter_id().clone(),
                        iroha_primitives::json::Json::new("malformed recipe"),
                    )))
                    .unwrap();
            }
            6 => {
                let mut different = recipe;
                different.selection.0[0] ^= 1;
                block
                    .set_parameter_for_testing(Parameter::Custom(
                        different.to_custom_parameter().unwrap(),
                    ))
                    .unwrap();
            }
            7 => *block.runtime_selection.get_mut() = release_catalog().unwrap().baseline.clone(),
            _ => {
                block
                    .runtime_definitions
                    .remove(release_catalog().unwrap().baseline.kernel);
            }
        }
        block.commit();
        assert!(
            committed_policy(&world.view(), network, 2).is_err(),
            "mutation {mutation}"
        );
    }
}

/// Produce a complete applied change and its retained activated record for reader conformance.
/// Administrative and validator authorization are exercised by the separate child-admin tests.
fn child_restriction_record(world: &World, network: NetworkId) -> ChangeSetId {
    use iroha_data_model::runtime::definition::{RestrictionEntryV1, RestrictionV1};
    let mut block = world.block();
    let predecessor = block.runtime_selection.get().clone();
    let authority = block.runtime_child_admin_state.get().as_ref().unwrap();
    let root = RootScopeV1::DataSpace(authority.root.dataspace);
    let definition = predecessor
        .bindings
        .iter()
        .find(|binding| binding.wire_id == "iroha.log")
        .unwrap()
        .interface;
    let mut successor = predecessor.clone();
    successor.restrictions.push(RestrictionEntryV1 {
        definition,
        restriction: RestrictionV1::AdmissionClosed(3),
    });
    successor.restrictions.sort();
    let change = ChangeSetV1 {
        network,
        root,
        predecessor: predecessor.id().unwrap(),
        successor: successor.id().unwrap(),
        effective_height: 3,
        publish: Vec::new(),
        qualification: [0x71; 32],
        transitions: vec![SelectionTransitionV1::Restrict {
            definition,
            restriction: RestrictionKindV1::AdmissionClosed,
        }],
    };
    let applied = change
        .apply(
            &predecessor,
            &super::super::change_set::PublishedDefinitions(&block.runtime_definitions),
        )
        .unwrap();
    let id = change.id().unwrap();
    block.runtime_change_sets.insert(
        id,
        ChangeSetRecordV1 {
            support_window_blocks: std::num::NonZeroU64::MIN,
            change_set: change,
            status: ChangeSetStatusV1::Activated(3),
            proposed_ms: 1,
            approved_height: 1,
            approved_ms: 1,
            notice: RuntimeNoticeV1 {
                blocks: 1,
                ms: 0,
                approval_cushion_ms: 0,
            },
            attestations: Vec::new(),
        },
    );
    *block.runtime_selection.get_mut() = applied.selection;
    block.commit();
    id
}

#[test]
fn child_activated_lineage_accepts_only_its_exact_data_space_and_network() {
    for mutation in 0..5 {
        let (world, network, _) = child_foundation_fixture(true);
        let id = child_restriction_record(&world, network);
        let mut block = world.block();
        let mut record = block.runtime_change_sets.get(&id).unwrap().clone();
        match mutation {
            0 => {}
            1 => record.change_set.root = RootScopeV1::Universal,
            2 => {
                record.change_set.root =
                    RootScopeV1::DataSpace(iroha_model_base::topology::DataSpaceId::new(17))
            }
            3 => {
                record.change_set.network =
                    NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
                        iroha_crypto::Hash::new(b"foreign lineage"),
                    ))
            }
            _ => record.status = ChangeSetStatusV1::Scheduled,
        }
        block.runtime_change_sets.insert(id, record);
        block.commit();
        let result = committed_policy(&world.view(), network, 3);
        if mutation == 0 {
            let policy = result.unwrap();
            assert!(!policy.active);
            assert_eq!(policy.activation, None);
        } else {
            assert!(result.is_err(), "mutation {mutation}");
        }
    }
}

#[test]
fn private_foundation_reader_preserves_original_recipe_decode_refusal() {
    let (world, network, _) = child_foundation_fixture(true);
    let catalog = release_catalog().unwrap();
    let view = world.view();
    founded_lineage(&view, network, catalog).unwrap();
    let zero = norito::core::DecodeBudgetContext::new(norito::DecodeLimits::new(
        usize::MAX,
        usize::MAX,
        usize::MAX,
        0,
        usize::MAX,
    ));
    let result = zero.with(|| founded_lineage(&view, network, catalog));
    let Err(crate::execution_attempt::ExecutionAttemptError::Deferred(original)) = result else {
        panic!(
            "the new private reader must preserve local decoder refusal before the public text boundary"
        );
    };
    assert!(original.decode_refusal().is_some());
    founded_lineage(&view, network, catalog).unwrap();
}

#[test]
fn global_custom_foundation_marker_remains_inert_but_child_authority_cannot_use_global_scope() {
    use iroha_data_model::{
        block::consensus::SumeragiRootScope,
        parameter::{CustomParameter, Parameter},
        runtime::child_admin::foundation::ChildRuntimeFoundationV1,
    };
    let (child, network, _) = child_foundation_fixture(true);
    let world = crate::sumeragi::lanes::routing::test_support::world(SumeragiRootScope::Global);
    let mut block = world.block();
    block
        .set_parameter_for_testing(Parameter::Custom(CustomParameter::new(
            ChildRuntimeFoundationV1::parameter_id().clone(),
            iroha_primitives::json::Json::new("inert ordinary global custom parameter"),
        )))
        .unwrap();
    block.commit();
    let policy = committed_policy(&world.view(), network, 1).unwrap();
    assert_eq!(policy.selection, release_catalog().unwrap().baseline_id);
    assert!(!policy.active);
    assert!(validate_child_foundation(&world.view(), network).is_err());
    let mut block = child.block();
    block
        .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
            SumeragiRootScope::Global,
        ))
        .unwrap();
    block.commit();
    assert!(committed_policy(&child.view(), network, 1).is_err());
}

/// Apply a retained activation for a module or the next keyed State adoption step.
fn activate(
    world: &World,
    catalog: &ReleaseCatalog,
    network: NetworkId,
    module: Option<&str>,
    height: u64,
) {
    let selection = world.view().runtime_selection().clone();
    let mut block = world.block();
    let published = super::super::change_set::PublishedDefinitions(&block.runtime_definitions);
    let change = match module {
        Some("iroha.ironwood.v1") => {
            crate::runtime::ironwood::activation_change_set(network, height, [0x62; 32]).unwrap()
        }
        Some("trigger_lifecycle") => from_selection(
            catalog.clone(),
            &selection,
            &published,
            network,
            height,
            [0x63; 32],
        )
        .unwrap(),
        Some(module) => catalog
            .activation(module, &selection, &published, network, height, [0x61; 32])
            .unwrap(),
        None => crate::runtime::keyed_state::next_change_set(
            network,
            &selection,
            &published,
            height,
            [height as u8; 32],
        )
        .unwrap(),
    };
    let applied = change.apply(&selection, &published).unwrap();
    for (id, descriptor) in applied.published {
        block.runtime_definitions.insert(id, descriptor);
    }
    let id = change.id().unwrap();
    block.runtime_change_sets.insert(
        id,
        ChangeSetRecordV1 {
            change_set: change,
            status: ChangeSetStatusV1::Activated(height),
            proposed_ms: 1,
            approved_height: 1,
            approved_ms: 1,
            notice: RuntimeNoticeV1 {
                blocks: 1,
                ms: 0,
                approval_cushion_ms: 0,
            },
            support_window_blocks: NonZeroU64::MIN,
            attestations: Vec::new(),
        },
    );
    *block.runtime_selection.get_mut() = applied.selection;
    block.commit();
}

/// A recipe can contain another one, so its original definitions alone do not name it. A root
/// that signed the larger recipe does not own the smaller name, and a root that signed the
/// smaller one keeps it after it adopts the rest.
#[test]
fn a_founded_root_owns_only_the_recipe_that_its_genesis_signed() {
    use crate::runtime::catalog::additions::{CITIZEN_REFERENDA, SCCP_RISK};
    use iroha_data_model::{
        block::consensus::SumeragiRootScope,
        parameter::{CustomParameter, Parameter},
    };
    const SCCP: &str = "runtime_sccp_foundation_v1";
    const REFERENDA: &str = "runtime_citizen_referenda_foundation_v1";
    const BOTH: &str = "runtime_sccp_citizen_referenda_foundation_v1";
    const TESTNETS: &str = "runtime_sccp_testnets_foundation_v1";
    const PAYMENTS: &str = "runtime_sccp_testnets_private_payments_foundation_v1";
    const POLLS: &str = "runtime_sccp_testnets_private_payments_polls_foundation_v1";
    const TOKENS: &str = "runtime_sccp_testnets_private_payments_polls_tokens_foundation_v1";
    const STRICT: &str = "runtime_sccp_testnets_private_payments_mldsa_polls_tokens_foundation_v1";
    let catalog = release_catalog().unwrap();
    let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::new(b"founded root with a later addition"),
    ));
    let named = |name: &str| catalog.global_foundation(&name.parse().unwrap()).unwrap();
    let owned = |world: &World| -> Vec<String> {
        catalog
            .global_foundations()
            .iter()
            .map(|found| found.parameter.id())
            .filter(|id| owns_global_foundation(&world.view(), id))
            .map(ToString::to_string)
            .collect()
    };
    let both = named(BOTH);
    assert!(
        both.implementations
            .is_superset(&named(SCCP).implementations)
    );
    assert!(
        both.implementations
            .is_superset(&named(REFERENDA).implementations)
    );
    // The strict polls replace one owner. Neither recipe contains the other.
    let only = |a: &str, b: &str| {
        let (a, b) = (named(a), named(b));
        a.implementations.difference(&b.implementations).count()
    };
    assert_eq!((only(STRICT, TOKENS), only(TOKENS, STRICT)), (1, 1));
    // Every owner of the recipe with private payments is composed against the Ironwood bundle.
    assert!(
        named(PAYMENTS)
            .implementations
            .is_disjoint(&named(TESTNETS).implementations)
    );

    let accounting = [SCCP_RISK.module, "iroha.sccp.light_client.ton-testnet.v2"];
    let paths = catalog
        .global_foundations()
        .iter()
        .map(|found| (found, Vec::new(), found))
        .chain([
            (
                named(PAYMENTS),
                vec![crate::runtime::catalog::additions::APPLICATION_POLLS.module],
                named(POLLS),
            ),
            (
                named(POLLS),
                vec![crate::runtime::catalog::additions::SCCP_TOKEN_REGISTRATION.module],
                named(TOKENS),
            ),
            (named(SCCP), vec![CITIZEN_REFERENDA.module], both),
            (named(REFERENDA), accounting.to_vec(), both),
        ]);
    for (found, adopted, complete) in paths {
        let name = found.parameter.id().to_string();
        let world = crate::sumeragi::lanes::routing::test_support::world(SumeragiRootScope::Global);
        let mut block = world.block();
        for (id, descriptor) in &found.definitions {
            block.runtime_definitions.insert(*id, descriptor.clone());
        }
        *block.runtime_selection.get_mut() = found.selection.clone();
        block
            .set_parameter_for_testing(Parameter::Custom(found.parameter.clone()))
            .unwrap();
        block.commit();
        assert_eq!(owned(&world), [name.clone()]);

        let mut height = 2;
        for module in adopted {
            height += 1;
            activate(&world, catalog, network, Some(module), height);
            assert_eq!(owned(&world), [name.clone()], "after {module}");
        }
        assert_eq!(world.view().runtime_selection(), &complete.selection);

        // Every other recipe name is an ordinary parameter on this root, whatever it holds.
        let mut block = world.block();
        for other in catalog.global_foundations() {
            if other.identity != found.identity {
                block
                    .set_parameter_for_testing(Parameter::Custom(CustomParameter::new(
                        other.parameter.id().clone(),
                        iroha_primitives::json::Json::new("ordinary value"),
                    )))
                    .unwrap();
            }
        }
        block.commit();
        assert_eq!(owned(&world), [name]);
        let policy = committed_policy(&world.view(), network, height).unwrap();
        assert_eq!(
            policy.selection,
            world.view().runtime_selection().id().unwrap()
        );

        // Its own name is not: the lineage starts from the signed commitment.
        let mut block = world.block();
        block
            .set_parameter_for_testing(Parameter::Custom(CustomParameter::new(
                found.parameter.id().clone(),
                iroha_primitives::json::Json::new("ordinary value"),
            )))
            .unwrap();
        block.commit();
        assert!(committed_policy(&world.view(), network, height).is_err());
    }
}

#[test]
fn foundation_custom_value_never_substitutes_for_governed_provenance() {
    use iroha_data_model::{
        block::consensus::SumeragiRootScope,
        parameter::{CustomParameter, Parameter},
    };
    let catalog = release_catalog().unwrap();
    assert_eq!(catalog.global_foundations().len(), 15);
    let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::new(b"ordinary global custom parameter"),
    ));
    let markers = catalog.global_foundations().iter().flat_map(|recipe| {
        let ordinary = CustomParameter::new(
            recipe.parameter.id().clone(),
            iroha_primitives::json::Json::new("ordinary value"),
        );
        [recipe.parameter.clone(), ordinary].map(|marker| (recipe, marker))
    });
    for (recipe, marker) in markers {
        let world = crate::sumeragi::lanes::routing::test_support::world(SumeragiRootScope::Global);
        let mut block = world.block();
        block
            .set_parameter_for_testing(Parameter::Custom(marker))
            .unwrap();
        block.commit();
        assert!(!owns_global_foundation(
            &world.view(),
            recipe.parameter.id()
        ));
        assert_eq!(
            committed_policy(&world.view(), network, 1)
                .unwrap()
                .selection,
            catalog.baseline_id
        );

        // Exercise the same selected closure through a retained activation edge. A copied
        // parameter, even an exact one, must never let a foreign activation pass as genesis.
        let mut height = 2;
        if crate::runtime::keyed_state::selected(&recipe.selection) && !recipe.local_time_ironwood()
        {
            for _ in 0..2 {
                height += 1;
                activate(&world, catalog, network, None, height);
            }
        }
        for module in recipe.modules {
            height += 1;
            activate(&world, catalog, network, Some(module), height);
            for other in catalog.global_foundations() {
                assert!(!owns_global_foundation(&world.view(), other.parameter.id()));
            }
        }
        if recipe.local_time_ironwood() {
            // A live cutover replaces the original storage grammar before adopting keyed State.
            for _ in 0..2 {
                height += 1;
                activate(&world, catalog, network, None, height);
            }
            let policy = committed_policy(&world.view(), network, height).unwrap();
            assert_eq!(policy.foundation, None);
            assert_eq!(policy.activation_height(), Some(4));
            assert!(policy.activation.is_some());
        }
        assert_eq!(world.view().runtime_selection(), &recipe.selection);
        assert_eq!(
            committed_policy(&world.view(), network, height)
                .unwrap()
                .selection,
            recipe.identity
        );
        assert!(committed_policy(&world.view(), network, 2).is_err());
    }
}

#[test]
fn signed_local_time_ironwood_starts_at_the_first_ordinary_block() {
    use iroha_data_model::parameter::Parameter;
    use iroha_model_base::chain::ChainId;
    let (marker, selection) = crate::runtime::catalog::local_time_ironwood_genesis_v1().unwrap();
    let mut config = TestChainConfig::new(World::new(), 1_000);
    config.chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");
    config.genesis_parameters.push(Parameter::Custom(marker));
    let mut chain = CertifiedTestChain::start(config).unwrap();
    let check = |chain: &CertifiedTestChain, active| {
        let view = chain.state().view();
        assert_eq!(view.world().runtime_selection(), selection);
        assert!(crate::runtime::ironwood::enabled(selection));
        assert!(crate::runtime::keyed_state::selected(selection));
        let policy = view.lifecycle_activation_policy().unwrap();
        assert_eq!(policy.activation, None);
        assert_eq!(policy.foundation, Some(selection.id().unwrap()));
        assert_eq!(policy.activation_height(), Some(2));
        assert_eq!(policy.active, active);
        view.lifecycle_consensus_config_fingerprint().unwrap()
    };
    let fingerprint = check(&chain, false);
    let genesis = chain.committed(1);
    assert!(!genesis.block().execution_outputs().is_empty());
    assert!(
        genesis
            .block()
            .execution_outputs()
            .iter()
            .all(|row| row.trigger_lifecycle().is_none())
    );
    let root = chain.state().verify_replayed_state_commitment().unwrap();
    chain.commit_at(2_000, vec![]);
    let first = chain.committed(2);
    assert_eq!(first.commitment().execution.parent_world_state_root, root);
    assert!(!first.block().execution_outputs().is_empty());
    assert!(
        first
            .block()
            .execution_outputs()
            .iter()
            .all(|row| row.trigger_lifecycle().is_some())
    );
    assert_eq!(fingerprint, check(&chain, true));
}

#[test]
fn uncommissioned_taira_receipt_is_inert_when_scoped_and_refused_when_native() {
    let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::from_marked_bytes(
            iroha_data_model::sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
        )
        .unwrap(),
    ));
    let path = taira_migration::CERTIFICATE_PATH;
    let mut world = World::new();
    let initial = committed_policy(&world.view(), network, 22_484).unwrap();
    let scoped: iroha_model_base::state_path::StatePath =
        format!("sc/contract/{path}").parse().unwrap();
    *world.smart_contract_state_mut_for_testing() = [(scoped, vec![0])].into_iter().collect();
    assert_eq!(
        committed_policy(&world.view(), network, 22_484).unwrap(),
        initial
    );
    let native: iroha_model_base::state_path::StatePath = path.parse().unwrap();
    *world.smart_contract_state_mut_for_testing() = [(native, vec![0])].into_iter().collect();
    let before = norito::json::to_json(world.smart_contract_state_mut_for_testing()).unwrap();
    for height in [22_483, 22_484, 22_485] {
        assert!(committed_policy(&world.view(), network, height).is_err());
    }
    assert_eq!(
        before,
        norito::json::to_json(world.smart_contract_state_mut_for_testing()).unwrap()
    );
}
