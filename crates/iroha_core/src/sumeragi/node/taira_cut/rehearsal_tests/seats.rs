//! Four seats with invented keys in one process, and the memory between them.
//!
//! Each seat has its own private copy at A, its own records, log and body store in a temporary
//! folder, and the real driver. A frame goes from one driver straight into the ingress of
//! another. The wire has no socket and no thread.
//!
//! The wire reads every frame before a rule of the test may lose it. So the record also holds
//! the votes that never arrived, and those must agree with the ones that did.
//!
//! TODO: delete this file with the feature after the adoption.

use super::super::*;
use crate::{
    state::{
        native_execution_tip::taira_cut_fixture::{Cut, CutStore, rehearsal_signer},
        taira_successor::source::published_source,
    },
    sumeragi::{
        driver::traits::{Frame, PendingSend, RecordStore, SendOutcome},
        net::Routed,
        records::register_generated_key,
        test_chain::fixture_keys,
    },
    tx::AcceptedTransaction,
};
use iroha_data_model::{
    Level, NetworkId,
    isi::Log,
    sumeragi_finality::KeyedStateRoot,
    transaction::{FeePaymentIntent, SignedTransaction, TransactionBuilder},
};
use iroha_primitives::time::TimeSource;
use iroha_sumeragi::{
    api::LocalFault,
    message::{BlockHeader as ConsensusHeader, TimeoutCert, VoteKind, WireMessage},
    safety::read_record,
    topology::Topology,
};
use sha2::{Digest as _, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    num::NonZeroUsize,
};

/// How long a test waits for one state before it prints everything and fails.
const LIMIT: Duration = Duration::from_mins(2);
/// How long the drivers get to stop. Their threads are joined without a limit of their own.
const STOP_LIMIT: Duration = Duration::from_mins(1);
/// How long a scenario may take as a whole.
pub(super) const SCENARIO_LIMIT: Duration = Duration::from_mins(10);

/// Run `act`, or end this process with `text` after `limit`.
///
/// Nobody can end a thread that hangs. And the parent shows the output of this child only after
/// the child ended. So without this, a driver that does not stop would show nothing at all.
pub(super) fn in_time<T>(limit: Duration, text: String, act: impl FnOnce() -> T) -> T {
    let (done, waiting) = std::sync::mpsc::channel::<()>();
    let clock = std::thread::spawn(move || {
        if waiting.recv_timeout(limit) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            eprintln!("not finished in {limit:?}, so this test process ends: {text}");
            std::process::abort();
        }
    });
    let result = act();
    drop(done);
    clock.join().unwrap();
    result
}

/// What a seat may sign only once for one height and view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    Proposal,
    Prepare,
    Commit,
    Timeout,
}

impl From<VoteKind> for Kind {
    fn from(kind: VoteKind) -> Self {
        match kind {
            VoteKind::Prepare => Self::Prepare,
            VoteKind::Commit => Self::Commit,
        }
    }
}

/// Where only one statement may exist. A proposal has no signer here: only the leader of the
/// view can sign one, and the seats refuse it from everybody else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Slot {
    pub(super) kind: Kind,
    pub(super) signer: Option<u32>,
    pub(super) height: u64,
    pub(super) view: u64,
}

/// One statement: its exact signed bytes, the block that it names, and how often it was sent.
#[derive(Debug)]
struct Statement {
    bytes: Vec<u8>,
    block: Option<Hash32>,
    sent: usize,
}

/// A certificate that was seen in any message. The one of a timeout names no block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Certificate {
    pub(super) kind: Kind,
    pub(super) height: u64,
    pub(super) view: u64,
    pub(super) block: Option<Hash32>,
}

/// Everything that the seats signed or carried in this run.
#[derive(Debug, Default)]
pub(super) struct Record {
    statements: BTreeMap<Slot, Vec<Statement>>,
    certificates: Vec<Certificate>,
}

impl Record {
    fn sign(&mut self, slot: Slot, block: Option<Hash32>, bytes: Vec<u8>) {
        let statements = self.statements.entry(slot).or_default();
        if let Some(known) = statements.iter_mut().find(|known| known.bytes == bytes) {
            known.sent += 1;
        } else {
            statements.push(Statement {
                bytes,
                block,
                sent: 1,
            });
        }
    }

