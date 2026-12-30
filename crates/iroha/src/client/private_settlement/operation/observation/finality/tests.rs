//! Native QC tests over synthetic execution; no World or monetary qualification is inferred.

use super::super::super::tests::{bundle, checkpoint, prepared};
use super::*;
use crate::workflow::file_test::FILE_TESTS;
use crate::{
    client::evidence_http_tests::{base_url, client_with_base_url, with_mock_http},
    http::Response,
    workflow::FileWorkflowStorage,
};
use iroha_data_model::{
    block::{
        BlockSignatures,
        builder::BlockBuilder,
        execution_output::{ExecutionOutputV1, NetworkExecutionOutputV1},
        output_budget::ExecutionOutputLimits,
    },
    nexus::{AxtPolicySnapshot, PrivateSettlementAbortReceiptV1},
    sumeragi_finality::{SumeragiFinalityProof, test_fixtures::NativeFinalityFixture},
    transaction::{
        TransactionBuilder, TransactionResult,
        error::{TransactionLimitError, TransactionRejectionReason},
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

struct Fixture {
    directory: tempfile::TempDir,
    client: Client,
    request: PrivateSettlementRequest,
    barrier: PrivateSettlementPrepareBarrierV1,
    selected: SumeragiFinalityVerifier,
    register: TransactionIdentityV1,
    success: TransactionIdentityV1,
    same_block_rejection: TransactionIdentityV1,
    later_rejection: TransactionIdentityV1,
    reads: Arc<Mutex<Vec<u64>>>,
}

fn carrier(
    native: &mut NativeFinalityFixture,
    client: &Client,
    instructions: Vec<(InstructionBox, bool)>,
    fee: &iroha_data_model::transaction::FeePaymentIntent,
) -> (SumeragiFinalityProof, Vec<TransactionIdentityV1>) {
    let header = native.next_header();
    let mut builder = BlockBuilder::new(header);
    let mut identities = Vec::new();
    let mut outputs = Vec::new();
    for (index, (instruction, rejected)) in (0_u32..).zip(instructions) {
        let mut transaction =
            TransactionBuilder::new(client.network_id, client.account.clone(), fee.clone())
                .with_instructions([instruction]);
        transaction.set_creation_time(Duration::from_millis(
            header.creation_time_ms - 1 - u64::from(index),
        ));
        let transaction = transaction.sign(client.key_pair.private_key());
        identities.push(super::super::super::identity(&transaction));
        builder.push_transaction(transaction);
        outputs.push(ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
            input_index: index,
            result: TransactionResult::new(if rejected {
                Err(TransactionRejectionReason::LimitCheck(
                    TransactionLimitError {
                        reason: "synthetic rejected carrier".into(),
                    },
                ))
            } else {
                Ok(Vec::new())
            }),
            completions: Vec::new(),
        }));
    }
    let mut block = builder.build(BlockSignatures::default());
    block
        .set_execution_outputs(
            outputs,
            0,
            BTreeMap::new(),
            Vec::new(),
            AxtPolicySnapshot::default(),
            BTreeSet::new(),
            &ExecutionOutputLimits {
                max_outputs: 16,
                max_output_bytes: 16 * 1024 * 1024,
                max_total_output_bytes: 32 * 1024 * 1024,
                max_executed_wire_bytes: 32 * 1024 * 1024,
            },
        )
        .unwrap();
    (native.certify(block), identities)
}

