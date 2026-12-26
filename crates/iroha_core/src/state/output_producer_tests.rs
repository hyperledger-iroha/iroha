//! Real State rollback and linear-owner controls for the private output kernel.
//! These are unit controls, not qualification of the unfinished production producer.

use self::scheduled_time::recorded_component_block;
use super::*;
use crate::{
    exec_witness,
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::Execute,
    smartcontracts::isi::triggers::set::SetReadOnly,
    state::{State, StateReadOnly, StateStorageAdmissionError, TransactionsBlockError, World},
};
use iroha_data_model::{
    Registrable,
    block::{BlockHeader, builder::BlockBuilder},
    isi::SetParameter,
    parameter::{BlockParameter, ExecutionOutputPolicyV1, Parameter},
    prelude::{InstructionBox, Level, Log, TransactionBuilder},
    transaction::{
        FeePaymentIntent,
        signed::{ExecutionStep, TransactionResult},
    },
    trigger::data::DataTriggerStep,
};
use iroha_model_base::name::Name;
use iroha_primitives::json::Json;
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};
use mv::storage::StorageReadOnly;
use std::num::{NonZeroU32, NonZeroU64};

fn state(row_bytes: u64) -> State {
    state_with_pool(row_bytes, None)
}

fn state_with_pool(row_bytes: u64, isolated: Option<iroha_allocation::AllocationBudget>) -> State {
    // Execution still derives authority from committed genesis metadata.
    let scope = iroha_data_model::block::consensus::SumeragiRootScope::Global;
    let world = if let Some(pool) = isolated {
        let mut world = World::try_with_execution_budget([], [], [], &pool).unwrap();
        world
            .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
                scope,
            ))
            .unwrap();
        world
    } else {
        crate::sumeragi::lanes::routing::test_support::world(scope)
    };
    let mut state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );

    let mut policy = ExecutionOutputPolicyV1::bootstrap();
    policy.max_output_bytes = row_bytes;
    policy.max_pipeline_triggers = 0;
    policy.max_time_invocations = 1;
    policy.validate().expect("feasible fixture policy");
    state
        .world
        .set_parameter_for_testing(Parameter::Block(BlockParameter::ExecutionOutput(policy)))
        .expect("valid fixture parameters");
    state
        .world
        .set_parameter_for_testing(Parameter::Block(BlockParameter::MaxTimeTriggerInvocations(
            NonZeroU32::MIN,
        )))
        .expect("valid fixture parameters");

    state
}

/// Authenticate the original fixture World before registering ordinary callbacks.
/// The component output owner still grants neither consensus nor finality authority.
fn authenticated_state(row_bytes: u64) -> State {
    authenticate_output_state(state(row_bytes))
}

fn authenticate_output_state(component: State) -> State {
    let policy = *component.world.parameters.view().get().pipeline_policy();
    authenticate_output_state_with_policy(component, policy)
}

/// Install exact validity limits in the original signed genesis, never as node overrides.
fn authenticate_output_state_with_policy(
    component: State,
    policy: crate::pipeline_validity_policy::PipelineValidityPolicyV1,
) -> State {
    use crate::sumeragi::{startup, test_chain::CertifiedTestChain};
    let config = output_fixture_config(component, policy);
    let genesis_account =
        iroha_data_model::account::AccountId::new(config.genesis_key.public_key().clone());
    let mode = config.consensus_mode;
    let prepared = CertifiedTestChain::prepare(config).expect("prepare original output genesis");
    let state = std::sync::Arc::try_unwrap(prepared.state)
        .unwrap_or_else(|_| panic!("unpublished output fixture State is unique"));
    startup::apply_genesis(
        &state,
        prepared.genesis.block().clone(),
        &genesis_account,
        mode.into(),
        None,
    )
    .expect("apply original output fixture genesis");
    state
}

/// Preserve the same original signed configuration for one-shot and multi-height fixtures.
fn output_fixture_config(
    component: State,
    policy: crate::pipeline_validity_policy::PipelineValidityPolicyV1,
) -> crate::sumeragi::test_chain::TestChainConfig {
    use crate::sumeragi::test_chain::TestChainConfig;
    let nexus = component.nexus_snapshot();
    // Author the exact configured fixture policy in the signed source. A blank
    // component has an explicit test-author default, never runtime authority.
    let fees = component
        .world
        .parameters
        .view()
        .get()
        .root_fees()
        .cloned()
        .unwrap_or_else(iroha_config::parameters::defaults::nexus::fees::genesis_policy);
    let crypto = component.crypto.read().as_ref().clone();
    let block_parameters = component.world.parameters.view().block();
    let mut config = TestChainConfig::new(component.world, 0);
    config.genesis_parameters.push(Parameter::Custom(
        fees.into_custom_parameter()
            .expect("explicit signed output fee policy"),
    ));
    // Genesis materializes a complete parameter snapshot. Carry the tested limits
    // in that signed source rather than replacing them with the builder defaults.
    config.genesis_parameters.extend([
        Parameter::Block(BlockParameter::ExecutionOutput(
            block_parameters.execution_output(),
        )),
        Parameter::Block(BlockParameter::MaxTimeTriggerInvocations(
            block_parameters.max_time_trigger_invocations(),
        )),
    ]);
    policy.validate().expect("valid fixture pipeline policy");
    config
        .genesis_parameters
        .push(Parameter::Custom(policy.into_custom_parameter()));
    config.chain_id = component.chain_id;
    config.pipeline = component.pipeline;
    config.governance = Some(component.gov);
    config.nexus = Some(nexus);
    config.zk = Some(component.zk);
    config.crypto = Some(crypto);
    config.fraud_monitoring = component.fraud_monitoring;
    config
}

fn output_fixture_parent_time(state: &State) -> u64 {
    u64::try_from(
        state
            .view()
            .latest_block()
            .expect("completed original State read")
            .expect("original output genesis")
            .header()
            .creation_time()
            .as_millis(),
    )
    .expect("fixture clock fits")
}

fn output_fixture_input_time(state: &State) -> std::time::Duration {
    std::time::Duration::from_millis(
        output_fixture_parent_time(state)
            .checked_add(1)
            .expect("fixture input clock fits"),
    )
}

fn output_fixture_header(state: &State) -> BlockHeader {
    let view = state.view();
    let parent = view
        .latest_block()
        .expect("completed original State read")
        .expect("original output genesis");
    BlockHeader::new(
        NonZeroU64::new(2).unwrap(),
        Some(parent.hash()),
        None,
        output_fixture_parent_time(state)
            .checked_add(2)
            .expect("fixture successor clock fits"),
        0,
    )
}

fn output_fixture_setup(
    state: &State,
) -> (Box<StateBlock<'_>>, crate::exec_witness::ExecWitnessGuard) {
    // Seed this component's starting World at its retained parent height, without
    // publishing a block or changing Kura. Scheduled actions are then observed from
    // the actual successor rather than registered anew at that successor's height.
    let header = state
        .view()
        .latest_block()
        .expect("completed original State read")
        .expect("original output parent")
        .header();
    recorded_component_block(state, header)
}

