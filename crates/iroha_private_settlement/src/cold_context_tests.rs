//! Real filesystem/journal reopen over genuine native QCs and synthetic public World values.
//! Deliberate wallet refusal stops before any plaintext witness or proof exists.
use super::*;
use crate::test_support::{client_with_base_url, compatible_capabilities_response};
use iroha::{
    client::Client,
    http::{HttpTransport, TransportFuture, TransportRequest},
    workflow::FileWorkflowStorage,
};
use iroha_data_model::{
    sumeragi_finality::{
        SumeragiFinalityProof, WorldStateElementKindV1, WorldStateSnapshotEntryV1,
        test_fixtures::NativeFinalityFixture, world_state_value_hash_v1,
    },
    sumeragi_lanes::{
        SumeragiLaneFrontier, SumeragiLaneMember, SumeragiLaneRecord, SumeragiLaneState,
    },
};
use iroha_test_samples::private_settlement::{availability_material_fixture_v1, context_fixture};
use std::sync::atomic::{AtomicUsize, Ordering};
#[derive(Debug)]
pub struct FinalityTransport(pub SumeragiFinalityProof);
impl HttpTransport for FinalityTransport {
    fn send_blocking(&self, _: TransportRequest) -> eyre::Result<http::Response<Vec<u8>>> {
        panic!("async original finality required")
    }
    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            if request.url.path() == "/v1/node/capabilities" {
                assert_eq!(request.method, http::Method::GET);
                return compatible_capabilities_response();
            }
            assert_eq!(request.method, http::Method::GET);
            assert_eq!(request.url.path(), "/v1/bridge/finality/2");
            Ok(http::Response::builder()
                .status(200)
                .header("content-type", "application/x-norito")
                .body(norito::encode_canonical(&self.0)?)
                .unwrap())
        })
    }
}
struct Source {
    proof: Option<PrivateSettlementContextsProofV1>,
    reads: AtomicUsize,
}
pub(crate) fn fixed_source(
    proof: PrivateSettlementContextsProofV1,
) -> Arc<dyn PrivateSettlementContextSource> {
    Arc::new(Source {
        proof: Some(proof),
        reads: AtomicUsize::new(0),
    })
}

