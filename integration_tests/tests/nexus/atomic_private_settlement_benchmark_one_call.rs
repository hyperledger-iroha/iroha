//! Each registered private attempt uses one fresh wallet operation and independent governed auditors.
use super::*;
use iroha::{
    client::{PrivateSettlementRunOptions, VerifiedPrivateSettlementOutcome},
    workflow::{
        Digest32, FileWorkflowStorage, WorkflowId, WorkflowJournalV1, WorkflowRunOptions,
        WorkflowRunnerLease, WorkflowStorage, WorkflowStorageDurability, WorkflowStorageError,
        WorkflowStorageErrorKind,
    },
};
use iroha_data_model::{
    nexus::{
        PrivateSettlementSidecarAvailabilityV1, private_settlement_sidecar_material_digest_v1,
    },
    parameter::system::ConsensusMode,
    sumeragi_finality::{
        SignedGenesisPinsV1, SumeragiFinalityVerifier, authenticate_signed_genesis_v1,
    },
};
use iroha_private_settlement::{
    FilePrivateSettlementArtifacts, FilePrivateSettlementWallet,
    MAX_PRIVATE_SETTLEMENT_WALLET_BYTES, OneCallPrivateSettlementOperation,
    OneCallPrivateSettlementRequest, PrivateSettlementBusinessTerms,
    PrivateSettlementRestrictedOpening, RetainedPrivateSettlementContexts,
};
use std::sync::{Arc, Mutex, mpsc};

#[path = "atomic_private_settlement_route_metrics.rs"]
pub(super) mod route_metrics;

/// Interval of the Prepare audit wait in every measured call.
///
/// The wallet checks for completed approvals every 10 ms. The independent auditors
/// start their promotion reads immediately and slow down only while waiting. The
/// workflow's other waits keep their original `POLL_INTERVAL` (250 ms).
const MEASURED_PREPARE_AUDIT_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Options of the one measured call: the workflow `POLL_INTERVAL` and `FINALITY_TIMEOUT`, and
/// [`MEASURED_PREPARE_AUDIT_POLL_INTERVAL`] for the Prepare audit wait.
fn measured_run_options() -> PrivateSettlementRunOptions {
    PrivateSettlementRunOptions {
        workflow: WorkflowRunOptions {
            poll_interval: POLL_INTERVAL,
            observation_timeout: FINALITY_TIMEOUT,
            ..Default::default()
        },
        prepare_audit_poll_interval: Some(MEASURED_PREPARE_AUDIT_POLL_INTERVAL),
        ..Default::default()
    }
}

#[derive(Default)]
struct Marks {
    proved: Option<Instant>,
    register: Option<iroha::workflow::TransactionIdentityV1>,
    steps: [Option<Instant>; 5],
}

// The file owner commits every original record. Observations come only after its CAS succeeds.
struct ObservedJournal {
    // Installed only for the two-wallet overlap test, before either SDK runner starts.
    paired: std::sync::OnceLock<(Instant, mpsc::Sender<HeldPhase>)>,
    files: FileWorkflowStorage,
    checkpoints: mpsc::Sender<Checkpoint>,
    marks: Mutex<Marks>,
    certificates: mpsc::Sender<Vec<PrivateSettlementSidecarAvailabilityV1>>,
}
impl WorkflowStorage for ObservedJournal {
    fn durability(&self) -> WorkflowStorageDurability {
        self.files.durability()
    }
    fn load(&self, id: &WorkflowId) -> Result<Option<Vec<u8>>, WorkflowStorageError> {
        self.files.load(id)
    }
    fn acquire_runner(
        &self,
        id: &WorkflowId,
    ) -> Result<Box<dyn WorkflowRunnerLease>, WorkflowStorageError> {
        self.files.acquire_runner(id)
    }
    fn compare_and_store(
        &self,
        id: &WorkflowId,
        expected: Option<&Digest32>,
        bytes: &[u8],
    ) -> Result<(), WorkflowStorageError> {
        self.files.compare_and_store(id, expected, bytes)?;
        self.observe(bytes).map_err(|error| {
            WorkflowStorageError::new(
                WorkflowStorageErrorKind::WriteUncertain,
                format!("benchmark observation after durable write: {error}"),
            )
        })
    }
}

impl ObservedJournal {
    fn observe(&self, bytes: &[u8]) -> Result<()> {
        let journal = WorkflowJournalV1::decode_record(bytes)?;
        let mut marks = self
            .marks
            .lock()
            .map_err(|_| eyre!("benchmark journal lock poisoned"))?;
        let now = Instant::now();
        if journal.identity.driver.id == "private_settlement_preparation" {
            if journal.steps.first().is_some_and(|step| step.is_done()) {
                marks.proved.get_or_insert(now);
            }
            return Ok(());
        }
        ensure!(
            journal.identity.driver.id == "private_settlement"
                && journal.steps.len() == marks.steps.len(),
            "unexpected benchmark journal plan"
        );
        let mut hold = None;
        for (index, step) in journal.steps.iter().enumerate() {
            if !step.is_done() || marks.steps[index].is_some() {
                continue;
            }
            marks.steps[index] = Some(now);
            match index {
                0 => {
                    let transcript = step
                        .round
                        .as_ref()
                        .and_then(|r| r.transcript.as_deref())
                        .ok_or_else(|| eyre!("missing original availability transcript"))?;
                    self.certificates
                        .send(norito::decode_canonical(transcript)?)
                        .map_err(|_| eyre!("benchmark auditors stopped before availability"))?;
                }
                1..=3 => {
                    if index == 2 {
                        // Record only the identity from the completed durable transaction.
                        // The all-peer postcheck authenticates its actual output independently.
                        marks.register = step
                            .transaction
                            .as_ref()
                            .and_then(|tx| tx.attempts.last())
                            .and_then(|attempt| attempt.identity);
                    }
                    // Ordinary benchmark observations never stall the next step.
                    let mut checkpoint = Checkpoint {
                        index,
                        paired: None,
                    };
                    if let Some((deadline, events)) = self.paired.get() {
                        ensure!(hold.is_none(), "paired SDK skipped a durable phase");
                        let registration = if index == 2 {
                            let attempt = step
                                .transaction
                                .as_ref()
                                .and_then(|tx| tx.attempts.last())
                                .ok_or_else(|| eyre!("missing original Register attempt"))?;
                            Some(applied_registration(attempt)?)
                        } else {
                            None
                        };
                        let (resume, wait) = mpsc::channel();
                        checkpoint.paired = Some((
                            events.clone(),
                            HeldPhase {
                                registration,
                                resume,
                            },
                        ));
                        hold = Some((*deadline, wait));
                    }
                    let _ = self.checkpoints.send(checkpoint);
                }
                _ => {}
            }
        }
        drop(marks);
        // Never hold the observation mutex over a network operation or barrier.
        if let Some((deadline, wait)) = hold {
            wait.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| eyre!("paired settlement stopped at its durable checkpoint"))?;
            ensure!(
                Instant::now() < deadline,
                "paired settlement deadline expired"
            );
        }
        Ok(())
    }
}

