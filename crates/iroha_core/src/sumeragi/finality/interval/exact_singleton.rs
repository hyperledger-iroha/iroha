//! Real signed chains exercising an exact singleton and its original source joins.

use super::*;

fn with_sparse_ladder(
    chain: &CertifiedTestChain,
    check: impl FnOnce(
        &NativeFinalityProofSource<'_>,
        &NativeFinalityProofBudget,
        &FinalityPrefixCheckpoints,
        &AtomicBool,
    ),
) {
    let view = chain.state().view();
    let points = FinalityPrefixCheckpoints::new();
    let pool = chain.state().ivm_execution_budget();
    let source = NativeFinalityProofSource::new(
        view.chain_id(),
        view.network_id(),
        view.block_hashes(),
        view.kura(),
    )
    .with_checkpoints(&points, &pool);
    let frames = AllocationBudget::new(2_562_487);
    let owner = test_budget(frames.clone());
    let stop = AtomicBool::new(false);
    for height in [3, 6] {
        drop(build_proof_interval(&source, &owner, &limits(height, height), &stop).unwrap());
    }
    assert_eq!(points.heights(), [3, 6]);
    assert_eq!(frames.reserved_bytes(), 0);
    check(&source, &owner, &points, &stop);
    assert_eq!(frames.reserved_bytes(), 0);
}

#[test]
fn exact_singleton_preserves_output_and_only_reuses_the_identical_completed_height() {
    with_chain_of(7, |chain| {
        with_sparse_ladder(chain, |source, owner, points, stop| {
            let (same, counts) = relation_counts::measure(|| {
                build_proof_interval(source, owner, &limits(6, 6), stop)
            });
            let same = same.unwrap();
            assert!(counts.qcs.is_empty());
            assert!(counts.frames.contains(&3) && counts.frames.contains(&6));
            let expected = super::super::super::build_proof(&chain.state().view(), 6).unwrap();
            assert_eq!(same.proof(0), Some(&expected));
            assert_eq!(
                norito::encode_canonical(same.proof(0).unwrap()).unwrap(),
                norito::encode_canonical(&expected).unwrap()
            );
            assert_eq!(same.from_height(), 6);
            assert_eq!(same.len(), 1);
            assert!(owner.frames().reserved_bytes() > 0);
            drop(same);
            assert_eq!(owner.frames().reserved_bytes(), 0);
            assert_eq!(points.heights(), [3, 6]);
            let (next, counts) = relation_counts::measure(|| {
                build_proof_interval(source, owner, &limits(7, 7), stop)
            });
            drop(next.unwrap());
            assert_eq!(counts.qcs, [7]);
            let (page, counts) = relation_counts::measure(|| {
                build_proof_interval(source, owner, &limits(5, 6), stop)
            });
            assert_eq!(page.unwrap().proof(1), Some(&expected));
            assert_eq!(counts.qcs, [4, 5, 6]);
        });
    });
}

#[test]
fn exact_singleton_refuses_changed_local_quorum_even_on_the_same_header() {
    with_chain_of(6, |chain| {
        with_sparse_ladder(chain, |source, owner, points, stop| {
            chain.corrupt_local_quorum_for_test(6, Signers::BelowQuorum);
            let rejected = build_proof_interval(source, owner, &limits(6, 6), stop);
            assert!(matches!(
                rejected,
                Err(NativeFinalityProofIntervalError::Native(_))
            ));
            assert_eq!(points.heights(), [3]);
        });
    });
}

#[test]
fn exact_singleton_revalidates_and_republishes_another_genuine_local_quorum() {
    with_chain_of(6, |chain| {
        with_sparse_ladder(chain, |source, owner, points, stop| {
            let before = build_proof_interval(source, owner, &limits(6, 6), stop).unwrap();
            let original = chain.committed(6);
            let other = chain.commit_qc(
                6,
                original.core_hash(),
                original.result(),
                Signers::LastThree,
            );
            chain
                .kura()
                .corrupt_commit_certificate_for_testing(
                    NonZeroUsize::new(6).unwrap(),
                    Some(norito::encode_canonical(&other).unwrap()),
                )
                .unwrap();
            let (current, counts) = relation_counts::measure(|| {
                build_proof_interval(source, owner, &limits(6, 6), stop)
            });
            let current = current.unwrap();
            assert_eq!(counts.qcs, [4, 5, 6]);
            assert_eq!(
                current.proof(0).unwrap().block_header,
                before.proof(0).unwrap().block_header
            );
            assert_ne!(
                current.proof(0).unwrap().block_wire,
                before.proof(0).unwrap().block_wire
            );
            assert_eq!(points.heights(), [3, 6]);
            let (again, counts) = relation_counts::measure(|| {
                build_proof_interval(source, owner, &limits(6, 6), stop)
            });
            assert_eq!(again.unwrap().proof(0), current.proof(0));
            assert!(counts.qcs.is_empty());
        });
    });
}

