//! Preflight sizing of every leg before the first reservation, over the real file wallet.
//!
//! Contexts, governed openings, staged authorizations, wallet custody and, for fitting legs,
//! native proofs and audit capsules are real; committee and finality responses are the parent
//! module's synthetic ones. A counting wallet forwards every call to the file wallet. Two
//! tests make it misbehave deliberately: one reports a changed sizing for leg 0 (a wallet
//! whose selection changed after preflight; the file wallet itself never replaces a staged
//! original), and one lets another round take leg 0 between preflight and reservation.

use super::*;
use crate::{
    OneCallPrivateSettlementError, PrivateSettlementWallet, PrivateSettlementWalletStorageError,
};
use iroha::client::{PrivateSettlementRequest, VerifiedPrivateSettlementOutcome};
use iroha::workflow::{Digest32, WorkflowErrorCode};
use iroha_core_privacy::privacy_engines::atomic_private_settlement::{
    AtomicPrivateSettlementAuthorizedWalletLegV1, AtomicPrivateSettlementPreparationErrorV1,
    AtomicPrivateSettlementReservationInspectionV1,
    audit::{
        open_private_settlement_audit_capsule_v1, private_settlement_capsule_plaintext_capacity_v1,
    },
};
use iroha_data_model::sumeragi_finality::SumeragiFinalityVerifier;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// One funded two-leg one-call request over a fresh wallet, journal and artifact store.
struct Harness {
    path: tempfile::TempDir,
    client: Client,
    genesis: SumeragiFinalityVerifier,
    contexts: PrivateSettlementContextsProofV1,
    request: OneCallPrivateSettlementRequest,
    originals: Vec<ApsSidecarMaterialFixtureV1>,
    // Keeps the synthetic ledger alive for the client's transport.
    _transport: Arc<Transport>,
}

impl Harness {
    fn new(
        label: &str,
        legs: [(ApsSettlementAccountsV1, PrivateSettlementCapsulePaddingV1); 2],
        padding: PrivateSettlementCapsulePaddingV1,
    ) -> Self {
        let path = tempfile::tempdir().unwrap();
        let wallet = open_wallet(path.path());
        let mut chain = NativeFinalityFixture::start(label);
        let genesis = chain.verifier();
        let mut builder =
            client_with_base_url(&"http://sponsor.invalid/".parse().unwrap()).to_builder();
        builder.key_pair = KeyPair::from_seed(vec![0x23; 32], Algorithm::Ed25519);
        builder.account = AccountId::new(builder.key_pair.public_key().clone());
        builder.network_id = chain.network_id();
        builder.chain = chain.chain_id().parse().unwrap();
        let client = builder.build().unwrap();
        let (contexts, request, originals) = funded_context_with(&client, &wallet, legs, padding);
        let block = chain.block_with_submitted_work(chain.next_header());
        let cut =
            chain.certify_with_world_root(block, contexts.contexts[0].pool.world.root().unwrap());
        let transport = Arc::new(Transport(Mutex::new(Ledger {
            chain,
            proofs: BTreeMap::from([(2, cut)]),
            carriers: Vec::new(),
            hide_latest: true,
            delay_ordinary_execution: false,
            reject_register: false,
            committees: Default::default(),
            queries: Vec::new(),
            receipt: None,
        })));
        let client = client
            .to_builder()
            .http_transport(transport.clone())
            .build()
            .unwrap();
        Self {
            path,
            client,
            genesis,
            contexts,
            request,
            originals,
            _transport: transport,
        }
    }

    fn operation(&self, wallet: Arc<CountingWallet>) -> OneCallPrivateSettlementOperation {
        OneCallPrivateSettlementOperation::with_source(
            self.client.account_client().unwrap(),
            self.request.clone(),
            Arc::new(
                FileWorkflowStorage::open_or_create(self.path.path().join("journal")).unwrap(),
            ),
            Arc::new(
                FilePrivateSettlementArtifacts::open(self.path.path().join("artifacts"), &[47; 32])
                    .unwrap(),
            ),
            crate::cold_context_tests::fixed_source(self.contexts.clone()),
            wallet,
            self.genesis.clone(),
        )
        .unwrap()
    }

