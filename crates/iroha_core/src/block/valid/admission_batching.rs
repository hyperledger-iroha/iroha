//! Admission-time deterministic batching tests for signature schemes.

#![allow(clippy::cast_possible_truncation)]
//! Exercise the production stateless transaction-admission boundary directly.
//! Consensus authentication and execution have separate block-level coverage; these
//! fixtures use ordinary post-genesis transactions so every signature path runs.
use core::time::Duration;
use iroha_core::{
    block::{BlockValidationError, ValidBlock},
    governance::manifest::LaneManifestRegistry,
    prelude::*,
    state::State,
    tx::{AcceptTransactionFail, SignatureRejectionCode},
};
#[cfg(feature = "bls")]
use iroha_crypto::Signature;
use iroha_crypto::{Algorithm, HashOf, KeyPair, PrivateKey, SignatureOf};
use iroha_data_model::prelude::*;
use iroha_model_base::chain::ChainId;
use iroha_model_base::domain::DomainId;
#[cfg(all(feature = "bls", feature = "telemetry"))]
use iroha_model_base::topology::LaneId;
use iroha_primitives::nonzero;
use iroha_primitives::time::TimeSource;
use std::sync::Arc;
fn setup_world_with_account(algo: Algorithm) -> (State, AccountId, NetworkId, KeyPair) {
    use iroha_core::{kura::Kura, query::store::LiveQueryStore};
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let kp = checked_random_keypair_with_algorithm(algo);
    let (pubkey, _) = kp.clone().into_parts();
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let account_id = AccountId::of(pubkey);
    let domain = Domain::new(domain_id.clone()).build(&account_id);
    let account = Account::new(account_id.clone()).build(&account_id);
    let world = World::with([domain], [account], std::iter::empty::<AssetDefinition>());
    let state =
        State::new_with_chain_for_testing(world, kura, query_handle, ChainId::from("chain"));
    let network_id = *state.network_id_ref();
    let nexus = state.nexus_snapshot();
    state.install_lane_manifests_for_testing(&Arc::new(
        LaneManifestRegistry::empty().rebind(&nexus.lane_catalog, &nexus.governance),
    ));
    let mut algorithms = vec![Algorithm::Ed25519, Algorithm::Secp256k1, algo];
    algorithms.sort_unstable();
    algorithms.dedup();
    install_fixture_policy(&state, algorithms);
    (state, account_id, network_id, kp)
}
fn install_fixture_policy(state: &State, algorithms: Vec<Algorithm>) {
    let policy =
        iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(algorithms)
            .expect("explicit batching fixture policy is canonical");
    let mut parameters = crate::state::parameter_cell_block_for_testing(&state.world)
        .expect("funded original parameter-only fixture block");
    crate::state::set_parameter_cell_for_testing(
        &mut parameters,
        policy.into_parameter().expect("canonical fixture policy"),
        state.world.sccp_committee_generations.allocation_budget(),
    )
    .expect("publish fixture policy");
    parameters.commit();
}
/// Ed25519, which the batching fixtures assume; the default algorithm is ML-DSA.
fn checked_random_keypair() -> KeyPair {
    checked_random_keypair_with_algorithm(Algorithm::Ed25519)
}
fn checked_random_keypair_with_algorithm(algorithm: Algorithm) -> KeyPair {
    KeyPair::try_random_with_algorithm(algorithm)
        .expect("generate checked admission batching keypair for requested algorithm")
}
#[test]
fn block_metadata_depth_budget_defers_until_the_caller_can_parse() {
    let (mut state, authority, network, keys) = setup_world_with_account(Algorithm::Ed25519);
    let mut pipeline = state.view().pipeline().clone();
    pipeline.workers = 4;
    state.set_pipeline(pipeline);
    let mut metadata = iroha_model_base::metadata::Metadata::default();
    metadata.insert(
        "depth".parse().unwrap(),
        iroha_primitives::json::Json::from_str_norito("[[[1]]]").unwrap(),
    );
    let txs = (0..2)
        .map(|index| {
            TransactionBuilder::new(
                network,
                authority.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, format!("metadata {index}"))])
            .with_metadata(metadata.clone())
            .sign(keys.private_key())
        })
        .collect();
    let block = presigned_block_with_creation_after_txs(&checked_random_keypair(), txs);
    for pooled in [false, true] {
        let validate = || validate_admission_using(&block, &state, &authority, pooled);
        let budget = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 2);
        let failure = norito::with_decode_limits_scope(budget, validate).unwrap_err();
        assert!(
            matches!(
                &failure,
                BlockValidationError::ExecutionDeferred(deferred)
                    if deferred.decode_refusal().is_some()
            ),
            "{failure:?}"
        );
        validate().expect("the same block passes after the local limit clears");
    }
}
/// Both executable forms carry the same canonical interface section.
fn ivm_metadata_inputs(
    network: NetworkId,
    authority: &AccountId,
    keys: &KeyPair,
    program: &[u8],
) -> Vec<SignedTransaction> {
    use iroha_data_model::transaction::{Executable, FeePaymentIntent, IvmBytecode, IvmProved};
    let bytecode = IvmBytecode::from_compiled(program.to_vec());
    [
        Executable::Ivm(bytecode.clone()),
        Executable::IvmProved(IvmProved {
            bytecode,
            overlay: Vec::<InstructionBox>::new().into(),
            events_commitment: iroha_crypto::Hash::new(b"events"),
            gas_policy_commitment: iroha_crypto::Hash::new(b"gas"),
        }),
    ]
    .into_iter()
    .map(|executable| {
        TransactionBuilder::new(
            network,
            authority.clone(),
            FeePaymentIntent::authority(Vec::new(), core::num::NonZeroU64::new(1_000_000)),
        )
        .with_executable(executable)
        .sign(keys.private_key())
    })
    .collect()
}
#[test]
fn pooled_ivm_metadata_refusal_defers_in_either_order() {
    let (mut state, authority, network, keys) = setup_world_with_account(Algorithm::Ed25519);
    let mut pipeline = state.view().pipeline().clone();
    pipeline.workers = 4;
    state.set_pipeline(pipeline);
    let program = crate::tx::tests::minimal_ivm_contract_program();
    let mut inputs = ivm_metadata_inputs(network, &authority, &keys, &program);
    for _ in 0..2 {
        let block =
            presigned_block_with_creation_after_txs(&checked_random_keypair(), inputs.clone());
        let validate = || validate_admission_using(&block, &state, &authority, true);
        let budget = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        let failure = norito::with_decode_limits_scope(budget, validate).unwrap_err();
        assert!(
            matches!(&failure, BlockValidationError::ExecutionDeferred(deferred)
                if deferred.decode_refusal().is_some()),
            "{failure:?}"
        );
        validate().expect("both interface sections decode after the allowance clears");
        inputs.reverse();
    }
}
#[test]
fn execution_rechecks_ivm_metadata_without_recording_local_limits_as_verdicts() {
    use crate::execution_attempt::ExecutionAttemptError;
    use crate::tx::{AcceptedTransaction, execution_attempt_from_admission_failure};
    use iroha_data_model::transaction::{TransactionEntrypoint, error::TransactionRejectionReason};

    let (state, authority, network, keys) = setup_world_with_account(Algorithm::Ed25519);
    let view = state.view();
    let parameters = view.world().transaction_admission_parameters();
    let valid = crate::tx::tests::minimal_ivm_contract_program();
    let mut truncated = valid.clone();
    truncated.pop();
    for program in [&valid[..], &truncated, &[0]] {
        for signed in ivm_metadata_inputs(network, &authority, &keys, program) {
            let now = signed.creation_time();
            let receipt = super::VerifiedSignature::verify_for_test(&signed);
            let input = TransactionEntrypoint::External(signed);
            let check = || {
                AcceptedTransaction::accept_borrowed_entrypoint_at_time(
                    &input,
                    &network,
                    parameters.sumeragi().max_clock_drift(),
                    parameters.transaction(),
                    parameters.require_crypto_policy().unwrap(),
                    now,
                    Some(receipt),
                )
                .map(|_| ())
                .map_err(execution_attempt_from_admission_failure)
            };
            if program == valid {
                let budget =
                    norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
                let failure = norito::with_decode_limits_scope(budget, check).unwrap_err();
                assert!(
                    matches!(&failure, ExecutionAttemptError::Deferred(original)
                        if original.decode_refusal().is_some()),
                    "{failure:?}"
                );
                check().expect("retry the same entrypoint");
            } else {
                let failure = check().unwrap_err();
                assert!(
                    matches!(&failure, ExecutionAttemptError::Rejected(
                        TransactionRejectionReason::LimitCheck(limit))
                        if limit.reason.starts_with("Failed to parse IVM metadata")
                            || limit.reason.starts_with("Failed to decode IVM instructions")),
                    "{failure:?}"
                );
            }
        }
    }
}
#[test]
fn admission_batching_fixture_key_generation_preserves_algorithm() {
    for algorithm in [Algorithm::Ed25519, Algorithm::Secp256k1, Algorithm::MlDsa] {
        let key_pair = checked_random_keypair_with_algorithm(algorithm);
        assert_eq!(key_pair.public_key().algorithm(), algorithm);
    }
    let default_key_pair = checked_random_keypair();
    assert_eq!(
        default_key_pair.public_key().algorithm(),
        Algorithm::Ed25519
    );
    #[cfg(feature = "bls")]
    {
        let key_pair = checked_random_keypair_with_algorithm(Algorithm::BlsNormal);
        assert_eq!(key_pair.public_key().algorithm(), Algorithm::BlsNormal);
    }
    #[cfg(feature = "sm")]
    {
        let key_pair = checked_random_keypair_with_algorithm(Algorithm::Sm2);
        assert_eq!(key_pair.public_key().algorithm(), Algorithm::Sm2);
    }
}
fn checked_signature_of<T: norito::codec::Encode>(
    private_key: &PrivateKey,
    payload: &T,
) -> SignatureOf<T> {
    SignatureOf::try_new(private_key, payload).expect("test fixture signing should succeed")
}
fn checked_signature_from_hash<T>(private_key: &PrivateKey, hash: HashOf<T>) -> SignatureOf<T> {
    SignatureOf::try_from_hash(private_key, hash).expect("test fixture hash signing should succeed")
}
#[expect(
    clippy::result_large_err,
    reason = "Exercise the production block-validation refusal type without allocating an error wrapper"
)]
fn validate_admission(
    block: &SignedBlock,
    state: &State,
    authority: &AccountId,
) -> Result<(), BlockValidationError> {
    validate_admission_using(block, state, authority, true)
}
#[expect(
    clippy::result_large_err,
    reason = "Compare original typed block refusals"
)]
fn validate_admission_using(
    block: &SignedBlock,
    state: &State,
    authority: &AccountId,
    use_local_evidence: bool,
) -> Result<(), BlockValidationError> {
    validate_admission_with_workers(block, state, authority, use_local_evidence, None)
}
/// Validate `block` as [`validate_admission_using`] does, with `workers` pipeline workers when
/// given (one worker validates serially).
#[expect(
    clippy::result_large_err,
    reason = "Compare original typed block refusals"
)]
fn validate_admission_with_workers(
    block: &SignedBlock,
    state: &State,
    authority: &AccountId,
    use_local_evidence: bool,
    workers: Option<usize>,
) -> Result<(), BlockValidationError> {
    assert!(
        !block.header().is_genesis(),
        "batching requires ordinary transactions"
    );
    let view = state.view();
    let parameters = view.world().transaction_admission_parameters();
    let mut pipeline = view.pipeline().clone();
    let parallelism = match workers {
        Some(workers) => {
            pipeline.workers = workers;
            crate::state::PipelineParallelism::new(&pipeline)
        }
        None if use_local_evidence => state.pipeline_parallelism().clone(),
        None => {
            pipeline.workers = 1;
            crate::state::PipelineParallelism::new(&pipeline)
        }
    };
    let mut snapshot = super::StaticValidationData {
        expected_block_height: block.header().height().get().try_into().unwrap(),
        max_clock_drift: parameters.sumeragi().max_clock_drift(),
        tx_params: parameters.transaction(),
        crypto_policy: Some(
            parameters
                .require_crypto_policy()
                .expect("original batching policy"),
        ),
        pipeline_parallelism: parallelism,
        pipeline_cfg: pipeline,
        aggregate_lane: view.nexus().routing_policy.default_lane,
        inputs_checked: ValidBlock::inputs_checked_for_test(block),
    };
    let prepared = ValidBlock::prepare_external_transactions(
        block,
        snapshot
            .crypto_policy
            .filter(|_| use_local_evidence)
            .map(|policy| crate::tx::Ed25519EvidenceContext::new(state, policy)),
        snapshot.pipeline_parallelism.pool().as_deref(),
        Vec::new(),
        &snapshot.inputs_checked,
    );
    #[cfg(feature = "telemetry")]
    let metrics = Some(view.metrics());
    #[cfg(not(feature = "telemetry"))]
    let metrics = ();
    ValidBlock::validate_static_with_snapshot(
        block,
        view.network_id(),
        authority,
        &mut snapshot,
        &vec![None; prepared.len()],
        &vec![None; block.external_entrypoint_count()],
        &prepared,
        metrics,
    )
}
fn assert_invalid_signature(result: &Result<(), BlockValidationError>) {
    assert!(
        matches!(result, Err(BlockValidationError::TransactionAccept(
            AcceptTransactionFail::SignatureVerification(fail)
        )) if fail.code() == SignatureRejectionCode::InvalidSignature),
        "admission must reject the invalid transaction signature, got {result:?}"
    );
}
fn build_block_with_txs(
    good_kp: &KeyPair,
    bad_kp: &KeyPair,
    leader_kp: &KeyPair,
    authority: &AccountId,
    network_id: &NetworkId,
) -> SignedBlock {
    // Build a few transactions where exactly one is signed by a wrong key
    let mk = |msg: &str, kp: &KeyPair| {
        let mut tx = TransactionBuilder::new(
            *network_id,
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, msg.to_string())])
        .sign(good_kp.private_key());
        tx.set_signature(TransactionSignature(checked_signature_of(
            kp.private_key(),
            tx.payload(),
        )));
        tx
    };
    let txs = vec![
        mk("ok-1", good_kp),
        mk("ok-2", good_kp),
        mk("bad", bad_kp), // wrong key for same authority
        mk("ok-3", good_kp),
    ];
    presigned_block_with_creation_after_txs(leader_kp, txs)
}
#[cfg(feature = "bls")]
fn bls_pop_metadata(kp: &KeyPair) -> iroha_model_base::metadata::Metadata {
    let pop = iroha_crypto::bls_normal_pop_prove(kp.private_key()).expect("BLS PoP");
    let mut metadata = iroha_model_base::metadata::Metadata::default();
    metadata.insert(
        "bls_pop".parse().expect("valid BLS PoP metadata key"),
        iroha_primitives::json::Json::new(hex::encode_upper(pop)),
    );
    metadata
}
/// The proof-of-possession metadata of `kp` under the key its BLS flavour reads: `bls_pop` for
/// BLS normal, `bls_pop_small` for BLS small.
#[cfg(feature = "bls")]
fn bls_own_pop_metadata(kp: &KeyPair) -> iroha_model_base::metadata::Metadata {
    if kp.public_key().algorithm() == Algorithm::BlsNormal {
        return bls_pop_metadata(kp);
    }
    let pop = iroha_crypto::bls_small_pop_prove(kp.private_key()).expect("BLS PoP");
    let mut metadata = iroha_model_base::metadata::Metadata::default();
    metadata.insert(
        "bls_pop_small".parse().expect("valid BLS PoP metadata key"),
        iroha_primitives::json::Json::new(hex::encode_upper(pop)),
    );
    metadata
}
#[cfg(feature = "bls")]
fn mk_tx_with_creation_time(
    network_id: &NetworkId,
    authority: &AccountId,
    msg: &str,
    ct_ms: u64,
    signer: &KeyPair,
    pop_authority: &KeyPair,
) -> SignedTransaction {
    use core::time::Duration;
    let mut b = TransactionBuilder::new(
        *network_id,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    b.set_creation_time(Duration::from_millis(ct_ms));
    let mut tx = b
        .with_instructions([Log::new(Level::INFO, msg.to_string())])
        .with_metadata(bls_pop_metadata(pop_authority))
        .sign(pop_authority.private_key());
    tx.set_signature(TransactionSignature(checked_signature_of(
        signer.private_key(),
        tx.payload(),
    )));
    tx
}
fn presigned_block_with_creation_after_txs(
    leader: &KeyPair,
    txs: Vec<SignedTransaction>,
) -> SignedBlock {
    fn creation_ms(tx: &SignedTransaction) -> u64 {
        let raw = tx.creation_time().as_millis();
        if raw > u128::from(u64::MAX) {
            u64::MAX
        } else {
            raw as u64
        }
    }
    let block_ct = txs
        .iter()
        .map(creation_ms)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let merkle_root = {
        let hashes = txs.iter().map(SignedTransaction::hash_as_entrypoint);
        let tree: iroha_crypto::MerkleTree<TransactionEntrypoint> = hashes.collect();
        tree.root()
    };
    let mut header = BlockHeader::new(nonzero!(2_u64), None, None, block_ct, 0);
    header.merkle_root = merkle_root;
    let sig = BlockSignature::new(
        0,
        checked_signature_from_hash(leader.private_key(), header.hash()),
    );
    SignedBlock::presigned(sig, header, txs)
}
/// A speculative root cannot preempt a bad signature, even for a ragged last job.
#[test]
fn ragged_entrypoint_root_preserves_order_in_serial_and_pooled_validation() {
    let (state, authority, network, signer) = setup_world_with_account(Algorithm::Ed25519);
    let transactions = (0..257)
        .map(|index| {
            let tx = TransactionBuilder::new(
                network,
                authority.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, format!("entrypoint {index}"))])
            .sign(signer.private_key());
            crate::tx::AcceptedTransaction::new_unchecked(std::borrow::Cow::Owned(tx))
        })
        .collect();
    let parent = HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"parent"));
    let block = crate::block::BlockBuilder::new(transactions)
        .chain_with_parent_hash(0, 1, parent)
        .into_unsigned_proposal();
    assert_eq!(
        block.header().merkle_root(),
        block.network_input_merkle_tree().root()
    );

    // Swap leaves across the last subtree boundary and keep the original header.
    let mut changed: Vec<_> = block.external_transactions().cloned().collect();
    changed.swap(255, 256);
    let header = block.header();
    let signature = BlockSignature::new(
        0,
        checked_signature_from_hash(signer.private_key(), header.hash()),
    );
    let reordered = SignedBlock::presigned(signature, header, changed.clone());
    let other = checked_random_keypair();
    let wrong = checked_signature_of(other.private_key(), changed[255].payload());
    changed[255].set_signature(TransactionSignature(wrong));
    let signature = BlockSignature::new(
        0,
        checked_signature_from_hash(signer.private_key(), header.hash()),
    );
    let invalid = SignedBlock::presigned(signature, header, changed);
    for workers in [Some(1), Some(4)] {
        validate_admission_with_workers(&block, &state, &authority, false, workers)
            .expect("canonical entrypoint order");
        assert!(matches!(
            validate_admission_with_workers(&reordered, &state, &authority, false, workers),
            Err(BlockValidationError::MerkleRootMismatch)
        ));
        assert_invalid_signature(&validate_admission_with_workers(
            &invalid, &state, &authority, false, workers,
        ));
    }
}
#[cfg(feature = "bls")]
fn enable_bls_batching(state: &mut iroha_core::state::State) {
    let mut cfg = state.view().pipeline().clone();
    cfg.signature_batch_max_bls = 16;
    state.set_pipeline(cfg);
}
/// BLS same-message group duplicate payloads: constructing two identical transactions
/// is rejected by admission (duplicate payload). This still exercises same-message
/// grouping path in signature preverification before the duplicate check.
#[cfg(feature = "bls")]
#[test]
fn bls_same_message_group_duplicate_rejected() {
    // World and keys
    let (mut state, authority, network_id, good) = setup_world_with_account(Algorithm::BlsNormal);
    enable_bls_batching(&mut state);
    let leader = good.clone();
    // Two transactions with identical payloads (same creation_time and instructions), both signed correctly
    let ct = 1_651_234_567u64;
    let tx1 = mk_tx_with_creation_time(&network_id, &authority, "same", ct, &good, &good);
    let tx2 = mk_tx_with_creation_time(&network_id, &authority, "same", ct, &good, &good);
    let block = presigned_block_with_creation_after_txs(&leader, vec![tx1, tx2]);
    let result = validate_admission(&block, &state, &authority);
    assert!(
        matches!(result, Err(BlockValidationError::DuplicateTransactions)),
        "duplicate identical BLS transactions should be rejected"
    );
    #[cfg(feature = "telemetry")]
    {
        let (same, multi, det) = state.view().metrics().pipeline_sig_bls_counts();
        assert!(same >= 1, "expected same-message aggregate to be used");
        assert_eq!(multi, 0, "unexpected multi-message aggregate count");
        assert_eq!(det, 0, "unexpected deterministic count");
    }
}
/// BLS mixed micro-batch: includes a same-message group (two identical valid txs)
/// and two distinct singletons. Signature preverification should run the fast-aggregate
/// for the group and exact multi-message verification for the singletons. The overall
/// block is rejected due to duplicate payloads.
#[cfg(feature = "bls")]
#[test]
fn bls_mixed_group_and_singletons_duplicate_rejected() {
    // World and keys
    let (mut state, authority, network_id, good) = setup_world_with_account(Algorithm::BlsNormal);
    enable_bls_batching(&mut state);
    let leader = good.clone();
    // Two identical valid transactions (same payload) form the same-message group
    let ct = 1_651_234_567u64;
    let tx_same1 = mk_tx_with_creation_time(&network_id, &authority, "same", ct, &good, &good);
    let tx_same2 = mk_tx_with_creation_time(&network_id, &authority, "same", ct, &good, &good);
    // Two distinct valid transactions (different payloads) serve as singletons
    let tx_s1 = mk_tx_with_creation_time(&network_id, &authority, "s1", ct + 1, &good, &good);
    let tx_s2 = mk_tx_with_creation_time(&network_id, &authority, "s2", ct + 2, &good, &good);
    let block =
        presigned_block_with_creation_after_txs(&leader, vec![tx_same1, tx_same2, tx_s1, tx_s2]);
    let result = validate_admission(&block, &state, &authority);
    assert!(
        matches!(result, Err(BlockValidationError::DuplicateTransactions)),
        "block with duplicate BLS txs should be rejected, got {result:?}"
    );
    #[cfg(feature = "telemetry")]
    {
        let (same, multi, det) = state.view().metrics().pipeline_sig_bls_counts();
        assert!(same >= 1, "expected same-message aggregate to be used");
        assert!(multi >= 1, "expected multi-message verification to be used");
        assert_eq!(det, 0, "unexpected deterministic count");
    }
}
/// BLS same-message group bisection: one of two identical payloads is signed by a wrong key.
#[cfg(feature = "bls")]
#[test]
fn bls_same_message_group_bisect_bad() {
    let (mut state, authority, network_id, good) = setup_world_with_account(Algorithm::BlsNormal);
    enable_bls_batching(&mut state);
    let bad = checked_random_keypair_with_algorithm(Algorithm::BlsNormal);
    let leader = good.clone();
    let ct = 1_651_234_567u64;
    let tx_good = mk_tx_with_creation_time(&network_id, &authority, "same", ct, &good, &good);
    // Same payload but signed with a key that does not match the authority
    let tx_bad = mk_tx_with_creation_time(&network_id, &authority, "same", ct, &bad, &good);
    let block = presigned_block_with_creation_after_txs(&leader, vec![tx_good, tx_bad]);
    let result = validate_admission(&block, &state, &authority);
    assert!(
        matches!(result, Err(BlockValidationError::DuplicateTransactions)),
        "duplicate same-message payloads must be rejected, got {result:?}"
    );
    #[cfg(feature = "telemetry")]
    {
        let (same, multi, det) = state.view().metrics().pipeline_sig_bls_counts();
        assert!(
            same >= 1,
            "expected same-message aggregate attempt to be recorded"
        );
        assert_eq!(multi, 0, "unexpected multi-message aggregate count");
        assert_eq!(det, 0, "unexpected deterministic count");
        let ((same_success, same_failure), _) = state
            .view()
            .metrics()
            .pipeline_sig_bls_result_totals(LaneId::SINGLE);
        assert_eq!(
            same_success, 0,
            "invalid same-message group must not verify"
        );
        assert!(
            same_failure >= 1,
            "invalid same-message group must be counted"
        );
    }
}
/// BLS multi-message verification across distinct messages: two valid BLS txs with
/// different payloads should be accepted when batching is enabled.
#[cfg(feature = "bls")]
#[test]
fn bls_multi_message_verification_ok() {
    let (mut state, authority, network_id, good) = setup_world_with_account(Algorithm::BlsNormal);
    enable_bls_batching(&mut state);
    let leader = good.clone();
    // Two distinct messages with current creation time (avoid TTL rejection)
    let tx1 = TransactionBuilder::new(
        network_id,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "m1".to_string())])
    .with_metadata(bls_pop_metadata(&good))
    .sign(good.private_key());
    let tx2 = TransactionBuilder::new(
        network_id,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "m2".to_string())])
    .with_metadata(bls_pop_metadata(&good))
    .sign(good.private_key());
    let block = presigned_block_with_creation_after_txs(&leader, vec![tx1, tx2]);
    let result = validate_admission(&block, &state, &authority);
    assert!(
        result.is_ok(),
        "block with distinct valid BLS txs must be accepted, got {result:?}"
    );
    #[cfg(feature = "telemetry")]
    {
        let (same, multi, det) = state.view().metrics().pipeline_sig_bls_counts();
        assert_eq!(same, 0, "unexpected same-message aggregate count");
        assert!(multi >= 1, "expected multi-message verification to be used");
        assert_eq!(det, 0, "unexpected deterministic count");
    }
}
/// With BLS batching disabled (`signature_batch_max_bls = 0`) every BLS input is verified
/// individually at step S, and the per-signature BLS count reports each of them. The count
/// reads the authority ID's own algorithm, not the witness: the precheck decodes no key and
/// checks no proof of possession (review round 3B, L1).
#[cfg(all(feature = "bls", feature = "telemetry"))]
#[test]
fn bls_batching_disabled_counts_every_bls_input_as_verified_individually() {
    use crate::tx::admission_work::Watch;
    for algorithm in [Algorithm::BlsNormal, Algorithm::BlsSmall] {
        let (mut state, authority, network_id, keys) = setup_world_with_account(algorithm);
        let mut cfg = state.view().pipeline().clone();
        cfg.signature_batch_max_bls = 0;
        state.set_pipeline(cfg);
        let txs = (0..3)
            .map(|index| {
                TransactionBuilder::new(
                    network_id,
                    authority.clone(),
                    iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
                )
                .with_instructions([Log::new(Level::INFO, format!("individual {index}"))])
                .with_metadata(bls_own_pop_metadata(&keys))
                .sign(keys.private_key())
            })
            .collect();
        let watch = Watch::new(&authority);
        let block = presigned_block_with_creation_after_txs(&keys, txs);
        let result = validate_admission(&block, &state, &authority);
        assert!(result.is_ok(), "{algorithm}: {result:?}");
        assert_eq!(
            state.view().metrics().pipeline_sig_bls_counts(),
            (0, 0, 3),
            "{algorithm}"
        );
        let work = watch.work();
        assert_eq!(
            (work.bls_key_decodes, work.pop_checks, work.signature_checks),
            (0, 0, 3),
            "{algorithm}: step S verifies each input once and the precheck reads no key"
        );
    }
}
/// Under an active Norito decode-limit scope block validation parses every covered input's
/// metadata depths during per-input admission on the caller's thread, under its budget
/// (`specs/account_id_commitment.md` section 9.4, D2;
/// review F3). A block whose inputs carry metadata nested deeper than the scope's depth budget,
/// which the governed metadata depth admits, defers for that metadata with a worker pool
/// exactly as serially; outside the scope it is admitted either way.
#[test]
fn metered_block_validation_parses_metadata_depths_on_the_callers_thread() {
    let (state, authority, network, keys) = setup_world_with_account(Algorithm::Ed25519);
    let leader = checked_random_keypair();
    let mut metadata = iroha_model_base::metadata::Metadata::default();
    metadata.insert(
        "depth".parse().expect("valid metadata key"),
        iroha_primitives::json::Json::from_str_norito("[[[1]]]").expect("valid nested json"),
    );
    let txs = (0..4)
        .map(|index| {
            TransactionBuilder::new(
                network,
                authority.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, format!("metered depth {index}"))])
            .with_metadata(metadata.clone())
            .sign(keys.private_key())
        })
        .collect();
    let block = presigned_block_with_creation_after_txs(&leader, txs);
    let validate = |workers: usize| {
        validate_admission_with_workers(&block, &state, &authority, false, Some(workers))
    };
    validate(4).expect("outside a scope the pool admits the block");
    validate(1).expect("outside a scope serial validation admits the block");
    let scoped = |workers: usize| {
        norito::core::with_decode_limits_scope(
            norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 2),
            || validate(workers),
        )
    };
    // Each attempt has a fresh observer identity. Compare the exact resource refused
    // by the caller's live scope in both configurations.
    for workers in [4, 1] {
        let result = scoped(workers);
        let Err(BlockValidationError::ExecutionDeferred(reason)) = &result else {
            panic!("{workers} workers: {result:?}");
        };
        let refusal = reason.decode_refusal().expect("original decoder refusal");
        assert_eq!(
            refusal.kind(),
            norito::core::DecodeLocalRefusalKind::EnclosingLimit
        );
        assert_eq!(
            refusal.resource_error(),
            norito::core::DecodeResourceError::NestingDepthExceeded {
                depth: 3,
                limit: 2,
                context: "decode budget",
            },
            "{workers} workers"
        );
    }
}
#[cfg(feature = "sm")]
#[test]
fn sm2_transactions_rejected_when_absent_from_committed_policy() {
    let (state, authority, network_id, signer) = setup_world_with_account(Algorithm::Sm2);
    install_fixture_policy(&state, vec![Algorithm::Ed25519, Algorithm::Secp256k1]);
    let leader = checked_random_keypair();
    let block = build_block_with_txs(&signer, &signer, &leader, &authority, &network_id);
    let result = validate_admission(&block, &state, &authority);
    assert!(
        matches!(result, Err(BlockValidationError::TransactionAccept(
            AcceptTransactionFail::SignatureVerification(ref fail)
        )) if fail.code() == SignatureRejectionCode::AlgorithmNotPermitted),
        "SM2 block should be rejected by the committed policy, got {result:?}"
    );
}
#[cfg(feature = "sm")]
#[test]
fn sm2_transactions_accepted() {
    let (state, authority, network_id, signer) = setup_world_with_account(Algorithm::Sm2);
    let leader = checked_random_keypair();
    let block = build_block_with_txs(&signer, &signer, &leader, &authority, &network_id);
    let result = validate_admission(&block, &state, &authority);
    assert!(
        result.is_ok(),
        "SM2 block should be accepted when SM is enabled, got {result:?}"
    );
}
/// Distinct-message admission must preserve the validity of each transaction
/// signature, rather than relying on a verdict over their combined point.
#[cfg(feature = "bls")]
#[test]
fn bls_multi_message_rejects_balancing_altered_transaction_signatures() {
    let (mut state, authority, network_id, signer) = setup_world_with_account(Algorithm::BlsNormal);
    enable_bls_batching(&mut state);
    let leader = signer.clone();
    let mut tx1 = TransactionBuilder::new(
        network_id,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(
        Level::INFO,
        "independent admission signature one".to_string(),
    )])
    .with_metadata(bls_pop_metadata(&signer))
    .sign(signer.private_key());
    let mut tx2 = TransactionBuilder::new(
        network_id,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(
        Level::INFO,
        "independent admission signature two".to_string(),
    )])
    .with_metadata(bls_pop_metadata(&signer))
    .sign(signer.private_key());
    let sig1 = tx1.signature().0.payload().to_vec();
    let sig2 = tx2.signature().0.payload().to_vec();
    let delta = Signature::try_new(signer.private_key(), b"admission balancing point")
        .expect("produce canonical BLS point")
        .payload()
        .to_vec();
    assert_eq!(delta.len(), 96, "BLS-normal signatures use compressed G2");
    let mut negative_delta = delta.clone();
    // In the canonical compressed BLS12-381 encoding, negation flips the
    // lexicographic-sort flag while retaining the same x-coordinate.
    negative_delta[0] ^= 0x20;
    let altered_sig1 =
        iroha_crypto::bls_normal_aggregate_signatures(&[sig1.as_slice(), delta.as_slice()])
            .expect("first altered signature remains canonical");
    let altered_sig2 = iroha_crypto::bls_normal_aggregate_signatures(&[
        sig2.as_slice(),
        negative_delta.as_slice(),
    ])
    .expect("second altered signature remains canonical");
    tx1.set_signature(TransactionSignature(SignatureOf::from_signature(
        Signature::from_bytes(&altered_sig1),
    )));
    tx2.set_signature(TransactionSignature(SignatureOf::from_signature(
        Signature::from_bytes(&altered_sig2),
    )));
    tx1.verify_signature()
        .expect_err("first altered transaction signature must fail independently");
    tx2.verify_signature()
        .expect_err("second altered transaction signature must fail independently");
    let block = presigned_block_with_creation_after_txs(&leader, vec![tx1, tx2]);
    let result = validate_admission(&block, &state, &authority);
    assert_invalid_signature(&(result));
}
/// BLS multi-message verification: one of two distinct payloads is signed by a wrong key
/// and should trigger an exact-verification failure plus telemetry bookkeeping.
#[cfg(feature = "bls")]
#[test]
fn bls_multi_message_verification_fails_and_counts() {
    let (mut state, authority, network_id, good) = setup_world_with_account(Algorithm::BlsNormal);
    enable_bls_batching(&mut state);
    let bad = checked_random_keypair_with_algorithm(Algorithm::BlsNormal);
    let leader = good.clone();
    let ct = 1_751_234_567u64;
    let tx_valid = mk_tx_with_creation_time(&network_id, &authority, "m1", ct, &good, &good);
    let tx_bad = mk_tx_with_creation_time(&network_id, &authority, "m2", ct + 1, &bad, &good);
    let block = presigned_block_with_creation_after_txs(&leader, vec![tx_valid, tx_bad]);
    let result = validate_admission(&block, &state, &authority);
    assert_invalid_signature(&(result));
    #[cfg(feature = "telemetry")]
    {
        let ((same_success, same_failure), (multi_success, multi_failure)) = state
            .view()
            .metrics()
            .pipeline_sig_bls_result_totals(LaneId::SINGLE);
        assert_eq!(
            same_success + same_failure,
            0,
            "same-message aggregates should not be exercised in this scenario"
        );
        assert_eq!(
            multi_success, 0,
            "no multi-message verification should succeed"
        );
        assert!(
            multi_failure >= 1,
            "multi-message verification failures should be counted"
        );
    }
}
#[cfg(feature = "bls")]
#[test]
fn bls_batch_bisection_finds_bad_sig() {
    // Normal BLS variant
    let (state, authority, network_id, good) = setup_world_with_account(Algorithm::BlsNormal);
    let bad = checked_random_keypair_with_algorithm(Algorithm::BlsNormal);
    let leader = good.clone();
    let block = build_block_with_txs(&good, &bad, &leader, &authority, &network_id);
    let result = validate_admission(&block, &state, &authority);
    assert_invalid_signature(&(result));
}
#[test]
fn mldsa_batch_bisection_finds_bad_sig() {
    // ML‑DSA (Dilithium3)
    let (state, authority, network_id, good) = setup_world_with_account(Algorithm::MlDsa);
    let bad = checked_random_keypair_with_algorithm(Algorithm::MlDsa);
    let leader = checked_random_keypair();
    let block = build_block_with_txs(&good, &bad, &leader, &authority, &network_id);
    let result = validate_admission(&block, &state, &authority);
    assert_invalid_signature(&(result));
}
#[test]
fn ed25519_batch_bisection_finds_bad_sig() {
    let (state, authority, network_id, good) = setup_world_with_account(Algorithm::Ed25519);
    let bad = checked_random_keypair_with_algorithm(Algorithm::Ed25519);
    let leader = checked_random_keypair();
    let block = build_block_with_txs(&good, &bad, &leader, &authority, &network_id);
    let result = validate_admission(&block, &state, &authority);
    assert_invalid_signature(&(result));
}
/// A fresh State whose pipeline verifies Ed25519 inputs in groups of three on three workers,
/// and seven distinct inputs signed by its authority.
fn evidence_fixture() -> (Arc<State>, AccountId, KeyPair, Vec<SignedTransaction>) {
    let (mut state, authority, network, signer) = setup_world_with_account(Algorithm::Ed25519);
    state.edit_pipeline_for_testing(|pipeline| {
        pipeline.workers = 3;
        pipeline.signature_batch_max_ed25519 = 3;
    });
    let txs = (0..7)
        .map(|idx| {
            TransactionBuilder::new(
                network,
                authority.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, format!("signed input {idx}"))])
            .sign(signer.private_key())
        })
        .collect();
    (Arc::new(state), authority, signer, txs)
}

