//! Full journal restart with real signatures/QCs and synthetic execution over owned transports.

use super::*;
use crate::workflow::file_test::FILE_TESTS;
use crate::{
    http::{HttpTransport, Response, StatusCode, TransportFuture, TransportRequest},
    http_default::DefaultHttpTransport,
};
use iroha_data_model::{
    nexus::PrivateSettlementAbortReceiptV1, sumeragi_finality::SumeragiFinalityProof,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::AtomicBool,
};

struct World {
    native: NativeFinalityFixture,
    proofs: BTreeMap<u64, SumeragiFinalityProof>,
    carriers: BTreeMap<String, u64>,
    receipt: Option<PrivateSettlementBundleReceiptResponseV1>,
    submissions: usize,
    defer_registration_observation: bool,
    defer_terminal_observation: bool,
    hold_finalize: bool,
    reject_register: bool,
    reject_finalize: bool,
    fail_next_proof_at: Option<u64>,
    fail_next_receipt: bool,
    shed_forwarded_register: bool,
    // Refuse Register as Torii does once fewer than two inclusion heights remain.
    refuse_late_register: bool,
    // Stateful committees answering the committee endpoints instead of scripted phases.
    sidecars: Option<Arc<crash_recovery::Sidecars>>,
}
struct Transport(Mutex<World>);

#[path = "tests/crash_recovery.rs"]
mod crash_recovery;
#[path = "tests/precedence.rs"]
mod precedence;

#[derive(Debug, thiserror::Error)]
#[error("restricted-original-phase-cause")]
struct OriginalPhaseFailure(usize);

struct FailingPhases(AtomicUsize);

impl SettlementPhases for FailingPhases {
    fn run(&self, _: usize, _: WorkflowJournalV1, _: PhasePass) -> WorkflowFuture<'_, PhaseRun> {
        Box::pin(async move {
            PhaseRun::from(Err(PrivateSettlementError::Protocol(eyre::Report::new(
                OriginalPhaseFailure(self.0.fetch_add(1, Ordering::SeqCst)),
            ))))
        })
    }
}

