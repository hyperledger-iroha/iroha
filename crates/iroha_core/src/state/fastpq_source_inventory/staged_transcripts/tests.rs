//! Compare the borrowed map cells with the typed canonical witness and owner.

use super::super::{
    DrainedWitness,
    native_capture_fixture::{seal_native_source, with_native_capture_source},
    tests::{cache_canonical_test_transaction_set, delta},
};
use super::*;
use crate::state::output_publication::STAGED_EVENT_HITS;
use iroha_data_model::{block::consensus::ExecKv, fastpq::TransferTranscriptBundle};

std::thread_local! {
    /// Substitute just the next owner on this test's sealing thread.
    static FOREIGN_OWNER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Interrupt the next witness hash that starts on this pool worker.
    static WORKER_FAULT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Witness hashes started on this pool worker.
    static WORKER_HASHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Observe the hash job where it really runs, and interrupt it on request.
pub(super) fn worker_fault() {
    WORKER_HASHES.set(WORKER_HASHES.get() + 1);
    if WORKER_FAULT.replace(false) {
        std::panic::panic_any(417_u32);
    }
}

/// Take the count of every worker, so a later step starts again from zero.
fn worker_hashes(pool: &rayon::ThreadPool) -> usize {
    pool.broadcast(|_| WORKER_HASHES.replace(0)).iter().sum()
}

/// Run `job` while any worker's hash panics. Return the payload it raised.
fn worker_panic<T>(pool: &rayon::ThreadPool, job: impl FnOnce() -> T) -> Option<u32> {
    pool.broadcast(|_| WORKER_FAULT.set(true));
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
    pool.broadcast(|_| WORKER_FAULT.set(false));
    outcome.err()?.downcast_ref::<u32>().copied()
}

/// Change only allocation identity at the real installation boundary. Leave
/// the checked map, proposal, quota seal and original recorder untouched.
pub(super) fn installation_owner(
    block: &StateBlock<'_>,
    owner: Option<Arc<FastpqSourceInventoryV1>>,
) -> Option<Arc<FastpqSourceInventoryV1>> {
    if !FOREIGN_OWNER.replace(false) {
        return owner;
    }
    assert!(matches!(
        block.execution_output_plan,
        Some(crate::state::output_capacity::ExecutionOutputPlanState::Sealing)
    ));
    let original = owner.unwrap();
    let seal = block.fastpq_source_quota_seal.as_ref().unwrap();
    assert!(Arc::ptr_eq(&original, &seal.inventory));
    let foreign = Arc::new((*original).clone());
    assert!(!Arc::ptr_eq(&foreign, &seal.inventory));
    Some(foreign)
}

/// Require both production call sites to share the bytes of a charged, signed
/// proposal. A silent return to two independent typed encodings fails this test.
#[test]
fn dense_native_transfers_share_installation_and_capture() {
    // Another genesis fixture can invalidate the checked registry allocation.
    if crate::unit_test_support::run_in_isolated_harness(
        "state::fastpq_source_inventory::staged_transcripts::tests::dense_native_transfers_share_installation_and_capture",
    ) {
        return;
    }
    with_dense_native_seal(false, |block, source, retry| {
        let pool = block.state_ref.pipeline_parallelism().pool().unwrap();
        assert_eq!(worker_hashes(&pool), 0);
        assert!(
            block
                .fastpq_source_quota_seal
                .as_ref()
                .unwrap()
                .transcript_frames
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .events
                .is_some()
        );
        let events = STAGED_EVENT_HITS.get();
        let before = SHARED_HASHES.get();
        block.capture_exec_witness().unwrap();
        assert_eq!(SHARED_HASHES.get(), before + 1);
        assert_eq!(
            worker_hashes(&pool),
            1,
            "State prepared the surface meanwhile"
        );
        assert_eq!(STAGED_EVENT_HITS.get(), events + 1);
        assert!(
            block
                .fastpq_source_quota_seal
                .as_ref()
                .unwrap()
                .transcript_frames
                .lock()
                .unwrap()
                .is_none()
        );
        let witness = block.take_exec_witness().unwrap();
        assert_eq!(witness.hash(), HashOf::new(witness.wire()));
        check_early_refusal(retry, source);
    });
}

/// A worker's panic reaches State through the ordinary interrupted capture. No
/// witness, context or surface of that attempt may be published or retried.
#[test]
fn hash_worker_panic_interrupts_the_capture_without_publishing_it() {
    if crate::unit_test_support::run_in_isolated_harness(
        "state::fastpq_source_inventory::staged_transcripts::tests::hash_worker_panic_interrupts_the_capture_without_publishing_it",
    ) {
        return;
    }
    with_dense_native_seal(false, |block, _, _| {
        let pool = block.state_ref.pipeline_parallelism().pool().unwrap();
        let payload = worker_panic(&pool, || block.capture_exec_witness());
        assert_eq!(payload, Some(417));
        assert!(block.exec_witness.is_none());
        assert!(block.fastpq_witness_context.is_none());
        assert!(matches!(
            block.execution_output_plan,
            Some(crate::state::output_capacity::ExecutionOutputPlanState::Poisoned)
        ));
        let reason = "execution witness capture was interrupted";
        assert_eq!(
            block.fastpq_source_inventory.as_ref().unwrap(),
            &Err(reason.to_owned())
        );
        assert!(block.capture_exec_witness().is_err());
        assert!(block.exec_witness.is_none());
    });
}

/// A lost recorder refuses before draining the transcript frames. Only the
/// provisional event preparation must be retired on that path.
#[test]
fn refused_capture_retires_events_without_taking_transcript_frames() {
    if crate::unit_test_support::run_in_isolated_harness(
        "state::fastpq_source_inventory::staged_transcripts::tests::refused_capture_retires_events_without_taking_transcript_frames",
    ) {
        return;
    }
    with_dense_native_seal(false, |block, _, _| {
        let has_events = |block: &StateBlock<'_>| {
            block
                .fastpq_source_quota_seal
                .as_ref()
                .unwrap()
                .transcript_frames
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .events
                .is_some()
        };
        assert!(has_events(block));
        let before = STAGED_EVENT_HITS.get();
        crate::exec_witness::start_block();
        let reason = block.require_original_execution_recorder().unwrap_err();
        assert_eq!(block.capture_exec_witness().unwrap_err(), reason);
        assert_eq!(STAGED_EVENT_HITS.get(), before);
        assert!(!has_events(block));
    });
}