fn source(state: &State, count: u32) -> SignedBlock {
    let mut builder = BlockBuilder::new(BlockHeader::new(NonZeroU64::MIN, None, None, 1, 0));
    for index in 0..count {
        let signed = TransactionBuilder::new(
            state.network_id,
            ALICE_ID.clone(),
            FeePaymentIntent::authority(vec![], None),
        )
        .with_instructions([Log::new(Level::INFO, format!("source {index}"))])
        .sign(ALICE_KEYPAIR.private_key());
        builder.push_transaction(signed);
    }
    builder.build_with_signature(0, ALICE_KEYPAIR.private_key())
}

// Sealed commitments hash their full frame on each visit. A skipped traversal
// is observable in Norito's cumulative work counters even on a warm input.
fn sealed_input_block(state: &State, count: u32) -> SignedBlock {
    use iroha_data_model::transaction::signed::{
        SealedTransactionCommitmentPayload, SignedSealedTransactionCommitment,
    };

    let mut builder = BlockBuilder::new(BlockHeader::new(NonZeroU64::MIN, None, None, 1, 0));
    for index in 0..count {
        let payload = SealedTransactionCommitmentPayload::new(
            state.network_id,
            ALICE_ID.clone(),
            Hash::new(index.to_le_bytes()),
            4,
            10,
            None,
        );
        builder.push_sealed_transaction_commitment(SignedSealedTransactionCommitment::sign(
            payload,
            ALICE_KEYPAIR.private_key(),
        ));
    }
    builder.build_with_signature(0, ALICE_KEYPAIR.private_key())
}

fn measured_encode_work<T>(read: impl FnOnce() -> T) -> (T, usize, usize) {
    use norito::core::{
        EncodeWorkBudget, EncodeWorkLimits, with_bounded_encode_work, with_cumulative_encode_work,
    };

    let mut budget = EncodeWorkBudget::new(usize::MAX, usize::MAX);
    let limits = EncodeWorkLimits {
        max_frame_bytes: 1 << 20,
        max_byte_visits: usize::MAX,
        max_operations: usize::MAX,
        max_depth: 128,
    };
    let result = with_cumulative_encode_work(&mut budget, || {
        with_bounded_encode_work(limits, || Ok(read()))
    })
    .unwrap()
    .unwrap();
    (
        result,
        budget.remaining_byte_visits(),
        budget.remaining_operations(),
    )
}

#[test]
fn checked_proposal_input_root_matches_every_shape_and_charges_the_original_metered_read() {
    use iroha_crypto::MerkleTree;

    let state = state(16_384);
    for count in [0_u32, 1, 3, 4] {
        let block = sealed_input_block(&state, count);
        let independent = || {
            MerkleTree::root_from_typed_leaves(
                block.network_entrypoints().map(TransactionEntrypoint::hash),
            )
            .map(Hash::from)
        };
        let expected = independent();
        let checked = ExecutionSource::checked(&block).unwrap();
        assert!(std::ptr::eq(checked.block(), &block));
        assert_eq!(checked.input_root(), expected);
        norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
            assert_eq!(
                ExecutionSource::checked(&block).unwrap().input_root(),
                expected
            );
            assert_eq!(checked.input_root(), expected);
        });

        // Retention may enter a meter after the original comparison.
        let original = measured_encode_work(independent);
        assert_eq!(original.0, expected);
        if count > 0 {
            assert!(original.2 < usize::MAX);
        }
        assert_eq!(measured_encode_work(|| checked.input_root()), original);
    }
}

fn row(index: u32, trace_bytes: usize) -> NetworkExecutionOutputV1 {
    let steps = if trace_bytes == 0 {
        vec![]
    } else {
        vec![DataTriggerStep {
            id: "output_fixture".parse().unwrap(),
            instructions: ExecutionStep(
                vec![InstructionBox::from(Log::new(
                    Level::INFO,
                    "x".repeat(trace_bytes),
                ))]
                .into(),
            ),
        }]
    };
    NetworkExecutionOutputV1 {
        input_index: index,
        result: TransactionResult::new(Ok(steps)),
        completions: vec![],
    }
}

#[test]
fn retained_row_census_matches_ordered_measurement_across_worker_and_codec_scopes() {
    use super::seal::{MEASURED_ROWS, recount_during_inventory, retained_row_bytes};

    let rows: Vec<_> = (0..513)
        .map(|i| ExecutionOutputV1::Network(row(i, 0)))
        .collect();
    let mixed: Vec<_> = (0..513)
        .map(|i| match i % 4 {
            0 => ExecutionOutputV1::network_output_limit_rejection(i),
            n => ExecutionOutputV1::Network(row(i, [0, 0, 127, 128][n as usize])),
        })
        .collect();
    for threads in [1, 3] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        let check = |n: usize, dispatched: bool| {
            let expected = retained_row_bytes(&rows[..n]).unwrap();
            let before = MEASURED_ROWS.get();
            // The State owner is thread-bound and may return non-Send data.
            let owner = std::rc::Rc::new(());
            let (returned, measured) =
                recount_during_inventory(&rows[..n], Some(&pool), || Ok::<_, ()>(owner.clone()))
                    .unwrap();
            assert!(std::rc::Rc::ptr_eq(&owner, &returned));
            assert_eq!(measured, Ok(expected));
            assert_eq!(MEASURED_ROWS.get() - before, if dispatched { 0 } else { n });
        };
        let expected = retained_row_bytes(&mixed).unwrap();
        let before = MEASURED_ROWS.get();
        let (_, measured) =
            recount_during_inventory(&mixed, Some(&pool), || Ok::<_, ()>(())).unwrap();
        assert_eq!(measured, Ok(expected));
        assert_eq!(MEASURED_ROWS.get() - before, mixed.len());
        let refusal = recount_during_inventory(&rows, Some(&pool), || Err::<(), _>("inventory"));
        assert_eq!(refusal, Err("inventory"));
        for n in [0, 1, 255, 256, 257, rows.len()] {
            check(n, threads > 1 && n >= 256);
        }
        {
            let _nested = norito::core::EncodeValueDepthGuard::enter().unwrap();
            check(rows.len(), false);
        }
        norito::core::with_decode_limits_scope(norito::canonical_decode_limits(1 << 22), || {
            check(rows.len(), false);
        });
    }
}

fn write_state(transaction: &mut StateTransaction<'_, '_>, count: u64) {
    SetParameter::new(Parameter::Block(BlockParameter::MaxTransactions(
        NonZeroU64::new(count).unwrap(),
    )))
    .execute(&ALICE_ID, transaction)
    .unwrap();
    let key: Name = "output_write".parse().unwrap();
    exec_witness::record_read_account_kv(&ALICE_ID, &key, Some(&Json::new(1)));
    exec_witness::record_write_account_kv(&ALICE_ID, &key, &Json::new(count));
    #[cfg(feature = "zk-preverify")]
    assert!(transaction.zk_dedup.check_and_insert(&proof()));
}

