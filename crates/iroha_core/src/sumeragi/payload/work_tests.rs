//! Original lane merge references are work; metadata alone cannot create a proposal.
use super::*;
use iroha_data_model::block::{BlockHeader, builder::BlockBuilder as WireBlockBuilder};
use iroha_model_base::topology::LaneId;
use std::num::NonZeroU64;

#[test]
fn native_lane_merge_is_work_without_a_direct_network_execution_leaf() {
    let merge = SumeragiLaneMerge {
        lane: LaneId::new(1),
        incarnation: [1; 32],
        from: 1,
        to: 1,
        tip_hash: [2; 32],
        tip_result: [3; 32],
    };
    let mut builder = WireBlockBuilder::new(BlockHeader::new(
        NonZeroU64::new(2).unwrap(),
        None,
        None,
        2,
        0,
    ));
    let context = BlockExecutionContextBundle {
        lane_merge: Some(SumeragiLaneMergeSection {
            merges: vec![merge],
            time_floor_ms: 1,
            merged_count: 0,
        }),
        ..Default::default()
    };
    builder.set_execution_context(Some(context));
    let block = builder.build(iroha_data_model::block::BlockSignatures::default());
    assert_eq!(block.network_entrypoint_count(), 0);
    assert!(block.has_consensus_work());
    let encoded = encode(&block).unwrap();
    let decoded = decode(&encoded).unwrap();
    assert!(decoded.has_consensus_work());
    assert_eq!(decoded.lane_merge().unwrap().merges, vec![merge]);
    assert_eq!(decoded.encode_wire().unwrap(), encoded);
    // Work classification does not grant execution authority. Native merge expansion
    // authenticates exact tip/hash/result/incarnation and time against the source store;
    // malformed_merges_are_invalid_and_missing_blocks_pending exercises those checks.
}

#[test]
fn outputs_and_empty_context_cannot_create_proposal_work() {
    let mut builder = WireBlockBuilder::new(BlockHeader::new(
        NonZeroU64::new(2).unwrap(),
        None,
        None,
        2,
        19,
    ));
    builder.set_execution_context(Some(BlockExecutionContextBundle::default()));
    let block = builder.build(iroha_data_model::block::BlockSignatures::default());
    assert!(!block.has_consensus_work());
    assert!(matches!(encode(&block), Err(PayloadError::EmptyBlock)));
    assert!(matches!(
        decode(&block.encode_wire().unwrap()),
        Err(PayloadError::EmptyBlock)
    ));
}