impl Fixture {
    fn new(success_height: u64) -> Self {
        Self::with_prepare_quorum(success_height, false)
    }
    fn with_prepare_quorum(success_height: u64, alternate: bool) -> Self {
        Self::with_capacity_refusals(success_height, alternate, 0)
    }
    fn with_capacity_refusals(success_height: u64, alternate: bool, refusals: usize) -> Self {
        let mut native = NativeFinalityFixture::start("private-settlement-cold-phase-custody");
        let selected = native.verifier().into_genesis_verifier();
        let mut client = client_with_base_url(base_url());
        client.network_id = native.network_id();
        client.chain = native.chain_id().parse().unwrap();
        let (request, certificates) = prepared(&client);
        let journal = checkpoint(&request, &certificates);
        let (barrier, mut bundle) = bundle(&request, &journal);
        if alternate {
            for (index, leg) in (0_u8..).zip(bundle.legs.iter_mut()) {
                let position = usize::from(index);
                let (authority, keys) =
                    iroha_test_samples::private_settlement::finalization_authority_v1(
                        request.manifest().legs[position].route,
                        index,
                    );
                let votes = super::super::super::super::tests::phase_votes_v1(
                    &authority,
                    &keys,
                    &leg.prepare.body,
                    &[1, 2, 3],
                );
                leg.prepare =
                    aggregate_phase_votes_v1(&leg.prepare.body, index, &authority, &votes).unwrap();
                assert_ne!(leg.prepare, barrier.prepare_certificates[position]);
            }
        }
        let mut proofs = BTreeMap::from([(1, native.genesis_proof().clone())]);
        let (proof, identities) = carrier(
            &mut native,
            &client,
            vec![(
                RegisterAtomicPrivateSettlementPrepareV1::new(barrier.clone()).into(),
                false,
            )],
            &barrier.manifest.public_fee_intent,
        );
        proofs.insert(proof.height(), proof);
        let register = identities[0];
        while native.latest().height() + 1 < success_height {
            let block = native.block_with_submitted_work(native.next_header());
            let proof = native.certify(block);
            proofs.insert(proof.height(), proof);
        }
        let (proof, identities) = carrier(
            &mut native,
            &client,
            vec![
                (
                    FinalizeAtomicPrivateSettlementV1::new(bundle.clone()).into(),
                    false,
                ),
                (
                    FinalizeAtomicPrivateSettlementV1::new(bundle.clone()).into(),
                    true,
                ),
            ],
            &barrier.manifest.public_fee_intent,
        );
        proofs.insert(proof.height(), proof);
        let success = identities[0];
        let same_block_rejection = identities[1];
        let (proof, identities) = carrier(
            &mut native,
            &client,
            vec![(FinalizeAtomicPrivateSettlementV1::new(bundle).into(), true)],
            &barrier.manifest.public_fee_intent,
        );
        proofs.insert(proof.height(), proof);
        let later_rejection = identities[0];
        let reads = Arc::new(Mutex::new(Vec::new()));
        let observed = reads.clone();
        let transport = with_mock_http(
            move |http| {
                assert_eq!(http.method, http::Method::GET);
                let height = http.url.path().rsplit('/').next().unwrap().parse::<u64>()?;
                let mut sequence = observed.lock().unwrap();
                sequence.push(height);
                if height == 2 && sequence.iter().filter(|&&h| h == 2).count() <= refusals {
                    let code = "query_capacity_exceeded";
                    let envelope = iroha_torii_shared::ErrorEnvelope::new(code, "busy")
                        .with_details(iroha_torii_shared::ErrorDetails {
                            retry_after_seconds: Some(1),
                            ..Default::default()
                        });
                    return Ok(Response::builder()
                        .status(429)
                        .header("x-iroha-reject-code", code)
                        .header("retry-after", "1")
                        .header("content-type", "application/x-norito")
                        .body(norito::encode_canonical(&envelope)?)?);
                }
                drop(sequence);
                Ok(Response::builder()
                    .status(200)
                    .header("content-type", "application/x-norito")
                    .body(norito::encode_canonical(&proofs[&height])?)?)
            },
            |transport| transport,
        );
        let client = client.with_test_http_transport(transport);
        crate::client::evidence_http_tests::mark_data_model_compatible(&client);
        Self {
            directory: tempfile::tempdir().unwrap(),
            client,
            request,
            barrier,
            selected,
            register,
            success,
            same_block_rejection,
            later_rejection,
            reads,
        }
    }
    fn ledger(&self, maximum: usize) -> SettlementLedger {
        let account = self.client.account_client().unwrap();
        let storage = Arc::new(
            FileWorkflowStorage::open_or_create(self.directory.path().join("journal")).unwrap(),
        );
        let owner = Arc::new(
            FilePrivateSettlementFinality::open(
                self.directory.path().join("finality"),
                &[57; 32],
                maximum,
            )
            .unwrap(),
        );
        let binding = AccountWorkflowContext::new(account.clone())
            .unwrap()
            .binding();
        let workflow = WorkflowIdentityV1::new(&self.request.plan(), &binding)
            .unwrap()
            .workflow_id()
            .unwrap();
        let finality = owner
            .bind(workflow, self.request.0.digest, &self.selected)
            .unwrap();
        SettlementLedger::new(
            account,
            self.request.clone(),
            Arc::new(Mutex::new(Some(PublicContext::prepared(
                self.barrier.clone(),
                FINALIZE,
            )))),
            self.selected.clone(),
            Arc::new(tokio::sync::Semaphore::new(1)),
            storage,
            finality,
        )
    }
    fn reopen(&self) -> SettlementLedger {
        self.ledger(MAX_PRIVATE_SETTLEMENT_FINALITY_BYTES)
    }
}

#[tokio::test]
async fn three_capacity_waits_repeat_only_the_refused_proof_then_publish_in_order() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let fixture = Fixture::with_capacity_refusals(3, false, 3);
    let ledger = fixture.reopen();
    ledger.begin_call(6).unwrap();
    let started = std::time::Instant::now();
    let (block, evidence) = found(&ledger, FinalityPhase::Finalize, fixture.success, 3).await;
    assert!(started.elapsed() >= Duration::from_secs(7));
    assert!(evidence.result().is_ok());
    assert_eq!(block.height(), 3);
    assert_eq!(ledger.reads.load(Ordering::Relaxed), 0);
    assert_eq!(*fixture.reads.lock().unwrap(), [1, 2, 2, 2, 2, 3]);
    drop(ledger);
    let ledger = fixture.reopen();
    ledger.begin_call(0).unwrap();
    let (block, _) = found(&ledger, FinalityPhase::Finalize, fixture.success, 3).await;
    assert_eq!(block.height(), 3);
    assert_eq!(*fixture.reads.lock().unwrap(), [1, 2, 2, 2, 2, 3]);
}

#[tokio::test]
async fn proof_capacity_refusal_never_borrows_reads_or_extends_the_deadline() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    for short_deadline in [false, true] {
        let mut fixture = Fixture::with_capacity_refusals(3, false, 1);
        let mut builder = fixture.client.to_builder();
        let budget = if short_deadline { 9 } else { 2 };
        // The first proof must complete even on a loaded test host. Bound
        // the next wait independently by the Torii per-read timeout.
        if short_deadline {
            builder.torii_request_timeout = Duration::from_millis(900);
        }
        fixture.client = builder.build().unwrap();
        crate::client::evidence_http_tests::mark_data_model_compatible(&fixture.client);
        let ledger = fixture.reopen();
        ledger.begin_call(budget).unwrap();
        assert!(matches!(
            ledger
                .finality_located(FinalityPhase::Register, Some(fixture.register), Some(2))
                .await,
            Err(PrivateSettlementError::Protocol(_))
        ));
        assert_eq!(*fixture.reads.lock().unwrap(), [1, 2]);
        assert_eq!(ledger.reads.load(Ordering::Relaxed), budget - 2);
        assert_eq!(
            lock(&ledger.verifier).unwrap().authenticated_height(),
            Some(1)
        );
        assert_eq!(
            ledger
                .finality
                .load()
                .unwrap()
                .record
                .prefix
                .unwrap()
                .checkpoint
                .height(),
            1
        );
        drop(ledger);
        let ledger = fixture.reopen();
        ledger.begin_call(1).unwrap();
        found(&ledger, FinalityPhase::Register, fixture.register, 2).await;
        assert_eq!(*fixture.reads.lock().unwrap(), [1, 2, 2]);
    }
}

