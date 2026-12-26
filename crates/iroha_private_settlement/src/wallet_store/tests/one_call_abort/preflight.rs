//! Preflight sizing of every leg before the first reservation, over the real file wallet, and
//! the withdrawal of staged originals after a re-established deterministic preflight refusal.
//!
//! Contexts, governed openings, staged authorizations, wallet custody and, for fitting legs,
//! native proofs and audit capsules are real; committee and finality responses are the parent
//! module's synthetic ones. A counting wallet forwards every call to the file wallet. Two
//! tests make it misbehave deliberately: one reports a changed sizing for leg 0 (a wallet
//! whose selection changed after preflight; the file wallet itself never replaces a staged
//! original), and one lets another round take leg 0 between preflight and reservation.

use super::*;
use crate::{
    OneCallPrivateSettlementError, PrivateSettlementPreflightRefusalCause, PrivateSettlementWallet,
    PrivateSettlementWalletStorageError, PrivateSettlementWithdrawal,
    PrivateSettlementWithdrawalReceipt, preparation::proof_starts,
};
use iroha::client::{PrivateSettlementRequest, VerifiedPrivateSettlementOutcome};
use iroha::workflow::{
    Digest32, RoundStateV1, WorkflowErrorCode, WorkflowJournalV1, WorkflowStatusV1, round_identity,
};
use iroha_core_privacy::privacy_engines::atomic_private_settlement::{
    AtomicPrivateSettlementAuthorizedWalletLegV1, AtomicPrivateSettlementPreparationErrorV1,
    AtomicPrivateSettlementReservationInspectionV1,
    audit::{
        open_private_settlement_audit_capsule_v1, private_settlement_capsule_plaintext_capacity_v1,
    },
};
use iroha_data_model::{
    parameter::Parameter,
    privacy::PrivateSettlementPolicyV1,
    sumeragi_finality::{SumeragiFinalityVerifier, world_state_value_hash_v1},
};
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
    ) -> Self {
        Self::with_excluded_class(label, legs, None)
    }

    /// As [`Self::new`], with `excluded` removed from the governed capsule mask that every
    /// selected context proves.
    fn with_excluded_class(
        label: &str,
        legs: [(ApsSettlementAccountsV1, PrivateSettlementCapsulePaddingV1); 2],
        excluded: Option<PrivateSettlementCapsulePaddingV1>,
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
        let (mut contexts, request, originals) = funded_context_with(&client, &wallet, legs);
        if let Some(class) = excluded {
            exclude_from_mask(&mut contexts, class);
        }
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
        let reservations = open_wallet(self.path.path())
            .load()
            .unwrap()
            .0
            .inputs
            .reservations;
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

    // Compare the original lock identity and every wallet file's exact contents by name.
    fn wallet_files(&self) -> (iroha_fs::FileIdentity, BTreeMap<String, Vec<u8>>) {
        use crate::wallet_store::LOCK_NAME;
        use std::io::Read as _;

        let directory = iroha_fs::PrivateDirectory::open(self.path.path().join("wallet")).unwrap();
        let lock = directory.open_read(LOCK_NAME).unwrap();
        directory.require_same_lock(LOCK_NAME, &lock).unwrap();
        let identity = iroha_fs::FileIdentity::of(&lock).unwrap();
        let mut files = BTreeMap::new();
        for entry in std::fs::read_dir(directory.path()).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            let mut file = directory.open_read(&name).unwrap();
            let before = iroha_fs::FileSnapshot::of(&file, true).unwrap();
            let length = usize::try_from(file.metadata().unwrap().len()).unwrap();
            if name == LOCK_NAME {
                assert_eq!(iroha_fs::FileIdentity::of(&file).unwrap(), identity);
                assert_eq!(length, 0, "the custody lock must be empty");
            }
            // Windows enforces the writer's byte-range lock even beyond EOF. Read the
            // entire measured extent without probing the first byte past it.
            let mut bytes = vec![0; length];
            file.read_exact(&mut bytes).unwrap();
            assert_eq!(iroha_fs::FileSnapshot::of(&file, true).unwrap(), before);
            assert!(files.insert(name, bytes).is_none());
        }
        assert!(files.contains_key(LOCK_NAME));
        directory.require_same_lock(LOCK_NAME, &lock).unwrap();
        (identity, files)
    }

    // Every durable artifact name; prepared legs are `<round>-<ordinal>.prepared`.
    fn artifact_names(&self) -> BTreeSet<String> {
        std::fs::read_dir(self.path.path().join("artifacts"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }
}

/// Remove `class` from the governed capsule mask of every selected context and rebind the World
/// parameters entry each context proves, as a committed mask change would.
fn exclude_from_mask(
    contexts: &mut PrivateSettlementContextsProofV1,
    class: PrivateSettlementCapsulePaddingV1,
) {
    let bit = match class {
        PrivateSettlementCapsulePaddingV1::KiB4 => 0,
        PrivateSettlementCapsulePaddingV1::KiB16 => 1,
        PrivateSettlementCapsulePaddingV1::KiB64 => 2,
        PrivateSettlementCapsulePaddingV1::KiB256 => 3,
    };
    for member in &mut contexts.contexts {
        let mut policy = PrivateSettlementPolicyV1::from_parameters(&member.parameters).unwrap();
        policy.current_limits.capsule_padding_classes &= !(1 << bit);
        assert!(!policy.current_limits.permits_padding(class));
        member
            .parameters
            .set_parameter(Parameter::Custom(policy.to_custom_parameter().unwrap()));
        let hash = world_state_value_hash_v1(&member.parameters).unwrap();
        member
            .pool
            .world
            .entries
            .iter_mut()
            .find(|entry| entry.field_id == "world.parameters")
            .unwrap()
            .value_hash = hash;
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
    reconciles: AtomicUsize,
    withdrawals: AtomicUsize,
    change: Mutex<Option<Change>>,
    conflict: AtomicBool,
    // Withdrawal faults: stop before the wallet call, or lose the acknowledgement of a
    // completed wallet publication (the receipt is kept here, never returned).
    interrupt_withdrawal: AtomicBool,
    lose_acknowledgement: AtomicBool,
    lost: Mutex<Option<PrivateSettlementWithdrawalReceipt>>,
    // A provider that reports leg 1's sizing one byte past its class's capacity.
    oversize_leg_one: AtomicBool,
    // Hold the next withdrawal on its native worker until the sender side signals.
    hold_withdrawal: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    withdrawal_entered: AtomicBool,
}

impl CountingWallet {
    fn new(inner: FilePrivateSettlementWallet) -> Self {
        Self {
            inner,
            opens: AtomicUsize::new(0),
            preflights: AtomicUsize::new(0),
            reserves: AtomicUsize::new(0),
            reconciles: AtomicUsize::new(0),
            withdrawals: AtomicUsize::new(0),
            change: Mutex::new(None),
            conflict: AtomicBool::new(false),
            interrupt_withdrawal: AtomicBool::new(false),
            lose_acknowledgement: AtomicBool::new(false),
            lost: Mutex::new(None),
            oversize_leg_one: AtomicBool::new(false),
            hold_withdrawal: Mutex::new(None),
            withdrawal_entered: AtomicBool::new(false),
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
        if leg == 1 && self.oversize_leg_one.load(Ordering::SeqCst) {
            sized.plaintext_bytes = private_settlement_capsule_plaintext_capacity_v1(
                PrivateSettlementCapsulePaddingV1::KiB16,
            ) + 1;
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
        self.reconciles.fetch_add(1, Ordering::SeqCst);
        // The trait method: the file wallet's inherent method of this name takes a receipt.
        PrivateSettlementWallet::reconcile_verified(&self.inner, round, prepared, outcome)
    }

    fn withdraw_refused(
        &self,
        withdrawal: &PrivateSettlementWithdrawal<'_>,
    ) -> std::result::Result<PrivateSettlementWithdrawalReceipt, OneCallPrivateSettlementError>
    {
        self.withdrawals.fetch_add(1, Ordering::SeqCst);
        let hold = self.hold_withdrawal.lock().unwrap().take();
        if let Some(release) = hold {
            self.withdrawal_entered.store(true, Ordering::SeqCst);
            release.recv().unwrap();
        }
        if self.interrupt_withdrawal.swap(false, Ordering::SeqCst) {
            // The process stops before the wallet publishes anything.
            return Err(OneCallPrivateSettlementError::Capacity);
        }
        let receipt = PrivateSettlementWallet::withdraw_refused(&self.inner, withdrawal)?;
        if self.lose_acknowledgement.swap(false, Ordering::SeqCst) {
            // The index was replaced, but the caller never learns the outcome.
            *self.lost.lock().unwrap() = Some(receipt);
            return Err(OneCallPrivateSettlementError::Capacity);
        }
        Ok(receipt)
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

/// CX1aq section 2 and CX1an items 6 and 8. Leg 1's audit policy fixes the 64 KiB class, which
/// the original selected cut's governed mask excludes; leg 0's 16 KiB class is permitted.
/// Preparation opens both policies read-only, authenticates each against the digest the cut
/// commits, and refuses with the generic `Binding` before the wallet sizes, reserves or
/// reconciles any leg. The refusal follows both read-only openings and their digest
/// authentication (a refused authentication would be `Finality`; the same two legs prepare in
/// the fitting test below) and precedes every private fit inspection. The wallet's custody
/// files are byte-identical, no round is bound, no leg proof starts, the only durable custody
/// is round-level (the selected context and the preparation finality checkpoint) and no
/// carrier is sent. The workflow journal holds the round intent that the engine makes durable
/// before preparation runs, and nothing else for the round. A resumed operation over a
/// reopened wallet finds no prepared leg, records the round as waiting, repeats only the two
/// read-only openings and refuses identically; the wallet stays byte-identical.
#[tokio::test(flavor = "current_thread")]
async fn excluded_policy_class_refuses_before_any_private_sizing() {
    use PrivateSettlementCapsulePaddingV1::{KiB16, KiB64};
    let ed25519 = || ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519);
    let harness = Harness::with_excluded_class(
        "preflight-excluded-policy-class",
        [(ed25519(), KiB16), (ed25519(), KiB64)],
        Some(KiB64),
    );
    let files = harness.wallet_files();
    let wallet = harness.wallet();
    let operation = harness.operation(wallet.clone());
    let error = operation
        .prepare(&Harness::options())
        .await
        .expect_err("leg 1's policy class is excluded");
    assert!(
        matches!(error, OneCallPrivateSettlementError::Binding),
        "{error:?}"
    );
    assert_eq!(error.workflow_code(), WorkflowErrorCode::BindingMismatch);
    assert_eq!(
        wallet.counts(),
        [2, 0, 0],
        "the two read-only openings only"
    );
    assert_eq!(wallet.reconciles.load(Ordering::SeqCst), 0);
    assert_eq!(
        proof_starts(harness.request.0.digest),
        0,
        "no leg is proved"
    );
    assert_eq!(harness.wallet_files(), files);
    assert_eq!(harness.bound_rounds(), [None, None]);
    let names = harness.artifact_names();
    assert!(
        names
            .iter()
            .all(|name| name.ends_with(".contexts") || name.ends_with(".preparation-finality")),
        "{names:?}"
    );
    let journal = operation.handle.journal_snapshot().unwrap().unwrap();
    assert!(journal.steps.iter().all(|step| step.transaction.is_none()));
    // The round intent names the identity derived from the workflow and its step, and binds
    // no participant, transcript, custody handle or verdict.
    let round_id = round_identity(&operation.handle.id(), 0);
    let expect_round = |journal: &WorkflowJournalV1, state: RoundStateV1| {
        assert_eq!(journal.status, WorkflowStatusV1::InProgress);
        let round = journal.steps[0].round.as_ref().unwrap();
        assert_eq!(
            (round.state, round.round_id, round.start_ordinal),
            (state, Some(round_id), 1)
        );
        assert!(round.participants.is_empty());
        assert!(round.transcript.is_none() && round.transcript_digest.is_none());
        assert!(round.custody_handles.is_empty());
        assert_eq!(round.failure, None);
    };
    expect_round(&journal, RoundStateV1::RoundStarted);
    let contexts = format!("{}.contexts", hex::encode(round_id));
    let context_bytes =
        std::fs::read(harness.path.path().join("artifacts").join(&contexts)).unwrap();
    drop(operation);

    let reopened = harness.wallet();
    let resumed = harness.operation(reopened.clone());
    let error = resumed
        .prepare(&Harness::options())
        .await
        .expect_err("the original cut's mask still excludes leg 1's class");
    assert!(
        matches!(error, OneCallPrivateSettlementError::Binding),
        "{error:?}"
    );
    assert_eq!(
        reopened.counts(),
        [2, 0, 0],
        "the resume repeats the two read-only openings only"
    );
    assert_eq!(reopened.reconciles.load(Ordering::SeqCst), 0);
    assert_eq!(proof_starts(harness.request.0.digest), 0);
    assert_eq!(harness.wallet_files(), files);
    assert_eq!(harness.bound_rounds(), [None, None]);
    assert_eq!(harness.artifact_names(), names);
    assert_eq!(
        std::fs::read(harness.path.path().join("artifacts").join(&contexts)).unwrap(),
        context_bytes
    );
    expect_round(
        &resumed.handle.journal_snapshot().unwrap().unwrap(),
        RoundStateV1::RoundWaiting,
    );
}

/// CX1an items 1, 2, 5 and 6: two fitting Ed25519 legs under different governed classes
/// (16 KiB for leg 0, 64 KiB for leg 1) pass the real preflight, reservation, native
/// preparation and seal. Each capsule carries its own policy's class, and the governed auditor
/// opens exactly as many canonical plaintext bytes as the wallet sized for each leg. The sizing
/// does not change once reservation has bound the round.
#[tokio::test(flavor = "current_thread")]
async fn fitting_legs_seal_exactly_the_sized_plaintext_through_reservation_preparation_and_open() {
    use PrivateSettlementCapsulePaddingV1::{KiB16, KiB64};
    let ed25519 = || ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519);
    let classes = [KiB16, KiB64];
    let harness = Harness::new(
        "preflight-fitting-legs",
        [(ed25519(), classes[0]), (ed25519(), classes[1])],
    );
    let sized = harness.sized();
    let wallet = harness.wallet();
    let operation = harness.operation(wallet.clone());
    let prepared = operation
        .prepare(&Harness::options())
        .await
        .expect("both fitting legs prepare");
    assert_eq!(wallet.counts(), [2, 2, 2]);
    assert_eq!(proof_starts(harness.request.0.digest), 2);
    let round = round_of(&operation);
    assert_eq!(harness.bound_rounds(), [Some(round), Some(round)]);
    assert_eq!(prepared.materials().len(), 2);
    for (ordinal, material) in (0_u8..).zip(prepared.materials()) {
        let leg = usize::from(ordinal);
        let original = &harness.originals[leg];
        assert_eq!(material.audit_capsule.padding, classes[leg]);
        assert_eq!(material.audit_policy.body.capsule_padding, classes[leg]);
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

/// One change to leg 0's durable prepared artifact that a reopen must refuse.
#[derive(Clone, Copy, Debug)]
enum Tamper {
    /// The capsule claims the 64 KiB class; its ciphertext and every other byte are unchanged,
    /// and the governed mask still permits that class.
    RelabelledClass,
    /// The policy is replaced by a self-consistent revision whose digest differs from the
    /// digest the original selected cut commits; its class is unchanged.
    SubstitutedPolicy,
    /// The policy body is replaced but its stored digest still names the committed one.
    StaleDigest,
}

/// CX1an item 7 as revised by CX1aq. A durable prepared leg is bound on every reopen to its
/// original verified selected cut: its policy must recompute to the digest that cut commits,
/// its capsule class must equal that policy's class, and the cut's mask must permit it. After
/// both legs prepare, leg 0's stored artifact is changed in one way at a time. Each reopen
/// refuses with the generic `Binding` of that binding check, not a later capsule, policy or
/// proof verification error, and makes no wallet call.
#[tokio::test(flavor = "current_thread")]
async fn reopened_leg_must_match_its_authenticated_policy_before_verification() {
    use PrivateSettlementCapsulePaddingV1::{KiB16, KiB64};
    let canonical = || {
        (
            ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519),
            KiB16,
        )
    };
    let harness = Harness::new("preflight-reopen-tampered", [canonical(), canonical()]);
    let wallet = harness.wallet();
    let operation = harness.operation(wallet.clone());
    operation
        .prepare(&Harness::options())
        .await
        .expect("both legs prepare");
    assert_eq!(wallet.counts(), [2, 2, 2]);
    assert_eq!(proof_starts(harness.request.0.digest), 2);
    let round = round_of(&operation);
    drop(operation);

    let store =
        FilePrivateSettlementArtifacts::open(harness.path.path().join("artifacts"), &[47; 32])
            .unwrap();
    let key = crate::artifacts::ArtifactKey {
        request: harness.request.0.digest,
        round,
        ordinal: 0,
    };
    let (original, _) = store
        .read(key, harness.request.0.max_artifact_bytes)
        .unwrap()
        .expect("leg 0 is durable");
    assert_eq!(original.capsule.padding, KiB16);
    assert_eq!(original.policy.body.capsule_padding, KiB16);
    let committed = harness.contexts.contexts[0]
        .pool
        .governance
        .audit_policy_digest;
    assert_eq!(original.policy.computed_policy_digest().unwrap(), committed);
    let path = harness
        .path
        .path()
        .join("artifacts")
        .join(format!("{}-000.prepared", hex::encode(round)));
    let original_file = std::fs::read(&path).unwrap();
    for tamper in [
        Tamper::RelabelledClass,
        Tamper::SubstitutedPolicy,
        Tamper::StaleDigest,
    ] {
        // Every case tampers with the original durable leg, not the previous case's.
        std::fs::write(&path, &original_file).unwrap();
        let mut artifact = store
            .read(key, harness.request.0.max_artifact_bytes)
            .unwrap()
            .expect("leg 0 stays durable")
            .0;
        let mut body = original.policy.body.clone();
        body.policy_id = Hash::new(b"substituted audit policy revision");
        match tamper {
            Tamper::RelabelledClass => artifact.capsule.padding = KiB64,
            Tamper::SubstitutedPolicy => {
                artifact.policy = PrivateSettlementAuditPolicyV1::new(body).unwrap();
                assert_ne!(artifact.policy.policy_digest, committed);
            }
            Tamper::StaleDigest => {
                artifact.policy.body = body;
                assert_eq!(artifact.policy.policy_digest, committed);
                assert_ne!(artifact.policy.computed_policy_digest().unwrap(), committed);
            }
        }
        std::fs::remove_file(&path).unwrap();
        store
            .publish(&artifact, harness.request.0.max_artifact_bytes)
            .unwrap();
        let error = harness
            .operation(wallet.clone())
            .prepare(&Harness::options())
            .await
            .expect_err("the tampered leg is refused on reopen");
        assert!(
            matches!(error, OneCallPrivateSettlementError::Binding),
            "{tamper:?}: {error:?}"
        );
        assert_eq!(
            wallet.counts(),
            [2, 2, 2],
            "{tamper:?}: no wallet call on reopen"
        );
        assert_eq!(wallet.reconciles.load(Ordering::SeqCst), 0);
        assert_eq!(
            proof_starts(harness.request.0.digest),
            2,
            "{tamper:?}: no new proof"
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
    let harness = Harness::new("preflight-changed-selection", [canonical(), canonical()]);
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
/// before any proof and leg 1 is never reserved. The next call opens both legs' policies
/// read-only (pass A) and then refuses already at leg 0's preflight, with no reservation at all.
#[tokio::test(flavor = "current_thread")]
async fn reservation_conflict_after_successful_preflight_propagates_before_any_proof() {
    use PrivateSettlementCapsulePaddingV1::KiB16;
    let canonical = || {
        (
            ApsSettlementAccountsV1::with_algorithm(Algorithm::Ed25519),
            KiB16,
        )
    };
    let harness = Harness::new("preflight-reservation-conflict", [canonical(), canonical()]);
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
    // Pass A opens both legs' policies read-only before pass B's first preflight refuses.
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
        [4, 3, 1],
        "both read-only openings, then the refusal comes from leg 0's preflight"
    );
    assert_eq!(harness.wallet_index(), index);
}

mod withdraw;
