//! Original signed-recipe controls and pristine unpublished foundation installation.

use super::*;
use crate::{block::authenticate_genesis_block_intents, state::World};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    isi::{InstructionBox, RegisterPeerWithPop},
    runtime::child_admin::ChildRuntimeAdminPolicyV1,
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use iroha_model_base::topology::DataSpaceId;
use iroha_test_samples::{SAMPLE_GENESIS_ACCOUNT_ID, SAMPLE_GENESIS_ACCOUNT_KEYPAIR};

fn scope() -> SumeragiRootScope {
    SumeragiRootScope::Dataspace {
        parent_network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"foundation-parent",
        ))),
        dataspace_id: DataSpaceId::new((1_u64 << 42) + 19),
    }
}

fn recipe() -> ChildRuntimeFoundationV1 {
    ChildRuntimeFoundationV1 {
        selection: crate::runtime::release_catalog()
            .unwrap()
            .child_foundation()
            .unwrap()
            .0
            .id()
            .unwrap(),
        policy: ChildRuntimeAdminPolicyV1 {
            revision: 1,
            admins: vec![iroha_test_samples::ALICE_KEYPAIR.public_key().clone()],
            threshold: 1,
            notice: Default::default(),
            provenance: None,
        },
    }
}

fn source(scope: SumeragiRootScope, recipes: &[ChildRuntimeFoundationV1]) -> SignedBlock {
    let parameters = recipes
        .iter()
        .map(|recipe| recipe.to_custom_parameter().unwrap())
        .collect::<Vec<_>>();
    signed_source(scope, &parameters)
}