impl PrivateSettlementContextSource for Source {
    fn fetch(
        &self,
        height: u64,
        selectors: PrivateSettlementContextRequestV1,
    ) -> WorkflowFuture<
        '_,
        std::result::Result<PrivateSettlementContextsProofV1, OneCallPrivateSettlementError>,
    > {
        Box::pin(async move {
            self.reads.fetch_add(1, Ordering::SeqCst);
            assert_eq!(height, 2);
            let proof = self.proof.as_ref().ok_or_else(|| {
                OneCallPrivateSettlementError::Provider(eyre::eyre!("old cut no longer served"))
            })?;
            assert_eq!(
                selectors.pools,
                proof
                    .contexts
                    .iter()
                    .map(|p| PrivateSettlementPoolKeyV1 {
                        route: p.pool.pool.route,
                        pool_id: p.pool.pool.pool_id
                    })
                    .collect::<Vec<_>>()
            );
            Ok(proof.clone())
        })
    }
}
/// A wallet that serves only the governed openings it holds, by leg, and refuses every other
/// call; it counts every call. A leg without a held opening is refused as unavailable.
#[derive(Default)]
struct RefusingWallet {
    openings: Vec<(
        PrivateSettlementPoolGovernanceV1,
        PrivateSettlementAuditPolicyV1,
    )>,
    open: AtomicUsize,
    preflight: AtomicUsize,
    reserve: AtomicUsize,
    reconcile: AtomicUsize,
}
impl PrivateSettlementWallet for RefusingWallet {
    fn open_policy(
        &self,
        _: &PrivateSettlementProofIntentV1,
        leg: u8,
        _: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<PrivateSettlementRestrictedOpening, OneCallPrivateSettlementError>
    {
        self.open.fetch_add(1, Ordering::SeqCst);
        let (governance, policy) = self.openings.get(usize::from(leg)).ok_or_else(|| {
            OneCallPrivateSettlementError::Provider(eyre::eyre!(
                "caller opening temporarily unavailable"
            ))
        })?;
        Ok(PrivateSettlementRestrictedOpening {
            governance: governance.clone(),
            policy: policy.clone(),
        })
    }
    fn preflight_authorized(
        &self,
        _: Digest32,
        _: &PrivateSettlementProofIntentV1,
        _: u8,
        _: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<
        AtomicPrivateSettlementReservationInspectionV1,
        OneCallPrivateSettlementError,
    > {
        self.preflight.fetch_add(1, Ordering::SeqCst);
        Err(OneCallPrivateSettlementError::Provider(eyre::eyre!(
            "caller authorization sizing temporarily unavailable"
        )))
    }
    fn reserve_or_reopen(
        &self,
        _: Digest32,
        _: &PrivateSettlementProofIntentV1,
        _: u8,
        _: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<
        AtomicPrivateSettlementAuthorizedWalletLegV1,
        OneCallPrivateSettlementError,
    > {
        self.reserve.fetch_add(1, Ordering::SeqCst);
        panic!("no wallet opening means no witness reservation")
    }
    fn reconcile_verified(
        &self,
        _: Digest32,
        _: &PrivateSettlementRequest,
        _: &VerifiedPrivateSettlementOutcome,
    ) -> Result<(), OneCallPrivateSettlementError> {
        self.reconcile.fetch_add(1, Ordering::SeqCst);
        panic!("a refused wallet opening cannot yield verified settlement")
    }
    fn withdraw_refused(
        &self,
        _: &PrivateSettlementWithdrawal<'_>,
    ) -> Result<PrivateSettlementWithdrawalReceipt, OneCallPrivateSettlementError> {
        panic!("a refused wallet opening re-establishes no preflight refusal")
    }
}
fn row<K: norito::codec::Encode, V: norito::codec::Encode>(
    field: &str,
    key: &K,
    value: &V,
) -> WorldStateSnapshotEntryV1 {
    WorldStateSnapshotEntryV1 {
        field_id: field.into(),
        kind: WorldStateElementKindV1::Table,
        key_hash: Some(world_state_value_hash_v1(key).unwrap()),
        value_hash: world_state_value_hash_v1(value).unwrap(),
    }
}
pub fn context(
    client: &Client,
) -> (
    PrivateSettlementContextsProofV1,
    PrivateSettlementProofIntentV1,
) {
    let template = context_fixture(client.network_id(), client.account());
    let (material, _) = availability_material_fixture_v1(client.network_id(), client.account());
    let mut contexts = Vec::new();
    for leg in &material.manifest.legs {
        let mut proof = template.clone();
        let route = leg.route;
        proof.pool.pool.route = route;
        proof.pool.pool.pool_id = leg.pool_id;
        proof.pool.governance.route = route;
        proof.pool.governance.pool_id = leg.pool_id;
        proof.pool.governance.asset_binding_commitment = leg.asset_binding_commitment;
        proof.pool.governance.audit_policy_digest = leg.audit_policy_digest;
        contexts.push(proof);
    }
    bind_world_rows(&mut contexts);
    (
        PrivateSettlementContextsProofV1 { contexts },
        material.manifest.proof_intent(),
    )
}

pub(crate) fn bind_world_rows(
    contexts: &mut [iroha_data_model::nexus::PrivateSettlementContextProofV1],
) {
    let mut lanes = SumeragiLaneState::default();
    let mut entries = std::collections::BTreeMap::new();
    let mut add = |row: WorldStateSnapshotEntryV1| {
        entries.insert((row.field_id.clone(), row.kind, row.key_hash), row);
    };
    for proof in contexts.iter() {
        let route = proof.pool.pool.route;
        let members = proof
            .committee_keys
            .iter()
            .map(|key| SumeragiLaneMember {
                peer: key.record.public_key.clone().into(),
                pop: key.record.pop.clone().unwrap(),
            })
            .collect();
        lanes.upsert(SumeragiLaneRecord {
            da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
            lane: route.lane_id,
            dataspace: route.dataspace_id,
            incarnation: *route.lane_incarnation.as_ref(),
            params: iroha_data_model::parameter::system::SumeragiParameters::default(),
            committee: members,
            created_at: 0,
            active_from: 2,
            closing: None,
            anchor_freshness: 16,
            merged: SumeragiLaneFrontier::default(),
            merged_at: 2,
            rescued: 0,
        });
        let key = PrivateSettlementPoolKeyV1 {
            route,
            pool_id: proof.pool.pool.pool_id,
        };
        add(row(
            "world.private_settlement_governance",
            &key,
            &proof.pool.governance,
        ));
        add(row(
            "world.private_settlement_pools",
            &key,
            &proof.pool.pool,
        ));
        for original in &proof.committee_keys {
            add(row(
                "world.consensus_keys_by_pk",
                &original.record.public_key.to_string(),
                &original.index,
            ));
            add(row(
                "world.consensus_keys",
                &original.record.id,
                &original.record,
            ));
        }
    }
    add(WorldStateSnapshotEntryV1 {
        field_id: "world.parameters".into(),
        kind: WorldStateElementKindV1::Cell,
        key_hash: None,
        value_hash: world_state_value_hash_v1(&contexts[0].parameters).unwrap(),
    });
    add(WorldStateSnapshotEntryV1 {
        field_id: "world.sumeragi_lanes".into(),
        kind: WorldStateElementKindV1::Cell,
        key_hash: None,
        value_hash: world_state_value_hash_v1(&lanes).unwrap(),
    });
    let entries = entries.into_values().collect::<Vec<_>>();
    for proof in contexts {
        proof.lanes = lanes.clone();
        proof.pool.world.entries = entries.clone();
    }
}
/// The asset every cold fixture request names in each leg's business terms.
const COLD_ASSET: &str = "6TEAJqbb8oEPmLncoNiMRbLEK6tw";
pub fn request(
    client: &Client,
    proof: &PrivateSettlementContextsProofV1,
    original: &PrivateSettlementProofIntentV1,
) -> OneCallPrivateSettlementRequest {
    request_at_height(client, proof, original, 2)
}
fn request_at_height(
    client: &Client,
    proof: &PrivateSettlementContextsProofV1,
    original: &PrivateSettlementProofIntentV1,
    height: u64,
) -> OneCallPrivateSettlementRequest {
    let intent = PrivateSettlementProofIntentV1::new(
        original.network_id,
        height,
        original.expiry_height,
        original.sponsor().clone(),
        original
            .sponsor_policy()
            .expect("intent sponsor policy binds")
            .cloned(),
        original.public_fee_intent.clone(),
        original.reimbursement_terms_commitment,
        original.reimbursement_leg_ordinal,
        original.legs.clone(),
    )
    .unwrap();
    let terms = (0..2)
        .map(|index| PrivateSettlementBusinessTerms {
            asset: COLD_ASSET.parse().unwrap(),
            payer: client.account().clone(),
            recipient: client.account().clone(),
            amount: 1,
            reimbursement: u128::from(index == usize::from(intent.reimbursement_leg_ordinal)),
            memo: b"cold context fixture".to_vec(),
        })
        .collect();
    OneCallPrivateSettlementRequest::new(
        intent,
        terms,
        proof.contexts[0].pool.world.schema_hash,
        0,
        vec![
            (0..4)
                .map(|index| format!("http://availability-{index}.mock/")
                    .parse()
                    .unwrap())
                .collect();
            2
        ],
        original
            .expiry_height
            .checked_add(
                iroha_data_model::privacy::PrivateSettlementPolicyV1::from_parameters(
                    &proof.contexts[0].parameters,
                )
                .unwrap()
                .current_limits
                .sidecar_retention_blocks,
            )
            .unwrap(),
        PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1 as u64,
        32 * 1024 * 1024,
        64 * 1024 * 1024,
    )
    .unwrap()
}
#[tokio::test(flavor = "current_thread")]
async fn private_onecall_cold_reopen_preserves_context_before_wallet_and_never_fetches_replacement()
{
    cold_reopen_preparation(false).await;
}

#[tokio::test(flavor = "current_thread")]
async fn private_prepare_cold_reopen_preserves_original_round_without_monetary_effects() {
    cold_reopen_preparation(true).await;
}

async fn prepare_action(
    operation: &OneCallPrivateSettlementOperation,
    options: &PrivateSettlementRunOptions,
    prepare_only: bool,
) -> Result<(), OneCallPrivateSettlementError> {
    if prepare_only {
        operation.prepare(options).await.map(|_| ())
    } else {
        operation.run(options).await.map(|_| ())
    }
}

async fn cold_reopen_preparation(prepare_only: bool) {
    // The native fixture only builds the finality transport; scoping it here keeps it out of
    // the state this scenario holds across its awaits.
    let (client, proof, original_intent, genesis_verifier) = {
        let mut native = NativeFinalityFixture::start("private-onecall-cold-context");
        let mut builder =
            client_with_base_url(&"http://context.invalid/".parse().unwrap()).to_builder();
        builder.network_id = native.network_id();
        builder.chain = native.chain_id().parse().unwrap();
        let client = builder.build().unwrap();
        let (proof, original_intent) = context(&client);
        let genesis_verifier = native.verifier();
        let block = native.block_with_submitted_work(native.next_header());
        let finality =
            native.certify_with_world_root(block, proof.contexts[0].pool.world.root().unwrap());
        let client = client
            .to_builder()
            .http_transport(Arc::new(FinalityTransport(finality)))
            .build()
            .unwrap();
        (client, proof, original_intent, genesis_verifier)
    };
    let root = tempfile::tempdir().unwrap();
    let journals = root.path().join("journals");
    let artifacts = root.path().join("artifacts");
    let source = Arc::new(Source {
        proof: Some(proof.clone()),
        reads: AtomicUsize::new(0),
    });
    let wallet = Arc::new(RefusingWallet::default());
    let operation = OneCallPrivateSettlementOperation::with_source(
        client.account_client().unwrap(),
        request(&client, &proof, &original_intent),
        Arc::new(FileWorkflowStorage::open_or_create(&journals).unwrap()),
        Arc::new(FilePrivateSettlementArtifacts::open(&artifacts, &[29; 32]).unwrap()),
        source.clone(),
        wallet.clone(),
        genesis_verifier,
    )
    .unwrap();
    let id = operation.id();
    let error = prepare_action(
        &operation,
        &PrivateSettlementRunOptions::default(),
        prepare_only,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(error, OneCallPrivateSettlementError::Provider(_)),
        "original context must be durable before the deliberate wallet refusal: {error:?}"
    );
    assert_eq!(source.reads.load(Ordering::SeqCst), 1);
    assert_eq!(wallet.open.load(Ordering::SeqCst), 1);
    let journal = operation.handle.journal_snapshot().unwrap().unwrap();
    assert_eq!(journal.steps.len(), 1);
    assert!(journal.steps[0].transaction.is_none());
    let round = journal.steps[0].round.as_ref().unwrap().round_id.unwrap();
    let original_path = artifacts.join(format!("{}.contexts", hex::encode(round)));
    let original_bytes = std::fs::read(&original_path).unwrap();
    let reopened = FilePrivateSettlementArtifacts::open(&artifacts, &[29; 32]).unwrap();
    let saved = reopened
        .read_context(
            ArtifactKey {
                request: request(&client, &proof, &original_intent).0.digest,
                round,
                ordinal: 0,
            },
            32 * 1024 * 1024,
        )
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(
        saved.contexts.len(),
        2,
        "every selected original must precede the first wallet call"
    );
    assert_eq!(saved, proof);
    drop(reopened);
    drop(operation);
    drop(journal);
    drop(source);
    let absent = Arc::new(Source {
        proof: None,
        reads: AtomicUsize::new(0),
    });
    let rebuilt = OneCallPrivateSettlementOperation::with_source(
        client.account_client().unwrap(),
        request(&client, &proof, &original_intent),
        Arc::new(FileWorkflowStorage::open_or_create(&journals).unwrap()),
        Arc::new(FilePrivateSettlementArtifacts::open(&artifacts, &[29; 32]).unwrap()),
        absent.clone(),
        wallet.clone(),
        NativeFinalityFixture::start("private-onecall-cold-context").verifier(),
    )
    .unwrap();
    assert_eq!(rebuilt.id(), id);
    assert!(
        rebuilt
            .prepared_request(&PrivateSettlementRunOptions::default())
            .await
            .unwrap()
            .is_none(),
        "advanced read-only promotion cannot create missing artifacts"
    );
    assert_eq!(wallet.open.load(Ordering::SeqCst), 1);
    assert_eq!(wallet.reserve.load(Ordering::SeqCst), 0);
    assert_eq!(
        absent.reads.load(Ordering::SeqCst),
        0,
        "advanced promotion cannot replace the persisted original context"
    );
    let recovered = rebuilt
        .recover(&PrivateSettlementRunOptions::default())
        .await
        .unwrap();
    assert!(recovered.outcome.is_none());
    assert!(recovered.progress.is_some());
    assert_eq!(
        wallet.open.load(Ordering::SeqCst),
        1,
        "read-only recovery cannot invoke wallet"
    );
    assert_eq!(
        absent.reads.load(Ordering::SeqCst),
        0,
        "retained exact cut replaces no online source"
    );
    assert!(matches!(
        prepare_action(
            &rebuilt,
            &PrivateSettlementRunOptions::default(),
            prepare_only
        )
        .await,
        Err(OneCallPrivateSettlementError::Provider(_))
    ));
    assert_eq!(wallet.open.load(Ordering::SeqCst), 2);
    assert_eq!(wallet.reserve.load(Ordering::SeqCst), 0);
    assert_eq!(absent.reads.load(Ordering::SeqCst), 0);
    assert_eq!(std::fs::read(original_path).unwrap(), original_bytes);
    assert!(
        rebuilt.handle.journal_snapshot().unwrap().unwrap().steps[0]
            .transaction
            .is_none()
    );
    assert_eq!(
        rebuilt.handle.journal_snapshot().unwrap().unwrap().steps[0]
            .round
            .as_ref()
            .unwrap()
            .round_id,
        Some(round)
    );
}

struct HeldWallet {
    started: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    released: Mutex<std::sync::mpsc::Receiver<()>>,
    finished: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}
impl PrivateSettlementWallet for HeldWallet {
    fn open_policy(
        &self,
        _: &PrivateSettlementProofIntentV1,
        _: u8,
        _: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<PrivateSettlementRestrictedOpening, OneCallPrivateSettlementError>
    {
        self.started
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(())
            .unwrap();
        self.released.lock().unwrap().recv().unwrap();
        let _ = self.finished.lock().unwrap().take().unwrap().send(());
        Err(OneCallPrivateSettlementError::Provider(eyre::eyre!(
            "deliberately held wallet opening"
        )))
    }
    fn preflight_authorized(
        &self,
        _: Digest32,
        _: &PrivateSettlementProofIntentV1,
        _: u8,
        _: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<
        AtomicPrivateSettlementReservationInspectionV1,
        OneCallPrivateSettlementError,
    > {
        panic!("held opening never sizes an authorization")
    }
    fn reserve_or_reopen(
        &self,
        _: Digest32,
        _: &PrivateSettlementProofIntentV1,
        _: u8,
        _: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<
        AtomicPrivateSettlementAuthorizedWalletLegV1,
        OneCallPrivateSettlementError,
    > {
        panic!("held opening never grants witness reservation")
    }
    fn reconcile_verified(
        &self,
        _: Digest32,
        _: &PrivateSettlementRequest,
        _: &VerifiedPrivateSettlementOutcome,
    ) -> Result<(), OneCallPrivateSettlementError> {
        panic!("a held wallet opening cannot yield verified settlement")
    }
    fn withdraw_refused(
        &self,
        _: &PrivateSettlementWithdrawal<'_>,
    ) -> Result<PrivateSettlementWithdrawalReceipt, OneCallPrivateSettlementError> {
        panic!("a held wallet opening re-establishes no preflight refusal")
    }
}

#[tokio::test(flavor = "current_thread")]
async fn private_onecall_cancelled_wallet_worker_keeps_original_round_lease_until_exit() {
    let mut native = NativeFinalityFixture::start("private-onecall-cancel-custody");
    let mut builder =
        client_with_base_url(&"http://context.invalid/".parse().unwrap()).to_builder();
    builder.network_id = native.network_id();
    builder.chain = native.chain_id().parse().unwrap();
    let client = builder.build().unwrap();
    let (proof, original_intent) = context(&client);
    let verifier = native.verifier();
    let block = native.block_with_submitted_work(native.next_header());
    let finality =
        native.certify_with_world_root(block, proof.contexts[0].pool.world.root().unwrap());
    let client = client
        .to_builder()
        .http_transport(Arc::new(FinalityTransport(finality)))
        .build()
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let journals = root.path().join("journals");
    let artifacts = root.path().join("artifacts");
    let (started, started_rx) = tokio::sync::oneshot::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let (finished, finished_rx) = tokio::sync::oneshot::channel();
    let operation = Arc::new(
        OneCallPrivateSettlementOperation::with_source(
            client.account_client().unwrap(),
            request(&client, &proof, &original_intent),
            Arc::new(FileWorkflowStorage::open_or_create(&journals).unwrap()),
            Arc::new(FilePrivateSettlementArtifacts::open(&artifacts, &[31; 32]).unwrap()),
            Arc::new(Source {
                proof: Some(proof.clone()),
                reads: AtomicUsize::new(0),
            }),
            Arc::new(HeldWallet {
                started: Mutex::new(Some(started)),
                released: Mutex::new(release_rx),
                finished: Mutex::new(Some(finished)),
            }),
            verifier.clone(),
        )
        .unwrap(),
    );
    let running = operation.clone();
    let task =
        tokio::spawn(async move { running.run(&PrivateSettlementRunOptions::default()).await });
    tokio::time::timeout(std::time::Duration::from_secs(5), started_rx)
        .await
        .unwrap()
        .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let wallet = Arc::new(RefusingWallet::default());
    let source = Arc::new(Source {
        proof: None,
        reads: AtomicUsize::new(0),
    });
    let reopened = OneCallPrivateSettlementOperation::with_source(
        client.account_client().unwrap(),
        request(&client, &proof, &original_intent),
        Arc::new(FileWorkflowStorage::open_or_create(&journals).unwrap()),
        Arc::new(FilePrivateSettlementArtifacts::open(&artifacts, &[31; 32]).unwrap()),
        source.clone(),
        wallet.clone(),
        verifier,
    )
    .unwrap();
    let error = reopened
        .run(&PrivateSettlementRunOptions::default())
        .await
        .unwrap_err();
    match error {
        OneCallPrivateSettlementError::Provider(cause) => {
            let storage = cause
                .downcast_ref::<iroha::workflow::WorkflowStorageError>()
                .expect("original durable runner refusal");
            assert_eq!(
                storage.kind,
                iroha::workflow::WorkflowStorageErrorKind::Busy
            );
        }
        other => {
            panic!("cancelled awaiter must leave the exact original proof lease held: {other:?}")
        }
    }
    assert_eq!(wallet.open.load(Ordering::SeqCst), 0);
    assert_eq!(source.reads.load(Ordering::SeqCst), 0);
    release.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), finished_rx)
        .await
        .unwrap()
        .unwrap();
    // The admitted join owner drops the lease only after native thread exit and
    // disposal of the cancelled result; retry may observe Busy until that completes.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match reopened
            .recover(&PrivateSettlementRunOptions::default())
            .await
        {
            Ok(value) => {
                assert!(value.outcome.is_none());
                break;
            }
            Err(OneCallPrivateSettlementError::Provider(cause))
                if cause
                    .downcast_ref::<iroha::workflow::WorkflowStorageError>()
                    .is_some_and(|e| e.kind == iroha::workflow::WorkflowStorageErrorKind::Busy) =>
            {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "original proof lease never retired"
                );
                tokio::task::yield_now().await;
            }
            other => panic!("unexpected original lease recovery: {other:?}"),
        }
    }
    assert_eq!(wallet.open.load(Ordering::SeqCst), 0);
    assert_eq!(source.reads.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn private_onecall_all_public_intent_bindings_precede_every_wallet_effect() {
    // A mismatch on the second leg must not reserve the first leg. Both mutations remain
    // internally valid public intents, so this tests the authenticated context join.
    for changed_policy in [false, true] {
        let mut native = NativeFinalityFixture::start("private-onecall-public-binding");
        let mut builder =
            client_with_base_url(&"http://context.invalid/".parse().unwrap()).to_builder();
        builder.network_id = native.network_id();
        builder.chain = native.chain_id().parse().unwrap();
        let client = builder.build().unwrap();
        let (proof, original_intent) = context(&client);
        let verifier = native.verifier();
        let block = native.block_with_submitted_work(native.next_header());
        let finality =
            native.certify_with_world_root(block, proof.contexts[0].pool.world.root().unwrap());
        let verified_block = verifier.clone().verify(&finality).unwrap();
        let client = client
            .to_builder()
            .http_transport(Arc::new(FinalityTransport(finality)))
            .build()
            .unwrap();
        let original = request(&client, &proof, &original_intent);
        let mut legs = original.intent().legs.clone();
        if changed_policy {
            legs[1].audit_policy_digest = Hash::new(b"different independently selected policy");
        } else {
            legs[1].asset_binding_commitment = Hash::new(b"different independently selected asset");
        }
        let intent = PrivateSettlementProofIntentV1::new(
            original.intent().network_id,
            original.intent().authority_context_height,
            original.intent().expiry_height,
            original.intent().sponsor().clone(),
            original
                .intent()
                .sponsor_policy()
                .expect("intent sponsor policy binds")
                .cloned(),
            original.intent().public_fee_intent.clone(),
            original.intent().reimbursement_terms_commitment,
            original.intent().reimbursement_leg_ordinal,
            legs,
        )
        .unwrap();
        let changed = OneCallPrivateSettlementRequest::new(
            intent,
            original.0.terms.clone(),
            original.0.schema,
            original.0.minimum_context_time_ms,
            original.0.endpoints.clone(),
            original.0.retention_height,
            original.0.max_carrier_bytes,
            original.0.max_artifact_bytes,
            original.0.max_total_artifact_bytes,
        )
        .unwrap();
        // Prove that this exact authenticated original accepts both initial legs and that
        // only the independently mutated second-leg binding rejects the changed intent.
        for (index, member) in proof.contexts.iter().enumerate() {
            let leg = &original.intent().legs[index];
            let selected = member
                .verify(
                    original.intent().network_id,
                    original.0.schema,
                    PrivateSettlementPoolKeyV1 {
                        route: leg.route,
                        pool_id: leg.pool_id,
                    },
                    &verified_block,
                )
                .unwrap();
            selected
                .verify_intent(original.intent(), leg.ordinal)
                .unwrap();
            assert_eq!(
                selected
                    .verify_intent(changed.intent(), leg.ordinal)
                    .is_err(),
                index == 1,
                "only the selected second-leg binding may differ, changed_policy={changed_policy}"
            );
        }
        let root = tempfile::tempdir().unwrap();
        let source = Arc::new(Source {
            proof: Some(proof),
            reads: AtomicUsize::new(0),
        });
        let wallet = Arc::new(RefusingWallet::default());
        let artifact_path = root.path().join("artifacts");
        let operation = OneCallPrivateSettlementOperation::with_source(
            client.account_client().unwrap(),
            changed,
            Arc::new(FileWorkflowStorage::open_or_create(root.path().join("journals")).unwrap()),
            Arc::new(FilePrivateSettlementArtifacts::open(&artifact_path, &[29; 32]).unwrap()),
            source.clone(),
            wallet.clone(),
            verifier,
        )
        .unwrap();
        let error = operation
            .run(&PrivateSettlementRunOptions::default())
            .await
            .unwrap_err();
        assert!(
            matches!(error, OneCallPrivateSettlementError::Finality(_)),
            "valid public intent must fail at its exact authenticated context join: {error:?}"
        );
        assert_eq!(source.reads.load(Ordering::SeqCst), 1);
        assert_eq!(
            wallet.open.load(Ordering::SeqCst),
            0,
            "every public leg binding must precede the first wallet opening"
        );
        assert_eq!(
            wallet.reserve.load(Ordering::SeqCst),
            0,
            "a known public commitment mismatch must never reserve wallet notes"
        );
        assert!(
            !std::fs::read_dir(&artifact_path).unwrap().any(|entry| entry
                .unwrap()
                .path()
                .extension()
                .is_some_and(|extension| extension == "contexts")),
            "a foreign intent cannot persist a usable original context checkpoint"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn private_onecall_fresh_readonly_recovery_has_no_journal_or_wallet_effects() {
    let native = NativeFinalityFixture::start("private-onecall-cold-context");
    let mut builder =
        client_with_base_url(&"http://context.invalid/".parse().unwrap()).to_builder();
    builder.network_id = native.network_id();
    builder.chain = native.chain_id().parse().unwrap();
    let client = builder.build().unwrap();
    let (proof, original_intent) = context(&client);
    let root = tempfile::tempdir().unwrap();
    let journals = root.path().join("journals");
    let artifacts = root.path().join("artifacts");
    let source = Arc::new(Source {
        proof: None,
        reads: AtomicUsize::new(0),
    });
    let wallet = Arc::new(RefusingWallet::default());
    let operation = OneCallPrivateSettlementOperation::with_source(
        client.account_client().unwrap(),
        request(&client, &proof, &original_intent),
        Arc::new(FileWorkflowStorage::open_or_create(&journals).unwrap()),
        Arc::new(FilePrivateSettlementArtifacts::open(&artifacts, &[29; 32]).unwrap()),
        source.clone(),
        wallet.clone(),
        native.verifier(),
    )
    .unwrap();
    let options = PrivateSettlementRunOptions::default();
    assert!(
        operation
            .prepared_request(&options)
            .await
            .unwrap()
            .is_none()
    );
    let recovered = operation.recover(&options).await.unwrap();
    assert!(recovered.progress.is_none() && recovered.outcome.is_none());
    assert_eq!(wallet.open.load(Ordering::SeqCst), 0);
    assert_eq!(wallet.reserve.load(Ordering::SeqCst), 0);
    assert_eq!(source.reads.load(Ordering::SeqCst), 0);
    assert_eq!(std::fs::read_dir(journals).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(artifacts).unwrap().count(), 0);
}

#[derive(Debug, Default)]
struct ZeroReadTransport {
    requests: AtomicUsize,
}
impl HttpTransport for ZeroReadTransport {
    fn send_blocking(&self, _: TransportRequest) -> eyre::Result<http::Response<Vec<u8>>> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        Err(eyre::eyre!("zero-read fixture forbids HTTP"))
    }

    fn send(&self, _: TransportRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            self.requests.fetch_add(1, Ordering::SeqCst);
            Err(eyre::eyre!("zero-read fixture forbids HTTP"))
        })
    }
}

fn zero_read_operation() -> (
    tempfile::TempDir,
    OneCallPrivateSettlementOperation,
    Arc<ZeroReadTransport>,
    Arc<Source>,
    Arc<RefusingWallet>,
) {
    let native = NativeFinalityFixture::start("private-zero-finality-read-allowance");
    let transport = Arc::new(ZeroReadTransport::default());
    let mut builder =
        client_with_base_url(&"http://zero-read.invalid/".parse().unwrap()).to_builder();
    builder.network_id = native.network_id();
    builder.chain = native.chain_id().parse().unwrap();
    let client = builder.http_transport(transport.clone()).build().unwrap();
    let (proof, intent) = context(&client);
    let root = tempfile::tempdir().unwrap();
    let source = Arc::new(Source {
        proof: None,
        reads: AtomicUsize::new(0),
    });
    let wallet = Arc::new(RefusingWallet::default());
    let operation = OneCallPrivateSettlementOperation::with_source(
        client.account_client().unwrap(),
        request(&client, &proof, &intent),
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("journals")).unwrap()),
        Arc::new(
            FilePrivateSettlementArtifacts::open(root.path().join("artifacts"), &[63; 32]).unwrap(),
        ),
        source.clone(),
        wallet.clone(),
        native.verifier(),
    )
    .unwrap();
    (root, operation, transport, source, wallet)
}

#[test]
fn exhausted_finality_allowance_can_handoff_original_cached_settlement() {
    let (_root, operation, transport, source, wallet) = zero_read_operation();
    operation.driver.begin_call(0).unwrap();
    let (_, remaining) = operation
        .driver
        .settlement_handoff(&PrivateSettlementRunOptions::default())
        .expect("zero remaining HTTP reads must preserve the original cached settlement path");
    assert_eq!(remaining.max_finality_proof_reads, 0);
    assert_eq!(transport.requests.load(Ordering::SeqCst), 0);
    assert_eq!(source.reads.load(Ordering::SeqCst), 0);
    assert_eq!(wallet.open.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn zero_finality_allowance_refuses_new_proof_before_http_or_wallet_work() {
    let (_root, operation, transport, source, wallet) = zero_read_operation();
    for _ in 0..2 {
        operation.driver.begin_call(0).unwrap();
        let failure = operation
            .handle
            .run(
                operation.driver.as_ref(),
                &PrivateSettlementRunOptions::default().workflow,
            )
            .await
            .unwrap_err();
        assert_eq!(
            failure.code,
            iroha::workflow::WorkflowErrorCode::LocalResourceUnavailable
        );
        assert!(matches!(
            operation.driver.take_error().unwrap(),
            Some(OneCallPrivateSettlementError::Capacity)
        ));
    }
    assert_eq!(transport.requests.load(Ordering::SeqCst), 0);
    assert_eq!(source.reads.load(Ordering::SeqCst), 0);
    assert_eq!(wallet.open.load(Ordering::SeqCst), 0);
    assert_eq!(wallet.reserve.load(Ordering::SeqCst), 0);
    let journal = operation.handle.journal_snapshot().unwrap().unwrap();
    assert!(
        journal
            .steps
            .iter()
            .all(|step| step.transaction.is_none() && !step.is_done())
    );
}

#[derive(Clone, Copy, Debug)]
enum OperationalRefusal {
    Proof,
    Encoding,
    Binding,
    Signing,
    Permission,
    Unknown,
    RawCodecLimit,
    OriginalDecoderLimit,
    FixedProofLimit,
    Finality,
    Capacity,
}
impl OperationalRefusal {
    fn expected(self) -> WorkflowErrorCode {
        match self {
            Self::Proof | Self::Finality => WorkflowErrorCode::ProofInvalid,
            Self::Encoding => WorkflowErrorCode::NonCanonicalEncoding,
            Self::Binding => WorkflowErrorCode::BindingMismatch,
            Self::Signing | Self::Permission => WorkflowErrorCode::AuthorizationDenied,
            Self::Unknown | Self::RawCodecLimit => WorkflowErrorCode::EvidenceUnavailable,
            Self::OriginalDecoderLimit | Self::Capacity => {
                WorkflowErrorCode::LocalResourceUnavailable
            }
            Self::FixedProofLimit => WorkflowErrorCode::ResourceLimitExceeded,
        }
    }
    fn original(self) -> OneCallPrivateSettlementError {
        use iroha_core_privacy::privacy_engines::atomic_private_settlement::AtomicPrivateSettlementProofErrorV1;
        match self {
            Self::Proof => AtomicPrivateSettlementPreparationErrorV1::Proof(
                AtomicPrivateSettlementProofErrorV1::InvalidProof,
            )
            .into(),
            Self::Encoding => norito::Error::InvalidMagic.into(),
            Self::Binding => OneCallPrivateSettlementError::Binding,
            Self::Signing => OneCallPrivateSettlementError::Provider(eyre::Report::new(
                iroha::Error::RequestSigning {
                    operation: "private-preparation-classification-test",
                    details: "private-test-sentinel must never enter durable diagnostics".into(),
                },
            )),
            Self::Permission => {
                OneCallPrivateSettlementError::Provider(eyre::Report::new(iroha::Error::Http {
                    operation: "private-preparation-classification-test",
                    status: 403,
                    retry_after: None,
                    body: b"private-test-sentinel".to_vec(),
                }))
            }
            Self::Unknown => OneCallPrivateSettlementError::Provider(eyre::eyre!(
                "private-test-sentinel capacity exhausted forbidden proof invalid"
            )),
            Self::RawCodecLimit => norito::Error::TotalAllocationExceeded {
                attempted: 2,
                limit: 1,
            }
            .into(),
            Self::OriginalDecoderLimit => {
                let bytes = norito::encode_canonical(&vec![7_u8; 128]).unwrap();
                let source = norito::core::with_decode_limits_scope(
                    norito::DecodeLimits::new(1024, 1024, 1024, 1, 64),
                    || {
                        norito::core::classify_decode_attempt(|| {
                            norito::decode_canonical::<Vec<u8>>(&bytes)
                        })
                    },
                )
                .unwrap_err();
                assert_eq!(
                    source.kind(),
                    norito::core::DecodeAttemptErrorKind::EnclosingLimit
                );
                OneCallPrivateSettlementError::Provider(eyre::Report::new(
                    iroha::Error::CanonicalDecode(Box::new(iroha::CanonicalDecodeFailure {
                        operation: "private-preparation-classification-test",
                        source,
                    })),
                ))
            }
            Self::FixedProofLimit => AtomicPrivateSettlementPreparationErrorV1::Proof(
                AtomicPrivateSettlementProofErrorV1::ResourceLimit,
            )
            .into(),
            Self::Finality => FinalityReadError::Invalid(FinalityError(
                "private-test-sentinel completed certified root mismatch".into(),
            ))
            .into(),
            Self::Capacity => OneCallPrivateSettlementError::Capacity,
        }
    }
}
struct ClassifiedRefusingWallet {
    cause: OperationalRefusal,
    openings: AtomicUsize,
    reservations: AtomicUsize,
}
impl PrivateSettlementWallet for ClassifiedRefusingWallet {
    fn open_policy(
        &self,
        _: &PrivateSettlementProofIntentV1,
        _: u8,
        _: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<PrivateSettlementRestrictedOpening, OneCallPrivateSettlementError>
    {
        self.openings.fetch_add(1, Ordering::SeqCst);
        Err(self.cause.original())
    }
    fn preflight_authorized(
        &self,
        _: Digest32,
        _: &PrivateSettlementProofIntentV1,
        _: u8,
        _: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<
        AtomicPrivateSettlementReservationInspectionV1,
        OneCallPrivateSettlementError,
    > {
        panic!("operational refusal cannot size an original authorization")
    }
    fn reserve_or_reopen(
        &self,
        _: Digest32,
        _: &PrivateSettlementProofIntentV1,
        _: u8,
        _: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<
        AtomicPrivateSettlementAuthorizedWalletLegV1,
        OneCallPrivateSettlementError,
    > {
        self.reservations.fetch_add(1, Ordering::SeqCst);
        panic!("operational refusal cannot grant original secret reservation")
    }
    fn reconcile_verified(
        &self,
        _: Digest32,
        _: &PrivateSettlementRequest,
        _: &VerifiedPrivateSettlementOutcome,
    ) -> Result<(), OneCallPrivateSettlementError> {
        panic!("an original operational refusal cannot yield verified settlement")
    }
    fn withdraw_refused(
        &self,
        _: &PrivateSettlementWithdrawal<'_>,
    ) -> Result<PrivateSettlementWithdrawalReceipt, OneCallPrivateSettlementError> {
        panic!("an operational refusal re-establishes no preflight refusal")
    }
}

#[tokio::test(flavor = "current_thread")]
async fn private_onecall_original_failure_category_survives_store_reopen_without_terminal_verdict()
{
    for cause in [
        OperationalRefusal::Proof,
        OperationalRefusal::Encoding,
        OperationalRefusal::Binding,
        OperationalRefusal::Signing,
        OperationalRefusal::Permission,
        OperationalRefusal::Unknown,
        OperationalRefusal::RawCodecLimit,
        OperationalRefusal::OriginalDecoderLimit,
        OperationalRefusal::FixedProofLimit,
        OperationalRefusal::Finality,
        OperationalRefusal::Capacity,
    ] {
        let mut native = NativeFinalityFixture::start("private-preparation-classification");
        let mut builder =
            client_with_base_url(&"http://context.invalid/".parse().unwrap()).to_builder();
        builder.network_id = native.network_id();
        builder.chain = native.chain_id().parse().unwrap();
        let client = builder.build().unwrap();
        let (proof, original_intent) = context(&client);
        let original_verifier = native.verifier();
        let block = native.block_with_submitted_work(native.next_header());
        let finality =
            native.certify_with_world_root(block, proof.contexts[0].pool.world.root().unwrap());
        // The public compatibility handshake precedes finality reads; any monetary dispatch fails.
        let client = client
            .to_builder()
            .http_transport(Arc::new(FinalityTransport(finality)))
            .build()
            .unwrap();
        let root = tempfile::tempdir().unwrap();
        let journals = root.path().join("journals");
        let artifacts = root.path().join("artifacts");
        let mut original = None;
        for reopening in [false, true] {
            // Every pass creates fresh storage, wallet, request, artifact, verifier and driver owners.
            let storage = Arc::new(FileWorkflowStorage::open_or_create(&journals).unwrap());
            let source = Arc::new(Source {
                proof: (!reopening).then(|| proof.clone()),
                reads: AtomicUsize::new(0),
            });
            let wallet = Arc::new(ClassifiedRefusingWallet {
                cause,
                openings: AtomicUsize::new(0),
                reservations: AtomicUsize::new(0),
            });
            let operation = OneCallPrivateSettlementOperation::with_source(
                client.account_client().unwrap(),
                request(&client, &proof, &original_intent),
                storage.clone(),
                Arc::new(FilePrivateSettlementArtifacts::open(&artifacts, &[73; 32]).unwrap()),
                source.clone(),
                wallet.clone(),
                original_verifier.clone(),
            )
            .unwrap();
            let options = PrivateSettlementRunOptions::default();
            if reopening {
                assert!(operation.recover(&options).await.unwrap().outcome.is_none());
                assert_eq!(wallet.openings.load(Ordering::SeqCst), 0);
                assert_eq!(wallet.reservations.load(Ordering::SeqCst), 0);
                assert_eq!(source.reads.load(Ordering::SeqCst), 0);
            }
            operation
                .driver
                .begin_call(usize::from(options.max_finality_proof_reads))
                .unwrap();
            // Exercise the actual canonical workflow owner before the public wrapper returns
            // the separately preserved original error. No replacement classifier is used.
            let failure = operation
                .handle
                .run(operation.driver.as_ref(), &options.workflow)
                .await
                .unwrap_err();
            assert_eq!(
                failure.code,
                cause.expected(),
                "{cause:?}, reopened={reopening}"
            );
            assert!(!failure.detail.contains("private-test-sentinel"));
            assert!(
                operation.driver.take_error().unwrap().is_some(),
                "public original remains available"
            );
            let journal = operation.handle.journal_snapshot().unwrap().unwrap();
            assert_eq!(
                journal.status,
                iroha::workflow::WorkflowStatusV1::InProgress
            );
            assert_eq!(
                journal.failure_code, None,
                "operational errors are not stored terminal outcomes"
            );
            assert_eq!(journal.failure_step, None);
            assert_eq!(journal.steps.len(), 1);
            assert!(journal.steps.iter().all(|step| step.transaction.is_none()));
            let round = journal.steps[0].round.as_ref().unwrap();
            let round_id = round.round_id.unwrap();
            let stored = storage.load(&operation.id()).unwrap().unwrap();
            assert!(
                !stored
                    .windows(b"private-test-sentinel".len())
                    .any(|window| window == b"private-test-sentinel")
            );
            let context =
                std::fs::read(artifacts.join(format!("{}.contexts", hex::encode(round_id))))
                    .unwrap();
            let identity = (operation.id(), round_id, round.start_ordinal, context);
            if let Some(original) = &original {
                assert_eq!(
                    &identity, original,
                    "restart must retain the original round and encrypted cut"
                );
            } else {
                original = Some(identity);
            }
            assert_eq!(wallet.openings.load(Ordering::SeqCst), 1);
            assert_eq!(wallet.reservations.load(Ordering::SeqCst), 0);
            assert_eq!(source.reads.load(Ordering::SeqCst), usize::from(!reopening));
            // End scope drops every operation/storage owner before the next pass reopens files.
        }
    }
}

#[derive(Debug)]
struct PrefixTransport {
    proofs: Vec<SumeragiFinalityProof>,
    reads: Mutex<Vec<u64>>,
    busy_first: bool,
}
impl HttpTransport for PrefixTransport {
    fn send_blocking(&self, _: TransportRequest) -> eyre::Result<http::Response<Vec<u8>>> {
        panic!("pending preparation uses async finality reads")
    }
    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            if request.url.path() == "/v1/node/capabilities" {
                return compatible_capabilities_response();
            }
            assert_eq!(request.method, http::Method::GET);
            let height: u64 = request
                .url
                .path()
                .strip_prefix("/v1/bridge/finality/")
                .expect("only finality acquisition is permitted")
                .parse()
                .unwrap();
            let mut reads = self.reads.lock().unwrap();
            reads.push(height);
            if self.busy_first && reads.len() == 1 {
                return Ok(http::Response::builder()
                    .status(429)
                    .header("x-iroha-reject-code", "query_capacity_exceeded")
                    .header("retry-after", "1")
                    .header("content-type", "application/json; charset=utf-8")
                    .body(br#"{"code":"query_capacity_exceeded","message":"busy","details":{"retry_after_seconds":1}}"#.to_vec())?);
            }
            drop(reads);
            let proof = self
                .proofs
                .iter()
                .find(|proof| proof.height() == height)
                .expect("selected original proof exists");
            Ok(http::Response::builder()
                .status(200)
                .header("content-type", "application/x-norito")
                .body(norito::encode_canonical(proof)?)
                .unwrap())
        })
    }
}
struct SelectedCutSource {
    proof: PrivateSettlementContextsProofV1,
    height: u64,
    reads: AtomicUsize,
}
impl PrivateSettlementContextSource for SelectedCutSource {
    fn fetch(
        &self,
        height: u64,
        _: PrivateSettlementContextRequestV1,
    ) -> WorkflowFuture<
        '_,
        std::result::Result<PrivateSettlementContextsProofV1, OneCallPrivateSettlementError>,
    > {
        Box::pin(async move {
            assert_eq!(height, self.height);
            self.reads.fetch_add(1, Ordering::SeqCst);
            Ok(self.proof.clone())
        })
    }
}

/// The transport serves only the certified block and panics on a context read. So the retained
/// originals alone must carry preparation to the wallet, after the ordinary verification.
#[tokio::test(flavor = "current_thread")]
async fn retained_contexts_replace_only_the_second_read_and_never_its_verification() {
    let mut native = NativeFinalityFixture::start("private-retained-context");
    let genesis = native.verifier();
    let mut builder =
        client_with_base_url(&"http://retained.invalid/".parse().unwrap()).to_builder();
    builder.network_id = native.network_id();
    builder.chain = native.chain_id().parse().unwrap();
    let client = builder.build().unwrap();
    let (contexts, intent) = context(&client);
    let block = native.block_with_submitted_work(native.next_header());
    let finality =
        native.certify_with_world_root(block, contexts.contexts[0].pool.world.root().unwrap());
    let client = client
        .to_builder()
        .http_transport(Arc::new(FinalityTransport(finality)))
        .build()
        .unwrap();
    let selectors = PrivateSettlementContextRequestV1 {
        pools: intent
            .legs
            .iter()
            .map(|leg| PrivateSettlementPoolKeyV1 {
                route: leg.route,
                pool_id: leg.pool_id,
            })
            .collect(),
    };
    // The operation reads at the height its own request names, not at the fixture's.
    let height = request(&client, &contexts, &intent)
        .intent()
        .authority_context_height;
    let retained =
        RetainedPrivateSettlementContexts::new(height, selectors.clone(), contexts.clone());
    assert_eq!(
        retained.fetch(height, selectors.clone()).await.unwrap(),
        contexts
    );
    let mut reordered = selectors.clone();
    reordered.pools.reverse();
    let mut fewer = selectors.clone();
    fewer.pools.pop();
    for (height, selectors) in [
        (height - 1, selectors.clone()),
        (height + 1, selectors.clone()),
        (height, reordered),
        (height, fewer),
    ] {
        assert!(matches!(
            retained.fetch(height, selectors).await,
            Err(OneCallPrivateSettlementError::Binding)
        ));
    }
    let mut substituted = contexts.clone();
    substituted.contexts[1].pool.pool.epoch += 1;
    for (originals, reaches_wallet) in [(contexts.clone(), true), (substituted, false)] {
        let root = tempfile::tempdir().unwrap();
        let wallet = Arc::new(RefusingWallet::default());
        let operation = OneCallPrivateSettlementOperation::with_source(
            client.account_client().unwrap(),
            request(&client, &contexts, &intent),
            Arc::new(FileWorkflowStorage::open_or_create(root.path().join("journals")).unwrap()),
            Arc::new(
                FilePrivateSettlementArtifacts::open(root.path().join("artifacts"), &[55; 32])
                    .unwrap(),
            ),
            Arc::new(RetainedPrivateSettlementContexts::new(
                height,
                selectors.clone(),
                originals,
            )),
            wallet.clone(),
            genesis.clone(),
        )
        .unwrap();
        let error = operation
            .run(&PrivateSettlementRunOptions::default())
            .await
            .unwrap_err();
        // The source answered in both cases, so its own refusal cannot stand in for the
        // verifier's. Only the test wallet refuses the verified originals.
        assert!(
            !matches!(error, OneCallPrivateSettlementError::Binding),
            "{error:?}"
        );
        assert_eq!(
            matches!(error, OneCallPrivateSettlementError::Provider(_)),
            reaches_wallet,
            "{error:?}"
        );
        assert_eq!(
            wallet.open.load(Ordering::SeqCst),
            usize::from(reaches_wallet)
        );
        assert_eq!(wallet.reserve.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn private_preparation_charges_refused_finality_get_before_settlement_handoff() {
    let mut native = NativeFinalityFixture::start("private-prefix-busy");
    let genesis = native.verifier();
    let mut builder = client_with_base_url(&"http://prefix.invalid/".parse().unwrap()).to_builder();
    builder.network_id = native.network_id();
    builder.chain = native.chain_id().parse().unwrap();
    let client = builder.build().unwrap();
    let (context, intent) = context(&client);
    let block = native.block_with_submitted_work(native.next_header());
    let proof =
        native.certify_with_world_root(block, context.contexts[0].pool.world.root().unwrap());
    let transport = Arc::new(PrefixTransport {
        proofs: vec![proof],
        reads: Mutex::new(Vec::new()),
        busy_first: true,
    });
    let client = client
        .to_builder()
        .http_transport(transport.clone())
        .build()
        .unwrap();
    let source = Arc::new(Source {
        proof: Some(context.clone()),
        reads: AtomicUsize::new(0),
    });
    let wallet = Arc::new(RefusingWallet::default());
    let root = tempfile::tempdir().unwrap();
    let operation = OneCallPrivateSettlementOperation::with_source(
        client.account_client().unwrap(),
        request(&client, &context, &intent),
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("journals")).unwrap()),
        Arc::new(
            FilePrivateSettlementArtifacts::open(root.path().join("artifacts"), &[54; 32]).unwrap(),
        ),
        source.clone(),
        wallet.clone(),
        genesis,
    )
    .unwrap();
    let options = PrivateSettlementRunOptions {
        max_finality_proof_reads: 3,
        ..Default::default()
    };
    // Only the test wallet refuses, after successful authentication of the selected cut.
    assert!(matches!(
        operation.run(&options).await,
        Err(OneCallPrivateSettlementError::Provider(_))
    ));
    let (verifier, remaining) = operation.driver.settlement_handoff(&options).unwrap();
    assert_eq!(verifier.authenticated_height(), Some(2));
    assert_eq!(remaining.max_finality_proof_reads, 1);
    assert_eq!(*transport.reads.lock().unwrap(), [2, 2]);
    assert_eq!(source.reads.load(Ordering::SeqCst), 1);
    assert_eq!(wallet.open.load(Ordering::SeqCst), 1);
    assert_eq!(wallet.reserve.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn private_onecall_pending_prefix_advances_across_cold_genesis_restarts_past_read_budget() {
    cold_prefix_preparation(false).await;
}

#[tokio::test(flavor = "current_thread")]
async fn private_prepare_pending_prefix_reopens_beyond_read_budget_without_a_carrier() {
    cold_prefix_preparation(true).await;
}

async fn cold_prefix_preparation(prepare_only: bool) {
    const SELECTED: u64 = 70;
    // The scenario keeps its native fixture across every await; keep it on the heap.
    let mut native = Box::new(NativeFinalityFixture::start("private-pending-prefix"));
    let genesis = native.verifier();
    let mut builder = client_with_base_url(&"http://prefix.invalid/".parse().unwrap()).to_builder();
    builder.network_id = native.network_id();
    builder.chain = native.chain_id().parse().unwrap();
    let client = builder.build().unwrap();
    let (context, intent) = context(&client);
    let mut proofs = Vec::new();
    for _ in 2..=SELECTED {
        let block = native.block_with_submitted_work(native.next_header());
        proofs.push(
            native.certify_with_world_root(block, context.contexts[0].pool.world.root().unwrap()),
        );
    }
    let transport = Arc::new(PrefixTransport {
        proofs,
        reads: Mutex::new(Vec::new()),
        busy_first: false,
    });
    let client = client
        .to_builder()
        .http_transport(transport.clone())
        .build()
        .unwrap();
    let request = request_at_height(&client, &context, &intent, SELECTED);
    let root = tempfile::tempdir().unwrap();
    let journal_path = root.path().join("journals");
    let artifact_path = root.path().join("artifacts");
    let source = Arc::new(SelectedCutSource {
        proof: context,
        height: SELECTED,
        reads: AtomicUsize::new(0),
    });
    let wallet = Arc::new(RefusingWallet::default());
    let reopen = || {
        OneCallPrivateSettlementOperation::with_source(
            client.account_client().unwrap(),
            request.clone(),
            Arc::new(FileWorkflowStorage::open_or_create(&journal_path).unwrap()),
            Arc::new(FilePrivateSettlementArtifacts::open(&artifact_path, &[41; 32]).unwrap()),
            source.clone(),
            wallet.clone(),
            genesis.clone(),
        )
        .unwrap()
    };
    let mut original_round = None;
    for (budget, end) in [(64, 65), (4, 69)] {
        let operation = reopen();
        let options = PrivateSettlementRunOptions {
            max_finality_proof_reads: budget,
            ..PrivateSettlementRunOptions::default()
        };
        assert!(matches!(
            prepare_action(&operation, &options, prepare_only).await,
            Err(OneCallPrivateSettlementError::Capacity)
        ));
        let journal = operation.handle.journal_snapshot().unwrap().unwrap();
        assert!(journal.steps.iter().all(|step| step.transaction.is_none()));
        let round = journal.steps[0].round.as_ref().unwrap().round_id.unwrap();
        assert_eq!(*original_round.get_or_insert(round), round);
        let saved = FilePrivateSettlementArtifacts::open(&artifact_path, &[41; 32])
            .unwrap()
            .read_finality(
                ArtifactKey {
                    request: request.0.digest,
                    round,
                    ordinal: 0,
                },
                request.0.max_artifact_bytes,
            )
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(saved.height(), end);
        assert_eq!(
            *transport.reads.lock().unwrap(),
            (2..=end).collect::<Vec<_>>()
        );
        assert_eq!(source.reads.load(Ordering::SeqCst), 0);
        assert_eq!(wallet.open.load(Ordering::SeqCst), 0);
        assert_eq!(wallet.reserve.load(Ordering::SeqCst), 0);
        drop(operation);
    }
    let operation = reopen();
    assert!(matches!(
        prepare_action(
            &operation,
            &PrivateSettlementRunOptions::default(),
            prepare_only
        )
        .await,
        Err(OneCallPrivateSettlementError::Provider(_))
    ));
    assert_eq!(
        *transport.reads.lock().unwrap(),
        (2..=SELECTED).collect::<Vec<_>>()
    );
    assert_eq!(source.reads.load(Ordering::SeqCst), 1);
    assert_eq!(wallet.open.load(Ordering::SeqCst), 1);
    assert_eq!(wallet.reserve.load(Ordering::SeqCst), 0);
    drop(operation);
    let operation = reopen();
    assert!(
        operation
            .prepared_request(&PrivateSettlementRunOptions::default())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        *transport.reads.lock().unwrap(),
        (2..=SELECTED).collect::<Vec<_>>(),
        "the selected locally authenticated tip needs no new ledger traffic"
    );
    assert_eq!(source.reads.load(Ordering::SeqCst), 1);
    assert_eq!(wallet.open.load(Ordering::SeqCst), 1);
    drop(operation);

    let block = native.block_with_submitted_work(native.next_header());
    native.certify(block);
    let newer = OneCallPrivateSettlementOperation::with_source(
        client.account_client().unwrap(),
        request.clone(),
        Arc::new(FileWorkflowStorage::open_or_create(&journal_path).unwrap()),
        Arc::new(FilePrivateSettlementArtifacts::open(&artifact_path, &[41; 32]).unwrap()),
        source.clone(),
        wallet.clone(),
        native.verifier(),
    )
    .unwrap();
    assert!(
        newer
            .prepared_request(&PrivateSettlementRunOptions::default())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        *transport.reads.lock().unwrap(),
        (2..=SELECTED).collect::<Vec<_>>(),
        "a newer caller verifier cannot replace the pending operation's selected cut"
    );
    drop(newer);

    let key = ArtifactKey {
        request: request.0.digest,
        round: original_round.unwrap(),
        ordinal: 0,
    };
    let store = FilePrivateSettlementArtifacts::open(&artifact_path, &[41; 32]).unwrap();
    store
        .publish_finality(
            key,
            &NativeFinalityFixture::new().checkpoint(),
            request.0.max_artifact_bytes,
        )
        .unwrap();
    assert!(matches!(
        prepare_action(
            &reopen(),
            &PrivateSettlementRunOptions::default(),
            prepare_only
        )
        .await,
        Err(OneCallPrivateSettlementError::Binding)
    ));
    store
        .publish_finality(key, &native.checkpoint(), request.0.max_artifact_bytes)
        .unwrap();
    assert!(
        matches!(
            prepare_action(
                &reopen(),
                &PrivateSettlementRunOptions::default(),
                prepare_only
            )
            .await,
            Err(OneCallPrivateSettlementError::Binding)
        ),
        "a valid later checkpoint cannot change the selected cut"
    );
    assert_eq!(
        *transport.reads.lock().unwrap(),
        (2..=SELECTED).collect::<Vec<_>>()
    );
    assert_eq!(wallet.open.load(Ordering::SeqCst), 1);
    assert_eq!(wallet.reserve.load(Ordering::SeqCst), 0);
}

#[derive(Debug)]
struct RefusePublicationTransport {
    proof: SumeragiFinalityProof,
    artifact_path: std::path::PathBuf,
    handle: Mutex<Option<WorkflowHandle>>,
    reads: AtomicUsize,
}
impl HttpTransport for RefusePublicationTransport {
    fn send_blocking(&self, _: TransportRequest) -> eyre::Result<http::Response<Vec<u8>>> {
        panic!("preparation reads are async")
    }
    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            if request.url.path() == "/v1/node/capabilities" {
                return compatible_capabilities_response();
            }
            assert_eq!(request.url.path(), "/v1/bridge/finality/2");
            if self.reads.fetch_add(1, Ordering::SeqCst) == 0 {
                let journal = self
                    .handle
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .journal_snapshot()
                    .unwrap()
                    .unwrap();
                let round = journal.steps[0].round.as_ref().unwrap().round_id.unwrap();
                // The read already observed no checkpoint. Refuse its later atomic publication
                // through actual filesystem custody, without replacing verification or I/O.
                std::fs::create_dir(
                    self.artifact_path
                        .join(format!("{}.preparation-finality", hex::encode(round))),
                )
                .unwrap();
            }
            Ok(http::Response::builder()
                .status(200)
                .header("content-type", "application/x-norito")
                .body(norito::encode_canonical(&self.proof)?)
                .unwrap())
        })
    }
}

#[tokio::test(flavor = "current_thread")]
async fn private_pending_finality_publication_refusal_keeps_original_verifier_until_retry() {
    let mut native = NativeFinalityFixture::start("private-pending-publication-refusal");
    let genesis = native.verifier();
    let mut builder =
        client_with_base_url(&"http://publication.invalid/".parse().unwrap()).to_builder();
    builder.network_id = native.network_id();
    builder.chain = native.chain_id().parse().unwrap();
    let client = builder.build().unwrap();
    let (context, intent) = context(&client);
    let block = native.block_with_submitted_work(native.next_header());
    let proof =
        native.certify_with_world_root(block, context.contexts[0].pool.world.root().unwrap());
    let root = tempfile::tempdir().unwrap();
    let artifact_path = root.path().join("artifacts");
    let transport = Arc::new(RefusePublicationTransport {
        proof,
        artifact_path: artifact_path.clone(),
        handle: Mutex::new(None),
        reads: AtomicUsize::new(0),
    });
    let client = client
        .to_builder()
        .http_transport(transport.clone())
        .build()
        .unwrap();
    let source = Arc::new(Source {
        proof: Some(context.clone()),
        reads: AtomicUsize::new(0),
    });
    let wallet = Arc::new(RefusingWallet::default());
    let request = request(&client, &context, &intent);
    let operation = OneCallPrivateSettlementOperation::with_source(
        client.account_client().unwrap(),
        request.clone(),
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("journal")).unwrap()),
        Arc::new(FilePrivateSettlementArtifacts::open(&artifact_path, &[45; 32]).unwrap()),
        source.clone(),
        wallet.clone(),
        genesis,
    )
    .unwrap();
    *transport.handle.lock().unwrap() = Some(operation.handle.clone());
    let options = PrivateSettlementRunOptions::default();
    assert!(matches!(
        operation.run(&options).await,
        Err(OneCallPrivateSettlementError::Storage(_))
    ));
    assert_eq!(
        operation
            .driver
            .settlement_handoff(&options)
            .unwrap()
            .0
            .authenticated_height(),
        Some(1),
        "unpublished progress must not advance the original verifier"
    );
    assert_eq!(source.reads.load(Ordering::SeqCst), 0);
    assert_eq!(wallet.open.load(Ordering::SeqCst), 0);
    let journal = operation.handle.journal_snapshot().unwrap().unwrap();
    let round = journal.steps[0].round.as_ref().unwrap().round_id.unwrap();
    std::fs::remove_dir(artifact_path.join(format!("{}.preparation-finality", hex::encode(round))))
        .unwrap();
    assert!(matches!(
        operation.run(&options).await,
        Err(OneCallPrivateSettlementError::Provider(_))
    ));
    assert_eq!(
        transport.reads.load(Ordering::SeqCst),
        2,
        "retry reauthenticates and republishes the refused cut"
    );
    assert_eq!(source.reads.load(Ordering::SeqCst), 1);
    assert_eq!(wallet.open.load(Ordering::SeqCst), 1);
    let store = FilePrivateSettlementArtifacts::open(&artifact_path, &[45; 32]).unwrap();
    assert_eq!(
        store
            .read_finality(
                ArtifactKey {
                    request: request.0.digest,
                    round,
                    ordinal: 0
                },
                request.0.max_artifact_bytes
            )
            .unwrap()
            .unwrap()
            .0
            .height(),
        2
    );
    assert_eq!(wallet.reserve.load(Ordering::SeqCst), 0);
    *transport.handle.lock().unwrap() = None;
}

struct HeldPanicTls {
    started: Option<tokio::sync::oneshot::Sender<()>>,
    release: std::sync::mpsc::Receiver<()>,
    finished: Option<tokio::sync::oneshot::Sender<()>>,
}
impl Drop for HeldPanicTls {
    fn drop(&mut self) {
        if let Some(started) = self.started.take() {
            let _ = started.send(());
        }
        // Dropping the test's sender also releases teardown on an assertion failure.
        // No nested panic is permitted while the native wallet panic is unwinding.
        let _ = self.release.recv();
        if let Some(finished) = self.finished.take() {
            let _ = finished.send(());
        }
    }
}
std::thread_local! {
    static WALLET_PANIC_TLS: std::cell::RefCell<Option<HeldPanicTls>> = const { std::cell::RefCell::new(None) };
}
struct PanicTlsWallet(Mutex<Option<HeldPanicTls>>);
impl PrivateSettlementWallet for PanicTlsWallet {
    fn open_policy(
        &self,
        _: &PrivateSettlementProofIntentV1,
        _: u8,
        _: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<PrivateSettlementRestrictedOpening, OneCallPrivateSettlementError>
    {
        let original = self.0.lock().unwrap().take().unwrap();
        WALLET_PANIC_TLS.with(|slot| {
            *slot.borrow_mut() = Some(original);
        });
        panic!("original wallet panic with retained native TLS");
    }
    fn preflight_authorized(
        &self,
        _: Digest32,
        _: &PrivateSettlementProofIntentV1,
        _: u8,
        _: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<
        AtomicPrivateSettlementReservationInspectionV1,
        OneCallPrivateSettlementError,
    > {
        panic!("panicking opening never sizes an authorization")
    }
    fn reserve_or_reopen(
        &self,
        _: Digest32,
        _: &PrivateSettlementProofIntentV1,
        _: u8,
        _: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<
        AtomicPrivateSettlementAuthorizedWalletLegV1,
        OneCallPrivateSettlementError,
    > {
        panic!("panicking opening never authorizes a reservation")
    }
    fn reconcile_verified(
        &self,
        _: Digest32,
        _: &PrivateSettlementRequest,
        _: &VerifiedPrivateSettlementOutcome,
    ) -> Result<(), OneCallPrivateSettlementError> {
        panic!("a panicking wallet opening cannot yield verified settlement")
    }
    fn withdraw_refused(
        &self,
        _: &PrivateSettlementWithdrawal<'_>,
    ) -> Result<PrivateSettlementWithdrawalReceipt, OneCallPrivateSettlementError> {
        panic!("a panicking wallet opening re-establishes no preflight refusal")
    }
}

#[tokio::test(flavor = "current_thread")]
async fn private_onecall_wallet_panic_retains_round_lease_through_original_tls_exit() {
    let mut native = NativeFinalityFixture::start("private-wallet-panic-tls");
    let verifier = native.verifier();
    let mut builder =
        client_with_base_url(&"http://panic-tls.invalid/".parse().unwrap()).to_builder();
    builder.network_id = native.network_id();
    builder.chain = native.chain_id().parse().unwrap();
    let client = builder.build().unwrap();
    let (proof, original_intent) = context(&client);
    let block = native.block_with_submitted_work(native.next_header());
    let finality =
        native.certify_with_world_root(block, proof.contexts[0].pool.world.root().unwrap());
    let client = client
        .to_builder()
        .http_transport(Arc::new(FinalityTransport(finality)))
        .build()
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let journals = root.path().join("journals");
    let artifacts = root.path().join("artifacts");
    let (started, started_rx) = tokio::sync::oneshot::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let (finished, finished_rx) = tokio::sync::oneshot::channel();
    let original = Arc::new(
        OneCallPrivateSettlementOperation::with_source(
            client.account_client().unwrap(),
            request(&client, &proof, &original_intent),
            Arc::new(FileWorkflowStorage::open_or_create(&journals).unwrap()),
            Arc::new(FilePrivateSettlementArtifacts::open(&artifacts, &[47; 32]).unwrap()),
            Arc::new(Source {
                proof: Some(proof.clone()),
                reads: AtomicUsize::new(0),
            }),
            Arc::new(PanicTlsWallet(Mutex::new(Some(HeldPanicTls {
                started: Some(started),
                release: release_rx,
                finished: Some(finished),
            })))),
            verifier.clone(),
        )
        .unwrap(),
    );
    let running = original.clone();
    let task =
        tokio::spawn(async move { running.run(&PrivateSettlementRunOptions::default()).await });
    tokio::time::timeout(std::time::Duration::from_secs(5), started_rx)
        .await
        .unwrap()
        .unwrap();
    // The wallet has already unwound; its original native thread remains inside TLS teardown.
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    drop(original);
    let wallet = Arc::new(RefusingWallet::default());
    let source = Arc::new(Source {
        proof: None,
        reads: AtomicUsize::new(0),
    });
    let reopened = OneCallPrivateSettlementOperation::with_source(
        client.account_client().unwrap(),
        request(&client, &proof, &original_intent),
        Arc::new(FileWorkflowStorage::open_or_create(&journals).unwrap()),
        Arc::new(FilePrivateSettlementArtifacts::open(&artifacts, &[47; 32]).unwrap()),
        source.clone(),
        wallet.clone(),
        verifier,
    )
    .unwrap();
    let error = reopened
        .run(&PrivateSettlementRunOptions::default())
        .await
        .unwrap_err();
    assert!(
        matches!(&error, OneCallPrivateSettlementError::Provider(cause)
        if cause.downcast_ref::<iroha::workflow::WorkflowStorageError>()
            .is_some_and(|error| error.kind == iroha::workflow::WorkflowStorageErrorKind::Busy)),
        "a reconstructed operation cannot replace panicked wallet custody before TLS exit: {error:?}"
    );
    assert_eq!(wallet.open.load(Ordering::SeqCst), 0);
    assert_eq!(wallet.reserve.load(Ordering::SeqCst), 0);
    assert_eq!(source.reads.load(Ordering::SeqCst), 0);
    release.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), finished_rx)
        .await
        .unwrap()
        .unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match reopened
            .recover(&PrivateSettlementRunOptions::default())
            .await
        {
            Ok(result) => {
                assert!(result.outcome.is_none());
                break;
            }
            Err(OneCallPrivateSettlementError::Provider(cause))
                if cause
                    .downcast_ref::<iroha::workflow::WorkflowStorageError>()
                    .is_some_and(|error| {
                        error.kind == iroha::workflow::WorkflowStorageErrorKind::Busy
                    }) =>
            {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "native custody never retired"
                );
                tokio::task::yield_now().await;
            }
            other => panic!("unexpected recovery after native TLS exit: {other:?}"),
        }
    }
    assert_eq!(wallet.open.load(Ordering::SeqCst), 0);
    assert_eq!(wallet.reserve.load(Ordering::SeqCst), 0);
    assert_eq!(source.reads.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn private_onecall_fresh_custody_uses_original_older_cut_from_newer_caller_verifier() {
    let mut native = NativeFinalityFixture::start("private-fresh-older-cut");
    let mut builder =
        client_with_base_url(&"http://older-cut.invalid/".parse().unwrap()).to_builder();
    builder.network_id = native.network_id();
    builder.chain = native.chain_id().parse().unwrap();
    let client = builder.build().unwrap();
    let (proof, original_intent) = context(&client);
    let block = native.block_with_submitted_work(native.next_header());
    let selected =
        native.certify_with_world_root(block, proof.contexts[0].pool.world.root().unwrap());
    let block = native.block_with_submitted_work(native.next_header());
    native.certify(block);
    assert_eq!(native.verifier().authenticated_height(), Some(3));
    let transport = Arc::new(PrefixTransport {
        proofs: vec![selected],
        reads: Mutex::new(Vec::new()),
        busy_first: false,
    });
    let client = client
        .to_builder()
        .http_transport(transport.clone())
        .build()
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let source = Arc::new(Source {
        proof: Some(proof.clone()),
        reads: AtomicUsize::new(0),
    });
    let wallet = Arc::new(RefusingWallet::default());
    let operation = OneCallPrivateSettlementOperation::with_source(
        client.account_client().unwrap(),
        request(&client, &proof, &original_intent),
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("journals")).unwrap()),
        Arc::new(
            FilePrivateSettlementArtifacts::open(root.path().join("artifacts"), &[49; 32]).unwrap(),
        ),
        source.clone(),
        wallet.clone(),
        native.verifier(),
    )
    .unwrap();
    assert!(
        matches!(
            operation.run(&PrivateSettlementRunOptions::default()).await,
            Err(OneCallPrivateSettlementError::Provider(_))
        ),
        "the exact authenticated older cut must reach the deliberately refusing wallet"
    );
    assert_eq!(
        *transport.reads.lock().unwrap(),
        vec![2],
        "no latest-cut substitution or new ledger traffic"
    );
    assert_eq!(source.reads.load(Ordering::SeqCst), 1);
    assert_eq!(wallet.open.load(Ordering::SeqCst), 1);
    assert_eq!(wallet.reserve.load(Ordering::SeqCst), 0);
    assert_eq!(
        operation
            .driver
            .settlement_handoff(&PrivateSettlementRunOptions::default())
            .unwrap()
            .0
            .authenticated_height(),
        Some(3),
        "borrowing an older decision must not mutate the original supplied prefix"
    );
}

fn request_with_local_limits(
    original: &OneCallPrivateSettlementRequest,
    carrier: u64,
    artifact: usize,
    total: usize,
) -> OneCallPrivateSettlementRequest {
    let original = &original.0;
    OneCallPrivateSettlementRequest::new(
        original.intent.clone(),
        original.terms.clone(),
        original.schema,
        original.minimum_context_time_ms,
        original.endpoints.clone(),
        original.retention_height,
        carrier,
        artifact,
        total,
    )
    .unwrap()
}

#[test]
fn private_onecall_local_limits_preserve_original_identity_but_semantic_terms_do_not() {
    let client = client_with_base_url(&"http://context.invalid/".parse().unwrap());
    let (proof, intent) = context(&client);
    let original = request(&client, &proof, &intent);
    let restricted = request_with_local_limits(&original, 1, 1, 1);
    assert_eq!(original.0.digest, restricted.0.digest);
    assert_eq!(
        norito::encode_canonical(&original.plan()).unwrap(),
        norito::encode_canonical(&restricted.plan()).unwrap()
    );
    let binding = AccountWorkflowContext::new(client.account_client().unwrap())
        .unwrap()
        .binding();
    let id = |request: &OneCallPrivateSettlementRequest| {
        iroha::workflow::WorkflowIdentityV1::new(&request.plan(), &binding)
            .unwrap()
            .workflow_id()
            .unwrap()
    };
    assert_eq!(id(&original), id(&restricted));
    for changed in 0..3 {
        let source = &original.0;
        let mut terms = source.terms.clone();
        if changed == 0 {
            terms[0].amount += 1;
        }
        let modified = OneCallPrivateSettlementRequest::new(
            source.intent.clone(),
            terms,
            if changed == 1 {
                Hash::new(b"another independent schema")
            } else {
                source.schema
            },
            if changed == 2 {
                source.minimum_context_time_ms + 1
            } else {
                source.minimum_context_time_ms
            },
            source.endpoints.clone(),
            source.retention_height,
            source.max_carrier_bytes,
            source.max_artifact_bytes,
            source.max_total_artifact_bytes,
        )
        .unwrap();
        assert_ne!(id(&original), id(&modified));
    }
}

#[tokio::test(flavor = "current_thread")]
async fn private_onecall_larger_local_budget_reopens_original_round_after_capacity_refusal() {
    let mut native = NativeFinalityFixture::start("private-onecall-local-budget-resume");
    let mut builder =
        client_with_base_url(&"http://context.invalid/".parse().unwrap()).to_builder();
    builder.network_id = native.network_id();
    builder.chain = native.chain_id().parse().unwrap();
    let client = builder.build().unwrap();
    let (proof, intent) = context(&client);
    let original = request(&client, &proof, &intent);
    let restricted = request_with_local_limits(&original, 1, 1, 1);
    let selected = native.verifier();
    let block = native.block_with_submitted_work(native.next_header());
    let finality =
        native.certify_with_world_root(block, proof.contexts[0].pool.world.root().unwrap());
    let client = client
        .to_builder()
        .http_transport(Arc::new(FinalityTransport(finality)))
        .build()
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let source = Arc::new(Source {
        proof: Some(proof),
        reads: AtomicUsize::new(0),
    });
    let wallet = Arc::new(RefusingWallet::default());
    let open = |request| {
        OneCallPrivateSettlementOperation::with_source(
            client.account_client().unwrap(),
            request,
            Arc::new(FileWorkflowStorage::open_or_create(root.path().join("journals")).unwrap()),
            Arc::new(
                FilePrivateSettlementArtifacts::open(root.path().join("artifacts"), &[62; 32])
                    .unwrap(),
            ),
            source.clone(),
            wallet.clone(),
            selected.clone(),
        )
        .unwrap()
    };
    let operation = open(restricted);
    let id = operation.id();
    assert!(matches!(
        operation.run(&PrivateSettlementRunOptions::default()).await,
        Err(OneCallPrivateSettlementError::Capacity)
    ));
    let before = operation.handle.journal_snapshot().unwrap().unwrap();
    let round = before.steps[0].round.as_ref().unwrap().round_id;
    assert_eq!(wallet.open.load(Ordering::SeqCst), 0);
    drop(operation);
    let operation = open(original);
    assert_eq!(operation.id(), id);
    assert!(matches!(
        operation.run(&PrivateSettlementRunOptions::default()).await,
        Err(OneCallPrivateSettlementError::Provider(_))
    ));
    let after = operation.handle.journal_snapshot().unwrap().unwrap();
    assert_eq!(after.steps[0].round.as_ref().unwrap().round_id, round);
    assert_eq!(source.reads.load(Ordering::SeqCst), 1);
    assert_eq!(wallet.open.load(Ordering::SeqCst), 1);
    assert_eq!(wallet.reserve.load(Ordering::SeqCst), 0);
}

/// Replace each cold fixture leg's public governance with a genuine revision: the fixture's
/// audit policy (its 4 KiB class), active from height 1 in that leg's data space, mapped to
/// [`COLD_ASSET`] for that leg's pool. The selected cut and the public intent commit the
/// revision's digests; the World rows are rebound by the caller. Returns each leg's governed
/// restricted opening in leg order.
fn govern_cold_legs(
    proof: &mut PrivateSettlementContextsProofV1,
    intent: &mut PrivateSettlementProofIntentV1,
    policy: &PrivateSettlementAuditPolicyV1,
) -> Vec<(
    PrivateSettlementPoolGovernanceV1,
    PrivateSettlementAuditPolicyV1,
)> {
    (0_u8..)
        .zip(&mut proof.contexts)
        .map(|(index, member)| {
            let leg = &mut intent.material.legs[usize::from(index)];
            let mut body = policy.body.clone();
            body.dataspace_id = leg.route.dataspace_id;
            body.activation_height = 1;
            let policy = PrivateSettlementAuditPolicyV1::new(body).unwrap();
            let governance = PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
                leg.route,
                leg.pool_id,
                COLD_ASSET.parse().unwrap(),
                [0x5B + index; 32],
                &policy,
                iroha_data_model::nexus::PrivateSettlementPoolGovernanceLifecycleV1 {
                    governance_revision: 1,
                    activation_height: 1,
                    retirement_height: None,
                },
            )
            .unwrap();
            let body = &governance.body;
            member.pool.governance =
                iroha_data_model::nexus::PrivateSettlementPoolGovernanceProjectionV1 {
                    version: body.version,
                    route: body.route,
                    pool_id: body.pool_id,
                    asset_binding_commitment: body.asset_binding_commitment,
                    audit_policy_digest: body.audit_policy_digest,
                    audit_key_epoch: body.audit_key_epoch,
                    lifecycle: body.lifecycle,
                    governance_digest: governance.governance_digest,
                    prior_revisions: Vec::new(),
                };
            member.pool.pool.restricted_pool_policy_digest = governance.governance_digest;
            leg.asset_binding_commitment = body.asset_binding_commitment;
            leg.audit_policy_digest = policy.policy_digest;
            (governance, policy)
        })
        .collect()
}

/// One case of [`committed_padding_and_retention_refuse_before_original_wallet_effects`].
#[derive(Clone, Copy, Debug)]
enum ColdPolicyCase {
    /// The original cut's governed mask excludes the class every leg's policy fixes.
    ExcludedClass,
    /// Control: the mask permits that class, so the openings pass and sizing is reached.
    PermittedClass,
    /// Both publicly committed class rows agree with their restricted originals.
    PublishedClass,
    /// A second pool's published class cannot stand in for the first pool's missing row.
    MissingClass,
    /// The signed cut publishes a different class for leg 1, still permitted by the mask.
    SubstitutedClass,
    /// The signed retention height is off by this many blocks.
    Retention(i64),
}

/// CX1aq section 2, CX1an items 6 and 8 and CX1av. Every case's wallet holds the genuine
/// governed opening of each leg. Under a mask that excludes the authenticated policy class,
/// preparation opens leg 0's policy read-only and authenticates its digest, then refuses with
/// the generic `Binding` before any private fit inspection, reservation or reconciliation; no
/// leg proof starts and nothing is prepared or sent. The control case under the
/// default mask passes both openings and reaches leg 0's sizing, which this wallet refuses;
/// so the openings are genuine and the mask alone refuses the first case. A signed retention
/// height off by one block is public and refuses before any wallet call.
#[tokio::test(flavor = "current_thread")]
async fn committed_padding_and_retention_refuse_before_original_wallet_effects() {
    use iroha_data_model::nexus::{
        PrivateSettlementCapsulePaddingV1, PrivateSettlementPaddingKeyV1,
        PrivateSettlementPaddingRevisionV1,
    };
    for case in [
        ColdPolicyCase::ExcludedClass,
        ColdPolicyCase::PermittedClass,
        ColdPolicyCase::PublishedClass,
        ColdPolicyCase::MissingClass,
        ColdPolicyCase::SubstitutedClass,
        ColdPolicyCase::Retention(-1),
        ColdPolicyCase::Retention(1),
    ] {
        let mut native = NativeFinalityFixture::start("private-selected-policy-before-wallet");
        let genesis = native.verifier();
        let mut builder =
            client_with_base_url(&"http://selected.invalid/".parse().unwrap()).to_builder();
        builder.network_id = native.network_id();
        builder.chain = native.chain_id().parse().unwrap();
        let client = builder.build().unwrap();
        let (mut proof, mut intent) = context(&client);
        let (material, _) = availability_material_fixture_v1(client.network_id(), client.account());
        let class = material.audit_policy.body.capsule_padding;
        let openings = govern_cold_legs(&mut proof, &mut intent, &material.audit_policy);
        if matches!(case, ColdPolicyCase::ExcludedClass) {
            for member in &mut proof.contexts {
                let mut policy =
                    iroha_data_model::privacy::PrivateSettlementPolicyV1::from_parameters(
                        &member.parameters,
                    )
                    .unwrap();
                assert!(policy.current_limits.permits_padding(class));
                // The governed mask now excludes exactly the class the legs' policies fix.
                let bit = match class {
                    PrivateSettlementCapsulePaddingV1::KiB4 => 0,
                    PrivateSettlementCapsulePaddingV1::KiB16 => 1,
                    PrivateSettlementCapsulePaddingV1::KiB64 => 2,
                    PrivateSettlementCapsulePaddingV1::KiB256 => 3,
                };
                policy.current_limits.capsule_padding_classes &= !(1 << bit);
                assert!(!policy.current_limits.permits_padding(class));
                member
                    .parameters
                    .set_parameter(iroha_data_model::parameter::Parameter::Custom(
                        policy.to_custom_parameter().unwrap(),
                    ));
            }
        }
        bind_world_rows(&mut proof.contexts);
        if matches!(
            case,
            ColdPolicyCase::PublishedClass
                | ColdPolicyCase::MissingClass
                | ColdPolicyCase::SubstitutedClass
        ) {
            // Every leg authenticates the same full World. Re-certify that cut below
            // so these cases reach the opening check with genuinely valid finality.
            let mut entries = proof.contexts[0].pool.world.entries.clone();
            for (index, context) in proof.contexts.iter().enumerate() {
                if index == 0 && matches!(case, ColdPolicyCase::MissingClass) {
                    continue;
                }
                let projection = &context.pool.governance;
                let governance = projection.current_public_revision();
                let capsule_padding = match (case, index) {
                    (ColdPolicyCase::SubstitutedClass, 1) => {
                        let substitute = match class {
                            PrivateSettlementCapsulePaddingV1::KiB4 => {
                                PrivateSettlementCapsulePaddingV1::KiB16
                            }
                            _ => PrivateSettlementCapsulePaddingV1::KiB4,
                        };
                        // Isolate the opening mismatch from the mask rejection case.
                        let policy =
                            iroha_data_model::privacy::PrivateSettlementPolicyV1::from_parameters(
                                &context.parameters,
                            )
                            .unwrap();
                        assert_ne!(substitute, class);
                        assert!(policy.current_limits.permits_padding(substitute));
                        substitute
                    }
                    _ => class,
                };
                entries.push(row(
                    "world.private_settlement_padding",
                    &PrivateSettlementPaddingKeyV1 {
                        pool: PrivateSettlementPoolKeyV1 {
                            route: projection.route,
                            pool_id: projection.pool_id,
                        },
                        revision: governance.lifecycle.governance_revision,
                    },
                    &PrivateSettlementPaddingRevisionV1 {
                        governance,
                        capsule_padding,
                    },
                ));
            }
            entries.sort_by(|a, b| {
                (&a.field_id, a.kind, a.key_hash).cmp(&(&b.field_id, b.kind, b.key_hash))
            });
            for member in &mut proof.contexts {
                member.pool.world.entries.clone_from(&entries);
            }
        }
        let mut original = request(&client, &proof, &intent);
        if let ColdPolicyCase::Retention(retention_offset) = case {
            let selected = &original.0;
            original = OneCallPrivateSettlementRequest::new(
                selected.intent.clone(),
                selected.terms.clone(),
                selected.schema,
                selected.minimum_context_time_ms,
                selected.endpoints.clone(),
                selected
                    .retention_height
                    .checked_add_signed(retention_offset)
                    .unwrap(),
                selected.max_carrier_bytes,
                selected.max_artifact_bytes,
                selected.max_total_artifact_bytes,
            )
            .unwrap();
        }
        let block = native.block_with_submitted_work(native.next_header());
        let finality =
            native.certify_with_world_root(block, proof.contexts[0].pool.world.root().unwrap());
        // Reopened artifacts have no fresh wallet opening. Exercise the
        // pre-cache class check independently on the very same certified cut.
        let verified = genesis.clone().verify(&finality).unwrap();
        for (index, (member, (_, policy))) in proof.contexts.iter().zip(&openings).enumerate() {
            let leg = &original.intent().legs[index];
            let selected = member
                .verify(
                    original.intent().network_id,
                    original.0.schema,
                    PrivateSettlementPoolKeyV1 {
                        route: leg.route,
                        pool_id: leg.pool_id,
                    },
                    &verified,
                )
                .unwrap();
            assert_eq!(
                policy.computed_policy_digest().unwrap(),
                selected.pool_cut().governance().audit_policy_digest
            );
            let checked = preparation::check_policy_class(&selected, policy);
            match (case, index) {
                (ColdPolicyCase::ExcludedClass, _)
                | (ColdPolicyCase::MissingClass, 0)
                | (ColdPolicyCase::SubstitutedClass, 1) => {
                    assert!(matches!(
                        checked,
                        Err(OneCallPrivateSettlementError::Binding)
                    ));
                }
                _ => assert_eq!(checked.unwrap(), class),
            }
        }
        let client = client
            .to_builder()
            .http_transport(Arc::new(FinalityTransport(finality)))
            .build()
            .unwrap();
        let root = tempfile::tempdir().unwrap();
        let source = Arc::new(Source {
            proof: Some(proof),
            reads: AtomicUsize::new(0),
        });
        let request_digest = original.0.digest;
        let wallet = Arc::new(RefusingWallet {
            openings,
            ..RefusingWallet::default()
        });
        let operation = OneCallPrivateSettlementOperation::with_source(
            client.account_client().unwrap(),
            original,
            Arc::new(FileWorkflowStorage::open_or_create(root.path().join("journals")).unwrap()),
            Arc::new(
                FilePrivateSettlementArtifacts::open(root.path().join("artifacts"), &[83; 32])
                    .unwrap(),
            ),
            source.clone(),
            wallet.clone(),
            genesis,
        )
        .unwrap();
        let Err(error) = operation
            .prepare(&PrivateSettlementRunOptions::default())
            .await
        else {
            panic!("selected policy must reject before any reservation");
        };
        // Read-only openings, sizing calls and reservations, in that order.
        let calls = [
            wallet.open.load(Ordering::SeqCst),
            wallet.preflight.load(Ordering::SeqCst),
            wallet.reserve.load(Ordering::SeqCst),
        ];
        match case {
            ColdPolicyCase::ExcludedClass => {
                assert!(
                    matches!(error, OneCallPrivateSettlementError::Binding),
                    "{error:?}"
                );
                assert_eq!(error.workflow_code(), WorkflowErrorCode::BindingMismatch);
                assert_eq!(calls, [1, 0, 0], "leg 0's read-only opening only");
            }
            ColdPolicyCase::MissingClass | ColdPolicyCase::SubstitutedClass => {
                assert!(
                    matches!(error, OneCallPrivateSettlementError::Finality(_)),
                    "{error:?}"
                );
                assert_eq!(error.workflow_code(), WorkflowErrorCode::ProofInvalid);
                let opened = if matches!(case, ColdPolicyCase::MissingClass) {
                    1
                } else {
                    2
                };
                assert_eq!(calls, [opened, 0, 0]);
            }
            ColdPolicyCase::PermittedClass | ColdPolicyCase::PublishedClass => {
                assert!(
                    matches!(error, OneCallPrivateSettlementError::Provider(_)),
                    "{error:?}"
                );
                assert_eq!(
                    calls,
                    [2, 1, 0],
                    "both openings pass; leg 0's sizing refuses"
                );
            }
            ColdPolicyCase::Retention(_) => {
                assert!(matches!(
                    error,
                    OneCallPrivateSettlementError::RetentionPolicy
                ));
                assert_eq!(error.workflow_code(), WorkflowErrorCode::InvalidInput);
                assert_eq!(wallet.open.load(Ordering::SeqCst), 0);
                assert_eq!(wallet.reserve.load(Ordering::SeqCst), 0);
            }
        }
        assert_eq!(wallet.reconcile.load(Ordering::SeqCst), 0);
        assert_eq!(crate::preparation::proof_starts(request_digest), 0);
        assert_eq!(source.reads.load(Ordering::SeqCst), 1);
        let journal = operation.handle.journal_snapshot().unwrap().unwrap();
        assert!(journal.steps.iter().all(|step| step.transaction.is_none()));
        assert!(
            std::fs::read_dir(root.path().join("artifacts"))
                .unwrap()
                .all(|entry| entry
                    .unwrap()
                    .path()
                    .extension()
                    .is_none_or(|extension| extension != "prepared"))
        );
    }
}

#[test]
fn ironwood_onecall_schema_policy_is_explicit_and_bound_before_sharing() {
    let client = client_with_base_url(&"http://context.invalid/".parse().unwrap());
    let (proof, intent) = context(&client);
    let original = request(&client, &proof, &intent);
    let anchor = original.0.schema;
    let digest = original.0.digest;
    let successor = Hash::new(b"independently qualified successor");
    let expanded = original
        .with_world_schemas(vec![successor, anchor])
        .unwrap();
    assert_ne!(expanded.0.digest, digest);
    assert!(expanded.0.schemas.contains(&anchor));
    assert!(expanded.0.schemas.contains(&successor));
    let shared = expanded.clone();
    assert!(expanded.with_world_schemas(vec![anchor]).is_err());
    assert!(shared.with_world_schemas(vec![successor]).is_err());
    assert_eq!(
        request(&client, &proof, &intent)
            .with_world_schemas(vec![anchor])
            .unwrap()
            .0
            .digest,
        digest
    );
}

#[test]
fn onecall_account_batch_binds_the_complete_plan_once_before_sharing() {
    use iroha_data_model::{
        asset::{AssetDefinitionId, AssetId},
        nexus::account_bridge::{
            PrivateSettlementAccountBatchV1, PrivateSettlementAccountRowV1,
            private_settlement_account_pools_v1,
        },
        prelude::Quantity,
    };
    let client = client_with_base_url(&"http://context.invalid/".parse().unwrap());
    let (proof, original) = context(&client);
    let asset = |seed: u8| {
        let mut bytes = [seed; 16];
        bytes[6] = 0x40 | (seed & 0x0f);
        bytes[8] = 0x80 | (seed & 0x3f);
        AssetDefinitionId::from_uuid_bytes(bytes).unwrap()
    };
    let assets = [asset(0x11), asset(0x22)];
    // The plan names the account cohort pools, so the intent's legs must use them.
    let mut intent = original.clone();
    let routes = intent.legs.iter().map(|leg| leg.route).collect::<Vec<_>>();
    let pools = private_settlement_account_pools_v1(intent.network_id, &routes, &assets).unwrap();
    for (leg, pool) in intent.material.legs.iter_mut().zip(pools) {
        leg.pool_id = pool;
    }
    let party = client.account().clone();
    let row = |ticket: u8, asset: &AssetDefinitionId, amount: u32| PrivateSettlementAccountRowV1 {
        ticket: [ticket; 32],
        bucket: AssetId::new(asset.clone(), party.clone()),
        atomic_scale: 0,
        quantity: Quantity::from(amount),
    };
    let plan = PrivateSettlementAccountBatchV1 {
        network_id: intent.network_id,
        debits: vec![row(1, &assets[0], 700), row(2, &assets[1], 800)],
        credits: vec![row(3, &assets[1], 800), row(4, &assets[0], 700)],
    };

    let plain = request(&client, &proof, &intent);
    let bound = request(&client, &proof, &intent)
        .with_account_batch(plan.clone())
        .expect("a balanced plan over the cohort pools");
    assert_eq!(bound.0.account_batch.as_ref(), Some(&plan));
    assert_ne!(bound.0.exact_schema_digest, plain.0.exact_schema_digest);
    assert_ne!(bound.0.digest, plain.0.digest);
    assert_eq!(
        bound.0.schemas, plain.0.schemas,
        "the schema family is kept"
    );
    assert_eq!(bound.plan().request_context_digest, bound.0.digest);
    assert_eq!(
        request(&client, &proof, &intent)
            .with_account_batch(plan.clone())
            .unwrap()
            .0
            .digest,
        bound.0.digest,
        "the binding is deterministic"
    );
    let mut other_amounts = plan.clone();
    other_amounts.debits[0].quantity = Quantity::from(701_u32);
    other_amounts.credits[1].quantity = Quantity::from(701_u32);
    assert_ne!(
        request(&client, &proof, &intent)
            .with_account_batch(other_amounts)
            .unwrap()
            .0
            .digest,
        bound.0.digest,
        "every amount is bound"
    );

    let refused = |plan: PrivateSettlementAccountBatchV1| {
        request(&client, &proof, &intent)
            .with_account_batch(plan)
            .is_err()
    };
    let mut foreign = plan.clone();
    foreign.network_id = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"another settlement network")),
    );
    assert!(refused(foreign), "another network");
    let mut unbalanced = plan.clone();
    unbalanced.credits[0].quantity = Quantity::from(801_u32);
    assert!(refused(unbalanced), "an unbalanced plan");
    assert!(
        request(&client, &proof, &original)
            .with_account_batch(plan.clone())
            .is_err(),
        "pools outside the plan's cohort"
    );
    let shared = request(&client, &proof, &intent);
    let _holder = shared.clone();
    assert!(
        shared.with_account_batch(plan.clone()).is_err(),
        "a shared request"
    );
    assert!(
        bound.with_account_batch(plan).is_err(),
        "a second plan on the same request"
    );
}

