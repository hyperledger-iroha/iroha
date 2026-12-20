//! One-call withdrawal of never-bound staged originals after a deterministic preflight refusal
//! (CX1aw section 2, CX1ax, CX1ay), over the real file wallet behind the counting wallet: both
//! causes and their precedence, a lost acknowledgement and an interrupted publication, exact
//! markers of another request, competing reservations in both orders, restaging, and every
//! precondition the operation checks before the wallet is called: the proof lease, the
//! journal, the durable selected context and the prepared-artifact slots.

use super::*;
use crate::{
    FilePrivateSettlementArtifacts, PrivateSettlementContextSource,
    PrivateSettlementWithdrawalReceipt, artifacts::ArtifactKey,
};
use iroha::workflow::{
    FileWorkflowStorage, RoundInputV1, WorkflowFuture, WorkflowId, WorkflowRunnerLease,
    WorkflowStorage, domain_digest, record_digest,
};
use iroha_data_model::nexus::PrivateSettlementContextRequestV1;
use iroha_fs::PublishMode;

// Both legs of the harness's intent as the file wallet records them.
fn leg_states(harness: &Harness) -> [&'static str; 2] {
    let reservations = open_wallet(harness.path.path())
        .load()
        .unwrap()
        .0
        .inputs
        .reservations;
    core::array::from_fn(|ordinal| {
        let id = crate::wallet_store::reservation_id(
            harness.request.intent(),
            u8::try_from(ordinal).unwrap(),
        )
        .unwrap();
        let leg = reservations
            .iter()
            .find(|reservation| reservation.id == id)
            .expect("both originals stay recorded");
        match (
            leg.pending.is_some(),
            leg.round,
            leg.input_ids.is_empty(),
            leg.completion,
        ) {
            (true, None, false, None) => "staged",
            (true, Some(_), false, None) => "bound",
            (false, None, true, Some(Completion::Withdrawn(_))) => "withdrawn",
            _ => "other",
        }
    })
}

fn excluded_class_harness(label: &str) -> Harness {
    use PrivateSettlementCapsulePaddingV1::{KiB16, KiB64};
    let ed25519 = || ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519);
    Harness::with_excluded_class(label, [(ed25519(), KiB16), (ed25519(), KiB64)], Some(KiB64))
}

fn ml_dsa_payer() -> ApsSettlementAccountsV1 {
    ApsSettlementAccountsV1::with_algorithms([
        Algorithm::MlDsa,
        Algorithm::Ed25519,
        Algorithm::Ed25519,
    ])
}

fn lease_id(round: Digest32) -> WorkflowId {
    WorkflowId::from_bytes(domain_digest(
        b"iroha:private-settlement:proof-worker:v1\0",
        &[&round],
    ))
}

// The round's proof lease, as a concurrent preparation of the same request would take it.
fn try_proof_lease(harness: &Harness, round: Digest32) -> Option<Box<dyn WorkflowRunnerLease>> {
    FileWorkflowStorage::open_or_create(harness.path.path().join("journal"))
        .unwrap()
        .acquire_runner(&lease_id(round))
        .ok()
}

fn is_withdrawn(error: &OneCallPrivateSettlementError) -> bool {
    matches!(
        error,
        OneCallPrivateSettlementError::WalletCustody(
            PrivateSettlementWalletStorageError::Withdrawn
        )
    )
}

/// A context source that counts every fetch: a withdrawal never fetches a replacement.
struct CountingSource {
    proof: Option<PrivateSettlementContextsProofV1>,
    reads: Arc<AtomicUsize>,
}

impl PrivateSettlementContextSource for CountingSource {
    fn fetch(
        &self,
        _height: u64,
        _selectors: PrivateSettlementContextRequestV1,
    ) -> WorkflowFuture<
        '_,
        std::result::Result<PrivateSettlementContextsProofV1, OneCallPrivateSettlementError>,
    > {
        Box::pin(async move {
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.proof.clone().ok_or_else(|| {
                OneCallPrivateSettlementError::Provider(eyre::eyre!("no context is served"))
            })
        })
    }
}

// An operation over the harness's journal, artifacts and ledger for `request`, with a counting
// source that serves `proof` (or fails).
fn operation_for(
    harness: &Harness,
    request: &OneCallPrivateSettlementRequest,
    wallet: Arc<CountingWallet>,
    proof: Option<PrivateSettlementContextsProofV1>,
) -> (OneCallPrivateSettlementOperation, Arc<AtomicUsize>) {
    let reads = Arc::new(AtomicUsize::new(0));
    let operation = OneCallPrivateSettlementOperation::with_source(
        harness.client.account_client().unwrap(),
        request.clone(),
        Arc::new(FileWorkflowStorage::open_or_create(harness.path.path().join("journal")).unwrap()),
        Arc::new(artifact_store(harness)),
        Arc::new(CountingSource {
            proof,
            reads: Arc::clone(&reads),
        }),
        wallet,
        harness.genesis.clone(),
    )
    .unwrap();
    (operation, reads)
}

fn counted_operation(
    harness: &Harness,
    wallet: Arc<CountingWallet>,
) -> (OneCallPrivateSettlementOperation, Arc<AtomicUsize>) {
    operation_for(
        harness,
        &harness.request,
        wallet,
        Some(harness.contexts.clone()),
    )
}

fn artifact_store(harness: &Harness) -> FilePrivateSettlementArtifacts {
    FilePrivateSettlementArtifacts::open(harness.path.path().join("artifacts"), &[47; 32]).unwrap()
}