#[tokio::test]
async fn private_settlement_phase_preserves_original_typed_error_without_journaling_it() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let native = NativeFinalityFixture::start("private-settlement-original-phase-error");
    let mut client = client_with_base_url(base_url());
    client.network_id = native.network_id();
    client.chain = native.chain_id().parse().unwrap();
    crate::client::evidence_http_tests::mark_data_model_compatible(&client);
    let (request, _) = prepared(&client);
    let directory = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(directory.path().join("journal")).unwrap());
    let finality = Arc::new(
        FilePrivateSettlementFinality::open(
            directory.path().join("finality"),
            &[53; 32],
            2 * 1024 * 1024,
        )
        .unwrap(),
    );
    let mut operation = client
        .account_client()
        .unwrap()
        .private_settlement(request, storage.clone(), finality, native.verifier())
        .unwrap();
    Arc::get_mut(&mut operation.driver).unwrap().phases =
        Arc::new(FailingPhases(AtomicUsize::new(0)));
    for attempt in 0..2 {
        let error = operation
            .run(&PrivateSettlementRunOptions::default())
            .await
            .unwrap_err();
        let PrivateSettlementError::Protocol(original) = error else {
            panic!("original typed phase failure was replaced: {error:?}");
        };
        assert_eq!(
            original.downcast_ref::<OriginalPhaseFailure>().unwrap().0,
            attempt
        );
        let bytes = storage.load(&operation.id()).unwrap().unwrap();
        assert!(
            !bytes
                .windows(b"restricted-original-phase-cause".len())
                .any(|window| window == b"restricted-original-phase-cause")
        );
    }
}
impl std::fmt::Debug for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SyntheticPrivateSettlementTransport")
    }
}
fn json<T: norito::json::JsonSerialize>(
    status: StatusCode,
    value: &T,
) -> eyre::Result<Response<Vec<u8>>> {
    Ok(Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(norito::json::to_vec(value)?)?)
}
impl Transport {
    fn respond(&self, request: &TransportRequest) -> eyre::Result<Response<Vec<u8>>> {
        let (sidecars, height) = {
            let world = self.0.lock().unwrap();
            (world.sidecars.clone(), world.native.latest().height())
        };
        if let Some(sidecars) = sidecars.filter(|sidecars| sidecars.serves(&request.url)) {
            return sidecars.respond(request, height);
        }
        let mut world = self.0.lock().unwrap();
        let path = request.url.path();
        if path.ends_with("/bundles") {
            let request: PrivateSettlementBundleSubmitRequestV1 =
                norito::json::from_slice(&request.body)
                    .expect("exact SDK carrier request must decode at the owned transport");
            let transaction = request.transaction;
            let manifest = exact_private_settlement_carrier_v1(&transaction)?.clone();
            transaction.verify_signature()?;
            assert_eq!(transaction.payload().authority(), manifest.sponsor());
            assert_eq!(
                transaction.payload().fee_payment,
                manifest.public_fee_intent
            );
            world.submissions += 1;
            assert!(
                !world.carriers.contains_key(&transaction.hash().to_string()),
                "restart must preserve the original carrier instead of resubmitting it"
            );
            let header = world.native.next_header();
            let height = header.height().get();
            let Executable::Instructions(instructions) = transaction.instructions() else {
                panic!("carrier must be a direct instruction")
            };
            let rejected;
            if let Some(finalize) = instructions[0]
                .as_any()
                .downcast_ref::<FinalizeAtomicPrivateSettlementV1>()
            {
                if world.hold_finalize {
                    return Err(eyre!("simulated ambiguous Finalize submission"));
                }
                assert!(height <= manifest.expiry_height);
                rejected = world.reject_finalize;
                if !rejected {
                    world.receipt = Some(PrivateSettlementBundleReceiptResponseV1::Finalized(
                        finalize.commit_bundle.clone().into_receipt(height),
                    ));
                }
            } else if let Some(abort) = instructions[0]
                .as_any()
                .downcast_ref::<AbortAtomicPrivateSettlementV1>()
            {
                assert!(world.receipt.is_none());
                rejected = (abort.reason == PrivateSettlementAbortReasonV1::Expired)
                    != (height > manifest.expiry_height);
                if !rejected {
                    world.receipt = Some(PrivateSettlementBundleReceiptResponseV1::Aborted(
                        PrivateSettlementAbortReceiptV1 {
                            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                            bundle_id: manifest.bundle_id,
                            network_id: manifest.network_id,
                            manifest_digest: manifest.manifest_digest()?,
                            reason: abort.reason,
                            finalized_height: height,
                        },
                    ));
                }
            } else {
                if world.refuse_late_register
                    && world.native.latest().height() + 2 > manifest.expiry_height
                {
                    return json(
                        StatusCode::BAD_REQUEST,
                        &iroha_torii_shared::ErrorEnvelope::new(
                            "private_settlement_invalid_carrier",
                            "private-settlement carrier is invalid",
                        ),
                    );
                }
                rejected = world.reject_register;
                if let (false, Some(sidecars), Some(register)) = (
                    rejected,
                    &world.sidecars,
                    instructions[0]
                        .as_any()
                        .downcast_ref::<RegisterAtomicPrivateSettlementPrepareV1>(),
                ) {
                    sidecars.register(register.barrier.clone());
                }
            }
            let hash = transaction.hash();
            let mut builder = BlockBuilder::new(header);
            builder.push_transaction(transaction);
            let mut block = builder.build(BlockSignatures::default());
            block.set_execution_outputs(
                vec![ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
                    input_index: 0,
                    result: TransactionResult::new(if rejected {
                        Err(TransactionRejectionReason::LimitCheck(
                            TransactionLimitError {
                                reason: "synthetic carrier rejection".into(),
                            },
                        ))
                    } else {
                        Ok(Vec::new())
                    }),
                    completions: Vec::new(),
                })],
                0,
                BTreeMap::default(),
                Vec::new(),
                AxtPolicySnapshot::default(),
                BTreeSet::default(),
                &ExecutionOutputLimits {
                    max_outputs: 16,
                    max_output_bytes: 16 * 1024 * 1024,
                    max_total_output_bytes: 32 * 1024 * 1024,
                    max_executed_wire_bytes: 32 * 1024 * 1024,
                },
            )?;
            let proof = world.native.certify(block);
            world.proofs.insert(height, proof);
            world.carriers.insert(hash.to_string(), height);
            // Both carriers commit even though the first response is lost. Recovery must
            // authenticate that exact input/output, never create another signed carrier.
            if world.submissions == 1 && world.shed_forwarded_register {
                let mut response = json(
                    StatusCode::SERVICE_UNAVAILABLE,
                    &iroha_torii_shared::ErrorEnvelope::new(
                        "private_settlement_overloaded",
                        "busy",
                    ),
                )?;
                response
                    .headers_mut()
                    .insert("retry-after", http::HeaderValue::from_static("1"));
                return Ok(response);
            }
            if world.submissions == 1 || world.defer_terminal_observation {
                return Err(eyre!("simulated lost carrier response"));
            }
            return json(
                StatusCode::ACCEPTED,
                &PrivateSettlementBundleSubmitResponseV1 {
                    bundle_id: manifest.bundle_id,
                    accepted_at_height: height,
                    carrier_id: hash.into(),
                },
            );
        }
        if path.ends_with("/receipt") {
            if std::mem::take(&mut world.fail_next_receipt) {
                return Err(eyre::Report::new(norito::Error::AllocationFailed {
                    bytes: 29,
                }));
            }
            let response = match &world.receipt {
                Some(receipt) if !world.defer_terminal_observation => receipt.clone(),
                _ => PrivateSettlementBundleReceiptResponseV1::Pending {
                    bundle_id: path.split('/').rev().nth(1).unwrap().parse()?,
                },
            };
            return json(StatusCode::OK, &response);
        }
        if path.ends_with("/transactions/status") {
            let hash = request
                .url
                .query_pairs()
                .find(|(k, _)| k == "hash")
                .unwrap()
                .1
                .into_owned();
            let Some(height) = world.carriers.get(&hash) else {
                let signed_hash: HashOf<SignedTransaction> = hash.parse()?;
                let envelope = iroha_torii_shared::ErrorEnvelope::new(
                    iroha_torii_shared::PIPELINE_TRANSACTION_STATUS_NOT_FOUND_CODE,
                    "exact original carrier is absent",
                )
                .with_details(iroha_torii_shared::ErrorDetails {
                    pipeline_transaction_status_not_found: Some(
                        iroha_torii_shared::PipelineTransactionStatusNotFoundV1::new(
                            &signed_hash,
                            "global",
                        ),
                    ),
                    ..Default::default()
                });
                return json(StatusCode::NOT_FOUND, &envelope);
            };
            if world.defer_registration_observation {
                return Err(eyre!("simulated Register observation interruption"));
            }
            if world.defer_terminal_observation
                && world.receipt.is_some()
                && *height == world.native.latest().height()
            {
                return Err(eyre!("simulated terminal observation interruption"));
            }
            return json(
                StatusCode::OK,
                &norito::json!({ "hash": hash, "scope": "global", "resolved_from": "state", "status": { "kind": "Applied", "block_height": height } }),
            );
        }
        let height: u64 = path.rsplit('/').next().unwrap().parse()?;
        if world.fail_next_proof_at == Some(height) {
            world.fail_next_proof_at = None;
            return Err(eyre::Report::new(norito::Error::AllocationFailed {
                bytes: 17,
            }));
        }
        let proof = world
            .proofs
            .get(&height)
            .ok_or_else(|| eyre!("fixture height {height} unavailable"))?;
        Ok(Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/x-norito")
            .body(norito::encode_canonical(proof)?)?)
    }
}
impl HttpTransport for Transport {
    fn send_blocking(&self, request: TransportRequest) -> eyre::Result<Response<Vec<u8>>> {
        self.respond(&request)
    }
    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        Box::pin(async move { self.respond(&request) })
    }
}
struct Phases {
    request: PrivateSettlementRequest,
    certificates: Vec<PrivateSettlementSidecarAvailabilityV1>,
    availability_calls: AtomicUsize,
    promoted: AtomicBool,
    stop_before_promotion: AtomicBool,
    // Governed Register limit for the next opened handle; zero keeps the fixture's limit.
    carrier_cap: std::sync::atomic::AtomicU64,
}
impl SettlementPhases for Phases {
    fn run(
        &self,
        phase: usize,
        journal: WorkflowJournalV1,
        pass: PhasePass,
    ) -> WorkflowFuture<'_, PhaseRun> {
        Box::pin(async move {
            self.scripted(phase, journal, pass == PhasePass::Probe)
                .await
                .into()
        })
    }
}
impl Phases {
    fn scripted(
        &self,
        phase: usize,
        journal: WorkflowJournalV1,
        read_only: bool,
    ) -> WorkflowFuture<'_, std::result::Result<Option<Vec<u8>>, PrivateSettlementError>> {
        Box::pin(async move {
            if read_only {
                return Ok(None);
            }
            if phase == AVAILABILITY {
                self.availability_calls.fetch_add(1, Ordering::SeqCst);
                return Ok(Some(norito::encode_canonical(&self.certificates)?));
            }
            assert_eq!(
                transcript::<Vec<PrivateSettlementSidecarAvailabilityV1>>(&journal, AVAILABILITY)?,
                self.certificates,
                "the exact selected availability quorum must be durable before promotion"
            );
            if phase == PREPARE {
                if self.stop_before_promotion.swap(false, Ordering::SeqCst) {
                    return Err(PrivateSettlementError::Worker(NativeWorkerError::Panicked));
                }
                self.promoted.store(true, Ordering::SeqCst);
                let manifest = self.request.manifest_with(&self.certificates)?;
                return Ok(Some(norito::encode_canonical(&phase_certificates(
                    &self.request,
                    &manifest,
                    PrivateSettlementPhaseV1::Prepare,
                    private_settlement_reserved_prepared_digest_v1(),
                ))?));
            }
            assert_eq!(phase, COMMIT);
            assert!(journal.steps[REGISTER].is_done());
            let barrier = self.request.barrier(&journal)?;
            Ok(Some(norito::encode_canonical(&phase_certificates(
                &self.request,
                &barrier.manifest,
                PrivateSettlementPhaseV1::Commit,
                barrier.prepared_bundle_digest,
            ))?))
        })
    }
}