#[test]
fn ironwood_exact_schema_resumes_original_digest_independently_of_policy_setter_order() {
    let client = client_with_base_url(&"http://context.invalid/".parse().unwrap());
    let (proof, intent) = context(&client);
    let original = request(&client, &proof, &intent);
    let anchor = original.0.schema;
    let old_sdk_digest = original.0.exact_schema_digest;
    let successor = Hash::new(b"qualified second schema");
    let third = Hash::new(b"qualified third schema");
    let direct = original
        .with_world_schemas(vec![anchor, successor])
        .unwrap();
    let direct_digest = direct.0.digest;
    let reordered = request(&client, &proof, &intent)
        .with_world_schemas(vec![anchor, third])
        .unwrap()
        .with_world_schemas(vec![successor, anchor, successor])
        .unwrap();
    assert_eq!(direct_digest, reordered.0.digest);
    assert_ne!(direct_digest, old_sdk_digest);
    for reset in [direct, reordered] {
        let reset = reset.with_world_schemas(vec![anchor]).unwrap();
        assert_eq!(
            reset.0.digest, old_sdk_digest,
            "exact pins resume pre-family journals"
        );
        assert_eq!(reset.plan().request_context_digest, old_sdk_digest);
    }
}

/// CX1az Q2: the exact request digest and the expanded schema-set digest have distinct
/// domains. Each is pinned against an independently assembled preimage: the exact digest under
/// the unchanged request domain, and the expanded digest under its own domain over the sorted,
/// deduplicated family. The expanded digest differs from the same preimage under the request
/// domain.
#[test]
fn ironwood_expanded_schema_family_digest_has_its_own_domain() {
    let client = client_with_base_url(&"http://context.invalid/".parse().unwrap());
    let (proof, intent) = context(&client);
    let original = request(&client, &proof, &intent);
    let anchor = original.0.schema;
    let business = original
        .0
        .terms
        .iter()
        .map(|t| {
            let memo: Digest32 = *Hash::new(
                [
                    b"iroha:private-settlement:business-memo:v1\0".as_slice(),
                    t.memo.as_slice(),
                ]
                .concat(),
            )
            .as_ref();
            (
                t.asset.clone(),
                t.payer.clone(),
                t.recipient.clone(),
                t.amount,
                t.reimbursement,
                memo,
            )
        })
        .collect::<Vec<_>>();
    let encoded = norito::encode_canonical(&(
        original.0.intent.clone(),
        business,
        anchor,
        original.0.minimum_context_time_ms,
        original.0.retention_height,
    ))
    .unwrap();
    let exact: Digest32 = *Hash::new(
        [
            b"iroha:private-settlement:one-call-request:v1\0".as_slice(),
            encoded.as_slice(),
        ]
        .concat(),
    )
    .as_ref();
    assert_eq!(original.0.exact_schema_digest, exact);
    assert_eq!(
        request(&client, &proof, &intent)
            .with_world_schemas(vec![anchor])
            .unwrap()
            .0
            .digest,
        exact
    );

    let successor = Hash::new(b"qualified successor schema");
    let expanded = request(&client, &proof, &intent)
        .with_world_schemas(vec![successor, anchor, successor])
        .unwrap();
    let mut family = vec![anchor, successor];
    family.sort_unstable();
    assert_eq!(expanded.0.schemas, family);
    let encoded = norito::encode_canonical(&(exact, family)).unwrap();
    let schema_set: Digest32 = *Hash::new(
        [
            b"iroha:private-settlement:one-call-request-schema-set:v1\0".as_slice(),
            encoded.as_slice(),
        ]
        .concat(),
    )
    .as_ref();
    assert_eq!(expanded.0.digest, schema_set);
    let shared_domain: Digest32 = *Hash::new(
        [
            b"iroha:private-settlement:one-call-request:v1\0".as_slice(),
            encoded.as_slice(),
        ]
        .concat(),
    )
    .as_ref();
    assert_ne!(expanded.0.digest, shared_domain);
}