    fn options() -> PrivateSettlementRunOptions {
        let mut options = PrivateSettlementRunOptions::default();
        options.workflow.observation_timeout = Duration::from_millis(100);
        options.workflow.poll_interval = Duration::from_millis(10);
        options
    }

    fn wallet(&self) -> Arc<CountingWallet> {
        Arc::new(CountingWallet::new(open_wallet(self.path.path())))
    }

    // What the file wallet sizes for each staged original; a round binds nothing here.
    fn sized(&self) -> Vec<AtomicPrivateSettlementReservationInspectionV1> {
        let wallet = open_wallet(self.path.path());
        (0_u8..2)
            .map(|ordinal| {
                wallet
                    .preflight(
                        [0x5A; 32],
                        self.request.intent(),
                        ordinal,
                        &self.request.0.terms[usize::from(ordinal)],
                    )
                    .unwrap()
            })
            .collect()
    }

    fn bound_rounds(&self) -> [Option<Digest32>; 2] {
        let reservations = open_wallet(self.path.path()).load().unwrap().0.reservations;
        core::array::from_fn(|ordinal| {
            let id = crate::wallet_store::reservation_id(
                self.request.intent(),
                u8::try_from(ordinal).unwrap(),
            )
            .unwrap();
            reservations
                .iter()
                .find(|reservation| reservation.id == id)
                .expect("both originals stay staged")
                .round
        })
    }

    fn wallet_index(&self) -> Vec<u8> {
        std::fs::read(self.path.path().join("wallet").join(STATE_NAME)).unwrap()
    }

