//! Reuse on three live pools. Each receive or signing call runs in a fresh process.
//! Only activation commitments, sealed receipts, new one-time addresses and the keys
//! needed for this call cross stdin. A resumed spender gets no previous note keys,
//! openings, paths, input secrets or dummy. The prover reopens the encrypted store.
use super::*;

#[path = "pool_reuse/overlap.rs"]
mod overlap;
#[path = "pool_reuse/paired.rs"]
mod paired;
use iroha_data_model::{
    nexus::{
        PrivateSettlementContextRequestV1, PrivateSettlementPoolKeyV1, PrivateSettlementReceiptV1,
    },
    sumeragi_finality::native_world_schema_family_v1,
};
use iroha_private_settlement::{
    FilePrivateSettlementWallet, PrivateSettlementBusinessTerms, PrivateSettlementReceiveKey,
    PrivateSettlementRestrictedOpening, PrivateSettlementWalletStorageError,
};
use wallet_input::NoteAddress;
use zeroize::{Zeroize as _, Zeroizing};

#[derive(Clone, Copy, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "integration_tests::private_onecall::Payment")]
enum Payment {
    Fund,
    Advance,
    Reuse,
    AdvanceAgain,
    Drain,
    Restored,
}

fn reimbursement(ordinal: usize) -> u128 {
    if ordinal == 0 { 5 } else { 0 }
}

impl Payment {
    // Coordinates in finalized public history, never in a supplied spending witness.
    fn source(self) -> Option<(usize, usize)> {
        match self {
            Self::Fund => None,
            Self::Advance => Some((0, 1)),
            Self::Reuse => Some((0, 0)),
            Self::AdvanceAgain => Some((2, 1)),
            Self::Drain => Some((3, 1)),
            Self::Restored => Some((2, 0)),
        }
    }

    fn data(self, i: usize) -> PrivateSettlementLegPrivateData {
        let mut data = default_private_settlement_leg_data(i);
        match self {
            Self::Fund => (),
            Self::Advance => {
                data.recipient = signing_key(0xc1 + i as u8);
                data.amount = if i == 0 { 2 } else { 7 };
            }
            Self::Reuse => {
                std::mem::swap(&mut data.payer, &mut data.recipient);
                data.amount = 25;
            }
            Self::AdvanceAgain => {
                data.payer = data.recipient;
                data.recipient = signing_key(0xc1 + i as u8);
                data.amount = 1;
            }
            Self::Drain => {
                // Spend the remaining change from AdvanceAgain. This payment
                // and Restored both authorize at the same post-backup cut.
                data.payer = data.recipient;
                data.recipient = signing_key(0xe1 + i as u8);
                data.amount = self.input_value(i) - reimbursement(i);
            }
            Self::Restored => {
                data.recipient = signing_key(0xd1 + i as u8);
                data.amount = 15;
            }
        }
        data
    }

    fn input_value(self, i: usize) -> u128 {
        let received = default_private_settlement_leg_data(i).amount;
        let reuse_change = received - 25 - reimbursement(i);
        match self {
            Self::Advance => 7,
            Self::Reuse => received,
            Self::AdvanceAgain => reuse_change,
            Self::Drain => reuse_change - 1 - reimbursement(i),
            Self::Restored => 25,
            Self::Fund => unreachable!("funding has no received input"),
        }
    }

    fn terms(self, i: usize, asset: AssetDefinitionId) -> PrivateSettlementBusinessTerms {
        let data = self.data(i);
        PrivateSettlementBusinessTerms {
            payer: AccountId::new(data.payer.public_key().clone()),
            recipient: AccountId::new(data.recipient.public_key().clone()),
            amount: data.amount,
            reimbursement: reimbursement(i),
            asset,
            memo: data.memo,
        }
    }
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "integration_tests::private_onecall::ReceiveKeys")]
pub(in super::super) struct Keys {
    view: [u8; 64],
    spending: [u8; 32],
}

impl Drop for Keys {
    fn drop(&mut self) {
        self.view.zeroize();
        self.spending.zeroize();
    }
}

impl Keys {
    pub(in super::super) fn generate() -> Self {
        Self {
            view: hybrid_view_secret(rand::random(), rand::random()),
            spending: rand::random(),
        }
    }

    pub(in super::super) fn address(&self) -> Result<NoteAddress> {
        Ok(NoteAddress {
            view: ivm_private_hybrid_recipient_public_key_v1(&self.view)?,
            authority: derive_note_authority_v1(&self.spending)?,
        })
    }

    pub(in super::super) fn borrow(&self) -> PrivateSettlementReceiveKey<'_> {
        PrivateSettlementReceiveKey {
            view: &self.view,
            spending: &self.spending,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "integration_tests::private_onecall::WalletAction")]
enum Action {
    Receive,
    Sponsor,
    Pay(Payment),
    Reconcile(Payment),
    RejectRollback,
    Reopen,
}

impl Action {
    // Each child receives only the exact public prefix for its role. Only the
    // last two calls in the disjoint case can carry the sixth receipt.
    fn accepts_history(self, concurrent: bool, receipts: usize) -> bool {
        use Payment::*;
        let last = if concurrent { 6 } else { 5 };
        let expected = match self {
            Self::Receive => return matches!(receipts, 1 | 3) || receipts == last,
            Self::Pay(Fund) => 0,
            Self::Sponsor | Self::Reopen | Self::Reconcile(Fund) | Self::Pay(Advance) => 1,
            Self::Pay(Reuse) if concurrent => 1,
            Self::Reconcile(Advance) | Self::Pay(Reuse) => 2,
            Self::RejectRollback | Self::Reconcile(Reuse) | Self::Pay(AdvanceAgain) => 3,
            Self::Reconcile(AdvanceAgain) | Self::Pay(Restored) => 4,
            Self::Pay(Drain) if concurrent => 4,
            Self::Reconcile(Drain) if concurrent => 5,
            Self::Pay(Drain) | Self::Reconcile(Drain) => return false,
            Self::Reconcile(Restored) => last,
        };
        receipts == expected
    }
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "integration_tests::private_onecall::WalletActionInput")]
struct Input {
    intent: PrivateSettlementProofIntentV1,
    original_openings: Vec<wallet::OriginalOpening>,
    pins: child::Pins,
    original_genesis: Vec<u8>,
    endpoint: String,
    account_chain_discriminant: u16,
    custody_path: String,
    deadline_unix_ms: u64,
    wallet_key: [u8; 32],
    action: Action,
    concurrent: bool,
    funding: Vec<[PrivacyCommitmentV1; 2]>,
    history: Vec<PrivateSettlementReceiptV1>,
    keys: Vec<Keys>,
    destinations: Vec<[NoteAddress; 3]>,
}

