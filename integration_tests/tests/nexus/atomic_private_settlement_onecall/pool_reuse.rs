//! Reuse on three live pools. Each receive or signing call runs in a fresh process.
//! Only activation commitments, sealed receipts, new one-time addresses and the keys
//! needed for this call cross stdin. A resumed spender gets no previous note keys,
//! openings, paths, input secrets or dummy. The prover reopens the encrypted store.
use super::*;
use iroha_data_model::{
    block::consensus::SumeragiRootScope,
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
    Restored,
}

impl Payment {
    // Coordinates in finalized public history, never in a supplied spending witness.
    fn source(self) -> Option<(usize, usize)> {
        match self {
            Self::Fund => None,
            Self::Advance => Some((0, 1)),
            Self::Reuse => Some((0, 0)),
            Self::AdvanceAgain => Some((2, 1)),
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
            Self::Restored => {
                data.recipient = signing_key(0xd1 + i as u8);
                data.amount = 15;
            }
        }
        data
    }

    fn terms(self, i: usize, asset: AssetDefinitionId) -> PrivateSettlementBusinessTerms {
        let data = self.data(i);
        PrivateSettlementBusinessTerms {
            payer: AccountId::new(data.payer.public_key().clone()),
            recipient: AccountId::new(data.recipient.public_key().clone()),
            amount: data.amount,
            reimbursement: if i == 0 { 5 } else { 0 },
            asset,
            memo: data.memo,
        }
    }
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "integration_tests::private_onecall::ReceiveKeys")]
struct Keys {
    view: [u8; 32],
    spending: [u8; 32],
}

impl Drop for Keys {
    fn drop(&mut self) {
        self.view.zeroize();
        self.spending.zeroize();
    }
}

impl Keys {
    fn generate() -> Self {
        Self {
            view: rand::random(),
            spending: rand::random(),
        }
    }

    fn address(&self) -> Result<NoteAddress> {
        Ok(NoteAddress {
            view: ivm_private_recipient_public_key_v1(&self.view)?,
            authority: derive_note_authority_v1(&self.spending)?,
        })
    }