#[cfg(feature = "zk-preverify")]
fn proof() -> iroha_data_model::proof::ProofBox {
    iroha_data_model::proof::ProofBox::new("output-fixture".into(), vec![7, 8, 9])
}

fn finish_empty_internal(
    producer: &mut ExecutionOutputProducer<'_, '_, '_>,
) -> Result<(), ExecutionOutputAttemptError> {
    // This fixture's actual registry has no Pipeline or Time actions.
    assert!(producer.state.world.triggers.pipeline_triggers().is_empty());
    assert!(producer.state.world.triggers.time_triggers().is_empty());
    producer
        .skip_uninvoked(ExecutionOutputPhase::Time, 1)
        .map_err(Into::into)
}

fn retained<'a>(block: &'a StateBlock<'_>) -> &'a RetainedExecutionOutputs {
    match block.execution_output_plan.as_ref().unwrap() {
        ExecutionOutputPlanState::Retained(outputs) => outputs,
        _ => panic!("producer did not retain its completed rows"),
    }
}

#[test]
fn output_children_borrow_frozen_contexts_and_leave_counter_storage_in_place() {
    let state = state(16_384);
    let (mut block, _recording) = recorded_component_block(&state, source(&state, 1).header());
    let space = iroha_model_base::topology::DataSpaceId::UNIVERSAL;
    block.axt_next_handle_counters.insert(space, 97);
    let original = std::ptr::from_ref(&block.axt_next_handle_counters[&space]);
    let frozen = std::ptr::from_ref(block.axt_block_start_snapshot());
    let context = block.fastpq_source_context.as_ref().unwrap().clone();
    let owners = std::sync::Arc::strong_count(&context);
    for apply in [false, true, false] {
        let attempt = OutputTransaction::new(&mut block).unwrap();
        let tx = &attempt.transaction;
        assert_eq!(std::ptr::from_ref(tx.axt_block_start_snapshot), frozen);
        assert_eq!(
            std::ptr::from_ref(&tx.axt_next_handle_counters[&space]),
            original
        );
        assert!(std::sync::Arc::ptr_eq(tx.fastpq_source_context, &context));
        assert_eq!(std::sync::Arc::strong_count(&context), owners);
        if apply {
            attempt.apply().unwrap();
        } else {
            drop(attempt);
        }
        assert_eq!(block.axt_next_handle_counters[&space], 97);
        assert_eq!(
            std::ptr::from_ref(&block.axt_next_handle_counters[&space]),
            original
        );
    }
}

#[cfg(feature = "zk-preverify")]
#[test]
fn output_dedup_forks_on_first_edit_and_rolls_back_on_unwind() {
    let state = state(16_384);
    let (mut block, _recording) = recorded_component_block(&state, source(&state, 1).header());
    let earlier = iroha_data_model::proof::ProofBox::new("output-fixture".into(), vec![1]);
    // Ordinary preverification retains its original immediate block scope.
    assert!(block.transaction().zk_dedup.check_and_insert(&earlier));
    let cache = std::ptr::from_ref(&block.zk_dedup);
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut attempt = OutputTransaction::new(&mut block).unwrap();
        let child = &mut attempt.transaction.zk_dedup;
        assert_eq!(std::ptr::from_ref(&**child), cache);
        assert!(child.check_and_insert(&proof()));
        assert_ne!(std::ptr::from_ref(&**child), cache);
        assert!(!child.check_and_insert(&earlier));
        panic!("discard output after preverification");
    }));
    assert_eq!(
        unwound.unwrap_err().downcast_ref::<&str>().copied(),
        Some("discard output after preverification")
    );
    let mut next = OutputTransaction::new(&mut block).unwrap();
    assert_eq!(std::ptr::from_ref(&*next.transaction.zk_dedup), cache);
    assert!(next.transaction.zk_dedup.check_and_insert(&proof()));
    assert!(!next.transaction.zk_dedup.check_and_insert(&proof()));
    next.apply().unwrap();
    assert!(!block.zk_dedup.check_and_insert(&proof()));
    assert!(!block.zk_dedup.check_and_insert(&earlier));
}

#[test]
fn output_child_slot_rolls_back_before_an_ordinary_sibling_opens() {
    let state = state(16_384);
    let source = source(&state, 1);
    let (mut block, _recording) = recorded_component_block(&state, source.header());
    let original = block.world.parameters.get().block().max_transactions();
    let fragments = block.committed_fragment_count();
    {
        let mut attempt = OutputTransaction::new(&mut block).unwrap();
        let child = &mut attempt.transaction;
        assert!(std::ptr::eq(
            child.world.payment_keys.unwrap(),
            child.prepared_transfer_digests
        ));
        write_state(child, 7);
    }
    assert_eq!(block.committed_fragment_count(), fragments);
    assert!(exec_witness::snapshot_exec_witness().writes.is_empty());
    let mut sibling = block.try_transaction().unwrap();
    assert!(std::ptr::eq(
        sibling.world.payment_keys.unwrap(),
        sibling.prepared_transfer_digests
    ));
    assert_eq!(
        sibling.world.parameters.get().block().max_transactions(),
        original
    );
    write_state(&mut sibling, 9);
    sibling.apply();
    assert_eq!(
        block
            .world
            .parameters
            .get()
            .block()
            .max_transactions()
            .get(),
        9
    );
}

#[test]
fn fitting_complete_output_applies_state_and_retains_exact_row_once() {
    let state = state(16_384);
    let source = source(&state, 1);
    let (mut block, _recording) = recorded_component_block(&state, source.header());
    block.reserve_ordinary_execution_outputs(&source).unwrap();
    let fragments = block.committed_fragment_count();
    let expected = row(0, 1024);
    block
        .produce_ordinary_execution_outputs(&source, |producer| {
            assert!(matches!(
                producer.state.execution_output_plan,
                Some(ExecutionOutputPlanState::Running)
            ));
            let capacity = producer.rows.capacity();
            assert_eq!(
                producer.try_apply_network_success(0, |input, transaction| {
                    assert_eq!(input, source.network_entrypoint_at(0).unwrap());
                    assert_eq!(
                        transaction.tx_call_hash,
                        Some(Hash::from(input.execution_call_hash()))
                    );
                    write_state(transaction, 7);
                    Ok(expected.clone())
                })?,
                NetworkSuccessDisposition::Applied
            );
            assert_eq!(producer.rows.capacity(), capacity);
            finish_empty_internal(producer)
        })
        .unwrap();
    assert_eq!(
        block
            .world
            .parameters
            .get()
            .block()
            .max_transactions()
            .get(),
        7
    );
    assert_eq!(block.committed_fragment_count(), fragments + 1);
    let outputs = retained(&block);
    assert_eq!(outputs.rows, [ExecutionOutputV1::Network(expected)]);
    assert_eq!(
        outputs.row_bytes,
        norito::canonical_frame_len(&outputs.rows[0]).unwrap() as u64
    );
    assert_eq!(exec_witness::snapshot_exec_witness().writes.len(), 1);
    #[cfg(feature = "zk-preverify")]
    assert!(!block.zk_dedup.check_and_insert(&proof()));
    assert!(block.reserve_ordinary_execution_outputs(&source).is_err());
    assert!(
        block
            .produce_ordinary_execution_outputs(&source, |_| panic!("cannot execute twice"))
            .is_err()
    );
    assert!(matches!(
        block.commit().unwrap_err(),
        TransactionsBlockError::ExecutionOutputCapacity
    ));
}