impl Drop for Input {
    fn drop(&mut self) {
        self.wallet_key.zeroize();
    }
}

fn distinct_payment_roles(
    terms: &PrivateSettlementBusinessTerms,
    intent: &PrivateSettlementProofIntentV1,
) -> bool {
    let sponsor = intent.sponsor();
    terms.payer != terms.recipient && &terms.payer != sponsor && &terms.recipient != sponsor
}

// The SDK honors Retry-After for a rate-limited context read only when the
// transport has an absolute deadline. All reads share the original step budget.
fn step_deadline(start: Instant, remaining: Duration) -> Result<Instant> {
    ensure!(
        !remaining.is_zero() && remaining <= COLD_CASE_LIMIT,
        "invalid or expired wallet case deadline"
    );
    Ok(start + remaining.min(FINALITY_TIMEOUT))
}

fn execute(input: &Input, phase: &mut &'static str) -> Result<()> {
    *phase = "initialization";
    let deadline = step_deadline(
        Instant::now(),
        Duration::from_millis(input.deadline_unix_ms.saturating_sub(child::unix_ms()?)),
    )?;
    let intent = &input.intent;
    let height = intent.authority_context_height;
    let mut verifier = child::pinned_verifier(&input.pins, intent, &input.original_genesis)?;
    let account = child::configured_client(
        &input.pins,
        intent,
        input.account_chain_discriminant,
        &input.endpoint,
    )?
    .with_request_deadline(deadline)
    .account_client()?;
    let limit = PrivateSettlementRunOptions::default().max_finality_proof_reads;
    ensure!((2..=u64::from(limit)).contains(&height));
    // One allowance for the entire chain, including any typed capacity refusals.
    // The SDK alone decides if a dispatch can be repeated under the same deadline.
    let remaining = std::sync::atomic::AtomicUsize::new(usize::from(limit));
    let selectors = PrivateSettlementContextRequestV1 {
        pools: intent
            .legs
            .iter()
            .map(|leg| PrivateSettlementPoolKeyV1 {
                pool_id: leg.pool_id,
                route: leg.route,
            })
            .collect(),
    };
    let legs = PARTICIPANT_COUNT;
    let stages = matches!(input.action, Action::Pay(_));
    let receives = matches!(input.action, Action::Receive | Action::Sponsor);
    ensure!(
        selectors.pools.len() == legs
            && input.original_openings.len() == legs
            && input.funding.len() == legs
            && input.destinations.len() == if stages { legs } else { 0 }
            && input.keys.len() == if stages || receives { legs } else { 0 }
            && input
                .action
                .accepts_history(input.concurrent, input.history.len())
            && input
                .history
                .iter()
                .all(|receipt| receipt.validate_shape().is_ok() && receipt.legs.len() == legs)
            && Instant::now() < deadline,
        "invalid pool reuse input or expired case"
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (tip, contexts) = runtime.block_on(async {
        let mut tip = None;
        for h in 1..=height {
            *phase = "finality_read";
            let Some(response) = account
                .read_private_settlement_finality_proof_response_async(
                    NonZeroU64::new(h).unwrap(),
                    &remaining,
                )
                .await?
            else {
                *phase = "read_limit";
                return Err(eyre!("wallet finality read allowance exhausted"));
            };
            *phase = "finality_decode";
            let proof = response.decode_checked()?;
            ensure!(proof.height() == h);
            *phase = "finality_verify";
            tip = Some(verifier.verify(&proof)?);
        }
        *phase = "context_read";
        let contexts = account
            .get_private_settlement_context_async(
                NonZeroU64::new(height).unwrap(),
                selectors.clone(),
            )
            .await?;
        Ok::<_, eyre::Report>((tip.ok_or_else(|| eyre!("certified tip missing"))?, contexts))
    })?;
    *phase = "context_verify";
    let schemas = native_world_schema_family_v1();
    contexts.verify(intent.network_id, schemas.as_slice(), &selectors, &tip)?;
    let selected = contexts
        .contexts
        .iter()
        .enumerate()
        .map(|(i, proof)| {
            let selected = proof.verify(
                intent.network_id,
                schemas.as_slice(),
                selectors.pools[i],
                &tip,
            )?;
            selected.verify_intent(intent, u8::try_from(i)?)?;
            Ok::<_, eyre::Report>(selected)
        })
        .collect::<Result<Vec<_>>>()?;
    *phase = "wallet";
    let wallet = FilePrivateSettlementWallet::open(
        &input.custody_path,
        &input.wallet_key,
        wallet::MAX_WALLET_INDEX_BYTES,
    )?;
    for (i, selected) in selected.iter().enumerate() {
        let ordinal = u8::try_from(i)?;
        let cut = selected.pool_cut();
        if let Some(receipt) = input.history.last() {
            cut.verify_receipt(receipt)?;
        }
        let previous = wallet.pool_cursor(intent.network_id, cut.key())?;
        let start = match &previous {
            None => 0,
            Some(position) => {
                ensure!(position.epoch >= 1 && position.tree_size == 2 + 3 * (position.epoch - 1));
                usize::try_from(position.epoch - 1)?
            }
        };
        ensure!(start <= input.history.len());
        if input.action == Action::Pay(Payment::Restored) {
            ensure!(
                start == 3
                    && input.history.len() == 4
                    && previous
                        .as_ref()
                        .is_some_and(|p| p.height == input.history[2].finalized_height)
                    && height == input.history[3].finalized_height,
                "restore must advance from the closed backup before authorization"
            );
        }
        let original = &input.original_openings[i];
        let opening = || PrivateSettlementRestrictedOpening {
            governance: original.governance.clone(),
            policy: original.policy.clone(),
        };
        let terms = |payment: Payment| {
            payment.terms(i, original.governance.body.asset_definition_id.clone())
        };
        let source =
            |row: usize, slot: usize| input.history[row].legs[i].delta.output_commitments[slot];
        let reject = |commitment| {
            wallet.stage_received(
                cut,
                &tip,
                commitment,
                intent,
                ordinal,
                &terms(Payment::Reuse),
                opening(),
                |_, _| panic!("an unavailable note reached the controller"),
            )
        };
        if input.action == Action::RejectRollback {
            ensure!(start == 1 && input.history.len() == 3);
            ensure!(matches!(
                reject(source(0, 0)),
                Err(PrivateSettlementWalletStorageError::IncompleteHistory)
            ));
        }
        // A reopened cursor at this height must still match the full certified
        // frontier and context. Only the first scan supplies activation leaves.
        if previous
            .as_ref()
            .is_some_and(|position| position.height == height)
        {
            ensure!(start == input.history.len());
        }
        let funding: &[PrivacyCommitmentV1] = if previous.is_none() {
            &input.funding[i]
        } else {
            &[]
        };
        let scan_keys = match input.action {
            Action::Receive | Action::Sponsor => vec![input.keys[i].borrow()],
            _ => Vec::new(),
        };
        let cursor = wallet.scan_pool(cut, &tip, funding, &input.history[start..], &scan_keys)?;
        ensure!(
            cursor.height == height
                && cursor.epoch == cut.pool().epoch
                && cursor.tree_size == cut.pool().tree_size
                && cursor.epoch == 1 + input.history.len() as u64
        );
        match input.action {
            Action::Receive | Action::Reopen => ensure!(cursor.spendable == 1),
            Action::Reconcile(payment) => {
                ensure!(
                    cursor.spendable
                        == usize::from(!matches!(payment, Payment::Advance | Payment::Drain))
                );
            }
            Action::Sponsor => {
                ensure!(cursor.spendable == usize::from(i == 0));
                if i != 0 {
                    ensure!(matches!(
                        reject(source(0, 2)),
                        Err(PrivateSettlementWalletStorageError::Missing)
                    ));
                }
            }
            Action::RejectRollback => {
                ensure!(cursor.spendable == 0);
                ensure!(matches!(
                    reject(source(0, 0)),
                    Err(PrivateSettlementWalletStorageError::Missing)
                ));
            }
            Action::Pay(payment) => {
                let data = payment.data(i);
                let terms = terms(payment);
                let governance = &original.governance;
                let destinations = &input.destinations[i];
                ensure!(distinct_payment_roles(&terms, intent));
                ensure!(input.keys[i].address()?.view == destinations[1].view);
                if let Some((row, slot)) = payment.source() {
                    ensure!(row < start && cursor.spendable == 1);
                    let commitment = source(row, slot);
                    wallet.stage_received(
                        cut,
                        &tip,
                        commitment,
                        intent,
                        ordinal,
                        &terms,
                        opening(),
                        |inputs, nullifiers| {
                            ensure!(
                                inputs.len() == 2
                                    && inputs[0].active
                                    && inputs[0].commitment == commitment
                            );
                            ensure!(!inputs[1].active && inputs[1].value == 0);
                            let expected = payment.input_value(i);
                            ensure!(inputs[0].value == expected);
                            let signed = wallet_input::sign_wallet_leg(
                                intent,
                                i,
                                governance,
                                &data,
                                None,
                                Some(destinations),
                                inputs,
                                nullifiers,
                            )?;
                            ensure!(
                                signed
                                    .outputs
                                    .iter()
                                    .map(|output| output.note.value)
                                    .sum::<u128>()
                                    == expected
                            );
                            Ok(signed)
                        },
                    )?;
                } else {
                    ensure!(input.history.is_empty() && cursor.spendable == 0);
                    let funding =
                        private_settlement_funding(intent.network_id, governance, i, &data)?;
                    let signed = wallet_input::authorize_with_account_leg(
                        intent,
                        i,
                        governance,
                        &data,
                        funding,
                        None,
                        Some(destinations),
                    )?;
                    wallet.stage_authorized(intent, ordinal, &terms, opening(), signed)?;
                }
                wallet.watch_outputs(intent, ordinal, &[input.keys[i].borrow()])?;
            }
        }
    }
    Ok(())
}

pub(in super::super) fn wallet_error_category(error: &eyre::Report) -> &'static str {
    use std::io::ErrorKind;
    if error.is::<iroha::client::PrivateSettlementAdmissionError>() {
        return "admission";
    }
    if let Some(response) = error.downcast_ref::<iroha::client::NativeReadHttpError>() {
        return match response.status() {
            409 => "http_409",
            429 => "http_429",
            503 => "http_503",
            _ => "http_other",
        };
    }
    let mut category = "other";
    for cause in error.chain() {
        if let Some(http) = cause.downcast_ref::<reqwest::Error>() {
            if http.is_timeout() {
                return "timeout";
            }
            if http.is_connect() {
                category = "connection";
            }
        }
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            match io.kind() {
                ErrorKind::TimedOut => return "timeout",
                ErrorKind::ConnectionRefused
                | ErrorKind::ConnectionReset
                | ErrorKind::ConnectionAborted
                | ErrorKind::NotConnected
                | ErrorKind::BrokenPipe
                | ErrorKind::UnexpectedEof => category = "connection",
                _ => {}
            }
        }
    }
    category
}