#[tokio::test]
async fn cancelling_a_capacity_wait_never_dispatches_a_background_retry() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let fixture = Fixture::with_capacity_refusals(3, false, 1);
    let ledger = fixture.reopen();
    ledger.begin_call(3).unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), ledger.proof_response(2))
            .await
            .is_err()
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(*fixture.reads.lock().unwrap(), [2]);
    assert_eq!(ledger.reads.load(Ordering::Relaxed), 2);
    assert!(ledger.finality.load().unwrap().record.prefix.is_none());
}

async fn found(
    ledger: &SettlementLedger,
    phase: FinalityPhase,
    identity: TransactionIdentityV1,
    height: u64,
) -> (VerifiedSumeragiBlock, CommittedTransaction) {
    ledger
        .finality_located(phase, Some(identity), Some(height))
        .await
        .unwrap()
        .found()
        .unwrap()
}

#[test]
fn checkpoint_witness_preserves_exact_prefix_bytes_and_same_height_checks() {
    let mut native = NativeFinalityFixture::start("settlement-checkpoint-witness");
    let mut cursor = native.verifier().into_genesis_verifier();
    for height in 1_u64..=6 {
        let proof = if height == 1 {
            native.genesis_proof().clone()
        } else {
            let block = native.block_with_submitted_work(native.next_header());
            native.certify(block)
        };
        let expected = native.checkpoint().encode_canonical().unwrap();
        let (tip, checkpoint) = verify_and_checkpoint(&mut cursor, proof.clone()).unwrap();
        assert_eq!(tip.height(), height);
        assert_eq!(checkpoint.encode_canonical().unwrap(), expected);
        cursor.retain_recent_decisions(3);
        assert_eq!(
            cursor.oldest_authenticated_height(),
            Some(height.saturating_sub(2).max(1))
        );

        let (again, retained) = verify_and_checkpoint(&mut cursor, proof.clone()).unwrap();
        assert_eq!(again.context_id(), tip.context_id());
        assert_eq!(retained.encode_canonical().unwrap(), expected);
        let mut changed = proof;
        changed.committee[0].proof_of_possession[0] ^= 1;
        assert!(verify_and_checkpoint(&mut cursor, changed).is_err());
        assert_eq!(cursor.authenticated_height(), Some(height));
    }
}

#[test]
fn a_lower_target_restarts_an_ordinary_walk_at_its_selected_genesis() {
    use super::super::super::super::finality_custody::PendingFinalityRecord;

    let mut native = NativeFinalityFixture::start("settlement-walk-restart");
    let selected = native.verifier().into_genesis_verifier();
    let mut proofs = vec![native.genesis_proof().clone()];
    for _ in 2..=5 {
        let block = native.block_with_submitted_work(native.next_header());
        proofs.push(native.certify(block));
    }
    let mut cursor = selected;
    for proof in &proofs {
        cursor.verify(proof).unwrap();
        cursor.retain_recent_decisions(3);
    }
    let mut walk = Walk {
        saved: LoadedPendingFinality {
            record: PendingFinalityRecord::default(),
            digest: None,
        },
        cursor,
        register: None,
        terminal: None,
    };
    walk.select_cursor(5).unwrap();
    assert_eq!(walk.cursor.authenticated_height(), Some(5));
    assert_eq!(walk.cursor.oldest_authenticated_height(), Some(3));

    // Height 2 left the window. The walk must authenticate the genesis execution again.
    walk.select_cursor(2).unwrap();
    assert_eq!(walk.cursor.authenticated_height(), None);
    assert!(walk.cursor.clone().verify(&proofs[1]).is_err());
    for (height, proof) in (1_u64..).zip(&proofs) {
        walk.cursor.verify(proof).unwrap();
        assert_eq!(walk.cursor.authenticated_height(), Some(height));
    }
}

/// On an ordinary network both kinds of restart are the same, so the test above cannot see a
/// return to the older one. Here the older one leaves a walk without a readable next proof.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_lower_target_restarts_a_taira_walk_at_its_last_archived_block() {
    use super::super::super::super::finality_custody::PendingFinalityRecord;
    use iroha_data_model::sumeragi_finality::{
        pq::TAIRA_CHAIN_ID_V1,
        test_fixtures::taira_cut::{LAST_ARCHIVED, TairaCutFixture},
    };

    let tip = LAST_ARCHIVED + 5;
    let fixture = TairaCutFixture::new("settlement-taira-walk", tip);
    let boundary = fixture.boundary();
    let (selected, _) = SumeragiFinalityVerifier::from_trusted_checkpoint_at_boundary(
        &fixture.checkpoint(tip),
        &boundary.network,
        TAIRA_CHAIN_ID_V1,
        Some(boundary),
    )
    .unwrap();
    let mut walk = Walk {
        saved: LoadedPendingFinality {
            record: PendingFinalityRecord::default(),
            digest: None,
        },
        cursor: selected.clone(),
        register: None,
        terminal: None,
    };
    walk.select_cursor(LAST_ARCHIVED + 1).unwrap();
    assert_eq!(walk.cursor.authenticated_height(), Some(LAST_ARCHIVED));
    for height in LAST_ARCHIVED + 1..=tip {
        walk.cursor.verify(fixture.proof(height)).unwrap();
    }

    // Nobody can read a block at or below A. The refusal says so and moves no walk.
    for height in [2, LAST_ARCHIVED] {
        let error = walk.select_cursor(height).unwrap_err().to_string();
        assert!(error.contains("before the archive boundary"), "{error}");
        assert_eq!(walk.cursor.authenticated_height(), Some(tip));
    }

    // A saved checkpoint must return to the boundary of the selected verifier. The three values
    // that `import` compares are the same for every boundary of this network.
    import(&fixture.checkpoint(LAST_ARCHIVED + 1), &selected).unwrap();
    let other = TairaCutFixture::new("another settlement walk", LAST_ARCHIVED + 1);
    assert_eq!(other.start().initial_epoch(), selected.initial_epoch());
    assert_eq!(other.start().instance(), selected.instance());
    assert!(import(&other.checkpoint(LAST_ARCHIVED + 1), &selected).is_err());
}