thread_local! {
    static BUILD_AT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn record_build_at() {
    BUILD_AT_CALLS.with(|calls| calls.set(calls.get() + 1));
}

fn counted<T>(operation: impl FnOnce() -> T) -> (T, usize) {
    BUILD_AT_CALLS.with(|calls| calls.set(0));
    let value = operation();
    let calls = BUILD_AT_CALLS.with(std::cell::Cell::get);
    (value, calls)
}

#[inline(never)]
fn original_parent_chain() -> crate::sumeragi::test_chain::CertifiedTestChain {
    use crate::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit_at(2_000, Vec::new());
    assert_eq!(chain.height(), 2);
    chain
}

#[test]
fn reserved_proposal_keeps_canonical_bytes_and_exact_backing_across_retry() {
    use crate::sumeragi::driver::payload_build::PayloadBuild;
    use iroha_allocation::AllocationBudget;

    let chain = original_parent_chain();
    let parent = chain.state().view().latest_block().unwrap().unwrap();
    let inputs: Vec<_> = (2_100..2_132)
        .map(|time| accepted_tick(&chain, time))
        .collect();
    let block = assemble(
        chain.state(),
        Assembly {
            parent: &parent,
            view: 0,
            cadence: Duration::from_secs(1),
            proposed_time: Duration::from_secs(3),
        },
        &inputs,
    )
    .unwrap();
    let expected = block.encode_wire().unwrap();
    let length = expected.len();
    assert!(length > 4096);
    assert_eq!(encode(&block).unwrap(), expected);
    for hint in [length - 1, length, length + 1] {
        let mut bytes = Vec::with_capacity(length + 1);
        let allocation = bytes.as_ptr();
        write_reserved_proposal(&block, hint, &mut bytes).unwrap();
        assert_eq!(bytes.as_ptr(), allocation);
        assert_eq!(bytes, expected);
    }

    // The bytes fit the original pool exactly. Sharing them requires a
    // separate control allocation, so only that admission may run again.
    let budget = AllocationBudget::new(length);
    let reads = std::cell::Cell::new(0);
    let job = PayloadBuild::new(block, budget.clone(), length);
    let (job, error) = job
        .finish_proposal(Some(length.into()), |source| {
            reads.set(reads.get() + 1);
            source
        })
        .expect_err("no shared-control credit");
    assert_eq!(reads.get(), 1, "only the writer should revisit the block");
    assert!(error.is_local_refusal());
    let backing = job.encoded_backing_for_test().unwrap();
    assert_eq!(backing, expected);
    let allocation = backing.as_ptr();
    budget.set_limit_bytes(length + 4096);
    let (_, payload) = job
        .finish_proposal(None, |_| {
            panic!("completed proposal must not be read again")
        })
        .ok()
        .expect("same source resumes");
    assert_eq!(payload.as_slice().as_ptr(), allocation);
    assert_eq!(payload.as_slice(), expected);
    assert!(payload.admitted_to(&budget));
    drop(payload);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn fresh_proposal_count_cannot_bypass_limits_or_publish_the_wrong_length() {
    use crate::sumeragi::driver::payload_build::{PayloadBuild, PayloadBuildError};
    use iroha_allocation::AllocationBudget;

    let block = WireBlockBuilder::new(BlockHeader::new(
        NonZeroU64::new(2).unwrap(),
        None,
        None,
        2,
        0,
    ))
    .build(iroha_data_model::block::BlockSignatures::default());
    let len = block.resultless_proposal_wire_len().unwrap();
    let budget = AllocationBudget::new(len + 4096);
    let build = |cap| PayloadBuild::new(&block, budget.clone(), cap);
    assert!(matches!(
        build(len - 1).finish_proposal(Some(len.into()), |_| panic!("over cap")),
        Err((_, PayloadBuildError::TooLarge))
    ));
    for wrong in [len - 1, len + 1] {
        let (job, error) = build(len + 1)
            .finish_proposal(Some(wrong.into()), |block| *block)
            .expect_err("a miscount must never publish");
        assert!(matches!(error, PayloadBuildError::Encoding(_)));
        assert!(matches!(
            job.finish_proposal(None, |_| panic!("poisoned")),
            Err((_, PayloadBuildError::Poisoned))
        ));
    }
    // A retry without a count and an active codec scope both require the
    // ordinary length walk before even trying to reserve the backing.
    let check = |measured| {
        let reads = std::cell::Cell::new(0);
        let job = PayloadBuild::new(&block, AllocationBudget::new(0), len);
        let (_, error) = job
            .finish_proposal(measured, |block| {
                reads.set(reads.get() + 1);
                *block
            })
            .expect_err("no backing credit");
        assert!(matches!(error, PayloadBuildError::Admission(_)));
        assert_eq!(reads.get(), 1);
    };
    check(None);
    norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
        check(Some(len.into()))
    });
    assert_eq!(budget.reserved_bytes(), 0);
}

fn accepted_tick(
    chain: &crate::sumeragi::test_chain::CertifiedTestChain,
    created_ms: u64,
) -> AcceptedTransaction<'static> {
    let original = chain.tick(created_ms);
    let (_, clock) =
        TimeSource::new_mock(Duration::from_millis(created_ms.checked_add(1).unwrap()));
    let view = chain.state().view();
    AcceptedTransaction::accept_with_time_source(
        original,
        &chain.network_id(),
        Duration::from_secs(1),
        view.world().parameters().transaction(),
        &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
            iroha_crypto::Algorithm::Ed25519,
            iroha_crypto::Algorithm::Secp256k1,
        ])
        .expect("this stateless fixture explicitly selects Ed25519 and Secp256k1"),
        &clock,
    )
    .unwrap()
}