#[test]
fn oversized_success_rolls_back_world_events_witness_and_dedup_before_terminal() {
    let state = state(16_384);
    let source = source(&state, 1);
    let (mut block, _recording) = recorded_component_block(&state, source.header());
    block.reserve_ordinary_execution_outputs(&source).unwrap();
    let parameters = block.world.parameters.get().clone();
    let events = block.world.external_event_buf.len();
    let fragments = block.committed_fragment_count();
    block
        .produce_ordinary_execution_outputs(&source, |producer| {
            assert_eq!(
                producer.try_apply_network_success(0, |_, tx| {
                    write_state(tx, 7);
                    Ok(row(0, 32_768))
                })?,
                NetworkSuccessDisposition::OutputLimit
            );
            finish_empty_internal(producer)
        })
        .unwrap();
    assert_eq!(*block.world.parameters.get(), parameters);
    assert_eq!(block.world.external_event_buf.len(), events);
    assert_eq!(block.committed_fragment_count(), fragments);
    assert_eq!(
        retained(&block).rows,
        [ExecutionOutputV1::network_output_limit_rejection(0)]
    );
    let witness = exec_witness::snapshot_exec_witness();
    assert!(witness.reads.is_empty());
    assert!(witness.writes.is_empty());
    #[cfg(feature = "zk-preverify")]
    assert!(block.zk_dedup.check_and_insert(&proof()));
}

#[test]
fn canonical_exact_row_limit_accepts_and_one_byte_less_rolls_back() {
    let actual = row(0, 16_384);
    let bytes =
        norito::canonical_frame_len(&ExecutionOutputV1::Network(actual.clone())).unwrap() as u64;
    for (limit, expected) in [
        (bytes, NetworkSuccessDisposition::Applied),
        (bytes - 1, NetworkSuccessDisposition::OutputLimit),
    ] {
        let state = state(limit);
        let source = source(&state, 1);
        let (mut block, _recording) = recorded_component_block(&state, source.header());
        block.reserve_ordinary_execution_outputs(&source).unwrap();
        block
            .produce_ordinary_execution_outputs(&source, |producer| {
                assert_eq!(
                    producer.try_apply_network_success(0, |_, _| Ok(actual.clone()))?,
                    expected
                );
                finish_empty_internal(producer)
            })
            .unwrap();
    }
}

#[test]
fn network_row_slots_append_or_fill_only_skipped_positions_in_reserved_storage() {
    for order in [[0, 1, 2, 3], [3, 2, 1, 0], [0, 2, 1, 3], [2, 3, 0, 1]] {
        let mut rows = Vec::with_capacity(order.len());
        let backing = (rows.as_ptr(), rows.capacity());
        let mut resolved = [false; 4];
        let mut expected = [false; 4];
        let mut prefix = 0_usize;
        for index in order {
            let slot = NetworkRowSlot::prepare(&mut rows, &mut resolved, index).unwrap();
            assert_eq!(slot.rows.len(), prefix.max(index));
            slot.retain(ExecutionOutputV1::Network(row(
                u32::try_from(index).unwrap(),
                0,
            )));
            expected[index] = true;
            prefix = prefix.max(index + 1);
            assert_eq!(resolved, expected);
            assert_eq!(rows.len(), prefix);
            assert_eq!((rows.as_ptr(), rows.capacity()), backing);
            for (position, output) in rows.iter().enumerate() {
                assert_eq!(
                    output.network_index(),
                    Some(u32::try_from(position).unwrap())
                );
                assert_eq!(output.is_output_limit_rejection(), !expected[position]);
            }
        }
    }
    let mut rows = Vec::new();
    let mut resolved = [false; 2];
    assert!(NetworkRowSlot::prepare(&mut rows, &mut resolved, 1).is_err());
    assert_eq!(rows.capacity(), 0);
    assert_eq!(resolved, [false; 2]);
}

#[test]
fn unresolved_network_row_gaps_cannot_be_sealed_as_real_terminals() {
    let state = state(16_384);
    let source = source(&state, 3);
    let (mut block, _recording) = recorded_component_block(&state, source.header());
    block.reserve_ordinary_execution_outputs(&source).unwrap();
    let result = block.produce_ordinary_execution_outputs(&source, |producer| {
        assert!(producer.rows.is_empty());
        assert!(producer.rows.capacity() >= 3);
        producer.try_apply_network_success(2, |_, _| Ok(row(2, 0)))?;
        assert_eq!(producer.rows.len(), 3);
        assert_eq!(producer.network_resolved, [false, false, true]);
        Ok(())
    });
    assert!(result.is_err());
    assert!(matches!(
        block.execution_output_plan,
        Some(ExecutionOutputPlanState::Poisoned)
    ));
}

#[test]
fn actual_execution_order_preserves_canonical_network_output_positions() {
    let state = state(16_384);
    let source = source(&state, 3);
    let (mut block, _recording) = recorded_component_block(&state, source.header());
    block.reserve_ordinary_execution_outputs(&source).unwrap();
    block
        .produce_ordinary_execution_outputs(&source, |producer| {
            let backing = (producer.rows.as_ptr(), producer.rows.capacity());
            assert!(producer.rows.is_empty());
            for index in [2, 0, 1] {
                assert_eq!(
                    producer.try_apply_network_success(index, |_, _| Ok(row(index, 0)))?,
                    NetworkSuccessDisposition::Applied
                );
                assert_eq!((producer.rows.as_ptr(), producer.rows.capacity()), backing);
            }
            finish_empty_internal(producer)
        })
        .unwrap();
    assert_eq!(
        retained(&block).input_root,
        source.network_input_merkle_tree().root().map(Hash::from)
    );
    assert_eq!(
        retained(&block).rows,
        (0..3)
            .map(|i| ExecutionOutputV1::Network(row(i, 0)))
            .collect::<Vec<_>>()
    );
}