fn signed_source(scope: SumeragiRootScope, parameters: &[CustomParameter]) -> SignedBlock {
    // Real signed registrations supply the same four-validator authority required by the
    // original-genesis route. Structural metadata alone cannot grant execution scope.
    let registrations = crate::sumeragi::test_chain::fixture_validators()
        .into_iter()
        .map(|(peer, pop)| -> InstructionBox { RegisterPeerWithPop::new(peer, pop).into() });
    let transactions = registrations
        .chain(std::iter::once(
            SetParameter::new(crate::sumeragi::lanes::routing::test_support::metadata(
                scope,
            ))
            .into(),
        ))
        .chain(
            parameters
                .iter()
                .map(|parameter| SetParameter::new(Parameter::Custom(parameter.clone())).into()),
        )
        .map(|instruction| {
            TransactionBuilder::new_genesis(
                SAMPLE_GENESIS_ACCOUNT_ID.clone(),
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([instruction])
            .sign(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key())
        })
        .collect();
    SignedBlock::genesis(
        transactions,
        SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key(),
        None,
        None,
    )
    .canonical_resultless_proposal()
    .unwrap()
}

fn state(block: &SignedBlock) -> State {
    let world = World::new();
    State::try_new_with_chain_and_network_id_with_default_telemetry(
        world.sccp_committee_generations.allocation_budget().clone(),
        world,
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
        "child-foundation".into(),
        NetworkId::from_genesis_hash(block.hash()),
    )
    .unwrap()
}

#[test]
fn only_the_unique_original_signed_child_recipe_selects_foundation() {
    let value = recipe();
    let block = source(scope(), std::slice::from_ref(&value));
    let original = authenticate_genesis_block_intents(&block, &SAMPLE_GENESIS_ACCOUNT_ID).unwrap();
    let selected = original
        .initial_runtime_foundation(&block)
        .unwrap()
        .unwrap();
    assert_eq!(selected.recipe, Recipe::Child(value.clone()));
    assert_eq!(selected.scope, scope());
    assert!(
        original
            .initial_runtime_foundation(&source(scope(), &[]))
            .is_err()
    );
    assert!(authenticate_genesis_block_intents(&block, &iroha_test_samples::ALICE_ID).is_err());
    for (scope, recipes, accepted) in [
        (scope(), vec![], true),
        (scope(), vec![value.clone(), value.clone()], false),
        (SumeragiRootScope::Global, vec![value], false),
    ] {
        let block = source(scope, &recipes);
        let original =
            authenticate_genesis_block_intents(&block, &SAMPLE_GENESIS_ACCOUNT_ID).unwrap();
        assert_eq!(
            original.initial_runtime_foundation(&block).is_ok(),
            accepted
        );
    }
}

#[test]
fn installation_binds_full_child_identity_and_rolls_back_with_failed_genesis() {
    let value = recipe();
    let block = source(scope(), std::slice::from_ref(&value));
    let authenticated = iroha_data_model::sumeragi_finality::authenticated_genesis(&block)
        .expect("the original source authenticates its real four-validator committee");
    assert_eq!(
        authenticated.network_id(),
        NetworkId::from_genesis_hash(block.hash())
    );
    let original = authenticate_genesis_block_intents(&block, &SAMPLE_GENESIS_ACCOUNT_ID).unwrap();
    let selected = original
        .initial_runtime_foundation(&block)
        .unwrap()
        .unwrap();
    let state = state(&block);
    let before = crate::snapshot::canonical_state_snapshot_bytes(&state);
    let generation = state.state_view_generation();
    let result = state.block_with_recorded_pristine_carrier_stage(
        &block,
        |overlay| {
            let prepared = selected.prepare_installation(&block, overlay, &state, generation)?;
            assert_eq!(prepared.authority.as_ref().unwrap().root.scope(), scope());
            assert_eq!(
                prepared.authority.as_ref().unwrap().root.network,
                NetworkId::from_genesis_hash(block.hash())
            );
            assert_eq!(prepared.authority.as_ref().unwrap().next_nonce, 0);
            prepared.install(overlay);
            overlay
                .world
                .set_parameter_for_testing(Parameter::Custom(value.to_custom_parameter().unwrap()))
                .unwrap();
            {
                let parameter = value.to_custom_parameter().unwrap();
                let signed = block
                    .external_transactions()
                    .nth(selected.coordinate.0)
                    .unwrap();
                let Executable::Instructions(instructions) = signed.instructions() else {
                    panic!("native original recipe");
                };
                let mut transaction = overlay
                    .transaction_for_original_genesis_testing(
                        &block,
                        selected.coordinate.0,
                        &SAMPLE_GENESIS_ACCOUNT_ID,
                        &instructions[selected.coordinate.1],
                    )
                    .unwrap();
                selected
                    .require_parameter(&transaction, &parameter)
                    .unwrap();
                let original_position = transaction.current_entrypoint_index;
                transaction.current_entrypoint_index = Some(99);
                assert!(
                    selected
                        .require_parameter(&transaction, &parameter)
                        .is_err()
                );
                transaction.current_entrypoint_index = original_position;
                let scope = transaction.genesis_execution_scope.take();
                assert!(
                    selected
                        .require_parameter(&transaction, &parameter)
                        .is_err()
                );
                transaction.genesis_execution_scope = scope;
                let authority = transaction.world.runtime_child_admin_state.get_mut().take();
                assert!(
                    selected
                        .require_parameter(&transaction, &parameter)
                        .is_err()
                );
                *transaction.world.runtime_child_admin_state.get_mut() = authority;
                let replacement = CustomParameter::new(
                    parameter.id().clone(),
                    iroha_primitives::json::Json::new("executor replacement"),
                );
                assert!(
                    selected
                        .require_parameter(&transaction, &replacement)
                        .is_err()
                );
                let mut model = iroha_data_model::executor::ExecutorDataModel::default();
                model.parameters.insert(replacement);
                transaction.world.apply_executor_data_model(model).unwrap();
                assert_eq!(
                    transaction
                        .world
                        .parameters
                        .get()
                        .custom()
                        .get(parameter.id()),
                    Some(&parameter)
                );
                assert!(
                    transaction
                        .world
                        .executor_data_model
                        .get()
                        .parameters()
                        .get(parameter.id())
                        .is_none()
                );
                transaction
                    .world
                    .apply_executor_data_model(Default::default())
                    .unwrap();
                assert_eq!(
                    transaction
                        .world
                        .parameters
                        .get()
                        .custom()
                        .get(parameter.id()),
                    Some(&parameter)
                );
                selected
                    .require_parameter(&transaction, &parameter)
                    .unwrap();
            }
            selected.require_unchanged(overlay)?;
            assert!(
                selected
                    .prepare_installation(&block, overlay, &state, generation)
                    .is_err()
            );
            overlay
                .world
                .runtime_child_admin_state
                .get_mut()
                .as_mut()
                .unwrap()
                .next_nonce = 1;
            assert!(selected.require_unchanged(overlay).is_err());
            Err::<(), BlockValidationError>(invalid("deliberate later genesis refusal"))
        },
        invalid,
    );
    assert!(result.is_err());
    assert_eq!(
        crate::snapshot::canonical_state_snapshot_bytes(&state),
        before
    );
    assert_eq!(state.state_view_generation(), generation);
}

#[test]
fn a_signed_unknown_foundation_is_rejected_before_any_overlay_write() {
    let mut value = recipe();
    value.selection.0[0] ^= 1;
    let block = source(scope(), &[value]);
    let original = authenticate_genesis_block_intents(&block, &SAMPLE_GENESIS_ACCOUNT_ID).unwrap();
    let selected = original
        .initial_runtime_foundation(&block)
        .unwrap()
        .unwrap();
    let state = state(&block);
    let generation = state.state_view_generation();
    let result = state.block_with_recorded_pristine_carrier_stage(
        &block,
        |overlay| {
            assert!(
                selected
                    .prepare_installation(&block, overlay, &state, generation)
                    .is_err()
            );
            assert!(overlay.world.runtime_child_admin_state.get().is_none());
            assert_eq!(
                *overlay.world.runtime_selection.get(),
                crate::runtime::release_catalog().unwrap().baseline
            );
            Err::<(), BlockValidationError>(invalid("checked refusal"))
        },
        invalid,
    );
    assert!(result.is_err());
}

#[test]
fn recipe_decoder_refusal_retains_the_original_source_for_retry() {
    let block = source(scope(), &[recipe()]);
    let original = authenticate_genesis_block_intents(&block, &SAMPLE_GENESIS_ACCOUNT_ID).unwrap();
    let zero = norito::core::DecodeBudgetContext::new(norito::DecodeLimits::new(
        usize::MAX,
        usize::MAX,
        usize::MAX,
        0,
        usize::MAX,
    ));
    let error = zero
        .with(|| original.initial_runtime_foundation(&block))
        .unwrap_err();
    let BlockValidationError::ExecutionDeferred(refusal) = error else {
        panic!("decoder capacity refusal must remain local");
    };
    assert!(refusal.decode_refusal().is_some());
    assert!(
        original
            .initial_runtime_foundation(&block)
            .unwrap()
            .is_some()
    );
}

#[test]
fn signed_scope_preserves_original_field_limit_refusal_and_retries() {
    let block = source(scope(), &[recipe()]);
    assert_eq!(signed_scope(&block).unwrap(), scope());
    // This scalar metadata need not allocate scratch. Its actual signed JSON string fields
    // still cross the enclosing field-length owner, so constrain that real operation.
    let limit = norito::core::DecodeBudgetContext::new(norito::DecodeLimits::new(
        usize::MAX,
        0,
        usize::MAX,
        usize::MAX,
        usize::MAX,
    ));
    let error = limit.with(|| signed_scope(&block)).unwrap_err();
    let BlockValidationError::ExecutionDeferred(refusal) = error else {
        panic!("original signed-metadata field refusal must not reject genesis");
    };
    let original = refusal.decode_refusal().unwrap().clone();
    assert_eq!(
        original.kind(),
        norito::core::DecodeLocalRefusalKind::EnclosingLimit
    );
    drop(limit);
    assert_eq!(refusal.decode_refusal(), Some(&original));
    assert_eq!(signed_scope(&block).unwrap(), scope());
}

#[test]
fn selection_identity_streams_original_frame_without_output_or_scratch_allocation() {
    use norito::core::{DecodeBudgetContext, WireLayout, WireLayoutGuard};
    let selection = crate::runtime::release_catalog()
        .unwrap()
        .child_foundation()
        .unwrap()
        .0;
    let expected = selection.id().unwrap();
    let zero = DecodeBudgetContext::new(norito::DecodeLimits::new(
        usize::MAX,
        usize::MAX,
        usize::MAX,
        0,
        usize::MAX,
    ));
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        let mut actual = None;
        let allocations = zero.with(|| {
            crate::test_allocations::allocations_during(|| {
                actual = Some(selection_identity(&selection));
            })
        });
        assert_eq!(
            allocations, 0,
            "identity retained a canonical output buffer or scratch"
        );
        assert_eq!(actual.unwrap().unwrap(), expected);
        assert_eq!(zero.consumed_allocated_bytes(), 0);
    }
}