struct Checkpoint {
    index: usize,
    paired: Option<(mpsc::Sender<HeldPhase>, HeldPhase)>,
}

// Dropping either the observer or its one-shot release cancels the wait.
// The coordinator can delay a real SDK transition but cannot complete one.
pub(super) struct HeldPhase {
    pub(super) registration: Option<(u64, Digest32)>,
    pub(super) resume: mpsc::Sender<()>,
}

fn applied_registration(
    attempt: &iroha::workflow::TransactionAttemptV1,
) -> Result<(u64, Digest32)> {
    let height = attempt
        .evidence
        .as_ref()
        .filter(|e| e.kind == iroha::workflow::AttemptEvidenceKindV1::Applied)
        .and_then(|e| e.block_height)
        .filter(|h| *h > 0)
        .ok_or_else(|| eyre!("Register needs original Applied height"))?;
    let signed = attempt
        .identity
        .ok_or_else(|| eyre!("Register lacks signed identity"))?;
    Ok((height, signed.signed_transaction_hash))
}

/// What a wallet authenticated itself before it staged a payment. The operation continues
/// from this verifier and verifies these originals again. It does not repeat the reads.
#[cfg_attr(
    not(feature = "atomic-private-settlement-smoke"),
    expect(dead_code, reason = "only the smoke cases construct a cut")
)]
pub(super) struct AuthenticatedCut {
    pub(super) verifier: SumeragiFinalityVerifier,
    pub(super) contexts: RetainedPrivateSettlementContexts,
}

pub(super) struct Case {
    operation: OneCallPrivateSettlementOperation,
    runtime: tokio::runtime::Runtime,
    journal: Arc<ObservedJournal>,
    certificates: mpsc::Receiver<Vec<PrivateSettlementSidecarAvailabilityV1>>,
    checkpoints: mpsc::Receiver<Checkpoint>,
    starting_balance: Quantity,
    manifest: AtomicPrivateSettlementV1,
    same_promotion_height: bool,
    pending_reads: bool,
    _custody: tempfile::TempDir,
}

impl Case {
    pub(super) fn new(
        network: &Network,
        sponsor: &Client,
        governed: &[GovernedLeg],
        data: &[PrivateSettlementLegPrivateData],
        committees: &[CommitteeEndpoints],
        manifest: &AtomicPrivateSettlementV1,
    ) -> Result<Self> {
        Self::with_accounts(network, sponsor, governed, data, committees, manifest, None)
    }

    pub(super) fn with_accounts(
        network: &Network,
        sponsor: &Client,
        governed: &[GovernedLeg],
        data: &[PrivateSettlementLegPrivateData],
        committees: &[CommitteeEndpoints],
        manifest: &AtomicPrivateSettlementV1,
        account_plan: Option<&account_payment::Payment>,
    ) -> Result<Self> {
        TopologyShape::new(governed.len()).validate()?;
        ensure!(data.len() == governed.len() && committees.len() == governed.len());
        let custody = tempfile::tempdir_in(network.env_dir())?;
        let path = custody.path();
        let key = zeroize::Zeroizing::new(rand::random::<[u8; 32]>());
        let wallet = FilePrivateSettlementWallet::open(
            path.join("wallet"),
            &key,
            MAX_PRIVATE_SETTLEMENT_WALLET_BYTES,
        )?;
        let intent = manifest.proof_intent();
        let mut terms = Vec::with_capacity(governed.len());
        for (index, (leg, data)) in governed.iter().zip(data).enumerate() {
            let business = PrivateSettlementBusinessTerms {
                asset: leg.governance.body.asset_definition_id.clone(),
                payer: AccountId::new(data.payer.public_key().clone()),
                recipient: AccountId::new(data.recipient.public_key().clone()),
                amount: data.amount,
                reimbursement: if index == usize::from(intent.reimbursement_leg_ordinal) {
                    5
                } else {
                    0
                },
                memo: data.memo.clone(),
            };
            let account_leg = account_plan.map(|plan| (&plan.legs[index], &plan.batch));
            let funding = match account_leg {
                Some((row, _)) => row.wallet_funding(),
                None => {
                    private_settlement_funding(intent.network_id, &leg.governance, index, data)?
                }
            };
            wallet.stage_authorized(
                &intent,
                u8::try_from(index)?,
                &business,
                PrivateSettlementRestrictedOpening {
                    governance: leg.governance.clone(),
                    policy: leg.policy.clone(),
                },
                wallet_input::authorize_with_account_leg(
                    &intent,
                    index,
                    &leg.governance,
                    data,
                    funding,
                    account_leg,
                    None,
                )?,
            )?;
            terms.push(business);
        }
        Self::from_staged_wallet(
            network,
            sponsor,
            committees,
            manifest,
            account_plan,
            wallet,
            terms,
            custody,
            None,
        )
    }