// This is an assembly input, not an admitted lane certificate. The assembler has always
// retained the proposed reference verbatim; actual lane expansion authenticates its owner.
fn proposed_merge(floor: u64) -> MergeProposal {
    MergeProposal {
        merges: vec![SumeragiLaneMerge {
            lane: LaneId::new(1),
            incarnation: [1; 32],
            from: 1,
            to: 1,
            tip_hash: [2; 32],
            tip_result: [3; 32],
        }],
        transactions: 0,
        time_floor_ms: floor,
    }
}

#[test]
fn fresh_proposal_progress_recheck_uses_captured_time_with_original_signed_input() {
    use crate::smartcontracts::isi::sccp::{
        pause_record::RetainedSccpFastPauseRound, test_support::sample_fast_pause_round,
    };
    use iroha_data_model::{bridge::SccpNetworkV1, sccp::fast_pause::SccpPanelRoleV1};

    let chain = original_parent_chain();
    // Install the original parent's due observation. This test exercises proposer
    // pacing, not Parliament authority or enactment of the retained pause round.
    let mut round = sample_fast_pause_round(1);
    round.certify_due = true;
    let round =
        RetainedSccpFastPauseRound::admit(&round, &chain.state().ivm_execution_budget()).unwrap();
    let mut world = chain.state().world.block();
    world
        .sccp_fast_pause_rounds
        .insert((SccpNetworkV1::TonMainnet, SccpPanelRoleV1::Backup), round);
    world.commit();
    let parent = chain.state().view().latest_block().unwrap().unwrap();
    let mut selected = vec![accepted_tick(&chain, 3_000)];
    let original = selected[0].entrypoint_bytes();
    let original_hash = selected[0].hash_as_entrypoint();
    let captured = Duration::from_secs(100);
    let assembly = Assembly {
        parent: &parent,
        view: 1,
        cadence: Duration::from_millis(1_000),
        proposed_time: captured,
    };
    let view = chain.state().view();
    let result = recheck_progress_for_proposal(
        &view,
        assembly,
        &mut selected,
        &MergeProposal::default(),
        captured,
    );
    assert!(
        result.is_ok(),
        "fresh proposal progress must use captured time without replacing signed input"
    );
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].hash_as_entrypoint(), original_hash);
    assert!(std::sync::Arc::ptr_eq(
        &original,
        &selected[0].entrypoint_bytes()
    ));
    let proposal = assemble(chain.state(), assembly, &selected).unwrap();
    assert_eq!(proposal.header().creation_time(), captured);
    assert_eq!(
        proposal.external_entrypoints_slice()[0].hash(),
        original_hash
    );
    // A retained candidate remains stale after a later wait; its timestamp is
    // never refreshed merely because this precheck runs again.
    assert!(matches!(
        recheck_progress_for_proposal(
            &view,
            assembly,
            &mut selected,
            &MergeProposal::default(),
            captured + Duration::from_millis(60_001),
        ),
        Err(PayloadError::ParentService(reason)) if reason.contains("StaleDueWork")
    ));
    assert_eq!(selected[0].hash_as_entrypoint(), original_hash);
}