/// Record admission evidence for each input, as Torii does after verifying its canonical bytes.
fn record_local_evidence(state: &Arc<State>, txs: &[SignedTransaction]) {
    use iroha_version::codec::EncodeVersioned as _;
    let parameters = state.transaction_admission_parameters();
    let policy = parameters.require_crypto_policy().unwrap();
    for tx in txs {
        let decoded =
            crate::tx::DecodedVersionedSignedTransaction::decode_versioned(&tx.encode_versioned())
                .unwrap();
        assert!(
            decoded
                .single_ed25519_batch_parts(
                    state.network_id_ref(),
                    parameters.sumeragi().max_clock_drift(),
                    parameters.transaction(),
                    policy,
                    &crate::tx::AdmissionTime::fixed_for_test(tx.creation_time()),
                )
                .is_some()
        );
        assert!(decoded.record_verified_ed25519(state, policy).is_some());
    }
}

/// Validate once by the replaced path (one worker, no local evidence) and once with workers and
/// local evidence, each on a fresh thread so both start with an empty verifier success cache,
/// and require the same verdict and refusal identity.
fn assert_same_verdict(state: &Arc<State>, authority: &AccountId, block: &SignedBlock) {
    let run = |reuse| {
        std::thread::scope(|scope| {
            scope
                .spawn(|| validate_admission_using(block, state, authority, reuse))
                .join()
                .unwrap()
        })
    };
    match (run(false), run(true)) {
        (Ok(()), Ok(())) => {}
        (
            Err(BlockValidationError::TransactionAccept(
                AcceptTransactionFail::SignatureVerification(old),
            )),
            Err(BlockValidationError::TransactionAccept(
                AcceptTransactionFail::SignatureVerification(new),
            )),
        ) => {
            assert_eq!(old.signature, new.signature);
            assert_eq!(old.code, new.code);
            assert_eq!(old.detail, new.detail);
        }
        (
            Err(BlockValidationError::DuplicateTransactions),
            Err(BlockValidationError::DuplicateTransactions),
        ) => {}
        (old, new) => panic!("unexpected validation outcomes: {old:?}, {new:?}"),
    }
}

