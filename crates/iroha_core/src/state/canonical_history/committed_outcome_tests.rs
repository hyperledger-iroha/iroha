//! The bounded committed-outcome reader agrees with the full carrier, reads no transaction
//! body, keeps its bounds exact and refuses substituted frames.

use super::*;
use crate::{
    state::{State, World},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_allocation::{AllocationBudget, AllocationRefusal};
use iroha_data_model::{
    Level,
    isi::{InstructionBox, Log, Unregister},
    transaction::{
        SignedTransaction,
        signed::{
            SealedTransactionCommitmentPayload, SealedTransactionReveal,
            SignedSealedTransactionCommitment, compute_sealed_transaction_commitment,
        },
    },
};
use norito::{DecodeLimits, core::DecodeBudgetContext};

const WORK: u64 = 500;
const BYTES: u64 = 1 << 30;

#[test]
fn lifecycle_committed_outcome_joins_both_carriers_without_changing_source_checks() {
    use iroha_data_model::block::execution_output::{
        NetworkExecutionOutputV2, TriggerLifecycleEffectsV1,
    };
    for lifecycle in [false, true] {
        for applied in [false, true] {
            let mut output = ExecutionOutputV1::network_output_limit_rejection(3);
            let ExecutionOutputV1::Network(row) = &mut output else {
                unreachable!()
            };
            if applied {
                row.result = iroha_data_model::transaction::TransactionResult::new(Ok(Vec::new()));
            }
            let expected = row
                .result
                .0
                .clone()
                .map(drop)
                .map_err(ProfiledTransactionRejection::Baseline);
            if lifecycle {
                let ExecutionOutputV1::Network(execution) = output else {
                    unreachable!()
                };
                output = ExecutionOutputV1::NetworkWithLifecycle(NetworkExecutionOutputV2 {
                    execution,
                    trigger_lifecycle: TriggerLifecycleEffectsV1::Complete {
                        effects: Vec::new(),
                    },
                });
            }
            assert_eq!(matched_network_result(output.clone(), 3).unwrap(), expected);
            assert_eq!(
                conversion(matched_network_result(output, 2).unwrap_err()),
                "matched Network output names another input"
            );
        }
    }
}

#[test]
fn committed_c10_outcome_keeps_its_rejection_and_refuses_another_source() {
    use iroha_data_model::{
        block::execution_output::ExecutionOutputC10V1,
        ivm_c10::{
            IvmAdmissionErrorC10V1, TransactionRejectionReasonC10V1, TransactionResultC10V1,
            ValidationFailC10V1,
        },
    };
    let reason = TransactionRejectionReasonC10V1::Validation(ValidationFailC10V1::IvmAdmission(
        IvmAdmissionErrorC10V1::MaxCyclesWithoutZk(17),
    ));
    let output = ExecutionOutputV1::C10(ExecutionOutputC10V1 {
        source: ExecutionSourceC10V1::Network(2),
        result: TransactionResultC10V1(Err(reason.clone()), vec![], None, Default::default()),
        completions: vec![],
        trigger_lifecycle: None,
    });
    assert_eq!(
        matched_network_result(output.clone(), 2).unwrap(),
        Err(ProfiledTransactionRejection::C10(reason))
    );
    assert_eq!(
        conversion(matched_network_result(output, 1).unwrap_err()),
        "matched Network output names another input"
    );
}

fn read_budget(frames: usize, decoded: usize) -> CanonicalHistoryReadBudget {
    CanonicalHistoryReadBudget::new(
        AllocationBudget::new(frames),
        DecodeBudgetContext::new(DecodeLimits::new(
            decoded,
            decoded,
            decoded,
            decoded,
            norito::core::MAX_VALUE_NESTING_DEPTH,
        )),
    )
}

fn generous() -> CanonicalHistoryReadBudget {
    read_budget(256 << 20, usize::MAX)
}

/// One applied `Log` of `log_bytes` and one rejected input committed together at height 2.
fn outcome_chain(log_bytes: usize) -> (CertifiedTestChain, Vec<SignedTransaction>) {
    let config = TestChainConfig::new(World::new(), 0);
    let signer = config.genesis_key.clone();
    let mut chain = CertifiedTestChain::start(config).unwrap();
    let applied = chain.sign(
        &signer,
        [InstructionBox::from(Log::new(
            Level::INFO,
            "x".repeat(log_bytes),
        ))],
        1001,
    );
    let rejected = chain.sign(
        &signer,
        [InstructionBox::from(Unregister::domain(
            iroha_model_base::domain::DomainId::try_new("missing_outcome_domain", "universal")
                .unwrap(),
        ))],
        1002,
    );
    assert_eq!(
        chain.commit(vec![applied.clone(), rejected.clone()]),
        vec![true, false]
    );
    (chain, vec![applied, rejected])
}

/// The matched results of the complete checkpoint carrier, as the outcome kernel reads them.
fn full_results(
    state: &State,
    height: NonZeroUsize,
    identity: &HashOf<TransactionEntrypoint>,
) -> Vec<Result<(), iroha_data_model::block::execution_output::ProfiledTransactionRejection>> {
    let budget = generous();
    let carrier = state
        .read_executed_carrier_from_checkpoints(height, WORK, BYTES, &budget)
        .unwrap();
    let mut results = Vec::new();
    carrier
        .visit_network_transactions(carrier.block().hash(), |entrypoint, result| {
            let alias = matches!(
                entrypoint,
                TransactionEntrypoint::SealedReveal(reveal)
                    if &reveal.signed_transaction().hash_as_entrypoint() == identity
            );
            if &entrypoint.hash() == identity || alias {
                results.push(result.as_ref().map(drop).map_err(|r| r.into_owned()));
            }
        })
        .unwrap();
    results
}

fn bounded(
    state: &State,
    height: NonZeroUsize,
    identity: &HashOf<TransactionEntrypoint>,
    budget: &CanonicalHistoryReadBudget,
) -> Result<CommittedNetworkOutcome, ReadError> {
    state.read_committed_network_outcome(height, identity, WORK, BYTES, budget)
}

fn conversion(error: ReadError) -> String {
    match error {
        ReadError::Execution(ExecutionAttemptError::Rejected(QueryExecutionFail::Conversion(
            message,
        ))) => message,
        other => panic!("expected a completed conversion rejection: {other:?}"),
    }
}

#[test]
fn compact_length_decoder_matches_the_norito_writer_and_refuses_noncanonical_forms() {
    for value in [
        0_u64,
        1,
        127,
        128,
        255,
        16_383,
        16_384,
        (1 << 21) - 1,
        1 << 21,
        u64::from(u32::MAX),
        u64::MAX - 1,
        u64::MAX,
    ] {
        let mut encoded = Vec::new();
        norito::core::write_varint_len_to_vec(&mut encoded, value);
        let used = encoded.len();
        assert!(used <= longest_compact_len_prefix());
        // Bytes after the prefix belong to the next field and are not consumed.
        encoded.extend_from_slice(&[0xAA, 0x01]);
        assert_eq!(decode_compact_len(&encoded), Some((value, used)), "{value}");
    }
    let overflow = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x02];
    for refused in [
        &[][..],
        &[0x80],
        &[0x80, 0x00],
        &[0x81, 0x80, 0x00],
        &[0xFF; 10],
        &overflow,
    ] {
        assert_eq!(decode_compact_len(refused), None, "{refused:?}");
    }
}

