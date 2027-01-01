//! Actual all-phase execution and consuming output attachment controls.
//! Successful attachment intentionally retains the unfinished publication gate.

use super::*;
use crate::state::{ExecutionOutputSealError, ExecutionOutputSealMetadata};
use iroha_data_model::events::{
    pipeline::{BlockEventFilter, BlockStatus},
    time::{ExecutionTime, TimeEventFilter},
};

#[derive(norito::NoritoSchema, norito::codec::Decode, norito::codec::Encode)]
#[norito_schema(name = "iroha_core::state::output_seal_tests::AlteredProposal")]
struct AlteredProposal {
    signatures: iroha_data_model::block::BlockSignatures,
    payload: iroha_data_model::block::BlockPayload,
    result: Option<iroha_data_model::block::BlockResult>,
    commit_certificate: Option<iroha_data_model::block::CommitCertificate>,
}

#[test]
fn altered_auxiliary_body_cannot_enter_finalizer_with_the_original_header() {
    use norito::codec::{DecodeAll, Encode};
    let (state, mut source) = seal_fixture();
    let (mut block, _recording) = recorded_network_block(&state, &source);
    run(&mut block, &source);
    let before = source.header();
    let mut raw = AlteredProposal::decode_all(&mut source.encode().as_slice()).unwrap();
    raw.payload.execution_context = Some(
        iroha_data_model::block::BlockExecutionContextBundle::new(Vec::new()),
    );
    source = SignedBlock::decode_all(&mut raw.encode().as_slice()).unwrap();
    assert_eq!(source.header(), before);
    assert!(source.validate_proposal_commitments().is_err());
    let result = block.seal_execution_outputs::<String>(&mut source, |_, _, _| {
        panic!("unauthenticated auxiliary body entered finalizer")
    });
    assert!(matches!(result, Err(ExecutionOutputSealError::Owner(_))));
    assert!(!source.has_results());
    assert!(matches!(
        block.execution_output_plan,
        Some(ExecutionOutputPlanState::Poisoned)
    ));
}

#[test]
fn unowned_receipt_accumulator_refuses_before_and_after_finalizer() {
    for after in [false, true] {
        let (state, mut source) = seal_fixture();
        let (mut block, _recording) = recorded_network_block(&state, &source);
        run(&mut block, &source);
        let foreign = HashOf::from_untyped_unchecked(Hash::new(b"unowned receipt accumulator"));
        if !after {
            block.batch_transfer_outcomes.insert(foreign, Vec::new());
        }
        let mut called = false;
        let result = block.seal_execution_outputs(&mut source, |state, source, routes| {
            called = true;
            assert!(after, "unowned prefix receipts reached finalizer");
            state.batch_transfer_outcomes.insert(foreign, Vec::new());
            metadata(state, source, routes)
        });
        assert_eq!(called, after);
        assert!(
            matches!(result, Err(ExecutionOutputSealError::Owner(error)) if error.contains("unowned business receipts"))
        );
        assert!(!source.has_results());
        assert!(matches!(
            block.execution_output_plan,
            Some(ExecutionOutputPlanState::Poisoned)
        ));
    }
}

// Keep the large fixture State out of caller frames containing execution overlays.
#[inline(never)]
fn seal_fixture() -> (Box<State>, SignedBlock) {
    let state = Box::new(fixture(65_536, None));
    {
        let mut parameters = crate::state::parameter_cell_block_for_testing(&state.world)
            .expect("fund original parameter Cell acquisition");
        let mut policy = parameters.get().block().execution_output();
        policy.max_pipeline_triggers = 1;
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            Parameter::Block(BlockParameter::ExecutionOutput(policy)),
            state.world.sccp_committee_generations.allocation_budget(),
        )
        .expect("valid fixture parameters");
        parameters.commit();
    }
    let write = |key: &str| {
        vec![InstructionBox::from(SetKeyValue::account(
            ALICE_ID.clone(),
            key.parse().unwrap(),
            Json::new(1),
        ))]
    };
    {
        let (mut setup, _setup_recording) = output_fixture_setup(&state);
        let mut tx = setup.transaction_for_callback_testing();
        for trigger in [
            Trigger::new(
                "seal_pipeline".parse().unwrap(),
                Action::new(
                    write("pipeline"),
                    Repeats::Exactly(1),
                    ALICE_ID.clone(),
                    BlockEventFilter::new().for_status(BlockStatus::Approved),
                )
                .unwrap(),
            ),
            Trigger::new(
                "seal_time".parse().unwrap(),
                Action::new(
                    write("time"),
                    Repeats::Exactly(1),
                    ALICE_ID.clone(),
                    TimeEventFilter::new(ExecutionTime::PreCommit),
                )
                .unwrap(),
            ),
        ] {
            Register::trigger(trigger)
                .execute(&ALICE_ID, &mut tx)
                .unwrap();
        }
        tx.apply();
        setup.commit_world_overlay_for_testing().unwrap();
    }
    let source = carrier(
        &state,
        vec![input(
            &state,
            write("network"),
            FeePaymentIntent::authority(vec![], None),
            false,
        )],
    );
    (state, source)
}

