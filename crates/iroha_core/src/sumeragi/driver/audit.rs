//! Audit lines of the driver (`specs/sumeragi.md` §13.5 soak): one line per durable safety
//! record and one per applied block, from which the multi-process soak
//! (`scripts/sumeragi_soak.py`) computes its oracles.
//!
//! - `sumeragi block applied` (INFO), logged by the executor worker once `commit` made the block
//!   the applied state, for every instance (global and lanes): O-AGR, O-LIVE and O-PERF.
//! - `sumeragi record durable` (DEBUG), logged by the persistence worker once the record is
//!   durable, before any effect it covers leaves the node (§7.4, §12.3 O2): O-SIGN. Enable it
//!   with the log filter `iroha_core::sumeragi::driver::audit=debug`.
//! - At DEBUG, `sumeragi certified block queued` marks a post-barrier CommitQC and
//!   `sumeragi block worker completed` records monotonic service time and outcome for
//!   each execution, preparation, durable append and publication attempt.
//! - `sumeragi persistence attempt` (DEBUG) separates body and record service time
//!   from queueing and the time spent behind the publication barrier. Only
//!   `sumeragi record durable` supplies signing evidence.
//! - `sumeragi global proposal attempt` (DEBUG) records one builder call, including
//!   refusals. A local attempt has no certified identity or signing authority.
//! - `sumeragi body store completed` (DEBUG) records service time and outcome of each body
//!   publication, retirement and lock-superseded release attempt of the persistence worker,
//!   which runs its writes one at a time. A publication lies inside the body's
//!   `sumeragi persistence attempt`: never add the two. Its `ok` means completed, not durable;
//!   the attempt of the record that names the body carries the flush.
//!
//! Hashes and keys are lowercase hex. `signed` lists the durable signing state at
//! `height` (`-` when empty), comma-separated:
//!
//! - `reserved_proposal:<view>:<block>` for an unsigned proposal reservation, or
//!   `proposal:<view>:<block>` once the record also holds the signature;
//! - `prepare:<view>:<block>:<result>`: the last Prepare with persisted signature bytes;
//!   an unsigned reservation is not a signed vote;
//! - `lock:<view>:<block>:<result>`: the lock, which also records every Commit
//!   vote (a Commit at `(h, v)` is always for the lock of view `v`, §6.5);
//! - `timeout:<view>:<view of the carried PrepareQC, or ->`: the last timeout.
//!
//! A record replaced before it was written is never logged, but every signature that leaves the
//! node is covered by a logged record of the same or a later state of its key (§7.4 O-PBS).

use core::fmt;
use std::time::Instant;

use iroha_sumeragi::{
    api::ExecOutcome, availability::AvailableBody, message::Qc, safety::SafetyRecord, types::Hash32,
};

use super::{
    exec::{ExecDone, ExecOp},
    persist::Write,
    traits::PublicationError,
};
#[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
use crate::private_settlement::process_cut;

/// Sequential phases of one local Global offer, before RS16 authoring.
#[derive(Clone, Copy)]
pub(in crate::sumeragi) enum ProposalStage {
    Demand,
    Merge,
    Parent,
    Selection,
    Assembly,
    Encoding,
}

/// Observation only. No job, view, allocation or block reference survives a sample.
pub(in crate::sumeragi) struct ProposalTiming {
    since: Option<Instant>,
    stage: ProposalStage,
    micros: [u64; 6],
    merge_work: iroha_fs::CustodyWorkV1,
    merge_failed: bool,
}

impl ProposalTiming {
    pub(in crate::sumeragi) fn start() -> Self {
        Self {
            since: tracing::enabled!(tracing::Level::DEBUG).then(Instant::now),
            stage: ProposalStage::Demand,
            micros: [0; 6],
            merge_work: iroha_fs::CustodyWorkV1::default(),
            merge_failed: false,
        }
    }

    pub(in crate::sumeragi) fn enter(&mut self, next: ProposalStage) {
        let Some(start) = self.since else {
            return;
        };
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(start).as_micros();
        let slot = &mut self.micros[self.stage as usize];
        *slot = slot.saturating_add(u64::try_from(elapsed).unwrap_or(u64::MAX));
        if matches!(self.stage, ProposalStage::Merge) {
            self.merge_work = iroha_fs::CustodyWorkV1::current_thread().since(self.merge_work);
        }
        if matches!(next, ProposalStage::Merge) {
            self.merge_work = iroha_fs::CustodyWorkV1::current_thread();
        }
        self.stage = next;
        self.since = Some(now);
    }

    /// Stop before failure cleanup releases the State view and runs refund callbacks.
    pub(in crate::sumeragi) fn end_merge(&mut self, succeeded: bool) {
        self.enter(ProposalStage::Parent);
        self.merge_failed = !succeeded;
    }