#[test]
fn bounded_outcome_matches_applied_and_rejected_inputs_and_refuses_unresolved_identity() {
    let (chain, transactions) = outcome_chain(16);
    let state = chain.state();
    let height = NonZeroUsize::new(2).unwrap();
    let header = chain.committed(2).block().header();
    let budget = read_budget(1 << 20, 16 << 20);
    for (transaction, applied) in transactions.iter().zip([true, false]) {
        let identity = transaction.hash_as_entrypoint();
        let outcome = bounded(state, height, &identity, &budget).unwrap();
        assert_eq!(outcome.header(), &header);
        assert_eq!(
            outcome.matched_results(),
            full_results(state, height, &identity).as_slice()
        );
        let [result] = outcome.matched_results() else {
            panic!("one exact Network input")
        };
        assert_eq!(result.is_ok(), applied);
    }
    let absent = HashOf::from_untyped_unchecked(Hash::new(b"absent bounded outcome identity"));
    assert_eq!(
        conversion(bounded(state, height, &absent, &budget).unwrap_err()),
        "committed Network identity has no authenticated outcome"
    );
    assert_eq!(
        budget.frames().reserved_bytes(),
        0,
        "no window outlives the read"
    );
}

#[test]
fn bounded_outcome_reads_a_transaction_larger_than_its_frame_pool_without_its_body() {
    let log_bytes = 3 << 20;
    let (chain, transactions) = outcome_chain(log_bytes);
    let state = chain.state();
    let height = NonZeroUsize::new(2).unwrap();
    let wire_len = chain
        .kura()
        .canonical_block_wire_bytes_for_testing(height)
        .unwrap()
        .len();
    assert!(wire_len > log_bytes);
    let pool = 256 << 10;
    let budget = read_budget(pool, 4 << 20);
    let expected: Vec<_> = transactions
        .iter()
        .map(|transaction| full_results(state, height, &transaction.hash_as_entrypoint()))
        .collect();
    chain.kura().reset_canonical_query_reads_for_test();
    for (transaction, expected) in transactions.iter().zip(expected) {
        let outcome = bounded(state, height, &transaction.hash_as_entrypoint(), &budget).unwrap();
        assert_eq!(outcome.matched_results(), expected.as_slice());
    }
    let (windows, bytes) = chain.kura().canonical_query_reads_for_test();
    assert!(
        bytes < u64::try_from(pool).unwrap(),
        "two bounded reads loaded {bytes} bytes in {windows} windows of a {wire_len}-byte frame"
    );
    // The whole-carrier reader cannot hold this frame in the same read budget: the frame
    // alone exceeds the pool, which is a demand that can never fit rather than a busy pool.
    let refused = state.read_executed_carrier_from_checkpoints(height, WORK, BYTES, &budget);
    let Err(ExecutionAttemptError::Deferred(deferred)) = refused else {
        panic!("the full carrier must be refused locally: {refused:?}");
    };
    assert!(
        matches!(
            deferred.allocation_refusal(),
            Some(AllocationRefusal::ExceedsLimit { requested_bytes, limit_bytes })
                if *requested_bytes == wire_len && *limit_bytes == pool
        ),
        "{deferred:?}"
    );
}

#[test]
fn bounded_outcome_walks_successor_certificates_and_records_their_identities() {
    let (mut chain, transactions) = outcome_chain(16);
    for _ in 0..3 {
        chain.commit(Vec::new());
    }
    assert_eq!(chain.height(), 5);
    let state = chain.state();
    let height = NonZeroUsize::new(2).unwrap();
    let budget = generous();
    for transaction in &transactions {
        let identity = transaction.hash_as_entrypoint();
        let outcome = bounded(state, height, &identity, &budget).unwrap();
        assert_eq!(
            outcome.matched_results(),
            full_results(state, height, &identity).as_slice()
        );
    }
    let recorded: Vec<u64> = chain
        .kura()
        .history_checkpoints()
        .candidates(2, 5)
        .into_iter()
        .map(|(height, _)| height)
        .collect();
    assert!(recorded.contains(&2), "{recorded:?}");
}