#[test]
fn checkpoint_witness_respects_enclosing_decoder_charges_and_refusal() {
    use norito::core::DecodeBudgetContext;

    const LIMIT: usize = 64 * 1024 * 1024;
    let mut native = NativeFinalityFixture::start("settlement-checkpoint-limits");
    let owner = native.verifier();
    let block = native.block_with_submitted_work(native.next_header());
    let proof = native.certify(block);
    let run = |budget, independent| {
        let limits =
            DecodeBudgetContext::new(norito::DecodeLimits::new(LIMIT, LIMIT, LIMIT, budget, 64));
        let mut cursor = owner.clone();
        let result = limits.with(|| -> Result<_, PrivateSettlementError> {
            if independent {
                let block = cursor.verify(&proof)?;
                let checkpoint = cursor.export_checkpoint(&proof)?;
                Ok((block, checkpoint))
            } else {
                verify_and_checkpoint(&mut cursor, proof.clone())
                    .map_err(PrivateSettlementError::from)
            }
        });
        (
            result
                .map(|(_, checkpoint)| checkpoint)
                .map_err(|error| error.to_string()),
            limits.consumed_allocated_bytes(),
        )
    };
    let (baseline, bytes) = run(LIMIT, true);
    assert!(baseline.is_ok());
    let charge = usize::try_from(bytes).unwrap();
    assert!(charge > 1);
    for budget in [charge, charge - 1] {
        let expected = run(budget, true);
        assert_eq!(expected.0.is_ok(), budget == charge);
        assert_eq!(run(budget, false), expected);
    }
}

#[tokio::test]
async fn pipeline_reads_each_missing_height_in_order_and_warm_recovery_reads_nothing() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    for gap in [1_u64, 4, 16] {
        let target = 2 + gap;
        let fixture = Fixture::new(target);
        let ledger = fixture.reopen();
        ledger.begin_call(2).unwrap();
        found(&ledger, FinalityPhase::Register, fixture.register, 2).await;
        drop(ledger);
        fixture.reads.lock().unwrap().clear();
        let ledger = fixture.reopen();
        ledger.begin_call(usize::try_from(gap).unwrap()).unwrap();
        let started = std::time::Instant::now();
        let (block, execution) =
            found(&ledger, FinalityPhase::Finalize, fixture.success, target).await;
        let cold = started.elapsed();
        assert_eq!(block.height(), target);
        assert!(execution.result().is_ok());
        drop(ledger);
        let ledger = fixture.reopen();
        ledger.begin_call(0).unwrap();
        let started = std::time::Instant::now();
        let (saved, execution) =
            found(&ledger, FinalityPhase::Finalize, fixture.success, target).await;
        let warm = started.elapsed();
        assert_eq!(saved.height(), target);
        assert!(execution.result().is_ok());
        assert_eq!(
            *fixture.reads.lock().unwrap(),
            (3..=target).collect::<Vec<_>>()
        );
        eprintln!(
            "finality_gap={gap} cold_ns={} warm_ns={}",
            cold.as_nanos(),
            warm.as_nanos()
        );
    }
}

#[tokio::test]
async fn cold_prefix_exceeds_one_call_budget_and_keeps_register_beyond_retention() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let fixture = Fixture::new(70);
    let ledger = fixture.reopen();
    ledger.begin_call(64).unwrap();
    assert!(
        found(&ledger, FinalityPhase::Register, fixture.register, 2)
            .await
            .1
            .result()
            .is_ok()
    );
    drop(ledger);
    let ledger = fixture.reopen();
    ledger.begin_call(64).unwrap();
    assert!(matches!(
        ledger
            .finality_located(FinalityPhase::Finalize, Some(fixture.success), Some(70))
            .await,
        Err(PrivateSettlementError::ReadBudget)
    ));
    assert_eq!(
        ledger
            .finality
            .load()
            .unwrap()
            .record
            .prefix
            .unwrap()
            .checkpoint
            .height(),
        66
    );
    drop(ledger);
    let ledger = fixture.reopen();
    ledger.begin_call(4).unwrap();
    let (block, execution) = found(&ledger, FinalityPhase::Finalize, fixture.success, 70).await;
    assert_eq!(block.height(), 70);
    assert!(execution.result().is_ok());
    drop(ledger);
    let ledger = fixture.reopen();
    ledger.begin_call(0).unwrap();
    assert_eq!(
        found(&ledger, FinalityPhase::Register, fixture.register, 2)
            .await
            .0
            .height(),
        2
    );
    let saved = ledger
        .finality_located(FinalityPhase::Finalize, None, None)
        .await
        .unwrap()
        .found()
        .unwrap();
    assert_eq!(saved.0.height(), 70);
    assert_eq!(*fixture.reads.lock().unwrap(), (1..=70).collect::<Vec<_>>());
}