    pub(in crate::sumeragi) fn finish(
        mut self,
        height: u64,
        view: u64,
        result: &Result<Option<iroha_sumeragi::proposal_admission::BuiltPayload>, PublicationError>,
    ) {
        if self.since.is_none() {
            return;
        }
        let last = if self.merge_failed {
            ProposalStage::Merge
        } else {
            let last = self.stage;
            self.enter(ProposalStage::Encoding);
            last
        };
        let stage = match last {
            ProposalStage::Demand => "demand",
            ProposalStage::Merge => "merge",
            ProposalStage::Parent => "parent",
            ProposalStage::Selection => "selection",
            ProposalStage::Assembly => "assembly",
            ProposalStage::Encoding => "encoding",
        };
        let outcome = match result {
            Ok(Some(_)) => "ready",
            Ok(None) => "empty",
            Err(PublicationError::Retryable(_)) => "retry",
            Err(PublicationError::Deferred(_)) => "deferred",
            Err(PublicationError::RecoveryRequired(_) | PublicationError::RecoveryRefusal(_)) => {
                "recovery_required"
            }
        };
        let [
            demand_us,
            merge_us,
            parent_us,
            selection_us,
            assembly_us,
            encoding_us,
        ] = self.micros;
        let elapsed_us = self.micros.into_iter().fold(0_u64, u64::saturating_add);
        iroha_logger::debug!(
            height, view, stage = %stage, outcome = %outcome, elapsed_us,
            demand_us, merge_us, parent_us, selection_us, assembly_us, encoding_us,
            merge_walks = self.merge_work.ancestry_walks,
            merge_opens = self.merge_work.ancestry_opens,
            "sumeragi global proposal attempt"
        );
    }
}

/// One local storage attempt, without retaining the body or cloning the record.
pub(super) struct PersistenceTiming(Instant);

impl PersistenceTiming {
    pub(super) fn start(write: &Write) -> Option<Self> {
        (matches!(write, Write::Body(_) | Write::Record(_))
            && tracing::enabled!(tracing::Level::DEBUG))
        .then(|| Self(Instant::now()))
    }

    pub(super) fn finish(self, write: &Write, ok: bool) {
        let elapsed_us = u64::try_from(self.0.elapsed().as_micros()).unwrap_or(u64::MAX);
        let outcome = if ok { "ok" } else { "retry" };
        match write {
            Write::Body(body) => iroha_logger::debug!(
                instance = %body.header().instance, height = body.header().height,
                block = %body.source().block_hash(), phase = %"body", outcome = %outcome,
                elapsed_us, "sumeragi persistence attempt"
            ),
            Write::Record(record) => iroha_logger::debug!(
                instance = %record.instance, height = record.height,
                phase = %"record", outcome = %outcome, elapsed_us,
                "sumeragi persistence attempt"
            ),
            Write::Prune(_) | Write::Release { .. } => {}
        }
    }
}

/// Core has released this certificate through its durability barrier to the apply queue.
pub(super) fn commit_queued(qc: &Qc) {
    iroha_logger::debug!(
        instance = %qc.instance, height = qc.height, view = qc.view, block = %qc.block_hash, result = %qc.result,
        "sumeragi certified block queued"
    );
}

/// Time the original worker call only when per-block audit logging is enabled.
pub(super) struct WorkerTiming {
    phase: &'static str,
    instance: Hash32,
    height: u64,
    block: Hash32,
    certified: bool,
    started: Instant,
    /// The body whose durable append the test daemon reports to its process cuts.
    #[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
    append: Option<std::sync::Arc<super::exec::Commit>>,
}

impl WorkerTiming {
    pub(super) fn start(op: &ExecOp) -> Option<Self> {
        let enabled = tracing::enabled!(tracing::Level::DEBUG);
        #[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
        let append = match op {
            ExecOp::Append(commit) => Some(std::sync::Arc::clone(commit)),
            _ => None,
        };
        #[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
        let enabled = enabled || append.is_some();
        if !enabled {
            return None;
        }
        let (phase, body, block, certified) = match op {
            ExecOp::Execute {
                block,
                block_hash,
                certified,
            } => ("execute", block.as_ref(), *block_hash, *certified),
            ExecOp::Prepare(commit) => ("prepare", &commit.block, commit.qc.block_hash, true),
            ExecOp::Append(commit) => ("append", &commit.block, commit.qc.block_hash, true),
            ExecOp::Commit(commit) => ("publish", &commit.block, commit.qc.block_hash, true),
            _ => return None,
        };
        Some(Self {
            phase,
            instance: body.header().instance,
            height: body.header().height,
            block,
            certified,
            started: Instant::now(),
            #[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
            append,
        })
    }