/// Unit B9: every encode-work allowance too small for the selection identity is this node's
/// refusal, with the encoder's own deferral, and never an invalid selection. The allowance that
/// suffices gives the identity the selection reports itself, and so does the unscoped retry.
#[test]
fn selection_identity_defers_at_every_insufficient_encode_allowance() {
    let selection = crate::runtime::release_catalog()
        .unwrap()
        .child_foundation()
        .unwrap()
        .0;
    let expected = selection.id().unwrap();
    let mut refused = 0;
    for operations in 0.. {
        let allowance = norito::core::EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: usize::MAX,
            max_operations: operations,
            max_depth: usize::MAX,
        };
        let mut outcome = None;
        let _ = norito::core::with_bounded_encode_work(allowance, || {
            outcome = Some(selection_identity(&selection));
            Ok(())
        });
        match outcome.expect("the identity ran inside the scope") {
            Ok(identity) => {
                assert_eq!(identity, expected);
                break;
            }
            Err(BlockValidationError::ExecutionDeferred(reason)) => {
                assert_eq!(
                    reason.reason(),
                    ivm::ExecutionDeferral::ActiveMemoryCapacity,
                    "an allowance of {operations} operations is this node's refusal"
                );
                refused += 1;
            }
            Err(other) => {
                panic!("an allowance of {operations} operations is no verdict: {other:?}")
            }
        }
        assert!(
            operations < 1 << 20,
            "a finite allowance hashes the selection"
        );
    }
    assert!(refused > 0, "the empty allowance cannot hash the selection");
    assert_eq!(selection_identity(&selection).unwrap(), expected);
}