#[test]
fn duplicate_or_foreign_network_index_never_executes_and_poison_is_sticky() {
    for index in [0, 1, u32::MAX] {
        let state = state(16_384);
        let source = source(&state, 1);
        let (mut block, _recording) = recorded_component_block(&state, source.header());
        block.reserve_ordinary_execution_outputs(&source).unwrap();
        assert!(
            block
                .produce_ordinary_execution_outputs(&source, |producer| {
                    producer.try_apply_network_success(0, |_, _| Ok(row(0, 0)))?;
                    assert!(
                        producer
                            .try_apply_network_success(index, |_, _| panic!(
                                "foreign/repeated work must not execute"
                            ))
                            .is_err()
                    );
                    // Deliberately swallow refusal: finish must still poison the owner.
                    Ok(())
                })
                .is_err()
        );
        assert!(matches!(
            block.execution_output_plan,
            Some(ExecutionOutputPlanState::Poisoned)
        ));
        assert!(block.reserve_ordinary_execution_outputs(&source).is_err());
        assert!(matches!(
            block.commit().unwrap_err(),
            TransactionsBlockError::ExecutionOutputCapacity
        ));
    }
}

#[test]
fn changed_source_cannot_take_reserved_plan_or_run_body() {
    let state = state(16_384);
    let source = source(&state, 1);
    let foreign = super::tests::source(&state, 2);
    let stale = SignedBlock::presigned(
        source.signatures().next().unwrap().clone(),
        source.header(),
        foreign.external_transactions().skip(1).cloned().collect(),
    );
    assert_eq!(stale.header(), source.header());
    assert_eq!(
        stale.network_entrypoint_count(),
        source.network_entrypoint_count()
    );
    assert_ne!(
        stale.network_input_merkle_commitment(),
        source.network_input_merkle_commitment()
    );
    let (mut block, _recording) = recorded_component_block(&state, source.header());
    assert!(block.reserve_ordinary_execution_outputs(&stale).is_err());
    block.reserve_ordinary_execution_outputs(&source).unwrap();
    assert!(
        block
            .produce_ordinary_execution_outputs(&stale, |_| panic!(
                "changed input under original header"
            ))
            .is_err()
    );
    assert!(
        block
            .produce_ordinary_execution_outputs(&foreign, |_| panic!("foreign source"))
            .is_err()
    );
    assert_eq!(block.reserved_output_input_count_for_test(), Some(1));
    block
        .produce_ordinary_execution_outputs(&source, |producer| {
            producer.try_apply_network_success(0, |_, _| Ok(row(0, 0)))?;
            finish_empty_internal(producer)
        })
        .unwrap();
}

#[test]
fn recursive_producer_entry_cannot_replace_running_owner() {
    let state = state(16_384);
    let source = source(&state, 1);
    let (mut block, _recording) = recorded_component_block(&state, source.header());
    block.reserve_ordinary_execution_outputs(&source).unwrap();
    block
        .produce_ordinary_execution_outputs(&source, |producer| {
            assert!(
                producer
                    .state
                    .produce_ordinary_execution_outputs(&source, |_| panic!("recursive execution"))
                    .is_err()
            );
            assert!(
                producer
                    .state
                    .reserve_ordinary_execution_outputs(&source)
                    .is_err()
            );
            producer.try_apply_network_success(0, |_, _| Ok(row(0, 0)))?;
            finish_empty_internal(producer)
        })
        .unwrap();
}

#[test]
fn unfinished_network_or_callback_obligation_cannot_finish() {
    for skip_network in [false, true] {
        let state = state(16_384);
        let source = source(&state, 1);
        let (mut block, _recording) = recorded_component_block(&state, source.header());
        block.reserve_ordinary_execution_outputs(&source).unwrap();
        assert!(
            block
                .produce_ordinary_execution_outputs(&source, |producer| {
                    if !skip_network {
                        producer.try_apply_network_success(0, |_, _| Ok(row(0, 0)))?;
                    }
                    Ok(())
                })
                .is_err()
        );
        assert!(matches!(
            block.execution_output_plan,
            Some(ExecutionOutputPlanState::Poisoned)
        ));
    }
}

#[test]
fn capacity_refusal_keeps_original_release_after_rollback_seal_and_native_boundaries() {
    use std::{
        future::Future,
        pin::Pin,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        task::{Context, Poll, Wake, Waker},
    };
    #[derive(Default)]
    struct Wakes(AtomicUsize);
    impl Wake for Wakes {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let budget = iroha_allocation::AllocationBudget::new(
        8 + iroha_allocation::release::ReleaseRegistration::allocation_layout().size(),
    );
    let mut registration = crate::unit_test_support::release_registration(&budget);
    let occupied = budget.try_reserve_bytes(8).unwrap();
    let refusal = budget.try_reserve_bytes(1).unwrap_err();
    let state = state(16_384);
    let source = source(&state, 1);
    let (mut block, _recording) = recorded_component_block(&state, source.header());
    block.reserve_ordinary_execution_outputs(&source).unwrap();
    let before = block.world.parameters.get().clone();
    let error = block
        .produce_ordinary_execution_outputs(&source, |producer| {
            producer.try_apply_network_success(0, |_, tx| {
                write_state(tx, 7);
                Err(tx.defer_execution(refusal.clone()).to_string())
            })?;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(*block.world.parameters.get(), before);
    assert!(exec_witness::snapshot_exec_witness().writes.is_empty());
    assert!(matches!(
        block.execution_output_plan,
        Some(ExecutionOutputPlanState::Poisoned)
    ));
    assert!(!source.has_results());
    let sealed: ExecutionOutputSealError<String> = error.into();
    let ExecutionOutputSealError::Deferred(sealed_owner) = sealed else {
        panic!("seal error must preserve the local owner");
    };
    assert_eq!(sealed_owner.allocation_refusal(), Some(&refusal));
    let owner = sealed_owner;
    drop(_recording);
    drop(block);
    drop(state);
    drop(budget);
    let Some(iroha_allocation::AllocationRefusal::Capacity { release, .. }) =
        owner.allocation_refusal()
    else {
        panic!("original release observation must survive rollback");
    };
    let mut release = release.clone().wait_for_release(&mut registration);
    let wakes = Arc::new(Wakes::default());
    let task_waker = Waker::from(Arc::clone(&wakes));
    let mut context = Context::from_waker(&task_waker);
    assert_eq!(Pin::new(&mut release).poll(&mut context), Poll::Pending);
    drop(occupied);
    assert_eq!(wakes.0.load(Ordering::SeqCst), 1);
    assert_eq!(Pin::new(&mut release).poll(&mut context), Poll::Ready(()));
}

#[test]
fn local_refusal_rolls_back_and_never_becomes_a_canonical_rejection() {
    let state = state(16_384);
    let source = source(&state, 1);
    let (mut block, _recording) = recorded_component_block(&state, source.header());
    block.reserve_ordinary_execution_outputs(&source).unwrap();
    let before = block.world.parameters.get().clone();
    let error = block
        .produce_ordinary_execution_outputs(&source, |producer| {
            producer.try_apply_network_success(0, |_, tx| {
                write_state(tx, 7);
                Err(tx
                    .defer_execution(ivm::error::ExecutionDeferral::AllocationUnavailable)
                    .to_string())
            })?;
            Ok(())
        })
        .unwrap_err();
    assert!(
        matches!(&(error), ExecutionOutputAttemptError::Deferred(owner) if owner.reason() == ivm::error::ExecutionDeferral::AllocationUnavailable && owner.phase().is_none() && owner.allocation_refusal().is_none() && owner.decode_refusal().is_none() && owner.verification_refusal().is_none())
    );
    assert_eq!(*block.world.parameters.get(), before);
    assert!(exec_witness::snapshot_exec_witness().writes.is_empty());
    assert!(matches!(
        block.execution_output_plan,
        Some(ExecutionOutputPlanState::Poisoned)
    ));
    #[cfg(feature = "zk-preverify")]
    {
        // Probe a diagnostic copy; the poisoned original stays immutable.
        let mut observed = block.zk_dedup.clone();
        assert!(observed.check_and_insert(&proof()));
    }
}

#[test]
fn unwind_rolls_back_side_channels_and_cannot_reopen_publication() {
    let state = state(16_384);
    let source = source(&state, 1);
    let (mut block, _recording) = recorded_component_block(&state, source.header());
    block.reserve_ordinary_execution_outputs(&source).unwrap();
    let before = block.world.parameters.get().clone();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = block.produce_ordinary_execution_outputs(&source, |producer| {
            producer.try_apply_network_success(0, |_, tx| {
                write_state(tx, 7);
                panic!("fixture interruption before output fit");
            })?;
            Ok(())
        });
    }));
    assert!(caught.is_err());
    assert_eq!(*block.world.parameters.get(), before);
    assert!(exec_witness::snapshot_exec_witness().writes.is_empty());
    assert!(matches!(
        block.execution_output_plan,
        Some(ExecutionOutputPlanState::Poisoned)
    ));
    #[cfg(feature = "zk-preverify")]
    {
        // Probe a diagnostic copy; the poisoned original stays immutable.
        let mut observed = block.zk_dedup.clone();
        assert!(observed.check_and_insert(&proof()));
    }
    assert!(matches!(
        block.commit().unwrap_err(),
        TransactionsBlockError::ExecutionOutputCapacity
    ));
}