#[test]
fn bounded_outcome_cumulative_decoder_refusal_can_succeed_on_identical_retry() {
    let (mut chain, transactions) = outcome_chain(16);
    for _ in 0..6 {
        chain.commit(Vec::new());
    }
    let state = chain.state();
    let height = NonZeroUsize::new(2).unwrap();
    let identity = transactions[0].hash_as_entrypoint();
    // Measure the exact target and one authenticated successor. This budget can
    // advance each retry by at least one height without funding the entire cold walk.
    chain.kura().history_checkpoints().clear();
    // The full carrier can authenticate this empty successor without asserting an outcome
    // for our target identity. Its checkpoint seeds the measured two-frame descent.
    state
        .read_executed_carrier_from_checkpoints(
            NonZeroUsize::new(3).unwrap(),
            WORK,
            BYTES,
            &generous(),
        )
        .unwrap();
    let measured = DecodeBudgetContext::new(DecodeLimits::new(
        usize::MAX,
        usize::MAX,
        usize::MAX,
        usize::MAX,
        norito::core::MAX_VALUE_NESTING_DEPTH,
    ));
    let measuring_budget =
        CanonicalHistoryReadBudget::new(AllocationBudget::new(1 << 20), measured.clone());
    let expected = bounded(state, height, &identity, &measuring_budget).unwrap();
    let limit = usize::try_from(measured.consumed_allocated_bytes()).unwrap();
    assert!(limit > 0);

    chain.kura().history_checkpoints().clear();
    let mut refusals = 0;
    // Every attempt is the same query with the same limits and a fresh request owner.
    // A refused descent retains the identities it did authenticate, so later attempts
    // can start closer to the target without changing the request or its budget.
    for _ in 0..=chain.height() {
        let context = DecodeBudgetContext::new(DecodeLimits::new(
            usize::MAX,
            usize::MAX,
            usize::MAX,
            limit,
            norito::core::MAX_VALUE_NESTING_DEPTH,
        ));
        let budget = CanonicalHistoryReadBudget::new(AllocationBudget::new(1 << 20), context);
        match bounded(state, height, &identity, &budget) {
            Ok(outcome) => {
                assert!(
                    refusals > 0,
                    "a cold descent must exceed the short-walk budget"
                );
                assert_eq!(outcome.matched_results(), expected.matched_results());
                return;
            }
            Err(ReadError::Execution(ExecutionAttemptError::Deferred(deferred))) => {
                assert!(
                    matches!(
                        deferred
                            .decode_refusal()
                            .map(norito::core::DecodeLocalRefusal::resource_error),
                        Some(norito::core::DecodeResourceError::TotalAllocationExceeded { .. })
                    ),
                    "{deferred:?}"
                );
                refusals += 1;
            }
            Err(other) => panic!("unexpected completed refusal: {other:?}"),
        }
    }
    panic!("identical retries failed to finish the checkpoint descent");
}

/// A sealed commitment at height 2 and its applied reveal at height 3. Returns the chain, the
/// revealed signed transaction and the reveal's outer identity.
fn sealed_reveal_chain() -> (
    CertifiedTestChain,
    SignedTransaction,
    HashOf<TransactionEntrypoint>,
) {
    let config = TestChainConfig::new(World::new(), 1_000);
    let genesis = config.genesis_key.clone();
    let mut chain = CertifiedTestChain::start(config).unwrap();
    let signed = chain.sign(
        &genesis,
        [InstructionBox::from(Log::new(
            Level::INFO,
            "bounded sealed outcome".into(),
        ))],
        1_001,
    );
    let salt = [0xA7; 32];
    let commitment = compute_sealed_transaction_commitment(&chain.network_id(), &signed, salt, 4);
    let sealed = SignedSealedTransactionCommitment::sign(
        SealedTransactionCommitmentPayload::new(
            chain.network_id(),
            signed.authority().clone(),
            commitment,
            3,
            4,
            None,
        ),
        genesis.private_key(),
    );
    chain.commit_entrypoints(vec![TransactionEntrypoint::SealedCommitment(sealed)]);
    let reveal = TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
        commitment,
        signed.clone(),
        salt,
    ));
    let reveal_hash = reveal.hash();
    let committed = chain.commit_entrypoints(vec![reveal]);
    assert!(
        committed
            .block()
            .network_output_at(0)
            .unwrap()
            .1
            .result
            .0
            .is_ok()
    );
    (chain, signed, reveal_hash)
}

#[test]
fn bounded_outcome_resolves_a_sealed_reveal_by_outer_identity_and_signed_alias() {
    let (chain, signed, reveal_hash) = sealed_reveal_chain();
    let alias = signed.hash_as_entrypoint();
    assert_ne!(alias, reveal_hash);
    let state = chain.state();
    let height = NonZeroUsize::new(3).unwrap();
    for identity in [reveal_hash, alias] {
        let outcome = bounded(state, height, &identity, &generous()).unwrap();
        assert_eq!(
            outcome.matched_results(),
            full_results(state, height, &identity).as_slice()
        );
        assert!(matches!(outcome.matched_results(), [Ok(())]));
    }
}

fn external(
    state: &State,
    height: NonZeroUsize,
    transaction: &SignedTransaction,
    budget: &CanonicalHistoryReadBudget,
) -> Result<Option<CommittedExternalExecution>, ReadError> {
    state.read_committed_external_execution(height, transaction.hash(), WORK, BYTES, budget)
}