#[test]
fn wallet_child_classifies_only_typed_errors() {
    use std::io::{Error, ErrorKind};
    for (kind, expected) in [
        (ErrorKind::TimedOut, "timeout"),
        (ErrorKind::ConnectionReset, "connection"),
        (ErrorKind::InvalidData, "other"),
    ] {
        let err = eyre::Report::new(Error::new(kind, "private")).wrap_err("private");
        assert_eq!(wallet_error_category(&err), expected);
    }
    let refusal = iroha::client::PrivateSettlementAdmissionError::SponsorQuotaExceeded;
    assert_eq!(wallet_error_category(&eyre!(refusal)), "admission");
    for (status, category) in [
        (409, "http_409"),
        (429, "http_429"),
        (503, "http_503"),
        (403, "http_other"),
    ] {
        let reply =
            iroha::client::NativeReadHttpError::new(reqwest::StatusCode::from_u16(status).unwrap());
        assert_eq!(
            wallet_error_category(&eyre!(reply).wrap_err("private")),
            category
        );
    }
    assert_eq!(wallet_error_category(&eyre!("HTTP 503")), "other");
    assert_eq!(wallet_error_category(&eyre!("connection reset")), "other");
}

#[test]
#[ignore = "bounded stdin wallet child of the N=3 pool reuse test"]
fn pool_reuse_child() -> Result<()> {
    // The test runner must never render an SDK report containing private data.
    thread::Builder::new()
        .name("pool-reuse-wallet".into())
        .stack_size(TEST_STACK_BYTES)
        .spawn(|| {
            let mut phase = "input";
            read_and_execute(&mut phase).map_err(|error| {
                eprintln!(
                    "APS_N16_FAILURE_V1 phase={phase} category={}",
                    wallet_error_category(&error)
                );
                eyre!("wallet child failed")
            })
        })?
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

fn read_and_execute(phase: &mut &'static str) -> Result<()> {
    let mut bytes = Zeroizing::new(Vec::new());
    std::io::stdin()
        .take(child::CHILD_INPUT_MAX + 1)
        .read_to_end(&mut bytes)?;
    ensure!(!bytes.is_empty() && bytes.len() as u64 <= child::CHILD_INPUT_MAX);
    let input: Input =
        norito::decode_canonical_with_limits(&bytes, norito::canonical_decode_limits(bytes.len()))?;
    drop(bytes);
    execute(&input, phase)
}

fn wallet_child_filter() -> Result<String> {
    let module = module_path!()
        .split_once("::")
        .ok_or_else(|| eyre!("nested test module required"))?
        .1;
    Ok(format!("{module}::pool_reuse_child"))
}

#[test]
fn wallet_child_invalid_input_fails_with_only_the_closed_diagnostic() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = child::run_child(
        &runtime,
        &wallet_child_filter()?,
        b"invalid-input-canary",
        Instant::now() + FINALITY_TIMEOUT,
    );
    let Err(error) = result else {
        return Err(eyre!("invalid input accepted"));
    };
    let message = format!("{error:#}");
    ensure!(message.contains("fresh cold SDK child failed"));
    ensure!(message.ends_with("APS_N16_FAILURE_V1 phase=input category=other"));
    ensure!(!message.contains("canary"));
    Ok(())
}