fn restart_fixture(
    expiry: u64,
    defer_registration_observation: bool,
    stop_before_promotion: bool,
) -> (
    impl Fn() -> PrivateSettlementOperation,
    Arc<Transport>,
    Arc<Phases>,
) {
    let native = NativeFinalityFixture::start("prepared-private-settlement-operation");
    let verifier = native.verifier();
    let mut client = client_with_base_url(base_url());
    client.network_id = native.network_id();
    client.chain = native.chain_id().parse().unwrap();
    let (request, certificates) = prepared_with_expiry(&client, expiry);
    let transport = Arc::new(Transport(Mutex::new(World {
        proofs: BTreeMap::from([(1, native.genesis_proof().clone())]),
        native,
        carriers: BTreeMap::new(),
        receipt: None,
        submissions: 0,
        defer_registration_observation,
        defer_terminal_observation: false,
        hold_finalize: false,
        reject_register: false,
        reject_finalize: false,
        fail_next_proof_at: None,
        fail_next_receipt: false,
        shed_forwarded_register: false,
        refuse_late_register: false,
        sidecars: None,
    })));
    let client =
        client.with_test_http_transport(DefaultHttpTransport::from_shared(transport.clone()));
    crate::client::evidence_http_tests::mark_data_model_compatible(&client);
    let account = client.account_client().unwrap();
    let phases = Arc::new(Phases {
        request: request.clone(),
        certificates,
        availability_calls: AtomicUsize::new(0),
        promoted: AtomicBool::new(false),
        stop_before_promotion: AtomicBool::new(stop_before_promotion),
        carrier_cap: std::sync::atomic::AtomicU64::new(0),
    });
    let dir = tempfile::tempdir().unwrap();
    let finality_key = [54; 32];
    let phase_owner = phases.clone();
    let open = move || {
        let storage =
            Arc::new(FileWorkflowStorage::open_or_create(dir.path().join("settlement")).unwrap());
        let finality = Arc::new(
            FilePrivateSettlementFinality::open(
                dir.path().join("finality"),
                &finality_key,
                2 * 1024 * 1024,
            )
            .unwrap(),
        );
        // As native preparation does: the caller's allowance stays the fixture's, and the
        // governed limit bounds Register only.
        let request = match phase_owner.carrier_cap.load(Ordering::SeqCst) {
            0 => request.clone(),
            cap => PrivateSettlementRequest::with_register_limit(
                request.0.materials.clone(),
                request.0.endpoints.clone(),
                request.0.max_carrier_bytes,
                cap,
            )
            .unwrap(),
        };
        let mut operation = account
            .private_settlement(request, storage, finality, verifier.clone())
            .unwrap();
        Arc::get_mut(&mut operation.driver).unwrap().phases = phase_owner.clone();
        operation
    };
    (open, transport, phases)
}