fn previous_two_build_reference(
    state: &State,
    assembly: Assembly<'_>,
    transactions: &[AcceptedTransaction<'static>],
    merges: &MergeProposal,
) -> SignedBlock {
    let parent_time = assembly.parent.header().creation_time();
    let minimum = parent_time.checked_add(assembly.cadence).unwrap();
    // Both passes mirror assemble_with_merges, which authenticates the parent
    // service internally and includes pending DA commitments.
    let first = build_at(state, assembly, transactions, merges, minimum, None, true).unwrap();
    let canonical =
        ValidBlock::sumeragi_block_time_floor(&first, parent_time, assembly.cadence).unwrap();
    if canonical == first.header().creation_time() {
        first
    } else {
        build_at(state, assembly, transactions, merges, canonical, None, true).unwrap()
    }
}

#[test]
fn merge_floor_avoids_duplicate_original_parent_build_with_exact_wire_parity() {
    let chain = original_parent_chain();
    let parent = chain
        .state()
        .view()
        .latest_block()
        .expect("original committed parent read completes")
        .expect("fixture retains its actual committed parent");
    let assembly = Assembly {
        parent: &parent,
        view: 7,
        cadence: Duration::from_millis(1),
        proposed_time: std::time::Duration::ZERO,
    };
    let base = u64::try_from(parent.header().creation_time().as_millis())
        .unwrap()
        .checked_add(1)
        .unwrap();
    let future = base.checked_add(10_000).unwrap();
    // Merge-only, merge floor beyond own input, own input beyond merge floor,
    // floor below the parent, and empty-section metadata have the same exact wire.
    let cases = [
        (proposed_merge(future), None, future, 2),
        (proposed_merge(future), Some(base), future, 2),
        (proposed_merge(base), Some(future), future + 1, 1),
        (proposed_merge(0), None, base, 1),
        (
            MergeProposal {
                time_floor_ms: u64::MAX,
                ..Default::default()
            },
            Some(base),
            base + 1,
            1,
        ),
        (proposed_merge(u64::MAX), None, u64::MAX, 2),
    ];
    for (merges, created, expected_time, previous_count) in cases {
        let inputs = created
            .map(|time| accepted_tick(&chain, time))
            .into_iter()
            .collect::<Vec<_>>();
        let (previous, calls) =
            counted(|| previous_two_build_reference(chain.state(), assembly, &inputs, &merges));
        assert_eq!(
            calls, previous_count,
            "reference must exercise the actual old build boundary"
        );
        let (current, calls) =
            counted(|| assemble_with_merges(chain.state(), assembly, &inputs, &merges).unwrap());
        assert_eq!(calls, 1, "original State/QC assembly must run exactly once");
        assert_eq!(
            current.header().creation_time(),
            Duration::from_millis(expected_time)
        );
        assert_eq!(
            current.encode_wire().unwrap(),
            previous.encode_wire().unwrap()
        );
        assert!(
            current
                .npos_consensus_effects()
                .unwrap()
                .parent_service_commit_qc
                .is_some(),
            "real signed parent QC remains mandatory at height three"
        );
        assert_eq!(current.header().prev_block_hash(), Some(parent.hash()));
        assert_eq!(current.header().view_change_index(), assembly.view);
        assert_eq!(current.lane_merge().is_some(), !merges.merges.is_empty());
    }
    assert_eq!(
        chain.height(),
        2,
        "proposal construction never publishes state"
    );
}

#[test]
fn empty_work_and_cadence_overflow_refuse_before_any_parent_build() {
    let chain = original_parent_chain();
    let parent = chain
        .state()
        .view()
        .latest_block()
        .expect("original committed parent read completes")
        .expect("fixture retains its actual committed parent");
    let assembly = Assembly {
        parent: &parent,
        view: 0,
        cadence: Duration::from_millis(1),
        proposed_time: std::time::Duration::ZERO,
    };
    let (empty, calls) = counted(|| {
        assemble_with_merges(
            chain.state(),
            assembly,
            &[],
            &MergeProposal {
                time_floor_ms: u64::MAX,
                ..Default::default()
            },
        )
    });
    assert!(matches!(empty, Err(PayloadError::EmptyBlock)));
    assert_eq!(calls, 0);
    let (overflow, calls) = counted(|| {
        assemble_with_merges(
            chain.state(),
            Assembly {
                cadence: Duration::MAX,
                ..assembly
            },
            &[],
            &proposed_merge(1),
        )
    });
    assert!(matches!(overflow, Err(PayloadError::TimeOverflow)));
    assert_eq!(calls, 0);
    assert_eq!(chain.height(), 2);
}

/// The proposal job runs on a worker while the caller does its own work. A caller that is a
/// worker itself, a missing or single-thread pool and an open codec scope keep both here.
#[test]
fn proposal_job_uses_one_free_worker_and_otherwise_stays_on_the_caller() {
    let pool = |threads| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
    };
    let (single, pair) = (pool(1), pool(2));
    let thread = || std::thread::current().id();
    let caller = thread();
    let (started, start) = std::sync::mpsc::channel();
    let ((worker, input), here) = join_worker(
        Some(&pair),
        move || {
            started.send(()).unwrap();
            (thread(), 7)
        },
        || {
            // Only a worker can start the job while the caller is still in here.
            start.recv_timeout(Duration::from_secs(60)).unwrap();
            thread()
        },
    );
    assert_ne!(worker, caller);
    assert_eq!((input, here), (7, caller));

    let order = std::sync::Mutex::new(Vec::new());
    let on_caller = |pool: Option<&rayon::ThreadPool>| {
        let caller = thread();
        let step = |name| {
            order.lock().unwrap().push(name);
            thread()
        };
        let threads = join_worker(pool, || step("proposal"), || step("parent"));
        assert_eq!(threads, (caller, caller));
        let order = std::mem::take(&mut *order.lock().unwrap());
        assert_eq!(order, ["proposal", "parent"]);
    };
    on_caller(None);
    on_caller(Some(&single));
    pair.install(|| on_caller(Some(&pair)));
    norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
        on_caller(Some(&pair));
    });
}