    pub(super) fn finish(self, done: &ExecDone) {
        #[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
        if let (Some(commit), ExecDone::Appended { durable: true, .. }) = (&self.append, done) {
            process_cut::after_carrier(
                process_cut::CarrierStage::Kura,
                commit.block.payload().as_slice(),
            );
        }
        let elapsed = self.started.elapsed();
        let outcome =
            match done {
                ExecDone::Executed(Ok(Some(ExecOutcome::Valid { .. })))
                | ExecDone::Prepared(Ok(Some(_)))
                | ExecDone::Appended { durable: true, .. }
                | ExecDone::Committed(Ok(_)) => "ok",
                ExecDone::Executed(Ok(None)) => "missing_parent",
                ExecDone::Executed(Ok(Some(ExecOutcome::Invalid)))
                | ExecDone::Prepared(Ok(None)) => "invalid",
                ExecDone::Executed(Ok(Some(ExecOutcome::Failed(_)))) => "failed",
                ExecDone::Executed(Ok(Some(ExecOutcome::Cancelled))) => "cancelled",
                ExecDone::Executed(Err(error))
                | ExecDone::Prepared(Err(error))
                | ExecDone::Committed(Err(error)) => match error {
                    PublicationError::Retryable(_) => "retry",
                    PublicationError::Deferred(_) => "deferred",
                    PublicationError::RecoveryRequired(_)
                    | PublicationError::RecoveryRefusal(_) => "recovery_required",
                },
                ExecDone::Appended {
                    deferred: Some(_), ..
                } => "deferred",
                ExecDone::Appended { .. } => "retry",
                _ => return,
            };
        iroha_logger::debug!(
            instance = %self.instance, height = self.height, block = %self.block,
            phase = %self.phase, certified = self.certified, outcome = %outcome,
            elapsed_us = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX),
            "sumeragi block worker completed"
        );
    }
}

/// Time one body-store write only when per-block audit logging is enabled.
///
/// Dropping it logs the attempt, so an early error and an unwind are timed as well.
pub(in crate::sumeragi) struct StoreTiming {
    write: &'static str,
    instance: Hash32,
    height: u64,
    succeeded: bool,
    started: Instant,
}

impl StoreTiming {
    pub(in crate::sumeragi) fn start(
        write: &'static str,
        instance: Hash32,
        height: u64,
    ) -> Option<Self> {
        if !tracing::enabled!(tracing::Level::DEBUG) {
            return None;
        }
        Some(Self {
            write,
            instance,
            height,
            succeeded: false,
            started: Instant::now(),
        })
    }

    /// Log a successful attempt; every other end of the attempt is retried.
    pub(in crate::sumeragi) fn succeeded(timing: Option<Self>) {
        if let Some(mut timing) = timing {
            timing.succeeded = true;
        }
    }
}

impl Drop for StoreTiming {
    fn drop(&mut self) {
        iroha_logger::debug!(
            instance = %self.instance, height = self.height, write = %self.write,
            outcome = %if self.succeeded { "ok" } else { "retry" },
            elapsed_us = u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX),
            "sumeragi body store completed"
        );
    }
}

/// Log that `record` is durable. Called by the persistence worker right after the write.
pub(super) fn record_durable(record: &SafetyRecord) {
    iroha_logger::debug!(
        instance = %record.instance,
        key = %Hex(record.key.as_bytes()),
        height = record.height,
        epoch = record.epoch.epoch,
        signed = %Signed(record),
        "sumeragi record durable"
    );
}

/// Log that `block`, certified by `commit_qc`, is the applied state. Called by the executor
/// worker right after a successful `commit`.
pub(super) fn block_applied(block: &AvailableBody, commit_qc: &Qc) {
    iroha_logger::info!(
        process_id = std::process::id(),
        instance = %commit_qc.instance,
        height = commit_qc.height,
        view = commit_qc.view,
        origin_view = block.header().origin_view,
        block = %commit_qc.block_hash,
        result = %commit_qc.result,
        proposer = block.header().proposer,
        payload_bytes = block.header().payload_len,
        "sumeragi block applied"
    );
    #[cfg(any(test, feature = "test-network-private-settlement-evidence"))]
    process_cut::after_carrier(process_cut::CarrierStage::World, block.payload().as_slice());
}

/// Lowercase hex of raw bytes.
pub(super) struct Hex<'a>(pub(super) &'a [u8]);

impl fmt::Display for Hex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

/// The `signed` field of a durable record (grammar in the module documentation).
struct Signed<'a>(&'a SafetyRecord);