    fn certify(&mut self, qc: Option<&Qc>) {
        if let Some(qc) = qc {
            self.see(Certificate {
                kind: qc.kind.into(),
                height: qc.height,
                view: qc.view,
                block: Some(qc.block_hash),
            });
        }
    }

    fn time_out(&mut self, certificate: Option<&TimeoutCert>) {
        if let Some(certificate) = certificate {
            self.see(Certificate {
                kind: Kind::Timeout,
                height: certificate.height,
                view: certificate.view,
                block: None,
            });
            self.certify(certificate.high_pqc.as_ref());
        }
    }

    fn see(&mut self, certificate: Certificate) {
        if !self.certificates.contains(&certificate) {
            self.certificates.push(certificate);
        }
    }

    fn note(&mut self, crypto: &BlsCrypto, message: &WireMessage) {
        match message {
            WireMessage::Proposal(message) => {
                let proposal = &message.proposal;
                let slot = Slot {
                    kind: Kind::Proposal,
                    signer: None,
                    height: proposal.height,
                    view: proposal.view,
                };
                self.sign(
                    slot,
                    Some(proposal.block_hash(crypto)),
                    norito::encode_canonical(proposal).unwrap(),
                );
                self.certify(proposal.parent_qc.as_ref());
                self.time_out(proposal.justify.as_ref());
            }
            WireMessage::Vote(vote) => {
                let slot = Slot {
                    kind: vote.kind.into(),
                    signer: Some(vote.signer),
                    height: vote.height,
                    view: vote.view,
                };
                let bytes = norito::encode_canonical(vote).unwrap();
                self.sign(slot, Some(vote.block_hash), bytes);
            }
            WireMessage::Timeout(vote) => {
                let slot = Slot {
                    kind: Kind::Timeout,
                    signer: Some(vote.signer),
                    height: vote.height,
                    view: vote.view,
                };
                let bytes = norito::encode_canonical(&**vote).unwrap();
                self.sign(slot, None, bytes);
                self.certify(vote.high_pqc.as_ref());
            }
            WireMessage::Qc(qc) => self.certify(Some(qc)),
            WireMessage::Tc(certificate) => self.time_out(Some(certificate.as_ref())),
            WireMessage::Status(status) => {
                self.certify(status.committed_qc.as_ref());
                self.certify(status.high_pqc.as_ref());
                self.time_out(status.high_tc.as_ref());
            }
            // Payload rows, requests and answers with final blocks. No seat votes with them.
            _ => {}
        }
    }

    /// Slots in which two different statements were signed. There must be none.
    fn conflicts(&self) -> Vec<Slot> {
        let conflicts = self.statements.iter().filter(|(_, found)| found.len() > 1);
        conflicts.map(|(slot, _)| *slot).collect()
    }

    /// How often the statement in `slot` was sent. 0 means that nobody signed one.
    pub(super) fn sent(&self, slot: Slot) -> usize {
        let found = self.statements.get(&slot);
        found.map_or(0, |found| found.iter().map(|known| known.sent).sum())
    }

    /// The block that the statement in `slot` names.
    pub(super) fn block(&self, slot: Slot) -> Option<Hash32> {
        self.statements.get(&slot)?.first()?.block
    }

    /// Every block that a leader proposed at `height`.
    pub(super) fn proposed(&self, height: u64) -> BTreeSet<Hash32> {
        self.statements
            .iter()
            .filter(|(slot, _)| slot.kind == Kind::Proposal && slot.height == height)
            .flat_map(|(_, found)| found.iter().filter_map(|known| known.block))
            .collect()
    }

    /// The seats that signed a vote of `kind` for `block`.
    pub(super) fn voters(&self, kind: Kind, block: Hash32) -> BTreeSet<u32> {
        self.statements
            .iter()
            .filter(|(slot, found)| {
                slot.kind == kind && found.iter().any(|known| known.block == Some(block))
            })
            .filter_map(|(slot, _)| slot.signer)
            .collect()
    }