/// A selection large enough for the overlap yields the exact serial wire and errors. The
/// reference runs on a worker of another pool, where the assembler never submits its job.
#[test]
fn overlapped_parent_check_keeps_the_serial_proposal_and_errors() {
    let chain = original_parent_chain();
    let state: &State = chain.state();
    assert!(
        state
            .pipeline_parallelism()
            .pool()
            .is_some_and(|pool| pool.current_num_threads() > 1)
    );
    let parent = state.view().latest_block().unwrap().unwrap();
    let count = u64::try_from(MIN_OVERLAPPED_INPUTS).unwrap();
    let inputs: Vec<_> = (0..count)
        .map(|index| accepted_tick(&chain, 2_100 + index))
        .collect();
    let elsewhere = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    // Same height, but not the block that this State executed.
    let foreign = WireBlockBuilder::new(BlockHeader::new(
        parent.header().height(),
        parent.header().prev_block_hash(),
        None,
        2_000,
        99,
    ))
    .build(iroha_data_model::block::BlockSignatures::default());
    let run = |parent: &SignedBlock, inputs: &[AcceptedTransaction<'static>]| {
        let assembly = Assembly {
            parent,
            view: 3,
            cadence: Duration::from_millis(1),
            proposed_time: Duration::from_secs(3),
        };
        assemble(state, assembly, inputs)
            .map(|block| {
                let effects = block.npos_consensus_effects().unwrap();
                assert!(effects.parent_service_commit_qc.is_some());
                block.encode_wire().unwrap()
            })
            .map_err(|error| error.to_string())
    };
    for inputs in [&inputs[..], &inputs[1..]] {
        let overlapped = run(&parent, inputs);
        assert!(overlapped.is_ok());
        assert_eq!(overlapped, elsewhere.install(|| run(&parent, inputs)));
        let refused = run(&foreign, inputs);
        assert!(refused.is_err());
        assert_eq!(refused, elsewhere.install(|| run(&foreign, inputs)));
        // With both faults the proposal's own error comes first, as in the serial order.
        let late = |parent: &SignedBlock| {
            let assembly = Assembly {
                parent,
                view: 3,
                cadence: Duration::from_millis(u64::MAX),
                proposed_time: Duration::from_secs(3),
            };
            assemble(state, assembly, inputs)
                .map(|_| ())
                .map_err(|error| error.to_string())
        };
        let expected = Err(PayloadError::TimeOverflow.to_string());
        assert_ne!(refused.map(|_| ()), expected);
        assert_eq!(late(&foreign), expected);
        assert_eq!(elsewhere.install(|| late(&foreign)), expected);
    }
}