#[tokio::test]
async fn corrected_earlier_locator_resets_pending_prefix_under_original_genesis() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let fixture = Fixture::new(7);
    let ledger = fixture.reopen();
    ledger.begin_call(8).unwrap();
    assert!(matches!(
        ledger
            .finality_located(FinalityPhase::Finalize, Some(fixture.success), Some(8))
            .await,
        Err(PrivateSettlementError::Binding)
    ));
    assert!(ledger.finality.load().unwrap().record.terminal.is_none());
    drop(ledger);
    for expected in [3, 6] {
        let ledger = fixture.reopen();
        ledger.begin_call(3).unwrap();
        assert!(matches!(
            ledger
                .finality_located(FinalityPhase::Finalize, Some(fixture.success), Some(7))
                .await,
            Err(PrivateSettlementError::ReadBudget)
        ));
        assert_eq!(
            ledger
                .finality
                .load()
                .unwrap()
                .record
                .prefix
                .unwrap()
                .checkpoint
                .height(),
            expected
        );
    }
    let ledger = fixture.reopen();
    ledger.begin_call(1).unwrap();
    assert!(
        found(&ledger, FinalityPhase::Finalize, fixture.success, 7)
            .await
            .1
            .result()
            .is_ok()
    );
}

#[tokio::test]
async fn rejected_later_or_same_block_carrier_preserves_original_success() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    for rejected_first in [false, true] {
        let fixture = Fixture::new(3);
        let ledger = fixture.reopen();
        ledger.begin_call(12).unwrap();
        if rejected_first {
            assert!(
                found(&ledger, FinalityPhase::Finalize, fixture.later_rejection, 4)
                    .await
                    .1
                    .result()
                    .is_err()
            );
            drop(ledger);
            let ledger = fixture.reopen();
            ledger.begin_call(3).unwrap();
            assert!(
                found(&ledger, FinalityPhase::Finalize, fixture.success, 3)
                    .await
                    .1
                    .result()
                    .is_ok()
            );
        } else {
            assert!(
                found(&ledger, FinalityPhase::Finalize, fixture.success, 3)
                    .await
                    .1
                    .result()
                    .is_ok()
            );
        }
        for (identity, height) in [
            (fixture.same_block_rejection, 3),
            (fixture.later_rejection, 4),
        ] {
            let ledger = fixture.reopen();
            ledger.begin_call(4).unwrap();
            assert!(
                found(&ledger, FinalityPhase::Finalize, identity, height)
                    .await
                    .1
                    .result()
                    .is_err()
            );
            assert_eq!(
                ledger
                    .finality
                    .load()
                    .unwrap()
                    .record
                    .terminal
                    .unwrap()
                    .pin
                    .identity,
                fixture.success
            );
        }
        let ledger = fixture.reopen();
        ledger.begin_call(0).unwrap();
        let (block, evidence) = ledger
            .finality_located(FinalityPhase::Finalize, None, None)
            .await
            .unwrap()
            .found()
            .unwrap();
        assert_eq!(block.height(), 3);
        assert!(evidence.result().is_ok());
    }
}

#[tokio::test]
async fn substituted_saved_phase_pin_refuses_even_when_other_slot_answers() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let fixture = Fixture::new(3);
    let ledger = fixture.reopen();
    ledger.begin_call(3).unwrap();
    found(&ledger, FinalityPhase::Register, fixture.register, 2).await;
    found(&ledger, FinalityPhase::Finalize, fixture.success, 3).await;
    let mut saved = ledger.finality.load().unwrap();
    saved.record.register.as_mut().unwrap().identity = fixture.success;
    ledger
        .finality
        .compare_and_publish(saved.digest.as_ref(), &saved.record)
        .unwrap();
    drop(ledger);
    let ledger = fixture.reopen();
    ledger.begin_call(0).unwrap();
    assert!(matches!(
        ledger
            .finality_located(FinalityPhase::Finalize, None, None)
            .await,
        Err(PrivateSettlementError::Binding)
    ));
}

#[tokio::test]
async fn ordinary_fee_guard_cannot_authorize_expiry_without_finality() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let fixture = Fixture::new(3);
    let ledger = fixture.reopen();
    let mut saved = ledger.finality.load().unwrap();
    saved.record.ordinary_abort_closed = true;
    ledger
        .finality
        .compare_and_publish(saved.digest.as_ref(), &saved.record)
        .unwrap();
    drop(ledger);
    let ledger = fixture.reopen();
    ledger.begin_call(0).unwrap();
    assert!(ledger.expiry_reached(None).await.unwrap());
    let expiry = ledger.request.manifest().expiry_height;
    for target in [expiry, expiry + 1] {
        assert!(matches!(
            ledger.expiry_reached(Some(target)).await,
            Err(PrivateSettlementError::ReadBudget)
        ));
    }
    assert!(ledger.finality.load().unwrap().record.terminal.is_none());
}

#[tokio::test]
async fn publication_capacity_refusal_does_not_install_unpublished_progress() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let fixture = Fixture::new(3);
    let ledger = fixture.ledger(1);
    ledger.begin_call(3).unwrap();
    assert!(matches!(
        ledger
            .finality_located(FinalityPhase::Register, Some(fixture.register), Some(2))
            .await,
        Err(PrivateSettlementError::FinalityStorage(
            PrivateSettlementFinalityStorageError::Capacity
        ))
    ));
    assert_eq!(lock(&ledger.verifier).unwrap().authenticated_height(), None);
    assert!(ledger.finality.load().unwrap().record.prefix.is_none());
    drop(ledger);
    let ledger = fixture.reopen();
    ledger.begin_call(3).unwrap();
    assert!(
        found(&ledger, FinalityPhase::Register, fixture.register, 2)
            .await
            .1
            .result()
            .is_ok()
    );
}