fn run(block: &mut StateBlock<'_>, source: &SignedBlock) {
    block.reserve_ordinary_execution_outputs(source).unwrap();
    block.execute_ordinary_output_plan(source, None).unwrap();
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "The fixture implements the production fallible callback contract"
)]
pub(super) fn metadata(
    block: &mut StateBlock<'_>,
    source: &SignedBlock,
    routes: &[crate::queue::RoutingDecision],
) -> Result<ExecutionOutputSealMetadata, String> {
    assert_eq!(routes.len(), 1);
    Ok(ExecutionOutputSealMetadata {
        sccp_finality_header: iroha_data_model::sumeragi_finality::SccpFinalityHeaderV1::inactive(
            *block.network_id().as_bytes(),
            source.header().height().get(),
            source.header().creation_time_ms,
        )
        .expect("nonzero fixture height"),
        committed_fragment_count: u64::try_from(block.committed_fragment_count()).unwrap(),
    })
}

#[test]
fn ordinary_attachment_reuse_still_rejects_a_later_signature_on_the_same_proposal() {
    let (state, mut source) = seal_fixture();
    let (mut block, _recording) = recorded_network_block(&state, &source);
    block
        .execute_and_seal_ordinary_outputs(&mut source, None, metadata)
        .unwrap();
    block.verified_execution_output(&source).unwrap();

    let mut changed = source.clone();
    changed.sign(iroha_test_samples::BOB_KEYPAIR.private_key(), 5);
    assert_eq!(changed.hash(), source.hash());
    assert_ne!(
        changed.executed_block_wire_identity().unwrap(),
        source.executed_block_wire_identity().unwrap()
    );
    assert!(
        block
            .verified_execution_output(&changed)
            .map(drop)
            .unwrap_err()
            .contains("attachment changed")
    );
    block.verified_execution_output(&source).unwrap();
}

/// The repeated output check runs beside the event root, or after the whole seal
/// in a codec scope. In both places it must refuse a World changed after the
/// output seal, with the error of the direct check.
#[test]
fn original_seal_still_refuses_a_world_changed_after_the_output_seal() {
    use iroha_data_model::events::time::{TimeEvent, TimeInterval};
    let limits = || norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64);
    for workers in [1, 2] {
        let (mut state, mut source) = seal_fixture();
        state.edit_pipeline_for_testing(|pipeline| pipeline.workers = workers);
        let (mut block, _recording) = recorded_network_block(&state, &source);
        block
            .execute_and_seal_ordinary_outputs(&mut source, None, metadata)
            .unwrap();
        // Ordinary code cannot reach a sealed World. Change it below that guard.
        // Process events are no World value, so these only occupy the workers.
        block
            .fields
            .as_mut()
            .unwrap()
            .world
            .external_event_buf
            .extend((0..2049).map(|since_ms| {
                iroha_data_model::events::EventBox::Time(TimeEvent::new(TimeInterval {
                    since_ms,
                    length_ms: 1,
                }))
            }));
        let sealed = |block: &mut StateBlock<'_>| {
            drop(block.world_cut_capture.take());
            block
                .seal_original_execution(|overlay| {
                    overlay.verified_execution_output(&source).map(drop)
                })
                .unwrap()
                .1
        };
        sealed(&mut block).unwrap();
        norito::with_decode_limits_scope(limits(), || sealed(&mut block)).unwrap();

        let world = &mut block.fields.as_mut().unwrap().world;
        world
            .smart_contract_state
            .insert("altered/after-seal".parse().unwrap(), vec![1]);
        let error = "World values changed after the execution output seal";
        let direct = block.verified_execution_output(&source).map(drop);
        assert_eq!(direct.unwrap_err(), error);
        assert_eq!(sealed(&mut block).unwrap_err(), error);
        let metered = norito::with_decode_limits_scope(limits(), || sealed(&mut block));
        assert_eq!(metered.unwrap_err(), error);
    }
}

fn commitment_context() -> (
    iroha_data_model::block::consensus::ExecWitness,
    crate::sumeragi::commitment::WorldStateTransition,
) {
    use crate::sumeragi::commitment::WorldStateTransition;
    let witness = iroha_data_model::block::consensus::ExecWitness {
        reads: Vec::new(),
        writes: Vec::new(),
        fastpq_transcripts: Vec::new(),
        fastpq_batches: Vec::new(),
    };
    let transition = WorldStateTransition {
        parent_world_state_root: Hash::new(b"parent").into(),
        world_state_root: Hash::new(b"post").into(),
        event_commitment: None,
    };
    (witness, transition)
}

#[test]
fn standalone_execution_commitment_preserves_metered_input_work() {
    use crate::execution_output_test_support::{
        structural_network_outputs, structural_output_limits,
    };
    use crate::sumeragi::commitment::execution_commitment;

    let state = state(16_384);
    let (witness, transition) = commitment_context();
    for count in [0_u32, 1, 3, 4] {
        let mut source = sealed_input_block(&state, count);
        let inputs: Vec<_> = source.network_input_hashes().collect();
        let outputs =
            structural_network_outputs(&source, &inputs, vec![Ok(Vec::new()); inputs.len()]);
        source
            .set_execution_outputs(
                outputs,
                0,
                std::collections::BTreeMap::new(),
                Vec::new(),
                iroha_data_model::nexus::AxtPolicySnapshot::default(),
                std::collections::BTreeSet::new(),
                &structural_output_limits(),
            )
            .unwrap();
        let read = || {
            execution_commitment(&witness, &source, &transition)
                .unwrap()
                .transaction_input_commitment
        };
        let rebuilt = source.network_input_merkle_tree().commitment();
        assert_eq!(read(), rebuilt);
        // Empty witnesses do no codec work. These three traversals account
        // for every byte and operation charged before the optimization.
        let original = measured_encode_work(|| {
            source.validate_output_merkle_cache().unwrap();
            source.canonical_wire_identity().unwrap();
            source.network_input_merkle_commitment()
        });
        assert_eq!(original.0, rebuilt);
        assert_eq!(measured_encode_work(read), original);
    }
}