    // One proof, audit and finality path for the benchmark and the fresh-process wallet.
    // Neither the controller signing callback nor an input witness crosses this boundary.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn from_staged_wallet(
        network: &Network,
        sponsor: &Client,
        committees: &[CommitteeEndpoints],
        manifest: &AtomicPrivateSettlementV1,
        account_plan: Option<&account_payment::Payment>,
        wallet: FilePrivateSettlementWallet,
        terms: Vec<PrivateSettlementBusinessTerms>,
        custody: tempfile::TempDir,
        cut: Option<AuthenticatedCut>,
    ) -> Result<Self> {
        let intent = manifest.proof_intent();
        let path = custody.path();
        let key = zeroize::Zeroizing::new(rand::random::<[u8; 32]>());
        let genesis = network.genesis().0;
        let account = sponsor.client().account_client()?;
        let request = OneCallPrivateSettlementRequest::new(
            intent.clone(),
            terms,
            iroha_core::state::State::native_world_schema_hash_v1()
                .map_err(|error| eyre!(error))?,
            genesis.header().creation_time().as_millis().try_into()?,
            committees.iter().map(|c| c.endpoints.clone()).collect(),
            intent.expiry_height + SIDECAR_RETENTION_BLOCKS,
            PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1 as u64,
            32 * 1024 * 1024,
            128 * 1024 * 1024,
        )?;
        let request = match account_plan {
            Some(plan) => request.with_account_batch(plan.batch.clone())?,
            None => request,
        };
        let (send, certificates) = mpsc::channel();
        let (step_sender, checkpoints) = mpsc::channel();
        let journal = Arc::new(ObservedJournal {
            paired: std::sync::OnceLock::new(),
            files: FileWorkflowStorage::open_or_create(path.join("journal"))?,
            marks: Mutex::default(),
            checkpoints: step_sender,
            certificates: send,
        });
        let artifacts = Arc::new(FilePrivateSettlementArtifacts::open(
            path.join("artifacts"),
            &key,
        )?);
        let wallet = Arc::new(wallet);
        let operation = match cut {
            None => OneCallPrivateSettlementOperation::new(
                account,
                request,
                journal.clone(),
                artifacts,
                wallet,
                genesis_verifier(network)?,
            )?,
            Some(cut) => OneCallPrivateSettlementOperation::with_source(
                account,
                request,
                journal.clone(),
                artifacts,
                Arc::new(cut.contexts),
                wallet,
                cut.verifier,
            )?,
        };
        Ok(Self {
            operation,
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()?,
            journal,
            certificates,
            checkpoints,
            starting_balance: sponsor_nexus_fee_balance(sponsor)?,
            manifest: manifest.clone(),
            same_promotion_height: false,
            pending_reads: true,
            _custody: custody,
        })
    }

    // A sustained run omits the two pending reads of every replica, which other cases keep.
    // The order of the durable phases and one fee sample remain required.
    #[cfg(feature = "atomic-private-settlement-smoke")]
    pub(super) fn without_pending_reads(mut self) -> Self {
        self.pending_reads = false;
        self
    }

    // Keep height in the signed material compared for N16. Both wallets
    // must finish promotion and Prepare before either can register.
    #[cfg(feature = "atomic-private-settlement-smoke")]
    pub(super) fn require_same_promotion_height(mut self) -> Self {
        self.same_promotion_height = true;
        self
    }

    #[cfg(feature = "atomic-private-settlement-smoke")]
    pub(super) fn hold_for_pair(
        &self,
        deadline: Instant,
        opening: &Quantity,
    ) -> Result<mpsc::Receiver<HeldPhase>> {
        ensure!(
            self.same_promotion_height && &self.starting_balance == opening,
            "pair needs exact promotion heights and one opening sponsor balance"
        );
        let (send, receive) = mpsc::channel();
        self.journal
            .paired
            .set((deadline, send))
            .map_err(|_| eyre!("one-call pair already armed"))?;
        Ok(receive)
    }

    pub(super) fn measure(
        self,
        network: &Network,
        sponsor: &Client,
        governed: &[GovernedLeg],
        committees: &[CommitteeEndpoints],
        started: Instant,
    ) -> Result<PrivateBenchmarkExecution> {
        let balance = self.starting_balance.clone();
        let execution = self.measure_member(network, sponsor, governed, committees, started)?;
        ensure_exact_private_settlement_carrier_fee(
            &balance,
            &execution.fee_before_finalization,
            "one-call Prepare registration",
        )?;
        Ok(execution)
    }

    // A single payer may fund several wallets at once. The caller owns the
    // sponsor balance check, which must include all concurrent carriers.
    pub(super) fn measure_member(
        self,
        network: &Network,
        sponsor: &Client,
        governed: &[GovernedLeg],
        committees: &[CommitteeEndpoints],
        started: Instant,
    ) -> Result<PrivateBenchmarkExecution> {
        let options = measured_run_options();
        let operation = &self.operation;
        let runtime = &self.runtime;
        let checkpoints = self.checkpoints;
        let bundle = self.manifest.bundle_id;
        let pending_reads = self.pending_reads;
        let (receipt, audits, fee_before_finalization, finished) = thread::scope(
            |scope| -> Result<_> {
                let work = thread::Builder::new()
                    .name("private-benchmark-wallet".into())
                    .stack_size(TEST_STACK_BYTES)
                    .spawn_scoped(scope, move || {
                        let result = runtime.block_on(operation.run(&options))?;
                        let VerifiedPrivateSettlementOutcome::Settled(receipt) = result.outcome
                        else {
                            return Err(eyre!("one-call benchmark returned an aborted payment"));
                        };
                        Ok((receipt, Instant::now()))
                    })?;
                let (audits, checkpoint_result) = thread::scope(|observers| {
                    let handle = &work;
                    let reader = observers.spawn(move || {
                        let done = || handle.is_finished();
                        if pending_reads {
                            observe_checkpoints(checkpoints, network, sponsor, bundle, done)
                        } else {
                            observe_registration(&checkpoints, &done, || {
                                sponsor_nexus_fee_balance(sponsor)
                            })
                        }
                    });
                    // Independent auditors observe original availability certificates. A premature
                    // SDK refusal is a failed attempt. Never replay the call to construct a latency.
                    let got = loop {
                        match self.certificates.recv_timeout(Duration::from_millis(20)) {
                            Ok(certs) => break Some(certs),
                            Err(_) if work.is_finished() => break None,
                            Err(_) => {}
                        }
                    };
                    let audits = got.map(|certs| -> Result<_> {
                        ensure!(
                            certs.len() == committees.len(),
                            "incomplete certificate matrix"
                        );
                        benchmark_fanout(certs.len(), |i| {
                            observe_leg(
                                network,
                                sponsor,
                                &self.manifest,
                                i,
                                &governed[i],
                                &committees[i],
                                &certs[i],
                                self.same_promotion_height,
                                started + FINALITY_TIMEOUT,
                                || work.is_finished(),
                            )
                        })
                    });
                    (audits, reader.join())
                });
                let (receipt, finished) = work
                    .join()
                    .map_err(|_| eyre!("one-call SDK worker panicked"))?
                    .wrap_err_with(|| {
                        let (proved, durable_steps) = self.journal.marks.lock().map_or(
                            (false, 0),
                            |marks| (marks.proved.is_some(), marks.steps.iter().flatten().count()),
                        );
                        let audit = match &audits {
                            Some(Err(error)) => format!("independent auditor: {error:#}"),
                            Some(Ok(_)) => "independent auditors approved and read the proofs".into(),
                            None => "no certified material reached the auditors".into(),
                        };
                        format!("settlement stopped (proofs prepared={proved}, durable steps={durable_steps}); {audit}")
                    })?;
                Ok((
                    receipt,
                    audits.ok_or_else(|| eyre!("one-call attempt omitted availability"))??,
                    checkpoint_result
                        .map_err(|_| eyre!("benchmark checkpoint observer panicked"))??,
                    finished,
                ))
            },
        )?;
        ensure!(receipt.receipt().manifest.proof_intent() == self.manifest.proof_intent());
        let TransactionEntrypoint::External(transaction) = receipt.evidence().entrypoint() else {
            return Err(eyre!("verified original Finalize was not external"));
        };
        ensure!(transaction.hash() == receipt.transaction_hash());
        let submit = PrivateSettlementBundleSubmitRequestV1 {
            transaction: transaction.clone(),
        };
        let marks = self
            .journal
            .marks
            .lock()
            .map_err(|_| eyre!("benchmark observations unavailable"))?;
        let Some(proved) = marks.proved else {
            return Err(eyre!("original proof journal did not complete"));
        };
        let [
            Some(available),
            Some(prepared),
            Some(registered),
            Some(committed),
            Some(_),
        ] = marks.steps
        else {
            return Err(eyre!(
                "one-call benchmark omitted a durable settlement stage"
            ));
        };
        let promoted = audits
            .iter()
            .map(|leg| leg.promoted)
            .max()
            .ok_or_else(|| eyre!("missing promotion observations"))?;
        let audit_start = audits.iter().map(|leg| leg.promoted).min().unwrap();
        let audited = audits.iter().map(|leg| leg.approved).max().unwrap();
        let proof_read_start = audits.iter().map(|leg| leg.approved).min().unwrap();
        let proof_read_end = audits.iter().map(|leg| leg.verified).max().unwrap();
        ensure!(
            available >= proved && promoted >= available && proof_read_end <= finished,
            "committee observations fell outside the measured proof-through-receipt window"
        );
        Ok(PrivateBenchmarkExecution {
            fees: registered_fees::Expected {
                register: marks
                    .register
                    .ok_or_else(|| eyre!("missing durable Register identity"))?,
                finalize: receipt.transaction_hash(),
                sdk_charge: receipt
                    .nexus_fee_receipt()
                    .ok_or_else(|| eyre!("missing SDK Finalize charge"))?
                    .clone(),
                bundle: receipt.receipt().manifest.bundle_id,
            },
            receipt: receipt.receipt().clone(),
            submit,
            fee_before_finalization,
            proof_bytes: audits.iter().map(|a| a.bytes).sum(),
            proof_generation: stage_ms(started, proved)?,
            restricted_upload_availability: stage_ms(proved, promoted)?,
            auditor_response: stage_ms(audit_start, audited)?,
            committee_verification: stage_ms(proof_read_start, proof_read_end)?,
            prepare: stage_ms(available, prepared)?,
            prepare_registration: stage_ms(prepared, registered)?,
            commit: stage_ms(registered, committed)?,
            global_finality: stage_ms(committed, finished)?,
            end_to_end: stage_ms(started, finished)?,
        })
    }
}