pub(in super::super) struct Store {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
}

// The system temp parent can use an OS alias (e.g. /var on macOS). Resolve it
// before creating custody, so every backup can use strict, no-follow opens.
pub(in super::super) fn wallet_directory(parent: &std::path::Path) -> Result<tempfile::TempDir> {
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(parent.canonicalize()?)?;
    PrivateDirectory::open_exact(directory.path())?;
    Ok(directory)
}

impl Store {
    pub(in super::super) fn new(path: PathBuf) -> Self {
        Self {
            path,
            key: Zeroizing::new(rand::random()),
        }
    }

    pub(in super::super) fn reopen(&self) -> Result<FilePrivateSettlementWallet> {
        Ok(FilePrivateSettlementWallet::open(
            &self.path,
            &self.key,
            wallet::MAX_WALLET_INDEX_BYTES,
        )?)
    }

    // Copy only a closed store's bounded authenticated envelope. No artifacts, prepared
    // requests, active lock files or unencrypted inputs survive in this backup.
    pub(in super::super) fn copy_to(&self, path: PathBuf) -> Result<Self> {
        const ENVELOPE: &str = "authorized-inputs.wallet";
        let source = PrivateDirectory::open_exact(&self.path)?;
        let bytes = source.read(ENVELOPE, wallet::MAX_WALLET_INDEX_BYTES + 28)?;
        let dest = PrivateDirectory::open_or_create(&path)?;
        dest.write_atomic(ENVELOPE, &bytes, iroha_fs::PublishMode::CreateNew)?;
        Ok(Self {
            path,
            key: self.key.clone(),
        })
    }
}

// Convergence compares commitments and counts. It does not imply that the
// replicas published those values at the selected height.
fn require_reuse_cut(validators: &[FaultStateObservationV1], height: u64) -> Result<()> {
    ensure!(
        validators.len() == TopologyShape::new(PARTICIPANT_COUNT).process_count()
            && validators
                .iter()
                .enumerate()
                .all(|(index, peer)| { peer.peer_index == index && peer.height == height }),
        "wallet reuse requires all validators at the selected cut"
    );
    Ok(())
}

#[test]
fn pool_reuse_requires_every_validator_at_the_selected_height() {
    let mut peers = (0..16)
        .map(|i| fault_observation_fixture(i, '1', 0))
        .collect::<Vec<_>>();
    for peer in &mut peers {
        peer.height = 7;
    }
    require_reuse_cut(&peers, 7).unwrap();
    assert!(require_reuse_cut(&peers, 8).is_err());
    assert!(require_reuse_cut(&peers[..15], 7).is_err());
    peers[15].height = 6;
    assert!(require_reuse_cut(&peers, 7).is_err());
    peers[15].height = 7;
    peers[15].peer_index = 14;
    assert!(require_reuse_cut(&peers, 7).is_err());
}

struct Staged {
    manifest: AtomicPrivateSettlementV1,
    terms: Vec<PrivateSettlementBusinessTerms>,
    recipient: Vec<Keys>,
    sponsor: Vec<Keys>,
}

struct Journey<'a> {
    network: &'a Network,
    runtime: &'a tokio::runtime::Runtime,
    sponsor: &'a Client,
    governed: Vec<GovernedLeg>,
    committees: Vec<CommitteeEndpoints>,
    funded_height: u64,
    expiry: u64,
    concurrent: bool,
    funding: Vec<[PrivacyCommitmentV1; 2]>,
    history: Vec<PrivateSettlementReceiptV1>,
    wallet_ms: Vec<f64>,
    pids: BTreeSet<u32>,
    deadline: Instant,
    deadline_ms: u64,
}