#[test]
fn sealed_commitment_reuses_only_the_exact_uncertified_unmetered_attachment() {
    use crate::sumeragi::commitment::{
        CommitmentError, execution_commitment, sealed_execution_commitment,
    };
    use norito::core::{
        EncodeWorkBudget, EncodeWorkLimits, with_cumulative_encode_work,
        write_canonical_payload_bounded,
    };

    let (state, mut source) = seal_fixture();
    let (mut block, _recording) = recorded_network_block(&state, &source);
    block
        .execute_and_seal_ordinary_outputs(&mut source, None, metadata)
        .unwrap();
    let verified = block.verified_execution_output(&source).unwrap();
    assert!(std::ptr::eq(verified.block(), &source));
    assert_eq!(
        verified.reusable_wire_identity(),
        Some(source.canonical_wire_identity().unwrap())
    );
    let (witness, transition) = commitment_context();
    let expected = execution_commitment(&witness, &source, &transition).unwrap();
    let rebuilt = source.network_input_merkle_tree().commitment();
    assert!(rebuilt.is_some());
    assert_eq!(expected.transaction_input_commitment, rebuilt);
    assert_eq!(
        sealed_execution_commitment(&witness, &verified, &transition).unwrap(),
        expected
    );

    // Enter a real bounded frame. A cumulative budget alone only accounts for
    // work inside such a frame. Compare both charges with a fresh traversal.
    #[derive(norito::NoritoSchema, norito::codec::Encode)]
    #[norito_schema(name = "iroha_core::state::output_seal_tests::Meter")]
    struct Meter(u32);
    let run = |reuse: bool| {
        let mut budget = EncodeWorkBudget::new(usize::MAX, usize::MAX);
        let limits = EncodeWorkLimits {
            max_frame_bytes: 4096,
            max_byte_visits: usize::MAX,
            max_operations: usize::MAX,
            max_depth: 256,
        };
        with_cumulative_encode_work(&mut budget, || {
            write_canonical_payload_bounded::<Meter, _, _, _>(
                &Meter(1),
                &mut std::io::sink(),
                limits,
                |_, _| {
                    assert!(verified.reusable_wire_identity().is_none());
                    let result = if reuse {
                        sealed_execution_commitment(&witness, &verified, &transition)
                    } else {
                        execution_commitment(&witness, &source, &transition)
                    };
                    assert_eq!(result.unwrap(), expected);
                    Ok(())
                },
            )
        })
        .unwrap()
        .unwrap();
        (
            budget.remaining_byte_visits(),
            budget.remaining_operations(),
        )
    };
    let reference = run(false);
    assert!(reference.0 < usize::MAX);
    assert_eq!(run(true), reference);
    norito::with_decode_limits_scope(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64),
        || {
            assert!(verified.reusable_wire_identity().is_none());
        },
    );
    let certified = source.clone().with_commit_certificate(Some(
        iroha_data_model::block::CommitCertificate::from_untrusted_parts(
            vec![1],
            vec![2],
            vec![3],
            vec![4],
        ),
    ));
    let certified = block.verified_execution_output(&certified).unwrap();
    assert!(certified.reusable_wire_identity().is_none());
    assert!(matches!(
        sealed_execution_commitment(&witness, &certified, &transition),
        Err(CommitmentError::CertifiedBlock)
    ));
}

#[test]
fn a_stale_proposal_commitment_cannot_supply_a_verified_output() {
    use crate::sumeragi::commitment::{CommitmentError, execution_commitment};
    use norito::codec::{DecodeAll, Encode};

    let (state, mut source) = seal_fixture();
    let (mut block, _recording) = recorded_network_block(&state, &source);
    block
        .execute_and_seal_ordinary_outputs(&mut source, None, metadata)
        .unwrap();
    let mut fields = AlteredProposal::decode_all(&mut source.encode().as_slice()).unwrap();
    let original = std::mem::replace(
        &mut fields.payload.external_entrypoints[0],
        input(
            &state,
            vec![InstructionBox::from(Log::new(
                Level::INFO,
                "changed".into(),
            ))],
            FeePaymentIntent::authority(vec![], None),
            false,
        ),
    );
    let stale = SignedBlock::decode_all(&mut fields.encode().as_slice()).unwrap();
    assert_eq!(stale.header(), source.header());
    assert_ne!(
        stale.network_input_merkle_commitment(),
        source.network_input_merkle_commitment()
    );
    assert!(block.verified_execution_output(&stale).is_err());
    let (witness, transition) = commitment_context();
    assert!(matches!(
        execution_commitment(&witness, &stale, &transition),
        Err(CommitmentError::InvalidOutputs(_))
    ));

    fields.payload.external_entrypoints[0] = original;
    fields.payload.execution_context = Some(
        iroha_data_model::block::BlockExecutionContextBundle::new(Vec::new()),
    );
    let stale = SignedBlock::decode_all(&mut fields.encode().as_slice()).unwrap();
    assert!(stale.has_results());
    assert_eq!(stale.header(), source.header());
    assert!(stale.validate_output_merkle_cache().is_err());
    assert!(block.verified_execution_output(&stale).is_err());
    assert!(block.verified_execution_output(&source).is_ok());
}