/// Equal contents from a different allocation must force typed capture even
/// with a dense compared proposal and a live sealing owner.
#[test]
fn dense_foreign_inventory_cannot_lend_transcript_frames() {
    if crate::unit_test_support::run_in_isolated_harness(
        "state::fastpq_source_inventory::staged_transcripts::tests::dense_foreign_inventory_cannot_lend_transcript_frames",
    ) {
        return;
    }
    with_dense_native_seal(true, |block, source, retry| {
        assert!(
            block
                .fastpq_source_quota_seal
                .as_ref()
                .unwrap()
                .transcript_frames
                .lock()
                .unwrap()
                .is_none()
        );
        let events = STAGED_EVENT_HITS.get();
        let before = SHARED_HASHES.get();
        block.capture_exec_witness().unwrap();
        assert_eq!(SHARED_HASHES.get(), before);
        assert_eq!(STAGED_EVENT_HITS.get(), events);
        let witness = block.take_exec_witness().unwrap();
        assert_eq!(witness.hash(), HashOf::new(witness.wire()));
        // Independently require the same rows to reach projection on replay.
        check_early_refusal(retry, source);
    });
}

/// Execute the same signed block through the real owner for both identity cases.
fn with_dense_native_seal(
    foreign: bool,
    check: impl FnOnce(&mut StateBlock<'_>, &SignedBlock, &mut SignedBlock),
) {
    use super::super::native_capture_fixture::native_publication_config;
    use crate::state::{StateReadOnly, output_capacity::ExecutionOutputSealMetadata};
    use crate::sumeragi::test_chain::CertifiedTestChain;
    use iroha_data_model::parameter::{FastpqSourcePolicyV1, Parameter, system::BlockParameters};
    use iroha_data_model::{
        asset::AssetId, isi::Transfer, sumeragi_finality::SccpFinalityHeaderV1,
    };
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR};

    // Bootstrap reserves only eleven Network inputs. Sign the full source
    // envelope for this test at genesis, keeping every intrinsic allowance.
    let (mut config, alice) = native_publication_config();
    let mut policy = BlockParameters::new(std::num::NonZeroU64::new(257).unwrap());
    policy.execution_output.max_pipeline_triggers = 1;
    policy.fastpq_source = FastpqSourcePolicyV1::from_sizing(
        policy.execution_output,
        policy.fastpq_source.intrinsic,
        policy.fastpq_source.mandatory,
        257,
    )
    .unwrap();
    config
        .genesis_parameters
        .extend(policy.parameters().map(Parameter::Block));
    config.pipeline.workers = 2;
    let chain = CertifiedTestChain::start(config).unwrap();
    let bob = AssetId::of(alice.definition().clone(), BOB_ID.clone());
    let base = chain.committed(1).block().header().creation_time_ms;
    let inputs = (1_u64..=257)
        .map(|index| {
            let (key, from, to) = if index % 2 == 1 {
                (&*ALICE_KEYPAIR, alice.clone(), BOB_ID.clone())
            } else {
                (&*BOB_KEYPAIR, bob.clone(), ALICE_ID.clone())
            };
            chain.sign(
                key,
                [Transfer::asset_quantity(from, 1_u32, to).into()],
                base + index,
            )
        })
        .collect();
    let mut source = chain.proposal(None, inputs);
    let mut retry = source.clone();
    let body = chain.author_proposal(
        source.clone(),
        iroha_sumeragi::types::ControlWitness::empty(),
    );
    let mut bank = crate::sumeragi::amx::NativeAmxLegPreparations::new(
        &source,
        &body,
        &chain.execution_budget(),
    );
    let (mut block, _recording) = chain
        .state()
        .block_with_recorded_pristine_carrier_stage(
            &source,
            |_| Ok::<(), String>(()),
            |error| error,
        )
        .unwrap();
    let measured = block
        .execute_and_seal_ordinary_outputs_with_amx(
            OutputProposal::new(&mut source),
            None,
            |state, source, routes| {
                assert_eq!(routes.len(), 257);
                FOREIGN_OWNER.set(foreign);
                Ok::<_, String>(ExecutionOutputSealMetadata {
                    sccp_finality_header: SccpFinalityHeaderV1::inactive(
                        *state.network_id().as_bytes(),
                        source.header().height().get(),
                        source.header().creation_time_ms,
                    )
                    .unwrap(),
                    committed_fragment_count: u64::try_from(state.committed_fragment_count())
                        .unwrap(),
                })
            },
            Some(&mut bank),
        )
        .unwrap();
    assert!(!FOREIGN_OWNER.get(), "the installation hook must have run");
    assert_eq!(source.fastpq_transcripts().len(), 257);
    assert_eq!(
        measured,
        Some(source.executed_block_wire_identity().unwrap())
    );
    check(&mut block, &source, &mut retry);
}