/// Authenticate the signed genesis against this network's pins and start there.
pub(super) fn genesis_verifier(network: &Network) -> Result<SumeragiFinalityVerifier> {
    let genesis = network.genesis().0;
    let wire = genesis.encode_wire()?;
    let mut roster: Vec<_> = network.validators().iter().map(|p| p.id()).collect();
    roster.sort();
    let pins = SignedGenesisPinsV1 {
        chain_id: network.chain_id().to_string(),
        network_id: network.network_id(),
        genesis_hash: genesis.hash(),
        signed_genesis_sha256: Sha256::digest(&wire).into(),
        genesis_public_key: iroha_test_samples::SAMPLE_GENESIS_ACCOUNT_KEYPAIR
            .public_key()
            .clone(),
        roster,
        mode: ConsensusMode::Npos,
    };
    let authenticated = authenticate_signed_genesis_v1(&wire, &pins)?;
    Ok(SumeragiFinalityVerifier::new(
        authenticated.block(),
        &pins.chain_id,
        authenticated.validators().to_vec(),
    )?)
}

fn wait_for_checkpoint(
    checkpoints: &mpsc::Receiver<Checkpoint>,
    expected: usize,
    done: &impl Fn() -> bool,
) -> Result<Checkpoint> {
    loop {
        match checkpoints.recv_timeout(Duration::from_millis(20)) {
            Ok(checkpoint) => {
                ensure!(
                    checkpoint.index == expected,
                    "one-call checkpoint order changed"
                );
                return Ok(checkpoint);
            }
            Err(mpsc::RecvTimeoutError::Timeout) if !done() => {}
            Err(_) => return Err(eyre!("one-call checkpoint {expected} absent")),
        }
    }
}