    /// The certificates for a height, or for all heights above A with `None`.
    pub(super) fn certificates(&self, height: Option<u64>) -> Vec<Certificate> {
        let wanted = |found: &&Certificate| match height {
            Some(height) => found.height == height,
            None => found.height > super::A,
        };
        self.certificates.iter().filter(wanted).copied().collect()
    }

    /// The highest height of a proposal, a Prepare or a Commit.
    fn highest_vote(&self) -> Option<u64> {
        let votes = self.statements.keys();
        votes
            .filter(|slot| slot.kind != Kind::Timeout)
            .map(|slot| slot.height)
            .max()
    }

    fn lines(&self) -> String {
        let mut text = String::new();
        for (slot, found) in &self.statements {
            for known in found {
                let _ = writeln!(
                    text,
                    "  {:?} {}/{} seat {:?}: block {:?}, sent {} times",
                    slot.kind, slot.height, slot.view, slot.signer, known.block, known.sent
                );
            }
        }
        for found in &self.certificates {
            let _ = writeln!(
                text,
                "  certificate {:?} {}/{}: block {:?}",
                found.kind, found.height, found.view, found.block
            );
        }
        text
    }
}

/// Whether the wire loses a message on its way from one seat to another.
pub(super) type Rule = Box<dyn Fn(usize, usize, &WireMessage) -> bool + Send>;

/// The memory between the seats.
struct Wire {
    crypto: BlsCrypto,
    /// The consensus keys in the order of the committee.
    keys: Vec<PublicKey>,
    routes: parking_lot::Mutex<BTreeMap<usize, Arc<SumeragiIngress>>>,
    rule: parking_lot::Mutex<Option<Rule>>,
    record: parking_lot::Mutex<Record>,
}

/// The end of the wire at one seat.
struct Line {
    from: usize,
    wire: Arc<Wire>,
}

impl Net for Line {
    fn send(&self, to: &PublicKey, frame: &Frame) -> SendOutcome {
        let wire = &self.wire;
        let Some(to) = wire.keys.iter().position(|key| key == to) else {
            return SendOutcome::Rejected;
        };
        let message = WireMessage::decode(&frame.bytes, frame.bytes.len())
            .expect("a driver sends only canonical messages");
        wire.record.lock().note(&wire.crypto, &message);
        let lost = |rule: &Rule| rule(self.from, to, &message);
        if wire.rule.lock().as_ref().is_some_and(lost) {
            return SendOutcome::Admitted;
        }
        Box::new(Sending {
            from: self.from,
            to,
            wire: Arc::clone(wire),
            frame: frame.clone(),
        })
        .retry()
    }
}

/// One frame that its receiver has not taken yet.
struct Sending {
    from: usize,
    to: usize,
    wire: Arc<Wire>,
    frame: Frame,
}

impl PendingSend for Sending {
    fn retry(self: Box<Self>) -> SendOutcome {
        let route = self.wire.routes.lock().get(&self.to).cloned();
        let Some(ingress) = route else {
            // The seat does not run. The real transport loses the frame too.
            return SendOutcome::Admitted;
        };
        match ingress.deliver(&self.wire.keys[self.from], &self.frame) {
            Routed::Delivered => SendOutcome::Admitted,
            Routed::Refused | Routed::UnknownInstance => SendOutcome::Backpressured(self),
            _ => SendOutcome::Rejected,
        }
    }
}

/// What the driver of one seat reported.
#[derive(Default)]
struct Reports {
    /// Heights at which the executor gave no verdict.
    failed: parking_lot::Mutex<BTreeSet<u64>>,
    lines: parking_lot::Mutex<BTreeMap<String, usize>>,
}

impl Reports {
    fn note(&self, line: String) {
        *self.lines.lock().entry(line).or_default() += 1;
    }
}

impl Observer for Reports {
    fn fault(&self, fault: &LocalFault) {
        if let LocalFault::ExecutorFailed { height } = fault {
            self.failed.lock().insert(*height);
        }
        self.note(format!("{fault:?}"));
    }

    fn halt(&self, reason: &HaltReason) {
        self.note(format!("halted: {reason:?}"));
    }