/// Every input's prepared metadata is identical with and without local evidence, and exactly
/// the inputs marked in `hits` carry an equation proof.
fn assert_same_metadata_and_hits(state: &Arc<State>, block: &SignedBlock, hits: &[bool]) {
    let parameters = state.transaction_admission_parameters();
    let policy = parameters.require_crypto_policy().unwrap();
    let workers = state.pipeline_parallelism().pool();
    let cold = ValidBlock::prepare_external_transactions(
        block,
        None,
        None,
        Vec::new(),
        &ValidBlock::inputs_checked_for_test(block),
    );
    let warm = ValidBlock::prepare_external_transactions(
        block,
        Some(crate::tx::Ed25519EvidenceContext::new(state, policy)),
        workers.as_deref(),
        Vec::new(),
        &ValidBlock::inputs_checked_for_test(block),
    );
    assert_eq!(warm.len(), hits.len());
    assert_eq!(cold.len(), hits.len());
    let txs = ValidBlock::collect_external_signed_transactions(block);
    for (((warm, cold), hit), tx) in warm.iter().zip(&cold).zip(hits).zip(&txs) {
        warm.metadata_for_test()
            .assert_same_derivation(&cold.metadata_for_test(), tx);
        assert_eq!(
            warm.metadata_for_test().signed_bytes,
            cold.metadata_for_test().signed_bytes
        );
        assert_eq!(
            warm.metadata_for_test().entrypoint_bytes,
            cold.metadata_for_test().entrypoint_bytes
        );
        assert!(cold.equation.is_none());
        assert_eq!(warm.equation.is_some(), *hit);
    }
}