#[test]
fn origin_substitution_and_real_rejection_refuse_before_state_application() {
    for case in 0..4 {
        let state = state(16_384);
        let source = source(&state, 1);
        let (mut block, _recording) = recorded_component_block(&state, source.header());
        block.reserve_ordinary_execution_outputs(&source).unwrap();
        let fragments = block.committed_fragment_count();
        assert!(
            block
                .produce_ordinary_execution_outputs(&source, |producer| {
                    producer.try_apply_network_success(0, |_, transaction| {
                        let mut actual = row(0, 0);
                        match case {
                            0 => actual.input_index = 1,
                            1 => transaction.tx_call_hash = Some(Hash::new(b"foreign call")),
                            2 => transaction.current_tx_hash = None,
                            _ => {
                                actual.result = ExecutionOutputV1::network_output_limit_rejection(0)
                                    .result()
                                    .baseline()
                                    .expect("baseline output limit")
                                    .clone()
                            }
                        }
                        Ok(actual)
                    })?;
                    Ok(())
                })
                .is_err()
        );
        assert_eq!(block.committed_fragment_count(), fragments);
        assert!(matches!(
            block.execution_output_plan,
            Some(ExecutionOutputPlanState::Poisoned)
        ));
    }
}

#[test]
fn invalid_skip_cannot_erase_network_obligation_even_if_error_is_ignored() {
    let state = state(16_384);
    let source = source(&state, 1);
    let (mut block, _recording) = recorded_component_block(&state, source.header());
    block.reserve_ordinary_execution_outputs(&source).unwrap();
    assert!(
        block
            .produce_ordinary_execution_outputs(&source, |producer| {
                assert!(
                    producer
                        .skip_uninvoked(ExecutionOutputPhase::Network, 1)
                        .is_err()
                );
                assert!(
                    producer
                        .try_apply_network_success(0, |_, _| panic!("poisoned producer"))
                        .is_err()
                );
                Ok(())
            })
            .is_err()
    );
    assert!(matches!(
        block.execution_output_plan,
        Some(ExecutionOutputPlanState::Poisoned)
    ));
}

// This fixture executes the real independent transfer ISI directly under the
// private transaction kernel. It does not claim signature/admission, fee,
// callback, full-wire or finalized-block execution qualification.
fn receipt_source(
    row_bytes: u64,
) -> (
    State,
    SignedBlock,
    iroha_data_model::asset::AssetId,
    iroha_data_model::asset::AssetId,
) {
    use iroha_data_model::{
        account::Account,
        asset::{Asset, AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
        domain::Domain,
        isi::{TransferAssetBatch, TransferAssetBatchEntry},
    };
    use iroha_model_base::domain::DomainId;
    use iroha_test_samples::BOB_ID;

    let domain = DomainId::try_new("output-receipts", "universal").unwrap();
    let definition =
        AssetDefinitionId::derive_from_components(domain.clone(), "coin".parse().unwrap());
    let source_asset = AssetId::new(definition.clone(), ALICE_ID.clone());
    let destination_asset = AssetId::new(definition.clone(), BOB_ID.clone());
    let world = World::with_assets(
        [Domain::new(domain).build(&ALICE_ID)],
        [
            Account::new(ALICE_ID.clone()).build(&ALICE_ID),
            Account::new(BOB_ID.clone()).build(&ALICE_ID),
        ],
        [AssetDefinition::numeric(
            definition.clone(),
            "output receipt coin",
            AssetBalancePolicy::Global,
            None,
        )
        .build(&ALICE_ID)],
        [Asset::new(source_asset.clone(), 10u32)],
        [],
    );
    let mut state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );

    let mut policy = ExecutionOutputPolicyV1::bootstrap();
    policy.max_output_bytes = row_bytes;
    policy.max_pipeline_triggers = 0;
    policy.max_time_invocations = 1;
    policy.validate().expect("finite receipt fixture policy");
    state
        .world
        .set_parameter_for_testing(Parameter::Block(BlockParameter::ExecutionOutput(policy)))
        .expect("valid fixture parameters");
    state
        .world
        .set_parameter_for_testing(Parameter::Block(BlockParameter::MaxTimeTriggerInvocations(
            NonZeroU32::MIN,
        )))
        .expect("valid fixture parameters");

    let state = authenticate_output_state(state);

    // A legal long leg identity makes actual receipts exceed the minimum
    // terminal ceiling without inventing an executed callback trace.
    let batch = TransferAssetBatch::independent(vec![
        TransferAssetBatchEntry::with_leg_id(
            "a".repeat(16_384),
            ALICE_ID.clone(),
            BOB_ID.clone(),
            definition.clone(),
            3u32,
        ),
        TransferAssetBatchEntry::with_leg_id(
            "insufficient",
            ALICE_ID.clone(),
            BOB_ID.clone(),
            definition,
            1000u32,
        ),
    ]);
    // These direct callbacks test receipt ownership under the original World root;
    // their lower kernel supplies neither native Network admission nor finality.
    let header = output_fixture_header(&state);
    let mut transaction = TransactionBuilder::new(
        state.network_id,
        ALICE_ID.clone(),
        FeePaymentIntent::authority(vec![], None),
    );
    transaction.set_creation_time(header.creation_time());
    let signed = transaction
        .with_instructions([batch])
        .sign(ALICE_KEYPAIR.private_key());
    let mut builder = BlockBuilder::new(header);
    builder.push_transaction(signed);
    let source = builder.build_with_signature(0, ALICE_KEYPAIR.private_key());
    (state, source, source_asset, destination_asset)
}