/// Require the durable phases in order and take one sample after Register.
fn observe_registration<T>(
    checkpoints: &mpsc::Receiver<Checkpoint>,
    done: &impl Fn() -> bool,
    sample: impl FnOnce() -> Result<T>,
) -> Result<T> {
    wait_for_checkpoint(checkpoints, 1, done)?;
    wait_for_checkpoint(checkpoints, 2, done)?;
    let sample = sample()?;
    wait_for_checkpoint(checkpoints, 3, done)?;
    Ok(sample)
}

#[test]
fn registration_sample_needs_every_durable_phase_in_order() {
    let run = |indices: &[usize]| {
        let (send, checkpoints) = mpsc::channel();
        for &index in indices {
            send.send(Checkpoint {
                index,
                paired: None,
            })
            .unwrap();
        }
        let mut samples = 0;
        let result = observe_registration(&checkpoints, &|| true, || {
            samples += 1;
            Ok(samples)
        });
        (result.ok(), samples)
    };
    assert_eq!(run(&[1, 2, 3]), (Some(1), 1));
    assert_eq!(run(&[1, 2]), (None, 1));
    for early in [&[][..], &[1], &[2], &[1, 3], &[2, 1, 3]] {
        assert_eq!(run(early), (None, 0));
    }
}

// Each read starts after its actual durable phase, independently of the wallet.
// Missing a pending or fee observation fails the attempt even if the payment settled.
fn observe_checkpoints(
    checkpoints: mpsc::Receiver<Checkpoint>,
    network: &Network,
    sponsor: &Client,
    bundle: Hash,
    done: impl Fn() -> bool,
) -> Result<Quantity> {
    let first = wait_for_checkpoint(&checkpoints, 1, &done)?;
    if let Some((coordinator, prepared)) = first.paired {
        // For a pair, sample each sponsor debit before another carrier can
        // be submitted. Preserve the same pending and Commit observations.
        assert_no_partial_visibility(network, bundle, "prepared")?;
        coordinator
            .send(prepared)
            .map_err(|_| eyre!("pair stopped before Register"))?;
        let (coordinator, registered) = wait_for_checkpoint(&checkpoints, 2, &done)?
            .paired
            .ok_or_else(|| eyre!("missing paired registration"))?;
        let balance = sponsor_nexus_fee_balance(sponsor)?;
        coordinator
            .send(registered)
            .map_err(|_| eyre!("pair stopped before Commit"))?;
        let (_, committed) = wait_for_checkpoint(&checkpoints, 3, &done)?
            .paired
            .ok_or_else(|| eyre!("missing paired Commit"))?;
        // Keep Finalize behind the last independent Pending observation.
        assert_no_partial_visibility(network, bundle, "commit-certified")?;
        committed
            .resume
            .send(())
            .map_err(|_| eyre!("owner stopped before Finalize"))?;
        return Ok(balance);
    }
    thread::scope(|scope| -> Result<_> {
        let prepared = scope.spawn(|| assert_no_partial_visibility(network, bundle, "prepared"));
        wait_for_checkpoint(&checkpoints, 2, &done)?;
        let balance = scope.spawn(|| sponsor_nexus_fee_balance(sponsor));
        wait_for_checkpoint(&checkpoints, 3, &done)?;
        assert_no_partial_visibility(network, bundle, "commit-certified")?;
        prepared
            .join()
            .map_err(|_| eyre!("benchmark Prepare observer panicked"))??;
        balance
            .join()
            .map_err(|_| eyre!("benchmark Register observer panicked"))?
    })
}

struct LegAudit {
    promoted: Instant,
    approved: Instant,
    verified: Instant,
    bytes: u64,
}

/// Poll only for an authenticated capsule read. Quorum passes contact the
/// complete roster. Receipts, approvals and proof reads stay outside
/// this loop. The deadline includes proving and availability certification.
fn wait_for_auditor_read<T>(
    deadline: Instant,
    bundle_byte: u8,
    done: impl Fn() -> bool,
    mut read: impl FnMut() -> Result<T>,
    now: impl Fn() -> Instant,
    mut sleep: impl FnMut(Duration),
) -> Result<T> {
    use iroha::client::PrivateSettlementAdmissionError as Admission;

    // Retain the first 10 ms wait. Separate subsequent polls by a stable offset
    // from the public bundle identifier so wallets need no extra random source.
    let offset = Duration::from_millis(u64::from(bundle_byte & 15));
    let mut delay = Duration::from_millis(10);
    let mut passes = 0_u32;
    let mut last = "none";
    loop {
        // A sleep can cross the deadline or outlive the wallet. Avoid replacing
        // the previous observation with a pass of locally expired requests.
        let stop = if done() {
            Some("wallet stopped")
        } else if now() >= deadline {
            Some("deadline reached")
        } else {
            None
        };
        if let Some(reason) = stop {
            return Err(eyre!(
                "auditor capsule wait ended ({reason}, passes={passes}, last={last})"
            ));
        }
        passes += 1;
        let (outcome, requested) = match read() {
            Ok(view) => return Ok(view),
            Err(error) => match error.downcast_ref::<Admission>() {
                Some(
                    Admission::Overloaded { retry_after }
                    | Admission::AccountBusy { retry_after }
                    | Admission::AdmissionPending { retry_after },
                ) => ("admission refusal", retry_after.unwrap_or_default()),
                Some(Admission::SponsorQuotaExceeded | Admission::UploadNotAdmissible) => {
                    return Err(error);
                }
                None => ("no verified quorum", Duration::ZERO),
            },
        };
        last = outcome;
        let remaining = deadline.saturating_duration_since(now());
        if !remaining.is_zero() && !done() {
            sleep(delay.max(requested).min(remaining));
        }
        delay = (delay * 2 + offset).min(Duration::from_millis(320));
    }
}