    fn stopped(&self, worker: crate::sumeragi::driver::Worker) {
        self.note(format!("stopped: {worker:?}"));
    }
}

/// The digests of the only transactions of A+1 and A+2 that the signed choices of a seat name.
#[derive(Clone)]
pub(super) struct Choices {
    pub(super) present: [[u8; 32]; 2],
    pub(super) earlier: Vec<[[u8; 32]; 2]>,
}

impl Choices {
    /// The first choices: they replace none.
    pub(super) fn first(transactions: [&SignedTransaction; 2]) -> Self {
        Self {
            present: transactions.map(digest),
            earlier: Vec::new(),
        }
    }

    /// Choices that replace `earlier`.
    pub(super) fn replacing(
        transactions: [&SignedTransaction; 2],
        earlier: [&SignedTransaction; 2],
    ) -> Self {
        Self {
            present: transactions.map(digest),
            earlier: vec![earlier.map(digest)],
        }
    }
}

fn digest(transaction: &SignedTransaction) -> [u8; 32] {
    Sha256::digest(transaction.encode_wire_v1().unwrap()).into()
}

/// Start the logger and the instruction registry of this process, before anything is encoded.
pub(super) fn start_process() {
    // The actor of the global logger must outlive every driver.
    static LOGGER_RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> =
        std::sync::OnceLock::new();
    let runtime = LOGGER_RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap()
    });
    let _logger = {
        let _entered = runtime.enter();
        iroha_logger::test_logger()
    };
    iroha_genesis::init_instruction_registry();
}

/// One private copy at A whose executor stands ready. No seat uses it yet.
///
/// Each copy builds its World by itself from the same fixed inputs.
pub(super) struct PrivateCopy {
    pub(super) prepared: PreparedTairaCut,
    pub(super) store: CutStore,
    lanes: tempfile::TempDir,
}

impl PrivateCopy {
    pub(super) fn new() -> Self {
        let store = CutStore::with(Cut::rehearsal());
        let lanes = tempfile::tempdir().unwrap();
        let prepared = prepare_at_taira_cut(TairaCutInputs {
            state: Arc::clone(store.state()),
            events: tokio::sync::broadcast::channel(16).0,
            lanes: lanes.path().join("lanes"),
        })
        .unwrap();
        Self {
            prepared,
            store,
            lanes,
        }
    }

    /// The State root at A.
    pub(super) fn root(&self) -> KeyedStateRoot {
        published_source(self.store.state()).unwrap()
    }

    /// The seats of A+1 in its first view: leader, second voter, proxy tail, reserve.
    ///
    /// The core computes the same from the same input. The first three make a quorum.
    pub(super) fn order(&self) -> [usize; 4] {
        let prepared = &self.prepared;
        let height = super::A + 1;
        let state = prepared.state.view();
        let window = state.world().parameters().sumeragi().demotion_window.get();
        let config = state.world().consensus_schedule().ready(height).unwrap();
        let config = config.height_config().unwrap();
        let init = prepared.init(window, Vec::new(), Vec::new()).unwrap();
        let topology = Topology::compute(
            &*prepared.crypto,
            &prepared.identity.instance,
            &config.epoch,
            &config.committee,
            height,
            GENESIS_HEIGHT,
            window,
            &init.recent_headers,
        );
        let round = topology.round(0);
        let order = round.order().iter();
        let order = order.map(|seat| usize::try_from(*seat).unwrap());
        order.collect::<Vec<_>>().try_into().unwrap()
    }

    /// The certified block at `height` of this copy.
    pub(super) fn block(&self, height: u64) -> SharedSignedBlock {
        stored(self.store.state(), height)
    }

    /// Replay `block`, which another seat stored.
    pub(super) fn replay(&mut self, block: &SignedBlock) -> Result<(), NodeError> {
        // Every State funds its own blocks, so this copy needs one of its own.
        let budget = self.store.state().ivm_execution_budget();
        let block = SharedSignedBlock::try_new(block.clone(), &budget)
            .map_err(|(_, error)| error)
            .unwrap();
        self.prepared.replay_certified(block)
    }
}