#[test]
fn signed_duplicate_detection_compares_envelopes_across_prepared_owners() {
    let (state, authority, signer, txs) = evidence_fixture();
    let block = presigned_block_with_creation_after_txs(&signer, txs.clone());
    assert!(validate_admission(&block, &state, &authority).is_ok());
    for idx in [0, 3, 6] {
        let mut repeated = txs.clone();
        repeated.push(txs[idx].clone());
        let block = presigned_block_with_creation_after_txs(&signer, repeated);
        assert!(matches!(
            validate_admission(&block, &state, &authority),
            Err(BlockValidationError::DuplicateTransactions)
        ));
    }
}

/// Two skips move a failed signature into the preceding group of 64.
#[test]
fn ed25519_compaction_keeps_group_boundaries_across_held_and_refused_inputs() {
    use crate::tx::{BatchGate, PreparedSigned, SignatureCheck};

    let (state, _, _, txs) = evidence_fixture();
    let parameters = state.transaction_admission_parameters();
    let gate = BatchGate {
        expected_network_id: state.network_id_ref(),
        max_clock_drift: parameters.sumeragi().max_clock_drift(),
        limits: parameters.transaction(),
        admission_policy: Some(parameters.require_crypto_policy().unwrap()),
        now: txs
            .iter()
            .map(SignedTransaction::creation_time)
            .max()
            .unwrap(),
    };
    let wrong = checked_random_keypair();
    let forged = crate::unit_test_support::forged_witness_transaction(&txs[0], &wrong);
    let mut bad = txs[1].clone();
    bad.set_signature(txs[2].signature().clone());
    // With 1,022 good inputs before two skips, the sixteenth group
    // of 64 includes slot 1,024 and ends at slot 1,025.
    let mut inputs: Vec<_> = txs.iter().cycle().take(1_029).collect();
    inputs[1_023] = &forged;
    inputs[1_024] = &bad;
    let workers = state.pipeline_parallelism().pool().unwrap();
    let check = |pool| {
        let prepared: Vec<_> = inputs
            .iter()
            .enumerate()
            .map(|(idx, tx)| crate::block::PreparedBlockTransaction {
                signed: (idx != 1_022).then(|| PreparedSigned::frame(tx)),
                equation: None,
            })
            .collect();
        let mut verdicts = vec![None; inputs.len()];
        ValidBlock::verify_ed25519_groups(&inputs, &prepared, 64, pool, &gate, &mut verdicts);
        let mut refusal = None;
        for (idx, verdict) in verdicts.iter().enumerate() {
            match idx {
                1_024 => {
                    let Some(SignatureCheck::Failed(error)) = verdict else {
                        panic!("missing original signature failure at slot {idx}");
                    };
                    refusal = Some(error.clone());
                }
                960..=1_023 | 1_025 => assert!(verdict.is_none(), "slot {idx}"),
                _ => assert!(
                    matches!(verdict, Some(SignatureCheck::Verified(receipt))
                    if receipt.envelope() == crate::tx::StatelessValidationCacheKey::new(inputs[idx])),
                    "slot {idx}"
                ),
            }
        }
        refusal.unwrap()
    };
    let serial = check(None);
    assert_eq!(check(Some(&workers)), serial);
    let metered =
        norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 24), || {
            check(Some(&workers))
        });
    assert_eq!(metered, serial);
}