impl Journey<'_> {
    fn confirm_cursor(&self, store: &Store, height: u64, action: Action) -> Result<()> {
        // Reopen again after the child and the proof owner have both exited.
        let wallet = store.reopen()?;
        let count = u64::try_from(self.history.len())?;
        let mut verified_position = None;
        for (i, leg) in self.governed.iter().enumerate() {
            let cursor = wallet
                .pool_cursor(
                    self.network.network_id(),
                    PrivateSettlementPoolKeyV1 {
                        route: leg.route,
                        pool_id: leg.governance.body.pool_id,
                    },
                )?
                .ok_or_else(|| eyre!("durable pool cursor absent"))?;
            let expected = match action {
                Action::Sponsor => usize::from(i == 0),
                Action::Reconcile(Payment::Advance | Payment::Drain) | Action::RejectRollback => 0,
                _ => 1,
            };
            ensure!(
                cursor.height == height
                    && cursor.epoch == count + 1
                    && cursor.tree_size == count * 3 + 2
                    && cursor.spendable == expected,
                "unexpected durable cursor or available-note count"
            );
            verified_position = Some((cursor.height, cursor.epoch, cursor.tree_size));
        }
        let (height, epoch, tree_size) =
            verified_position.ok_or_else(|| eyre!("no pool cursor"))?;
        let step = match action {
            Action::Pay(_) => return Err(eyre!("a payment must be scanned after execution")),
            Action::Reconcile(Payment::Fund) => "original",
            Action::Reconcile(Payment::Advance) => "change",
            Action::Reconcile(Payment::Reuse) => "received",
            Action::Reconcile(Payment::AdvanceAgain) => "change_again",
            Action::Reconcile(Payment::Drain) => "drain",
            Action::Reconcile(Payment::Restored) => "restored",
            Action::Sponsor => "reimbursement_and_cover",
            Action::Receive => "received_scan",
            Action::Reopen => "reopened",
            Action::RejectRollback => "rollback_refused",
        };
        println!(
            "APS_N16_V1 step={step} verified=true height={height} pools={} epoch={epoch} tree_size={tree_size} settlements={count}",
            self.governed.len(),
        );
        Ok(())
    }

    fn invoke(
        &mut self,
        store: &Store,
        action: Action,
        keys: Vec<Keys>,
        destinations: Vec<[NoteAddress; 3]>,
    ) -> Result<AtomicPrivateSettlementV1> {
        let height = self
            .sponsor
            .client()
            .get_privacy_capabilities()?
            .committed_height;
        ensure!(
            height
                == self
                    .history
                    .last()
                    .map_or(self.funded_height, |receipt| receipt.finalized_height),
            "wallet context differs from the last completed cut"
        );
        let manifest = proof_manifest(
            self.network.network_id(),
            height,
            // The intent has no nonce. Give disjoint same-cut business
            // authorizations distinct signed expiries inside the policy.
            if self.concurrent && matches!(action, Action::Pay(Payment::Advance | Payment::Drain)) {
                self.expiry
                    .checked_sub(1)
                    .ok_or_else(|| eyre!("invalid expiry"))?
            } else {
                self.expiry
            },
            &self.governed,
        )?;
        let original_genesis = self.network.genesis().0.encode_wire()?;
        let input = Input {
            intent: manifest.proof_intent(),
            original_openings: wallet::original_openings(&self.governed),
            pins: child::Pins::from_network(self.network, &original_genesis)?,
            original_genesis,
            endpoint: self.sponsor.client().endpoint().to_string(),
            account_chain_discriminant: self.sponsor.client().account_chain_discriminant(),
            custody_path: store
                .path
                .to_str()
                .ok_or_else(|| eyre!("invalid wallet path"))?
                .to_owned(),
            deadline_unix_ms: self.deadline_ms,
            wallet_key: *store.key,
            action,
            concurrent: self.concurrent,
            funding: self.funding.clone(),
            history: self.history.clone(),
            keys,
            destinations,
        };
        let bytes = Zeroizing::new(norito::encode_canonical(&input)?);
        drop(input);
        let (pid, _, _) = child::run_child(
            self.runtime,
            &wallet_child_filter()?,
            &bytes,
            self.deadline.min(Instant::now() + FINALITY_TIMEOUT),
        )?;
        ensure!(pid != std::process::id() && self.pids.insert(pid));
        ensure!(
            self.sponsor
                .client()
                .get_privacy_capabilities()?
                .committed_height
                == height,
            "the selected cut advanced during the wallet step"
        );
        if !matches!(action, Action::Pay(_)) {
            self.confirm_cursor(store, height, action)?;
        }
        Ok(manifest)
    }

    fn stage(&mut self, store: &Store, payment: Payment) -> Result<Staged> {
        let mut recipient = Vec::new();
        let mut change = Vec::new();
        let mut sponsor = Vec::new();
        let mut destinations = Vec::new();
        let mut distinct = BTreeSet::new();
        for _ in 0..PARTICIPANT_COUNT {
            let [r, c, s] = [Keys::generate(), Keys::generate(), Keys::generate()];
            let addresses = [r.address()?, c.address()?, s.address()?];
            for key in addresses.clone() {
                ensure!(distinct.insert(key.view.x25519) && distinct.insert(key.authority));
            }
            destinations.push(addresses);
            recipient.push(r);
            change.push(c);
            sponsor.push(s);
        }
        let action = Action::Pay(payment);
        let manifest = self.invoke(store, action, change, destinations)?;
        let terms = self
            .governed
            .iter()
            .enumerate()
            .map(|(i, leg)| payment.terms(i, leg.governance.body.asset_definition_id.clone()))
            .collect();
        Ok(Staged {
            manifest,
            terms,
            recipient,
            sponsor,
        })
    }

    fn owner(
        &self,
        store: &Store,
        staged: &Staged,
        deadline: Instant,
    ) -> Result<(Client, benchmark_one_call::Case)> {
        // Each proof owner runs on a new runtime. Don't inherit idle committee
        // connections from a dropped runtime or share the peer's status pool.
        // Keep the endpoint, signer, peer policy and original deadline fixed.
        let client = self
            .network
            .peers()
            .first()
            .ok_or_else(|| eyre!("sponsor peer absent"))?
            .client_for(
                self.sponsor.account_client().authority(),
                self.sponsor.client().key_pair().private_key().clone(),
            )
            .with_request_deadline(deadline)?;
        ensure!(
            client.client().endpoint() == self.sponsor.client().endpoint()
                && client.account_client().authority() == self.sponsor.account_client().authority()
        );
        let proof_owner = benchmark_one_call::Case::from_staged_wallet(
            self.network,
            &client,
            &self.committees,
            &staged.manifest,
            None,
            store.reopen()?,
            staged.terms.clone(),
            tempfile::tempdir_in(self.network.env_dir())?,
            None,
        )?
        .require_same_promotion_height();
        Ok((client, proof_owner))
    }

    fn pay(&mut self, store: &Store, payment: Payment) -> Result<(Vec<Keys>, Vec<Keys>)> {
        let staged = self.stage(store, payment)?;
        let manifest = &staged.manifest;
        let before = wait_for_converged_fault_state_snapshot(self.network, "reuse-before")?;
        require_reuse_cut(&before.validators, manifest.authority_context_height)?;
        let started = Instant::now();
        let deadline = step_deadline(started, self.deadline.saturating_duration_since(started))?;
        let (client, proof_owner) = self.owner(store, &staged, deadline)?;
        let applied = proof_owner.measure(
            self.network,
            &client,
            &self.governed,
            &self.committees,
            started,
        )?;
        ensure!(applied.proof_bytes == 3 * 2_527_280);
        ensure!(wait_for_identical_receipt(self.network, manifest.bundle_id)? == applied.receipt);
        // An exact retransmission must preserve the receipt, fee balance and every
        // financial table, in addition to the once-only transition count below.
        let after = observe_idempotent_finalized_retry(
            self.sponsor,
            self.network,
            &applied.receipt.manifest,
            &applied.submit,
            &applied.receipt,
        )?;
        ensure!(after.validators.len() == 16);
        ensure_fault_state_finalized_once(&before, &after, PARTICIPANT_COUNT)?;
        ensure_exact_private_settlement_carrier_fee(
            &applied.fee_before_finalization,
            &sponsor_nexus_fee_balance(self.sponsor)?,
            "reuse Finalize",
        )?;
        let anchor = 1 + u64::try_from(self.history.len())?;
        let height = self.reconcile(store, payment, &applied.receipt, anchor)?;
        self.wallet_ms.push(applied.end_to_end);
        println!(
            "APS_N16_FINALIZED_V1 height={height} validators={} proof_bytes={} exactly_once=true",
            after.validators.len(),
            applied.proof_bytes,
        );
        Ok((staged.recipient, staged.sponsor))
    }

    fn reconcile(
        &mut self,
        store: &Store,
        payment: Payment,
        receipt: &PrivateSettlementReceiptV1,
        anchor: u64,
    ) -> Result<u64> {
        ensure!(receipt.legs.len() == PARTICIPANT_COUNT);
        for (i, leg) in receipt.legs.iter().enumerate() {
            ensure!(leg.delta.anchor_epoch == anchor);
            ensure!(!self.history.iter().any(|r| {
                r.legs[i]
                    .delta
                    .nullifiers
                    .iter()
                    .any(|nullifier| leg.delta.nullifiers.contains(nullifier))
            }));
        }
        let height = receipt.finalized_height;
        self.history.push(receipt.clone());
        // Reopen in a fresh process and authenticate where the outputs
        // entered the tree after the original Finalize.
        let scanned = self.invoke(store, Action::Reconcile(payment), vec![], vec![])?;
        ensure!(scanned.authority_context_height == height);
        Ok(height)
    }
}