// The same intent and terms under a distinct request identity: the digest also binds the
// minimum context time, which the selected cut still meets.
fn second_request(harness: &Harness) -> OneCallPrivateSettlementRequest {
    let original = &harness.request.0;
    let request = OneCallPrivateSettlementRequest::new(
        original.intent.clone(),
        original.terms.clone(),
        original.schema,
        original.minimum_context_time_ms + 1,
        original.endpoints.clone(),
        original.retention_height,
        original.max_carrier_bytes,
        original.max_artifact_bytes,
        original.max_total_artifact_bytes,
    )
    .unwrap();
    assert_eq!(request.intent(), harness.request.intent());
    assert_ne!(request.0.digest, original.digest);
    request
}

fn context_key(harness: &Harness, round: Digest32) -> ArtifactKey {
    ArtifactKey {
        request: harness.request.0.digest,
        round,
        ordinal: 0,
    }
}

fn context_path(harness: &Harness, round: Digest32) -> std::path::PathBuf {
    harness
        .path
        .path()
        .join("artifacts")
        .join(format!("{}.contexts", hex::encode(round)))
}

fn sibling_path(harness: &Harness, round: Digest32, ordinal: u8) -> std::path::PathBuf {
    harness
        .path
        .path()
        .join("artifacts")
        .join(format!("{}-{ordinal:03}.prepared", hex::encode(round)))
}

// Add a row of another intent with its own input to the wallet; returns its id and canonical
// contents.
fn add_unrelated_row(harness: &Harness) -> (Digest32, Vec<u8>) {
    let wallet = open_wallet(harness.path.path());
    let row = crate::wallet_store::tests::opaque_row(&wallet, 0x05);
    let id = row.id;
    let contents = norito::encode_canonical(&row).unwrap();
    let lock = wallet.writer().unwrap();
    let (mut state, exists) = wallet.load().unwrap();
    state.inputs.reservations.push(row);
    state.inputs.reservations.sort_by_key(|row| row.id);
    wallet.publish(&lock, exists, &state).unwrap();
    (id, contents)
}

fn row_contents(harness: &Harness, id: Digest32) -> Vec<u8> {
    let state = open_wallet(harness.path.path()).load().unwrap().0;
    let row = state
        .inputs
        .reservations
        .iter()
        .find(|row| row.id == id)
        .expect("the unrelated row stays recorded");
    norito::encode_canonical(row).unwrap()
}

// Leg 0's inputs authorized for another intent with the same legs.
fn same_inputs_for_another_intent(
    harness: &mut Harness,
) -> (
    PrivateSettlementProofIntentV1,
    PrivateSettlementRestrictedOpening,
    AtomicPrivateSettlementAuthorizedWalletLegV1,
) {
    let intent = harness.request.intent();
    let changed = PrivateSettlementProofIntentV1::new(
        intent.network_id,
        intent.authority_context_height + 1,
        intent.expiry_height,
        intent.sponsor().clone(),
        intent.sponsor_policy().expect("bound sponsor").cloned(),
        intent.public_fee_intent.clone(),
        intent.reimbursement_terms_commitment,
        intent.reimbursement_leg_ordinal,
        intent.legs.clone(),
    )
    .unwrap();
    let original = &mut harness.originals[0];
    let authorized = test_fixture::authorize_original(&changed, 0, original);
    let opening = PrivateSettlementRestrictedOpening {
        governance: original.pool_governance.clone(),
        policy: original.sidecar.policy.clone(),
    };
    (changed, opening, authorized)
}

fn assert_receipt(
    receipt: &PrivateSettlementWithdrawalReceipt,
    cause: PrivateSettlementPreflightRefusalCause,
    leg: u8,
    class: PrivateSettlementCapsulePaddingV1,
    round: Digest32,
) {
    let decision = receipt.decision();
    assert_eq!(
        (
            decision.cause(),
            decision.failing_ordinal(),
            decision.class(),
            receipt.round()
        ),
        (cause, leg, class, round)
    );
    assert_ne!(receipt.disposition(), [0; 32]);
}