/// Leave the early pool exactly one byte short. The original installation
/// still succeeds with identical bytes, and only the existing owner has credit.
fn check_early_refusal(proposal: &mut SignedBlock, sealed: &SignedBlock) {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap();
    let count = sealed.fastpq_transcripts().len();
    let budget = AllocationBudget::new(count.div_ceil(PER_CHUNK) * size_of::<Chunk>());
    let held = budget.try_reserve_bytes(1).unwrap();
    let caller = std::thread::current().id();
    let wire = proposal.encode_wire().unwrap();
    let mut owner = OutputProposal::new(proposal);
    owner.checked().unwrap();
    owner.prepare_ordered_digest_during(Some(&wire), |_, job| job.unwrap()());
    let limits = ExecutionOutputLimits {
        max_outputs: 1024,
        max_output_bytes: 16 * 1024 * 1024,
        max_total_output_bytes: 128 * 1024 * 1024,
        max_executed_wire_bytes: iroha_data_model::block::consensus::MAX_EXECUTED_BLOCK_WIRE_BYTES,
    };
    let (installed, measured, attempt) = owner
        .install_with_transcript_frames(
            sealed.execution_outputs().to_vec(),
            sealed.committed_fragment_count().unwrap(),
            sealed.fastpq_transcripts().clone(),
            sealed.axt_envelopes().unwrap().to_vec(),
            sealed.axt_policy_snapshot().unwrap().clone(),
            sealed.axt_transitioned_dataspaces().unwrap().clone(),
            &limits,
            Some(&wire),
            |job, validate| {
                validate.unwrap()();
                job();
            },
            |hash, entries| {
                let frames = prepare_during_hash(
                    &pool,
                    &mut || {
                        assert_eq!(std::thread::current().id(), caller);
                        hash();
                    },
                    entries,
                    &budget,
                );
                assert_eq!(entries.len(), count);
                frames
            },
        )
        .unwrap();
    assert!(matches!(attempt, Some(None)));
    assert_eq!(
        measured,
        Some(sealed.executed_block_wire_identity().unwrap())
    );
    assert_eq!(
        installed.encode_wire().unwrap(),
        sealed.encode_wire().unwrap()
    );
    assert_eq!(budget.reserved_bytes(), 1);
    drop(held);
    assert_eq!(budget.reserved_bytes(), 0);
}