#[test]
fn external_execution_reads_one_small_transaction_beside_blocks_larger_than_its_pool() {
    let large = 3 << 20;
    let config = TestChainConfig::new(World::new(), 0);
    let signer = config.genesis_key.clone();
    let mut chain = CertifiedTestChain::start(config).unwrap();
    let log = |chain: &CertifiedTestChain, bytes: usize, at: u64| {
        let text = "x".repeat(bytes);
        chain.sign(
            &signer,
            [InstructionBox::from(Log::new(Level::INFO, text))],
            at,
        )
    };
    let block = vec![
        log(&chain, large, 1001),
        log(&chain, 16, 1002),
        chain.sign(
            &signer,
            [InstructionBox::from(Unregister::domain(
                iroha_model_base::domain::DomainId::try_new("missing_execution", "universal")
                    .unwrap(),
            ))],
            1003,
        ),
    ];
    assert_eq!(chain.commit(block.clone()), [true, true, false]);
    let after = log(&chain, large, 2001);
    chain.commit(vec![after.clone()]);
    // A restart keeps no recent checkpoint, so the walk crosses the large successor.
    chain.kura().clear_history_checkpoints_for_testing();
    let state = chain.state();
    let height = NonZeroUsize::new(2).unwrap();
    let pool = 256 << 10;
    let budget = read_budget(pool, 4 << 20);
    for index in [1, 2] {
        let found = external(state, height, &block[index], &budget)
            .unwrap()
            .expect("one external transaction");
        let committed = chain.committed(2);
        assert_eq!(found.header(), &committed.block().header());
        assert_eq!(found.transaction(), &block[index]);
        let output = &committed.block().execution_outputs()[index];
        assert_eq!(&found.output, output);
        assert_eq!(found.result().is_err(), index == 2);
    }
    // The input list is authenticated, so absence is an answer and not a refusal.
    assert!(external(state, height, &after, &budget).unwrap().is_none());
    assert_eq!(budget.frames().reserved_bytes(), 0);
    // Only a transaction that is itself too large for the pool is refused.
    let refused = external(state, height, &block[0], &read_budget(pool, 4 << 20));
    let Err(ReadError::Execution(ExecutionAttemptError::Deferred(deferred))) = refused else {
        panic!("a transaction above the whole pool must be refused");
    };
    assert!(
        matches!(
            deferred.allocation_refusal(),
            Some(AllocationRefusal::ExceedsLimit { requested_bytes, limit_bytes })
                if *requested_bytes > large && *limit_bytes == pool
        ),
        "{deferred:?}"
    );
}

#[test]
fn external_execution_does_not_accept_a_sealed_reveal() {
    let (chain, signed, reveal) = sealed_reveal_chain();
    let height = NonZeroUsize::new(3).unwrap();
    assert!(
        bounded(
            chain.state(),
            height,
            &signed.hash_as_entrypoint(),
            &generous()
        )
        .is_ok()
    );
    assert!(
        external(chain.state(), height, &signed, &generous())
            .unwrap()
            .is_none()
    );
    // The outer identity of the reveal is an input of this block, but of another kind.
    let found = chain
        .state()
        .read_committed_target(height, WORK, BYTES, &generous(), |target| {
            target.external_execution(&reveal)
        })
        .unwrap();
    assert!(found.1.is_none());
}

#[test]
fn external_execution_refuses_a_substituted_transaction() {
    let (chain, transactions) = outcome_chain(16);
    let height = NonZeroUsize::new(2).unwrap();
    let wire = chain
        .kura()
        .canonical_block_wire_bytes_for_testing(height)
        .unwrap();
    // Another creation time is well formed and no inner checksum covers it, so nothing but the
    // committed input hash can tell.
    let payload = norito::codec::encode_adaptive(transactions[0].payload());
    let start = wire
        .windows(payload.len())
        .position(|window| window == payload.as_slice())
        .expect("the applied payload appears verbatim in the frame");
    let created = 1001_u64.to_le_bytes();
    let positions: Vec<_> = payload
        .windows(created.len())
        .enumerate()
        .filter_map(|(index, bytes)| (bytes == created).then_some(index))
        .collect();
    let [position] = positions.as_slice() else {
        panic!("the creation time must occur exactly once: {positions:?}");
    };
    chain.kura().overwrite_native_frame_bytes_for_test(
        height,
        u64::try_from(start + position).unwrap(),
        &1003_u64.to_le_bytes(),
    );
    let read = |index: usize| external(chain.state(), height, &transactions[index], &generous());
    assert_eq!(
        conversion(read(0).unwrap_err()),
        "Network input differs from its committed input hash"
    );
    // The outcome of the other transaction does not depend on the damaged body.
    assert!(read(1).unwrap().is_some());
}

#[test]
fn bounded_outcome_refuses_a_substituted_sealed_reveal_instead_of_resolving_its_alias() {
    let (chain, signed, reveal_hash) = sealed_reveal_chain();
    let alias = signed.hash_as_entrypoint();
    let state = chain.state();
    let height = NonZeroUsize::new(3).unwrap();
    let wire = chain
        .kura()
        .canonical_block_wire_bytes_for_testing(height)
        .unwrap();
    // Flip one byte of the revealed payload: its alias would change, and nothing but the
    // whole reveal's committed input hash can tell.
    let payload = norito::codec::encode_adaptive(signed.payload());
    let position = wire
        .windows(payload.len())
        .position(|window| window == payload.as_slice())
        .expect("the revealed payload appears verbatim in the frame");
    let flipped = position + payload.len() / 2;
    chain.kura().overwrite_native_frame_bytes_for_test(
        height,
        u64::try_from(flipped).unwrap(),
        &[wire[flipped] ^ 1],
    );
    for identity in [reveal_hash, alias] {
        let error = bounded(state, height, &identity, &generous()).unwrap_err();
        assert_eq!(
            conversion(error),
            "sealed reveal differs from its committed Network input hash"
        );
    }
}

#[test]
fn bounded_outcome_reads_an_evicted_target_frame() {
    let (chain, transactions) = outcome_chain(16);
    let state = chain.state();
    let height = NonZeroUsize::new(2).unwrap();
    let expected: Vec<_> = transactions
        .iter()
        .map(|transaction| full_results(state, height, &transaction.hash_as_entrypoint()))
        .collect();
    chain.kura().evict_native_frame_for_test(height);
    for (transaction, expected) in transactions.iter().zip(expected) {
        let outcome = bounded(
            state,
            height,
            &transaction.hash_as_entrypoint(),
            &generous(),
        )
        .unwrap();
        assert_eq!(outcome.matched_results(), expected.as_slice());
    }
}