#[test]
fn actual_three_phase_seal_keeps_proposal_and_exact_wire_and_blocks_publication() {
    let (state, mut source) = seal_fixture();
    let header = source.header();
    let signatures = source.signatures().cloned().collect::<Vec<_>>();
    let (mut block, _recording) = recorded_network_block(&state, &source);
    run(&mut block, &source);
    assert!(block.verified_execution_output(&source).is_err());
    let expected_x = iroha_data_model::sumeragi_finality::SccpFinalityHeaderV1::inactive(
        *block.network_id().as_bytes(),
        header.height().get(),
        header.creation_time_ms,
    )
    .unwrap();
    let rows = retained(&block).rows.clone();
    assert_eq!(rows.len(), 3);
    assert!(matches!(
        &rows[..],
        [
            ExecutionOutputV1::Network(_),
            ExecutionOutputV1::Pipeline(_),
            ExecutionOutputV1::Time(_)
        ]
    ));
    block.seal_execution_outputs(&mut source, metadata).unwrap();
    assert_eq!(source.header(), header);
    assert_eq!(
        block.verified_execution_output(&source).unwrap().header(),
        expected_x
    );
    assert_eq!(source.signatures().cloned().collect::<Vec<_>>(), signatures);
    assert_eq!(source.execution_outputs(), rows);
    assert_eq!(
        block
            .verified_fastpq_source_inventory_for_capture()
            .unwrap()
            .entries()
            .len(),
        3
    );
    block.verified_execution_output(&source).unwrap();
    let original_x = block.verified_execution_output(&source).unwrap().header();
    assert_eq!(original_x.network_id(), *block.network_id().as_bytes());
    assert_eq!(original_x.height(), source.header().height().get());
    assert_eq!(original_x.timestamp_ms(), source.header().creation_time_ms);
    assert!(!original_x.is_active());
    for key in ["network", "pipeline", "time"] {
        assert_eq!(
            block.world.account(&ALICE_ID).unwrap().metadata().get(key),
            Some(&Json::new(1))
        );
    }
    assert!(matches!(
        block.commit().unwrap_err(),
        TransactionsBlockError::ExecutionOutputCapacity
    ));
}

#[test]
fn foreign_finality_header_cannot_replace_original_output_coordinates() {
    for changed in 0..3 {
        let (state, mut source) = seal_fixture();
        let (mut block, _recording) = recorded_network_block(&state, &source);
        assert!(block.verified_execution_output(&source).is_err());
        run(&mut block, &source);
        let result = block.seal_execution_outputs(&mut source, |state, source, routes| {
            let mut exact = metadata(state, source, routes)?;
            let mut network = exact.sccp_finality_header.network_id();
            let mut height = exact.sccp_finality_header.height();
            let mut timestamp = exact.sccp_finality_header.timestamp_ms();
            match changed {
                0 => network[0] ^= 1,
                1 => height += 1,
                _ => timestamp += 1,
            }
            exact.sccp_finality_header =
                iroha_data_model::sumeragi_finality::SccpFinalityHeaderV1::inactive(
                    network, height, timestamp,
                )
                .unwrap();
            Ok::<_, String>(exact)
        });
        assert!(
            matches!(result, Err(ExecutionOutputSealError::Owner(reason)) if reason.contains("SCCP finality header"))
        );
        assert!(block.verified_execution_output(&source).is_err());
        assert!(!source.has_results());
        assert!(matches!(
            block.execution_output_plan,
            Some(ExecutionOutputPlanState::Poisoned)
        ));
    }
}

#[test]
fn repeated_execution_or_seal_cannot_reapply_actual_effects() {
    let (state, mut source) = seal_fixture();
    let (mut block, _recording) = recorded_network_block(&state, &source);
    run(&mut block, &source);
    let fragments = block.committed_fragment_count();
    assert!(block.execute_ordinary_output_plan(&source, None).is_err());
    assert_eq!(block.committed_fragment_count(), fragments);
    block.seal_execution_outputs(&mut source, metadata).unwrap();
    assert!(block.seal_execution_outputs(&mut source, metadata).is_err());
    assert!(matches!(
        block.execution_output_plan,
        Some(ExecutionOutputPlanState::Poisoned)
    ));
    assert_eq!(block.committed_fragment_count(), fragments);
}

#[test]
fn foreign_proposal_and_partial_mock_sources_cannot_enter_the_finalizer() {
    for partial in [false, true] {
        let (state, mut source) = seal_fixture();
        let (mut block, _recording) = recorded_network_block(&state, &source);
        block.reserve_ordinary_execution_outputs(&source).unwrap();
        if partial {
            block
                .produce_ordinary_execution_outputs(&source, |producer| {
                    producer.execute_network_sources(None)?;
                    // Fixture-only skipping resolves budget slots but never owns actual invocations.
                    producer.skip_uninvoked(ExecutionOutputPhase::Pipeline, 2)?;
                    producer
                        .skip_uninvoked(ExecutionOutputPhase::Time, 1)
                        .map_err(Into::into)
                })
                .unwrap();
        } else {
            block.execute_ordinary_output_plan(&source, None).unwrap();
            source = carrier(
                &state,
                vec![input(
                    &state,
                    vec![Log::new(Level::INFO, "foreign".to_owned()).into()],
                    FeePaymentIntent::authority(vec![], None),
                    false,
                )],
            );
        }
        let result = block.seal_execution_outputs::<String>(&mut source, |_, _, _| {
            panic!("foreign/partial source entered finalizer")
        });
        assert!(result.is_err());
        assert!(matches!(
            block.execution_output_plan,
            Some(ExecutionOutputPlanState::Poisoned)
        ));
    }
}