/// Independent typed input with uneven field lengths and real private paths.
fn witness(count: usize) -> ExecWitness {
    let mut wire = ExecWitness {
        reads: vec![ExecKv {
            key: vec![1],
            value: vec![2; 130],
        }],
        writes: vec![ExecKv {
            key: vec![3],
            value: vec![4; 2049],
        }],
        ..Default::default()
    };
    let base = delta();
    for i in 0..count {
        let entry_hash = Hash::new(u64::try_from(i).unwrap().to_le_bytes());
        let mut delta = base.clone();
        if i % PER_CHUNK == 0 {
            delta.from_smt_witness.siblings.push([9; 32]);
        }
        wire.fastpq_transcripts.push(TransferTranscriptBundle {
            entry_hash,
            transcripts: vec![TransferTranscript {
                batch_hash: entry_hash,
                deltas: vec![delta],
                authority_digest: entry_hash,
                poseidon_preimage_digest: Some(entry_hash),
            }],
        });
    }
    wire
}

/// Materialize each typed bare element independently of the block writer.
fn encoded(wire: &ExecWitness) -> Vec<Vec<u8>> {
    wire.fastpq_transcripts
        .iter()
        .map(norito::codec::encode_adaptive)
        .collect()
}

/// Element and field lengths, vector order, private paths and both scratch tails.
#[test]
fn reframing_matches_bare_v1_and_joins_before_returning() {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap();
    for count in [0, 1, 7, 8, 9, 257, 20_000] {
        let wire = witness(count);
        let bytes = encoded(&wire);
        let mut entries = bytes.iter().map(Vec::as_slice);
        let charge = count.div_ceil(PER_CHUNK) * size_of::<Chunk>();
        if count == 20_000 {
            assert_eq!(charge, 15_360_000);
        }
        let budget = AllocationBudget::new(charge + 1);
        let mut worker = None;
        let frames = prepare_during_hash(
            &pool,
            &mut || worker = Some(std::thread::current().id()),
            &mut entries,
            &budget,
        )
        .unwrap();
        assert_ne!(worker.unwrap(), std::thread::current().id());
        assert_eq!(entries.len(), 0);
        assert_eq!(budget.reserved_bytes(), charge);
        let view = WitnessPayload {
            wire: &wire,
            frames: &frames,
        };
        assert!(norito::codec::encode_adaptive(&view) == norito::codec::encode_adaptive(&wire));
        assert_eq!(frames.try_hash(&wire), Some(HashOf::new(&wire)));
        assert_eq!(budget.reserved_bytes(), 0);
    }
}

/// Stage the same elements as the block writer, on their own small budget.
fn staged(
    pool: &rayon::ThreadPool,
    wire: &ExecWitness,
    budget: &AllocationBudget,
) -> WitnessFrames {
    let bytes = encoded(wire);
    let mut entries = bytes.iter().map(Vec::as_slice);
    prepare_during_hash(pool, &mut || (), &mut entries, budget).unwrap()
}