/// Compare the exact keys, identities and positions from fresh owners. A worker
/// with an active codec scope leaves every input for the original caller.
#[test]
fn compacted_ed25519_keys_match_serial_across_skips_and_busy_workers() {
    use crate::tx::{BatchGate, PreparedSigned, admission_work::RefuseBatches};

    let (state, _, signer, txs) = evidence_fixture();
    let other = checked_random_keypair();
    let second = TransactionBuilder::new(
        *state.network_id_ref(),
        AccountId::of(other.public_key().clone()),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "second signer".to_owned())])
    .sign(other.private_key());
    let forged = crate::unit_test_support::forged_witness_transaction(&txs[0], &other);
    let copy = second.clone();
    let parameters = state.transaction_admission_parameters();
    let gate = BatchGate {
        expected_network_id: state.network_id_ref(),
        max_clock_drift: parameters.sumeragi().max_clock_drift(),
        limits: parameters.transaction(),
        admission_policy: Some(parameters.require_crypto_policy().unwrap()),
        now: second.creation_time().max(txs[0].creation_time()),
    };
    // The first three slots have a held refusal, a false witness and a
    // byte-identical but different owner. Repeat the gaps between signers.
    let inputs: Vec<_> = (0..257)
        .map(|idx| match idx % 5 {
            1 => &forged,
            2 | 4 => &second,
            _ => &txs[0],
        })
        .collect();
    let prepare = || {
        inputs
            .iter()
            .enumerate()
            .map(|(idx, &tx)| crate::block::PreparedBlockTransaction {
                signed: match idx % 5 {
                    0 => None,
                    2 => Some(PreparedSigned::frame(&copy)),
                    _ => Some(PreparedSigned::frame(tx)),
                },
                equation: None,
            })
            .collect::<Vec<_>>()
    };
    let collect = |pool: Option<&rayon::ThreadPool>, gate: &BatchGate<'_>| {
        let prepared = prepare();
        let mut rows = Vec::new();
        let keys = ValidBlock::collect_ed25519_candidates(
            &inputs,
            &prepared,
            pool,
            gate,
            |idx, identities| rows.push((idx, *identities)),
        );
        assert_eq!(keys.len(), rows.len());
        (keys, rows)
    };
    let pool = state.pipeline_parallelism().pool().unwrap();
    let serial = collect(None, &gate);
    assert_eq!(serial.0.len(), 102);
    for (key, (idx, identities)) in serial.0.iter().zip(&serial.1) {
        let expected = match *idx % 5 {
            3 => &signer,
            4 => &other,
            _ => panic!("ineligible input {idx} reached the batch"),
        };
        assert_eq!(
            key.as_bytes().as_slice(),
            expected.public_key().to_bytes().1
        );
        assert_eq!(
            identities.stateless_cache_key,
            crate::tx::StatelessValidationCacheKey::new(inputs[*idx])
        );
    }
    assert_eq!(collect(Some(&pool), &gate), serial);
    rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build_scoped(
            |worker| {
                let _flags = norito::core::DecodeFlagsGuard::enter(0);
                worker.run();
            },
            |busy| assert_eq!(collect(Some(busy), &gate), serial),
        )
        .unwrap();
    let denied = BatchGate {
        admission_policy: None,
        ..gate
    };
    assert!(collect(Some(&pool), &denied).0.is_empty());

    // A local batch scratch refusal gives neither signer a negative verdict.
    // With singleton groups only the second signer's slots lose their receipt.
    let _refused = RefuseBatches::for_key(&serial.0[1]);
    for workers in [None, Some(pool.as_ref())] {
        let mut verdicts = vec![None; inputs.len()];
        ValidBlock::verify_ed25519_groups(&inputs, &prepare(), 1, workers, &gate, &mut verdicts);
        for (idx, verdict) in verdicts.into_iter().enumerate() {
            if idx % 5 == 3 {
                assert!(
                    matches!(verdict, Some(crate::tx::SignatureCheck::Verified(receipt))
                    if receipt.envelope() == crate::tx::StatelessValidationCacheKey::new(inputs[idx]))
                );
            } else {
                assert!(verdict.is_none(), "slot {idx}");
            }
        }
    }
}

/// Interleaved payers, exact hits and oversize runs keep their input slots.
#[test]
fn grouped_equations_keep_original_slots_and_skip_existing_evidence() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let signers = [
        checked_random_keypair(),
        checked_random_keypair(),
        checked_random_keypair(),
    ];
    let parsed = signers.each_ref().map(|pair| {
        iroha_crypto::ed25519_parse_public_key(pair.public_key().to_bytes().1).unwrap()
    });
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(3)
        .build()
        .unwrap();
    // Interleave at least two worker chunks, including a short last run and
    // failures in different key groups. Compare with the serial strict check.
    let keys: Vec<_> = (0..257).map(|i| parsed[i % signers.len()]).collect();
    let messages: Vec<[u8; 32]> = (0..keys.len())
        .map(|i| {
            let mut message = [0u8; 32];
            message[..8].copy_from_slice(&u64::try_from(i).unwrap().to_le_bytes());
            message
        })
        .collect();
    let signatures: Vec<_> = messages
        .iter()
        .enumerate()
        .map(|(i, message)| {
            let offset = usize::from(matches!(i, 5 | 73 | 219));
            iroha_crypto::Signature::try_new(
                signers[(i + offset) % signers.len()].private_key(),
                message,
            )
            .unwrap()
        })
        .collect();
    let verify =
        |i: usize| keys[i].verify_equation_for_evidence(&messages[i], signatures[i].payload());
    let expected: Vec<_> = (0..keys.len()).map(verify).collect();
    assert_eq!(expected.iter().position(Option::is_none), Some(5));
    assert_eq!(expected.iter().filter(|e| e.is_none()).count(), 3);
    for n in [0, 1, 31, 32, 33, 48, 49, 257] {
        for stride in [1, 4, 257] {
            let mut result: Vec<_> = (0..n)
                .map(|i| if i % stride == 0 { expected[i] } else { None })
                .collect();
            let pending: Vec<_> = result.iter().map(Option::is_none).collect();
            let calls: Vec<_> = (0..n).map(|_| AtomicUsize::new(0)).collect();
            let caller = std::thread::current().id();
            let folds = std::cell::Cell::new(0);
            ValidBlock::fill_ed25519_equations(
                &pool,
                &keys[..n],
                &mut result,
                |i| {
                    calls[i].fetch_add(1, Ordering::Relaxed);
                    (messages[i].as_slice(), signatures[i].payload())
                },
                Some(&|| {
                    assert_eq!(caller, std::thread::current().id());
                    folds.set(folds.get() + 1);
                }),
            );
            let missing = pending.iter().filter(|&&p| p).count();
            assert_eq!(folds.get(), usize::from(missing >= 48));
            assert_eq!(result, expected[..n]);
            for (count, missing) in calls.iter().zip(pending) {
                assert_eq!(count.load(Ordering::Relaxed), usize::from(missing));
            }
        }
    }
    // A single key spanning several jobs, including an invalid row (219).
    let indices: Vec<_> = (0..keys.len()).step_by(3).cycle().take(769).collect();
    let repeated = vec![keys[0]; indices.len()];
    let mut result = vec![None; indices.len()];
    ValidBlock::fill_ed25519_equations(
        &pool,
        &repeated,
        &mut result,
        |j| {
            let i = indices[j];
            (messages[i].as_slice(), signatures[i].payload())
        },
        None,
    );
    for (slot, i) in result.into_iter().zip(indices) {
        assert_eq!(slot, expected[i]);
    }
}

/// Bare admission verifies but issues no node-bound proof. A fresh wire
/// decode can reuse exactly the equations recorded by this State's ingress.
#[test]
fn bare_admission_and_recorded_ingress_have_distinct_equation_coverage() {
    use iroha_version::codec::{DecodeVersioned as _, EncodeVersioned as _};

    let _cache = crate::tx::isolate_ed25519_evidence();
    let (state, authority, signer, txs) = evidence_fixture();
    let parameters = state.transaction_admission_parameters();
    let policy = parameters.require_crypto_policy().unwrap();
    let mut decoded = Vec::new();
    for tx in &txs {
        let (_clock, clock) = TimeSource::new_mock(tx.creation_time());
        let accepted = crate::tx::AcceptedTransaction::accept_with_time_source(
            tx.clone(),
            state.network_id_ref(),
            parameters.sumeragi().max_clock_drift(),
            parameters.transaction(),
            policy,
            &clock,
        )
        .unwrap();
        let wire = accepted.entrypoint().encode_versioned();
        drop(accepted);
        let TransactionEntrypoint::External(input) =
            TransactionEntrypoint::decode_all_versioned(&wire).unwrap()
        else {
            panic!("expected an external input");
        };
        decoded.push(input);
    }
    let block = presigned_block_with_creation_after_txs(&signer, decoded);
    assert_same_metadata_and_hits(&state, &block, &[false; 7]);
    assert_same_verdict(&state, &authority, &block);
    record_local_evidence(&state, &txs[..3]);
    assert_same_metadata_and_hits(
        &state,
        &block,
        &[true, true, true, false, false, false, false],
    );
    assert_same_verdict(&state, &authority, &block);
    record_local_evidence(&state, &txs[3..]);
    assert_same_metadata_and_hits(&state, &block, &[true; 7]);
    assert_same_verdict(&state, &authority, &block);
}