/// Exercise the production pool and compare all charged boundaries to the
/// ordinary proposal builder, including shared-control refusal and retry.
#[test]
fn measured_transfer_ranges_keep_exact_admission_and_retry_backing() {
    // Other tests replace the process-wide instruction registry, which rightly
    // ends range reuse. Only a process of its own can require the fast path.
    if crate::unit_test_support::run_in_isolated_harness(
        "sumeragi::payload::work_tests::measured_transfer_ranges_keep_exact_admission_and_retry_backing",
    ) {
        return;
    }
    use crate::sumeragi::driver::payload_build::{PayloadBuild, PayloadBuildError, ProposalCount};
    use iroha_allocation::{AllocationBudget, ChargedBuffer, ChargedShared};
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::{
        AccountId, AssetDefinitionId, AssetId, NetworkId,
        block::BlockSignatures,
        isi::Transfer,
        transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent, TransactionBuilder},
    };
    use iroha_sumeragi::message::ByteAdmissionError;
    use std::sync::Arc;

    let key = KeyPair::from_seed(vec![21; 32], Algorithm::Ed25519);
    let payer = AccountId::new(key.public_key().clone());
    let asset: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
    let mut tx = TransactionBuilder::new(
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"range test"))),
        payer.clone(),
        FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                asset.clone(),
                1_u64.into(),
            )],
            None,
        ),
    )
    .with_instructions([Transfer::asset_quantity(
        AssetId::of(asset, payer.clone()),
        1_u64,
        payer,
    )]);
    tx.set_creation_time(Duration::from_millis(1));
    let tx = tx.sign(key.private_key());
    let mut builder = WireBlockBuilder::new(BlockHeader::new(
        NonZeroU64::new(2).unwrap(),
        None,
        None,
        2,
        0,
    ));
    for _ in 0..259 {
        builder.push_transaction(tx.clone());
    }
    let block = builder.build(BlockSignatures::default());
    let expected = encode(&block).unwrap();
    let len = expected.len();
    let control = ChargedShared::<ChargedBuffer<u8>>::allocation_layout().size();
    let pool = Arc::new(
        rayon::ThreadPoolBuilder::new()
            .num_threads(3)
            .build()
            .unwrap(),
    );
    pool.install(|| {
        let count = ProposalCount::measure(&block, Some(pool.clone())).unwrap();
        assert_eq!(count.length, len);
        assert!(!count.has_ranges());
    });
    for pooled in [false, true] {
        let measure = || {
            let count = ProposalCount::measure(&block, pooled.then(|| pool.clone())).unwrap();
            assert_eq!(count.length, len);
            assert_eq!(count.has_ranges(), pooled);
            count
        };
        let mut scratch = vec![0xa5; len];
        assert_eq!(measure().try_write(&block, &mut scratch), pooled);
        if pooled {
            assert_eq!(scratch, expected);
        }
        let budget = AllocationBudget::new(len - 1);
        let build = |cap| PayloadBuild::new(&block, budget.clone(), cap);
        assert!(matches!(
            build(len - 1).finish_proposal(Some(measure()), |_| panic!("over cap")),
            Err((_, PayloadBuildError::TooLarge))
        ));
        assert!(matches!(
            build(len).finish_proposal(Some(measure()), |_| panic!("no backing")),
            Err((
                _,
                PayloadBuildError::Admission(ByteAdmissionError::Buffer(_))
            ))
        ));
        assert_eq!(budget.reserved_bytes(), 0);
        budget.set_limit_bytes(len + control - 1);
        let (job, error) = build(len)
            .finish_proposal(Some(measure()), |source| *source)
            .expect_err("control refuses by one byte");
        assert!(matches!(
            error,
            PayloadBuildError::Admission(ByteAdmissionError::ControlAdmission(_))
        ));
        let wire = job.encoded_backing_for_test().unwrap();
        assert_eq!(wire, expected);
        let pointer = wire.as_ptr();
        assert_eq!(budget.reserved_bytes(), len);
        budget.set_limit_bytes(len + control);
        let (_, payload) = job
            .finish_proposal(None, |_| panic!("no re-encoding"))
            .ok()
            .unwrap();
        assert_eq!(payload.as_slice().as_ptr(), pointer);
        assert_eq!(payload.as_slice(), expected);
        assert!(payload.admitted_to(&budget));
        assert_eq!(budget.reserved_bytes(), len + control);
        drop(payload);
        assert_eq!(budget.reserved_bytes(), 0);
    }
}
