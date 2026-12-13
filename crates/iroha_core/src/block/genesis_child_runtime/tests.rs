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
        .chain(recipes.iter().map(|recipe| {
            SetParameter::new(Parameter::Custom(recipe.to_custom_parameter().unwrap())).into()
        }))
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
    let selected = original.initial_child_runtime(&block).unwrap().unwrap();
    assert_eq!(selected.recipe, value);
    assert_eq!(selected.scope, scope());
    assert!(
        original
            .initial_child_runtime(&source(scope(), &[]))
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
        assert_eq!(original.initial_child_runtime(&block).is_ok(), accepted);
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
    let selected = original.initial_child_runtime(&block).unwrap().unwrap();
    let state = state(&block);
    let before = crate::snapshot::canonical_state_snapshot_bytes(&state);
    let generation = state.state_view_generation();
    let result = state.block_with_recorded_pristine_carrier_stage(
        &block,
        |overlay| {
            let prepared = selected.prepare_installation(&block, overlay, &state, generation)?;
            assert_eq!(prepared.authority.root.scope(), scope());
            assert_eq!(
                prepared.authority.root.network,
                NetworkId::from_genesis_hash(block.hash())
            );
            assert_eq!(prepared.authority.next_nonce, 0);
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
    let selected = original.initial_child_runtime(&block).unwrap().unwrap();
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
        .with(|| original.initial_child_runtime(&block))
        .unwrap_err();
    let BlockValidationError::ExecutionDeferred(refusal) = error else {
        panic!("decoder capacity refusal must remain local");
    };
    assert!(refusal.decode_refusal().is_some());
    assert!(original.initial_child_runtime(&block).unwrap().is_some());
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