// Called only after signature verification at each member's own height. A
// concurrent benchmark permits progress by other carriers during the fan-out.
// In serial reuse even a unanimous view at a different cut is insufficient.
fn promotion_height_for_comparison(selected: Option<u64>, quorum: u64, member: u64) -> Result<u64> {
    if let Some(height) = selected {
        ensure!(
            quorum == height && member == height,
            "committee promotion differs from the selected cut"
        );
        return Ok(member);
    }
    Ok(quorum)
}

// The pinned authority already validates roster uniqueness. Check endpoint
// order explicitly, including the peer outside the minimum approval quorum.
fn require_promoted_members<K: Eq, V: Eq>(
    roster: &[K],
    expected: &V,
    members: &[(K, V)],
) -> Result<()> {
    ensure!(
        roster.len() == VALIDATORS_PER_LANE
            && members.len() == roster.len()
            && roster
                .iter()
                .zip(members)
                .all(|(key, (responder, view))| key == responder && view == expected),
        "incomplete or inconsistent promoted committee"
    );
    Ok(())
}

#[test]
fn one_call_auditor_requires_every_promoted_member_before_approval() {
    let roster = [1, 2, 3, 4];
    let ready = roster.map(|id| (id, 7));
    require_promoted_members(&roster, &7, &ready).unwrap();
    assert!(require_promoted_members(&roster, &7, &ready[..3]).is_err());
    assert!(require_promoted_members(&roster[..3], &7, &ready[..3]).is_err());
    for replacement in [(3, 7), (5, 7), (4, 8)] {
        let mut changed = ready;
        changed[3] = replacement;
        assert!(require_promoted_members(&roster, &7, &changed).is_err());
    }
    let mut reordered = ready;
    reordered.swap(0, 3);
    assert!(require_promoted_members(&roster, &7, &reordered).is_err());
}