/// The hash moves to a worker and `work` does not. The address profile goes with
/// the hash, and the caller has the scratch back when both are complete.
#[test]
fn worker_hash_equals_the_typed_hash_while_the_caller_works() {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap();
    let caller = std::thread::current().id();
    // No worker inherits this address profile by itself.
    let _profile = ChainDiscriminantGuard::enter(chain_discriminant() ^ 1);
    for count in [0, 1, 9, 257] {
        let wire = witness(count);
        let budget = AllocationBudget::new(count.div_ceil(PER_CHUNK) * size_of::<Chunk>() + 1);
        let frames = staged(&pool, &wire, &budget);
        assert!(frames.ready(&wire));
        let (hash, thread) = frames.hash_during(&wire, &pool, || std::thread::current().id());
        assert_eq!(hash, Some(HashOf::new(&wire)));
        assert_eq!(thread, caller);
        assert_eq!(worker_hashes(&pool), 1);
        assert_eq!(budget.reserved_bytes(), 0);
    }
}

/// Neither a miss nor a panic of the worker may leave a hash or its scratch.
#[test]
fn refused_and_interrupted_worker_hashes_return_no_commitment() {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap();
    let wire = witness(9);
    let budget = AllocationBudget::new(2 * size_of::<Chunk>());
    let mut shorter = wire.clone();
    shorter.fastpq_transcripts.pop();
    let frames = staged(&pool, &wire, &budget);
    assert!(!frames.ready(&shorter));
    norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
        assert!(!frames.ready(&wire), "a codec scope charges its own thread");
    });
    let before = SHARED_HASHES.get();
    assert_eq!(frames.hash_during(&shorter, &pool, || 7), (None, 7));
    assert_eq!(budget.reserved_bytes(), 0);

    let frames = staged(&pool, &wire, &budget);
    let mut worked = false;
    let payload = worker_panic(&pool, || frames.hash_during(&wire, &pool, || worked = true));
    assert_eq!(payload, Some(417));
    assert!(worked, "both sides join before the panic resumes");
    assert_eq!(budget.reserved_bytes(), 0);
    assert_eq!(SHARED_HASHES.get(), before);
}

/// One signed block and its staged elements, finished without a pool, on one
/// thread and on two. Only two threads may run `work` before the hash exists.
#[test]
fn assembled_witness_is_identical_with_and_without_a_second_thread() {
    for threads in [None, Some(1), Some(2)] {
        with_native_capture_source(true, |_, mut block, _recording, mut source, _| {
            seal_native_source(&mut block, &mut source).unwrap();
            let inventory = block
                .verified_fastpq_source_inventory_for_capture()
                .unwrap();
            let bytes: Vec<_> = source
                .fastpq_transcripts()
                .iter()
                .map(|(key, values)| {
                    norito::codec::encode_adaptive(&TransferTranscriptBundle {
                        entry_hash: *key,
                        transcripts: values.clone(),
                    })
                })
                .collect();
            let budget = AllocationBudget::new(1 << 20);
            let frames = WitnessFrames::reserve(bytes.len(), &budget)
                .unwrap()
                .fill(&mut bytes.iter().map(Vec::as_slice))
                .unwrap();
            *block
                .fastpq_source_quota_seal
                .as_ref()
                .unwrap()
                .transcript_frames
                .lock()
                .unwrap() = Some(frames);
            let drained = DrainedWitness::drain(&inventory).unwrap();
            let assembled = block.assemble_quantity_source_witness(drained).unwrap();
            let pool = threads.map(|threads| {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .unwrap()
            });
            let caller = std::thread::current().id();
            let before = SHARED_HASHES.get();
            let (witness, (thread, seen, wire)) = assembled
                .finish_during(pool.as_ref(), |wire| {
                    let hashed = SHARED_HASHES.get() - before;
                    (std::thread::current().id(), hashed, wire.clone())
                })
                .unwrap();
            let overlapped = threads == Some(2);
            assert_eq!(thread, caller);
            assert_eq!(seen, usize::from(!overlapped));
            assert_eq!(SHARED_HASHES.get(), before + 1);
            let started = pool.as_ref().map_or(0, worker_hashes);
            assert_eq!(started, usize::from(overlapped));
            assert_eq!(&wire, witness.wire());
            assert_eq!(witness.hash(), HashOf::new(&wire));
            assert_eq!(budget.reserved_bytes(), 0);
        });
    }
}