/// Group A (excluded class), B' and E. Before any refusal nothing is journaled and nothing is
/// withdrawn. After the first pass refused leg 1's excluded class, a withdrawal stopped before
/// the wallet publishes changes nothing, and the retry withdraws both never-bound legs: it calls
/// the wallet once (no opening, sizing, reservation or proof through the trait), fetches no
/// context, and leaves the journal, the artifacts and an unrelated row unchanged. The intent can
/// then be neither staged, opened, sized, reserved nor prepared again, its released input can be
/// staged by another intent, and an exact repeat returns the same receipt without publishing.
#[tokio::test(flavor = "current_thread")]
async fn excluded_class_refusal_withdraws_the_never_bound_staged_intent() {
    use PrivateSettlementCapsulePaddingV1::KiB64;
    let mut harness = excluded_class_harness("withdraw-excluded-class");
    let (unrelated, unrelated_contents) = add_unrelated_row(&harness);
    let wallet = harness.wallet();
    let (operation, reads) = counted_operation(&harness, wallet.clone());
    let error = operation
        .withdraw_refused(&Harness::options())
        .await
        .expect_err("no refusal has been journaled");
    assert!(
        matches!(error, OneCallPrivateSettlementError::Binding),
        "{error:?}"
    );
    assert_eq!(wallet.withdrawals.load(Ordering::SeqCst), 0);
    let error = operation
        .prepare(&Harness::options())
        .await
        .expect_err("leg 1's class is excluded");
    assert!(
        matches!(error, OneCallPrivateSettlementError::Binding),
        "{error:?}"
    );
    assert_eq!(leg_states(&harness), ["staged", "staged"]);
    let (changed, opening, authorized) = same_inputs_for_another_intent(&mut harness);
    assert!(matches!(
        wallet.inner.stage_authorized(
            &changed,
            0,
            &harness.request.0.terms[0],
            PrivateSettlementRestrictedOpening {
                governance: opening.governance.clone(),
                policy: opening.policy.clone(),
            },
            authorized,
        ),
        Err(PrivateSettlementWalletStorageError::InputReserved)
    ));
    let journal = operation.handle.journal_snapshot().unwrap().unwrap();
    let names = harness.artifact_names();
    let files = harness.wallet_files();
    let counts = wallet.counts();
    let fetched = reads.load(Ordering::SeqCst);

    wallet.interrupt_withdrawal.store(true, Ordering::SeqCst);
    let error = operation
        .withdraw_refused(&Harness::options())
        .await
        .expect_err("the wallet stops before it publishes");
    assert!(
        matches!(error, OneCallPrivateSettlementError::Capacity),
        "{error:?}"
    );
    assert_eq!(harness.wallet_files(), files);

    let receipt = operation
        .withdraw_refused(&Harness::options())
        .await
        .expect("the retry withdraws the refused intent");
    let round = round_of(&operation);
    assert_receipt(
        &receipt,
        PrivateSettlementPreflightRefusalCause::ExcludedClass,
        1,
        KiB64,
        round,
    );
    assert_eq!(wallet.withdrawals.load(Ordering::SeqCst), 2);
    assert_eq!(wallet.counts(), counts, "no opening, sizing or reservation");
    assert_eq!(wallet.reconciles.load(Ordering::SeqCst), 0);
    assert_eq!(reads.load(Ordering::SeqCst), fetched, "no context fetched");
    assert_eq!(proof_starts(harness.request.0.digest), 0);
    assert_eq!(leg_states(&harness), ["withdrawn", "withdrawn"]);
    assert_eq!(
        operation.handle.journal_snapshot().unwrap().unwrap(),
        journal
    );
    assert_eq!(harness.artifact_names(), names);
    assert_eq!(row_contents(&harness, unrelated), unrelated_contents);

    // Exact repeat: the same receipt, nothing published.
    let files = harness.wallet_files();
    assert_eq!(
        operation
            .withdraw_refused(&Harness::options())
            .await
            .unwrap(),
        receipt
    );
    assert_eq!(harness.wallet_files(), files);
    // The intent is retired in this wallet.
    let error = operation
        .prepare(&Harness::options())
        .await
        .expect_err("the withdrawn intent cannot be prepared");
    assert!(is_withdrawn(&error), "{error:?}");
    let intent = harness.request.intent();
    let terms = &harness.request.0.terms[0];
    assert!(matches!(
        wallet.inner.policy(intent, 0, terms),
        Err(PrivateSettlementWalletStorageError::Withdrawn)
    ));
    assert!(matches!(
        wallet.inner.preflight([0x5A; 32], intent, 0, terms),
        Err(PrivateSettlementWalletStorageError::Withdrawn)
    ));
    assert!(matches!(
        wallet.inner.reserve([0x5A; 32], intent, 0, terms),
        Err(PrivateSettlementWalletStorageError::Withdrawn)
    ));
    let original = &mut harness.originals[0];
    let again = test_fixture::authorize_original(harness.request.intent(), 0, original);
    assert!(matches!(
        wallet.inner.stage_authorized(
            harness.request.intent(),
            0,
            &harness.request.0.terms[0],
            PrivateSettlementRestrictedOpening {
                governance: original.pool_governance.clone(),
                policy: original.sidecar.policy.clone(),
            },
            again,
        ),
        Err(PrivateSettlementWalletStorageError::Withdrawn)
    ));
    assert_eq!(harness.wallet_files(), files);
    // The released input may be staged by another, explicitly authorized intent.
    let (changed, opening, authorized) = same_inputs_for_another_intent(&mut harness);
    wallet
        .inner
        .stage_authorized(
            &changed,
            0,
            &harness.request.0.terms[0],
            opening,
            authorized,
        )
        .unwrap();
    assert_eq!(leg_states(&harness), ["withdrawn", "withdrawn"]);
    assert_eq!(row_contents(&harness, unrelated), unrelated_contents);
}

/// Group A (capsule fit). Leg 1's exact authorization does not fit the 16 KiB class its policy
/// fixes; the wallet recomputes that length from its own authorization. The receipt's Debug
/// output carries no byte count.
#[tokio::test(flavor = "current_thread")]
async fn capsule_fit_refusal_withdraws_the_never_bound_staged_intent() {
    use PrivateSettlementCapsulePaddingV1::KiB16;
    let harness = Harness::new(
        "withdraw-capsule-fit",
        [
            (
                ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519),
                KiB16,
            ),
            (ml_dsa_payer(), KiB16),
        ],
    );
    let sized = harness.sized();
    let wallet = harness.wallet();
    let operation = harness.operation(wallet.clone());
    let error = operation
        .prepare(&Harness::options())
        .await
        .expect_err("leg 1 does not fit its policy's class");
    assert!(
        matches!(
            error,
            OneCallPrivateSettlementError::Preparation(
                AtomicPrivateSettlementPreparationErrorV1::CapsuleFit(_)
            )
        ),
        "{error:?}"
    );
    let journal = operation.handle.journal_snapshot().unwrap().unwrap();
    let names = harness.artifact_names();
    let counts = wallet.counts();
    let receipt = operation
        .withdraw_refused(&Harness::options())
        .await
        .expect("the fit refusal is re-established");
    assert_receipt(
        &receipt,
        PrivateSettlementPreflightRefusalCause::CapsuleFit,
        1,
        KiB16,
        round_of(&operation),
    );
    assert!(!format!("{receipt:?}").contains(&sized[1].plaintext_bytes.to_string()));
    assert_eq!(wallet.counts(), counts);
    assert_eq!(wallet.withdrawals.load(Ordering::SeqCst), 1);
    assert_eq!(proof_starts(harness.request.0.digest), 0);
    assert_eq!(leg_states(&harness), ["withdrawn", "withdrawn"]);
    assert_eq!(
        operation.handle.journal_snapshot().unwrap().unwrap(),
        journal
    );
    assert_eq!(harness.artifact_names(), names);
}