#[test]
fn selection_codec_error_adapter_retains_an_actual_serializer_scratch_refusal() {
    // A heap's canonical encoding is deterministic but sorts through serializer scratch.
    let payload = std::collections::BinaryHeap::from([(3_u64, 7_u64), (1, 9)]);
    let limit = norito::core::DecodeBudgetContext::new(norito::DecodeLimits::new(
        usize::MAX,
        usize::MAX,
        usize::MAX,
        0,
        usize::MAX,
    ));
    let original = limit
        .with(|| {
            norito::core::classify_decode_attempt(|| {
                norito::core::write_canonical_to_writer(&payload, &mut std::io::sink())
            })
        })
        .unwrap_err();
    let expected = original.local_refusal().unwrap();
    let BlockValidationError::ExecutionDeferred(refusal) = decoding(original) else {
        panic!("the actual serializer refusal must retain local retry custody");
    };
    drop(limit);
    assert_eq!(refusal.decode_refusal(), Some(&expected));
    norito::core::write_canonical_to_writer(&payload, &mut std::io::sink()).unwrap();
}

#[test]
fn child_model_boundary_preserves_resource_owner_and_still_rejects_invalid_shape() {
    let parameter = recipe().to_custom_parameter().unwrap();
    let zero = norito::core::DecodeBudgetContext::new(norito::DecodeLimits::new(
        usize::MAX,
        usize::MAX,
        usize::MAX,
        0,
        usize::MAX,
    ));
    let original = zero
        .with(|| ChildRuntimeFoundationV1::from_custom_parameter(&parameter))
        .unwrap_err();
    let BlockValidationError::ExecutionDeferred(refusal) = child_admin_error(original) else {
        panic!("original child model refusal remains deferred after its scope unwinds");
    };
    assert!(refusal.decode_refusal().is_some());
    assert!(!matches!(
        child_admin_error(ChildAdminErrorV1::Shape("invalid initial policy")),
        BlockValidationError::ExecutionDeferred(_)
    ));
    ChildRuntimeFoundationV1::from_custom_parameter(&parameter).unwrap();
}

#[test]
fn signed_local_time_ironwood_rejects_a_nonlocal_chain_before_publication() {
    let (marker, _) = crate::runtime::catalog::local_time_ironwood_genesis_v1().unwrap();
    let block = signed_source(SumeragiRootScope::Global, &[marker]);
    let original = authenticate_genesis_block_intents(&block, &SAMPLE_GENESIS_ACCOUNT_ID).unwrap();
    let selected = original
        .initial_runtime_foundation(&block)
        .unwrap()
        .unwrap();
    let state = state(&block);
    let generation = state.state_view_generation();
    let mut checked = false;
    let result = state.block_with_recorded_pristine_carrier_stage(
        &block,
        |overlay| {
            let Err(error) = selected.prepare_installation(&block, overlay, &state, generation) else {
                panic!("a disposable foundation cannot select a nonlocal chain");
            };
            assert!(matches!(
                &error, BlockValidationError::InvalidGenesis(InvalidGenesisError::CryptoPolicy(reason))
                if reason.contains("disposable chain identifier")
            ));
            assert_eq!(*overlay.world.runtime_selection.get(), crate::runtime::release_catalog().unwrap().baseline);
            checked = true;
            Err::<(), BlockValidationError>(error)
        },
        invalid,
    );
    assert!(checked && result.is_err());
}

/// The unrestricted universal foundations, by the marker each release tool signs.
fn markers() -> [CustomParameter; 14] {
    [
        crate::runtime::catalog::private_swap_genesis_parameter_v1().unwrap(),
        crate::runtime::catalog::sccp_genesis_parameter_v1().unwrap(),
        crate::runtime::catalog::sorafs_reliability_genesis_parameter_v1().unwrap(),
        crate::runtime::catalog::citizen_referenda_genesis_parameter_v1().unwrap(),
        crate::runtime::catalog::sccp_citizen_referenda_genesis_parameter_v1().unwrap(),
        crate::runtime::catalog::sccp_testnets_genesis_parameter_v1().unwrap(),
        crate::runtime::catalog::sccp_testnets_citizen_referenda_genesis_parameter_v1().unwrap(),
        crate::runtime::catalog::sccp_testnets_private_payments_genesis_parameter_v1().unwrap(),
        crate::runtime::catalog::sccp_testnets_private_payments_polls_genesis_parameter_v1()
            .unwrap(),
        crate::runtime::catalog::sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1()
            .unwrap(),
        crate::runtime::catalog::sccp_testnets_private_payments_mldsa_polls_tokens_genesis_parameter_v1()
            .unwrap(),
        crate::runtime::catalog::npos_election_genesis_parameter_v1().unwrap(),
        crate::runtime::commission_only_genesis_parameter().unwrap(),
        crate::runtime::catalog::axt_source_receipts_genesis_parameter_v1().unwrap(),
    ]
}