async fn restart_operation(defer_registration_observation: bool) {
    let (open, transport, phases) = restart_fixture(100, defer_registration_observation, true);
    let first = open();
    let id = first.id();
    assert!(
        first
            .run(&PrivateSettlementRunOptions::default())
            .await
            .is_err()
    );
    assert!(!phases.promoted.load(Ordering::SeqCst));
    assert_eq!(phases.availability_calls.load(Ordering::SeqCst), 1);
    drop(first);
    let resumed = open();
    assert_eq!(resumed.id(), id);
    let _ = resumed
        .recover(&PrivateSettlementRunOptions::default())
        .await;
    assert!(
        !phases.promoted.load(Ordering::SeqCst),
        "read-only recovery cannot upload"
    );
    let resumed = if defer_registration_observation {
        let mut options = PrivateSettlementRunOptions::default();
        options.workflow.observation_timeout = Duration::from_millis(100);
        options.workflow.poll_interval = Duration::from_millis(10);
        let interrupted = resumed.run(&options).await;
        assert!(interrupted.is_err());
        let journal = resumed
            .load()
            .expect("live context can read its exact journal")
            .unwrap();
        assert!(
            journal.steps[REGISTER]
                .transaction
                .as_ref()
                .unwrap()
                .signed_transaction
                .is_some()
        );
        let signed = journal.steps[REGISTER]
            .transaction
            .as_ref()
            .unwrap()
            .signed_transaction
            .as_ref()
            .unwrap();
        let transaction = crate::client::workflow_ledger::decode_signed(signed).unwrap();
        let body = norito::json::to_vec(&PrivateSettlementBundleSubmitRequestV1 { transaction })
            .expect("exact signed Register must serialize for the original submission endpoint");
        let _: PrivateSettlementBundleSubmitRequestV1 = norito::json::from_slice(&body).expect(
            "exact signed Register must roundtrip through the original submission endpoint",
        );
        if transport.0.lock().unwrap().submissions == 0 {
            let request = norito::json::from_slice(&body).unwrap();
            let direct = resumed
                .driver
                .account
                .client()
                .submit_private_settlement_bundle_v1(&request);
            panic!(
                "Register never reached the owned transport; exact helper diagnosis: {direct:?}; operation: {interrupted:?}"
            );
        }
        assert_eq!(transport.0.lock().unwrap().submissions, 1);
        drop(resumed);
        transport.0.lock().unwrap().defer_registration_observation = false;
        let restarted = open();
        assert_eq!(restarted.id(), id);
        restarted
    } else {
        resumed
    };
    let settled = resumed
        .run(&PrivateSettlementRunOptions::default())
        .await
        .expect("file-backed unresolved signed Register must reopen before its certificate context is restored");
    assert_eq!(
        settled
            .outcome
            .settled_receipt()
            .unwrap()
            .receipt()
            .finalized_height,
        3
    );
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    assert_eq!(phases.availability_calls.load(Ordering::SeqCst), 1);
    let original_hash = settled
        .outcome
        .settled_receipt()
        .unwrap()
        .transaction_hash();
    drop(resumed);
    let restarted = open();
    let recovered = restarted
        .recover(&PrivateSettlementRunOptions::default())
        .await
        .unwrap();
    assert_eq!(
        recovered
            .outcome
            .unwrap()
            .settled_receipt()
            .unwrap()
            .transaction_hash(),
        original_hash
    );
    assert_eq!(
        transport.0.lock().unwrap().submissions,
        2,
        "final-tip restart cannot create a third paid carrier"
    );
    assert_eq!(transport.0.lock().unwrap().native.latest().height(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_operation_restarts_exact_checkpoint_and_recovers_lost_response_at_final_tip()
 {
    let _files = FILE_TESTS.acquire().await.unwrap();
    restart_operation(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_unresolved_signed_register_reopens_from_original_file_journal() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    restart_operation(true).await;
}

fn interrupted_options() -> PrivateSettlementRunOptions {
    let mut options = PrivateSettlementRunOptions::default();
    options.workflow.observation_timeout = Duration::from_millis(100);
    options.workflow.poll_interval = Duration::from_millis(10);
    options
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_abort_reopens_lost_register_and_abort_responses_once() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, transport, phases) = restart_fixture(4, true, false);
    let options = interrupted_options();
    let reason = PrivateSettlementAbortReasonV1::ParticipantRejected;
    let fresh = open();
    assert!(matches!(
        fresh.abort(reason, &options).await,
        Err(PrivateSettlementError::Unresolved)
    ));
    assert!(fresh.run(&options).await.is_err());
    assert_eq!(transport.0.lock().unwrap().submissions, 1);
    // A second handle may be in a different process. Both choices acquire the same file lease.
    let lease = fresh.storage.acquire_runner(&fresh.action_lease).unwrap();
    for competing in [
        open().abort(reason, &options).await,
        open().run(&options).await,
    ] {
        assert!(matches!(
            competing,
            Err(PrivateSettlementError::Custody(error)) if error.kind == crate::workflow::WorkflowStorageErrorKind::Busy
        ));
    }
    assert_eq!(transport.0.lock().unwrap().submissions, 1);
    drop(lease);
    drop(fresh);

    {
        let mut world = transport.0.lock().unwrap();
        world.defer_registration_observation = false;
        world.defer_terminal_observation = true;
    }
    let aborting = open();
    assert!(aborting.abort(reason, &options).await.is_err());
    let active = aborting.active_abort().unwrap().unwrap();
    assert_eq!(active.reason, reason);
    let journal = active.handle.journal_snapshot().unwrap().unwrap();
    let tx = journal.steps[0].transaction.as_ref().unwrap();
    assert_eq!(tx.attempts.len(), 1);
    let signed =
        crate::client::workflow_ledger::decode_signed(tx.signed_transaction.as_ref().unwrap())
            .unwrap();
    assert_eq!(tx.current_identity(), Some(identity(&signed)));
    let id = signed.hash();
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    drop(aborting);

    let conflicting = open()
        .abort(PrivateSettlementAbortReasonV1::AuditUnavailable, &options)
        .await;
    assert!(matches!(
        conflicting,
        Err(PrivateSettlementError::CarrierConflict)
    ));
    transport.0.lock().unwrap().defer_terminal_observation = false;
    let recovered = open().recover(&options).await.unwrap().outcome.unwrap();
    let receipt = recovered.abort_receipt().unwrap();
    assert_eq!(receipt.transaction_hash(), id);
    assert_eq!(receipt.receipt().reason, reason);
    assert_eq!(receipt.receipt().finalized_height, 3);
    for result in [
        open().abort(reason, &options).await,
        open().run(&options).await,
    ] {
        assert_eq!(
            result
                .unwrap()
                .outcome
                .abort_receipt()
                .unwrap()
                .transaction_hash(),
            id
        );
    }
    assert_eq!(phases.availability_calls.load(Ordering::SeqCst), 1);
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_an_outstanding_finalize_excludes_abort_until_verified_expiry() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let expiry = 3;
    let (open, transport, _) = restart_fixture(expiry, false, false);
    transport.0.lock().unwrap().hold_finalize = true;
    let options = interrupted_options();
    let finalize = open();
    assert!(finalize.run(&options).await.is_err());
    assert!(
        finalize.load().unwrap().unwrap().steps[FINALIZE]
            .transaction
            .as_ref()
            .unwrap()
            .current_identity()
            .is_some()
    );
    drop(finalize);

    let reason = PrivateSettlementAbortReasonV1::Expired;
    assert!(matches!(
        open()
            .abort(
                PrivateSettlementAbortReasonV1::ParticipantRejected,
                &options
            )
            .await,
        Err(PrivateSettlementError::CarrierConflict)
    ));
    // At h_e - 1 there is still a height at which Finalize could execute.
    assert_eq!(
        transport.0.lock().unwrap().native.latest().height(),
        expiry - 1
    );
    assert!(open().abort(reason, &options).await.is_err());
    {
        let mut world = transport.0.lock().unwrap();
        let stale = world.native.latest().clone();
        world.proofs.insert(expiry, stale);
    }
    assert!(open().abort(reason, &options).await.is_err());
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
    {
        let mut world = transport.0.lock().unwrap();
        let block = world
            .native
            .block_with_submitted_work(world.native.next_header());
        let boundary = world.native.certify(block);
        assert_eq!(boundary.height(), expiry);
        world.proofs.insert(expiry, boundary);
    }
    let result = open()
        .abort(reason, &PrivateSettlementRunOptions::default())
        .await
        .unwrap();
    let abort = result.outcome.abort_receipt().unwrap();
    assert_eq!(abort.receipt().finalized_height, expiry + 1);
    assert_eq!(abort.receipt().reason, reason);
    let id = abort.transaction_hash();
    let again = open().abort(reason, &options).await.unwrap();
    assert_eq!(
        again.outcome.abort_receipt().unwrap().transaction_hash(),
        id
    );
    assert_eq!(transport.0.lock().unwrap().submissions, 3);
}

fn advance_tip(transport: &Transport, height: u64) {
    let mut world = transport.0.lock().unwrap();
    while world.native.latest().height() < height {
        let block = world
            .native
            .block_with_submitted_work(world.native.next_header());
        let proof = world.native.certify(block);
        world.proofs.insert(proof.height(), proof);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_expiry_walk_resumes_after_each_read_budget_before_prepare_quorum() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let expiry = 4;
    let (open, transport, _) = restart_fixture(expiry, false, true);
    let options = interrupted_options();
    assert!(open().run(&options).await.is_err());
    let original = open().load().unwrap().unwrap();
    assert!(original.steps[AVAILABILITY].is_done());
    assert!(!original.steps[PREPARE].is_done());
    advance_tip(&transport, expiry + 1);
    let bounded = PrivateSettlementRunOptions {
        max_finality_proof_reads: 1,
        ..options
    };
    for _ in 2..=expiry {
        assert!(matches!(
            open()
                .abort(PrivateSettlementAbortReasonV1::Expired, &bounded)
                .await,
            Err(PrivateSettlementError::ReadBudget)
        ));
        assert!(open().active_abort().unwrap().is_none());
        assert_eq!(transport.0.lock().unwrap().submissions, 0);
    }
    let result = open()
        .abort(PrivateSettlementAbortReasonV1::Expired, &options)
        .await
        .unwrap();
    assert_eq!(
        result
            .outcome
            .abort_receipt()
            .unwrap()
            .receipt()
            .finalized_height,
        expiry + 2
    );
    assert_eq!(transport.0.lock().unwrap().submissions, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_never_registered_expiry_requires_finality_strictly_past_expiry() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let expiry = 4;
    let ordinary = PrivateSettlementAbortReasonV1::ParticipantRejected;
    let expired = PrivateSettlementAbortReasonV1::Expired;
    let options = interrupted_options();
    for rejected in [false, true] {
        let (open, transport, phases) = restart_fixture(expiry, false, false);
        let operation = open();
        if rejected {
            transport.0.lock().unwrap().reject_register = true;
            assert!(operation.run(&options).await.is_err());
        } else {
            // Crash after the durable Prepare transcript, before signing Register.
            let binding = AccountWorkflowContext::new(operation.driver.account.clone())
                .unwrap()
                .binding();
            let journal = checkpoint_with_binding(&phases.request, &phases.certificates, &binding);
            operation
                .storage
                .compare_and_store(&journal.id(), None, &journal.encode_record().unwrap())
                .unwrap();
        }
        drop(operation);
        let initial = usize::from(rejected);
        assert!(matches!(
            open().abort(ordinary, &options).await,
            Err(PrivateSettlementError::Unresolved)
        ));
        for height in [expiry - 1, expiry] {
            advance_tip(&transport, height);
            assert!(open().abort(expired, &options).await.is_err());
            assert!(open().active_abort().unwrap().is_none());
            assert!(open().recover(&options).await.unwrap().outcome.is_none());
            assert_eq!(transport.0.lock().unwrap().submissions, initial);
        }
        advance_tip(&transport, expiry + 1);
        let result = open().abort(expired, &options).await.unwrap();
        let receipt = result.outcome.abort_receipt().unwrap();
        assert_eq!(receipt.receipt().reason, expired);
        assert_eq!(receipt.receipt().finalized_height, expiry + 2);
        assert_eq!(
            open()
                .recover(&options)
                .await
                .unwrap()
                .outcome
                .unwrap()
                .abort_receipt()
                .unwrap()
                .transaction_hash(),
            receipt.transaction_hash()
        );
        assert_eq!(transport.0.lock().unwrap().submissions, initial + 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_register_resumed_one_height_before_expiry_keeps_expired_close_out() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let expiry = 4;
    let expired = PrivateSettlementAbortReasonV1::Expired;
    let options = interrupted_options();
    // `known`: this wallet has already authenticated height `expiry - 1` locally.
    for known in [false, true] {
        let (open, transport, phases) = restart_fixture(expiry, false, false);
        transport.0.lock().unwrap().refuse_late_register = true;
        // Crash after the durable Prepare transcript, before signing Register.
        let operation = open();
        let binding = AccountWorkflowContext::new(operation.driver.account.clone())
            .unwrap()
            .binding();
        let journal = checkpoint_with_binding(&phases.request, &phases.certificates, &binding);
        operation
            .storage
            .compare_and_store(&journal.id(), None, &journal.encode_record().unwrap())
            .unwrap();
        drop(operation);
        advance_tip(&transport, expiry - 1);
        if known {
            // An early Expired request authenticates the tip, then waits for expiry.
            assert!(open().abort(expired, &options).await.is_err());
            assert!(open().active_abort().unwrap().is_none());
        }
        // Ordinary resume one height before expiry: admission refuses Register.
        assert!(open().run(&options).await.is_err());
        let register = open().load().unwrap().unwrap().steps[REGISTER]
            .transaction
            .clone()
            .unwrap();
        // With the closed window known, no Register identity is created at all.
        assert_eq!(register.current_identity().is_some(), !known);
        let refused = transport.0.lock().unwrap().submissions;
        assert_eq!(refused == 0, known);
        assert!(transport.0.lock().unwrap().carriers.is_empty());
        // Explicit close-out strictly past expiry, then a verified Abort releases the wallet.
        advance_tip(&transport, expiry + 1);
        let result = open().abort(expired, &options).await.unwrap();
        let receipt = result.outcome.abort_receipt().unwrap();
        assert_eq!(receipt.receipt().reason, expired);
        assert_eq!(receipt.receipt().finalized_height, expiry + 2);
        assert_eq!(
            open()
                .recover(&options)
                .await
                .unwrap()
                .outcome
                .unwrap()
                .abort_receipt()
                .unwrap()
                .transaction_hash(),
            receipt.transaction_hash()
        );
        assert_eq!(transport.0.lock().unwrap().submissions, refused + 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_register_signing_applies_the_admission_carrier_reservation() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, transport, phases) = restart_fixture(100, false, false);
    let operation = open();
    let binding = AccountWorkflowContext::new(operation.driver.account.clone())
        .unwrap()
        .binding();
    let journal = checkpoint_with_binding(&phases.request, &phases.certificates, &binding);
    operation
        .storage
        .compare_and_store(&journal.id(), None, &journal.encode_record().unwrap())
        .unwrap();
    // Admission's continuation reservation for this sponsor's Register over the barrier.
    let barrier = phases.request.barrier(&journal).unwrap();
    let client = operation.driver.account.client().clone();
    drop(operation);
    let unbounded = client
        .build_private_settlement_prepare_registration_request_v1(
            &barrier,
            PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1 as u64,
        )
        .unwrap();
    let reserved = iroha_data_model::nexus::private_settlement_required_continuation_bytes_v1(
        &unbounded.transaction,
        &iroha_data_model::isi::private_settlement::RegisterAtomicPrivateSettlementPrepareV1::new(
            barrier.clone(),
        ),
    )
    .unwrap();
    // One byte below the reservation admission refuses Register, so nothing is signed.
    phases.carrier_cap.store(reserved - 1, Ordering::SeqCst);
    assert!(open().run(&interrupted_options()).await.is_err());
    let register = open().load().unwrap().unwrap().steps[REGISTER]
        .transaction
        .clone()
        .unwrap();
    assert!(register.current_identity().is_none());
    assert!(register.signed_transaction.is_none());
    assert_eq!(transport.0.lock().unwrap().submissions, 0);
    // At the exact reservation the same checkpoint signs and submits Register. The journal
    // keeps the signed bytes only while the outcome is unknown, so read them then.
    phases.carrier_cap.store(reserved, Ordering::SeqCst);
    transport.0.lock().unwrap().defer_registration_observation = true;
    assert!(open().run(&interrupted_options()).await.is_err());
    assert_eq!(transport.0.lock().unwrap().submissions, 1);
    let signed = open().load().unwrap().unwrap().steps[REGISTER]
        .transaction
        .clone()
        .unwrap()
        .signed_transaction
        .unwrap();
    let signed = crate::client::workflow_ledger::decode_signed(&signed).unwrap();
    assert_eq!(
        iroha_data_model::nexus::private_settlement_required_continuation_bytes_v1(
            &signed,
            &iroha_data_model::isi::private_settlement::RegisterAtomicPrivateSettlementPrepareV1::new(barrier.clone()),
        )
        .unwrap(),
        reserved
    );
    transport.0.lock().unwrap().defer_registration_observation = false;
    let settled = open()
        .run(&PrivateSettlementRunOptions::default())
        .await
        .unwrap();
    assert!(settled.outcome.settled_receipt().is_some());
    assert_eq!(transport.0.lock().unwrap().submissions, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_journaled_register_payload_rechecks_the_window_before_signing() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let expiry = 4;
    let expired = PrivateSettlementAbortReasonV1::Expired;
    let options = interrupted_options();
    let (open, transport, phases) = restart_fixture(expiry, false, false);
    transport.0.lock().unwrap().refuse_late_register = true;
    // Crash after the durable Prepare transcript.
    let operation = open();
    let binding = AccountWorkflowContext::new(operation.driver.account.clone())
        .unwrap()
        .binding();
    let journal = checkpoint_with_binding(&phases.request, &phases.certificates, &binding);
    operation
        .storage
        .compare_and_store(&journal.id(), None, &journal.encode_record().unwrap())
        .unwrap();
    let barrier = phases.request.barrier(&journal).unwrap();
    let client = operation.driver.account.client().clone();
    drop(operation);
    let unbounded = client
        .build_private_settlement_prepare_registration_request_v1(
            &barrier,
            PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1 as u64,
        )
        .unwrap();
    let reserved = iroha_data_model::nexus::private_settlement_required_continuation_bytes_v1(
        &unbounded.transaction,
        &iroha_data_model::isi::private_settlement::RegisterAtomicPrivateSettlementPrepareV1::new(
            barrier.clone(),
        ),
    )
    .unwrap();
    // While the window is open, Register is built and journaled; one byte below the
    // reservation its signed bytes are refused, so the step stays ReadyToSign.
    phases.carrier_cap.store(reserved - 1, Ordering::SeqCst);
    assert!(open().run(&options).await.is_err());
    let ready = || {
        open().load().unwrap().unwrap().steps[REGISTER]
            .transaction
            .clone()
            .unwrap()
    };
    let register = ready();
    assert!(register.unsigned_payload.is_some());
    assert!(register.current_identity().is_none());
    assert!(register.signed_transaction.is_none());
    let payload = register.unsigned_payload;
    // The wallet then authenticates height `expiry - 1`, and the size no longer refuses.
    phases.carrier_cap.store(reserved, Ordering::SeqCst);
    advance_tip(&transport, expiry - 1);
    assert!(open().abort(expired, &options).await.is_err());
    assert!(open().active_abort().unwrap().is_none());
    // Resuming the journaled payload signs nothing: no identity, no signed bytes, no carrier.
    assert!(open().run(&options).await.is_err());
    let register = ready();
    assert_eq!(register.unsigned_payload, payload);
    assert!(register.current_identity().is_none());
    assert!(register.signed_transaction.is_none());
    assert_eq!(transport.0.lock().unwrap().submissions, 0);
    assert!(transport.0.lock().unwrap().carriers.is_empty());
    // Strictly past expiry the Expired close-out is signed, submitted and verified.
    advance_tip(&transport, expiry + 1);
    let result = open().abort(expired, &options).await.unwrap();
    let receipt = result.outcome.abort_receipt().unwrap();
    assert_eq!(receipt.receipt().reason, expired);
    assert_eq!(receipt.receipt().finalized_height, expiry + 2);
    assert_eq!(
        open()
            .recover(&options)
            .await
            .unwrap()
            .outcome
            .unwrap()
            .abort_receipt()
            .unwrap()
            .transaction_hash(),
        receipt.transaction_hash()
    );
    assert_eq!(transport.0.lock().unwrap().submissions, 1);
    assert_eq!(transport.0.lock().unwrap().carriers.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_expired_close_out_is_bounded_by_cleanup_not_the_register_limit() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let expiry = 4;
    let expired = PrivateSettlementAbortReasonV1::Expired;
    let options = interrupted_options();
    let (open, transport, phases) = restart_fixture(expiry, false, false);
    // Availability and Prepare are complete; Register was never signed.
    let operation = open();
    let context = AccountWorkflowContext::new(operation.driver.account.clone()).unwrap();
    let journal =
        checkpoint_with_binding(&phases.request, &phases.certificates, &context.binding());
    operation
        .storage
        .compare_and_store(&journal.id(), None, &journal.encode_record().unwrap())
        .unwrap();
    // The Expired Abort exactly as the workflow builds and signs it.
    let manifest = phases.request.manifest_with(&phases.certificates).unwrap();
    let abort = operation
        .driver
        .account
        .prepare_transaction(AccountTransactionDraft::new(
            [InstructionBox::from(AbortAtomicPrivateSettlementV1::new(
                manifest.clone(),
                expired,
            ))],
            manifest.public_fee_intent.clone(),
            Metadata::default(),
        ))
        .unwrap();
    let wire = context
        .sign(&norito::encode_canonical(&abort).unwrap())
        .await
        .unwrap()
        .signed_transaction
        .len();
    let frame =
        iroha_data_model::transaction::SignedTransaction::canonical_frame_len_from_wire_len_v1(
            wire,
        )
        .unwrap();
    drop(operation);
    // The caller allows the full cleanup envelope; governance limits Register to the
    // Abort's wire length, which its canonical frame exceeds.
    let register_limit = wire as u64;
    assert!(frame as u64 > register_limit);
    phases.carrier_cap.store(register_limit, Ordering::SeqCst);
    // No Register fits that limit: nothing is signed or submitted.
    assert!(open().run(&options).await.is_err());
    let register = open().load().unwrap().unwrap().steps[REGISTER]
        .transaction
        .clone()
        .unwrap();
    assert!(register.current_identity().is_none());
    assert!(register.signed_transaction.is_none());
    assert_eq!(transport.0.lock().unwrap().submissions, 0);
    // Strictly past expiry, admission takes the Abort under the fixed cleanup envelope,
    // and so does the workflow: it is signed, submitted once and verified.
    advance_tip(&transport, expiry + 1);
    let result = open().abort(expired, &options).await.unwrap();
    let receipt = result.outcome.abort_receipt().unwrap();
    assert_eq!(receipt.receipt().reason, expired);
    assert_eq!(receipt.receipt().finalized_height, expiry + 2);
    assert_eq!(
        open()
            .recover(&options)
            .await
            .unwrap()
            .outcome
            .unwrap()
            .abort_receipt()
            .unwrap()
            .transaction_hash(),
        receipt.transaction_hash()
    );
    assert_eq!(transport.0.lock().unwrap().submissions, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_ambiguous_register_cannot_authorize_expired_abort() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, transport, _) = restart_fixture(3, true, false);
    let options = interrupted_options();
    assert!(open().run(&options).await.is_err());
    advance_tip(&transport, 4);
    assert!(
        open()
            .abort(PrivateSettlementAbortReasonV1::Expired, &options)
            .await
            .is_err()
    );
    assert!(open().active_abort().unwrap().is_none());
    assert_eq!(transport.0.lock().unwrap().submissions, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_ordinary_abort_after_verified_finalize_rejection_checks_known_boundary()
{
    let _files = FILE_TESTS.acquire().await.unwrap();
    let expiry = 5;
    let reason = PrivateSettlementAbortReasonV1::ParticipantRejected;
    let options = interrupted_options();
    for at_boundary in [false, true] {
        let (open, transport, _) = restart_fixture(expiry, false, false);
        transport.0.lock().unwrap().reject_finalize = true;
        assert!(open().run(&options).await.is_err());
        assert!(open().recover(&options).await.unwrap().outcome.is_none());
        if at_boundary {
            advance_tip(&transport, expiry);
            let prior = open();
            prior.load().unwrap();
            prior.ledger.begin_call(8).unwrap();
            assert!(prior.ledger.expiry_reached(Some(expiry)).await.unwrap());
            drop(prior);
            assert!(matches!(
                open().abort(reason, &options).await,
                Err(PrivateSettlementError::CarrierConflict)
            ));
            assert!(open().active_abort().unwrap().is_none());
            assert_eq!(transport.0.lock().unwrap().submissions, 2);
        } else {
            let result = open().abort(reason, &options).await.unwrap();
            assert_eq!(
                result.outcome.abort_receipt().unwrap().receipt().reason,
                reason
            );
            assert_eq!(transport.0.lock().unwrap().submissions, 3);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_rejected_ordinary_abort_recovers_only_the_lost_expired_child() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let expiry = 3;
    let (open, transport, _) = restart_fixture(expiry, true, false);
    let options = interrupted_options();
    let ordinary = PrivateSettlementAbortReasonV1::ParticipantRejected;
    let expired = PrivateSettlementAbortReasonV1::Expired;
    assert!(open().run(&options).await.is_err());
    transport.0.lock().unwrap().defer_registration_observation = false;
    advance_tip(&transport, expiry); // The SDK has only authenticated Register at height two.
    assert!(open().abort(ordinary, &options).await.is_err());
    let rejected = open().recover(&options).await.unwrap();
    assert!(rejected.outcome.is_none());
    let original = rejected.progress.unwrap().workflow_id;
    assert!(transport.0.lock().unwrap().receipt.is_none());

    transport.0.lock().unwrap().defer_terminal_observation = true;
    assert!(open().abort(expired, &options).await.is_err());
    let operation = open();
    let expected = operation
        .aborts
        .iter()
        .find(|child| child.reason == expired)
        .unwrap()
        .handle
        .id();
    assert_ne!(expected, original);
    {
        let mut world = transport.0.lock().unwrap();
        world.defer_terminal_observation = false;
        world.receipt = None; // Only the selected child's signed identity can locate execution.
    }
    let recovered = open().recover(&options).await.unwrap();
    assert_eq!(recovered.progress.unwrap().workflow_id, expected);
    assert_eq!(
        recovered
            .outcome
            .unwrap()
            .abort_receipt()
            .unwrap()
            .receipt()
            .reason,
        expired
    );
    assert_eq!(transport.0.lock().unwrap().submissions, 3);
}

#[tokio::test]
async fn private_settlement_prepared_admission_is_typed_and_bounds_freshly_signed_retries() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    use crate::client::evidence_http_tests::{
        SnapshotStore, mark_data_model_compatible, respond_with, with_mock_http,
    };
    use PrivateSettlementAdmissionError as E;
    let delay = Some(Duration::from_secs(1));
    for (status, refusal, attempts) in [
        (
            StatusCode::SERVICE_UNAVAILABLE,
            E::Overloaded { retry_after: delay },
            3,
        ),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            E::AdmissionPending { retry_after: delay },
            3,
        ),
        (
            StatusCode::TOO_MANY_REQUESTS,
            E::AccountBusy { retry_after: delay },
            3,
        ),
        (StatusCode::TOO_MANY_REQUESTS, E::SponsorQuotaExceeded, 1),
        (StatusCode::FORBIDDEN, E::UploadNotAdmissible, 1),
    ] {
        let native = NativeFinalityFixture::start("private-settlement-admission");
        let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        // Even a Retry-After on the 429 quota refusal must not trigger another send.
        let response = Response::builder()
            .status(status)
            .header("content-type", "application/json")
            .header("retry-after", "1")
            .body(
                norito::json::to_vec(&iroha_torii_shared::ErrorEnvelope::new(
                    refusal.to_string(),
                    "discarded",
                ))
                .unwrap(),
            )
            .unwrap();
        let mut client = with_mock_http(respond_with(&snapshots, response), |transport| {
            client_with_base_url(base_url()).with_test_http_transport(transport)
        });
        client.network_id = native.network_id();
        client.chain = native.chain_id().parse().unwrap();
        client.torii_request_timeout = Duration::from_secs(60);
        mark_data_model_compatible(&client);
        let (request, _) = prepared(&client);
        let legs = request.0.materials.len();
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(
            FileWorkflowStorage::open_or_create(directory.path().join("journal")).unwrap(),
        );
        let finality = Arc::new(
            FilePrivateSettlementFinality::open(
                directory.path().join("finality"),
                &[53; 32],
                2 * 1024 * 1024,
            )
            .unwrap(),
        );
        let operation = client
            .account_client()
            .unwrap()
            .private_settlement(request, storage, finality, native.verifier())
            .unwrap();
        let start = std::time::Instant::now();
        let error = operation
            .run(&PrivateSettlementRunOptions::default())
            .await
            .unwrap_err();
        assert!(
            matches!(error, PrivateSettlementError::Admission(actual) if actual == refusal),
            "{error:?}"
        );
        assert!(start.elapsed() >= Duration::from_secs(attempts as u64 - 1));
        let snapshots = snapshots.lock().unwrap();
        assert_eq!(snapshots.len(), attempts * legs * 4);
        let mut nonces = BTreeSet::new();
        let mut by_request = BTreeMap::new();
        for snapshot in snapshots.iter() {
            assert!(snapshot.url.path().ends_with("/availability-shares"));
            let nonce = snapshot
                .headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("x-iroha-nonce"))
                .unwrap();
            assert!(nonces.insert(&nonce.1));
            *by_request
                .entry((&snapshot.url, &snapshot.body))
                .or_insert(0) += 1;
        }
        assert!(by_request.values().all(|count| *count == attempts));
    }
}

#[tokio::test]
async fn private_settlement_ingress_refusal_cannot_replay_or_disown_a_forwarded_register() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, transport, _) = restart_fixture(100, true, false);
    transport.0.lock().unwrap().shed_forwarded_register = true;
    let operation = open();
    let mut options = PrivateSettlementRunOptions::default();
    options.workflow.observation_timeout = Duration::from_millis(100);
    options.workflow.poll_interval = Duration::from_millis(10);
    assert!(operation.run(&options).await.is_err());
    let journal = operation.load().unwrap().unwrap();
    let tx = journal.steps[REGISTER].transaction.as_ref().unwrap();
    assert_eq!(tx.attempts.last().unwrap().possible_admissions, 1);
    let identity = tx.current_identity().unwrap();
    assert_eq!(transport.0.lock().unwrap().submissions, 1);
    drop(operation);
    let reopened = open();
    transport.0.lock().unwrap().defer_registration_observation = false;
    let recovery = reopened.recover(&options).await.unwrap();
    assert!(recovery.outcome.is_none());
    let journal = reopened.load().unwrap().unwrap();
    let recovered = journal.steps[REGISTER].transaction.as_ref().unwrap();
    assert_eq!(recovered.current_identity().unwrap(), identity);
    assert_eq!(transport.0.lock().unwrap().submissions, 1);
}