fn stored(state: &State, height: u64) -> SharedSignedBlock {
    let height = NonZeroUsize::new(usize::try_from(height).unwrap()).unwrap();
    let budget = state.ivm_execution_budget();
    let block = state.kura().get_block(height, &budget).unwrap();
    block.expect("the block is stored before it is applied")
}

/// What the seats must agree on. Their certificates may name different signers.
#[derive(PartialEq, Eq)]
pub(super) struct Agreed {
    pub(super) header: ConsensusHeader,
    result: Vec<u8>,
    availability: Vec<u8>,
    ledger: Vec<u8>,
}

impl Agreed {
    pub(super) fn of(block: &SignedBlock) -> Self {
        let certificate = block.commit_certificate().expect("a final block");
        let ledger = block.clone().with_commit_certificate(None);
        Self {
            header: norito::decode_canonical(certificate.consensus_header()).unwrap(),
            result: certificate.result_preimage().to_vec(),
            availability: certificate.availability().to_vec(),
            ledger: ledger.encode_wire().unwrap(),
        }
    }
}

/// The only transaction of `block`.
pub(super) fn only_transaction(block: &SignedBlock) -> &SignedTransaction {
    let mut transactions = block.external_transactions();
    let first = transactions.next().expect("one transaction");
    assert!(transactions.next().is_none(), "exactly one transaction");
    assert_eq!(block.external_entrypoints_slice().len(), 1);
    first
}

/// One running seat.
struct Seat {
    // First, so that the driver stops before its store goes away.
    running: RunningTairaCut,
    queue: Arc<Queue>,
    reports: Arc<Reports>,
    store: CutStore,
    _lanes: tempfile::TempDir,
}

impl Seat {
    fn height(&self) -> u64 {
        u64::try_from(self.store.state().view().height()).unwrap()
    }

    fn applied(&self, height: u64) -> bool {
        let status = self.running.driver.handle().status();
        self.height() >= height && status.is_some_and(|status| status.applied_height >= height)
    }

    fn line(&self) -> String {
        let driver = self.running.driver.handle();
        let consensus = driver.status().map_or_else(
            || "the core has not started".to_owned(),
            |status| {
                format!(
                    "round {}/{} stage {}, committed {}, applied {}, abstaining {}, unanchored {}",
                    status.height,
                    status.view,
                    status.stage,
                    status.committed_height,
                    status.applied_height,
                    status.abstaining,
                    status.unanchored
                )
            },
        );
        format!(
            "{consensus}, State at {}, {} in the queue, halted {:?}, reports {:?}",
            self.height(),
            self.queue.queued_len(),
            driver.halted(),
            self.reports.lines.lock()
        )
    }
}

/// One run of up to four seats.
pub(super) struct Rehearsal {
    seats: BTreeMap<usize, Seat>,
    wire: Arc<Wire>,
    keys: Vec<KeyPair>,
    /// Records, installation log and body store of each seat. They outlive a stopped seat.
    homes: Vec<tempfile::TempDir>,
    local: SumeragiLocalOverrides,
    /// The instance that the seats sign for, from the first start.
    instance: Option<Hash32>,
}

impl Rehearsal {
    /// No seat runs yet. The view times are the defaults for four seats.
    pub(super) fn new() -> Self {
        // The committee stands in the order of the keys, as in the re-signed A.
        let mut keys = fixture_keys();
        keys.sort_by_key(|key| core_key(key.public_key()).unwrap());
        let wire = Wire {
            crypto: BlsCrypto::new(),
            keys: keys
                .iter()
                .map(|key| core_key(key.public_key()).unwrap())
                .collect(),
            routes: parking_lot::Mutex::default(),
            rule: parking_lot::Mutex::default(),
            record: parking_lot::Mutex::default(),
        };
        Self {
            seats: BTreeMap::new(),
            wire: Arc::new(wire),
            homes: keys.iter().map(|_| tempfile::tempdir().unwrap()).collect(),
            keys,
            local: SumeragiLocalOverrides::default(),
            instance: None,
        }
    }