#[test]
fn combined_driver_owns_actual_phases_and_finalizer_once() {
    let (state, mut source) = seal_fixture();
    let (mut block, _recording) = recorded_network_block(&state, &source);
    let mut calls = 0;
    block
        .execute_and_seal_ordinary_outputs(&mut source, None, |state, source, routes| {
            calls += 1;
            metadata(state, source, routes)
        })
        .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(source.execution_outputs().len(), 3);
    let expected = iroha_data_model::nexus::axt_ordered_transaction_set_digest_v1(
        source.external_entrypoints_slice(),
    )
    .unwrap();
    assert_eq!(block.fastpq_tx_set_hash, Some(expected.into()));
    block.verified_execution_output(&source).unwrap();
    let fragments = block.committed_fragment_count();
    assert!(
        block
            .execute_and_seal_ordinary_outputs::<String>(&mut source, None, |_, _, _| panic!(
                "repeated finalizer"
            ))
            .is_err()
    );
    assert_eq!(block.committed_fragment_count(), fragments);
    assert!(matches!(
        block.commit().unwrap_err(),
        TransactionsBlockError::ExecutionOutputCapacity
    ));
}

#[test]
fn finalizer_error_and_unwind_poison_the_consumed_owner() {
    for unwind in [false, true] {
        let (state, mut source) = seal_fixture();
        let (mut block, _recording) = recorded_network_block(&state, &source);
        run(&mut block, &source);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            block.seal_execution_outputs(&mut source, |_, _, _| {
                assert!(!unwind, "crash cut inside finalizer");
                Err(17_u8)
            })
        }));
        if unwind {
            assert!(result.is_err());
        } else {
            assert!(matches!(
                result.unwrap(),
                Err(ExecutionOutputSealError::Finalizer(17))
            ));
        }
        assert!(!source.has_results());
        assert!(matches!(
            block.execution_output_plan,
            Some(ExecutionOutputPlanState::Poisoned)
        ));
        assert!(matches!(
            block.commit().unwrap_err(),
            TransactionsBlockError::ExecutionOutputCapacity
        ));
    }
}

#[test]
fn finalizer_must_account_for_every_applied_fragment() {
    let (state, mut source) = seal_fixture();
    let (mut block, _recording) = recorded_network_block(&state, &source);
    run(&mut block, &source);
    let result = block.seal_execution_outputs(&mut source, |state, source, routes| {
        let before = metadata(state, source, routes)?;
        let mut transaction = state.transaction();
        SetKeyValue::account(
            ALICE_ID.clone(),
            "late_finalizer".parse().unwrap(),
            Json::new(1),
        )
        .execute(&ALICE_ID, &mut transaction)
        .unwrap();
        transaction.apply();
        Ok::<_, String>(before)
    });
    assert!(
        matches!(result, Err(ExecutionOutputSealError::Owner(error)) if error.contains("every applied fragment"))
    );
    assert!(!source.has_results());
    assert!(matches!(
        block.execution_output_plan,
        Some(ExecutionOutputPlanState::Poisoned)
    ));
}

#[test]
fn changed_signature_invalidates_exact_attachment_without_changing_proposal() {
    let (state, mut source) = seal_fixture();
    let (mut block, _recording) = recorded_network_block(&state, &source);
    run(&mut block, &source);
    block.seal_execution_outputs(&mut source, metadata).unwrap();
    let proposal = source.hash();
    source
        .add_signature(iroha_data_model::block::BlockSignature::new(
            1,
            iroha_crypto::SignatureOf::new(ALICE_KEYPAIR.private_key(), &source.header()),
        ))
        .unwrap();
    assert_eq!(source.hash(), proposal);
    assert!(block.verified_execution_output(&source).is_err());
    assert!(block.verified_execution_output(&source).is_err());
}

#[test]
fn state_transaction_cannot_acquire_after_output_seal() {
    for consensus_only in [false, true] {
        let (state, mut source) = seal_fixture();
        let (mut block, _recording) = recorded_network_block(&state, &source);
        run(&mut block, &source);
        block.seal_execution_outputs(&mut source, metadata).unwrap();
        let fragments = block.committed_fragment_count();
        let refusal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if consensus_only {
                drop(block.consensus_effects_transaction());
            } else {
                drop(block.try_transaction());
            }
        }));
        assert!(refusal.is_err());
        assert!(
            block
                .world
                .account(&ALICE_ID)
                .unwrap()
                .metadata()
                .get("after_seal")
                .is_none()
        );
        assert_eq!(block.committed_fragment_count(), fragments);
        block.verified_execution_output(&source).unwrap();
        assert!(matches!(
            block.commit().unwrap_err(),
            TransactionsBlockError::ExecutionOutputCapacity
        ));
    }
}