#[test]
fn pooled_input_preparation_derives_only_evidence_misses_once() {
    let _cache = crate::tx::isolate_ed25519_evidence();
    let (state, authority, signer, txs) = evidence_fixture();
    let hits = 3;
    record_local_evidence(&state, &txs[..hits]);
    let block = presigned_block_with_creation_after_txs(&signer, txs);
    let checked = ValidBlock::inputs_checked_for_test(&block);
    let parameters = state.transaction_admission_parameters();
    let policy = parameters.require_crypto_policy().unwrap();
    let pool = state.pipeline_parallelism().pool().unwrap();
    let prepare = || {
        ValidBlock::prepare_external_transactions(
            &block,
            Some(crate::tx::Ed25519EvidenceContext::new(&state, policy)),
            Some(&pool),
            Vec::new(),
            &checked,
        )
    };
    let watch = crate::tx::admission_work::Watch::new(&authority);
    // Neither metered path may move the caller's work onto workers or reuse local evidence.
    let decoded =
        norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), prepare);
    let encoded = norito::core::with_bounded_encode_work(
        norito::core::EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: usize::MAX,
            max_operations: 0,
            max_depth: usize::MAX,
        },
        || Ok(prepare()),
    )
    .unwrap();
    for row in decoded.iter().chain(&encoded) {
        assert!(row.equation.is_none());
        assert!(row.signed.as_ref().unwrap().derived_identities().is_none());
    }
    assert_eq!(watch.work().identity_hashes, 0);
    assert_eq!(watch.work().evidence_lookups, 0);

    let prepared = prepare();
    assert_eq!(prepared.len(), checked.len());
    assert_eq!(watch.work().identity_hashes, checked.len() - hits);
    for (index, row) in prepared.iter().enumerate() {
        assert_eq!(row.equation.is_some(), index < hits);
        let signed = row.signed.as_ref().unwrap();
        let identities = signed.derived_identities().expect("prepared for replay");
        assert_eq!(signed.block_input_identities(&checked), Some(&identities));
    }
    assert_eq!(watch.work().identity_hashes, checked.len() - hits);
}

#[test]
fn warm_mixed_and_parallel_cold_preserve_signature_and_first_refusal() {
    let _cache = crate::tx::isolate_ed25519_evidence();
    let wrong = checked_random_keypair();
    // Ed25519 groups are {0, 1, 2}, {3, 4, 5} and {6}; bit i records input i. The patterns
    // cover none, all, whole groups, alternating members and all but one per group.
    for mask in [
        0b000_0000_u8,
        0b111_1111,
        0b000_0111,
        0b011_1111,
        0b100_0000,
        0b101_0101,
        0b011_0110,
        0b111_1110,
    ] {
        // Records belong to one State allocation, so each pattern starts from a fresh State.
        let (state, authority, signer, txs) = evidence_fixture();
        let recorded: Vec<bool> = (0..txs.len()).map(|idx| mask & (1 << idx) != 0).collect();
        let selected: Vec<_> = txs
            .iter()
            .zip(&recorded)
            .filter(|&(_, &recorded)| recorded)
            .map(|(tx, _)| tx.clone())
            .collect();
        record_local_evidence(&state, &selected);
        let check = |inputs: Vec<SignedTransaction>, hits: &[bool]| {
            let block = presigned_block_with_creation_after_txs(&signer, inputs);
            assert_same_metadata_and_hits(&state, &block, hits);
            assert_same_verdict(&state, &authority, &block);
        };
        check(txs.clone(), &recorded);
        for index in 0..txs.len() {
            // An envelope differing from a recorded one only in its (invalid) signature, and
            // a second failure in the last group: the earlier refusal's bytes are reported.
            let mut changed = txs.clone();
            let mut hits = recorded.clone();
            for i in [index, txs.len() - 1] {
                let sig = checked_signature_of(wrong.private_key(), changed[i].payload());
                changed[i].set_signature(TransactionSignature(sig));
                hits[i] = false;
            }
            check(changed, &hits);
            // Another input's signature on this intent finds that input's record by
            // signature and must miss on the intent hash.
            let mut transplanted = txs.clone();
            transplanted[index].set_signature(txs[(index + 1) % txs.len()].signature().clone());
            let mut hits = recorded.clone();
            hits[index] = false;
            check(transplanted, &hits);
        }
        let mut duplicate = txs.clone();
        duplicate.push(txs[0].clone());
        let mut hits = recorded.clone();
        hits.push(recorded[0]);
        check(duplicate, &hits);
    }

    let (state, authority, signer, txs) = evidence_fixture();
    record_local_evidence(&state, &txs);
    // Advancing committed time alone still rejects the first expired recorded input.
    let current = presigned_block_with_creation_after_txs(&signer, txs.clone());
    let mut header = current.header();
    let expiry = txs[0].creation_time() + txs[0].time_to_live().unwrap();
    header.creation_time_ms = u64::try_from(expiry.as_millis()).unwrap() + 1;
    let expired = SignedBlock::presigned(
        BlockSignature::new(
            0,
            checked_signature_from_hash(signer.private_key(), header.hash()),
        ),
        header,
        txs.clone(),
    );
    for reuse in [false, true] {
        assert!(
            matches!(validate_admission_using(&expired, &state, &authority, reuse),
                Err(BlockValidationError::TransactionAccept(AcceptTransactionFail::TransactionExpired {
                    expires_at_ms, now_ms
                })) if expires_at_ms == expiry.as_millis() && now_ms == expiry.as_millis() + 1
            )
        );
    }
    // A changed algorithm set that still permits Ed25519 retires every record.
    install_fixture_policy(&state, vec![Algorithm::Ed25519]);
    assert_same_metadata_and_hits(&state, &current, &[false; 7]);
    assert_same_verdict(&state, &authority, &current);
    assert!(validate_admission_using(&current, &state, &authority, true).is_ok());
    // A policy without Ed25519 refuses every input on either path.
    install_fixture_policy(&state, vec![Algorithm::Secp256k1]);
    for reuse in [false, true] {
        assert!(
            matches!(validate_admission_using(&current, &state, &authority, reuse),
                Err(BlockValidationError::TransactionAccept(AcceptTransactionFail::SignatureVerification(ref failure)))
                    if failure.code == SignatureRejectionCode::AlgorithmNotPermitted
            )
        );
    }
}

/// A block of valid Ed25519 signatures whose batch call fails without an established failing
/// equation (a local refusal, such as a scratch allocation) is admitted: no member takes a
/// negative verdict, each is verified on its own at the header time, and a cold cache, a warm
/// cache and a cap of one agree (review round 3A, A1).
#[test]
fn a_refused_batch_of_valid_signatures_gives_no_member_a_negative() {
    let _cache = crate::tx::isolate_ed25519_evidence();
    for cap in [3, 1] {
        let (mut state, authority, signer, txs) = evidence_fixture();
        Arc::get_mut(&mut state)
            .expect("the fixture State is not shared")
            .edit_pipeline_for_testing(|pipeline| pipeline.signature_batch_max_ed25519 = cap);
        let key = iroha_crypto::ed25519_parse_public_key(signer.public_key().to_bytes().1)
            .expect("the fixture key decodes");
        let _refused = crate::tx::admission_work::RefuseBatches::for_key(&key);
        let block = presigned_block_with_creation_after_txs(&signer, txs.clone());
        // Cold: one worker and no local evidence; warm: workers and every equation recorded.
        assert!(
            validate_admission_using(&block, &state, &authority, false).is_ok(),
            "cold, cap {cap}"
        );
        record_local_evidence(&state, &txs);
        assert_same_metadata_and_hits(&state, &block, &[true; 7]);
        assert!(
            validate_admission_using(&block, &state, &authority, true).is_ok(),
            "warm, cap {cap}"
        );
    }
}

#[test]
fn context_alignment_custody_matches_clone_hashing_and_first_mismatch() {
    use iroha_data_model::block::{
        BlockExecutionContextBundle, BlockSignatures, ExternalExecutionContext,
        PreparedSignedBlockSignaturesDecode, builder::BlockBuilder,
    };
    use iroha_model_base::topology::{DataSpaceId, LaneId};
    let (state, authority, network, signer) = setup_world_with_account(Algorithm::Ed25519);
    drop(state);
    let txs: Vec<SignedTransaction> = (0..9)
        .map(|idx| {
            TransactionBuilder::new(
                network,
                authority.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, format!("aligned input {idx}"))])
            .sign(signer.private_key())
        })
        .collect();
    // Hash clones, as the replaced alignment did, leaving every fixture memo cold.
    let honest: Vec<_> = txs
        .iter()
        .map(|tx| tx.clone().hash_as_entrypoint())
        .collect();
    let backing = iroha_allocation::AllocationBudget::new(256 << 20);
    // Decode every block from its wire form so each intent memo starts cold, as on a follower.
    let decode = |hashes: &[HashOf<TransactionEntrypoint>]| {
        let mut builder =
            BlockBuilder::new(BlockHeader::new(nonzero!(2_u64), None, None, 1_001, 0));
        for tx in &txs {
            builder.push_transaction(tx.clone());
        }
        builder.set_execution_context(Some(BlockExecutionContextBundle::new(
            hashes
                .iter()
                .map(|hash| {
                    ExternalExecutionContext::new(*hash, LaneId::SINGLE, DataSpaceId::UNIVERSAL)
                })
                .collect(),
        )));
        let mut wire = Vec::new();
        builder
            .build(BlockSignatures::default())
            .write_resultless_proposal_wire(&mut wire)
            .unwrap();
        let mut source = iroha_allocation::ChargedBuffer::new(wire.len(), &backing).unwrap();
        source.append(&wire).unwrap();
        let mut decoder = PreparedSignedBlockSignaturesDecode::new(&backing).unwrap();
        decoder
            .decode(
                &source,
                norito::core::SequenceSpan {
                    start: 0,
                    end: wire.len(),
                },
                norito::canonical_decode_limits(wire.len()),
            )
            .unwrap()
    };
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(3)
        .build()
        .unwrap();
    let block = decode(&honest);
    let bundle = ValidBlock::checked_execution_context_header(&block)
        .unwrap()
        .unwrap();
    let serial = ValidBlock::validate_execution_context_alignment(
        &block,
        bundle,
        None,
        &ValidBlock::inputs_checked_for_test(&block),
    )
    .unwrap();
    let parallel = ValidBlock::validate_execution_context_alignment(
        &block,
        bundle,
        Some(&pool),
        &ValidBlock::inputs_checked_for_test(&block),
    )
    .unwrap();
    assert_eq!(serial.len(), txs.len());
    assert_eq!(parallel.len(), txs.len());
    for ((serial, parallel), expected) in serial.iter().zip(&parallel).zip(&honest) {
        assert_eq!(
            serial.as_ref().map(|identity| identity.hash()),
            Some(*expected)
        );
        assert_eq!(
            parallel.as_ref().map(|identity| identity.hash()),
            Some(*expected)
        );
    }
    drop(serial);
    // Installing the aligned identities yields the original preparation of a cold block.
    let reference_block = decode(&honest);
    let reference = ValidBlock::prepare_external_transactions(
        &reference_block,
        None,
        None,
        Vec::new(),
        &ValidBlock::inputs_checked_for_test(&reference_block),
    );
    let prepared = ValidBlock::prepare_external_transactions(
        &block,
        None,
        Some(&pool),
        parallel,
        &ValidBlock::inputs_checked_for_test(&block),
    );
    assert_eq!(prepared.len(), reference.len());
    // Each block derives its identities from its own transactions, whose memos alignment
    // initialized or left cold.
    let same_derivation =
        |block: &SignedBlock, prepared: &[crate::block::PreparedBlockTransaction]| {
            let txs = ValidBlock::collect_external_signed_transactions(block);
            let reference_txs = ValidBlock::collect_external_signed_transactions(&reference_block);
            assert_eq!(prepared.len(), reference.len());
            for (((prepared, tx), original), original_tx) in prepared
                .iter()
                .zip(&txs)
                .zip(&reference)
                .zip(&reference_txs)
            {
                assert_eq!(
                    prepared.metadata_for_test().identities_for_test(tx),
                    original
                        .metadata_for_test()
                        .identities_for_test(original_tx)
                );
                prepared
                    .metadata_for_test()
                    .assert_same_derivation(&original.metadata_for_test(), tx);
            }
        };
    same_derivation(&block, &prepared);
    // Identities of another block are never installed, and a metered caller discards them;
    // both still produce the original preparation.
    let foreign_block = decode(&honest);
    let foreign_bundle = ValidBlock::checked_execution_context_header(&foreign_block)
        .unwrap()
        .unwrap();
    let foreign = ValidBlock::validate_execution_context_alignment(
        &foreign_block,
        foreign_bundle,
        None,
        &ValidBlock::inputs_checked_for_test(&foreign_block),
    )
    .unwrap();
    let other_block = decode(&honest);
    same_derivation(
        &other_block,
        &ValidBlock::prepare_external_transactions(
            &other_block,
            None,
            Some(&pool),
            foreign,
            &ValidBlock::inputs_checked_for_test(&other_block),
        ),
    );
    let metered_block = decode(&honest);
    let metered_bundle = ValidBlock::checked_execution_context_header(&metered_block)
        .unwrap()
        .unwrap();
    let metered =
        norito::core::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
            let identities = ValidBlock::validate_execution_context_alignment(
                &metered_block,
                metered_bundle,
                Some(&pool),
                &ValidBlock::inputs_checked_for_test(&metered_block),
            )
            .unwrap();
            ValidBlock::prepare_external_transactions(
                &metered_block,
                None,
                Some(&pool),
                identities,
                &ValidBlock::inputs_checked_for_test(&metered_block),
            )
        });
    same_derivation(&metered_block, &metered);
    // Two recorded identities exchanged: both paths report the first index in input order.
    let mut forged = honest.clone();
    forged.swap(4, 7);
    let block = decode(&forged);
    let bundle = ValidBlock::checked_execution_context_header(&block)
        .unwrap()
        .unwrap();
    let serial = ValidBlock::validate_execution_context_alignment(
        &block,
        bundle,
        None,
        &ValidBlock::inputs_checked_for_test(&block),
    )
    .unwrap_err();
    let parallel = ValidBlock::validate_execution_context_alignment(
        &block,
        bundle,
        Some(&pool),
        &ValidBlock::inputs_checked_for_test(&block),
    )
    .unwrap_err();
    assert_eq!(format!("{serial:?}"), format!("{parallel:?}"));
    assert!(
        format!("{serial:?}").contains("entrypoint hash mismatch at index 4"),
        "{serial:?}"
    );
}