/// The two members of each pair share one dispatch origin. The observer
/// releases the recipient only after the change wallet has settled.
fn verify_disjoint_times(times: &[f64]) -> Result<()> {
    let [_, first_change, restarted, _, second_change, restored] = times else {
        return Err(eyre!("expected six SDK settlement times"));
    };
    ensure!(
        times.iter().all(|&ms| ms.is_finite() && ms > 0.0)
            && first_change < restarted
            && second_change < restored,
        "invalid or out-of-order SDK settlement times"
    );
    Ok(())
}

pub(in super::super) fn run(case: WalletRecovery) -> Result<()> {
    let (context, concurrent, cadence) = match case {
        WalletRecovery::Serial => (
            "atomic_private_settlement_n3_wallet_pool_reuse",
            false,
            REAL_PROCESS_BLOCK_CADENCE,
        ),
        WalletRecovery::Disjoint => (
            "atomic_private_settlement_n3_disjoint_wallet_recovery",
            true,
            REAL_PROCESS_BLOCK_CADENCE,
        ),
        WalletRecovery::TimedDisjoint => (
            "atomic_private_settlement_n3_disjoint_wallet_times",
            true,
            REAL_PROCESS_BENCHMARK_BLOCK_CADENCE,
        ),
    };
    let shape = TopologyShape::new(PARTICIPANT_COUNT);
    shape.validate()?;
    let builder = n3_experiment_builder(shape, cadence, Vec::new()).with_base_seed(format!(
        "pool-reuse-{}",
        hex::encode(rand::random::<[u8; 16]>())
    ));
    ensure!(builder.configured_block_cadence() == Some(cadence));
    let started = Instant::now();
    let startup = sandbox::start_network_blocking_or_skip(builder, context)?;
    let (network, runtime) = sandbox::enforce_network_start_requirement(startup, context)?
        .ok_or_else(|| eyre!("the sixteen-process wallet network was skipped"))?;
    let result = (|| -> Result<_> {
        verify_controller_readiness(
            &network,
            &runtime,
            Some(started + network.peer_startup_timeout()),
        )?;
        let mut validators = BTreeSet::new();
        for peer in network.all_peers() {
            let pid = runtime
                .block_on(peer.process_id())
                .ok_or_else(|| eyre!("validator process absent"))?;
            ensure!(pid != std::process::id() && validators.insert(pid));
        }
        ensure!(validators.len() == 16);
        let sponsor = network.client();
        prepare_participant_assets(&network, shape)?;
        let height = require_genesis_private_note_profile(&sponsor)?;
        let expiry = height + 1000;
        let routes = routes_from_network(&network, shape)?;
        let governed = governed_legs(&routes, height, expiry)?;
        let committees = committees_from_network(&network, shape, &routes)?;
        let data = (0..PARTICIPANT_COUNT)
            .map(default_private_settlement_leg_data)
            .collect::<Vec<_>>();
        let funding = governed
            .iter()
            .enumerate()
            .map(|(i, leg)| {
                Ok(
                    private_settlement_funding(network.network_id(), &leg.governance, i, &data[i])?
                        .activation_commitments(),
                )
            })
            .collect::<Result<Vec<_>>>()?;
        let funded_height = activate_governed_private_pools(
            &sponsor,
            network.network_id(),
            &governed,
            &data,
            expiry,
        )?;
        // The sponsor observed its own activation. Wait for the other
        // validators before starting the first wallet's exact-cut read.
        let funded = wait_for_converged_fault_state_snapshot(&network, "reuse-funded")?;
        require_reuse_cut(&funded.validators, funded_height)?;
        // The timed case also separates the server time and refusals of each route.
        let routes = matches!(case, WalletRecovery::TimedDisjoint)
            .then(|| benchmark_one_call::route_metrics::RouteMetrics::read(&network, &runtime))
            .transpose()?;
        let mut journey = Journey {
            network: &network,
            runtime: &runtime,
            sponsor: &sponsor,
            governed,
            committees,
            funded_height,
            expiry,
            concurrent,
            funding,
            history: Vec::new(),
            wallet_ms: Vec::new(),
            pids: BTreeSet::new(),
            deadline: started + COLD_CASE_LIMIT,
            deadline_ms: child::unix_ms()?
                .checked_add(
                    COLD_CASE_LIMIT
                        .saturating_sub(started.elapsed())
                        .as_millis()
                        .try_into()?,
                )
                .ok_or_else(|| eyre!("wallet deadline overflow"))?,
        };
        let directory = wallet_directory(network.env_dir())?;
        let a = Store::new(directory.path().join("a"));
        let b = Store::new(directory.path().join("b"));
        let reimbursement = Store::new(directory.path().join("sponsor"));
        let (received, sponsor_keys) = journey.pay(&a, Payment::Fund)?;
        journey.invoke(&b, Action::Receive, received, vec![])?;
        journey.invoke(&reimbursement, Action::Sponsor, sponsor_keys, vec![])?;
        let stale = b.copy_to(directory.path().join("stale-backup"))?;
        journey.invoke(&b, Action::Reopen, vec![], vec![])?;
        let received = if concurrent {
            journey.pair(&a, Payment::Advance, &b, Payment::Reuse)?
        } else {
            journey.pay(&a, Payment::Advance)?;
            journey.pay(&b, Payment::Reuse)?.0
        };
        journey.invoke(&a, Action::Receive, received, vec![])?;
        let backup = a.copy_to(directory.path().join("backup"))?;
        journey.invoke(&stale, Action::RejectRollback, vec![], vec![])?;
        journey.pay(&b, Payment::AdvanceAgain)?;
        // Restore the older encrypted envelope into an empty directory. Its cursor
        // must catch up using the fourth receipt before the final authorization.
        let restored = backup.copy_to(directory.path().join("restored"))?;
        let received = if concurrent {
            journey.pair(&b, Payment::Drain, &restored, Payment::Restored)?
        } else {
            journey.pay(&restored, Payment::Restored)?.0
        };
        // A new recipient starts at the sorted activation commitments and verifies
        // the complete history, including the restored wallet's final transaction.
        let destination = Store::new(directory.path().join("destination"));
        journey.invoke(&destination, Action::Receive, received, vec![])?;
        let (payments, processes) = if concurrent { (6, 18) } else { (5, 16) };
        ensure!(journey.history.len() == payments && journey.pids.len() == processes);
        ensure!(journey.wallet_ms.len() == payments);
        ensure!(Instant::now() < journey.deadline);
        if let Some(before) = routes {
            let after = benchmark_one_call::route_metrics::RouteMetrics::read(&network, &runtime)?;
            for line in after.since(&before)?.report("wallet-journey") {
                println!("{line}");
            }
        }
        let heights = journey
            .history
            .iter()
            .map(|r| r.finalized_height)
            .collect::<Vec<_>>();
        Ok((heights, journey.wallet_ms))
    })();
    runtime.block_on(network.shutdown());
    let (heights, wallet_ms) = result?;
    if matches!(case, WalletRecovery::TimedDisjoint) {
        for peer in network.all_peers() {
            ensure!(
                runtime.block_on(peer.process_id()).is_none(),
                "validator still running"
            );
        }
        verify_disjoint_times(&wallet_ms)?;
        let genesis: Hash = network.genesis().0.hash().into();
        let bytes: &[u8; Hash::LENGTH] = genesis.as_ref();
        println!(
            "APS_N16_TIMING_V1 genesis={} cadence_ms={} heights={heights:?} wallet_ms={wallet_ms:?}",
            hex::encode(bytes),
            cadence.as_millis(),
        );
    }
    Ok(())
}