#[test]
fn exact_singleton_rechecks_every_gap_before_and_after_projection() {
    with_chain_of(6, |chain| {
        with_sparse_ladder(chain, |source, owner, points, stop| {
            let (result, counts) = relation_counts::measure(|| {
                build_interval(source, owner, &limits(6, 6), stop, || {
                    chain.corrupt_local_quorum_for_test(4, Signers::BelowQuorum);
                })
            });
            assert!(counts.qcs.is_empty());
            assert!(matches!(
                result,
                Err(NativeFinalityProofIntervalError::Source { .. })
            ));
            assert_eq!(points.heights(), [3]);
        });
    });
    with_chain_of(6, |chain| {
        with_sparse_ladder(chain, |source, owner, points, stop| {
            chain.corrupt_local_quorum_for_test(5, Signers::BelowQuorum);
            let rejected = build_proof_interval(source, owner, &limits(6, 6), stop);
            assert!(matches!(
                rejected,
                Err(NativeFinalityProofIntervalError::Native(_))
            ));
            assert_eq!(points.heights(), [3]);
        });
    });
}

#[test]
fn exact_singleton_enforces_fresh_limits_cancel_and_ownership() {
    with_chain_of(6, |chain| {
        with_sparse_ladder(chain, |source, owner, points, stop| {
            let mut bound = limits(6, 6);
            bound.maximum_response_bytes = 1;
            assert!(matches!(
                build_proof_interval(source, owner, &bound, stop),
                Err(NativeFinalityProofIntervalError::Request)
            ));
            let mut expired = limits(6, 6);
            expired.deadline = Instant::now();
            assert!(matches!(
                build_proof_interval(source, owner, &expired, stop),
                Err(NativeFinalityProofIntervalError::Deadline)
            ));
            let stopped = build_interval(source, owner, &limits(6, 6), stop, || {
                stop.store(true, Ordering::Release);
            });
            assert!(matches!(
                stopped,
                Err(NativeFinalityProofIntervalError::Cancelled)
            ));
            stop.store(false, Ordering::Release);
            let held = owner
                .frames()
                .try_reserve_bytes(owner.frames().limit_bytes())
                .unwrap();
            assert!(matches!(
                build_proof_interval(source, owner, &limits(6, 6), stop),
                Err(NativeFinalityProofIntervalError::Backing(_))
            ));
            drop(held);
            assert_eq!(points.heights(), [3, 6]);
            let foreign = AllocationBudget::new(32 * 1024 * 1024);
            let wrong = source.with_checkpoints(points, &foreign);
            let (cold, counts) = relation_counts::measure(|| {
                build_proof_interval(&wrong, owner, &limits(6, 6), stop)
            });
            drop(cold.unwrap());
            assert_eq!(counts.qcs, [2, 3, 4, 5, 6]);
            assert_eq!(foreign.reserved_bytes(), 0);
            let wrong_network = NetworkId::from_genesis_hash(
                iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"another test network")),
            );
            let wrong = NativeFinalityProofSource {
                network: &wrong_network,
                ..*source
            };
            assert!(matches!(
                build_proof_interval(&wrong, owner, &limits(6, 6), stop),
                Err(NativeFinalityProofIntervalError::Native(
                    NativeFinalityProofRefusal::ForeignGenesis
                ))
            ));
        });
    });
}

#[test]
#[ignore = "local timing trial over real certified history, with the same request budget"]
fn exact_singleton_cost_report() {
    with_chain_of(18, |chain| {
        let view = chain.state().view();
        let pool = chain.state().ivm_execution_budget();
        let points = FinalityPrefixCheckpoints::new();
        let source = NativeFinalityProofSource::new(
            view.chain_id(),
            view.network_id(),
            view.block_hashes(),
            view.kura(),
        )
        .with_checkpoints(&points, &pool);
        let owner = test_budget(AllocationBudget::new(2_562_487));
        let stop = AtomicBool::new(false);
        let run = |label, height, qcs| {
            let started = Instant::now();
            let (interval, counts) = relation_counts::measure(|| {
                build_proof_interval(&source, &owner, &limits(height, height), &stop)
            });
            let elapsed = started.elapsed();
            let proof = interval.unwrap();
            assert_eq!(counts.qcs.len(), qcs);
            let digest = Hash::new(&proof.proof(0).unwrap().block_wire);
            eprintln!(
                "{label} height={height} qcs={qcs} elapsed_us={}",
                elapsed.as_micros()
            );
            digest
        };
        run("cold", 5, 4);
        for _ in 0..5 {
            points.forget_from(6, &pool);
            let gap = run("full_gap", 17, 12);
            assert_eq!(gap, run("same_cut", 17, 0));
            let adjacent = run("new_tip", 18, 1);
            assert_eq!(adjacent, run("same_tip", 18, 0));
        }
    });
}