    /// The same with another base time for the views.
    ///
    /// With the default a view ends two seconds after its proposal arrived. A debug build on a
    /// busy Mac can need longer than that for one block. These are the ordinary local settings
    /// of a node, and no constant of the protocol changes.
    pub(super) fn with_views(base: Duration) -> Self {
        let mut run = Self::new();
        run.local.t_base = Some(base);
        run.local.t_max = Some(base.max(Duration::from_secs(30)));
        run
    }

    /// Start `seat` on `copy` with its own records.
    pub(super) fn start(&mut self, seat: usize, copy: PrivateCopy, choices: &Choices) {
        let PrivateCopy {
            prepared,
            store,
            lanes,
        } = copy;
        let home = self.homes[seat].path();
        let config = NodeConfig {
            role: NodeRole::Validator,
            records_dir: home.join("records"),
            installation_log: home.join("keys/installation.log"),
            bodies_dir: home.join("bodies"),
            local: self.local,
            assert_fresh_key: false,
            retired_keys: Vec::new(),
        };
        let key_pair = self.keys[seat].clone();
        if !config.records_dir.exists() {
            first_record(&config, &prepared, &key_pair);
        }
        let queue = Arc::new(Queue::test(
            iroha_config::parameters::actual::Queue::default(),
            &TimeSource::new_system(),
        ));
        let reports = Arc::new(Reports::default());
        let inputs = StartInputs {
            net: Arc::new(Line {
                from: seat,
                wire: Arc::clone(&self.wire),
            }),
            queue: Arc::clone(&queue),
            key_pair,
            beacon_signer: None,
            config,
            observer: reports.clone(),
            driver: DriverConfig::default(),
        };
        let running = prepared
            .start(inputs, choices.present, choices.earlier.clone())
            .unwrap();
        self.instance = Some(running.instance);
        let ingress = Arc::clone(&running.ingress);
        self.wire.routes.lock().insert(seat, ingress);
        let started = Seat {
            running,
            queue,
            reports,
            store,
            _lanes: lanes,
        };
        assert!(self.seats.insert(seat, started).is_none());
    }

    /// Stop `seat` and drop its private copy. Records, log and bodies stay.
    ///
    /// The stop is an orderly one. The process does not die here.
    pub(super) fn stop(&mut self, seat: usize) {
        self.shut_down(vec![seat]);
        self.require_stored_votes(seat);
    }

    /// Stop the drivers of `seats`, each before its private copy goes away.
    fn shut_down(&mut self, seats: Vec<usize>) {
        if seats.is_empty() {
            return;
        }
        // From here on these seats lose every frame, so no driver waits for one of them.
        for seat in &seats {
            self.wire.routes.lock().remove(seat);
        }
        let text = format!("stop the drivers of {seats:?}\n{}", self.describe());
        in_time(STOP_LIMIT, text, || {
            for seat in seats {
                let stopped = self.seats.remove(&seat).unwrap();
                stopped.running.shutdown();
            }
        });
    }

    /// Compare the stored safety record of a stopped seat with what it sent.
    ///
    /// The proxy tail keeps its own vote to itself at first, so a second vote of it could stay
    /// off the wire. The record holds the last vote of each kind, whether it was sent or not.
    fn require_stored_votes(&self, seat: usize) {
        let home = self.homes[seat].path();
        let store = FileRecordStore::open(home.join("records"), home.join("keys/installation.log"))
            .unwrap();
        let instance = self.instance.expect("the seat ran");
        let key = &self.wire.keys[seat];
        let stored = RecordStore::load(&store, &instance, key).unwrap();
        let stored = read_record(&self.wire.crypto, &instance, key, &stored).unwrap();
        let stored = stored.expect("the seat ran with a record");
        let signer = Some(u32::try_from(seat).unwrap());
        let last = stored.prepare;
        let first = stored.first_prepare.map(|(vote, _)| vote);
        let prepares = [last, first].into_iter().flatten();
        let prepares = prepares.map(|vote| (Kind::Prepare, signer, vote.view, vote.block_hash));
        let commit = stored.lock.iter();
        let commit = commit.map(|qc| (Kind::Commit, signer, qc.view, qc.block_hash));
        let proposal = stored.proposal.iter();
        let proposal = proposal.map(|own| (Kind::Proposal, None, own.view, own.block_hash));
        for (kind, signer, view, block) in prepares.chain(commit).chain(proposal) {
            let slot = Slot {
                kind,
                signer,
                height: stored.height,
                view,
            };
            assert!(slot.height <= super::A + 2, "seat {seat} signed {slot:?}");
            let sent = self.record(|record| record.block(slot));
            assert!(
                sent.is_none_or(|sent| sent == block),
                "seat {seat} stored {block:?} for {slot:?} and sent {sent:?}"
            );
        }
    }