#[test]
fn secp256k1_batch_bisection_finds_bad_sig() {
    let (state, authority, network_id, good) = setup_world_with_account(Algorithm::Secp256k1);
    let bad = checked_random_keypair_with_algorithm(Algorithm::Secp256k1);
    let leader = checked_random_keypair();
    let block = build_block_with_txs(&good, &bad, &leader, &authority, &network_id);
    let result = validate_admission(&block, &state, &authority);
    assert_invalid_signature(&(result));
}
#[test]
fn rejects_transaction_signed_with_disallowed_algorithm() {
    let (state, authority, network_id, secp) = setup_world_with_account(Algorithm::Secp256k1);
    let max_clock_drift = core::time::Duration::from_secs(0);
    let default_limits = TransactionParameters::default();
    let tx_limits = TransactionParameters::with_max_signatures(
        nonzero!(1_u64),
        nonzero!(16_u64),
        nonzero!(2048_u64),
        default_limits.max_tx_bytes(),
        default_limits.max_decompressed_bytes(),
        default_limits.max_metadata_depth(),
    );
    let tx = TransactionBuilder::new(
        network_id,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "secp attempt".to_owned())])
    .sign(secp.private_key());
    install_fixture_policy(&state, vec![Algorithm::Ed25519]);
    let parameters = state.transaction_admission_parameters();
    let (_clock, time_source) = TimeSource::new_mock(tx.creation_time());
    match AcceptedTransaction::accept_with_time_source(
        tx,
        &network_id,
        max_clock_drift,
        tx_limits,
        parameters
            .require_crypto_policy()
            .expect("original batching fixture policy"),
        &time_source,
    ) {
        Err(AcceptTransactionFail::SignatureVerification(ref fail)) => {
            assert_eq!(fail.code(), SignatureRejectionCode::AlgorithmNotPermitted);
            assert!(
                fail.detail.contains("not permitted"),
                "expected rejection due to disallowed algorithm, got {:?}",
                fail.detail
            );
        }
        other => panic!("expected SignatureVerification failure, got {other:?}"),
    }
}
#[test]
fn accepts_transaction_once_algorithm_whitelisted() {
    let (state, authority, network_id, secp) = setup_world_with_account(Algorithm::Secp256k1);
    let max_clock_drift = Duration::from_secs(0);
    let default_limits = TransactionParameters::default();
    let tx_limits = TransactionParameters::with_max_signatures(
        nonzero!(1_u64),
        nonzero!(16_u64),
        nonzero!(2048_u64),
        default_limits.max_tx_bytes(),
        default_limits.max_decompressed_bytes(),
        default_limits.max_metadata_depth(),
    );
    let tx = TransactionBuilder::new(
        network_id,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "secp allowed".to_owned())])
    .sign(secp.private_key());
    install_fixture_policy(&state, vec![Algorithm::Ed25519, Algorithm::Secp256k1]);
    let parameters = state.transaction_admission_parameters();
    let (_clock, time_source) = TimeSource::new_mock(tx.creation_time());
    AcceptedTransaction::accept_with_time_source(
        tx,
        &network_id,
        max_clock_drift,
        tx_limits,
        parameters
            .require_crypto_policy()
            .expect("original batching fixture policy"),
        &time_source,
    )
    .expect("transaction should be accepted after whitelisting");
}
#[test]
fn rejects_transaction_when_ttl_expired() {
    let (state, authority, network_id, kp) = setup_world_with_account(Algorithm::Ed25519);
    let max_clock_drift = Duration::from_secs(0);
    let default_limits = TransactionParameters::default();
    let tx_limits = TransactionParameters::with_max_signatures(
        nonzero!(1_u64),
        nonzero!(16_u64),
        nonzero!(2048_u64),
        default_limits.max_tx_bytes(),
        default_limits.max_decompressed_bytes(),
        default_limits.max_metadata_depth(),
    );
    let mut builder = TransactionBuilder::new(
        network_id,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder = builder.with_instructions([Log::new(Level::INFO, "expired ttl".to_owned())]);
    builder.set_creation_time(Duration::from_secs(0));
    builder.set_ttl(Duration::from_secs(1));
    let tx = builder.sign(kp.private_key());
    let parameters = state.transaction_admission_parameters();
    let (_clock, time_source) = TimeSource::new_mock(Duration::from_secs(2));
    match AcceptedTransaction::accept_with_time_source(
        tx,
        &network_id,
        max_clock_drift,
        tx_limits,
        parameters
            .require_crypto_policy()
            .expect("original batching fixture policy"),
        &time_source,
    ) {
        Err(AcceptTransactionFail::TransactionExpired { .. }) => {}
        other => panic!("expected TransactionExpired failure, got {other:?}"),
    }
}
#[test]
fn accepts_transaction_with_valid_ttl() {
    let (state, authority, network_id, kp) = setup_world_with_account(Algorithm::Ed25519);
    let max_clock_drift = Duration::from_secs(5);
    let default_limits = TransactionParameters::default();
    let tx_limits = TransactionParameters::with_max_signatures(
        nonzero!(1_u64),
        nonzero!(16_u64),
        nonzero!(2048_u64),
        default_limits.max_tx_bytes(),
        default_limits.max_decompressed_bytes(),
        default_limits.max_metadata_depth(),
    );
    let now = Duration::from_secs(10);
    let creation_time = now.saturating_sub(Duration::from_secs(1));
    let mut builder = TransactionBuilder::new(
        network_id,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder = builder.with_instructions([Log::new(Level::INFO, "valid ttl".to_owned())]);
    builder.set_creation_time(creation_time);
    builder.set_ttl(Duration::from_secs(10));
    let tx = builder.sign(kp.private_key());
    let parameters = state.transaction_admission_parameters();
    let (_clock, time_source) = TimeSource::new_mock(now);
    AcceptedTransaction::accept_with_time_source(
        tx,
        &network_id,
        max_clock_drift,
        tx_limits,
        parameters
            .require_crypto_policy()
            .expect("original batching fixture policy"),
        &time_source,
    )
    .expect("transaction with unexpired TTL should be accepted");
}

/// The block's batch prechecks run every check before step S first
/// (`specs/account_id_commitment.md` section 5.3, "Batch prechecks"): an over-limit or
/// policy-denied input joins no Ed25519 group and no BLS batch, records no verdict, and costs
/// no key decoding, proof-of-possession check or signature equation; an over-limit input not
/// even a witness walk.
#[test]
#[allow(clippy::too_many_lines)]
fn block_batches_spend_no_key_or_signature_work_on_refused_inputs() {
    use crate::tx::admission_work::{Watch, Work};
    use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
    let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::new(b"block batch work probe"),
    ));
    let signed_by = |keys: &KeyPair, metadata: iroha_model_base::metadata::Metadata| {
        let authority = AccountId::new(keys.public_key().clone());
        let tx = TransactionBuilder::new(
            network,
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "block work probe".to_string())])
        .with_metadata(metadata)
        .sign(keys.private_key());
        (authority, tx)
    };
    fn rows(tx: &SignedTransaction) -> Vec<crate::block::PreparedBlockTransaction<'_>> {
        vec![crate::block::PreparedBlockTransaction {
            signed: Some(crate::tx::PreparedSigned::frame(tx)),
            equation: None,
        }]
    }
    let defaults = iroha_data_model::parameter::TransactionParameters::default();
    let below = |tx: &SignedTransaction| {
        let len = crate::tx::AcceptedTransaction::prepare_signed_metadata(tx).encoded_len;
        iroha_data_model::parameter::TransactionParameters::with_max_signatures(
            defaults.max_signatures(),
            defaults.max_instructions(),
            defaults.ivm_bytecode_size(),
            core::num::NonZeroU64::new(u64::try_from(len - 1).unwrap()).unwrap(),
            defaults.max_decompressed_bytes(),
            defaults.max_metadata_depth(),
        )
    };
    let policy = |algorithms: Vec<Algorithm>| CryptoAdmissionPolicyV1::new(algorithms).unwrap();
    let assert_refused_work = |watch: &Watch, over_limit: bool, case: &str| {
        let work = watch.work();
        if over_limit {
            assert_eq!(
                work,
                Work::default(),
                "{case}: step L precedes every witness walk"
            );
        }
        assert_eq!(
            (
                work.key_parses,
                work.bls_key_decodes,
                work.pop_checks,
                work.signature_checks
            ),
            (0, 0, 0, 0),
            "{case}"
        );
    };

    let ed = checked_random_keypair();
    let (ed_authority, ed_tx) = signed_by(&ed, iroha_model_base::metadata::Metadata::default());
    let ed_cases = [
        (
            below(&ed_tx),
            policy(vec![Algorithm::Ed25519]),
            true,
            "Ed25519 over limit",
        ),
        (
            defaults,
            policy(vec![Algorithm::Secp256k1]),
            false,
            "Ed25519 denied",
        ),
        (
            defaults,
            policy(vec![Algorithm::Ed25519]),
            false,
            "Ed25519 admitted",
        ),
    ];
    for (limits, policy, over_limit, case) in ed_cases {
        let watch = Watch::new(&ed_authority);
        let mut verdicts = vec![None; 1];
        let gate = crate::tx::BatchGate {
            expected_network_id: &network,
            max_clock_drift: Duration::ZERO,
            limits,
            admission_policy: Some(&policy),
            now: ed_tx.creation_time(),
        };
        #[cfg(feature = "bls")]
        {
            ValidBlock::precheck_bls_transaction_signatures(
                &[&ed_tx],
                &rows(&ed_tx),
                16,
                &mut verdicts,
                Default::default(),
                iroha_model_base::topology::LaneId::SINGLE,
                &gate,
            );
            assert!(verdicts[0].is_none());
            assert_eq!(watch.work(), Work::default(), "BLS must skip {case}");
        }
        ValidBlock::verify_ed25519_groups(&[&ed_tx], &rows(&ed_tx), 16, None, &gate, &mut verdicts);
        if case == "Ed25519 admitted" {
            // The probe counts: the admitted input joins, decoded once and verified once.
            assert!(
                matches!(verdicts[0], Some(crate::tx::SignatureCheck::Verified(receipt))
                if receipt.envelope() == crate::tx::StatelessValidationCacheKey::new(&ed_tx))
            );
            let work = watch.work();
            assert_eq!((work.key_parses, work.signature_checks), (1, 1));
        } else {
            assert!(verdicts[0].is_none(), "{case}");
            assert_refused_work(&watch, over_limit, case);
        }
    }
    // The forgery input of `specs/account_id_commitment.md` section 4: this payload with another
    // key's witness and that key's valid signature. The group precheck refuses it at step W4,
    // before its key is decoded or its equation run, and records no verdict.
    {
        let attacker = checked_random_keypair();
        let forged = crate::unit_test_support::forged_witness_transaction(&ed_tx, &attacker);
        let watch = Watch::new(&ed_authority);
        let mut verdicts = vec![None; 1];
        ValidBlock::verify_ed25519_groups(
            &[&forged],
            &rows(&forged),
            16,
            None,
            &crate::tx::BatchGate {
                expected_network_id: &network,
                max_clock_drift: Duration::ZERO,
                limits: defaults,
                admission_policy: Some(&policy(vec![Algorithm::Ed25519])),
                now: forged.creation_time(),
            },
            &mut verdicts,
        );
        assert!(verdicts[0].is_none(), "Ed25519 forged witness");
        assert!(
            watch.work().witness_walks > 0,
            "step W4 refuses the forged witness"
        );
        assert_refused_work(&watch, false, "Ed25519 forged witness");
    }

    #[cfg(feature = "bls")]
    for algorithm in [Algorithm::BlsNormal, Algorithm::BlsSmall] {
        let keys = checked_random_keypair_with_algorithm(algorithm);
        let (authority, tx) = signed_by(&keys, bls_own_pop_metadata(&keys));
        let cases = [
            (below(&tx), policy(vec![algorithm]), true, "over limit", 16),
            (
                defaults,
                policy(vec![Algorithm::Ed25519]),
                false,
                "denied",
                16,
            ),
            (defaults, policy(vec![algorithm]), false, "admitted", 16),
            // With BLS batching disabled an admissible input costs no preparation at all:
            // no witness walk, key decoding, proof of possession or row (review round 3A, A7).
            (
                defaults,
                policy(vec![algorithm]),
                false,
                "batching disabled",
                0,
            ),
        ];
        for (limits, policy, over_limit, case, cap) in cases {
            let watch = Watch::new(&authority);
            let mut verdicts = vec![None; 1];
            let gate = crate::tx::BatchGate {
                expected_network_id: &network,
                max_clock_drift: Duration::ZERO,
                limits,
                admission_policy: Some(&policy),
                now: tx.creation_time(),
            };
            ValidBlock::verify_ed25519_groups(&[&tx], &rows(&tx), 16, None, &gate, &mut verdicts);
            assert!(verdicts[0].is_none());
            assert_eq!(
                watch.work(),
                Work::default(),
                "Ed25519 must skip {algorithm}"
            );
            ValidBlock::precheck_bls_transaction_signatures(
                &[&tx],
                &rows(&tx),
                cap,
                &mut verdicts,
                Default::default(),
                iroha_model_base::topology::LaneId::SINGLE,
                &gate,
            );
            if case == "batching disabled" {
                assert!(verdicts[0].is_none(), "{algorithm} {case}");
                assert_eq!(watch.work(), Work::default(), "{algorithm} {case}");
            } else if case == "admitted" {
                // The probe counts: the admitted input's proof of possession and signature.
                let work = watch.work();
                assert_eq!(
                    (work.pop_checks, work.signature_checks),
                    (1, 1),
                    "{algorithm}"
                );
            } else {
                assert!(verdicts[0].is_none(), "{algorithm} {case}");
                assert_refused_work(&watch, over_limit, format!("{algorithm} {case}").as_str());
            }
        }
    }
}