#[test]
fn bounded_outcome_refuses_a_substituted_unmatched_output_instead_of_answering() {
    let (chain, transactions) = outcome_chain(16);
    let state = chain.state();
    let height = NonZeroUsize::new(2).unwrap();
    let wire = chain
        .kura()
        .canonical_block_wire_bytes_for_testing(height)
        .unwrap();
    // The rejected input's output is hashed but never decoded when the applied one is read.
    let rejected = chain.committed(2).block().execution_outputs()[1].clone();
    let encoded = norito::codec::encode_adaptive(&rejected);
    let position = wire
        .windows(encoded.len())
        .position(|window| window == encoded.as_slice())
        .expect("the canonical output bytes appear verbatim in the frame");
    let last = position + encoded.len() - 1;
    chain.kura().overwrite_native_frame_bytes_for_test(
        height,
        u64::try_from(last).unwrap(),
        &[wire[last] ^ 1],
    );
    let error = bounded(
        state,
        height,
        &transactions[0].hash_as_entrypoint(),
        &generous(),
    )
    .unwrap_err();
    assert_eq!(
        conversion(error),
        "execution outputs differ from the certified output commitment"
    );
}

#[test]
fn bounded_outcome_work_and_byte_bounds_are_exact() {
    let (chain, transactions) = outcome_chain(16);
    let state = chain.state();
    let height = NonZeroUsize::new(2).unwrap();
    let identity = transactions[0].hash_as_entrypoint();
    let budget = generous();
    chain.kura().reset_canonical_query_reads_for_test();
    bounded(state, height, &identity, &budget).unwrap();
    let (_, read) = chain.kura().canonical_query_reads_for_test();
    // One walked frame plus max(two inputs, two outputs) rows is the complete work.
    let work = 3;
    let read_with = |max_work, max_bytes| {
        state.read_committed_network_outcome(height, &identity, max_work, max_bytes, &budget)
    };
    read_with(work, read).unwrap();
    assert!(matches!(
        read_with(work - 1, read),
        Err(ReadError::TargetWorkBudgetExceeded {
            required: 3,
            limit: 2
        })
    ));
    for (max_work, max_bytes) in [(work, read - 1), (0, read)] {
        assert!(matches!(
            read_with(max_work, max_bytes),
            Err(ReadError::Execution(ExecutionAttemptError::Rejected(
                QueryExecutionFail::GasBudgetExceeded
            )))
        ));
    }
}

#[test]
fn bounded_outcome_refuses_genesis_and_a_contradicted_journal() {
    let (chain, transactions) = outcome_chain(16);
    let state = chain.state();
    let identity = transactions[0].hash_as_entrypoint();
    let genesis = bounded(state, NonZeroUsize::MIN, &identity, &generous()).unwrap_err();
    assert!(conversion(genesis).contains("height-two successor"));
    let mut journal = state.block_hashes.block_and_revert();
    journal.push_for_tests(HashOf::from_untyped_unchecked(Hash::new(
        b"contradicted bounded outcome journal",
    )));
    journal.commit_for_tests();
    let contradicted =
        bounded(state, NonZeroUsize::new(2).unwrap(), &identity, &generous()).unwrap_err();
    assert_eq!(
        conversion(contradicted),
        "native execution parent contradicts State hash at 2"
    );
}

#[test]
fn bounded_outcome_refuses_a_substituted_reveal_variant_instead_of_alias_absence() {
    let (chain, signed, outer_identity) = sealed_reveal_chain();
    let height = NonZeroUsize::new(3).unwrap();
    let wire = chain
        .kura()
        .canonical_block_wire_bytes_for_testing(height)
        .unwrap();
    let reveal =
        norito::codec::encode_adaptive(&chain.committed(3).block().external_entrypoints_slice()[0]);
    let position = wire
        .windows(reveal.len())
        .position(|window| window == reveal.as_slice())
        .expect("the reveal appears verbatim in its original frame");
    assert_eq!(
        &wire[position..position + size_of::<u32>()],
        &EntrypointTag::SealedReveal.wire()
    );
    // No accepted non-reveal tag may turn an unresolved committed alias into
    // an authenticated empty result. Positive outer-identity outcomes remain unchanged.
    for tag in [
        EntrypointTag::External,
        EntrypointTag::SealedCommitment,
        EntrypointTag::AnonymousBallot,
    ] {
        chain.kura().overwrite_native_frame_bytes_for_test(
            height,
            u64::try_from(position).unwrap(),
            &tag.wire(),
        );
        let error = bounded(
            chain.state(),
            height,
            &signed.hash_as_entrypoint(),
            &generous(),
        )
        .unwrap_err();
        assert_eq!(
            conversion(error),
            "committed Network identity has no authenticated outcome"
        );
        let outer = bounded(chain.state(), height, &outer_identity, &generous()).unwrap();
        assert!(matches!(outer.matched_results(), [Ok(())]));
    }
}

#[test]
fn bounded_outcome_scans_known_and_retired_tags_even_for_other_network_inputs() {
    let (chain, transactions) = outcome_chain(16);
    let height = NonZeroUsize::new(2).unwrap();
    let expected = transactions
        .iter()
        .map(|transaction| full_results(chain.state(), height, &transaction.hash_as_entrypoint()))
        .collect::<Vec<_>>();
    let wire = chain
        .kura()
        .canonical_block_wire_bytes_for_testing(height)
        .unwrap();
    let entrypoint =
        norito::codec::encode_adaptive(&chain.committed(2).block().external_entrypoints_slice()[1]);
    let position = wire
        .windows(entrypoint.len())
        .position(|window| window == entrypoint.as_slice())
        .expect("the second input appears verbatim in its original frame");

    // Pin the parser's known tag to a canonical structural carrier. This does not
    // admit or execute a ballot, or assert proof validity: only its tag is copied
    // into an ordinary input whose original hash and result remain authenticated.
    let anonymous =
        norito::codec::encode_adaptive(&crate::tx::anonymous_ballot_tests::entrypoint());
    let tag = &anonymous[..size_of::<u32>()];
    assert_eq!(tag, EntrypointTag::AnonymousBallot.wire());
    chain.kura().overwrite_native_frame_bytes_for_test(
        height,
        u64::try_from(position).unwrap(),
        tag,
    );
    for (transaction, expected) in transactions.iter().zip(&expected) {
        let outcome = bounded(
            chain.state(),
            height,
            &transaction.hash_as_entrypoint(),
            &generous(),
        )
        .unwrap();
        assert_eq!(outcome.matched_results(), expected.as_slice());
    }

    // Every input is still scanned even when the first ordinary identity already
    // matches. Retired tag 3 and unknown tags remain invalid for both identities.
    for tag in [3_u32, 5, u32::MAX] {
        chain.kura().overwrite_native_frame_bytes_for_test(
            height,
            u64::try_from(position).unwrap(),
            &tag.to_le_bytes(),
        );
        for transaction in &transactions {
            let error = bounded(
                chain.state(),
                height,
                &transaction.hash_as_entrypoint(),
                &generous(),
            )
            .unwrap_err();
            assert_eq!(conversion(error), "Network input has an unknown variant");
        }
    }
}