#[test]
fn global_foundation_requires_one_exact_signed_global_selection() {
    let markers = markers();
    let global = SumeragiRootScope::Global;
    for (index, marker) in markers.iter().enumerate() {
        assert!(!crate::state::is_consensus_owned_custom_parameter(
            marker.id()
        ));
        assert_refused(
            global,
            &[CustomParameter::new(
                marker.id().clone(),
                iroha_primitives::json::Json::new("other selection"),
            )],
        );
        // A genesis signs one recipe, also where another recipe combines the two, and neither
        // name accepts the other's selection.
        for (_, other) in markers.iter().enumerate().filter(|(at, _)| *at != index) {
            assert_refused(
                global,
                &[CustomParameter::new(
                    marker.id().clone(),
                    other.payload().clone(),
                )],
            );
            assert_refused(global, &[marker.clone(), other.clone()]);
        }
        assert_refused(scope(), std::slice::from_ref(marker));
        assert_refused(global, &[marker.clone(), marker.clone()]);
        assert_refused(
            global,
            &[recipe().to_custom_parameter().unwrap(), marker.clone()],
        );
    }
    let ordinary = signed_source(global, &[]);
    let source = authenticate_genesis_block_intents(&ordinary, &SAMPLE_GENESIS_ACCOUNT_ID).unwrap();
    assert!(
        source
            .initial_runtime_foundation(&ordinary)
            .unwrap()
            .is_none()
    );
    for marker in markers {
        let block = signed_source(global, &[marker]);
        assert!(source.initial_runtime_foundation(&block).is_err());
        assert!(authenticate_genesis_block_intents(&block, &iroha_test_samples::ALICE_ID).is_err());
    }
}

#[test]
fn a_foundation_name_that_this_release_does_not_publish_is_refused() {
    let named = |name: &str, payload: &CustomParameter| {
        CustomParameter::new(name.parse().unwrap(), payload.payload().clone())
    };
    let [_, _, reliability, ..] = markers();
    for name in [
        "runtime_sorafs_reliabillity_foundation_v1",
        "runtime_sorafs_reliability_foundation_v2",
        "runtime_sccp_foundation_v2",
        "runtime_citizen_referenda_sccp_foundation_v1",
        "runtime_from_a_later_release_foundation_v1",
    ] {
        for root in [SumeragiRootScope::Global, scope()] {
            assert_refused(root, &[named(name, &reliability)]);
        }
    }
    // Every published recipe has the reserved form, and other runtime parameters do not.
    for id in markers()
        .iter()
        .map(CustomParameter::id)
        .chain([ChildRuntimeFoundationV1::parameter_id()])
    {
        assert!(crate::runtime::catalog::has_foundation_form(id));
    }
    for name in [
        "runtime_upgrade_policy_v1",
        "runtime_foundation_v1",
        "runtime_example_foundation_v",
        "example_foundation_v1",
    ] {
        let ordinary = named(name, &reliability);
        assert!(!crate::runtime::catalog::has_foundation_form(ordinary.id()));
        let block = signed_source(SumeragiRootScope::Global, &[ordinary]);
        let source =
            authenticate_genesis_block_intents(&block, &SAMPLE_GENESIS_ACCOUNT_ID).unwrap();
        assert!(source.initial_runtime_foundation(&block).unwrap().is_none());
    }
}

fn assert_refused(root: SumeragiRootScope, parameters: &[CustomParameter]) {
    let block = signed_source(root, parameters);
    let source = authenticate_genesis_block_intents(&block, &SAMPLE_GENESIS_ACCOUNT_ID).unwrap();
    assert!(source.initial_runtime_foundation(&block).is_err());
}

#[test]
fn private_swap_installation_is_pristine_scoped_and_rollback_safe() {
    let [parameter, ..] = markers();
    let catalog = crate::runtime::release_catalog().unwrap();
    let found = catalog.global_foundation(parameter.id()).unwrap();
    assert_eq!(
        found.selection.bindings.len(),
        catalog.baseline.bindings.len() + 5
    );
    global_installation_is_pristine_scoped_and_rollback_safe(parameter);
}

#[test]
fn an_sccp_foundation_adds_only_accounting_and_the_second_ton_testnet_verifier() {
    use crate::smartcontracts::isi::sccp::risk;
    use iroha_data_model::bridge::SccpNetworkV1;
    use iroha_sccp::light_client::profile::{
        SCCP_LC_PROFILE_NETWORKS_V1, SccpLcProfileCatalogV1, SccpLcProfileRefV1,
    };
    let catalog = crate::runtime::release_catalog().unwrap();
    let [_, marker, ..] = markers();
    let found = catalog.global_foundation(marker.id()).unwrap();
    assert!(!risk::selected(&catalog.baseline));
    assert!(risk::selected(&found.selection));
    assert_eq!(
        found.selection.bindings.len(),
        catalog.baseline.bindings.len() + 2
    );
    assert_eq!(
        found.selection.installed_storage.len(),
        catalog.baseline.installed_storage.len() + 2
    );
    let profiles = SccpLcProfileCatalogV1::compiled();
    for network in SCCP_LC_PROFILE_NETWORKS_V1 {
        for version in 2..=profiles.latest_version(network) {
            let profile = SccpLcProfileRefV1 {
                version,
                profile_hash: profiles.profile_hash(network, version).unwrap(),
            };
            assert_eq!(
                crate::runtime::catalog::sccp::selected(&found.selection, network, profile),
                (network, version) == (SccpNetworkV1::TonTestnet, 2)
            );
        }
    }
    assert_eq!(catalog.unsupported(&found.selection), None);
    global_installation_is_pristine_scoped_and_rollback_safe(marker);
}