    /// Lose the messages that `rule` names, from now on.
    pub(super) fn lose(&self, rule: impl Fn(usize, usize, &WireMessage) -> bool + Send + 'static) {
        *self.wire.rule.lock() = Some(Box::new(rule));
    }

    /// Deliver everything again. The drivers repeat what was lost.
    pub(super) fn deliver_all(&self) {
        *self.wire.rule.lock() = None;
    }

    /// Put `transaction` into the queues of `seats`, as the program of the cut does.
    pub(super) fn hand_in(&self, seats: &[usize], transaction: &SignedTransaction) {
        for seat in seats {
            let seat = &self.seats[seat];
            let state = seat.store.state();
            let accepted = {
                let parameters = state.transaction_admission_parameters();
                AcceptedTransaction::accept(
                    transaction.clone(),
                    state.network_id_ref(),
                    parameters.sumeragi().max_clock_drift(),
                    parameters.transaction(),
                    parameters.require_crypto_policy().unwrap(),
                )
                .unwrap()
            };
            seat.queue
                .push_with_lane_with_state(accepted, state)
                .unwrap();
            seat.running.transactions_available();
        }
    }

    pub(super) fn record<T>(&self, read: impl FnOnce(&Record) -> T) -> T {
        read(&self.wire.record.lock())
    }

    /// Whether the executor of `seat` gave no verdict at `height`.
    pub(super) fn failed(&self, seat: usize, height: u64) -> bool {
        self.seats[&seat].reports.failed.lock().contains(&height)
    }