#[test]
fn bounded_outcome_checks_input_work_before_inspecting_entrypoint_bodies() {
    let (chain, transactions) = outcome_chain(16);
    let height = NonZeroUsize::new(2).unwrap();
    let wire = chain
        .kura()
        .canonical_block_wire_bytes_for_testing(height)
        .unwrap();
    let entrypoint =
        norito::codec::encode_adaptive(&chain.committed(2).block().external_entrypoints_slice()[0]);
    let position = wire
        .windows(entrypoint.len())
        .position(|window| window == entrypoint.as_slice())
        .expect("the entrypoint appears verbatim in its original frame");
    chain.kura().overwrite_native_frame_bytes_for_test(
        height,
        u64::try_from(position).unwrap(),
        &u32::MAX.to_le_bytes(),
    );
    // One frame plus two input rows needs three work units. Refuse either smaller
    // allowance before inspecting the malformed entrypoint's tag or payload.
    for max_work in [1, 2] {
        let result = chain.state().read_committed_network_outcome(
            height,
            &transactions[0].hash_as_entrypoint(),
            max_work,
            BYTES,
            &generous(),
        );
        assert!(
            matches!(
                result,
                Err(ReadError::TargetWorkBudgetExceeded { required: 3, limit })
                    if limit == max_work
            ),
            "over-budget input rows must not be inspected: {result:?}"
        );
    }
    // At the exact allowance the reader reaches the malformed tag. This prevents
    // a permanently rejecting implementation from satisfying the refusal control.
    let exact = chain
        .state()
        .read_committed_network_outcome(
            height,
            &transactions[0].hash_as_entrypoint(),
            3,
            BYTES,
            &generous(),
        )
        .unwrap_err();
    assert_eq!(conversion(exact), "Network input has an unknown variant");
}

#[test]
fn bounded_outcome_per_item_refusal_identifies_target_and_skippable_ancestry() {
    use crate::execution_attempt::ExecutionPhase;

    let (mut chain, transactions) = outcome_chain(16);
    chain.commit(Vec::new());
    let certificate_bytes =
        norito::codec::encode_adaptive(chain.committed(3).block().commit_certificate().unwrap())
            .len();
    let frames = certificate_bytes - 1;
    let target_identity = chain.committed(3).block().external_entrypoints_slice()[0].hash();
    for (height, identity, expected_phase) in [
        (
            2,
            transactions[0].hash_as_entrypoint(),
            ExecutionPhase::HistoryAncestry,
        ),
        (3, target_identity, ExecutionPhase::HistoryTarget),
    ] {
        chain.kura().clear_history_checkpoints_for_testing();
        let refused = bounded(
            chain.state(),
            NonZeroUsize::new(height).unwrap(),
            &identity,
            &read_budget(frames, usize::MAX),
        )
        .unwrap_err();
        let ReadError::Execution(ExecutionAttemptError::Deferred(original)) = refused else {
            panic!("the original certificate window must be refused locally");
        };
        assert_eq!(original.phase(), Some(expected_phase));
        assert!(matches!(
            original.allocation_refusal(),
            Some(AllocationRefusal::ExceedsLimit {
                requested_bytes,
                limit_bytes,
            }) if *requested_bytes == certificate_bytes && *limit_bytes == frames
        ));
    }
    // A verified checkpoint still requires the target's own certificate on every read.
    assert!(
        !full_results(
            chain.state(),
            NonZeroUsize::new(3).unwrap(),
            &target_identity,
        )
        .is_empty()
    );
    let refused = bounded(
        chain.state(),
        NonZeroUsize::new(3).unwrap(),
        &target_identity,
        &read_budget(frames, usize::MAX),
    )
    .unwrap_err();
    assert!(matches!(
        refused,
        ReadError::Execution(ExecutionAttemptError::Deferred(original))
            if original.phase() == Some(ExecutionPhase::HistoryTarget)
                && matches!(original.allocation_refusal(),
                    Some(AllocationRefusal::ExceedsLimit { .. }))
    ));
}

#[test]
fn bounded_outcome_refuses_a_substituted_input_identity_before_returning_its_result() {
    let (chain, transactions) = outcome_chain(16);
    let height = NonZeroUsize::new(2).unwrap();
    let original_identity = transactions[0].hash_as_entrypoint();
    let original = bounded(chain.state(), height, &original_identity, &generous()).unwrap();
    assert!(matches!(original.matched_results(), [Ok(())]));
    let wire = chain
        .kura()
        .canonical_block_wire_bytes_for_testing(height)
        .unwrap();
    let committed = chain.committed(2);
    let context = &committed.block().execution_context().unwrap().external[0];
    let encoded = norito::codec::encode_adaptive(context);
    let positions: Vec<_> = wire
        .windows(encoded.len())
        .enumerate()
        .filter_map(|(index, bytes)| (bytes == encoded.as_slice()).then_some(index))
        .collect();
    assert_eq!(
        positions.len(),
        1,
        "the original input context must occur exactly once"
    );
    let fabricated = HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::new(
        b"adversarial substituted committed input identity",
    ));
    assert_ne!(fabricated, original_identity);
    let mut replacement = context.clone();
    replacement.entrypoint_hash = fabricated;
    let replacement = norito::codec::encode_adaptive(&replacement);
    assert_eq!(replacement.len(), encoded.len());
    // Corrupt only the stored input-context row. The original durable header and
    // native commit certificate remain unchanged; no new finality is fabricated.
    chain.kura().overwrite_native_frame_bytes_for_test(
        height,
        u64::try_from(positions[0]).unwrap(),
        &replacement,
    );
    let error = bounded(chain.state(), height, &fabricated, &generous())
        .expect_err("substituted Network identity must not inherit the original committed output");
    let message = conversion(error);
    assert!(
        message == "execution context differs from the Network inputs committed by the header"
            || message == "certified input commitment differs from the committed Network inputs",
        "either authenticated input-root anchor must reject the substitution: {message}",
    );
}