#[test]
fn sorafs_reliability_installation_is_pristine_scoped_and_rollback_safe() {
    let [_, _, parameter, ..] = markers();
    let catalog = crate::runtime::release_catalog().unwrap();
    let found = catalog.global_foundation(parameter.id()).unwrap();
    // The bundle rebinds existing instructions and adds no interface.
    let rebound = |selection: &RootSelectionV1| {
        selection
            .bindings
            .iter()
            .filter(|binding| found.implementations.contains(&binding.implementation))
            .count()
    };
    assert_eq!(
        found.selection.bindings.len(),
        catalog.baseline.bindings.len()
    );
    assert_eq!(rebound(&catalog.baseline), 0);
    assert_eq!(
        rebound(&found.selection),
        crate::runtime::catalog::additions::SORAFS_RELIABILITY
            .rebinds
            .len()
    );
    assert!(!crate::runtime::sorafs_reliability_enabled(&catalog.baseline).unwrap());
    assert!(crate::runtime::sorafs_reliability_enabled(&found.selection).unwrap());
    global_installation_is_pristine_scoped_and_rollback_safe(parameter);
}

#[test]
fn citizen_referenda_installation_is_pristine_scoped_and_rollback_safe() {
    let [_, _, _, parameter, ..] = markers();
    let catalog = crate::runtime::release_catalog().unwrap();
    let found = catalog.global_foundation(parameter.id()).unwrap();
    // One new instruction and two empty tables. The two ballot instructions are rebound.
    assert_eq!(
        found.selection.bindings.len(),
        catalog.baseline.bindings.len() + 1
    );
    assert_eq!(
        found.selection.installed_storage.len(),
        catalog.baseline.installed_storage.len() + 2
    );
    assert_eq!(
        found
            .selection
            .bindings
            .iter()
            .filter(|binding| found.implementations.contains(&binding.implementation))
            .count(),
        3
    );
    assert!(!crate::runtime::citizen_referenda_enabled(&catalog.baseline).unwrap());
    assert!(crate::runtime::citizen_referenda_enabled(&found.selection).unwrap());
    global_installation_is_pristine_scoped_and_rollback_safe(parameter);
}

#[test]
fn an_sccp_network_can_also_be_founded_with_citizen_referenda() {
    use crate::{runtime::citizen_referenda_enabled, smartcontracts::isi::sccp::risk};
    let [_, sccp, _, referenda, parameter, ..] = markers();
    let catalog = crate::runtime::release_catalog().unwrap();
    let found = catalog.global_foundation(parameter.id()).unwrap();
    let selected = |marker: &CustomParameter| {
        let part = catalog.global_foundation(marker.id()).unwrap();
        (
            risk::selected(&part.selection),
            citizen_referenda_enabled(&part.selection).unwrap(),
        )
    };
    assert_eq!(selected(&sccp), (true, false));
    assert_eq!(selected(&referenda), (false, true));
    assert_eq!(selected(&parameter), (true, true));
    // The five accounting rebinds and two proofs of SCCP, and the three ballot instructions.
    assert_eq!(
        found
            .selection
            .bindings
            .iter()
            .filter(|binding| found.implementations.contains(&binding.implementation))
            .count(),
        10
    );
    global_installation_is_pristine_scoped_and_rollback_safe(parameter);
}

#[test]
fn private_payments_installation_is_pristine_scoped_and_rollback_safe() {
    use crate::{
        runtime::{
            ironwood,
            vault_deposit_query::{Access, access},
        },
        smartcontracts::isi::sccp::risk,
    };
    let parameter =
        crate::runtime::catalog::sccp_testnets_private_payments_genesis_parameter_v1().unwrap();
    let catalog = crate::runtime::release_catalog().unwrap();
    let found = catalog.global_foundation(parameter.id()).unwrap();
    // The three instructions of Ironwood, the two proofs of SCCP and the instruction that sets a
    // signing key. Ironwood replaces its tables and adds none.
    assert_eq!(
        found.selection.bindings.len(),
        catalog.baseline.bindings.len() + 6
    );
    assert_eq!(
        found.selection.installed_storage.len(),
        catalog.baseline.installed_storage.len() + 4
    );
    assert!(risk::selected(&found.selection));
    assert!(!ironwood::enabled(&catalog.baseline));
    assert!(ironwood::enabled(&found.selection));
    assert!(!crate::runtime::trigger_lifecycle_enabled(&found.selection).unwrap());
    assert_eq!(access(&catalog.baseline, 1), Access::Legacy);
    assert_eq!(access(&found.selection, 1), Access::Enabled);
    global_installation_is_pristine_scoped_and_rollback_safe(parameter);
}