#[tokio::test(flavor = "current_thread")]
async fn ironwood_onecall_default_native_family_accepts_successor_cut_through_preparation_driver() {
    let family = iroha_data_model::sumeragi_finality::native_world_schema_family_v1();
    // The portable family is sorted by hash, not activation order. Exercise both
    // directions so this includes baseline requests reading the successor cut.
    for (anchor, successor) in family
        .windows(2)
        .flat_map(|pair| [(pair[0], pair[1]), (pair[1], pair[0])])
    {
        for exact in [false, true] {
            let mut native = NativeFinalityFixture::start("ironwood-onecall-schema-transition");
            let mut builder =
                client_with_base_url(&"http://context.invalid/".parse().unwrap()).to_builder();
            builder.network_id = native.network_id();
            builder.chain = native.chain_id().parse().unwrap();
            let client = builder.build().unwrap();
            let (mut proof, intent) = context(&client);
            for context in &mut proof.contexts {
                context.pool.world.schema_hash = anchor;
            }
            let request = request(&client, &proof, &intent);
            assert_eq!(request.0.schemas, family);
            let old_sdk_digest = request.0.exact_schema_digest;
            let request = if exact {
                let pinned = request.with_world_schemas(vec![anchor]).unwrap();
                assert_eq!(pinned.0.digest, old_sdk_digest);
                assert_eq!(pinned.plan().request_context_digest, old_sdk_digest);
                pinned
            } else {
                assert_ne!(request.0.digest, old_sdk_digest);
                request
            };
            for context in &mut proof.contexts {
                context.pool.world.schema_hash = successor;
            }
            let verifier = native.verifier();
            let block = native.block_with_submitted_work(native.next_header());
            let finality =
                native.certify_with_world_root(block, proof.contexts[0].pool.world.root().unwrap());
            let client = client
                .to_builder()
                .http_transport(Arc::new(FinalityTransport(finality)))
                .build()
                .unwrap();
            let root = tempfile::tempdir().unwrap();
            let wallet = Arc::new(RefusingWallet::default());
            let operation = OneCallPrivateSettlementOperation::with_source(
                client.account_client().unwrap(),
                request,
                Arc::new(
                    FileWorkflowStorage::open_or_create(root.path().join("journals")).unwrap(),
                ),
                Arc::new(
                    FilePrivateSettlementArtifacts::open(&root.path().join("artifacts"), &[29; 32])
                        .unwrap(),
                ),
                Arc::new(Source {
                    proof: Some(proof),
                    reads: AtomicUsize::new(0),
                }),
                wallet.clone(),
                verifier,
            )
            .unwrap();
            let result = operation.run(&PrivateSettlementRunOptions::default()).await;
            assert!(
                result.is_err(),
                "fixture deliberately refuses at the wallet"
            );
            assert_eq!(
                wallet.open.load(Ordering::SeqCst),
                usize::from(!exact),
                "only the default qualified family reaches the wallet through PreparationDriver"
            );
        }
    }
}