#[test]
fn certified_target_work_checks_intrinsic_minimum_and_overflow() {
    let mut work = SourceWork {
        blocks: 2,
        bytes: 0,
        max_blocks: 3,
        max_bytes: BYTES,
    };
    // Removable ancestry is not part of the target's certified minimum.
    work.certified_target_rows(2, 2).unwrap();
    assert!(matches!(
        work.rows(2, 2),
        Err(ReadError::Execution(ExecutionAttemptError::Rejected(
            QueryExecutionFail::GasBudgetExceeded
        )))
    ));
    assert!(matches!(
        work.certified_target_rows(2, 3),
        Err(ReadError::TargetWorkBudgetExceeded {
            required: 4,
            limit: 3
        })
    ));
    work.max_blocks = 1;
    assert!(matches!(
        work.certified_target_rows(0, 0),
        Err(ReadError::TargetWorkBudgetExceeded {
            required: 2,
            limit: 1
        })
    ));
    work.max_blocks = u64::MAX;
    work.certified_target_rows(u64::MAX - 1, 0).unwrap();
    for (inputs, outputs) in [(u64::MAX, 0), (0, u64::MAX)] {
        assert_eq!(
            conversion(work.certified_target_rows(inputs, outputs).unwrap_err()),
            "certified target work exceeds the addressable range"
        );
    }
}

#[test]
fn bounded_outcome_ancestry_work_refusal_can_succeed_on_identical_retry() {
    let (mut chain, transactions) = outcome_chain(16);
    chain.commit(Vec::new());
    chain.kura().clear_history_checkpoints_for_testing();
    let height = NonZeroUsize::new(2).unwrap();
    let identity = transactions[0].hash_as_entrypoint();
    // H2 needs three units intrinsically. The cold H3 -> H2 walk needs four,
    // but records H2's authenticated checkpoint before its row-work refusal.
    let first =
        chain
            .state()
            .read_committed_network_outcome(height, &identity, 3, BYTES, &generous());
    assert!(
        matches!(
            first,
            Err(ReadError::Execution(ExecutionAttemptError::Rejected(
                QueryExecutionFail::GasBudgetExceeded
            )))
        ),
        "ancestry-only work stays retryable: {first:?}"
    );
    let second = chain
        .state()
        .read_committed_network_outcome(height, &identity, 3, BYTES, &generous())
        .expect("the identical retry starts at the authenticated H2 checkpoint");
    assert!(matches!(second.matched_results(), [Ok(())]));
}

#[test]
fn bounded_outcome_untrusted_sequence_counts_do_not_establish_permanent_work() {
    for replace_inputs in [true, false] {
        let (chain, transactions) = outcome_chain(16);
        let height = NonZeroUsize::new(2).unwrap();
        let identity = transactions[0].hash_as_entrypoint();
        let original = bounded(chain.state(), height, &identity, &generous()).unwrap();
        assert!(matches!(original.matched_results(), [Ok(())]));
        let committed = chain.committed(2);
        let encoded = if replace_inputs {
            norito::codec::encode_adaptive(&committed.block().execution_context().unwrap().external)
        } else {
            norito::codec::encode_adaptive(&committed.block().execution_outputs().to_vec())
        };
        assert_eq!(&encoded[..8], &2_u64.to_le_bytes());
        let wire = chain
            .kura()
            .canonical_block_wire_bytes_for_testing(height)
            .unwrap();
        let positions: Vec<_> = wire
            .windows(encoded.len())
            .enumerate()
            .filter_map(|(index, bytes)| (bytes == encoded.as_slice()).then_some(index))
            .collect();
        assert_eq!(
            positions.len(),
            1,
            "the exact original sequence must be unambiguous"
        );
        // Only the untrusted raw row count changes. The authenticated certificate
        // still commits two inputs and two outputs, so it cannot establish 501 units.
        chain.kura().overwrite_native_frame_bytes_for_test(
            height,
            u64::try_from(positions[0]).unwrap(),
            &u64::MAX.to_le_bytes(),
        );
        let refused = bounded(chain.state(), height, &identity, &generous());
        assert!(
            matches!(
                refused,
                Err(ReadError::Execution(ExecutionAttemptError::Rejected(
                    QueryExecutionFail::GasBudgetExceeded
                )))
            ),
            "an unverified prefix must not become a permanent work claim: {refused:?}"
        );
    }
}

#[test]
fn successor_headers_skip_small_and_large_bodies_across_pool_sizes() {
    use crate::state::StateReadOnly;

    for body in [128, 128 << 10] {
        let (chain, _) = outcome_chain(body);
        let height = NonZeroUsize::new(2).unwrap();
        let wire_len = chain.committed(2).block().encode_wire().unwrap().len() as u64;
        let view = chain.state().view();
        let history = view.canonical_history();
        let pool = AllocationBudget::new(16 << 20);
        chain.kura().reset_canonical_query_reads_for_test();
        let header = history.original_consensus_header(height, &pool).unwrap();
        assert_eq!(header.header().height, 2);
        let (reads, bytes) = chain.kura().canonical_query_reads_for_test();
        assert_eq!(reads, 13);
        assert!(bytes < wire_len);
        // A smaller pool must still admit the same header using sparse probes.
        let small = AllocationBudget::new(512 << 10);
        chain.kura().reset_canonical_query_reads_for_test();
        let sparse = history.original_consensus_header(height, &small).unwrap();
        assert_eq!(sparse.header(), header.header());
        assert_eq!(
            chain.kura().canonical_query_reads_for_test(),
            (reads, bytes)
        );
        drop((sparse, header));
        assert_eq!(pool.reserved_bytes(), 0);
        assert_eq!(small.reserved_bytes(), 0);
    }
}