#[test]
fn npos_election_installation_is_pristine_scoped_and_rollback_safe() {
    let [.., parameter, _, _] = markers();
    let catalog = crate::runtime::release_catalog().unwrap();
    let found = catalog.global_foundation(parameter.id()).unwrap();
    assert!(!crate::runtime::nomination_weighted_election(&catalog.baseline).unwrap());
    assert!(crate::runtime::nomination_weighted_election(&found.selection).unwrap());
    global_installation_is_pristine_scoped_and_rollback_safe(parameter);
}

/// The signed recipe itself asks for the committee, and only the recipe with the strict polls.
#[test]
fn a_genesis_with_bls_validators_cannot_select_the_strict_application_polls() {
    use crate::runtime::catalog;
    for (marker, strict) in [
        (
            catalog::sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1(),
            false,
        ),
        (
            catalog::sccp_testnets_private_payments_mldsa_polls_tokens_genesis_parameter_v1(),
            true,
        ),
    ] {
        let block = signed_source(SumeragiRootScope::Global, &[marker.unwrap()]);
        let source =
            authenticate_genesis_block_intents(&block, &SAMPLE_GENESIS_ACCOUNT_ID).unwrap();
        match source.initial_runtime_foundation(&block) {
            Ok(found) => assert!(found.is_some() && !strict),
            Err(error) => {
                assert!(strict, "{error}");
                assert!(
                    error.to_string().contains("strict polls require"),
                    "{error}"
                );
            }
        }
    }
}