#[test]
fn actual_seal_binds_finalizer_world_values_and_refuses_late_durable_changes() {
    let (state, mut source) = seal_fixture();
    let (mut block, _recording) = recorded_network_block(&state, &source);
    run(&mut block, &source);
    let key: iroha_model_base::state_path::StatePath = "seal/finalizer".parse().unwrap();
    block
        .seal_execution_outputs(&mut source, |state, source, routes| {
            // Direct deterministic finalizer effects belong to the sealed World delta.
            state
                .world
                .smart_contract_state
                .insert(key.clone(), vec![1]);
            metadata(state, source, routes)
        })
        .unwrap();
    block.verified_execution_output(&source).unwrap();
    let wire = source.encode_wire().unwrap();
    let refusal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        block
            .world
            .smart_contract_state
            .insert(key.clone(), vec![2]);
    }));
    assert!(refusal.is_err());
    assert_eq!(block.world.smart_contract_state.get(&key), Some(&vec![1]));
    assert_eq!(source.encode_wire().unwrap(), wire);
    block.verified_execution_output(&source).unwrap();
    assert!(matches!(
        block.commit().unwrap_err(),
        TransactionsBlockError::ExecutionOutputCapacity
    ));
}

#[test]
fn seal_retains_preseal_noop_and_rollback_values_and_refuses_postseal_touches() {
    let (state, mut source) = seal_fixture();
    let (mut block, _recording) = recorded_network_block(&state, &source);
    run(&mut block, &source);
    let original = block.world.net_state_delta().unwrap();
    block
        .world
        .smart_contract_state
        .remove("seal/missing".parse().unwrap());
    {
        let mut tx = block.world.smart_contract_state.transaction();
        tx.insert("seal/aborted".parse().unwrap(), vec![1]);
    }
    assert_eq!(block.world.net_state_delta().unwrap(), original);
    block.seal_execution_outputs(&mut source, metadata).unwrap();
    block.verified_execution_output(&source).unwrap();
    for noop in [true, false] {
        let refusal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if noop {
                block
                    .world
                    .smart_contract_state
                    .remove("seal/missing".parse().unwrap());
            } else {
                let before = *block.world.soradns_last_publish_ms.get();
                *block.world.soradns_last_publish_ms.get_mut() = match before {
                    None => Some(1),
                    Some(_) => None,
                };
            }
        }));
        assert!(refusal.is_err());
        block.verified_execution_output(&source).unwrap();
    }
    assert!(matches!(
        block.commit().unwrap_err(),
        TransactionsBlockError::ExecutionOutputCapacity
    ));
}

#[test]
fn sccp_header_requires_original_completed_seal_and_rejects_later_world_changes() {
    let (state, mut source) = seal_fixture();
    let (mut block, _recording) = recorded_network_block(&state, &source);
    let expected =
        iroha_data_model::sumeragi_finality::certified_result::SccpFinalityHeaderV1::inactive(
            *state.network_id.as_bytes(),
            source.header().height().get(),
            source.header().creation_time_ms,
        )
        .unwrap();
    assert!(block.verified_execution_output(&source).is_err());
    run(&mut block, &source);
    assert!(block.verified_execution_output(&source).is_err());
    block.seal_execution_outputs(&mut source, metadata).unwrap();
    assert_eq!(
        block.verified_execution_output(&source).unwrap().header(),
        expected
    );
    let refusal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        *block.world.sccp_degraded_run.get_mut() = 1;
    }));
    assert!(refusal.is_err());
    assert_eq!(
        block.verified_execution_output(&source).unwrap().header(),
        expected
    );
}

#[test]
fn sealed_original_output_refuses_direct_mutation_before_and_after_witness_capture() {
    for capture in [false, true] {
        let (state, mut source) = seal_fixture();
        let (mut block, _recording) = recorded_network_block(&state, &source);
        run(&mut block, &source);
        block.seal_execution_outputs(&mut source, metadata).unwrap();
        if capture {
            block.capture_exec_witness().unwrap();
        }
        let original = std::ptr::from_ref(block.fields.as_ref().unwrap());
        let delta = block.world.net_state_delta().unwrap();
        let wire = source.encode_wire().unwrap();
        let fragments = block.committed_fragment_count();
        let key = "seal/substitution".parse().unwrap();
        let refusal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            block.world.smart_contract_state.insert(key, vec![1]);
        }));
        assert!(
            refusal.is_err(),
            "a sealed original cut must refuse mutable access"
        );
        assert_eq!(std::ptr::from_ref(block.fields.as_ref().unwrap()), original);
        assert_eq!(block.world.net_state_delta().unwrap(), delta);
        assert_eq!(source.encode_wire().unwrap(), wire);
        assert_eq!(block.committed_fragment_count(), fragments);
        block.verified_execution_output(&source).unwrap();
        if capture {
            let witness = block
                .take_exec_witness()
                .expect("original captured witness remains");
            block
                .verify_captured_execution_witness(&source, &witness)
                .unwrap();
        }
        assert!(matches!(
            block.commit().unwrap_err(),
            TransactionsBlockError::ExecutionOutputCapacity
        ));
    }
}