#[test]
fn one_call_auditor_checks_quorum_and_member_against_the_selected_cut() {
    assert_eq!(promotion_height_for_comparison(Some(7), 7, 7).unwrap(), 7);
    for (quorum, member) in [(7, 8), (8, 7), (6, 6), (8, 8)] {
        assert!(promotion_height_for_comparison(Some(7), quorum, member).is_err());
        assert_eq!(
            promotion_height_for_comparison(None, quorum, member).unwrap(),
            quorum
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn observe_leg(
    network: &Network,
    sponsor: &Client,
    original: &AtomicPrivateSettlementV1,
    index: usize,
    leg: &GovernedLeg,
    committee: &CommitteeEndpoints,
    cert: &PrivateSettlementSidecarAvailabilityV1,
    same_promotion_height: bool,
    deadline: Instant,
    done: impl Fn() -> bool + Sync,
) -> Result<LegAudit> {
    ensure!(
        usize::from(cert.body.leg_ordinal) == index
            && cert.body.bundle_id == original.bundle_id
            && cert.body.authority_digest == committee.authority.digest()?
    );
    let digest = cert.body.payload_digest;
    let signer = BorrowedKeyPairIdentityRequestSignerV1::new(&leg.auditor_signing);
    let request = PrivateSettlementAuditorCapsuleRequestV1 {
        audit_policy: leg.policy.clone(),
    };
    let client = sponsor.client().with_request_deadline(deadline);
    let fetched = wait_for_auditor_read(
        deadline,
        original.bundle_id.as_ref()[0],
        &done,
        || {
            client.private_settlement_auditor_capsule_quorum_for_authority_v1(
                &committee.endpoints,
                &committee.authority,
                digest,
                &request,
                &signer,
            )
        },
        Instant::now,
        thread::sleep,
    )
    .wrap_err_with(|| format!("auditor quorum read failed for leg {index}"))?;
    ensure!(
        fetched.lifecycle == PrivateSettlementLifecycleDtoV1::Collecting
            && fetched.manifest.proof_intent() == original.proof_intent()
            && fetched.availability == *cert
            && fetched.audit_policy == leg.policy
            && fetched.committee_authority == committee.authority
    );
    // The approval quorum can succeed before the fourth member's upload
    // completes. An approval sent to that member too soon is lost, and the
    // subsequent all-member proof check must then reject its Collecting view.
    // Retain the SDK quorum and require each authenticated member to be
    // ready for the single approval. Each slow member polls independently.
    let expected = fetched.view_digest_material();
    let members = benchmark_fanout(committee.endpoints.len(), |member| {
        let view = wait_for_auditor_read(
            deadline,
            original.bundle_id.as_ref()[0],
            &done,
            || {
                client.private_settlement_auditor_capsule_from_v1(
                    &committee.endpoints[member],
                    digest,
                    &request,
                    &signer,
                )
            },
            Instant::now,
            thread::sleep,
        )
        .wrap_err_with(|| format!("auditor member read failed for leg {index}, roster {member}"))?;
        let mut observed = view.view_digest_material();
        observed.authoritative_height = promotion_height_for_comparison(
            same_promotion_height.then_some(original.authority_context_height),
            expected.authoritative_height,
            observed.authoritative_height,
        )?;
        Ok((view.responder_attestation.body.responder, observed))
    })?;
    require_promoted_members(&committee.authority.validators, &expected, &members)?;
    let promoted = Instant::now();
    let height = fetched.authoritative_height;
    let view = PrivateSettlementAuditorSidecarViewV1 {
        manifest: fetched.manifest,
        policy: fetched.audit_policy,
        authority: fetched.committee_authority,
        statement: fetched.statement,
        delta: fetched.delta,
        audit_capsule: fetched.audit_capsule,
        availability: fetched.availability,
        lifecycle: PrivateSettlementSidecarLifecycleV1::Collecting,
    };
    let approval = approve_private_settlement_leg_v1(
        &view,
        &leg.governance,
        height,
        &AccountId::new(leg.auditor_signing.public_key().clone()),
        leg.auditor_encryption.secret(),
        &leg.auditor_signing,
        &approve_all_audit_material,
    )?;
    let approved = client.submit_private_settlement_audit_approval_quorum_for_authority_v1(
        &committee.endpoints,
        &committee.authority,
        digest,
        &signer,
        &PrivateSettlementAuditApprovalRequestV1 {
            audit_policy: leg.policy.clone(),
            approval: approval.clone(),
        },
    )?;
    ensure!(approved.lifecycle == PrivateSettlementLifecycleDtoV1::Audited);
    let approved = Instant::now();
    ensure!(
        committee.endpoints.len() == VALIDATORS_PER_LANE
            && committee.validator_keys.len() == VALIDATORS_PER_LANE
    );
    let proof_lengths = benchmark_fanout(committee.endpoints.len(), |index| {
        let endpoint = &committee.endpoints[index];
        let key = &committee.validator_keys[index];
        let peer = network
            .all_peers()
            .find(|p| Url::parse(&p.torii_url()).is_ok_and(|url| url == *endpoint))
            .ok_or_else(|| eyre!("proof endpoint absent from network"))?;
        let proof = peer
            .client_for(
                sponsor.account_client().authority(),
                sponsor.client().key_pair().private_key().clone(),
            )
            .client()
            .with_request_deadline(deadline)
            .private_settlement_committee_proof_v1(digest, key)?;
        // The auditor view carries the committee authority in its `authority` field (taken
        // from `fetched.committee_authority` above); the proof names it `committee_authority`.
        let view_committee_authority = &view.authority;
        ensure!(
            proof.manifest == view.manifest
                && proof.statement == view.statement
                && proof.delta == view.delta
                && proof.committee_authority == *view_committee_authority
                && proof.audit_policy == view.policy
                && proof.availability == *cert
                && proof.audit_capsule_digest == view.audit_capsule.digest()?
                && proof.audit_approvals.contains(&approval)
                && matches!(
                    proof.lifecycle,
                    PrivateSettlementLifecycleDtoV1::Audited
                        | PrivateSettlementLifecycleDtoV1::Prepared
                        | PrivateSettlementLifecycleDtoV1::CommitCertified
                        | PrivateSettlementLifecycleDtoV1::Finalized
                )
                && private_settlement_sidecar_material_digest_v1(
                    &proof.statement,
                    &proof.proof,
                    &proof.delta,
                    &view.audit_capsule
                )? == digest,
            "committee proof view differs from the original signed, audited material"
        );
        Ok(u64::try_from(proof.proof.len())?)
    })?;
    let bytes = *proof_lengths
        .first()
        .ok_or_else(|| eyre!("empty committee proof matrix"))?;
    ensure!(
        proof_lengths.iter().all(|length| *length == bytes),
        "committee validators disagree on original proof length"
    );
    Ok(LegAudit {
        promoted,
        approved,
        verified: Instant::now(),
        bytes,
    })
}

fn stage_ms(start: Instant, end: Instant) -> Result<f64> {
    Ok(end
        .checked_duration_since(start)
        .filter(|duration| !duration.is_zero())
        .ok_or_else(|| eyre!("benchmark stage timestamps missing or out of order"))?
        .as_secs_f64()
        * 1000.0)
}

#[test]
fn one_call_auditor_returns_the_first_verified_view_without_waiting() {
    let start = Instant::now();
    let mut reads = 0;
    let view = wait_for_auditor_read(
        start + FINALITY_TIMEOUT,
        7,
        || false,
        || {
            reads += 1;
            Ok(17)
        },
        || start,
        |_| panic!("ready quorum must not sleep"),
    )
    .unwrap();
    assert_eq!((reads, view), (1, 17));
}

#[test]
fn one_call_auditor_spaces_pending_reads_and_caps_the_delay() {
    let clock = std::cell::Cell::new(Instant::now());
    let mut reads = 0;
    let mut waits = Vec::new();
    wait_for_auditor_read(
        clock.get() + FINALITY_TIMEOUT,
        1,
        || false,
        || {
            reads += 1;
            ensure!(reads == 8, "pending promotion");
            Ok(())
        },
        || clock.get(),
        |delay| {
            clock.set(clock.get() + delay);
            waits.push(delay.as_millis());
        },
    )
    .unwrap();
    assert_eq!(waits, [10, 21, 43, 87, 175, 320, 320]);
    assert_eq!(reads, 8);
}

#[test]
fn one_call_auditor_clips_sleep_and_never_reads_at_expiry() {
    let clock = std::cell::Cell::new(Instant::now());
    let deadline = clock.get() + Duration::from_millis(23);
    let mut reads = 0;
    let error = wait_for_auditor_read::<()>(
        deadline,
        0,
        || false,
        || {
            assert!(clock.get() < deadline);
            reads += 1;
            Err(eyre!("private endpoint information"))
        },
        || clock.get(),
        |delay| clock.set(clock.get() + delay),
    )
    .unwrap_err();
    assert_eq!(reads, 2);
    assert_eq!(clock.get(), deadline);
    assert_eq!(
        format!("{error:#}"),
        "auditor capsule wait ended (deadline reached, passes=2, last=no verified quorum)"
    );
    assert!(
        wait_for_auditor_read::<()>(
            deadline,
            0,
            || false,
            || panic!("already expired"),
            || clock.get(),
            |_| panic!("already expired"),
        )
        .is_err()
    );
}

#[test]
fn one_call_auditor_does_not_poll_after_the_wallet_stops() {
    let start = Instant::now();
    let stopped = std::cell::Cell::new(false);
    let mut reads = 0;
    let error = wait_for_auditor_read::<()>(
        start + FINALITY_TIMEOUT,
        0,
        || stopped.get(),
        || {
            reads += 1;
            Err(eyre!("promotion pending"))
        },
        || start,
        |_| stopped.set(true),
    )
    .unwrap_err();
    assert_eq!(reads, 1);
    assert!(error.to_string().contains("wallet stopped"));
}

#[test]
fn one_call_auditor_never_polls_a_permanent_refusal() {
    use iroha::client::PrivateSettlementAdmissionError as Admission;
    for refusal in [
        Admission::SponsorQuotaExceeded,
        Admission::UploadNotAdmissible,
    ] {
        let mut reads = 0;
        let start = Instant::now();
        let result = wait_for_auditor_read::<()>(
            start + FINALITY_TIMEOUT,
            0,
            || false,
            || {
                reads += 1;
                Err(eyre::Report::new(refusal))
            },
            || start,
            |_| panic!("permanent refusal was retried"),
        );
        assert_eq!(
            result.unwrap_err().downcast_ref::<Admission>(),
            Some(&refusal)
        );
        assert_eq!(reads, 1);
    }
}

#[test]
fn one_call_auditor_respects_the_server_wait_without_extending_the_window() {
    let clock = std::cell::Cell::new(Instant::now());
    let deadline = clock.get() + Duration::from_millis(500);
    let mut reads = 0;
    let error = wait_for_auditor_read::<()>(
        deadline,
        0,
        || false,
        || {
            reads += 1;
            Err(eyre::Report::new(
                iroha::client::PrivateSettlementAdmissionError::Overloaded {
                    retry_after: Some(Duration::from_secs(1)),
                },
            ))
        },
        || clock.get(),
        |delay| clock.set(clock.get() + delay),
    )
    .unwrap_err();
    assert_eq!(reads, 1);
    assert_eq!(clock.get(), deadline);
    assert!(error.to_string().contains("last=admission refusal"));
}

#[test]
fn one_call_stage_requires_distinct_ordered_observations() {
    let start = Instant::now();
    let end = start + Duration::from_millis(5);
    assert_eq!(stage_ms(start, end).unwrap(), 5.0);
    assert!(stage_ms(end, start).is_err());
    assert!(stage_ms(start, start).is_err());
}

#[test]
fn one_call_measured_options_pace_only_the_audit_wait_at_the_auditor_cadence() {
    let options = measured_run_options();
    assert_eq!(
        options.prepare_audit_interval(),
        MEASURED_PREPARE_AUDIT_POLL_INTERVAL
    );
    assert!(options.prepare_audit_interval() < options.workflow.poll_interval);
    assert_eq!(options.workflow.poll_interval, POLL_INTERVAL);
    assert_eq!(options.workflow.observation_timeout, FINALITY_TIMEOUT);
    let defaults = PrivateSettlementRunOptions::default();
    assert_eq!(
        options.max_finality_proof_reads,
        defaults.max_finality_proof_reads
    );
    assert_eq!(
        options.workflow.retransmit_identical_bytes,
        defaults.workflow.retransmit_identical_bytes
    );
    assert_eq!(
        options.workflow.retry_rejected_step,
        defaults.workflow.retry_rejected_step
    );
}

#[test]
fn one_call_checkpoints_require_the_original_order_and_completion() {
    let (send, receive) = mpsc::channel();
    send.send(Checkpoint {
        index: 1,
        paired: None,
    })
    .unwrap();
    wait_for_checkpoint(&receive, 1, &|| false).unwrap();
    send.send(Checkpoint {
        index: 3,
        paired: None,
    })
    .unwrap();
    assert!(wait_for_checkpoint(&receive, 2, &|| false).is_err());
    assert!(wait_for_checkpoint(&receive, 2, &|| true).is_err());
    drop(send);
    assert!(wait_for_checkpoint(&receive, 3, &|| false).is_err());
}

#[test]
fn one_call_overlap_requires_an_applied_signed_registration() -> Result<()> {
    use iroha::workflow::{
        AttemptEvidenceKindV1, AttemptEvidenceV1, TransactionAttemptV1, TransactionIdentityV1,
    };
    let mut attempt = TransactionAttemptV1 {
        ordinal: 1,
        identity: Some(TransactionIdentityV1 {
            signed_transaction_hash: [17; 32],
            entrypoint_hash: [19; 32],
        }),
        dispatch_ordinal: 1,
        possible_admissions: 1,
        evidence: Some(AttemptEvidenceV1 {
            kind: AttemptEvidenceKindV1::Applied,
            block_height: Some(10),
            detail: String::new(),
        }),
    };
    assert_eq!(applied_registration(&attempt)?, (10, [17; 32]));
    let evidence = attempt.evidence.as_mut().unwrap();
    evidence.kind = AttemptEvidenceKindV1::LedgerRejected;
    assert!(applied_registration(&attempt).is_err());
    attempt.evidence.as_mut().unwrap().kind = AttemptEvidenceKindV1::Applied;
    for height in [None, Some(0)] {
        attempt.evidence.as_mut().unwrap().block_height = height;
        assert!(applied_registration(&attempt).is_err());
    }
    attempt.evidence.as_mut().unwrap().block_height = Some(10);
    attempt.identity = None;
    assert!(applied_registration(&attempt).is_err());
    Ok(())
}