#[test]
fn application_polls_are_installed_by_the_original_signed_global_genesis() {
    use crate::{
        runtime,
        state::WorldReadOnly as _,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    let smaller =
        runtime::catalog::sccp_testnets_private_payments_polls_genesis_parameter_v1().unwrap();
    global_installation_is_pristine_scoped_and_rollback_safe(smaller);
    let parameter =
        runtime::catalog::sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1()
            .unwrap();
    global_installation_is_pristine_scoped_and_rollback_safe(parameter.clone());
    let mut config = TestChainConfig::new(World::new(), 1_000);
    config.genesis_parameters.push(Parameter::Custom(parameter));
    let mut chain = CertifiedTestChain::start(config).unwrap();
    for height in 1..=2 {
        if height == 2 {
            chain.commit_at(2_000, vec![]);
        }
        let view = chain.state().world_view();
        assert!(runtime::application_polls_enabled(view.runtime_selection()).unwrap());
        assert!(crate::tx::anonymous_ballot_entrypoint_installed(&view));
        assert!(!runtime::parliament_anonymous_installed(view.runtime_selection()).unwrap());
        let empty =
            crate::governance::application_poll::project(&view, [0; 32], height * 1000, height)
                .unwrap();
        assert!(empty.get("poll").unwrap().is_null());
    }
}

#[test]
fn commission_only_installation_is_pristine_scoped_and_rollback_safe() {
    let [.., parameter, _] = markers();
    let catalog = crate::runtime::release_catalog().unwrap();
    let found = catalog.global_foundation(parameter.id()).unwrap();
    assert!(!crate::runtime::commission_only_registration(&catalog.baseline).unwrap());
    assert!(crate::runtime::commission_only_registration(&found.selection).unwrap());
    assert!(!crate::runtime::nomination_weighted_election(&found.selection).unwrap());
    global_installation_is_pristine_scoped_and_rollback_safe(parameter);
}

#[test]
fn signed_axt_foundation_executes_from_empty_keyed_state_and_retains_amx_custody() {
    use crate::{
        runtime,
        state::WorldReadOnly as _,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    use iroha_data_model::sumeragi_finality::{KeyedStateRoot, keyed_state::KeyedStateTreeV1};

    let [.., parameter] = markers();
    global_installation_is_pristine_scoped_and_rollback_safe(parameter.clone());
    let catalog = runtime::release_catalog().unwrap();
    let found = catalog.global_foundation(parameter.id()).unwrap();
    assert_eq!(catalog.unsupported(&found.selection), None);
    assert!(
        catalog
            .axt_source_receipts_enabled(&found.selection)
            .unwrap()
    );
    assert!(runtime::native_amx_capture::enabled(&found.selection).unwrap());
    assert!(runtime::migration::lifecycle_installed(&found.selection));
    let mut config = TestChainConfig::new(World::new(), 1_000);
    config.genesis_parameters.push(Parameter::Custom(parameter));
    let mut chain = CertifiedTestChain::start(config).unwrap();
    assert_eq!(
        chain.state().world_view().runtime_selection(),
        &found.selection
    );
    let schema = runtime::keyed_state::schema_digest(&found.selection).unwrap();
    let empty = KeyedStateTreeV1::new(schema, &chain.state().ivm_execution_budget());
    assert_eq!(
        chain
            .committed(1)
            .commitment()
            .execution
            .parent_world_state_root,
        KeyedStateRoot(empty.root())
    );
    let published = chain.state().verify_replayed_state_commitment().unwrap();
    chain.commit_at(2_000, vec![]);
    assert_eq!(
        chain
            .committed(2)
            .commitment()
            .execution
            .parent_world_state_root,
        published
    );
    assert_eq!(
        chain.state().world_view().runtime_selection(),
        &found.selection
    );
}

fn global_installation_is_pristine_scoped_and_rollback_safe(parameter: CustomParameter) {
    let block = signed_source(SumeragiRootScope::Global, std::slice::from_ref(&parameter));
    let source = authenticate_genesis_block_intents(&block, &SAMPLE_GENESIS_ACCOUNT_ID).unwrap();
    let selected = source.initial_runtime_foundation(&block).unwrap().unwrap();
    let state = state(&block);
    let before = crate::snapshot::canonical_state_snapshot_bytes(&state);
    let generation = state.state_view_generation();
    let catalog = crate::runtime::release_catalog().unwrap();
    let found = catalog.global_foundation(parameter.id()).unwrap();
    assert_ne!(found.identity, catalog.baseline_id);
    let services = found.selection.services_profile;
    let ironwood = &catalog.ironwood.as_ref().unwrap().selection;
    assert_eq!(
        services != catalog.baseline.services_profile && services != ironwood.services_profile,
        catalog
            .axt_source_receipts_enabled(&found.selection)
            .unwrap()
    );
    found.selection.check_closure(&found.definitions).unwrap();
    let mut exercised = false;
    let result = state.block_with_recorded_pristine_carrier_stage(
        &block,
        |overlay| {
            let prepared = selected.prepare_installation(&block, overlay, &state, generation)?;
            assert!(prepared.authority.is_none());
            prepared.install(overlay);
            for marker in markers() {
                assert_eq!(
                    crate::runtime::lifecycle_activation::owns_global_foundation(
                        &overlay.world,
                        marker.id()
                    ),
                    marker == parameter
                );
            }
            assert!(selected.require_unchanged(overlay).is_err());
            overlay
                .world
                .set_parameter_for_testing(Parameter::Custom(parameter.clone()))
                .unwrap();
            selected.require_unchanged(overlay)?;
            assert!(
                selected
                    .prepare_installation(&block, overlay, &state, generation)
                    .is_err()
            );
            {
                let tx = block
                    .external_transactions()
                    .nth(selected.coordinate.0)
                    .unwrap();
                let Executable::Instructions(instructions) = tx.instructions() else {
                    panic!("missing original instruction")
                };
                let mut transaction = overlay
                    .transaction_for_original_genesis_testing(
                        &block,
                        selected.coordinate.0,
                        &SAMPLE_GENESIS_ACCOUNT_ID,
                        &instructions[selected.coordinate.1],
                    )
                    .unwrap();
                selected
                    .require_parameter(&transaction, &parameter)
                    .unwrap();
                let mut model = iroha_data_model::executor::ExecutorDataModel::default();
                model.parameters.insert(CustomParameter::new(
                    parameter.id().clone(),
                    iroha_primitives::json::Json::new("replacement"),
                ));
                transaction.world.apply_executor_data_model(model).unwrap();
                assert_eq!(
                    transaction
                        .world
                        .parameters
                        .get()
                        .custom()
                        .get(parameter.id()),
                    Some(&parameter)
                );
                transaction.genesis_execution_scope = None;
                assert!(
                    selected
                        .require_parameter(&transaction, &parameter)
                        .is_err()
                );
            }
            *overlay.world.runtime_selection.get_mut() = catalog.baseline.clone();
            assert!(selected.require_unchanged(overlay).is_err());
            exercised = true;
            Err::<(), BlockValidationError>(invalid(
                "intentional rollback after foundation installation",
            ))
        },
        invalid,
    );
    assert!(exercised && result.is_err());
    assert_eq!(
        crate::snapshot::canonical_state_snapshot_bytes(&state),
        before
    );
    assert_eq!(state.state_view_generation(), generation);
}

#[test]
fn strict_poll_roster_is_authenticated_from_signed_genesis() {
    use iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture;

    let keys = [[1; 40], [2; 40], [3; 40], [4; 40]];
    let enrolled = NativeFinalityFixture::start_pq_xmss_at("application-polls", 1, &keys);
    require_poll_roster(enrolled.genesis()).unwrap();
    let pq = NativeFinalityFixture::start_pq_beacon_xmss_at("application-polls", 1, &keys);
    require_poll_roster(pq.genesis()).unwrap();
    let missing = NativeFinalityFixture::start_mldsa_npos("application-polls");
    assert!(require_poll_roster(missing.genesis()).is_err());
    let other = NativeFinalityFixture::start_pq_beacon("application-polls");
    assert!(require_poll_roster(other.genesis()).is_err());
}