/// CX1ay section 6: every mask is checked before any fit. Leg 0 does not fit its 16 KiB class
/// and leg 1's class is excluded; the first pass and the withdrawal both name leg 1's excluded
/// class.
#[tokio::test(flavor = "current_thread")]
async fn an_excluded_later_class_precedes_an_earlier_oversize_leg() {
    use PrivateSettlementCapsulePaddingV1::{KiB16, KiB64};
    let harness = Harness::with_excluded_class(
        "withdraw-precedence",
        [
            (ml_dsa_payer(), KiB16),
            (
                ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519),
                KiB64,
            ),
        ],
        Some(KiB64),
    );
    let sized = harness.sized();
    assert!(sized[0].plaintext_bytes > private_settlement_capsule_plaintext_capacity_v1(KiB16));
    let wallet = harness.wallet();
    let operation = harness.operation(wallet.clone());
    let error = operation
        .prepare(&Harness::options())
        .await
        .expect_err("leg 1's class is excluded");
    assert!(
        matches!(error, OneCallPrivateSettlementError::Binding),
        "{error:?}"
    );
    let receipt = operation
        .withdraw_refused(&Harness::options())
        .await
        .expect("the mask refusal is re-established");
    assert_receipt(
        &receipt,
        PrivateSettlementPreflightRefusalCause::ExcludedClass,
        1,
        KiB64,
        round_of(&operation),
    );
    assert_eq!(leg_states(&harness), ["withdrawn", "withdrawn"]);
}

/// Group B. The wallet replaces its index, but the acknowledgement is lost. A fresh operation
/// handle, which saved nothing, returns the same receipt and leaves the replaced index
/// byte-identical. If instead only the native staging file of that replacement survived, a
/// fresh handle reconciles it and ends in the same receipt.
#[tokio::test(flavor = "current_thread")]
async fn a_lost_acknowledgement_returns_the_same_receipt_on_a_fresh_handle() {
    let harness = excluded_class_harness("withdraw-lost-acknowledgement");
    let wallet = harness.wallet();
    let operation = harness.operation(wallet.clone());
    operation
        .prepare(&Harness::options())
        .await
        .expect_err("leg 1's class is excluded");
    let staged = harness.wallet_index();
    wallet.lose_acknowledgement.store(true, Ordering::SeqCst);
    let error = operation
        .withdraw_refused(&Harness::options())
        .await
        .expect_err("the acknowledgement is lost");
    assert!(
        matches!(error, OneCallPrivateSettlementError::Capacity),
        "{error:?}"
    );
    let lost = wallet.lost.lock().unwrap().take().unwrap();
    let replaced = harness.wallet_index();
    assert_ne!(replaced, staged);
    assert_eq!(leg_states(&harness), ["withdrawn", "withdrawn"]);
    drop(operation);

    let fresh = harness.wallet();
    let receipt = harness
        .operation(fresh.clone())
        .withdraw_refused(&Harness::options())
        .await
        .expect("the replay returns the receipt");
    assert_eq!(receipt, lost);
    assert_eq!(
        harness.wallet_index(),
        replaced,
        "a replay publishes nothing"
    );
    assert_eq!(fresh.withdrawals.load(Ordering::SeqCst), 1);

    // Only the staging file of the replacement survived.
    let custody = open_wallet(harness.path.path());
    custody
        .directory
        .write_atomic(STATE_NAME, &staged, PublishMode::Replace)
        .unwrap();
    custody
        .directory
        .write_atomic(".iroha-fs-713-0.tmp", &replaced, PublishMode::CreateNew)
        .unwrap();
    assert_eq!(leg_states(&harness), ["staged", "staged"]);
    let receipt = harness
        .operation(harness.wallet())
        .withdraw_refused(&Harness::options())
        .await
        .expect("the retry ends in the same disposition");
    assert_eq!(receipt, lost);
    assert!(
        !harness
            .path
            .path()
            .join("wallet")
            .join(".iroha-fs-713-0.tmp")
            .exists()
    );
    assert_eq!(leg_states(&harness), ["withdrawn", "withdrawn"]);
}

/// Group C. A second request with the same intent and a distinct request identity refuses and
/// withdraws first. This request's withdrawal then finds that request's complete markers: it
/// returns `Withdrawn` and publishes nothing, while the second request still replays its own
/// receipt.
#[tokio::test(flavor = "current_thread")]
async fn another_requests_markers_replay_only_for_that_request() {
    let harness = excluded_class_harness("withdraw-other-request");
    let wallet = harness.wallet();
    let operation = harness.operation(wallet.clone());
    operation
        .prepare(&Harness::options())
        .await
        .expect_err("leg 1's class is excluded");
    let second = second_request(&harness);
    let (other, _) = operation_for(
        &harness,
        &second,
        wallet.clone(),
        Some(harness.contexts.clone()),
    );
    other
        .prepare(&Harness::options())
        .await
        .expect_err("the second request is refused alike");
    let theirs = other
        .withdraw_refused(&Harness::options())
        .await
        .expect("the second request withdraws");
    assert_eq!(theirs.round(), round_of(&other));
    assert_ne!(theirs.round(), round_of(&operation));
    let files = harness.wallet_files();
    let error = operation
        .withdraw_refused(&Harness::options())
        .await
        .expect_err("the markers are the second request's");
    assert!(is_withdrawn(&error), "{error:?}");
    assert_eq!(harness.wallet_files(), files);
    assert_eq!(
        other.withdraw_refused(&Harness::options()).await.unwrap(),
        theirs
    );
    assert_eq!(harness.wallet_files(), files);
}