#[tokio::test]
async fn recovered_success_retains_valid_alternate_prepare_quorum_across_restart() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let fixture = Fixture::with_prepare_quorum(3, true);
    let ledger = fixture.reopen();
    ledger.begin_call(3).unwrap();
    let (block, evidence) = ledger
        .finality_located(FinalityPhase::Finalize, None, Some(3))
        .await
        .unwrap()
        .found()
        .unwrap();
    let receipt =
        VerifiedPrivateSettlementReceipt::verify_recovered(&block, &fixture.barrier, evidence)
            .unwrap();
    assert_ne!(
        receipt.receipt().legs[0].prepare,
        fixture.barrier.prepare_certificates[0]
    );
    drop(ledger);
    let ledger = fixture.reopen();
    ledger.begin_call(0).unwrap();
    assert!(matches!(
        ledger.outcome(&fixture.success).await.unwrap(),
        CommittedOutcome::Applied {
            block_height: Some(3)
        }
    ));
    assert_eq!(fixture.reads.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn prepared_local_carrier_limit_preserves_original_custody_and_phase_lease() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let fixture = Fixture::new(3);
    let restricted = PrivateSettlementRequest::new(
        fixture.request.0.materials.clone(),
        fixture.request.0.endpoints.clone(),
        1,
    )
    .unwrap();
    assert_eq!(restricted.0.digest, fixture.request.0.digest);
    assert_eq!(
        norito::encode_canonical(&restricted.plan()).unwrap(),
        norito::encode_canonical(&fixture.request.plan()).unwrap()
    );
    let ledger = fixture.reopen();
    ledger.begin_call(2).unwrap();
    found(&ledger, FinalityPhase::Register, fixture.register, 2).await;
    let owner = Arc::new(
        FilePrivateSettlementFinality::open(
            fixture.directory.path().join("finality"),
            &[57; 32],
            MAX_PRIVATE_SETTLEMENT_FINALITY_BYTES,
        )
        .unwrap(),
    );
    let account = fixture.client.account_client().unwrap();
    let binding = AccountWorkflowContext::new(account.clone())
        .unwrap()
        .binding();
    let id = |request: &PrivateSettlementRequest| {
        WorkflowIdentityV1::new(&request.plan(), &binding)
            .unwrap()
            .workflow_id()
            .unwrap()
    };
    assert_eq!(id(&restricted), id(&fixture.request));
    let restored = SettlementLedger::new(
        account,
        restricted.clone(),
        ledger.state.clone(),
        fixture.selected.clone(),
        Arc::new(tokio::sync::Semaphore::new(1)),
        ledger.storage.clone(),
        owner
            .bind(id(&restricted), restricted.0.digest, &fixture.selected)
            .unwrap(),
    );
    assert_eq!(restored.finality_lease, ledger.finality_lease);
    restored.begin_call(0).unwrap();
    // Carrier limits govern new effects. A smaller local limit cannot erase independently
    // authenticated original receipt/custody; restore with sufficient capacity before reading.
    let lease = ledger
        .storage
        .acquire_runner(&ledger.finality_lease)
        .unwrap();
    assert!(matches!(
        restored
            .finality_located(FinalityPhase::Register, Some(fixture.register), Some(2))
            .await,
        Err(PrivateSettlementError::Custody(_))
    ));
    drop(lease);
    drop(restored);
    let restored = fixture.reopen();
    restored.begin_call(0).unwrap();
    assert!(
        found(&restored, FinalityPhase::Register, fixture.register, 2)
            .await
            .1
            .result()
            .is_ok()
    );
}