#[test]
fn disjoint_clocks_compare_only_members_of_the_same_pair() {
    let times = [10.0, 2.0, 3.0, 7.0, 1.0, 2.0];
    verify_disjoint_times(&times).unwrap();
    assert!(verify_disjoint_times(&times[..5]).is_err());
    for (index, value) in [
        (0, 0.0),
        (2, 2.0),
        (3, f64::NAN),
        (4, 3.0),
        (5, f64::INFINITY),
    ] {
        let mut invalid = times;
        invalid[index] = value;
        assert!(verify_disjoint_times(&invalid).is_err());
    }
}

#[test]
fn pool_reuse_context_retries_share_the_original_deadline() -> Result<()> {
    let start = Instant::now();
    ensure!(step_deadline(start, COLD_CASE_LIMIT)? == start + FINALITY_TIMEOUT);
    let last = Duration::from_millis(1);
    ensure!(step_deadline(start, last)? == start + last);
    ensure!(step_deadline(start, Duration::ZERO).is_err());
    ensure!(step_deadline(start, COLD_CASE_LIMIT + last).is_err());
    Ok(())
}

#[test]
fn pool_reuse_resolves_the_temp_parent_before_creating_private_custody() -> Result<()> {
    let parent = tempfile::tempdir()?;
    let alias = parent.path().join("temp-parent");
    std::os::unix::fs::symlink(".", &alias)?;
    let directory = wallet_directory(&alias)?;
    ensure!(directory.path().parent() == Some(parent.path().canonicalize()?.as_path()));
    ensure!(directory.path().metadata()?.permissions().mode() & 0o777 == 0o700);
    let link = directory.path().join("linked-store");
    std::os::unix::fs::symlink(".", &link)?;
    ensure!(PrivateDirectory::open_exact(link).is_err());
    Ok(())
}