#[test]
fn original_header_windows_fit_one_sccp_request_without_replenishing_its_owner() {
    use crate::{
        state::StateReadOnly,
        sumeragi::finality::{NativeCommitCertificateReadErrorV1, read_commit_certificate},
    };
    use std::{
        num::NonZeroU64,
        time::{Duration, Instant},
    };
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1000)).unwrap();
    chain.commit(Vec::new());
    let view = chain.state().view();
    // The actual unchanged ordinary bodyless native route profile. Its fixed
    // allowance and fifteen phases are asserted independently by Torii's tests.
    let working =
        iroha_config::parameters::defaults::torii::QUERY_FANOUT_MAX_WORKING_SET_BYTES.0 as usize;
    let fixed =
        iroha_config::parameters::defaults::torii::QUERY_FANOUT_FIXED_OVERHEAD_BYTES_V1 as usize;
    let phase = (working - fixed) / 15;
    let allocated = working - phase - fixed;
    let limits = DecodeLimits::new(
        phase,
        phase,
        allocated,
        allocated,
        norito::core::MAX_VALUE_NESTING_DEPTH,
    );
    let old_owner = DecodeBudgetContext::new(limits);
    let pool = AllocationBudget::new(phase);
    let deadline = Instant::now() + Duration::from_secs(300);
    let mut old_completed = 0;
    for _ in 0..4096 {
        match old_owner
            .with(|| read_commit_certificate(&view, NonZeroU64::new(2).unwrap(), &pool, deadline))
        {
            Ok(original) => {
                drop(original);
                old_completed += 1;
            }
            Err(NativeCommitCertificateReadErrorV1::Frame(error))
                if error.decode_resource_error().is_some() =>
            {
                break;
            }
            Err(other) => panic!("expected the actual cumulative decoder refusal: {other:?}"),
        }
        assert_eq!(pool.reserved_bytes(), 0);
    }
    assert!(old_completed > 0 && old_completed < 4096);
    let original = read_commit_certificate(
        &view,
        NonZeroU64::new(2).unwrap(),
        &pool,
        Instant::now() + Duration::from_secs(30),
    )
    .unwrap();
    let expected: iroha_sumeragi::message::BlockHeader =
        norito::decode_canonical(&original.certificate().consensus_header).unwrap();
    drop(original);
    let owner = DecodeBudgetContext::new(limits);
    let history = view.canonical_history();
    let height = NonZeroUsize::new(2).unwrap();
    let frame_bytes = chain.committed(2).block().encode_wire().unwrap().len() as u64;
    chain.kura().reset_canonical_query_reads_for_test();
    for _ in 0..4096 {
        let actual = owner
            .with(|| history.original_consensus_header(height, &pool))
            .unwrap();
        assert_eq!(actual.header(), &expected);
        assert!(pool.reserved_bytes() > 0);
        drop(actual);
        assert_eq!(pool.reserved_bytes(), 0);
    }
    // A shared journal fence does not confer authority to prefetch any body.
    // Frame head, four outer lengths, payload length, Iroha header, option,
    // four certificate lengths and the exact native header are the only reads.
    let (reads, bytes) = chain.kura().canonical_query_reads_for_test();
    assert_eq!(reads, 13 * 4096);
    assert!(bytes < frame_bytes * 4096);
    let spent = owner.consumed_allocated_bytes();
    assert!(spent > 0 && spent < allocated as u64);
    owner
        .with(|| norito::core::reserve_decode_allocation(allocated - spent as usize))
        .unwrap();
    assert!(matches!(
        owner.with(|| history.original_consensus_header(height, &pool)),
        Err(ReadError::Execution(ExecutionAttemptError::Deferred(_)))
    ));
    assert_eq!(owner.consumed_allocated_bytes(), allocated as u64);
    assert!(
        history
            .original_consensus_header(NonZeroUsize::MIN, &pool)
            .is_err()
    );
    assert!(
        history
            .original_consensus_header(NonZeroUsize::new(3).unwrap(), &pool)
            .is_err()
    );
    // The daemon keeper calls without a decoder context; graph custody remains
    // explicit in its original physical pool until the returned DATA is dropped.
    let unscoped = history.original_consensus_header(height, &pool).unwrap();
    let graph_bytes = pool.reserved_bytes();
    assert!(graph_bytes > 0);
    assert_eq!(unscoped.header(), &expected);
    drop(unscoped);
    assert_eq!(pool.reserved_bytes(), 0);
    let small_graph = AllocationBudget::new(graph_bytes - 1);
    assert!(matches!(
        history.original_consensus_header(height, &small_graph),
        Err(ReadError::Execution(ExecutionAttemptError::Deferred(_)))
    ));
    assert_eq!(small_graph.reserved_bytes(), 0);
    let no_frames = AllocationBudget::new(0);
    assert!(matches!(
        history.original_consensus_header(height, &no_frames),
        Err(ReadError::Execution(ExecutionAttemptError::Deferred(_)))
    ));
    assert_eq!(no_frames.reserved_bytes(), 0);
    drop(history);
    drop(view);
    chain
        .kura()
        .corrupt_commit_header_for_testing(height, vec![0])
        .unwrap();
    assert!(
        chain
            .state()
            .view()
            .canonical_history()
            .original_consensus_header(height, &pool)
            .is_err()
    );
}