/// Group F, first order. A competing request reserves leg 0 for its own round before the
/// withdrawal: leg 0 is bound, so the withdrawal publishes nothing, also after a restart.
#[tokio::test(flavor = "current_thread")]
async fn a_sibling_bound_by_a_competing_request_preserves_all_custody() {
    let harness = excluded_class_harness("withdraw-bound-sibling");
    let wallet = harness.wallet();
    let operation = harness.operation(wallet.clone());
    operation
        .prepare(&Harness::options())
        .await
        .expect_err("leg 1's class is excluded");
    let second = second_request(&harness);
    let (other, _) = operation_for(&harness, &second, wallet.clone(), None);
    let competing = round_identity(&other.id(), 0);
    assert_ne!(competing, round_of(&operation));
    drop(
        wallet
            .inner
            .reserve_or_reopen(
                competing,
                harness.request.intent(),
                0,
                &harness.request.0.terms[0],
            )
            .unwrap(),
    );
    assert_eq!(leg_states(&harness), ["bound", "staged"]);
    let files = harness.wallet_files();
    for (case, wallet) in [("live", wallet), ("restarted", harness.wallet())] {
        let error = harness
            .operation(wallet.clone())
            .withdraw_refused(&Harness::options())
            .await
            .expect_err("a bound leg is never withdrawn");
        assert!(
            matches!(
                error,
                OneCallPrivateSettlementError::WalletCustody(
                    PrivateSettlementWalletStorageError::Binding
                )
            ),
            "{case}: {error:?}"
        );
        assert_eq!(harness.wallet_files(), files, "{case}");
        assert_eq!(leg_states(&harness), ["bound", "staged"], "{case}");
    }
}

/// Group F, second order, and the fences. While another runner holds the round's proof lease
/// the wallet is not called; while another writer holds the custody lock the wallet refuses
/// without change. Once both are free the withdrawal completes, and the competing request's
/// later reservation finds the marker.
#[tokio::test(flavor = "current_thread")]
async fn proof_lease_and_custody_lock_fence_the_withdrawal() {
    let harness = excluded_class_harness("withdraw-fences");
    let wallet = harness.wallet();
    let operation = harness.operation(wallet.clone());
    operation
        .prepare(&Harness::options())
        .await
        .expect_err("leg 1's class is excluded");
    let files = harness.wallet_files();
    let round = round_of(&operation);

    let lease = try_proof_lease(&harness, round).unwrap();
    let error = operation
        .withdraw_refused(&Harness::options())
        .await
        .expect_err("another runner holds the round's proof lease");
    assert!(
        matches!(error, OneCallPrivateSettlementError::Provider(_)),
        "{error:?}"
    );
    assert_eq!(wallet.withdrawals.load(Ordering::SeqCst), 0);
    drop(lease);

    let custody = open_wallet(harness.path.path());
    let lock = custody.writer().unwrap();
    let error = operation
        .withdraw_refused(&Harness::options())
        .await
        .expect_err("another writer holds the custody lock");
    assert!(
        matches!(
            error,
            OneCallPrivateSettlementError::WalletCustody(PrivateSettlementWalletStorageError::Busy)
        ),
        "{error:?}"
    );
    assert_eq!(wallet.withdrawals.load(Ordering::SeqCst), 1);
    assert_eq!(harness.wallet_files(), files);
    drop(lock);

    operation
        .withdraw_refused(&Harness::options())
        .await
        .expect("both fences are free");
    assert_eq!(leg_states(&harness), ["withdrawn", "withdrawn"]);
    let second = second_request(&harness);
    let (other, _) = operation_for(&harness, &second, wallet.clone(), None);
    let Err(error) = wallet.inner.reserve_or_reopen(
        round_identity(&other.id(), 0),
        harness.request.intent(),
        0,
        &harness.request.0.terms[0],
    ) else {
        panic!("the withdrawn intent cannot be reserved");
    };
    assert!(is_withdrawn(&error), "{error:?}");
}