/// Refusal must neither consume the iterator nor release another live owner's charge.
#[test]
fn refused_and_partial_frames_leave_the_original_witness_and_credit_intact() {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap();
    let wire = witness(9);
    let original = norito::codec::encode_adaptive(&wire);
    let mut bytes = encoded(&wire);
    let budget = AllocationBudget::new(2 * size_of::<Chunk>());
    let held = budget.try_reserve_bytes(1).unwrap();
    let mut joined = false;
    let mut entries = bytes.iter().map(Vec::as_slice);
    assert!(prepare_during_hash(&pool, &mut || joined = true, &mut entries, &budget).is_none());
    assert!(joined);
    assert_eq!(entries.len(), bytes.len());
    assert_eq!(budget.reserved_bytes(), 1);
    drop(held);
    let frames = WitnessFrames::reserve(entries.len(), &budget)
        .unwrap()
        .fill(&mut entries)
        .unwrap();
    assert!(!frames.current(frames.limit, 8));
    assert!(!frames.current(frames.limit ^ 1, 9));
    norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
        assert!(frames.try_hash(&wire).is_none());
        assert!(WitnessFrames::reserve(bytes.len(), &budget).is_none());
    });
    assert_eq!(budget.reserved_bytes(), 0);
    bytes.last_mut().unwrap().resize(BYTES, 1);
    assert!(
        WitnessFrames::reserve(bytes.len(), &budget)
            .unwrap()
            .fill(&mut bytes.iter().map(Vec::as_slice))
            .is_none()
    );
    assert_eq!(budget.reserved_bytes(), 0);
    assert_eq!(norito::codec::encode_adaptive(&wire), original);
}

/// The public inventory deliberately excludes private paths. An equivalent
/// recorder replacement still loses the right to the original cached bytes.
#[test]
fn only_the_unmodified_recorders_private_paths_can_reuse_frames() {
    for case in ["original", "replacement", "synthetic"] {
        with_native_capture_source(true, |_, mut block, _recording, mut source, _| {
            seal_native_source(&mut block, &mut source).unwrap();
            let inventory = block
                .verified_fastpq_source_inventory_for_capture()
                .unwrap();
            let mut map = source.fastpq_transcripts().clone();
            let bytes: Vec<_> = map
                .iter()
                .map(|(key, values)| {
                    norito::codec::encode_adaptive(&TransferTranscriptBundle {
                        entry_hash: *key,
                        transcripts: values.clone(),
                    })
                })
                .collect();
            let budget = AllocationBudget::new(1 << 20);
            let frames = WitnessFrames::reserve(bytes.len(), &budget)
                .unwrap()
                .fill(&mut bytes.iter().map(Vec::as_slice))
                .unwrap();
            let slot = &block
                .fastpq_source_quota_seal
                .as_ref()
                .unwrap()
                .transcript_frames;
            *slot.lock().unwrap() = Some(frames);
            // An independently supplied invalid witness cannot consume the
            // recorder's pending frame owner or release its scratch.
            let reserved = budget.reserved_bytes();
            assert!(
                DrainedWitness::from(ExecWitness::default())
                    .finish_with_frames(&block, &inventory)
                    .is_err()
            );
            assert_eq!(budget.reserved_bytes(), reserved);
            assert!(slot.lock().unwrap().is_some());
            if case == "replacement" {
                map.values_mut().next().unwrap()[0].deltas[0]
                    .to_smt_witness
                    .siblings
                    .push([7; 32]);
                crate::exec_witness::synchronize_fastpq_transcripts(&map);
            }
            let mut drained = DrainedWitness::drain(&inventory).unwrap();
            if case == "synthetic" {
                drained.ordinary.fastpq_transcripts = witness(1).fastpq_transcripts;
                let error = drained
                    .finish_with_frames(&block, &inventory)
                    .err()
                    .unwrap();
                assert_eq!(
                    error,
                    "synthetic witness writes supplied FASTPQ transcript bundles"
                );
                assert!(slot.lock().unwrap().is_none());
                assert_eq!(budget.reserved_bytes(), 0);
                return;
            }
            let (wire, _amx, frames) = drained.finish_with_frames(&block, &inventory).unwrap();
            assert_eq!(frames.is_some(), case == "original");
            assert!(slot.lock().unwrap().is_none());
            assert_eq!(
                &wire.fastpq_transcripts[0].transcripts,
                map.values().next().unwrap()
            );
            if let Some(frames) = frames {
                assert_eq!(frames.try_hash(&wire), Some(HashOf::new(&wire)));
            }
            assert_eq!(budget.reserved_bytes(), 0);
        });
    }
}