#[test]
fn the_seal_commits_governance_start_rows_ahead_of_every_execution_row() {
    use iroha_data_model::{
        block::output_budget::{GovernanceStartItemCeilingV1, GovernanceStartOutputBudgetV1},
        governance::{
            GovernanceAnchorV1,
            anonymous_ballot::{
                BallotScopeV1, CastingClockEstablishedV1, GovernanceBlockStartEventV1,
                GovernanceBlockStartOutputV1, GovernanceOutputAnchorV1, NativeSlotAdvancedV1,
            },
        },
    };

    let (state, mut source) = seal_fixture();
    let (mut block, _recording) = recorded_network_block(&state, &source);
    let (height, timestamp_ms) = (
        source.header().height().get(),
        source.header().creation_time_ms,
    );
    // The block-start pass of a root that installs the anonymous family left a casting
    // clock and one positioned receipt.
    let mut partition = GovernanceStartOutputBudgetV1::new();
    partition
        .admit_prelude(GovernanceBlockStartOutputV1 {
            anchor: GovernanceOutputAnchorV1::CastingClockPrelude {
                height,
                timestamp_ms,
            },
            event: GovernanceBlockStartEventV1::CastingClockEstablished(
                CastingClockEstablishedV1 {
                    scope: BallotScopeV1::new([0x07; 64]),
                    casting_window_ms: 1_000,
                    closing_ms: timestamp_ms + 1_000,
                },
            ),
        })
        .unwrap();
    partition.close_prelude();
    partition
        .admit_item(
            GovernanceStartItemCeilingV1::Receipt,
            vec![GovernanceBlockStartOutputV1 {
                anchor: GovernanceOutputAnchorV1::Pass(GovernanceAnchorV1 {
                    height,
                    position: 0,
                    timestamp_ms,
                }),
                event: GovernanceBlockStartEventV1::NativeSlotAdvanced(NativeSlotAdvancedV1 {
                    target_height: height + 3,
                    cursor_height: height - 1,
                    ticket_height: height,
                }),
            }],
        )
        .unwrap();
    block.governance_start_outputs = Some(partition);
    let leading = block.governance_start_rows().unwrap().to_vec();
    assert_eq!(leading.len(), 2);

    run(&mut block, &source);
    let rows = retained(&block).rows.clone();
    assert_eq!(rows.len(), 3);
    block.seal_execution_outputs(&mut source, metadata).unwrap();

    let committed = source.execution_outputs();
    assert_eq!(
        committed.len(),
        leading.len() + rows.len(),
        "the executed block commits its governance block-start rows"
    );
    assert_eq!(committed[..leading.len()], leading);
    assert_eq!(committed[leading.len()..], rows);
    // The Network join follows the leading rows, and every row has its inclusion proof.
    assert_eq!(
        source.network_output_at(0).map(|(index, _)| index),
        Some(2),
        "a Network output is located after the governance block-start rows"
    );
    for index in 0..u32::try_from(committed.len()).unwrap() {
        assert!(source.output_proof(index).is_some());
    }
    // The seal consumed the partition, and the sealed wire holds under the carrier limits.
    assert!(block.governance_start_rows().is_none());
    block.verified_execution_output(&source).unwrap();
}

#[test]
fn seal_bound_verification_requires_an_unmetered_identity_match() {
    use norito::core::{EncodeWorkLimits, with_bounded_encode_work};
    let (state, mut source) = seal_fixture();
    let (mut block, _recording) = recorded_network_block(&state, &source);
    block
        .execute_and_seal_ordinary_outputs(&mut source, None, metadata)
        .unwrap();
    // The same unmetered attachment binds without the repeated complete validation and
    // yields what the original order yields.
    let bound = block
        .seal_bound_execution_output(&source)
        .expect("the sealed identity matches")
        .unwrap();
    assert!(std::ptr::eq(bound.block(), &source));
    assert_eq!(
        bound.reusable_wire_identity(),
        Some(source.canonical_wire_identity().unwrap())
    );
    let original = norito::with_decode_limits_scope(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64),
        || {
            assert!(block.seal_bound_execution_output(&source).is_none());
            block.verified_execution_output(&source).unwrap().header()
        },
    );
    assert_eq!(bound.header(), original);
    assert_eq!(
        block.verified_execution_output(&source).unwrap().header(),
        original
    );
    // Bounded encode work keeps the original order and its charges.
    with_bounded_encode_work(
        EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: usize::MAX,
            max_operations: usize::MAX,
            max_depth: 256,
        },
        || {
            assert!(block.seal_bound_execution_output(&source).is_none());
            Ok::<_, norito::Error>(())
        },
    )
    .unwrap();
    // A later signature changes the identity: no bound result, the original error.
    let mut changed = source.clone();
    changed.sign(iroha_test_samples::BOB_KEYPAIR.private_key(), 5);
    assert!(block.seal_bound_execution_output(&changed).is_none());
    assert!(
        block
            .verified_execution_output(&changed)
            .err()
            .expect("a changed attachment is refused")
            .contains("attachment changed")
    );
}