/// CX1ay section 1: the native worker keeps the round's proof lease until it exits, also when
/// the caller stops waiting. The wallet call is held; the awaiting future is dropped; the lease
/// stays held until the worker finishes, and the completed withdrawal then replays.
#[tokio::test(flavor = "current_thread")]
async fn the_proof_lease_outlives_a_cancelled_caller_until_the_worker_exits() {
    let harness = excluded_class_harness("withdraw-cancelled-caller");
    let wallet = harness.wallet();
    let operation = harness.operation(wallet.clone());
    operation
        .prepare(&Harness::options())
        .await
        .expect_err("leg 1's class is excluded");
    let round = round_of(&operation);
    let (release, hold) = std::sync::mpsc::channel();
    *wallet.hold_withdrawal.lock().unwrap() = Some(hold);
    let options = Harness::options();
    let finished = {
        let attempt = operation.withdraw_refused(&options);
        tokio::pin!(attempt);
        loop {
            tokio::select! {
                result = &mut attempt => break Some(result),
                () = tokio::time::sleep(Duration::from_millis(5)) => {
                    if wallet.withdrawal_entered.load(Ordering::SeqCst) {
                        break None;
                    }
                }
            }
        }
    };
    assert!(finished.is_none(), "the caller stopped waiting");
    assert!(
        try_proof_lease(&harness, round).is_none(),
        "the worker still holds the lease"
    );
    release.send(()).unwrap();
    let mut lease = None;
    for _ in 0..2_000 {
        lease = try_proof_lease(&harness, round);
        if lease.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    drop(lease.expect("the worker exits and releases the lease"));
    assert_eq!(leg_states(&harness), ["withdrawn", "withdrawn"]);
    let files = harness.wallet_files();
    let receipt = harness
        .operation(harness.wallet())
        .withdraw_refused(&Harness::options())
        .await
        .expect("the completed withdrawal replays");
    assert_eq!(receipt.round(), round);
    assert_eq!(harness.wallet_files(), files);
}

/// Group G, M3. A provider reports leg 1 one byte past its class, so the first pass refuses
/// with a capsule fit error, but the destination wallet's own original fits. The wallet's
/// decision is reached (one wallet call, the decision's own `Binding`) and nothing is
/// released.
#[tokio::test(flavor = "current_thread")]
async fn a_reported_oversize_on_fitting_originals_releases_nothing() {
    use PrivateSettlementCapsulePaddingV1::KiB16;
    let ed25519 = || {
        (
            ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519),
            KiB16,
        )
    };
    let harness = Harness::new("withdraw-lookalike-fit", [ed25519(), ed25519()]);
    let wallet = harness.wallet();
    wallet.oversize_leg_one.store(true, Ordering::SeqCst);
    let operation = harness.operation(wallet.clone());
    let error = operation
        .prepare(&Harness::options())
        .await
        .expect_err("the provider reports an oversize leg");
    assert!(
        matches!(
            error,
            OneCallPrivateSettlementError::Preparation(
                AtomicPrivateSettlementPreparationErrorV1::CapsuleFit(_)
            )
        ),
        "{error:?}"
    );
    let files = harness.wallet_files();
    let error = operation
        .withdraw_refused(&Harness::options())
        .await
        .expect_err("the wallet's own originals fit");
    assert!(
        matches!(error, OneCallPrivateSettlementError::Binding),
        "{error:?}"
    );
    assert_eq!(wallet.withdrawals.load(Ordering::SeqCst), 1);
    assert_eq!(harness.wallet_files(), files);
    assert_eq!(leg_states(&harness), ["staged", "staged"]);
}

/// Group G. A first pass that reserved leg 0 and then refused for another reason (a changed
/// sizing) leaves a bound leg: nothing is released.
#[tokio::test(flavor = "current_thread")]
async fn a_first_pass_that_bound_a_leg_releases_nothing() {
    use PrivateSettlementCapsulePaddingV1::KiB16;
    let ed25519 = || {
        (
            ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519),
            KiB16,
        )
    };
    let harness = Harness::new("withdraw-no-refusal", [ed25519(), ed25519()]);
    let wallet = harness.wallet();
    *wallet.change.lock().unwrap() = Some(Change::Longer);
    let operation = harness.operation(wallet.clone());
    let error = operation
        .prepare(&Harness::options())
        .await
        .expect_err("a changed selection is refused");
    assert!(
        matches!(error, OneCallPrivateSettlementError::Binding),
        "{error:?}"
    );
    *wallet.change.lock().unwrap() = None;
    let round = round_of(&operation);
    assert_eq!(harness.bound_rounds(), [Some(round), None]);
    let files = harness.wallet_files();
    let error = operation
        .withdraw_refused(&Harness::options())
        .await
        .expect_err("leg 0 is bound");
    assert!(
        matches!(
            error,
            OneCallPrivateSettlementError::WalletCustody(
                PrivateSettlementWalletStorageError::Binding
            )
        ),
        "{error:?}"
    );
    assert_eq!(harness.wallet_files(), files);
    assert_eq!(harness.bound_rounds(), [Some(round), None]);
    assert_eq!(proof_starts(harness.request.0.digest), 0);
}