/// Inspection refuses original capture and cannot take the map, even after
/// the ordinary inventory preparation has succeeded.
#[test]
fn inspection_cannot_acquire_the_recorders_map() {
    with_native_capture_source(true, |_, mut block, _recording, source, key| {
        cache_canonical_test_transaction_set(&mut block, source.external_entrypoints_slice());
        block
            .inspect_owned_execution_sources_for_test(&source, |state, sources| {
                assert!(
                    state
                        .finalize_source_output_transcripts(sources, None)
                        .is_err()
                );
                assert!(state.fastpq_transcripts.contains_key(&key));
                Ok(())
            })
            .unwrap();
        assert!(block.capture_exec_witness().is_err());
    });
}

/// With a single real input the ordinary setter must be used, including its
/// refusal order. A foreign inventory cannot acquire the original scratch.
#[test]
fn single_input_keeps_typed_setter_outcomes_and_owner() {
    for refuse in [false, true] {
        with_native_capture_source(true, |_, mut state, _recording, source, _| {
            let rows = state
                .retained_execution_outputs_for_test()
                .unwrap()
                .to_vec();
            let wire = source.encode_wire().unwrap();
            let mut sealed = source.clone();
            seal_native_source(&mut state, &mut sealed).unwrap();
            let original = state
                .verified_fastpq_source_inventory_for_capture()
                .unwrap();
            let transcripts = OutputTranscripts {
                map: sealed.fastpq_transcripts().clone(),
                owner: Some(Arc::new((*original).clone())),
            };
            let limits = ExecutionOutputLimits {
                max_outputs: if refuse { 0 } else { 1024 },
                max_output_bytes: 16 * 1024 * 1024,
                max_total_output_bytes: 128 * 1024 * 1024,
                max_executed_wire_bytes:
                    iroha_data_model::block::consensus::MAX_EXECUTED_BLOCK_WIRE_BYTES,
            };
            let mut reference = source.clone();
            let expected = OutputProposal::new(&mut reference)
                .install(
                    rows.clone(),
                    0,
                    transcripts.map.clone(),
                    vec![],
                    Default::default(),
                    BTreeSet::new(),
                    &limits,
                    Some(&wire),
                    |_| {},
                )
                .map(|(_, identity)| identity);
            let mut candidate = source.clone();
            let actual = state
                .install_source_outputs(
                    OutputProposal::new(&mut candidate),
                    rows,
                    0,
                    transcripts,
                    vec![],
                    Default::default(),
                    BTreeSet::new(),
                    &limits,
                    Some(&wire),
                )
                .map(|(_, identity)| identity);
            assert_eq!(actual, expected);
            assert_eq!(actual.is_err(), refuse);
            assert_eq!(
                candidate.encode_wire().unwrap(),
                reference.encode_wire().unwrap()
            );
            if refuse {
                assert_eq!(candidate.encode_wire().unwrap(), wire);
            }
            assert!(
                state
                    .fastpq_source_quota_seal
                    .as_ref()
                    .unwrap()
                    .transcript_frames
                    .lock()
                    .unwrap()
                    .is_none()
            );
            assert!(Arc::ptr_eq(
                &original,
                &state
                    .verified_fastpq_source_inventory_for_capture()
                    .unwrap()
            ));
        });
    }
}