#[test]
fn pool_reuse_authorizations_bind_distinct_roles_and_conserve_inputs() -> Result<()> {
    use iroha_core_privacy::privacy_engines::atomic_private_settlement::inspect_atomic_private_settlement_authorized_leg_v1;
    use iroha_private_settlement::PrivateSettlementWallet as _;

    let (manifest, governed) = component_fixture_v1(16)?;
    let intent = manifest.proof_intent();
    let root = wallet_directory(&std::env::temp_dir())?;
    let store = Store::new(root.path().join("original"));
    let wallet = store.reopen()?;
    for (i, leg) in governed.iter().enumerate() {
        let data = Payment::Fund.data(i);
        let governance = &leg.governance;
        let funding = private_settlement_funding(intent.network_id, governance, i, &data)?;
        let destinations = [
            Keys::generate().address()?,
            Keys::generate().address()?,
            Keys::generate().address()?,
        ];
        let signed = wallet_input::authorize_with_account_leg(
            &intent,
            i,
            governance,
            &data,
            funding,
            None,
            Some(&destinations),
        )?;
        let ordinal = u8::try_from(i)?;
        inspect_atomic_private_settlement_authorized_leg_v1(&intent, ordinal, &signed)?;
        let plaintext = signed.plaintext();
        let roles = [&plaintext.recipient, &plaintext.payer, &plaintext.sponsor];
        ensure!(roles.into_iter().collect::<BTreeSet<_>>().len() == 3);
        for (slot, output) in plaintext.outputs.iter().enumerate() {
            ensure!(
                output.recipient_view_key == destinations[slot].view
                    && output.note.spending_authority == destinations[slot].authority
                    && &output.view_key_authorization.body.authorized_account == roles[slot]
            );
        }
        ensure!(plaintext.outputs[1].note.value == 7);
        ensure!(plaintext.outputs[2].note.active == (i == 0));
        let terms = Payment::Fund.terms(i, governance.body.asset_definition_id.clone());
        ensure!(&plaintext.sponsor == intent.sponsor());
        ensure!(distinct_payment_roles(&terms, &intent));
        for (payer, recipient) in [
            (intent.sponsor(), &terms.recipient),
            (&terms.payer, intent.sponsor()),
            (&terms.payer, &terms.payer),
        ] {
            let collision = PrivateSettlementBusinessTerms {
                payer: payer.clone(),
                recipient: recipient.clone(),
                ..terms.clone()
            };
            ensure!(!distinct_payment_roles(&collision, &intent));
        }
        wallet.stage_authorized(
            &intent,
            ordinal,
            &terms,
            PrivateSettlementRestrictedOpening {
                governance: governance.clone(),
                policy: leg.policy.clone(),
            },
            signed,
        )?;
    }
    drop(wallet);
    let restored = store.copy_to(root.path().join("restored"))?.reopen()?;
    for (i, leg) in governed.iter().enumerate() {
        let asset = &leg.governance.body.asset_definition_id;
        let terms = Payment::Fund.terms(i, asset.clone());
        let staged = restored.reserve_or_reopen([9; 32], &intent, u8::try_from(i)?, &terms)?;
        let plaintext = staged.plaintext();
        let advanced = Payment::Advance.terms(i, asset.clone());
        ensure!(advanced.amount + advanced.reimbursement == plaintext.outputs[1].note.value);
        let reused = Payment::Reuse.terms(i, asset.clone());
        let restored = Payment::Restored.terms(i, asset.clone());
        ensure!(terms.recipient == reused.payer && reused.recipient == restored.payer);
        ensure!(reused.amount + reused.reimbursement < plaintext.outputs[0].note.value);
        ensure!(restored.amount + restored.reimbursement < reused.amount);
        ensure!(
            Payment::Reuse.source() == Some((0, 0)) && Payment::Restored.source() == Some((2, 0))
        );
    }
    Ok(())
}

#[test]
fn pool_reuse_history_binds_each_payment_to_its_exact_public_prefix() {
    use Payment::*;
    for concurrent in [false, true] {
        let last = if concurrent { 6 } else { 5 };
        for length in 0..=7 {
            for (payment, staged, reconciled) in [
                (Fund, 0, 1),
                (Advance, 1, 2),
                (Reuse, if concurrent { 1 } else { 2 }, 3),
                (AdvanceAgain, 3, 4),
                (Restored, 4, last),
            ] {
                assert_eq!(
                    Action::Pay(payment).accepts_history(concurrent, length),
                    length == staged
                );
                assert_eq!(
                    Action::Reconcile(payment).accepts_history(concurrent, length),
                    length == reconciled
                );
            }
            assert_eq!(
                Action::Receive.accepts_history(concurrent, length),
                [1, 3, last].contains(&length)
            );
            assert_eq!(
                Action::Pay(Drain).accepts_history(concurrent, length),
                concurrent && length == 4
            );
            assert_eq!(
                Action::Reconcile(Drain).accepts_history(concurrent, length),
                concurrent && length == 5
            );
        }
    }
}