/// Group G, G-context and its controls. The withdrawal reads the durable selected context and
/// never fetches or writes one. An absent or unreadable context, an exact-key context that
/// decrypts but fails original-cut verification (an extra member that every per-leg check
/// would accept), and a context of a substituted cut all refuse before any wallet call. The
/// genuine context, restored, is the eligible twin.
#[tokio::test(flavor = "current_thread")]
async fn only_the_authenticated_original_context_reaches_the_wallet() {
    let harness = excluded_class_harness("withdraw-context");
    let wallet = harness.wallet();
    let (operation, reads) = counted_operation(&harness, wallet.clone());
    operation
        .prepare(&Harness::options())
        .await
        .expect_err("leg 1's class is excluded");
    let round = round_of(&operation);
    let key = context_key(&harness, round);
    let maximum = harness.request.0.max_artifact_bytes;
    let store = artifact_store(&harness);
    let (genuine, _) = store.read_context(key, maximum).unwrap().unwrap();
    let path = context_path(&harness, round);
    let journal = operation.handle.journal_snapshot().unwrap().unwrap();
    let files = harness.wallet_files();
    let fetched = reads.load(Ordering::SeqCst);
    let refuses = |case: &'static str| {
        let operation = &operation;
        let wallet = &wallet;
        let harness = &harness;
        let journal = &journal;
        let files = &files;
        let reads = &reads;
        async move {
            let context = std::fs::read(context_path(harness, round)).ok();
            let error = operation
                .withdraw_refused(&Harness::options())
                .await
                .expect_err(case);
            assert!(
                !matches!(error, OneCallPrivateSettlementError::WalletCustody(_)),
                "{case}: {error:?}"
            );
            assert_eq!(wallet.withdrawals.load(Ordering::SeqCst), 0, "{case}");
            assert_eq!(reads.load(Ordering::SeqCst), fetched, "{case}");
            assert_eq!(&harness.wallet_files(), files, "{case}");
            assert_eq!(
                &operation.handle.journal_snapshot().unwrap().unwrap(),
                journal,
                "{case}"
            );
            assert_eq!(
                std::fs::read(context_path(harness, round)).ok(),
                context,
                "{case}: the context is neither replaced nor written"
            );
        }
    };

    std::fs::remove_file(&path).unwrap();
    refuses("absent context").await;
    std::fs::write(&path, [0xEE; 96]).unwrap();
    assert!(store.read_context(key, maximum).is_err());
    refuses("unreadable context").await;

    let mut extra = genuine.clone();
    extra.contexts.push(genuine.contexts[0].clone());
    std::fs::remove_file(&path).unwrap();
    store.publish_context(key, &extra, maximum).unwrap();
    let (read, _) = store.read_context(key, maximum).unwrap().unwrap();
    assert_eq!(read.contexts.len(), 3, "exact key, readable, decoded");
    refuses("context with an extra member").await;

    let mut substituted = genuine.clone();
    substituted.contexts[1].pool.pool.epoch += 1;
    std::fs::remove_file(&path).unwrap();
    store.publish_context(key, &substituted, maximum).unwrap();
    assert!(store.read_context(key, maximum).unwrap().is_some());
    refuses("substituted cut").await;

    std::fs::remove_file(&path).unwrap();
    store.publish_context(key, &genuine, maximum).unwrap();
    operation
        .withdraw_refused(&Harness::options())
        .await
        .expect("the genuine context is the eligible twin");
    assert_eq!(leg_states(&harness), ["withdrawn", "withdrawn"]);
    assert_eq!(reads.load(Ordering::SeqCst), fetched);
}

/// Group G, G-artifacts. A prepared artifact of a later sibling leg, published under this
/// request and round by the store's own publisher and readable, refuses before any wallet
/// call; so does an unreadable one. With the slot empty again the withdrawal completes.
#[tokio::test(flavor = "current_thread")]
async fn a_prepared_or_unreadable_sibling_artifact_refuses_before_the_wallet() {
    let harness = excluded_class_harness("withdraw-artifacts");
    let wallet = harness.wallet();
    let operation = harness.operation(wallet.clone());
    operation
        .prepare(&Harness::options())
        .await
        .expect_err("leg 1's class is excluded");
    let round = round_of(&operation);
    let maximum = harness.request.0.max_artifact_bytes;
    let store = artifact_store(&harness);
    let sibling = ArtifactKey {
        request: harness.request.0.digest,
        round,
        ordinal: 1,
    };
    let mut artifact = crate::artifacts::tests::fixture();
    artifact.key = sibling;
    store.publish(&artifact, maximum).unwrap();
    let (read, _) = store.read(sibling, maximum).unwrap().unwrap();
    assert_eq!(
        (read.key.request, read.key.round, read.key.ordinal),
        (sibling.request, sibling.round, 1)
    );
    let files = harness.wallet_files();
    let error = operation
        .withdraw_refused(&Harness::options())
        .await
        .expect_err("a prepared sibling exists");
    assert!(
        matches!(error, OneCallPrivateSettlementError::Binding),
        "{error:?}"
    );
    assert_eq!(wallet.withdrawals.load(Ordering::SeqCst), 0);
    assert_eq!(harness.wallet_files(), files);

    let path = sibling_path(&harness, round, 1);
    std::fs::write(&path, [0xEE; 96]).unwrap();
    assert!(store.read(sibling, maximum).is_err());
    let error = operation
        .withdraw_refused(&Harness::options())
        .await
        .expect_err("an unreadable slot is uncertain custody");
    assert!(
        !matches!(error, OneCallPrivateSettlementError::WalletCustody(_)),
        "{error:?}"
    );
    assert_eq!(wallet.withdrawals.load(Ordering::SeqCst), 0);
    assert_eq!(harness.wallet_files(), files);

    std::fs::remove_file(&path).unwrap();
    operation
        .withdraw_refused(&Harness::options())
        .await
        .expect("every slot is empty");
    assert_eq!(leg_states(&harness), ["withdrawn", "withdrawn"]);
}

/// Group G, G-journal (M6). A journal whose round recorded a failure, written as a valid
/// successor record by compare-and-store, refuses before any wallet call while the context,
/// the artifacts and the wallet are those of an eligible withdrawal.
#[tokio::test(flavor = "current_thread")]
async fn a_failed_round_in_the_journal_releases_nothing() {
    let harness = excluded_class_harness("withdraw-failed-round");
    let wallet = harness.wallet();
    let operation = harness.operation(wallet.clone());
    operation
        .prepare(&Harness::options())
        .await
        .expect_err("leg 1's class is excluded");
    let storage = FileWorkflowStorage::open_or_create(harness.path.path().join("journal")).unwrap();
    let id = operation.id();
    let prior = storage.load(&id).unwrap().unwrap();
    let mut journal = WorkflowJournalV1::decode_record(&prior).unwrap();
    journal
        .apply_round(
            0,
            RoundInputV1::Failed {
                code: WorkflowErrorCode::UnsupportedOperation,
            },
        )
        .unwrap();
    journal.sequence += 1;
    let record = journal.encode_record().unwrap();
    storage
        .compare_and_store(&id, Some(&record_digest(&prior)), &record)
        .unwrap();
    let reread = operation.handle.journal_snapshot().unwrap().unwrap();
    assert_eq!(
        reread.steps[0].round.as_ref().unwrap().failure,
        Some(WorkflowErrorCode::UnsupportedOperation)
    );
    let names = harness.artifact_names();
    let files = harness.wallet_files();
    let error = operation
        .withdraw_refused(&Harness::options())
        .await
        .expect_err("the round failed");
    assert!(
        matches!(error, OneCallPrivateSettlementError::Binding),
        "{error:?}"
    );
    assert_eq!(wallet.withdrawals.load(Ordering::SeqCst), 0);
    assert_eq!(harness.wallet_files(), files);
    assert_eq!(harness.artifact_names(), names);
    assert_eq!(leg_states(&harness), ["staged", "staged"]);
}