// Native CommitQCs and signed carriers are genuine; execution below remains an explicit
// synthetic fixture. No live network, STARK proving or monetary execution is qualified here.
struct AbortFixture {
    directory: tempfile::TempDir,
    client: Client,
    request: PrivateSettlementRequest,
    manifest: AtomicPrivateSettlementV1,
    barrier: PrivateSettlementPrepareBarrierV1,
    journal: WorkflowJournalV1,
    selected: SumeragiFinalityVerifier,
    abort: TransactionIdentityV1,
    later: Option<TransactionIdentityV1>,
    locator_height: Arc<Mutex<u64>>,
    reads: Arc<Mutex<Vec<String>>>,
}
impl AbortFixture {
    fn new(rejected_abort: bool, later_finalize: Option<bool>) -> Self {
        let mut native = NativeFinalityFixture::start("private-original-abort-final-tip");
        let selected = native.verifier().into_genesis_verifier();
        let mut client = client_with_base_url(base_url());
        client.network_id = native.network_id();
        client.chain = native.chain_id().parse().unwrap();
        let (request, certificates) = prepared(&client);
        let manifest = request.manifest_with(&certificates).unwrap();
        let full = checkpoint(&request, &certificates);
        let (barrier, commit) = bundle(&request, &full);
        let binding = AccountWorkflowContext::new(client.account_client().unwrap())
            .unwrap()
            .binding();
        let mut journal = WorkflowJournalV1::new(&request.plan(), &binding, 1).unwrap();
        super::super::super::tests::complete_round(
            &mut journal,
            AVAILABILITY,
            norito::encode_canonical(&certificates).unwrap(),
        );
        assert!(!journal.steps[PREPARE].is_done());
        let mut proofs = BTreeMap::from([(1, native.genesis_proof().clone())]);
        let (proof, abort_ids) = carrier(
            &mut native,
            &client,
            vec![(
                AbortAtomicPrivateSettlementV1::new(
                    manifest.clone(),
                    PrivateSettlementAbortReasonV1::ParticipantRejected,
                )
                .into(),
                rejected_abort,
            )],
            &manifest.public_fee_intent,
        );
        assert_eq!(proof.height(), 2);
        proofs.insert(2, proof);
        let later = later_finalize.map(|rejected| {
            let (proof, identities) = carrier(
                &mut native,
                &client,
                vec![(
                    FinalizeAtomicPrivateSettlementV1::new(commit).into(),
                    rejected,
                )],
                &manifest.public_fee_intent,
            );
            proofs.insert(proof.height(), proof);
            identities[0]
        });
        let locator_height = Arc::new(Mutex::new(2));
        let locator = locator_height.clone();
        let reads = Arc::new(Mutex::new(Vec::new()));
        let observed = reads.clone();
        let public_manifest = manifest.clone();
        let transport = with_mock_http(
            move |http| {
                assert_eq!(
                    http.method,
                    http::Method::GET,
                    "terminal recovery must never sign or dispatch"
                );
                let path = http.url.path().to_owned();
                observed.lock().unwrap().push(path.clone());
                let (content_type, bytes) = if path.ends_with("/receipt") {
                    let response = PrivateSettlementBundleReceiptResponseV1::Aborted(
                        PrivateSettlementAbortReceiptV1 {
                            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                            network_id: public_manifest.network_id,
                            bundle_id: public_manifest.bundle_id,
                            manifest_digest: public_manifest.manifest_digest().unwrap(),
                            finalized_height: *locator.lock().unwrap(),
                            reason: PrivateSettlementAbortReasonV1::ParticipantRejected,
                        },
                    );
                    ("application/json", norito::json::to_vec(&response)?)
                } else {
                    let height = path.rsplit('/').next().unwrap().parse::<u64>()?;
                    (
                        "application/x-norito",
                        norito::encode_canonical(
                            proofs
                                .get(&height)
                                .expect("no successor or unrelated traffic exists"),
                        )?,
                    )
                };
                Ok(Response::builder()
                    .status(200)
                    .header("content-type", content_type)
                    .body(bytes)?)
            },
            |transport| transport,
        );
        let client = client.with_test_http_transport(transport);
        crate::client::evidence_http_tests::mark_data_model_compatible(&client);
        Self {
            directory: tempfile::tempdir().unwrap(),
            client,
            request,
            manifest,
            barrier,
            journal,
            selected,
            abort: abort_ids[0],
            later,
            locator_height,
            reads,
        }
    }
    fn custody(&self) -> Arc<FilePrivateSettlementFinality> {
        Arc::new(
            FilePrivateSettlementFinality::open(
                self.directory.path().join("finality"),
                &[92; 32],
                MAX_PRIVATE_SETTLEMENT_FINALITY_BYTES,
            )
            .unwrap(),
        )
    }
    fn storage(&self) -> Arc<FileWorkflowStorage> {
        Arc::new(
            FileWorkflowStorage::open_or_create(self.directory.path().join("journal")).unwrap(),
        )
    }
    fn ledger(&self, prepared: bool) -> SettlementLedger {
        let account = self.client.account_client().unwrap();
        let finality = self
            .custody()
            .bind(self.journal.id(), self.request.0.digest, &self.selected)
            .unwrap();
        let state = if prepared {
            PublicContext::prepared(self.barrier.clone(), FINALIZE)
        } else {
            PublicContext::Available {
                manifest: self.manifest.clone(),
                abort: None,
            }
        };
        SettlementLedger::new(
            account,
            self.request.clone(),
            Arc::new(Mutex::new(Some(state))),
            self.selected.clone(),
            Arc::new(tokio::sync::Semaphore::new(1)),
            self.storage(),
            finality,
        )
    }
    fn operation(&self) -> PrivateSettlementOperation {
        self.client
            .account_client()
            .unwrap()
            .private_settlement(
                self.request.clone(),
                self.storage(),
                self.custody(),
                self.selected.clone(),
            )
            .unwrap()
    }
}

#[tokio::test]
async fn aborted_final_tip_before_prepare_recovers_after_cold_reopen_without_phase_or_new_traffic()
{
    let _files = FILE_TESTS.acquire().await.unwrap();
    let mut fixture = AbortFixture::new(false, None);
    fixture.journal.sequence = 1;
    let storage = fixture.storage();
    let bytes = fixture.journal.encode_record().unwrap();
    storage
        .compare_and_store(&fixture.journal.id(), None, &bytes)
        .unwrap();
    drop(storage);
    let operation = fixture.operation();
    let recovered = operation
        .recover(&PrivateSettlementRunOptions::default())
        .await
        .unwrap();
    let VerifiedPrivateSettlementOutcome::Aborted(abort) = recovered.outcome.unwrap() else {
        panic!("Abort became settled money")
    };
    assert_eq!(
        abort.transaction_hash().as_ref(),
        &fixture.abort.signed_transaction_hash
    );
    assert_eq!(abort.receipt().finalized_height, 2);
    assert!(
        recovered.progress.unwrap().steps[PREPARE]
            .transcript_digest
            .is_none()
    );
    drop(operation);
    let first_reads = fixture.reads.lock().unwrap().clone();
    assert_eq!(
        first_reads.len(),
        3,
        "one untrusted locator and H1/H2 native proofs only"
    );
    let operation = fixture.operation();
    let options = PrivateSettlementRunOptions {
        max_finality_proof_reads: 1,
        ..PrivateSettlementRunOptions::default()
    };
    let recovered = operation.recover(&options).await.unwrap();
    assert!(matches!(
        recovered.outcome,
        Some(VerifiedPrivateSettlementOutcome::Aborted(_))
    ));
    assert_eq!(
        *fixture.reads.lock().unwrap(),
        first_reads,
        "authenticated terminal pin needs no traffic"
    );
    assert_eq!(
        fixture
            .storage()
            .load(&fixture.journal.id())
            .unwrap()
            .unwrap(),
        bytes
    );
    let stored = fixture.ledger(false).finality.load().unwrap();
    assert_eq!(
        stored.record.terminal.unwrap().kind,
        FinalityTerminalKind::Aborted
    );
    assert_eq!(
        MAX_PRIVATE_SETTLEMENT_FINALITY_BYTES,
        3 * iroha_data_model::sumeragi_finality::MAX_FINALITY_CHECKPOINT_BYTES + 4096
    );
}