    // Every durable artifact name; prepared legs are `<round>-<ordinal>.prepared`.
    fn artifact_names(&self) -> BTreeSet<String> {
        std::fs::read_dir(self.path.path().join("artifacts"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }
}

fn round_of(operation: &OneCallPrivateSettlementOperation) -> Digest32 {
    operation.handle.journal_snapshot().unwrap().unwrap().steps[0]
        .round
        .as_ref()
        .unwrap()
        .round_id
        .unwrap()
}

/// One field of leg 0's sizing a misbehaving wallet reports differently after preflight.
#[derive(Clone, Copy, Debug)]
enum Change {
    InputIds,
    Nullifiers,
    PlaintextCommitment,
    InputCommitment,
    Longer,
    Shorter,
}

impl Change {
    fn apply(self, sized: &mut AtomicPrivateSettlementReservationInspectionV1) {
        match self {
            Self::InputIds => sized.input_ids.push(Hash::new(b"another selected note")),
            Self::Nullifiers => sized.nullifiers.swap(0, 1),
            Self::PlaintextCommitment => {
                sized.audit_plaintext_commitment = Hash::new(b"another authorization");
            }
            Self::InputCommitment => sized.audit_input_commitment[0] ^= 1,
            Self::Longer => sized.plaintext_bytes += 1,
            Self::Shorter => sized.plaintext_bytes -= 1,
        }
    }
}

/// The file wallet behind counters; see the module documentation for the two deliberate
/// misbehaviours.
struct CountingWallet {
    inner: FilePrivateSettlementWallet,
    opens: AtomicUsize,
    preflights: AtomicUsize,
    reserves: AtomicUsize,
    change: Mutex<Option<Change>>,
    conflict: AtomicBool,
}

impl CountingWallet {
    fn new(inner: FilePrivateSettlementWallet) -> Self {
        Self {
            inner,
            opens: AtomicUsize::new(0),
            preflights: AtomicUsize::new(0),
            reserves: AtomicUsize::new(0),
            change: Mutex::new(None),
            conflict: AtomicBool::new(false),
        }
    }

    fn counts(&self) -> [usize; 3] {
        [
            self.opens.load(Ordering::SeqCst),
            self.preflights.load(Ordering::SeqCst),
            self.reserves.load(Ordering::SeqCst),
        ]
    }
}

impl PrivateSettlementWallet for CountingWallet {
    fn open_policy(
        &self,
        intent: &PrivateSettlementProofIntentV1,
        leg: u8,
        terms: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<PrivateSettlementRestrictedOpening, OneCallPrivateSettlementError>
    {
        self.opens.fetch_add(1, Ordering::SeqCst);
        self.inner.open_policy(intent, leg, terms)
    }

    fn preflight_authorized(
        &self,
        round: Digest32,
        intent: &PrivateSettlementProofIntentV1,
        leg: u8,
        terms: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<
        AtomicPrivateSettlementReservationInspectionV1,
        OneCallPrivateSettlementError,
    > {
        self.preflights.fetch_add(1, Ordering::SeqCst);
        let mut sized = self.inner.preflight_authorized(round, intent, leg, terms)?;
        if leg == 0
            && let Some(change) = *self.change.lock().unwrap()
        {
            change.apply(&mut sized);
        }
        Ok(sized)
    }

    fn reserve_or_reopen(
        &self,
        round: Digest32,
        intent: &PrivateSettlementProofIntentV1,
        leg: u8,
        terms: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<
        AtomicPrivateSettlementAuthorizedWalletLegV1,
        OneCallPrivateSettlementError,
    > {
        self.reserves.fetch_add(1, Ordering::SeqCst);
        if leg == 0 && self.conflict.load(Ordering::SeqCst) {
            // Another round reserves this original between preflight and this reservation.
            drop(
                self.inner
                    .reserve_or_reopen([0xEE; 32], intent, leg, terms)?,
            );
        }
        self.inner.reserve_or_reopen(round, intent, leg, terms)
    }

    fn reconcile_verified(
        &self,
        round: Digest32,
        prepared: &PrivateSettlementRequest,
        outcome: &VerifiedPrivateSettlementOutcome,
    ) -> std::result::Result<(), OneCallPrivateSettlementError> {
        // The trait method: the file wallet's inherent method of this name takes a receipt.
        PrivateSettlementWallet::reconcile_verified(&self.inner, round, prepared, outcome)
    }
}

/// CX1al 2.5 and CX1an items 3 and 4. Both legs' audit policies fix the 16 KiB class. It fits
/// leg 0 (Ed25519) but not leg 1, whose ML-DSA-65 payer makes its exact authorized plaintext
/// larger than 16,376 bytes. Preflight sizes both legs, then refuses with leg 1's typed fit
/// error, naming the class its policy fixes, before any
/// reservation or proof: the wallet index is unchanged, no round is bound, no prepared leg is
/// published, and the only durable custody is round-level (the selected context, written
/// before the first wallet call, and the preparation finality checkpoint). The journal keeps
/// no terminal verdict, and the refusal's text never carries the count. Repeating the call
/// refuses identically: the round lease was released, and nothing new is written.
#[tokio::test(flavor = "current_thread")]
async fn non_fitting_last_leg_refuses_with_its_class_before_any_reservation_or_proof() {
    use PrivateSettlementCapsulePaddingV1::KiB16;
    let harness = Harness::new(
        "preflight-non-fitting-last-leg",
        [
            (
                ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519),
                KiB16,
            ),
            (
                ApsSettlementAccountsV1::with_algorithms([
                    Algorithm::MlDsa,
                    Algorithm::Ed25519,
                    Algorithm::Ed25519,
                ]),
                KiB16,
            ),
        ],
        KiB16,
    );
    let sized = harness.sized();
    let capacity = private_settlement_capsule_plaintext_capacity_v1(KiB16);
    assert!(sized[0].plaintext_bytes <= capacity);
    assert!(sized[1].plaintext_bytes > capacity);
    let index = harness.wallet_index();
    let wallet = harness.wallet();
    let mut first = None;
    for attempt in 1..=2 {
        let operation = harness.operation(wallet.clone());
        let error = operation
            .prepare(&Harness::options())
            .await
            .expect_err("leg 1 does not fit its policy's class");
        let OneCallPrivateSettlementError::Preparation(
            AtomicPrivateSettlementPreparationErrorV1::CapsuleFit(fit),
        ) = &error
        else {
            panic!("the local typed fit refusal, not {error:?}");
        };
        assert_eq!(
            (fit.leg_ordinal(), fit.class(), fit.plaintext_bytes()),
            (1, KiB16, sized[1].plaintext_bytes)
        );
        assert_eq!(
            error.workflow_code(),
            WorkflowErrorCode::ResourceLimitExceeded
        );
        let count = sized[1].plaintext_bytes.to_string();
        for text in [format!("{error}"), format!("{error:?}")] {
            assert!(!text.contains(&count), "{text}");
        }
        assert_eq!(
            wallet.counts(),
            [2 * attempt, 2 * attempt, 0],
            "both legs opened and sized, none reserved"
        );
        assert_eq!(harness.wallet_index(), index, "nothing is published");
        assert_eq!(harness.bound_rounds(), [None, None]);
        let round = round_of(&operation);
        let journal = operation.handle.journal_snapshot().unwrap().unwrap();
        assert_eq!(journal.steps[0].round.as_ref().unwrap().failure, None);
        // Only round-level custody exists (the selected context and, if written, the
        // preparation finality checkpoint); no leg was prepared.
        let names = harness.artifact_names();
        let contexts = format!("{}.contexts", hex::encode(round));
        assert!(names.contains(&contexts), "{names:?}");
        assert!(
            names.iter().all(|name| name == &contexts
                || *name == format!("{}.preparation-finality", hex::encode(round))),
            "{names:?}"
        );
        let bytes = std::fs::read(harness.path.path().join("artifacts").join(&contexts)).unwrap();
        // The repeated refusal writes no other durable custody and rewrites no context.
        let (first_names, first_bytes) =
            first.get_or_insert_with(|| (names.clone(), bytes.clone()));
        assert_eq!((&*first_names, &*first_bytes), (&names, &bytes));
    }
}

/// CX1an item 6, intermediate form. Until the request loses its class, a leg whose audit
/// policy fixes a class other than the request's is refused with the generic `Binding` right
/// after its policy is opened, before the wallet sizes or reserves any leg; nothing is bound
/// or published.
// TODO: the next part of this series removes the request's class and replaces this test with
// the refusal of a committed class outside the governed mask before any wallet call.
#[tokio::test(flavor = "current_thread")]
async fn request_class_other_than_the_policy_class_refuses_before_sizing() {
    use PrivateSettlementCapsulePaddingV1::{KiB16, KiB64};
    let canonical = || {
        (
            ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519),
            KiB16,
        )
    };
    let harness = Harness::new(
        "preflight-request-class-mismatch",
        [canonical(), canonical()],
        KiB64,
    );
    let index = harness.wallet_index();
    let wallet = harness.wallet();
    let operation = harness.operation(wallet.clone());
    let error = operation
        .prepare(&Harness::options())
        .await
        .expect_err("the policy fixes another class");
    assert!(
        matches!(error, OneCallPrivateSettlementError::Binding),
        "{error:?}"
    );
    assert_eq!(wallet.counts(), [1, 0, 0], "leg 0's policy only");
    assert_eq!(harness.wallet_index(), index);
    assert_eq!(harness.bound_rounds(), [None, None]);
    assert!(
        harness
            .artifact_names()
            .iter()
            .all(|name| !name.ends_with(".prepared"))
    );
}

/// CX1an items 1, 2 and 5: two fitting Ed25519 legs pass the real preflight, reservation,
/// native preparation and seal, and the governed auditor opens exactly as many canonical
/// plaintext bytes as the wallet sized for each leg. The sizing does not change once
/// reservation has bound the round.
#[tokio::test(flavor = "current_thread")]
async fn fitting_legs_seal_exactly_the_sized_plaintext_through_reservation_preparation_and_open() {
    use PrivateSettlementCapsulePaddingV1::KiB16;
    let canonical = || {
        (
            ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519),
            KiB16,
        )
    };
    let harness = Harness::new("preflight-fitting-legs", [canonical(), canonical()], KiB16);
    let sized = harness.sized();
    let wallet = harness.wallet();
    let operation = harness.operation(wallet.clone());
    let prepared = operation
        .prepare(&Harness::options())
        .await
        .expect("both fitting legs prepare");
    assert_eq!(wallet.counts(), [2, 2, 2]);
    let round = round_of(&operation);
    assert_eq!(harness.bound_rounds(), [Some(round), Some(round)]);
    assert_eq!(prepared.materials().len(), 2);
    for (ordinal, material) in (0_u8..).zip(prepared.materials()) {
        let leg = usize::from(ordinal);
        let original = &harness.originals[leg];
        assert_eq!(material.audit_capsule.padding, KiB16);
        let opened = open_private_settlement_audit_capsule_v1(
            &material.audit_capsule,
            &material.audit_policy,
            &original.auditor,
            original.hybrid.secret(),
        )
        .expect("the governed auditor opens the leg's capsule");
        assert_eq!(opened.len(), sized[leg].plaintext_bytes);
        let sealed = norito::decode_canonical::<PrivateSettlementAuditPlaintextV1>(&opened)
            .expect("opened canonical plaintext");
        assert_eq!(sealed.leg_ordinal, ordinal);
        assert_eq!(
            wallet
                .inner
                .preflight(
                    round,
                    harness.request.intent(),
                    ordinal,
                    &harness.request.0.terms[leg]
                )
                .unwrap(),
            sized[leg]
        );
    }
}

/// CX1al 2.5 and CX1an items 2 and 3: under the round lease, admission compares the whole
/// sizing, length included, with the inspection of the authorization actually reserved. A
/// wallet whose leg-0 sizing differs in any one field is refused with `Binding` after that
/// reservation and before any proof; leg 1 is never reserved and no prepared leg is
/// published.
#[tokio::test(flavor = "current_thread")]
async fn changed_selection_between_preflight_and_reservation_refuses_before_any_proof() {
    use PrivateSettlementCapsulePaddingV1::KiB16;
    let canonical = || {
        (
            ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519),
            KiB16,
        )
    };
    let harness = Harness::new(
        "preflight-changed-selection",
        [canonical(), canonical()],
        KiB16,
    );
    let wallet = harness.wallet();
    let changes = [
        Change::InputIds,
        Change::Nullifiers,
        Change::PlaintextCommitment,
        Change::InputCommitment,
        Change::Longer,
        Change::Shorter,
    ];
    for (attempt, change) in (1..).zip(changes) {
        *wallet.change.lock().unwrap() = Some(change);
        let operation = harness.operation(wallet.clone());
        let error = operation
            .prepare(&Harness::options())
            .await
            .expect_err("a changed selection is refused");
        assert!(
            matches!(error, OneCallPrivateSettlementError::Binding),
            "{change:?}: {error:?}"
        );
        assert_eq!(
            wallet.counts(),
            [2 * attempt, 2 * attempt, attempt],
            "{change:?}: both legs sized, only leg 0 reserved"
        );
        let round = round_of(&operation);
        assert_eq!(harness.bound_rounds(), [Some(round), None], "{change:?}");
        assert!(
            harness
                .artifact_names()
                .iter()
                .all(|name| !name.ends_with(".prepared")),
            "{change:?}: no leg was proved or published"
        );
    }
}

/// CX1an item 2: reservation takes the custody lock again and repeats its round check. When
/// another round takes leg 0 after a successful preflight, the wallet's conflict propagates
/// before any proof and leg 1 is never reserved. The next call then refuses already at
/// preflight, with no reservation at all.
#[tokio::test(flavor = "current_thread")]
async fn reservation_conflict_after_successful_preflight_propagates_before_any_proof() {
    use PrivateSettlementCapsulePaddingV1::KiB16;
    let canonical = || {
        (
            ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519),
            KiB16,
        )
    };
    let harness = Harness::new(
        "preflight-reservation-conflict",
        [canonical(), canonical()],
        KiB16,
    );
    let wallet = harness.wallet();
    wallet.conflict.store(true, Ordering::SeqCst);
    let operation = harness.operation(wallet.clone());
    let error = operation
        .prepare(&Harness::options())
        .await
        .expect_err("another round holds leg 0");
    assert!(
        matches!(
            error,
            OneCallPrivateSettlementError::WalletCustody(
                PrivateSettlementWalletStorageError::Binding
            )
        ),
        "{error:?}"
    );
    assert_eq!(wallet.counts(), [2, 2, 1]);
    assert_eq!(harness.bound_rounds(), [Some([0xEE; 32]), None]);
    assert!(
        harness
            .artifact_names()
            .iter()
            .all(|name| !name.ends_with(".prepared"))
    );
    let index = harness.wallet_index();

    wallet.conflict.store(false, Ordering::SeqCst);
    let error = harness
        .operation(wallet.clone())
        .prepare(&Harness::options())
        .await
        .expect_err("leg 0 stays bound to the other round");
    assert!(
        matches!(
            error,
            OneCallPrivateSettlementError::WalletCustody(
                PrivateSettlementWalletStorageError::Binding
            )
        ),
        "{error:?}"
    );
    assert_eq!(
        wallet.counts(),
        [3, 3, 1],
        "the refusal comes from leg 0's preflight"
    );
    assert_eq!(harness.wallet_index(), index);
}