/// Group G. A source failure leaves no durable selected context: the withdrawal refuses before
/// any wallet call and fetches nothing.
#[tokio::test(flavor = "current_thread")]
async fn a_provider_error_without_a_durable_context_releases_nothing() {
    let harness = excluded_class_harness("withdraw-provider-error");
    let wallet = harness.wallet();
    let (operation, reads) = operation_for(&harness, &harness.request, wallet.clone(), None);
    let error = operation
        .prepare(&Harness::options())
        .await
        .expect_err("the source fails");
    assert!(
        matches!(error, OneCallPrivateSettlementError::Provider(_)),
        "{error:?}"
    );
    let fetched = reads.load(Ordering::SeqCst);
    let names = harness.artifact_names();
    let files = harness.wallet_files();
    let error = operation
        .withdraw_refused(&Harness::options())
        .await
        .expect_err("no refusal was established");
    assert!(
        matches!(error, OneCallPrivateSettlementError::Binding),
        "{error:?}"
    );
    assert_eq!(wallet.withdrawals.load(Ordering::SeqCst), 0);
    assert_eq!(reads.load(Ordering::SeqCst), fetched);
    assert_eq!(harness.artifact_names(), names);
    assert_eq!(harness.wallet_files(), files);
}

/// Group G. A cancelling workflow can still withdraw, and the withdrawal leaves its journal
/// unchanged; read-only recovery never withdraws.
#[tokio::test(flavor = "current_thread")]
async fn a_cancelling_workflow_withdraws_and_recovery_never_does() {
    let harness = excluded_class_harness("withdraw-cancelling");
    let wallet = harness.wallet();
    let operation = harness.operation(wallet.clone());
    operation
        .prepare(&Harness::options())
        .await
        .expect_err("leg 1's class is excluded");
    let files = harness.wallet_files();
    let recovered = operation.recover(&Harness::options()).await.map(|_| ());
    assert_eq!(
        wallet.withdrawals.load(Ordering::SeqCst),
        0,
        "{recovered:?}"
    );
    assert_eq!(harness.wallet_files(), files);
    operation.handle.cancel().unwrap();
    let journal = operation.handle.journal_snapshot().unwrap().unwrap();
    assert_eq!(journal.status, WorkflowStatusV1::Cancelling);
    operation
        .withdraw_refused(&Harness::options())
        .await
        .expect("a cancelling workflow withdraws");
    assert_eq!(
        operation.handle.journal_snapshot().unwrap().unwrap(),
        journal
    );
    assert_eq!(leg_states(&harness), ["withdrawn", "withdrawn"]);
    let files = harness.wallet_files();
    let recovered = operation.recover(&Harness::options()).await.map(|_| ());
    assert_eq!(wallet.withdrawals.load(Ordering::SeqCst), 1);
    assert_eq!(harness.wallet_files(), files);
    assert_eq!(
        operation.handle.journal_snapshot().unwrap().unwrap(),
        journal,
        "{recovered:?}"
    );
}

/// Group G, substituted terms. A request for the same intent with one leg's memo changed is
/// refused at the wallet's first opening; its withdrawal reaches the wallet, which refuses the
/// staged originals' reauthentication against those terms and publishes nothing.
#[tokio::test(flavor = "current_thread")]
async fn a_request_with_substituted_terms_releases_nothing() {
    let harness = excluded_class_harness("withdraw-substituted-terms");
    let original = &harness.request.0;
    let mut terms = original.terms.clone();
    terms[1].memo.push(0x01);
    let substituted = OneCallPrivateSettlementRequest::new(
        original.intent.clone(),
        terms,
        original.schema,
        original.minimum_context_time_ms,
        original.endpoints.clone(),
        original.retention_height,
        original.max_carrier_bytes,
        original.max_artifact_bytes,
        original.max_total_artifact_bytes,
    )
    .unwrap();
    let wallet = harness.wallet();
    let (operation, _) = operation_for(
        &harness,
        &substituted,
        wallet.clone(),
        Some(harness.contexts.clone()),
    );
    let error = operation
        .prepare(&Harness::options())
        .await
        .expect_err("the staged originals carry other terms");
    assert!(
        matches!(
            error,
            OneCallPrivateSettlementError::WalletCustody(
                PrivateSettlementWalletStorageError::Binding
            )
        ),
        "{error:?}"
    );
    let files = harness.wallet_files();
    let error = operation
        .withdraw_refused(&Harness::options())
        .await
        .expect_err("the staged originals carry other terms");
    assert!(
        matches!(
            error,
            OneCallPrivateSettlementError::WalletCustody(
                PrivateSettlementWalletStorageError::Binding
            )
        ),
        "{error:?}"
    );
    assert_eq!(wallet.withdrawals.load(Ordering::SeqCst), 1);
    assert_eq!(harness.wallet_files(), files);
    assert_eq!(leg_states(&harness), ["staged", "staged"]);
}