/// The forgery input of `specs/account_id_commitment.md` section 4 on the BLS batch path: the
/// victim's payload under the attacker's BLS key as witness, the attacker's own proof of
/// possession in the signed metadata and the attacker's signature. Proof and signature are
/// valid for the attacker's key, so only step W4 keeps the forgery out of the batch: the
/// precheck refuses it there ("Batch prechecks", section 5.3), records no verdict and spends
/// no BLS key decoding, proof-of-possession check or pairing on it, and ordinary admission
/// refuses it with `AuthorityWitnessMismatch`. Both BLS flavours, with batching enabled.
#[cfg(feature = "bls")]
#[test]
#[allow(clippy::too_many_lines)]
fn bls_batches_refuse_a_forged_witness_with_the_attackers_pop_before_key_work() {
    use crate::tx::admission_work::Watch;
    let key_work = |watch: &Watch| {
        let work = watch.work();
        (
            work.key_parses,
            work.bls_key_decodes,
            work.pop_checks,
            work.signature_checks,
        )
    };
    for algorithm in [Algorithm::BlsNormal, Algorithm::BlsSmall] {
        let (mut state, victim_authority, network, victim) = setup_world_with_account(algorithm);
        enable_bls_batching(&mut state);
        let attacker = checked_random_keypair_with_algorithm(algorithm);
        let attacker_pop = bls_own_pop_metadata(&attacker);
        let victim_tx = TransactionBuilder::new(
            network,
            victim_authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "forged BLS witness".to_string())])
        .with_metadata(attacker_pop.clone())
        .sign(victim.private_key());
        let forged = crate::unit_test_support::forged_witness_transaction(&victim_tx, &attacker);
        assert_eq!(forged.authority(), &victim_authority, "{algorithm}");
        // The control: the attacker's own transaction with the same proof of possession.
        let attacker_authority = AccountId::new(attacker.public_key().clone());
        let own = TransactionBuilder::new(
            network,
            attacker_authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "attacker's own".to_string())])
        .with_metadata(attacker_pop)
        .sign(attacker.private_key());

        {
            let view = state.view();
            let parameters = view.world().transaction_admission_parameters();
            let policy = parameters
                .require_crypto_policy()
                .expect("fixture crypto policy");
            let gate = crate::tx::BatchGate {
                expected_network_id: &network,
                max_clock_drift: Duration::ZERO,
                limits: parameters.transaction(),
                admission_policy: Some(policy),
                now: forged.creation_time().max(own.creation_time()),
            };
            fn rows<'t>(
                txs: &[&'t SignedTransaction],
            ) -> Vec<crate::block::PreparedBlockTransaction<'t>> {
                txs.iter()
                    .map(|tx| crate::block::PreparedBlockTransaction {
                        signed: Some(crate::tx::PreparedSigned::frame(tx)),
                        equation: None,
                    })
                    .collect()
            }
            for cap in [1, 2, 16] {
                // Alone, and in one batch call with the control that does verify.
                for batch in [vec![&forged], vec![&forged, &own]] {
                    let case = format!("{algorithm} cap {cap}, batch of {}", batch.len());
                    let victim_watch = Watch::new(&victim_authority);
                    let attacker_watch = Watch::new(&attacker_authority);
                    let mut verdicts = vec![None; batch.len()];
                    ValidBlock::precheck_bls_transaction_signatures(
                        &batch,
                        &rows(&batch),
                        cap,
                        &mut verdicts,
                        Default::default(),
                        iroha_model_base::topology::LaneId::SINGLE,
                        &gate,
                    );
                    assert!(verdicts[0].is_none(), "{case}: {:?}", verdicts[0]);
                    assert_eq!(
                        victim_watch.work().witness_walks,
                        1,
                        "{case}: W4 walks the witness once"
                    );
                    assert_eq!(key_work(&victim_watch), (0, 0, 0, 0), "{case}");
                    if batch.len() == 2 {
                        assert!(
                            matches!(verdicts[1], Some(crate::tx::SignatureCheck::Verified(receipt))
                            if receipt.envelope() == crate::tx::StatelessValidationCacheKey::new(&own)),
                            "{case}"
                        );
                        assert_eq!(key_work(&attacker_watch), (0, 1, 1, 1), "{case}");
                    }
                }
            }
        }

        // The block path with batching enabled: the forgery is refused at step W4, and the
        // whole validation spends no key, proof-of-possession or signature work on it.
        let victim_watch = Watch::new(&victim_authority);
        let block =
            presigned_block_with_creation_after_txs(&checked_random_keypair(), vec![forged]);
        let result = validate_admission(&block, &state, &victim_authority);
        assert!(
            matches!(
                &result,
                Err(BlockValidationError::TransactionAccept(
                    AcceptTransactionFail::SignatureVerification(failure)
                )) if failure.code() == SignatureRejectionCode::AuthorityWitnessMismatch
            ),
            "{algorithm}: {result:?}"
        );
        assert_eq!(key_work(&victim_watch), (0, 0, 0, 0), "{algorithm} block");
    }
}

#[cfg(target_os = "macos")]
#[path = "validation_cpu.rs"]
mod validation_cpu;