#[test]
fn real_independent_receipts_are_joined_before_exact_row_fit_and_rollback() {
    use iroha_data_model::{
        events::data::prelude::AssetBatchTransferLegStatus, transaction::Executable,
    };
    use iroha_primitives::numeric::Quantity;

    let mut exact = None::<ExecutionOutputV1>;
    // First obtain the actual successful row, then test its exact measured
    // boundary and one byte less on fresh independent State overlays.
    for case in 0..3 {
        let full_bytes = exact
            .as_ref()
            .map(|row| u64::try_from(norito::canonical_frame_len(row).unwrap()).unwrap());
        let limit = match case {
            0 => 65_536,
            1 => full_bytes.unwrap(),
            _ => full_bytes.unwrap() - 1,
        };
        let applies = case != 2;
        let (state, source, source_asset, destination_asset) = receipt_source(limit);
        let (mut block, _recording) = recorded_component_block(&state, source.header());
        block.reserve_ordinary_execution_outputs(&source).unwrap();
        let fragments = block.committed_fragment_count();
        let events = block.world.external_event_buf.len();
        let before_witness = exec_witness::snapshot_exec_witness();
        let mut actual_receipts = None;
        block
            .produce_ordinary_execution_outputs(&source, |producer| {
                assert_eq!(
                    producer.try_apply_network_success(0, |input, transaction| {
                        let TransactionEntrypoint::External(signed) = input else {
                            panic!("fixture is one external independent batch");
                        };
                        let Executable::Instructions(instructions) = signed.instructions() else {
                            panic!("fixture contains actual native instructions");
                        };
                        for instruction in instructions {
                            instruction
                                .clone()
                                .execute(signed.authority(), transaction)
                                .unwrap();
                        }
                        let key = input.execution_call_hash();
                        assert_eq!(transaction.pending_batch_transfer_outcomes.len(), 1);
                        let receipts = &transaction.pending_batch_transfer_outcomes[&key];
                        assert_eq!(receipts.len(), 2);
                        assert!(matches!(
                            receipts[0].status,
                            AssetBatchTransferLegStatus::Applied
                        ));
                        assert!(matches!(
                            receipts[1].status,
                            AssetBatchTransferLegStatus::Rejected(_)
                        ));
                        actual_receipts = Some(receipts.clone());
                        assert_eq!(
                            transaction.pending_transfer_transcript_count_for_testing(),
                            1
                        );
                        // The closure returns no receipts. Only the kernel may
                        // join its actual transaction-owned map before sizing.
                        let without_receipts = row(0, 0);
                        assert!(
                            u64::try_from(
                                norito::canonical_frame_len(&ExecutionOutputV1::Network(
                                    without_receipts.clone()
                                ))
                                .unwrap()
                            )
                            .unwrap()
                                < limit
                        );
                        Ok(without_receipts)
                    })?,
                    if applies {
                        NetworkSuccessDisposition::Applied
                    } else {
                        NetworkSuccessDisposition::OutputLimit
                    }
                );
                finish_empty_internal(producer)
            })
            .unwrap();
        let result = &retained(&block).rows[0];
        assert!(
            block.batch_transfer_outcomes.is_empty(),
            "receipts cannot remain for a second post-fit attachment"
        );
        if applies {
            assert_eq!(
                result.result().batch_transfer_outcomes(),
                actual_receipts.as_ref().unwrap()
            );
            assert_eq!(block.committed_fragment_count(), fragments + 1);
            assert_eq!(
                block.world.assets.get(&source_asset).unwrap().as_ref(),
                &Quantity::from(7u32)
            );
            assert_eq!(
                block.world.assets.get(&destination_asset).unwrap().as_ref(),
                &Quantity::from(3u32)
            );
            assert!(block.world.external_event_buf.len() > events);
            assert_eq!(block.fastpq_transcripts.len(), 1);
            assert_eq!(block.captured_fastpq_transcript_sources().unwrap().len(), 1);
            if let Some(expected) = &exact {
                assert_eq!(result, expected);
            } else {
                exact = Some(result.clone());
            }
        } else {
            assert_eq!(
                result,
                &ExecutionOutputV1::network_output_limit_rejection(0)
            );
            assert!(result.result().batch_transfer_outcomes().is_empty());
            assert_eq!(block.committed_fragment_count(), fragments);
            assert_eq!(
                block.world.assets.get(&source_asset).unwrap().as_ref(),
                &Quantity::from(10u32)
            );
            assert!(block.world.assets.get(&destination_asset).is_none());
            assert_eq!(block.world.external_event_buf.len(), events);
            assert!(block.fastpq_transcripts.is_empty());
            assert!(
                block
                    .captured_fastpq_transcript_sources()
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(exec_witness::snapshot_exec_witness(), before_witness);
        }
        assert_eq!(
            retained(&block).row_bytes,
            u64::try_from(norito::canonical_frame_len(result).unwrap()).unwrap()
        );
        drop(_recording);
        drop(block);
        assert_eq!(
            state
                .world
                .assets
                .view()
                .get(&source_asset)
                .unwrap()
                .as_ref(),
            &Quantity::from(10u32)
        );
        assert!(state.world.assets.view().get(&destination_asset).is_none());
    }
}

#[test]
fn unowned_callbacks_or_receipts_refuse_before_real_batch_application() {
    use iroha_data_model::{
        block::execution_output::InvocationCompletionV1,
        events::trigger_completed::{TriggerCompletedEvent, TriggerCompletedOutcome},
        transaction::Executable,
    };
    use iroha_primitives::numeric::Quantity;

    for case in 0..4 {
        let (state, source, source_asset, destination_asset) = receipt_source(65_536);
        let (mut block, _recording) = recorded_component_block(&state, source.header());
        block.reserve_ordinary_execution_outputs(&source).unwrap();
        let fragments = block.committed_fragment_count();
        let events = block.world.external_event_buf.len();
        assert!(
            block
                .produce_ordinary_execution_outputs(&source, |producer| {
                    producer.try_apply_network_success(0, |input, transaction| {
                        let TransactionEntrypoint::External(signed) = input else {
                            unreachable!()
                        };
                        let Executable::Instructions(instructions) = signed.instructions() else {
                            unreachable!()
                        };
                        for instruction in instructions {
                            instruction
                                .clone()
                                .execute(signed.authority(), transaction)
                                .unwrap();
                        }
                        let mut actual = row(0, 0);
                        let id = "unowned_callback".parse().unwrap();
                        match case {
                            0 => actual.completions.push(InvocationCompletionV1 {
                                callback_index: 0,
                                trigger_id: id,
                                outcome: TriggerCompletedOutcome::Success,
                            }),
                            1 => transaction.world.external_event_buf.push(
                                TriggerCompletedEvent::new(
                                    id,
                                    input.execution_call_hash(),
                                    0,
                                    TriggerCompletedOutcome::Success,
                                )
                                .into(),
                            ),
                            2 => actual.result.set_batch_transfer_outcomes(
                                transaction.pending_batch_transfer_outcomes
                                    [&input.execution_call_hash()]
                                    .clone(),
                            ),
                            _ => {
                                let receipts = transaction
                                    .pending_batch_transfer_outcomes
                                    .remove(&input.execution_call_hash())
                                    .unwrap();
                                transaction.pending_batch_transfer_outcomes.insert(
                                    HashOf::from_untyped_unchecked(Hash::new(
                                        b"foreign receipt call",
                                    )),
                                    receipts,
                                );
                            }
                        }
                        Ok(actual)
                    })?;
                    Ok(())
                })
                .is_err()
        );
        assert!(matches!(
            block.execution_output_plan,
            Some(ExecutionOutputPlanState::Poisoned)
        ));
        assert_eq!(
            block.world.assets.get(&source_asset).unwrap().as_ref(),
            &Quantity::from(10u32)
        );
        assert!(block.world.assets.get(&destination_asset).is_none());
        assert_eq!(block.world.external_event_buf.len(), events);
        assert_eq!(block.committed_fragment_count(), fragments);
        assert!(block.batch_transfer_outcomes.is_empty());
        assert!(block.fastpq_transcripts.is_empty());
        assert!(
            block
                .captured_fastpq_transcript_sources()
                .unwrap()
                .is_empty()
        );
        assert!(exec_witness::snapshot_exec_witness().writes.is_empty());
    }
}

#[path = "output_callback_tests.rs"]
mod callbacks;

#[path = "output_time_tests.rs"]
mod scheduled_time;

#[test]
fn completed_work_survives_healthy_output_overflow_and_bounds_the_next_overlay() {
    for oversized in [false, true] {
        let state = state(16_384);
        let source = source(&state, 1);
        let (mut block, _recording) = recorded_component_block(&state, source.header());
        block.zk.max_confidential_ops_per_block = 1;
        block.reserve_ordinary_execution_outputs(&source).unwrap();
        block
            .produce_ordinary_execution_outputs(&source, |producer| {
                let disposition = producer.try_apply_network_success(0, |_, transaction| {
                    // Exercise the real work-registration APIs; this is budget
                    // ownership coverage, not cryptographic verifier qualification.
                    transaction
                        .register_confidential_proof(13)
                        .map_err(|e| e.to_string())?;
                    transaction
                        .charge_trigger_work_gas(7, "completed test work")
                        .map_err(|e| e.to_string())?;
                    transaction.record_confidential_gas_delta(19);
                    write_state(transaction, 77);
                    Ok(row(0, if oversized { 32_768 } else { 0 }))
                })?;
                assert_eq!(
                    disposition,
                    if oversized {
                        NetworkSuccessDisposition::OutputLimit
                    } else {
                        NetworkSuccessDisposition::Applied
                    }
                );
                finish_empty_internal(producer)
            })
            .unwrap();
        assert_eq!(block.gas_used_in_block, 7);
        assert_eq!(block.zk_confidential_ops_in_block, 1);
        assert_eq!(block.zk_verify_calls_in_block, 1);
        assert_eq!(block.zk_proof_bytes_in_block, 13);
        assert_eq!(block.confidential_gas_used_in_block, 19);
        assert_eq!(
            block
                .world
                .parameters
                .get()
                .block()
                .max_transactions()
                .get()
                == 77,
            !oversized
        );
        let mut next = block.transaction();
        assert!(
            next.register_confidential_proof(1).is_err(),
            "completed work consumes the next overlay's shared budget even after business rollback"
        );
    }
}

#[path = "output_network_tests.rs"]
mod network;

#[test]
fn refused_output_apply_keeps_state_witness_and_auxiliary_rollback_armed() {
    for refusal in 0..3 {
        let state = state(16_384);
        let (mut block, _recording) = recorded_component_block(&state, source(&state, 1).header());
        let before = block.world.parameters.get().clone();
        let events = block.world.external_event_buf.len();
        let fragments = block.committed_fragment_count();
        let mut attempt = OutputTransaction::new(&mut block).unwrap();
        let tx = &mut attempt.transaction;
        write_state(tx, 7);
        let expected = match refusal {
            0 => {
                tx.callback_journal.record_failure();
                "transaction callback journal does not authorize application"
            }
            1 => {
                *tx.block_execution_output_plan = Some(ExecutionOutputPlanState::Poisoned);
                "transaction cannot apply in the current execution-output phase"
            }
            _ => {
                tx.arm_local_storage_refusal(StateStorageAdmissionError::World(
                    mv::storage::AdmittedStorageError::Allocation(
                        iroha_allocation::AllocationRefusal::DemandOverflow,
                    ),
                ));
                "transaction local State storage admission was refused"
            }
        };
        assert_eq!(attempt.apply(), Err(expected.into()));
        assert_eq!(*block.world.parameters.get(), before);
        assert_eq!(block.world.external_event_buf.len(), events);
        assert_eq!(block.committed_fragment_count(), fragments);
        assert!(matches!(
            block.execution_output_plan,
            Some(ExecutionOutputPlanState::Poisoned)
        ));
        let snapshot = crate::exec_witness::snapshot_exec_witness();
        assert!(snapshot.reads.is_empty());
        assert!(snapshot.writes.is_empty());
        #[cfg(feature = "zk-preverify")]
        {
            // Probe a diagnostic copy; the poisoned original stays immutable.
            let mut observed = block.zk_dedup.clone();
            assert!(observed.check_and_insert(&proof()));
        }
    }
}

#[test]
fn poisoned_carrier_refuses_consensus_world_application() {
    let state = state(16_384);
    let (mut block, _recording) = recorded_component_block(&state, source(&state, 1).header());
    let before = block.world.parameters.get().clone();
    let fragments = block.committed_fragment_count();
    let mut tx = block.transaction();
    tx.world
        .set_parameter_for_testing(Parameter::Block(BlockParameter::MaxTransactions(
            NonZeroU64::new(7).unwrap(),
        )))
        .expect("valid fixture parameters");
    *tx.block_execution_output_plan = Some(ExecutionOutputPlanState::Poisoned);
    tx.apply_consensus_effects();
    assert_eq!(*block.world.parameters.get(), before);
    assert_eq!(block.committed_fragment_count(), fragments);
    assert!(matches!(
        block.execution_output_plan,
        Some(ExecutionOutputPlanState::Poisoned)
    ));
}

#[path = "output_sccp_forgery_tests.rs"]
mod sccp_forgery;