#[test]
fn witness_verification_skips_complete_validation_only_for_the_seal_bound_graph() {
    use crate::state::output_capacity::producer::seal::COMPLETE_OUTPUT_VALIDATIONS;
    use norito::core::{
        BoundedEncodeWorkError, EncodeWorkLimits, EncodeWorkRefusal, with_bounded_encode_work,
    };
    fn validations<T>(check: impl FnOnce() -> T) -> (T, usize) {
        let before = COMPLETE_OUTPUT_VALIDATIONS.with(std::cell::Cell::get);
        let result = check();
        (
            result,
            COMPLETE_OUTPUT_VALIDATIONS.with(std::cell::Cell::get) - before,
        )
    }
    let limits = || norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64);
    let (state, mut source) = seal_fixture();
    let (mut block, _recording) = recorded_network_block(&state, &source);
    run(&mut block, &source);
    block.seal_execution_outputs(&mut source, metadata).unwrap();
    block.capture_exec_witness().unwrap();
    let mut witness = block
        .take_exec_witness()
        .expect("original captured witness remains");
    let identity = source.executed_block_wire_identity().unwrap();

    // The unmetered seal-bound original skips the repeated complete validation.
    let (fast, complete) =
        validations(|| block.verify_captured_execution_witness(&source, &witness));
    assert_eq!((fast.unwrap(), complete), (identity, 0));
    // A decode-limit scope or bounded encode work keeps the original order and verdict.
    let (original, complete) = validations(|| {
        norito::with_decode_limits_scope(limits(), || {
            block.verify_captured_execution_witness(&source, &witness)
        })
    });
    assert_eq!((original.unwrap(), complete), (identity, 1));
    // Bounded encode work keeps the original order as well: the complete validation runs, and
    // the ordinary streaming source, which carries no static frame identity, is refused by
    // the bounded scope exactly as before.
    let (bounded, complete) = validations(|| {
        with_bounded_encode_work(
            EncodeWorkLimits {
                max_frame_bytes: usize::MAX,
                max_byte_visits: usize::MAX,
                max_operations: usize::MAX,
                max_depth: 256,
            },
            || Ok(block.verify_captured_execution_witness(&source, &witness)),
        )
    });
    assert_eq!(complete, 1);
    assert!(matches!(
        bounded,
        Err(BoundedEncodeWorkError::Refused(EncodeWorkRefusal::Source))
    ));
    // An equal copy at another address has the same certificate-free wire, so its own
    // unmetered measurement binds to the seal and it skips the complete validation as well.
    // Under a decode-limit scope the copy keeps the original order and verdict.
    let copy = source.clone();
    let (copied, complete) =
        validations(|| block.verify_captured_execution_witness(&copy, &witness));
    assert_eq!((copied.unwrap(), complete), (identity, 0));
    let (copied, complete) = validations(|| {
        norito::with_decode_limits_scope(limits(), || {
            block.verify_captured_execution_witness(&copy, &witness)
        })
    });
    assert_eq!((copied.unwrap(), complete), (identity, 1));
    // A later signature changes the identity: complete validation, then the original error.
    let mut changed = source.clone();
    changed.sign(iroha_test_samples::BOB_KEYPAIR.private_key(), 5);
    let (refused, complete) =
        validations(|| block.verify_captured_execution_witness(&changed, &witness));
    let refused = refused.unwrap_err();
    assert_eq!(complete, 1);
    assert!(refused.contains("attachment changed"));
    let metered = norito::with_decode_limits_scope(limits(), || {
        block.verify_captured_execution_witness(&changed, &witness)
    });
    assert_eq!(metered.unwrap_err(), refused);
    // A different witness on the seal-bound graph keeps the original witness refusal. The
    // retained owner offers the reconstructed bytes and hashes them afresh.
    let other = iroha_data_model::block::consensus::ExecWitness::default();
    assert_ne!(witness.wire(), &other);
    witness.offer_reconstructed_tamper_for_test(|offered| {
        *offered = iroha_data_model::block::consensus::ExecWitness::default();
    });
    assert_eq!(witness.wire(), &other);
    let (refused, complete) =
        validations(|| block.verify_captured_execution_witness(&source, &witness));
    let refused = refused.unwrap_err();
    assert_eq!(complete, 0);
    assert!(refused.contains("differs from the actual captured witness"));
    let metered = norito::with_decode_limits_scope(limits(), || {
        block.verify_captured_execution_witness(&source, &witness)
    });
    assert_eq!(metered.unwrap_err(), refused);
}

#[test]
fn attachment_seal_check_reuses_the_minting_attachment_only_unmetered() {
    use crate::state::output_capacity::producer::seal::COMPLETE_OUTPUT_VALIDATIONS;
    let validations = || COMPLETE_OUTPUT_VALIDATIONS.with(std::cell::Cell::get);
    // Unmetered: neither the attachment check nor the later Finishing check repeats the
    // complete output validation, and the seal still verifies the same attachment.
    // The first block and its recorder end before the second fixture acquires its State.
    {
        let (state, mut source) = seal_fixture();
        let (mut block, _recording) = recorded_network_block(&state, &source);
        let before = validations();
        block
            .execute_and_seal_ordinary_outputs(&mut source, None, metadata)
            .unwrap();
        assert_eq!(validations() - before, 0);
        let before = validations();
        let verified = block.verified_execution_output(&source).unwrap();
        assert_eq!(validations() - before, 0);
        assert_eq!(
            verified.reusable_wire_identity(),
            Some(source.executed_block_wire_identity().unwrap())
        );
    }
    // Under a decode-limit scope both keep the original complete validation and verdict.
    let (state, mut metered) = seal_fixture();
    let (mut original, _recording) = recorded_network_block(&state, &metered);
    let limits = || norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64);
    let before = validations();
    norito::with_decode_limits_scope(limits(), || {
        original
            .execute_and_seal_ordinary_outputs(&mut metered, None, metadata)
            .unwrap();
        original.verified_execution_output(&metered).unwrap();
    });
    assert_eq!(validations() - before, 2);
}