#[tokio::test]
async fn forged_abort_height_and_included_rejection_never_create_abort_authority() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let rejected = AbortFixture::new(true, None);
    let ledger = rejected.ledger(false);
    ledger.begin_call(4).unwrap();
    assert!(
        ledger
            .recover_business(&rejected.journal, None)
            .await
            .is_err()
    );
    assert!(ledger.finality.load().unwrap().record.terminal.is_none());

    let fixture = AbortFixture::new(false, Some(true));
    *fixture.locator_height.lock().unwrap() = 3;
    let ledger = fixture.ledger(false);
    ledger.begin_call(4).unwrap();
    assert!(
        ledger
            .recover_business(&fixture.journal, None)
            .await
            .is_err()
    );
    assert!(ledger.finality.load().unwrap().record.terminal.is_none());
    drop(ledger);
    *fixture.locator_height.lock().unwrap() = 2;
    let ledger = fixture.ledger(false);
    ledger.begin_call(2).unwrap();
    assert!(matches!(
        ledger
            .recover_business(&fixture.journal, None)
            .await
            .unwrap(),
        Some(VerifiedPrivateSettlementOutcome::Aborted(_))
    ));
}

#[tokio::test]
async fn abort_terminal_is_immutable_while_exact_later_rejected_finalize_survives_restart() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let fixture = AbortFixture::new(false, Some(true));
    let ledger = fixture.ledger(true);
    ledger.begin_call(3).unwrap();
    assert!(matches!(
        ledger
            .recover_business(&fixture.journal, None)
            .await
            .unwrap(),
        Some(VerifiedPrivateSettlementOutcome::Aborted(_))
    ));
    let rejected = fixture.later.unwrap();
    assert!(
        found(&ledger, FinalityPhase::Finalize, rejected, 3)
            .await
            .1
            .result()
            .is_err()
    );
    let original_terminal = ledger.finality.load().unwrap().record.terminal.unwrap();
    assert_eq!(original_terminal.kind, FinalityTerminalKind::Aborted);
    assert_eq!(original_terminal.pin.identity, fixture.abort);
    drop(ledger);
    let ledger = fixture.ledger(true);
    ledger.begin_call(0).unwrap();
    assert!(matches!(
        ledger.outcome(&rejected).await.unwrap(),
        CommittedOutcome::Rejected { .. }
    ));
    assert!(matches!(
        ledger
            .recover_business(&fixture.journal, None)
            .await
            .unwrap(),
        Some(VerifiedPrivateSettlementOutcome::Aborted(_))
    ));
    assert_eq!(
        ledger
            .finality
            .load()
            .unwrap()
            .record
            .terminal
            .unwrap()
            .pin
            .identity,
        fixture.abort
    );
}

#[tokio::test]
async fn conflicting_applied_terminal_or_substituted_terminal_kind_is_refused() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let fixture = AbortFixture::new(false, Some(false));
    let ledger = fixture.ledger(true);
    ledger.begin_call(3).unwrap();
    assert!(matches!(
        ledger
            .recover_business(&fixture.journal, None)
            .await
            .unwrap(),
        Some(VerifiedPrivateSettlementOutcome::Aborted(_))
    ));
    assert!(matches!(
        ledger
            .finality_located(FinalityPhase::Finalize, fixture.later, Some(3))
            .await,
        Err(PrivateSettlementError::Binding)
    ));
    let mut saved = ledger.finality.load().unwrap();
    assert_eq!(
        saved.record.terminal.as_ref().unwrap().kind,
        FinalityTerminalKind::Aborted
    );
    saved.record.terminal.as_mut().unwrap().kind = FinalityTerminalKind::Settled;
    ledger
        .finality
        .compare_and_publish(saved.digest.as_ref(), &saved.record)
        .unwrap();
    drop(ledger);
    let ledger = fixture.ledger(true);
    ledger.begin_call(0).unwrap();
    assert!(
        ledger
            .finality_located(FinalityPhase::Abort, None, None)
            .await
            .is_err(),
        "corrupt other-kind pin must not fallback to prefix"
    );
}

#[test]
fn inclusion_window_closes_exactly_where_torii_stops_admitting_the_carrier() {
    // Register: admitted while `height + 2 <= expiry`.
    assert!(!inclusion_window_closed_at(Some(8), 2, 10));
    assert!(inclusion_window_closed_at(Some(9), 2, 10));
    // Finalize: admitted while `height + 1 <= expiry`.
    assert!(!inclusion_window_closed_at(Some(9), 1, 10));
    assert!(inclusion_window_closed_at(Some(10), 1, 10));
    assert!(inclusion_window_closed_at(Some(11), 1, 10));
    // No authenticated height closes nothing; an overflowing height closes everything.
    assert!(!inclusion_window_closed_at(None, 1, 10));
    assert!(inclusion_window_closed_at(Some(u64::MAX), 1, u64::MAX));
}