impl fmt::Display for Signed<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let record = self.0;
        let mut entries: Vec<String> = Vec::with_capacity(4);
        if let Some(proposal) = &record.proposal {
            let kind = if record.proposal_signature.is_some()
                || cfg!(all(test, sumeragi_core_mutation = "HC1127"))
            {
                "proposal"
            } else {
                "reserved_proposal"
            };
            entries.push(format!("{kind}:{}:{}", proposal.view, proposal.block_hash));
        }
        if let Some(vote) = &record.prepare
            && record.prepare_signature.is_some()
        {
            entries.push(format!(
                "prepare:{}:{}:{}",
                vote.view, vote.block_hash, vote.result
            ));
        }
        if let Some(lock) = &record.lock {
            entries.push(format!(
                "lock:{}:{}:{}",
                lock.view, lock.block_hash, lock.result
            ));
        }
        if let Some(timeout) = &record.timeout {
            let carried = timeout
                .hq()
                .map_or_else(|| "-".to_owned(), |view| view.to_string());
            entries.push(format!("timeout:{}:{carried}", timeout.view));
        }
        if entries.is_empty() {
            f.write_str("-")
        } else {
            f.write_str(&entries.join(","))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};

    use iroha_sumeragi::{
        message::VoteKind,
        safety::{RecordedProposal, RecordedTimeout, RecordedVote},
        testing::{FakeCrypto, TEST_EPOCH},
        types::{ChainParams, Committee, Hash32, HeightConfig, PublicKey},
    };
    use tracing::{
        Event, Metadata, Subscriber,
        field::{Field, Visit},
        span,
        subscriber::Interest,
    };

    use super::{
        super::{
            exec::{Commit, ExecDone, ExecOp},
            persist::{Write, perform},
            run_exec,
            tests::{
                block, commit_qc,
                fakes::{FakeBlocks, FakeBodies, FakeExecutor, FakeRecords},
            },
        },
        *,
    };

    /// One captured event: its level, message and the other fields, rendered.
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Line {
        level: String,
        message: String,
        fields: Vec<(String, String)>,
    }

    impl Line {
        fn field(&self, name: &str) -> Option<&str> {
            self.fields
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        }
    }

    /// A subscriber that keeps every event of the thread it is the default of.
    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<Line>>>);

    impl Capture {
        /// Run `f` with this subscriber and return the audit lines it logged.
        fn lines(f: impl FnOnce()) -> Vec<Line> {
            Self::matching(f, |line| {
                line.message == "sumeragi record durable"
                    || line.message == "sumeragi block applied"
            })
        }

        fn matching(f: impl FnOnce(), keep: impl Fn(&Line) -> bool) -> Vec<Line> {
            let capture = Self::default();
            tracing::subscriber::with_default(capture.clone(), f);
            let lines = capture.0.lock().unwrap_or_else(PoisonError::into_inner);
            lines.iter().filter(|line| keep(line)).cloned().collect()
        }
    }

    #[derive(Default)]
    struct Fields {
        message: String,
        fields: Vec<(String, String)>,
    }

    impl Visit for Fields {
        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            let rendered = format!("{value:?}");
            if field.name() == "message" {
                self.message = rendered;
            } else {
                self.fields.push((field.name().to_owned(), rendered));
            }
        }
    }

    impl Subscriber for Capture {
        fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
            Interest::sometimes()
        }
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
            span::Id::from_u64(1)
        }
        fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
        fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut fields = Fields::default();
            event.record(&mut fields);
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(Line {
                    level: event.metadata().level().to_string(),
                    message: fields.message,
                    fields: fields.fields,
                });
        }
        fn enter(&self, _: &span::Id) {}
        fn exit(&self, _: &span::Id) {}
    }

    const INSTANCE: Hash32 = Hash32([0x11; 32]);

    fn key() -> PublicKey {
        PublicKey::new(vec![0xab, 0xcd, 0x01]).unwrap()
    }

    fn prepare_qc(view: u64, block_hash: Hash32, result: Hash32) -> Qc {
        let mut qc = commit_qc(&block(7, Hash32([1; 32]), Hash32([2; 32]), &[1]), result);
        qc.kind = VoteKind::Prepare;
        qc.instance = INSTANCE;
        qc.height = 7;
        qc.view = view;
        qc.block_hash = block_hash;
        qc
    }

    /// A record of height 7 that signed a proposal, a Prepare, a timeout and a Commit.
    fn signed_record() -> SafetyRecord {
        use iroha_sumeragi::crypto::Signer as _;

        let mut record = SafetyRecord::fresh(INSTANCE, TEST_EPOCH.id, key(), 7, None);
        record.proposal = Some(RecordedProposal {
            view: 1,
            block_hash: Hash32([0xb1; 32]),
            exclusion: None,
            justify: None,
        });
        let signer = iroha_sumeragi::testing::FakeSigner::with_key(record.key.clone(), None);
        let attachments =
            iroha_sumeragi::preimage::att_digest(&FakeCrypto::new(), None, None, None);
        record.proposal_signature = Some(
            signer
                .sign(&iroha_sumeragi::preimage::prop_preimage(
                    &record.instance,
                    &record.epoch,
                    record.height,
                    1,
                    &Hash32([0xb1; 32]),
                    &attachments,
                ))
                .unwrap(),
        );
        record.prepare = Some(RecordedVote {
            view: 1,
            block_hash: Hash32([0xb1; 32]),
            result: Hash32([0xc1; 32]),
        });
        record.prepare_signature = Some(
            signer
                .sign(&iroha_sumeragi::preimage::vote_preimage(
                    VoteKind::Prepare,
                    &record.instance,
                    &record.epoch,
                    record.height,
                    1,
                    &Hash32([0xb1; 32]),
                    &Hash32([0xc1; 32]),
                ))
                .unwrap(),
        );
        record.timeout = Some(RecordedTimeout {
            view: 0,
            high_pqc: None,
        });
        record.lock = Some(prepare_qc(1, Hash32([0xb1; 32]), Hash32([0xc1; 32])));
        record
    }

    fn hex32(byte: u8) -> String {
        format!("{byte:02x}").repeat(32)
    }

    #[test]
    fn signed_lists_every_recorded_signature() {
        let (b1, c1) = (hex32(0xb1), hex32(0xc1));
        assert_eq!(
            Signed(&signed_record()).to_string(),
            format!("proposal:1:{b1},prepare:1:{b1}:{c1},lock:1:{b1}:{c1},timeout:0:-")
        );
        let mut record = signed_record();
        record.timeout = Some(RecordedTimeout {
            view: 2,
            high_pqc: Some(prepare_qc(1, Hash32([0xb1; 32]), Hash32([0xc1; 32]))),
        });
        assert!(Signed(&record).to_string().ends_with(",timeout:2:1"));
    }

    #[test]
    fn signed_of_a_fresh_record_is_a_dash() {
        let record = SafetyRecord::fresh(INSTANCE, TEST_EPOCH.id, key(), 3, None);
        assert_eq!(Signed(&record).to_string(), "-");
    }

    #[test]
    fn durable_proposal_distinguishes_reservation_from_signature() {
        let mut record = signed_record();
        assert!(record.proposal_signature_verifies(&FakeCrypto::new()));
        record.prepare = None;
        record.prepare_signature = None;
        record.lock = None;
        record.timeout = None;
        let signature = record.proposal_signature.take().unwrap();
        let lines = Capture::lines(|| {
            record_durable(&record);
            record.proposal_signature = Some(signature);
            record_durable(&record);
        });
        assert_eq!(lines.len(), 2);
        let block = hex32(0xb1);
        assert_eq!(
            lines[0].field("signed"),
            Some(format!("reserved_proposal:1:{block}").as_str()),
            "an unsigned durable proposal must remain a reservation in the audit"
        );
        assert_eq!(
            lines[1].field("signed"),
            Some(format!("proposal:1:{block}").as_str())
        );
    }

    #[test]
    fn unsigned_prepare_reservation_is_not_a_signed_audit_entry() {
        let mut record = signed_record();
        assert!(record.prepare_signature_verifies(&FakeCrypto::new()));
        record.prepare_signature = None;
        assert!(record.prepare.is_some());
        assert!(!Signed(&record).to_string().contains("prepare:"));
        let lines = Capture::lines(|| record_durable(&record));
        assert_eq!(lines.len(), 1);
        assert!(!lines[0].field("signed").unwrap().contains("prepare:"));
    }

    #[test]
    fn proposal_timings_keep_merge_work_local_to_one_attempt() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap().join("private");
        let directory = iroha_fs::PrivateDirectory::open_or_create(root).unwrap();
        let lines = Capture::matching(
            || {
                let mut attempt = ProposalTiming::start();
                directory.revalidate().unwrap();
                attempt.enter(ProposalStage::Merge);
                directory.revalidate().unwrap();
                attempt.end_merge(true);
                directory.revalidate().unwrap();
                attempt.enter(ProposalStage::Selection);
                attempt.enter(ProposalStage::Assembly);
                attempt.enter(ProposalStage::Encoding);
                let payload = iroha_sumeragi::testing::built_payload(
                    iroha_sumeragi::availability::PayloadBytes::from_untrusted(vec![7]).unwrap(),
                );
                attempt.finish(4, 2, &Ok(Some(payload)));
                let mut retry = ProposalTiming::start();
                retry.enter(ProposalStage::Merge);
                retry.end_merge(false);
                // Cleanup after a refusal is outside merge service.
                directory.revalidate().unwrap();
                retry.finish(
                    4,
                    2,
                    &Err(PublicationError::Retryable("private cause".into())),
                );
                ProposalTiming::start().finish(4, 2, &Ok(None));
            },
            |line| line.message == "sumeragi global proposal attempt",
        );
        assert_eq!(lines.len(), 3);
        for (line, (stage, outcome, walks)) in lines.iter().zip([
            ("encoding", "ready", "1"),
            ("merge", "retry", "0"),
            ("demand", "empty", "0"),
        ]) {
            assert_eq!(line.level, "DEBUG");
            assert_eq!(line.field("height"), Some("4"));
            assert_eq!(line.field("view"), Some("2"));
            assert_eq!(line.field("stage"), Some(stage));
            assert_eq!(line.field("outcome"), Some(outcome));
            assert_eq!(line.field("merge_walks"), Some(walks));
            let micros = |key| line.field(key).unwrap().parse::<u64>().unwrap();
            assert_eq!(micros("merge_opens") > 0, walks == "1");
            let phases = [
                "demand_us",
                "merge_us",
                "parent_us",
                "selection_us",
                "assembly_us",
                "encoding_us",
            ];
            assert_eq!(
                phases.into_iter().map(micros).sum::<u64>(),
                micros("elapsed_us")
            );
            assert!(line.field("block").is_none() && line.field("signed").is_none());
            assert!(!format!("{line:?}").contains("private cause"));
        }
        assert_eq!(lines[1].field("parent_us"), Some("0"));
        assert_eq!(lines[2].field("merge_us"), Some("0"));
    }

    #[test]
    fn worker_timings_cover_one_candidates_execution_append_retry_and_publication() {
        let parent = Hash32([0xa0; 32]);
        let result = Hash32([0xa1; 32]);
        let config = HeightConfig {
            epoch: Box::new(TEST_EPOCH),
            committee: Committee::new(vec![PublicKey::new(vec![1; 32]).unwrap()]).unwrap(),
            params: ChainParams::default(),
        };
        let mut executor = FakeExecutor::new(parent, result, config);
        let blocks = FakeBlocks::default();
        let body = block(1, parent, result, &[9, 9]);
        let qc = commit_qc(&body, Hash32([0xe1; 32]));
        let commit = Arc::new(Commit {
            block: body.clone(),
            qc: qc.clone(),
        });
        let lines = Capture::matching(
            || {
                let _ = run_exec(
                    &mut executor,
                    &blocks,
                    ExecOp::Execute {
                        block: Arc::new(body),
                        block_hash: qc.block_hash,
                        certified: false,
                    },
                );
                commit_queued(&qc);
                let _ = run_exec(&mut executor, &blocks, ExecOp::Prepare(Arc::clone(&commit)));
                blocks.fail_next(1);
                let _ = run_exec(&mut executor, &blocks, ExecOp::Append(Arc::clone(&commit)));
                let _ = run_exec(&mut executor, &blocks, ExecOp::Append(Arc::clone(&commit)));
                let _ = run_exec(&mut executor, &blocks, ExecOp::Commit(commit));
                let _ = run_exec(
                    &mut executor,
                    &blocks,
                    ExecOp::Discard {
                        height: 1,
                        keep: Vec::new(),
                    },
                );
            },
            |line| {
                line.message == "sumeragi block worker completed"
                    || line.message == "sumeragi certified block queued"
            },
        );
        assert_eq!(lines.len(), 6, "{lines:?}");
        assert_eq!(lines[1].message, "sumeragi certified block queued");
        for line in &lines {
            assert_eq!(line.level, "DEBUG");
            assert_eq!(
                line.field("instance"),
                Some(qc.instance.to_string().as_str())
            );
            assert_eq!(line.field("height"), Some("1"));
            assert_eq!(
                line.field("block"),
                Some(qc.block_hash.to_string().as_str())
            );
        }
        let phases: Vec<_> = lines
            .iter()
            .filter_map(|line| {
                let phase = line.field("phase")?;
                assert!(line.field("elapsed_us").unwrap().parse::<u64>().is_ok());
                Some((
                    phase,
                    line.field("outcome").unwrap(),
                    line.field("certified").unwrap(),
                ))
            })
            .collect();
        assert_eq!(
            phases,
            [
                ("execute", "ok", "false"),
                ("prepare", "ok", "true"),
                ("append", "retry", "true"),
                ("append", "ok", "true"),
                ("publish", "ok", "true"),
            ]
        );
    }

    /// Every attempt of the body store logs its outcome, a refused one included. With DEBUG
    /// off a store takes no time stamp and logs nothing.
    #[test]
    fn body_store_attempts_are_timed_only_at_debug() {
        use std::sync::atomic::{AtomicBool, Ordering};

        use crate::sumeragi::{
            bodies::{BodyLimits, FileBodyStore},
            body_record::tests::fixture,
            crypto::BlsCrypto,
            driver::traits::BodyStore as _,
            records::{Faults, FsStep},
        };

        #[derive(Default)]
        struct RefuseDirSync(AtomicBool);
        impl Faults for RefuseDirSync {
            fn before(&self, step: FsStep, _path: &std::path::Path) -> std::io::Result<()> {
                if step == FsStep::SyncDir && self.0.load(Ordering::SeqCst) {
                    return Err(std::io::Error::other("directory sync refused"));
                }
                Ok(())
            }
        }

        let root = tempfile::tempdir().unwrap();
        let (body, source, budget) = fixture(1025);
        let faults = Arc::new(RefuseDirSync::default());
        let store = FileBodyStore::open_with_faults(
            root.path(),
            &source.instance(),
            Arc::new(BlsCrypto::new()),
            BodyLimits::default(),
            budget,
            faults.clone(),
        )
        .unwrap();
        let (height, hash) = (source.height(), source.block_hash());
        let lines = Capture::matching(
            || {
                faults.0.store(true, Ordering::SeqCst);
                assert!(store.put(&hash, &body).is_err());
                assert!(store.prune_through(0).is_err());
                faults.0.store(false, Ordering::SeqCst);
                store.put(&hash, &body).unwrap();
                store.release(height, &[hash]).unwrap();
                store.release(height + 1, &[hash]).unwrap();
                store.prune_through(height).unwrap();
            },
            |line| line.message == "sumeragi body store completed",
        );
        let attempts: Vec<_> = lines
            .iter()
            .map(|line| {
                assert_eq!(line.level, "DEBUG");
                assert_eq!(
                    line.field("instance"),
                    Some(source.instance().to_string().as_str())
                );
                assert!(line.field("elapsed_us").unwrap().parse::<u64>().is_ok());
                (
                    line.field("write").unwrap(),
                    line.field("height").unwrap().parse::<u64>().unwrap(),
                    line.field("outcome").unwrap(),
                )
            })
            .collect();
        assert_eq!(
            attempts,
            [
                ("body", height, "retry"),
                ("prune", 0, "retry"),
                ("body", height, "ok"),
                ("release", height, "ok"),
                ("release", height + 1, "ok"),
                ("prune", height, "ok"),
            ]
        );
        tracing::subscriber::with_default(tracing::subscriber::NoSubscriber::default(), || {
            assert!(StoreTiming::start("body", source.instance(), height).is_none());
        });
    }

    #[test]
    fn record_durable_line_carries_the_record() {
        let record = signed_record();
        let lines = Capture::lines(|| record_durable(&record));
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert_eq!(line.level, "DEBUG");
        assert_eq!(line.message, "sumeragi record durable");
        assert_eq!(line.field("instance"), Some(hex32(0x11).as_str()));
        assert_eq!(line.field("key"), Some("abcd01"));
        assert_eq!(line.field("height"), Some("7"));
        assert_eq!(
            line.field("epoch"),
            Some(TEST_EPOCH.id.epoch.to_string().as_str())
        );
        assert_eq!(
            line.field("signed"),
            Some(Signed(&record).to_string().as_str())
        );
    }

    #[test]
    fn persistence_timings_separate_the_original_body_and_record_retries() {
        let crypto = FakeCrypto::new();
        let records = FakeRecords::default();
        let bodies = FakeBodies::default();
        let body = block(7, Hash32([1; 32]), Hash32([2; 32]), &[3]);
        let hash = body.source().block_hash().to_string();
        let writes = [
            Write::Body(Box::new(body)),
            Write::Record(Box::new(signed_record())),
        ];
        let lines = Capture::matching(
            || {
                assert!(PersistenceTiming::start(&Write::Prune(1)).is_none());
                records.fail_next(1);
                bodies.fail_next(1);
                for write in writes {
                    let retry = perform(&records, &bodies, &crypto, write.clone()).unwrap_err();
                    assert_eq!(retry, write);
                    assert!(perform(&records, &bodies, &crypto, retry).is_ok());
                }
            },
            |line| line.message == "sumeragi persistence attempt",
        );
        assert_eq!(lines.len(), 4, "{lines:?}");
        for (i, line) in lines.iter().enumerate() {
            assert_eq!(line.level, "DEBUG");
            assert_eq!(line.field("height"), Some("7"));
            assert_eq!(line.field("block"), (i < 2).then_some(hash.as_str()));
            assert_eq!(
                line.field("phase"),
                Some(if i < 2 { "body" } else { "record" })
            );
            assert_eq!(
                line.field("outcome"),
                Some(if i % 2 == 0 { "retry" } else { "ok" })
            );
            assert!(line.field("elapsed_us").unwrap().parse::<u64>().is_ok());
            assert!(line.field("signed").is_none());
        }
    }

    /// The persistence worker logs a record only once it is durable: a failed write is retried,
    /// not logged; a body is never logged.
    #[test]
    fn a_record_is_logged_only_after_its_write() {
        let crypto = FakeCrypto::new();
        let records = FakeRecords::default();
        let bodies = FakeBodies::default();
        let record = signed_record();
        records.fail_next(1);
        let failed = Capture::lines(|| {
            assert!(
                perform(
                    &records,
                    &bodies,
                    &crypto,
                    Write::Record(Box::new(record.clone()))
                )
                .is_err()
            );
        });
        assert!(failed.is_empty(), "{failed:?}");
        let written = Capture::lines(|| {
            assert!(
                perform(
                    &records,
                    &bodies,
                    &crypto,
                    Write::Record(Box::new(record.clone()))
                )
                .is_ok()
            );
            let body = block(8, Hash32([1; 32]), Hash32([2; 32]), &[3]);
            assert!(perform(&records, &bodies, &crypto, Write::Body(Box::new(body))).is_ok());
        });
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(written[0].message, "sumeragi record durable");
        assert_eq!(written[0].field("height"), Some("7"));
    }

    /// The executor worker logs a block once `commit` made it the applied state; a refused
    /// commit, which is retried, is not logged.
    #[test]
    fn a_block_is_logged_only_after_its_commit() {
        let config = HeightConfig {
            epoch: Box::new(TEST_EPOCH),
            committee: Committee::new(vec![PublicKey::new(vec![1; 32]).unwrap()]).unwrap(),
            params: ChainParams::default(),
        };
        let mut executor = FakeExecutor::new(Hash32([0xa0; 32]), Hash32([0xa1; 32]), config);
        let blocks = FakeBlocks::default();
        let applied = block(1, Hash32([0xa0; 32]), Hash32([0xa1; 32]), &[9, 9]);
        let qc = commit_qc(&applied, Hash32([0xe1; 32]));
        let commit = Arc::new(Commit {
            block: applied.clone(),
            qc: qc.clone(),
        });
        executor.state.lock().fail_apply = 1;
        let refused = Capture::lines(|| {
            let done = run_exec(&mut executor, &blocks, ExecOp::Commit(Arc::clone(&commit)));
            assert!(matches!(done, ExecDone::Committed(Err(_))));
        });
        assert!(refused.is_empty(), "{refused:?}");
        let lines = Capture::lines(|| {
            let done = run_exec(&mut executor, &blocks, ExecOp::Commit(Arc::clone(&commit)));
            assert!(matches!(done, ExecDone::Committed(Ok(_))));
        });
        assert_eq!(lines.len(), 1, "{lines:?}");
        let line = &lines[0];
        assert_eq!(line.level, "INFO");
        assert_eq!(line.message, "sumeragi block applied");
        assert_eq!(
            line.field("process_id"),
            Some(std::process::id().to_string().as_str())
        );
        assert_eq!(
            line.field("instance"),
            Some(qc.instance.to_string().as_str())
        );
        assert_eq!(line.field("height"), Some("1"));
        assert_eq!(line.field("view"), Some("0"));
        assert_eq!(line.field("origin_view"), Some("0"));
        assert_eq!(
            line.field("block"),
            Some(qc.block_hash.to_string().as_str())
        );
        assert_eq!(line.field("result"), Some(hex32(0xe1).as_str()));
        assert_eq!(line.field("proposer"), Some("0"));
        assert_eq!(line.field("payload_bytes"), Some("2"));
    }

    /// With no armed process cut, `block_applied` logs its line and returns.
    #[test]
    fn block_applied_line_names_the_certified_block() {
        let applied = block(4, Hash32([0xa0; 32]), Hash32([0xa1; 32]), &[9]);
        let qc = commit_qc(&applied, Hash32([0xe2; 32]));
        let lines = Capture::lines(|| block_applied(&applied, &qc));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0].message, "sumeragi block applied");
        assert_eq!(lines[0].field("height"), Some("4"));
        assert_eq!(lines[0].field("result"), Some(hex32(0xe2).as_str()));
    }
}