    fn borrow(&self) -> PrivateSettlementReceiveKey<'_> {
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
    RejectRollback,
    Reopen,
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

fn execute(input: &Input) -> Result<()> {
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
    ensure!(
        (2..=u64::from(PrivateSettlementRunOptions::default().max_finality_proof_reads))
            .contains(&height)
    );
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
            && input.history.len() <= 5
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
            let proof = account
                .get_sumeragi_finality_proof_async(
                    NonZeroU64::new(h).unwrap(),
                    SumeragiRootScope::Global,
                )
                .await?;
            ensure!(proof.height() == h);
            tip = Some(verifier.verify(&proof)?);
        }
        let contexts = account
            .get_private_settlement_context_async(
                NonZeroU64::new(height).unwrap(),
                selectors.clone(),
            )
            .await?;
        Ok::<_, eyre::Report>((tip.ok_or_else(|| eyre!("certified tip missing"))?, contexts))
    })?;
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
    let wallet = FilePrivateSettlementWallet::open(
        &input.custody_path,
        &input.wallet_key,
        wallet::MAX_WALLET_INDEX_BYTES,
    )?;
    for (i, selected) in selected.iter().enumerate() {
        let ordinal = u8::try_from(i)?;
        let cut = selected.pool_cut();
        if let Some(receipt) = input.history.last() {
            let last = cut.verify_receipt(receipt)?;
            ensure!(last.new_root == cut.pool().root && last.new_epoch == cut.pool().epoch);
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
            ensure!(start == 1 && input.history.len() >= 3);
            ensure!(matches!(
                reject(source(0, 0)),
                Err(PrivateSettlementWalletStorageError::IncompleteHistory)
            ));
        }
        let cursor = if let Some(position) = previous.filter(|position| position.height == height) {
            ensure!(start == input.history.len());
            position
        } else {
            let funding: &[PrivacyCommitmentV1] = if start == 0 { &input.funding[i] } else { &[] };
            let scan_keys = match input.action {
                Action::Receive | Action::Sponsor => vec![input.keys[i].borrow()],
                _ => Vec::new(),
            };
            wallet.scan_pool(cut, &tip, funding, &input.history[start..], &scan_keys)?
        };
        ensure!(
            cursor.height == height
                && cursor.epoch == cut.pool().epoch
                && cursor.tree_size == cut.pool().tree_size
                && cursor.epoch == 1 + input.history.len() as u64
        );
        match input.action {
            Action::Receive | Action::Reopen => ensure!(cursor.spendable == 1),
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
                            let expected = match payment {
                                Payment::Advance => 7,
                                Payment::Reuse => Payment::Fund.data(i).amount,
                                Payment::AdvanceAgain => {
                                    Payment::Fund.data(i).amount - 25 - terms.reimbursement
                                }
                                Payment::Restored => Payment::Reuse.data(i).amount,
                                Payment::Fund => unreachable!(),
                            };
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

#[test]
#[ignore = "bounded stdin wallet child of the N=3 pool reuse test"]
fn pool_reuse_child() -> Result<()> {
    let mut bytes = Zeroizing::new(Vec::new());
    std::io::stdin()
        .take(child::CHILD_INPUT_MAX + 1)
        .read_to_end(&mut bytes)?;
    ensure!(!bytes.is_empty() && bytes.len() as u64 <= child::CHILD_INPUT_MAX);
    let input: Input =
        norito::decode_canonical_with_limits(&bytes, norito::canonical_decode_limits(bytes.len()))?;
    drop(bytes);
    thread::Builder::new()
        .name("pool-reuse-wallet".into())
        .stack_size(TEST_STACK_BYTES)
        .spawn(move || execute(&input))?
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

struct Store {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
}

// The system temp parent can use an OS alias (e.g. /var on macOS). Resolve it
// before creating custody, so every backup can use strict, no-follow opens.
fn wallet_directory(parent: &std::path::Path) -> Result<tempfile::TempDir> {
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(parent.canonicalize()?)?;
    PrivateDirectory::open_exact(directory.path())?;
    Ok(directory)
}

impl Store {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            key: Zeroizing::new(rand::random()),
        }
    }

    fn reopen(&self) -> Result<FilePrivateSettlementWallet> {
        Ok(FilePrivateSettlementWallet::open(
            &self.path,
            &self.key,
            wallet::MAX_WALLET_INDEX_BYTES,
        )?)
    }

    // Copy only a closed store's bounded authenticated envelope. No artifacts, prepared
    // requests, active lock files or unencrypted inputs survive in this backup.
    fn copy_to(&self, path: PathBuf) -> Result<Self> {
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

struct Journey<'a> {
    network: &'a Network,
    runtime: &'a tokio::runtime::Runtime,
    sponsor: &'a Client,
    governed: Vec<GovernedLeg>,
    committees: Vec<CommitteeEndpoints>,
    expiry: u64,
    funding: Vec<[PrivacyCommitmentV1; 2]>,
    history: Vec<PrivateSettlementReceiptV1>,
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
                Action::Pay(Payment::Advance) | Action::RejectRollback => 0,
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
            Action::Pay(Payment::Fund) => "original",
            Action::Pay(Payment::Advance) => "change",
            Action::Pay(Payment::Reuse) => "received",
            Action::Pay(Payment::AdvanceAgain) => "change_again",
            Action::Pay(Payment::Restored) => "restored",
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
        let manifest = proof_manifest(
            self.network.network_id(),
            height,
            self.expiry,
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
            funding: self.funding.clone(),
            history: self.history.clone(),
            keys,
            destinations,
        };
        let bytes = Zeroizing::new(norito::encode_canonical(&input)?);
        drop(input);
        let module = module_path!()
            .split_once("::")
            .ok_or_else(|| eyre!("nested test module required"))?
            .1;
        let (pid, _, _) = child::run_child(
            self.runtime,
            &format!("{module}::pool_reuse_child"),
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

    fn pay(&mut self, store: &Store, payment: Payment) -> Result<(Vec<Keys>, Vec<Keys>)> {
        let mut recipient = Vec::new();
        let mut change = Vec::new();
        let mut sponsor = Vec::new();
        let mut destinations = Vec::new();
        let mut distinct = BTreeSet::new();
        for _ in 0..PARTICIPANT_COUNT {
            let [r, c, s] = [Keys::generate(), Keys::generate(), Keys::generate()];
            let addresses = [r.address()?, c.address()?, s.address()?];
            for key in addresses {
                ensure!(distinct.insert(key.view) && distinct.insert(key.authority));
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
        let before = wait_for_converged_fault_state_snapshot(self.network, "reuse-before")?;
        ensure!(before.validators.len() == 16);
        let started = Instant::now();
        let client = self.sponsor.with_request_deadline(step_deadline(
            started,
            self.deadline.saturating_duration_since(started),
        )?)?;
        let proof_owner = benchmark_one_call::Case::from_staged_wallet(
            self.network,
            &client,
            &self.committees,
            &manifest,
            None,
            store.reopen()?,
            terms,
            tempfile::tempdir_in(self.network.env_dir())?,
        )?
        .require_all_promotions();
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
        for (i, leg) in applied.receipt.legs.iter().enumerate() {
            if let Some(last) = self.history.last() {
                let previous = &last.legs[i].delta;
                ensure!(
                    previous.new_root == leg.delta.old_root
                        && previous.new_epoch == leg.delta.old_epoch
                );
            }
            ensure!(!self.history.iter().any(|r| {
                r.legs[i]
                    .delta
                    .nullifiers
                    .iter()
                    .any(|nullifier| leg.delta.nullifiers.contains(nullifier))
            }));
        }
        let height = applied.receipt.finalized_height;
        self.history.push(applied.receipt);
        self.confirm_cursor(store, height, action)?;
        println!(
            "APS_N16_FINALIZED_V1 height={height} validators={} proof_bytes={} exactly_once=true",
            after.validators.len(),
            applied.proof_bytes,
        );
        Ok((recipient, sponsor))
    }
}

pub(in super::super) fn run() -> Result<()> {
    let context = "atomic_private_settlement_n3_wallet_pool_reuse";
    let shape = TopologyShape::new(PARTICIPANT_COUNT);
    shape.validate()?;
    let builder = n3_smoke_builder(shape).with_base_seed(format!(
        "pool-reuse-{}",
        hex::encode(rand::random::<[u8; 16]>())
    ));
    let started = Instant::now();
    let startup = sandbox::start_network_blocking_or_skip(builder, context)?;
    let (network, runtime) = sandbox::enforce_network_start_requirement(startup, context)?
        .ok_or_else(|| eyre!("the sixteen-process wallet network was skipped"))?;
    let result = (|| -> Result<()> {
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
        activate_governed_private_pools(&sponsor, network.network_id(), &governed, &data, expiry)?;
        let mut journey = Journey {
            network: &network,
            runtime: &runtime,
            sponsor: &sponsor,
            governed,
            committees,
            expiry,
            funding,
            history: Vec::new(),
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
        // A's positive change advances all three pools before B signs its spend.
        journey.pay(&a, Payment::Advance)?;
        let (received, _) = journey.pay(&b, Payment::Reuse)?;
        journey.invoke(&a, Action::Receive, received, vec![])?;
        let backup = a.copy_to(directory.path().join("backup"))?;
        journey.invoke(&stale, Action::RejectRollback, vec![], vec![])?;
        journey.pay(&b, Payment::AdvanceAgain)?;
        // Restore the older encrypted envelope into an empty directory. Its cursor
        // must catch up using the fourth receipt before the final authorization.
        let restored = backup.copy_to(directory.path().join("restored"))?;
        let (received, _) = journey.pay(&restored, Payment::Restored)?;
        // A new recipient starts at the sorted activation commitments and verifies
        // the complete history, including the restored wallet's final transaction.
        let destination = Store::new(directory.path().join("destination"));
        journey.invoke(&destination, Action::Receive, received, vec![])?;
        ensure!(journey.history.len() == 5 && journey.pids.len() == 11);
        ensure!(Instant::now() < journey.deadline);
        Ok(())
    })();
    runtime.block_on(network.shutdown());
    result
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