    /// Wait until `done`. The test prints every seat and every statement, and fails, if a seat
    /// halts or the limit is reached.
    pub(super) fn wait(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let limit = Instant::now() + LIMIT;
        while !done(self) {
            for (index, seat) in &self.seats {
                let halted = seat.running.driver.handle().halted();
                assert!(
                    halted.is_none(),
                    "seat {index} halted while the test waits for: {what}\n{}",
                    self.describe()
                );
            }
            assert!(
                Instant::now() < limit,
                "not reached in {LIMIT:?}: {what}\n{}",
                self.describe()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Wait until `seats` applied `height`.
    pub(super) fn wait_applied(&self, seats: &[usize], height: u64) {
        self.wait(&format!("seats {seats:?} applied {height}"), |run| {
            seats.iter().all(|seat| run.seats[seat].applied(height))
        });
        for &seat in seats {
            assert_eq!(
                self.state(seat).transactions_latest_height_for_testing(),
                usize::try_from(height).unwrap(),
                "transaction membership of seat {seat} at height {height}"
            );
        }
    }

    fn describe(&self) -> String {
        let mut text = String::new();
        for (index, seat) in &self.seats {
            let _ = writeln!(text, "seat {index}: {}", seat.line());
        }
        text + &self.record(Record::lines)
    }

    /// State of the running `seat`.
    pub(super) fn state(&self, seat: usize) -> &Arc<State> {
        self.seats[&seat].store.state()
    }

    pub(super) fn height(&self, seat: usize) -> u64 {
        self.seats[&seat].height()
    }

    /// The highest view in which a seat stands now.
    pub(super) fn highest_view(&self) -> u64 {
        let status = |seat: &Seat| seat.running.driver.handle().status();
        let views = self.seats.values().filter_map(status);
        views.map(|status| status.view).max().unwrap()
    }

    /// The key of `seat` in the form of the consensus code.
    pub(super) fn key(&self, seat: usize) -> PublicKey {
        self.wire.keys[seat].clone()
    }

    pub(super) fn block(&self, seat: usize, height: u64) -> SharedSignedBlock {
        stored(self.state(seat), height)
    }

    /// Require the same final block at `height` on all of `seats`, with only `transaction`.
    pub(super) fn require_same(
        &self,
        seats: &[usize],
        height: u64,
        transaction: &SignedTransaction,
    ) -> Agreed {
        let expected = Agreed::of(&self.block(seats[0], height));
        for seat in seats {
            let block = self.block(*seat, height);
            assert!(
                Agreed::of(&block) == expected,
                "seat {seat} stored another block at {height} than seat {}\n{}",
                seats[0],
                self.describe()
            );
            assert_eq!(only_transaction(&block), transaction, "seat {seat}");
        }
        expected
    }

    /// Rebuild the State of `seats` at their tip, and require the certified root and one root.
    pub(super) fn require_same_state(&self, seats: &[usize]) {
        let root = |seat: usize| self.state(seat).verify_replayed_state_commitment().unwrap();
        let expected = root(seats[0]);
        for seat in seats {
            assert!(root(*seat) == expected, "the State of seat {seat} differs");
        }
    }

    /// Stop every seat, and require that nobody signed two different statements in one slot and
    /// that nobody proposed or voted above A+2, neither on the wire nor in the records.
    pub(super) fn finish(mut self) {
        for (index, seat) in &self.seats {
            let halted = seat.running.driver.handle().halted();
            assert!(halted.is_none(), "seat {index}\n{}", self.describe());
        }
        let seats = self.seats.keys().copied().collect::<Vec<_>>();
        self.shut_down(seats.clone());
        for seat in seats {
            self.require_stored_votes(seat);
        }
        self.record(|record| {
            let conflicts = record.conflicts();
            assert!(conflicts.is_empty(), "{conflicts:?}\n{}", record.lines());
            assert!(record.highest_vote() <= Some(super::A + 2));
        });
    }
}

impl Drop for Rehearsal {
    /// After a failure the seats still run. They stop here, also with a limit.
    fn drop(&mut self) {
        self.shut_down(self.seats.keys().copied().collect());
    }
}

/// Give the key of a seat the first safety record. The seats of the network have theirs.
fn first_record(config: &NodeConfig, prepared: &PreparedTairaCut, key: &KeyPair) {
    let own = core_key(key.public_key()).unwrap();
    let records = FileRecordStore::open(&config.records_dir, &config.installation_log).unwrap();
    register_generated_key(&records, &own).unwrap();
    install(
        &records,
        &*prepared.crypto,
        &prepared.identity.instance,
        prepared.identity.genesis_epoch,
        &[(own, false)],
        GENESIS_HEIGHT,
        None,
    )
    .unwrap();
}

/// A transaction of the test account on `network` that only writes a log line.
pub(super) fn transaction(network: NetworkId, text: &str) -> SignedTransaction {
    let key = rehearsal_signer();
    let mut builder = TransactionBuilder::new(
        network,
        AccountId::new(key.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_ttl(Duration::from_hours(1));
    builder
        .with_instructions([Log::new(Level::INFO, text.to_owned())])
        .sign(key.private_key())
}

/// A test must be able to fail on two votes of one seat, so the record must see them.
#[test]
fn the_record_finds_two_different_statements_of_one_slot() {
    let slot = Slot {
        kind: Kind::Prepare,
        signer: Some(2),
        height: 4,
        view: 0,
    };
    let block = |byte| Some(Hash32([byte; 32]));
    let mut record = Record::default();
    record.sign(slot, block(1), vec![1]);
    record.sign(slot, block(1), vec![1]);
    // Another view is another slot.
    record.sign(Slot { view: 1, ..slot }, block(2), vec![2]);
    assert_eq!(record.sent(slot), 2);
    assert_eq!(record.block(slot), block(1));
    assert!(record.conflicts().is_empty());
    record.sign(slot, block(2), vec![2]);
    assert_eq!(record.conflicts(), vec![slot]);
    assert_eq!(
        record.voters(Kind::Prepare, Hash32([2; 32])),
        BTreeSet::from([2])
    );
    assert_eq!(record.highest_vote(), Some(4));
}
