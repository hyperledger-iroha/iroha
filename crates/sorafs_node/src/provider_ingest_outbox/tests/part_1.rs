use std::{
    fs,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    ChainId,
    account::AccountId,
    isi::InstructionBox,
    proof::{ProofAttachment, ProofAttachmentList, ProofBox, VerifyingKeyId},
    sorafs::{
        capacity::ProviderId,
        pin_registry::{ManifestDigest, ReplicationOrderId},
    },
    transaction::{FeePaymentIntent, TransactionBuilder, signed::MultisigSignatures},
};
use tempfile::{TempDir, tempdir};

use super::*;

fn policy() -> ProviderIngestOutboxPolicyV1 {
    ProviderIngestOutboxPolicyV1 {
        max_active_entries: 16,
        max_terminal_entries: 4,
        max_attempts: 4,
        checkpoint_max_bytes: 8 * 1024 * 1024,
        checkpoint_operation_timeout_ms: 250,
        source_lease_ttl_ms: 10,
        retry_base_delay_ms: 10,
        retry_max_delay_ms: 25,
        terminal_retention_blocks: 5,
        max_signed_transaction_bytes: 128 * 1024,
        max_status_page_size: 4,
    }
}

fn assert_invalid_policy(policy: &ProviderIngestOutboxPolicyV1) {
    assert_eq!(
        policy.validate(),
        Err(ProviderIngestOutboxError::InvalidPolicy)
    );
}

#[test]
fn boxed_completion_codec_preserves_prior_bytes() {
    let completion = StoredCompletionDeliveryV1::default();
    let boxed = BoxedStoredCompletionDeliveryV1::new(completion.clone());
    let expected = norito::to_bytes(&completion).expect("encode prior completion layout");
    let actual = norito::to_bytes(&boxed).expect("encode boxed completion layout");

    assert_eq!(actual, expected);
    let decoded: BoxedStoredCompletionDeliveryV1 =
        norito::decode_from_bytes(&actual).expect("decode boxed completion layout");
    assert_eq!(decoded.as_ref(), &completion);
}

fn checkpoint_path(directory: &TempDir) -> PathBuf {
    fs::canonicalize(directory.path())
        .expect("canonical tempdir")
        .join(PROVIDER_INGEST_OUTBOX_FILE_V1)
}

fn assert_checkpoint_bytes_rejected(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    assert!(matches!(
        ProviderIngestOutbox::open(path, policy()),
        Err(ProviderIngestOutboxError::InvalidCheckpoint)
    ));
}

fn cursor(height: u64) -> ProviderIngestFinalizedCursorV1 {
    ProviderIngestFinalizedCursorV1 {
        height,
        block_hash: [u8::try_from(height).unwrap_or(0xFE); 32],
    }
}

fn finalized_block_time_ms(cursor: ProviderIngestFinalizedCursorV1) -> u64 {
    cursor
        .height
        .checked_mul(1_000)
        .expect("fixture block time")
}

fn observe_finalized(outbox: &ProviderIngestOutbox, cursor: ProviderIngestFinalizedCursorV1) {
    outbox
        .observe_finalized_snapshot(cursor, finalized_block_time_ms(cursor))
        .expect("observe finalized fixture snapshot");
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TestCheckpointCasBehavior {
    Normal,
    CommitAmbiguous,
    CommitThenPanic,
    UnchangedOk,
    UnchangedAmbiguous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TestCheckpointOperation {
    Qualification,
    LoadLatest,
    CompareAndSwap,
}

#[derive(Debug, Default)]
struct TestCheckpointBlockState {
    operation: Option<TestCheckpointOperation>,
}

#[derive(Debug)]
struct TestCheckpointRuntime {
    handle: String,
    qualification: Mutex<ProviderIngestCheckpointProviderQualificationV1>,
    latest: Mutex<Option<ProviderIngestSealedCheckpointRecordV1>>,
    next_cas_behavior: Mutex<TestCheckpointCasBehavior>,
    qualification_after_next_cas: Mutex<Option<ProviderIngestCheckpointProviderQualificationV1>>,
    blocked: Mutex<TestCheckpointBlockState>,
    blocked_changed: Condvar,
    block_load_after_next_cas: AtomicBool,
    qualification_calls: AtomicUsize,
    load_latest_calls: AtomicUsize,
    compare_and_swap_calls: AtomicUsize,
}

impl TestCheckpointRuntime {
    fn new(seed: u8) -> Self {
        Self {
            handle: format!("sealed.sorafs.provider-ingest.primary-{seed}"),
            qualification: Mutex::new(ProviderIngestCheckpointProviderQualificationV1::new(
                1, [seed; 32],
            )),
            latest: Mutex::new(None),
            next_cas_behavior: Mutex::new(TestCheckpointCasBehavior::Normal),
            qualification_after_next_cas: Mutex::new(None),
            blocked: Mutex::new(TestCheckpointBlockState::default()),
            blocked_changed: Condvar::new(),
            block_load_after_next_cas: AtomicBool::new(false),
            qualification_calls: AtomicUsize::new(0),
            load_latest_calls: AtomicUsize::new(0),
            compare_and_swap_calls: AtomicUsize::new(0),
        }
    }

    fn binding(&self) -> ProviderIngestCheckpointProviderBindingV1 {
        ProviderIngestCheckpointProviderBindingV1 {
            handle: self.handle.clone(),
            revision: 1,
            policy_digest: self
                .qualification
                .lock()
                .expect("test checkpoint qualification")
                .policy_digest,
        }
    }

    fn latest(&self) -> Option<ProviderIngestSealedCheckpointRecordV1> {
        self.latest.lock().expect("test checkpoint latest").clone()
    }

    fn replace_latest(&self, record: Option<ProviderIngestSealedCheckpointRecordV1>) {
        *self.latest.lock().expect("test checkpoint latest") = record;
    }

    fn set_next_cas_behavior(&self, behavior: TestCheckpointCasBehavior) {
        *self
            .next_cas_behavior
            .lock()
            .expect("test checkpoint CAS behavior") = behavior;
    }

    fn set_qualification(&self, qualification: ProviderIngestCheckpointProviderQualificationV1) {
        *self
            .qualification
            .lock()
            .expect("test checkpoint qualification") = qualification;
    }

    fn set_qualification_after_next_cas(
        &self,
        qualification: ProviderIngestCheckpointProviderQualificationV1,
    ) {
        *self
            .qualification_after_next_cas
            .lock()
            .expect("test post-CAS checkpoint qualification") = Some(qualification);
    }

    fn block_operation(&self, operation: TestCheckpointOperation) {
        self.blocked
            .lock()
            .expect("test checkpoint block state")
            .operation = Some(operation);
    }

    fn block_load_after_next_cas(&self) {
        self.block_load_after_next_cas
            .store(true, Ordering::Release);
    }

    fn release_blocked_operation(&self) {
        self.blocked
            .lock()
            .expect("test checkpoint block state")
            .operation = None;
        self.blocked_changed.notify_all();
    }

    fn wait_if_blocked(&self, operation: TestCheckpointOperation) {
        let mut blocked = self.blocked.lock().expect("test checkpoint block state");
        while blocked.operation == Some(operation) {
            blocked = self
                .blocked_changed
                .wait(blocked)
                .expect("test checkpoint block state");
        }
    }

    fn operation_calls(&self, operation: TestCheckpointOperation) -> usize {
        match operation {
            TestCheckpointOperation::Qualification => {
                self.qualification_calls.load(Ordering::Acquire)
            }
            TestCheckpointOperation::LoadLatest => self.load_latest_calls.load(Ordering::Acquire),
            TestCheckpointOperation::CompareAndSwap => {
                self.compare_and_swap_calls.load(Ordering::Acquire)
            }
        }
    }
}

impl ProviderIngestCheckpointRuntimeV1 for TestCheckpointRuntime {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        ProviderIngestCheckpointProviderQualificationV1,
        ProviderIngestCheckpointExternalErrorV1,
    > {
        self.qualification_calls.fetch_add(1, Ordering::AcqRel);
        self.wait_if_blocked(TestCheckpointOperation::Qualification);
        self.qualification
            .lock()
            .map(|qualification| *qualification)
            .map_err(|_| ProviderIngestCheckpointExternalErrorV1::Unavailable)
    }

    fn load_latest(
        &self,
    ) -> Result<
        Option<ProviderIngestSealedCheckpointRecordV1>,
        ProviderIngestCheckpointExternalErrorV1,
    > {
        self.load_latest_calls.fetch_add(1, Ordering::AcqRel);
        self.wait_if_blocked(TestCheckpointOperation::LoadLatest);
        self.latest
            .lock()
            .map(|latest| latest.clone())
            .map_err(|_| ProviderIngestCheckpointExternalErrorV1::Unavailable)
    }

    fn compare_and_swap_latest(
        &self,
        expected_revision: Option<[u8; 32]>,
        next: &ProviderIngestSealedCheckpointRecordV1,
    ) -> Result<(), ProviderIngestCheckpointExternalErrorV1> {
        self.compare_and_swap_calls.fetch_add(1, Ordering::AcqRel);
        self.wait_if_blocked(TestCheckpointOperation::CompareAndSwap);
        let mut latest = self
            .latest
            .lock()
            .map_err(|_| ProviderIngestCheckpointExternalErrorV1::Unavailable)?;
        if latest.as_ref().map(|record| record.revision) != expected_revision
            || latest
                .as_ref()
                .map_or(1, |record| record.checkpoint_sequence.saturating_add(1))
                != next.checkpoint_sequence
            || next.predecessor_revision != expected_revision
            || next.predecessor_checkpoint_digest
                != latest.as_ref().map(|record| record.checkpoint_digest)
        {
            return Err(ProviderIngestCheckpointExternalErrorV1::Rejected);
        }
        let behavior = std::mem::replace(
            &mut *self
                .next_cas_behavior
                .lock()
                .map_err(|_| ProviderIngestCheckpointExternalErrorV1::Unavailable)?,
            TestCheckpointCasBehavior::Normal,
        );
        let panic_after_commit = behavior == TestCheckpointCasBehavior::CommitThenPanic;
        let outcome = match behavior {
            TestCheckpointCasBehavior::Normal => {
                *latest = Some(next.clone());
                Ok(())
            }
            TestCheckpointCasBehavior::CommitAmbiguous => {
                *latest = Some(next.clone());
                Err(ProviderIngestCheckpointExternalErrorV1::Ambiguous)
            }
            TestCheckpointCasBehavior::CommitThenPanic => {
                *latest = Some(next.clone());
                Ok(())
            }
            TestCheckpointCasBehavior::UnchangedOk => Ok(()),
            TestCheckpointCasBehavior::UnchangedAmbiguous => {
                Err(ProviderIngestCheckpointExternalErrorV1::Ambiguous)
            }
        };
        drop(latest);
        if let Some(qualification) = self
            .qualification_after_next_cas
            .lock()
            .map_err(|_| ProviderIngestCheckpointExternalErrorV1::Unavailable)?
            .take()
        {
            self.set_qualification(qualification);
        }
        if self.block_load_after_next_cas.swap(false, Ordering::AcqRel) {
            self.block_operation(TestCheckpointOperation::LoadLatest);
        }
        assert!(!panic_after_commit, "test checkpoint CAS response panic");
        outcome
    }
}

fn open_sealed(
    directory: &TempDir,
    runtime: Arc<TestCheckpointRuntime>,
) -> Result<ProviderIngestOutbox, ProviderIngestOutboxError> {
    ProviderIngestOutbox::open_with_checkpoint_authority(
        checkpoint_path(directory),
        policy(),
        runtime.binding(),
        runtime,
    )
}

fn deadline_policy() -> ProviderIngestOutboxPolicyV1 {
    ProviderIngestOutboxPolicyV1 {
        checkpoint_operation_timeout_ms: 750,
        ..policy()
    }
}

fn open_sealed_with_deadline(
    directory: &TempDir,
    runtime: Arc<TestCheckpointRuntime>,
) -> Result<ProviderIngestOutbox, ProviderIngestOutboxError> {
    ProviderIngestOutbox::open_with_checkpoint_authority(
        checkpoint_path(directory),
        deadline_policy(),
        runtime.binding(),
        runtime,
    )
}

fn reopen_sealed_after_worker_release(
    directory: &TempDir,
    runtime: Arc<TestCheckpointRuntime>,
) -> Result<ProviderIngestOutbox, ProviderIngestOutboxError> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match open_sealed_with_deadline(directory, Arc::clone(&runtime)) {
            Err(ProviderIngestOutboxError::CheckpointBusy) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(1));
            }
            result => return result,
        }
    }
}

fn wait_for_checkpoint_sequence(runtime: &TestCheckpointRuntime, expected_sequence: u64) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if runtime
            .latest()
            .is_some_and(|record| record.checkpoint_sequence == expected_sequence)
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "checkpoint worker did not finish the released operation"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn wait_for_operation_calls(
    runtime: &TestCheckpointRuntime,
    operation: TestCheckpointOperation,
    minimum_calls: usize,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while runtime.operation_calls(operation) < minimum_calls {
        assert!(
            Instant::now() < deadline,
            "checkpoint worker did not enter the expected operation"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn assert_sealed_checkpoint_operation_times_out(
    seed: u8,
    operation: TestCheckpointOperation,
) -> (TempDir, Arc<TestCheckpointRuntime>) {
    let directory = tempdir().expect("checkpoint directory");
    let runtime = Arc::new(TestCheckpointRuntime::new(seed));
    runtime.block_operation(operation);

    let started = Instant::now();
    assert!(matches!(
        open_sealed_with_deadline(&directory, Arc::clone(&runtime)),
        Err(ProviderIngestOutboxError::CheckpointProviderTimeout)
    ));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(runtime.operation_calls(operation), 1);
    (directory, runtime)
}

#[test]
fn sealed_checkpoint_qualification_timeout_is_typed_and_bounded() {
    let (directory, runtime) =
        assert_sealed_checkpoint_operation_times_out(0x61, TestCheckpointOperation::Qualification);
    let second_started = Instant::now();
    assert!(matches!(
        open_sealed_with_deadline(&directory, Arc::clone(&runtime)),
        Err(ProviderIngestOutboxError::CheckpointBusy)
    ));
    assert!(second_started.elapsed() < Duration::from_secs(5));
    assert_eq!(
        runtime.operation_calls(TestCheckpointOperation::Qualification),
        1,
        "a hung provider boundary must retain the writer lease and reject another worker"
    );
    runtime.release_blocked_operation();
    let reopened = reopen_sealed_after_worker_release(&directory, runtime)
        .expect("reopen after the timed-out worker exits");
    assert_eq!(
        reopened.finalized_cursor_high_water().expect("sealed head"),
        None
    );
}

#[test]
fn sealed_checkpoint_load_timeout_is_typed_and_bounded() {
    let (directory, runtime) =
        assert_sealed_checkpoint_operation_times_out(0x62, TestCheckpointOperation::LoadLatest);
    assert!(runtime.latest().is_none());
    runtime.release_blocked_operation();
    let reopened = reopen_sealed_after_worker_release(&directory, runtime)
        .expect("reopen after timed-out load");
    assert_eq!(
        reopened.finalized_cursor_high_water().expect("sealed head"),
        None
    );
}

#[test]
fn sealed_checkpoint_cas_timeout_does_not_block_shutdown_and_reopens() {
    let (directory, runtime) =
        assert_sealed_checkpoint_operation_times_out(0x63, TestCheckpointOperation::CompareAndSwap);

    runtime.release_blocked_operation();
    wait_for_checkpoint_sequence(&runtime, 1);
    let reopened = reopen_sealed_after_worker_release(&directory, runtime)
        .expect("reopen after timed-out CAS");
    assert_eq!(
        reopened.finalized_cursor_high_water().expect("sealed head"),
        None
    );
}

#[test]
fn sealed_checkpoint_readback_timeout_is_sticky_and_recoverable_on_reopen() {
    let directory = tempdir().expect("checkpoint directory");
    let runtime = Arc::new(TestCheckpointRuntime::new(0x64));
    let outbox =
        open_sealed_with_deadline(&directory, Arc::clone(&runtime)).expect("sealed outbox");
    runtime.block_load_after_next_cas();

    assert_eq!(
        outbox.observe_finalized_snapshot(cursor(11), finalized_block_time_ms(cursor(11))),
        Err(ProviderIngestOutboxError::CheckpointProviderTimeout)
    );
    assert!(
        outbox
            .state
            .lock()
            .expect("outbox state")
            .durability_failure
            .is_none(),
        "the sticky worker timeout must not be replaced by durability poison"
    );
    let load_calls_after_timeout = runtime.operation_calls(TestCheckpointOperation::LoadLatest);
    assert_eq!(
        outbox.aggregate_counts(),
        Err(ProviderIngestOutboxError::CheckpointProviderTimeout)
    );
    assert_eq!(
        runtime.operation_calls(TestCheckpointOperation::LoadLatest),
        load_calls_after_timeout,
        "a timed-out worker must reject later requests without spawning or queuing work"
    );

    let shutdown_started = Instant::now();
    drop(outbox);
    assert!(shutdown_started.elapsed() < Duration::from_secs(5));
    runtime.release_blocked_operation();
    wait_for_checkpoint_sequence(&runtime, 2);

    let reopened = reopen_sealed_after_worker_release(&directory, runtime)
        .expect("reopen from sealed successor");
    assert_eq!(
        reopened.finalized_cursor_high_water().expect("sealed head"),
        Some(cursor(11))
    );
}

#[test]
fn sealed_checkpoint_commit_then_worker_panic_is_ambiguous_and_recoverable() {
    let directory = tempdir().expect("checkpoint directory");
    let runtime = Arc::new(TestCheckpointRuntime::new(0x66));
    let outbox =
        open_sealed_with_deadline(&directory, Arc::clone(&runtime)).expect("sealed outbox");
    runtime.set_next_cas_behavior(TestCheckpointCasBehavior::CommitThenPanic);

    assert_eq!(
        outbox.observe_finalized_snapshot(cursor(12), finalized_block_time_ms(cursor(12))),
        Err(ProviderIngestOutboxError::CheckpointAuthorityAmbiguous)
    );
    assert_eq!(
        runtime
            .latest()
            .expect("committed authoritative successor")
            .checkpoint_sequence,
        2
    );
    assert!(
        outbox
            .state
            .lock()
            .expect("outbox state")
            .durability_failure
            .is_some()
    );
    drop(outbox);

    let reopened = reopen_sealed_after_worker_release(&directory, runtime)
        .expect("reopen after committed CAS response loss");
    assert_eq!(
        reopened.finalized_cursor_high_water().expect("sealed head"),
        Some(cursor(12))
    );
}

#[test]
fn bounded_checkpoint_admission_serializes_healthy_concurrent_reads() {
    let directory = tempdir().expect("checkpoint directory");
    let runtime = Arc::new(TestCheckpointRuntime::new(0x65));
    let outbox =
        open_sealed_with_deadline(&directory, Arc::clone(&runtime)).expect("sealed outbox");
    let baseline_load_calls = runtime.operation_calls(TestCheckpointOperation::LoadLatest);
    runtime.block_operation(TestCheckpointOperation::LoadLatest);

    let first_outbox = outbox.clone();
    let first = std::thread::spawn(move || first_outbox.aggregate_counts());
    wait_for_operation_calls(
        &runtime,
        TestCheckpointOperation::LoadLatest,
        baseline_load_calls + 1,
    );
    let second_outbox = outbox.clone();
    let second = std::thread::spawn(move || second_outbox.aggregate_counts());
    let third_outbox = outbox.clone();
    let third = std::thread::spawn(move || third_outbox.aggregate_counts());
    std::thread::sleep(Duration::from_millis(10));
    runtime.release_blocked_operation();

    for operation in [first, second, third] {
        operation
            .join()
            .expect("checkpoint caller thread")
            .expect("healthy concurrent checkpoint read");
    }
    outbox
        .aggregate_counts()
        .expect("checkpoint worker remains qualified after bounded contention");
}

#[test]
fn authoritative_head_read_is_serialized_with_local_checkpoint_persistence() {
    let directory = tempdir().expect("checkpoint directory");
    let runtime = Arc::new(TestCheckpointRuntime::new(0x68));
    let outbox =
        open_sealed_with_deadline(&directory, Arc::clone(&runtime)).expect("sealed outbox");
    let (reader_loaded, reader_loaded_rx) = std::sync::mpsc::sync_channel(0);
    let (release_reader, release_reader_rx) = std::sync::mpsc::sync_channel(0);
    let reader_outbox = outbox.clone();
    let reader = std::thread::spawn(move || {
        let state = reader_outbox.lock_state_after_authoritative_load(|| {
            reader_loaded.send(()).expect("signal authoritative read");
            release_reader_rx
                .recv()
                .expect("release authoritative reader");
        })?;
        Ok::<_, ProviderIngestOutboxError>(state.aggregate_counts)
    });
    reader_loaded_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("reader observed authoritative predecessor");

    let (writer_lock_attempted, writer_lock_attempted_rx) = std::sync::mpsc::sync_channel(0);
    let writer_outbox = outbox.clone();
    let writer = std::thread::spawn(move || match writer_outbox.state.try_lock() {
        Ok(mut state) => {
            writer_lock_attempted
                .send(true)
                .expect("signal early writer lock");
            let mut candidate = state.checkpoint.clone();
            candidate.finalized_cursor_high_water = Some(cursor(13));
            candidate.finalized_block_time_ms_high_water =
                Some(finalized_block_time_ms(cursor(13)));
            writer_outbox.persist_candidate(&mut state, candidate)
        }
        Err(std::sync::TryLockError::WouldBlock) => {
            writer_lock_attempted
                .send(false)
                .expect("signal serialized writer lock");
            writer_outbox
                .observe_finalized_snapshot(cursor(13), finalized_block_time_ms(cursor(13)))
        }
        Err(std::sync::TryLockError::Poisoned(_)) => {
            Err(ProviderIngestOutboxError::StateUnavailable)
        }
    });
    let writer_acquired_before_reader_release = writer_lock_attempted_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("writer attempted local state lock");

    let (reader_result, writer_result) = if writer_acquired_before_reader_release {
        let writer_result = writer.join().expect("writer thread");
        release_reader.send(()).expect("release stale reader");
        let reader_result = reader.join().expect("reader thread");
        (reader_result, writer_result)
    } else {
        release_reader.send(()).expect("release serialized reader");
        let reader_result = reader.join().expect("reader thread");
        let writer_result = writer.join().expect("writer thread");
        (reader_result, writer_result)
    };

    assert!(
        !writer_acquired_before_reader_release,
        "a local persist acquired state after an authoritative read but before comparison"
    );
    reader_result.expect("authoritative read remains consistent with local state");
    writer_result.expect("serialized local persistence advances the sealed head");
    assert_eq!(
        runtime
            .latest()
            .expect("authoritative successor")
            .checkpoint_sequence,
        2
    );
    assert_eq!(
        outbox
            .finalized_cursor_high_water()
            .expect("advanced finalized cursor"),
        Some(cursor(13))
    );
}

#[test]
fn expired_checkpoint_admission_is_busy_without_poisoning_the_worker() {
    let directory = tempdir().expect("checkpoint directory");
    let runtime = Arc::new(TestCheckpointRuntime::new(0x67));
    let outbox = open_sealed_with_deadline(&directory, runtime).expect("sealed outbox");
    let worker = &outbox
        .checkpoint_authority
        .as_ref()
        .expect("checkpoint authority")
        .worker;
    let expired = Instant::now()
        .checked_sub(Duration::from_millis(1))
        .expect("past instant");

    assert!(matches!(
        worker.acquire_call(expired),
        Err(ProviderIngestOutboxError::CheckpointProviderBusy)
    ));
    assert!(!worker.timed_out.load(Ordering::Acquire));
    outbox
        .aggregate_counts()
        .expect("expired admission must not poison later checkpoint reads");
}

#[test]
fn sealed_checkpoint_restart_uses_external_authority_and_exact_cache() {
    let directory = tempdir().expect("checkpoint directory");
    let runtime = Arc::new(TestCheckpointRuntime::new(0x71));
    let outbox = open_sealed(&directory, Arc::clone(&runtime)).expect("open sealed outbox");
    observe_finalized(&outbox, cursor(3));
    let sealed = runtime.latest().expect("sealed checkpoint");
    assert_eq!(sealed.checkpoint_sequence, 2);
    assert_eq!(
        fs::read(checkpoint_path(&directory)).expect("read local cache"),
        sealed
            .to_canonical_bytes(policy().checkpoint_max_bytes)
            .expect("canonical sealed record")
    );
    drop(outbox);

    let reopened = open_sealed(&directory, runtime).expect("restart from sealed authority");
    assert_eq!(
        reopened
            .finalized_cursor_high_water()
            .expect("read finalized cursor"),
        Some(cursor(3))
    );
}

#[test]
fn sealed_checkpoint_restart_repairs_only_an_exact_immediate_predecessor_cache() {
    let directory = tempdir().expect("checkpoint directory");
    let runtime = Arc::new(TestCheckpointRuntime::new(0x79));
    let outbox = open_sealed(&directory, Arc::clone(&runtime)).expect("sealed outbox");
    let predecessor_cache = fs::read(checkpoint_path(&directory)).expect("read predecessor cache");
    observe_finalized(&outbox, cursor(9));
    let sealed = runtime.latest().expect("sealed successor");
    fs::write(checkpoint_path(&directory), predecessor_cache)
        .expect("simulate crash before local cache replacement");
    drop(outbox);

    let reopened = open_sealed(&directory, runtime).expect("recover exact successor");
    assert_eq!(
        reopened
            .finalized_cursor_high_water()
            .expect("recovered finalized cursor"),
        Some(cursor(9))
    );
    assert_eq!(
        fs::read(checkpoint_path(&directory)).expect("read repaired cache"),
        sealed
            .to_canonical_bytes(policy().checkpoint_max_bytes)
            .expect("canonical successor")
    );
}

#[test]
fn sealed_checkpoint_two_writer_conflict_fails_closed() {
    let first_directory = tempdir().expect("first checkpoint directory");
    let second_directory = tempdir().expect("second checkpoint directory");
    let runtime = Arc::new(TestCheckpointRuntime::new(0x72));
    let first = open_sealed(&first_directory, Arc::clone(&runtime)).expect("first sealed writer");
    let second =
        open_sealed(&second_directory, Arc::clone(&runtime)).expect("second sealed writer");

    observe_finalized(&first, cursor(4));
    assert_eq!(
        second.observe_finalized_snapshot(cursor(5), finalized_block_time_ms(cursor(5))),
        Err(ProviderIngestOutboxError::CheckpointFork)
    );
    assert_eq!(
        second.finalized_cursor_high_water(),
        Err(ProviderIngestOutboxError::CheckpointFork)
    );
}

#[test]
fn ambiguous_sealed_commit_succeeds_only_after_exact_authoritative_readback() {
    let directory = tempdir().expect("checkpoint directory");
    let runtime = Arc::new(TestCheckpointRuntime::new(0x73));
    let outbox = open_sealed(&directory, Arc::clone(&runtime)).expect("sealed outbox");
    runtime.set_next_cas_behavior(TestCheckpointCasBehavior::CommitAmbiguous);

    observe_finalized(&outbox, cursor(6));
    assert_eq!(
        runtime
            .latest()
            .expect("committed ambiguous record")
            .checkpoint_sequence,
        2
    );
}

#[test]
fn unchanged_predecessor_is_an_explicit_safe_retry_for_every_cas_outcome() {
    let directory = tempdir().expect("checkpoint directory");
    let runtime = Arc::new(TestCheckpointRuntime::new(0x74));
    let outbox = open_sealed(&directory, Arc::clone(&runtime)).expect("sealed outbox");
    runtime.set_next_cas_behavior(TestCheckpointCasBehavior::UnchangedAmbiguous);

    assert_eq!(
        outbox.observe_finalized_snapshot(cursor(7), finalized_block_time_ms(cursor(7))),
        Err(ProviderIngestOutboxError::CheckpointCasUnchanged)
    );
    runtime.set_next_cas_behavior(TestCheckpointCasBehavior::UnchangedOk);
    assert_eq!(
        outbox.observe_finalized_snapshot(cursor(7), finalized_block_time_ms(cursor(7))),
        Err(ProviderIngestOutboxError::CheckpointCasUnchanged)
    );
    assert_eq!(
        outbox
            .finalized_cursor_high_water()
            .expect("unchanged predecessor remains readable"),
        None
    );
    observe_finalized(&outbox, cursor(7));
}

#[test]
fn sealed_checkpoint_rollback_and_same_sequence_fork_fail_startup() {
    let directory = tempdir().expect("checkpoint directory");
    let runtime = Arc::new(TestCheckpointRuntime::new(0x75));
    let outbox = open_sealed(&directory, Arc::clone(&runtime)).expect("sealed outbox");
    let genesis = runtime.latest().expect("genesis record");
    observe_finalized(&outbox, cursor(8));
    let committed = runtime.latest().expect("successor record");
    drop(outbox);

    runtime.replace_latest(Some(genesis));
    assert!(matches!(
        open_sealed(&directory, Arc::clone(&runtime)),
        Err(ProviderIngestOutboxError::CheckpointRollback)
    ));

    let mut forked_checkpoint =
        decode_provider_ingest_checkpoint(&committed.checkpoint_bytes, policy())
            .expect("decode committed checkpoint");
    forked_checkpoint.next_sequence = forked_checkpoint
        .next_sequence
        .checked_add(1)
        .expect("advance fixture sequence");
    let forked = ProviderIngestSealedCheckpointRecordV1::new(
        committed.checkpoint_sequence,
        committed.predecessor_revision,
        committed.predecessor_checkpoint_digest,
        encode_provider_ingest_checkpoint(&forked_checkpoint, policy())
            .expect("encode forked checkpoint"),
    );
    runtime.replace_latest(Some(forked));
    assert!(matches!(
        open_sealed(&directory, runtime),
        Err(ProviderIngestOutboxError::CheckpointFork)
    ));
}

#[test]
fn sealed_record_rejects_byte_digest_revision_and_lineage_tamper() {
    let checkpoint_bytes =
        encode_provider_ingest_checkpoint(&ProviderIngestOutboxCheckpointV1::default(), policy())
            .expect("checkpoint bytes");
    let record = ProviderIngestSealedCheckpointRecordV1::new(1, None, None, checkpoint_bytes);
    let mut tampered_bytes = record.clone();
    tampered_bytes.checkpoint_bytes[0] ^= 0x80;
    assert_eq!(
        tampered_bytes.validate(policy().checkpoint_max_bytes),
        Err(ProviderIngestOutboxError::InvalidSealedCheckpoint)
    );
    let mut tampered_digest = record.clone();
    tampered_digest.checkpoint_digest[0] ^= 0x80;
    assert_eq!(
        tampered_digest.validate(policy().checkpoint_max_bytes),
        Err(ProviderIngestOutboxError::InvalidSealedCheckpoint)
    );
    let mut tampered_revision = record.clone();
    tampered_revision.revision[0] ^= 0x80;
    assert_eq!(
        tampered_revision.validate(policy().checkpoint_max_bytes),
        Err(ProviderIngestOutboxError::InvalidSealedCheckpoint)
    );
    let mut tampered_lineage = record;
    tampered_lineage.predecessor_revision = Some([0xA5; 32]);
    assert_eq!(
        tampered_lineage.validate(policy().checkpoint_max_bytes),
        Err(ProviderIngestOutboxError::InvalidSealedCheckpoint)
    );
}

#[test]
fn provider_drift_substitution_and_test_markers_fail_closed() {
    let directory = tempdir().expect("checkpoint directory");
    let runtime = Arc::new(TestCheckpointRuntime::new(0x76));
    let outbox = open_sealed(&directory, Arc::clone(&runtime)).expect("sealed outbox");
    runtime.set_qualification(ProviderIngestCheckpointProviderQualificationV1::new(
        2, [0x76; 32],
    ));
    assert_eq!(
        outbox.finalized_cursor_high_water(),
        Err(ProviderIngestOutboxError::CheckpointProviderIdentityMismatch)
    );
    drop(outbox);

    let substituted = Arc::new(TestCheckpointRuntime::new(0x77));
    let configured = ProviderIngestCheckpointProviderBindingV1 {
        handle: "sealed.sorafs.provider-ingest.configured".to_owned(),
        revision: 1,
        policy_digest: [0x77; 32],
    };
    assert!(matches!(
        ProviderIngestOutbox::open_with_checkpoint_authority(
            checkpoint_path(&directory),
            policy(),
            configured,
            substituted,
        ),
        Err(ProviderIngestOutboxError::CheckpointProviderIdentityMismatch)
    ));

    let stale = Arc::new(TestCheckpointRuntime::new(0x7B));
    let stale_binding = ProviderIngestCheckpointProviderBindingV1 {
        handle: stale.handle.clone(),
        revision: 2,
        policy_digest: [0x7B; 32],
    };
    assert!(matches!(
        ProviderIngestOutbox::open_with_checkpoint_authority(
            checkpoint_path(&directory),
            policy(),
            stale_binding,
            stale,
        ),
        Err(ProviderIngestOutboxError::CheckpointProviderIdentityMismatch)
    ));

    let test_marked = Arc::new(TestCheckpointRuntime::new(0x78));
    let invalid_binding = ProviderIngestCheckpointProviderBindingV1 {
        handle: "sealed.sorafs.provider-ingest.test".to_owned(),
        revision: 1,
        policy_digest: [0x78; 32],
    };
    assert!(matches!(
        ProviderIngestOutbox::open_with_checkpoint_authority(
            checkpoint_path(&directory),
            policy(),
            invalid_binding,
            test_marked,
        ),
        Err(ProviderIngestOutboxError::InvalidCheckpointProviderBinding)
    ));
}

#[test]
fn post_cas_provider_drift_is_ambiguous_and_poisoned() {
    let directory = tempdir().expect("checkpoint directory");
    let runtime = Arc::new(TestCheckpointRuntime::new(0x7A));
    let outbox = open_sealed(&directory, Arc::clone(&runtime)).expect("sealed outbox");
    runtime.set_qualification_after_next_cas(ProviderIngestCheckpointProviderQualificationV1::new(
        2, [0x7A; 32],
    ));

    assert_eq!(
        outbox.observe_finalized_snapshot(cursor(10), finalized_block_time_ms(cursor(10))),
        Err(ProviderIngestOutboxError::CheckpointAuthorityAmbiguous)
    );
    assert_eq!(
        runtime
            .latest()
            .expect("post-CAS authoritative record")
            .checkpoint_sequence,
        2
    );
}

fn signer_policy(revision: u64) -> ProviderIngestCompletionSignerPolicyV1 {
    let digest_byte = u8::try_from(revision).unwrap_or(0xFE);
    ProviderIngestCompletionSignerPolicyV1 {
        policy_id: [0xA1; 32],
        revision,
        predecessor_digest: (revision > 1).then(|| [digest_byte.saturating_sub(1); 32]),
        policy_digest: [digest_byte; 32],
    }
}

fn authorization(order: u8, height: u64) -> FinalizedProviderIngestAuthorizationV1 {
    FinalizedProviderIngestAuthorizationV1::from_finalized_state(
        height,
        cursor(height).block_hash,
        [0x11; 32],
        [order; 32],
        [order.wrapping_add(0x20); 32],
        vec![1, 0x71, 0x1f, 32, order.wrapping_add(0x20)],
        "sorafs.sf1@1.0.0".to_owned(),
        [order.wrapping_add(0x30); 32],
        [order.wrapping_add(0x40); 32],
        4_096,
    )
    .expect("authorization")
}

fn owner(seed: u8) -> ProviderIngestClaimOwnerV1 {
    ProviderIngestClaimOwnerV1::new([seed; 32]).expect("owner")
}

fn manifest_id(authorization: &FinalizedProviderIngestAuthorizationV1) -> String {
    hex::encode(authorization.manifest_digest())
}

fn signed_completion_for(
    provider_id: [u8; 32],
    order_id: [u8; 32],
    completion_epoch: u64,
    seed: u8,
) -> SignedTransaction {
    signed_completion_for_at(
        provider_id,
        order_id,
        completion_epoch,
        cursor(completion_epoch),
        seed,
    )
}

fn signed_completion_for_at(
    provider_id: [u8; 32],
    order_id: [u8; 32],
    completion_epoch: u64,
    finalized_cursor: ProviderIngestFinalizedCursorV1,
    seed: u8,
) -> SignedTransaction {
    signed_completion_for_at_with_policy(
        provider_id,
        order_id,
        completion_epoch,
        finalized_cursor,
        seed,
        signer_policy(1),
    )
}

fn signed_completion_for_at_with_policy(
    provider_id: [u8; 32],
    order_id: [u8; 32],
    completion_epoch: u64,
    finalized_cursor: ProviderIngestFinalizedCursorV1,
    seed: u8,
    completion_signer_policy: ProviderIngestCompletionSignerPolicyV1,
) -> SignedTransaction {
    let key = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("key");
    let provider_owner = AccountId::new(key.public_key().clone());
    let mut builder = TransactionBuilder::new(
        ChainId::from("provider-ingest-outbox-test"),
        provider_owner.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([InstructionBox::from(CompleteReplicationOrder {
        order_id: ReplicationOrderId::new(order_id),
        provider_id: ProviderId::new(provider_id),
        completion_epoch,
        expected_authority: ProviderIngestCompletionAuthorityV1::new(
            provider_owner,
            completion_signer_policy,
        ),
        expected_assignment_revision: 1,
        finalized_anchor: ProviderIngestFinalizedAnchorV1 {
            height: finalized_cursor.height,
            block_hash: finalized_cursor.block_hash,
        },
    })]);
    builder.set_creation_time(Duration::from_secs(u64::from(seed) + 1));
    builder.set_ttl(Duration::from_secs(30));
    builder.try_sign(key.private_key()).expect("sign")
}

fn signed_completion(
    authorization: &FinalizedProviderIngestAuthorizationV1,
    completion_epoch: u64,
    seed: u8,
) -> SignedTransaction {
    signed_completion_for(
        authorization.provider_id(),
        authorization.order_id(),
        completion_epoch,
        seed,
    )
}

fn signed_completion_at(
    authorization: &FinalizedProviderIngestAuthorizationV1,
    completion_epoch: u64,
    finalized_cursor: ProviderIngestFinalizedCursorV1,
    seed: u8,
) -> SignedTransaction {
    signed_completion_for_at(
        authorization.provider_id(),
        authorization.order_id(),
        completion_epoch,
        finalized_cursor,
        seed,
    )
}

fn signed_completion_with_policy_at(
    authorization: &FinalizedProviderIngestAuthorizationV1,
    completion_epoch: u64,
    finalized_cursor: ProviderIngestFinalizedCursorV1,
    seed: u8,
    completion_signer_policy: ProviderIngestCompletionSignerPolicyV1,
) -> SignedTransaction {
    signed_completion_for_at_with_policy(
        authorization.provider_id(),
        authorization.order_id(),
        completion_epoch,
        finalized_cursor,
        seed,
        completion_signer_policy,
    )
}

fn enqueue_and_store_local(
    outbox: &ProviderIngestOutbox,
    authorization: &FinalizedProviderIngestAuthorizationV1,
    now_ms: u64,
) {
    outbox
        .enqueue(authorization.clone())
        .expect("enqueue local fixture");
    let claim = outbox
        .claim_source(
            authorization.job_id(),
            owner(1),
            now_ms,
            authorization.admission_finalized_cursor(),
        )
        .expect("claim source");
    outbox
        .mark_local_stored(&claim, now_ms + 1, manifest_id(authorization))
        .expect("mark local");
}

fn completion_context(
    transaction: &SignedTransaction,
    completion_epoch: u64,
    baseline_finalized_cursor: ProviderIngestFinalizedCursorV1,
) -> ProviderIngestCompletionSigningContextV1 {
    ProviderIngestCompletionSigningContextV1 {
        baseline_finalized_cursor,
        chain_id: transaction.chain().clone(),
        provider_owner: transaction.authority().clone(),
        signer_policy: signer_policy(1),
        assignment_revision: 1,
        completion_epoch,
        expected_payload: transaction.payload().clone(),
    }
}

fn claim_for_transaction(
    outbox: &ProviderIngestOutbox,
    job_id: [u8; 32],
    transaction: &SignedTransaction,
    completion_epoch: u64,
    now_ms: u64,
    baseline_finalized_cursor: ProviderIngestFinalizedCursorV1,
) -> ProviderIngestCompletionSigningClaimV1 {
    observe_finalized(outbox, baseline_finalized_cursor);
    outbox
        .claim_completion_signing(
            job_id,
            completion_context(transaction, completion_epoch, baseline_finalized_cursor),
            now_ms,
        )
        .expect("claim completion signing")
}

fn stored_completion(
    outbox: &ProviderIngestOutbox,
    job_id: [u8; 32],
) -> StoredCompletionDeliveryV1 {
    let state = outbox.state.lock().unwrap();
    let entry = state
        .checkpoint
        .active
        .iter()
        .find(|entry| entry.authorization.job_id == job_id)
        .expect("active job");
    let StoredProviderIngestStateV1::LocalStored { completion, .. } = &entry.state else {
        panic!("job must be locally stored");
    };
    completion.as_ref().clone()
}

fn begin_submission(
    outbox: &ProviderIngestOutbox,
    job_id: [u8; 32],
    transaction_hash: [u8; 32],
    now_ms: u64,
) -> Result<ProviderIngestCompletionSubmissionV1, ProviderIngestOutboxError> {
    let completion = stored_completion(outbox, job_id);
    let context = completion
        .signing_context
        .as_ref()
        .expect("signed fixture has signing context");
    let checked_cursor = outbox
        .finalized_cursor_high_water()?
        .ok_or(ProviderIngestOutboxError::InvalidCheckpoint)?;
    outbox.authorize_and_begin_completion_submission(
        job_id,
        transaction_hash,
        &context.provider_owner,
        context.signer_policy,
        checked_cursor,
        now_ms,
    )
}

fn completed_by(seed: u8) -> AccountId {
    let key = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("key");
    AccountId::new(key.public_key().clone())
}

fn finalized_evidence(
    authorization: &FinalizedProviderIngestAuthorizationV1,
    completion_epoch: u64,
    committed_transaction_hash: Option<[u8; 32]>,
    finalized_height: u64,
) -> ProviderIngestFinalizedCompletionV1 {
    ProviderIngestFinalizedCompletionV1 {
        finalized_cursor: cursor(finalized_height),
        provider_id: authorization.provider_id(),
        order_id: authorization.order_id(),
        manifest_digest: authorization.manifest_digest(),
        completion_epoch,
        completed_by: completed_by(0xED),
        committed_transaction_hash,
    }
}

fn cancellation_evidence(
    authorization: &FinalizedProviderIngestAuthorizationV1,
    reason: ProviderIngestCancellationReasonV1,
    finalized_height: u64,
) -> ProviderIngestFinalizedCancellationV1 {
    ProviderIngestFinalizedCancellationV1 {
        finalized_cursor: cursor(finalized_height),
        provider_id: authorization.provider_id(),
        order_id: authorization.order_id(),
        manifest_digest: authorization.manifest_digest(),
        reason,
    }
}

#[test]
fn completion_signer_policy_validity_is_const_and_requires_nonzero_components() {
    const VALID_POLICY: ProviderIngestCompletionSignerPolicyV1 =
        ProviderIngestCompletionSignerPolicyV1 {
            policy_id: [1; 32],
            revision: 1,
            predecessor_digest: None,
            policy_digest: [2; 32],
        };
    const VALID: bool = VALID_POLICY.is_valid();
    const ZERO_POLICY_ID: bool = ProviderIngestCompletionSignerPolicyV1 {
        policy_id: [0; 32],
        ..VALID_POLICY
    }
    .is_valid();
    const ZERO_REVISION: bool = ProviderIngestCompletionSignerPolicyV1 {
        revision: 0,
        ..VALID_POLICY
    }
    .is_valid();
    const ZERO_POLICY_DIGEST: bool = ProviderIngestCompletionSignerPolicyV1 {
        policy_digest: [0; 32],
        ..VALID_POLICY
    }
    .is_valid();
    const REVISION_ONE_WITH_PREDECESSOR: bool = ProviderIngestCompletionSignerPolicyV1 {
        predecessor_digest: Some([3; 32]),
        ..VALID_POLICY
    }
    .is_valid();
    const SUCCESSOR_WITHOUT_PREDECESSOR: bool = ProviderIngestCompletionSignerPolicyV1 {
        revision: 2,
        ..VALID_POLICY
    }
    .is_valid();
    const SUCCESSOR_WITH_ZERO_PREDECESSOR: bool = ProviderIngestCompletionSignerPolicyV1 {
        revision: 2,
        predecessor_digest: Some([0; 32]),
        ..VALID_POLICY
    }
    .is_valid();

    const _: [(); 7] = [(); VALID as usize
        + (!ZERO_POLICY_ID) as usize
        + (!ZERO_REVISION) as usize
        + (!ZERO_POLICY_DIGEST) as usize
        + (!REVISION_ONE_WITH_PREDECESSOR) as usize
        + (!SUCCESSOR_WITHOUT_PREDECESSOR) as usize
        + (!SUCCESSOR_WITH_ZERO_PREDECESSOR) as usize];

    let mut sparse_policy = ProviderIngestCompletionSignerPolicyV1 {
        policy_id: [0; 32],
        revision: 1,
        predecessor_digest: None,
        policy_digest: [0; 32],
    };
    sparse_policy.policy_id[31] = 1;
    sparse_policy.policy_digest[0] = 1;
    assert!(sparse_policy.is_valid());
}

#[test]
fn repeated_unchecked_authority_observation_is_idempotent() {
    let owner = completed_by(0xA0);
    let mut completion = StoredCompletionDeliveryV1::default();
    assert_eq!(
        observe_finalized_completion_authority(
            &mut completion,
            Some(&owner),
            ProviderIngestSignerPolicyObservationV1::NotChecked,
            cursor(8),
        ),
        Ok(true)
    );

    let retained = completion.clone();
    assert_eq!(
        observe_finalized_completion_authority(
            &mut completion,
            Some(&owner),
            ProviderIngestSignerPolicyObservationV1::NotChecked,
            cursor(8),
        ),
        Ok(false)
    );
    assert_eq!(completion, retained);
}

#[test]
fn checkpoint_finalized_high_water_requires_a_complete_nonzero_time_pair() {
    for (finalized_cursor_high_water, finalized_block_time_ms_high_water, valid) in [
        (None, None, true),
        (Some(cursor(8)), None, false),
        (Some(cursor(8)), Some(8_000), true),
        (Some(cursor(8)), Some(0), false),
        (None, Some(8_000), false),
    ] {
        let checkpoint = ProviderIngestOutboxCheckpointV1 {
            finalized_cursor_high_water,
            finalized_block_time_ms_high_water,
            ..ProviderIngestOutboxCheckpointV1::default()
        };
        let expected = if valid {
            Ok(())
        } else {
            Err(ProviderIngestOutboxError::InvalidCheckpoint)
        };
        assert_eq!(
            validate_checkpoint_finalized_high_water(&checkpoint),
            expected
        );
    }
}

#[test]
fn policy_bounds_worst_case_checkpoint_capacity() {
    let defaults = ProviderIngestOutboxPolicyV1::default();
    assert_eq!(defaults.max_active_entries, 128);
    assert_eq!(defaults.checkpoint_max_bytes, 160 * 1024 * 1024);
    assert_eq!(defaults.checkpoint_operation_timeout_ms, 30_000);
    defaults.validate().expect("default capacity fits");

    let mut invalid_checkpoint_deadline = policy();
    invalid_checkpoint_deadline.checkpoint_operation_timeout_ms = 0;
    assert_invalid_policy(&invalid_checkpoint_deadline);
    invalid_checkpoint_deadline.checkpoint_operation_timeout_ms =
        PROVIDER_INGEST_CHECKPOINT_OPERATION_TIMEOUT_MAX_MS_V1 + 1;
    assert_invalid_policy(&invalid_checkpoint_deadline);

    let mut exact = policy();
    exact.max_active_entries = 1;
    exact.max_terminal_entries = 1;
    exact.max_signed_transaction_bytes =
        provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES_MIN;
    exact.checkpoint_max_bytes = provider_ingest_outbox_defaults::worst_case_checkpoint_bytes_v1(
        exact.max_active_entries,
        exact.max_terminal_entries,
        exact.max_signed_transaction_bytes,
    )
    .expect("exact checked capacity");
    assert_eq!(
        exact.checkpoint_max_bytes,
        provider_ingest_outbox_defaults::CHECKPOINT_CANONICAL_OVERHEAD_BYTES_V1
            + 2 * exact.max_signed_transaction_bytes
            + provider_ingest_outbox_defaults::ACTIVE_ENTRY_CANONICAL_OVERHEAD_BYTES_V1
            + provider_ingest_outbox_defaults::TERMINAL_ENTRY_CANONICAL_OVERHEAD_BYTES_V1
    );
    exact.validate().expect("exact capacity boundary fits");

    exact.checkpoint_max_bytes -= 1;
    assert_invalid_policy(&exact);

    let mut overflow = policy();
    overflow.max_active_entries = usize::MAX;
    overflow.checkpoint_max_bytes = u64::MAX;
    assert_invalid_policy(&overflow);
}

#[test]
fn canonical_active_fixture_fits_payload_and_structural_capacity_budgets() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
    let authorization = authorization(0x50, 7);
    let job_id = authorization.job_id();
    enqueue_and_store_local(&outbox, &authorization, 100);
    let transaction = signed_completion(&authorization, 8, 8);
    let expected_payload_bytes =
        norito::to_bytes(transaction.payload()).expect("encode expected payload fixture");
    let signed_transaction_bytes =
        norito::to_bytes(&transaction).expect("encode signed transaction fixture");
    let signing_claim = claim_for_transaction(&outbox, job_id, &transaction, 8, 102, cursor(8));
    outbox
        .store_completion_transaction(&signing_claim, transaction)
        .expect("store signed completion fixture");

    let checkpoint = outbox.state.lock().unwrap().checkpoint.clone();
    let active_bytes =
        norito::to_bytes(&checkpoint.active[0]).expect("encode canonical active entry");
    let retained_payload_bytes = expected_payload_bytes
        .len()
        .checked_add(signed_transaction_bytes.len())
        .expect("fixture retained payload bytes");
    assert!(
        active_bytes.len()
            <= retained_payload_bytes
                + usize::try_from(
                    provider_ingest_outbox_defaults::ACTIVE_ENTRY_CANONICAL_OVERHEAD_BYTES_V1,
                )
                .expect("active overhead fits usize")
    );
    encode_provider_ingest_checkpoint(&checkpoint, policy())
        .expect("canonical active fixture fits configured checkpoint");
}

#[test]
fn canonical_terminal_fixture_fits_derived_structural_charge_and_capacity_boundary() {
    let authorization = FinalizedProviderIngestAuthorizationV1::from_finalized_state(
        7,
        cursor(7).block_hash,
        [0x11; 32],
        [0x51; 32],
        [0x71; 32],
        vec![0xA5; MAX_MANIFEST_CID_BYTES_V1],
        "x".repeat(MAX_CHUNKER_HANDLE_BYTES_V1),
        [0x81; 32],
        [0x91; 32],
        u64::MAX,
    )
    .expect("maximum-field authorization");
    let completed_by = completed_by(0xA1);
    let outcome = StoredProviderIngestTerminalOutcomeV1::FinalizedCompleted {
        manifest_id: Some(manifest_id(&authorization)),
        completion_epoch: u64::MAX,
        completed_by: completed_by.clone(),
        committed_transaction_hash: Some([0xB1; 32]),
        finalized_cursor: cursor(8),
    };
    let terminal = StoredTerminalProviderIngestV1 {
        sequence: 1,
        authorization: authorization.clone(),
        outcome: outcome.clone(),
    };

    let authorization_bytes =
        norito::to_bytes(&authorization).expect("encode maximum-field authorization");
    let completed_by_bytes =
        norito::to_bytes(&completed_by).expect("encode terminal completion account");
    let outcome_bytes = norito::to_bytes(&outcome).expect("encode largest terminal outcome");
    let terminal_bytes = norito::to_bytes(&terminal).expect("encode terminal entry");
    let authorization_len =
        u64::try_from(authorization_bytes.len()).expect("authorization length fits u64");
    let completed_by_len =
        u64::try_from(completed_by_bytes.len()).expect("account length fits u64");
    let outcome_len = u64::try_from(outcome_bytes.len()).expect("outcome length fits u64");
    let terminal_len = u64::try_from(terminal_bytes.len()).expect("terminal length fits u64");
    assert!(
        authorization_len
            <= provider_ingest_outbox_defaults::TERMINAL_AUTHORIZATION_CANONICAL_RESERVE_BYTES_V1
    );
    assert!(
        completed_by_len
            <= provider_ingest_outbox_defaults::COMPLETION_ACCOUNT_ID_MAX_CANONICAL_BYTES_V1
    );
    assert!(
            outcome_len
                <= completed_by_len
                    .checked_add(
                        provider_ingest_outbox_defaults::TERMINAL_OUTCOME_FIXED_CANONICAL_RESERVE_BYTES_V1,
                    )
                    .expect("outcome component budget")
        );
    assert!(
            terminal_len
                <= authorization_len
                    .checked_add(outcome_len)
                    .and_then(|bytes| {
                        bytes.checked_add(
                            provider_ingest_outbox_defaults::TERMINAL_ENTRY_CANONICAL_FRAMING_RESERVE_BYTES_V1,
                        )
                    })
                    .expect("terminal component budget")
        );
    assert!(
        terminal_len <= provider_ingest_outbox_defaults::TERMINAL_ENTRY_CANONICAL_OVERHEAD_BYTES_V1
    );

    let checkpoint = ProviderIngestOutboxCheckpointV1 {
        next_sequence: 2,
        finalized_cursor_high_water: Some(cursor(8)),
        finalized_block_time_ms_high_water: Some(finalized_block_time_ms(cursor(8))),
        terminal: vec![terminal],
        ..ProviderIngestOutboxCheckpointV1::default()
    };
    let checkpoint_bytes = encode_provider_ingest_checkpoint(&checkpoint, policy())
        .expect("canonical terminal fixture fits configured checkpoint");
    assert!(
        u64::try_from(checkpoint_bytes.len()).expect("checkpoint length fits u64")
            <= provider_ingest_outbox_defaults::CHECKPOINT_CANONICAL_OVERHEAD_BYTES_V1
                + provider_ingest_outbox_defaults::TERMINAL_ENTRY_CANONICAL_OVERHEAD_BYTES_V1
    );

    let mut boundary = policy();
    boundary.max_active_entries = 1;
    boundary.max_terminal_entries = 1;
    boundary.max_signed_transaction_bytes =
        provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES_MIN;
    boundary.checkpoint_max_bytes =
        provider_ingest_outbox_defaults::worst_case_checkpoint_bytes_v1(
            boundary.max_active_entries,
            boundary.max_terminal_entries,
            boundary.max_signed_transaction_bytes,
        )
        .expect("checked terminal capacity boundary");
    boundary
        .validate()
        .expect("full terminal structural charge fits at exact boundary");
    boundary.checkpoint_max_bytes = boundary
        .checkpoint_max_bytes
        .checked_sub(1)
        .expect("non-zero capacity boundary");
    assert_invalid_policy(&boundary);
}

#[test]
fn stable_job_identity_excludes_advancing_admission_cursor() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
    let first = authorization(0x51, 7);
    let later = authorization(0x51, 8);
    assert_eq!(first.job_id(), later.job_id());
    assert_eq!(
        outbox.enqueue(first.clone()).expect("first enqueue"),
        ProviderIngestEnqueueResultV1::Inserted {
            job_id: first.job_id()
        }
    );
    assert_eq!(
        outbox.enqueue(later).expect("head-advance replay"),
        ProviderIngestEnqueueResultV1::ExistingActive {
            job_id: first.job_id()
        }
    );
    assert_eq!(
        outbox
            .status(first.job_id())
            .unwrap()
            .admission_finalized_cursor,
        cursor(7)
    );

    let mut same_height_fork = first.clone();
    same_height_fork.admission_finalized_cursor.block_hash = [0xEE; 32];
    assert_eq!(
        outbox.enqueue(same_height_fork),
        Err(ProviderIngestOutboxError::AdmissionEvidenceConflict)
    );
}

#[test]
fn duplicate_source_claim_is_rejected_and_expired_lease_is_reclaimed() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
    let authorization = authorization(0x52, 7);
    outbox.enqueue(authorization.clone()).unwrap();
    let first = outbox
        .claim_source(authorization.job_id(), owner(1), 100, cursor(7))
        .unwrap();
    assert_eq!(first.lease_expires_at_ms(), 110);
    assert_eq!(
        outbox.claim_source(authorization.job_id(), owner(2), 109, cursor(7)),
        Err(ProviderIngestOutboxError::LeaseAlreadyHeld)
    );

    let second = outbox
        .claim_source(authorization.job_id(), owner(2), 110, cursor(7))
        .expect("expired lease is reclaimable");
    assert_ne!(first.generation, second.generation);
    assert_eq!(
        outbox.mark_local_stored(&first, 111, manifest_id(&authorization)),
        Err(ProviderIngestOutboxError::InvalidSourceClaim)
    );
    assert!(matches!(
        outbox.status(authorization.job_id()).unwrap().state,
        ProviderIngestDeliveryStateV1::SourceClaimed {
            attempts: 1,
            generation: 2,
            lease_expires_at_ms: 120,
        }
    ));
    outbox
        .mark_local_stored(&second, 111, manifest_id(&authorization))
        .unwrap();
}

#[test]
fn claim_next_source_is_sequence_ordered_and_single_flight() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
    let first = authorization(0x60, 7);
    let second = authorization(0x61, 7);
    outbox.enqueue(first.clone()).unwrap();
    outbox.enqueue(second.clone()).unwrap();

    let first_claim = outbox
        .claim_next_source(owner(1), 100, cursor(7))
        .unwrap()
        .expect("first claim");
    assert_eq!(first_claim.job_id(), first.job_id());
    let second_claim = outbox
        .claim_next_source(owner(2), 100, cursor(7))
        .unwrap()
        .expect("second claim");
    assert_eq!(second_claim.job_id(), second.job_id());
    assert!(
        outbox
            .claim_next_source(owner(3), 100, cursor(7))
            .unwrap()
            .is_none()
    );
}

#[test]
fn retry_backoff_is_capped_and_retry_exhausted_is_reachable() {
    let mut bounded = policy();
    bounded.max_attempts = 5;
    let outbox = ProviderIngestOutbox::in_memory(bounded).expect("outbox");
    let authorization = authorization(0x53, 7);
    outbox.enqueue(authorization.clone()).unwrap();

    let mut claim = outbox
        .claim_source(authorization.job_id(), owner(1), 100, cursor(7))
        .unwrap();
    for (failure_at, expected_next, expected_attempts) in
        [(101, 111, 1), (112, 132, 2), (133, 158, 3), (159, 184, 4)]
    {
        assert_eq!(
            outbox
                .schedule_source_retry(
                    &claim,
                    failure_at,
                    cursor(7),
                    ProviderIngestFailureClassV1::SourceUnavailable,
                )
                .unwrap(),
            ProviderIngestRetryOutcomeV1::RetryScheduled {
                attempts: expected_attempts,
                next_attempt_at_ms: expected_next,
            }
        );
        assert_eq!(
            outbox.claim_source(
                authorization.job_id(),
                owner(2),
                expected_next - 1,
                cursor(7),
            ),
            Err(ProviderIngestOutboxError::RetryNotDue)
        );
        claim = outbox
            .claim_source(authorization.job_id(), owner(1), expected_next, cursor(7))
            .unwrap();
    }
    assert_eq!(
        outbox
            .schedule_source_retry(
                &claim,
                185,
                cursor(7),
                ProviderIngestFailureClassV1::SourceUnavailable,
            )
            .unwrap(),
        ProviderIngestRetryOutcomeV1::DeadLettered
    );
    assert!(matches!(
        outbox.status(authorization.job_id()).unwrap().state,
        ProviderIngestDeliveryStateV1::DeadLetter {
            attempts: 5,
            reason: ProviderIngestDeadLetterReasonV1::RetryExhausted,
            last_failure_class: ProviderIngestFailureClassV1::SourceUnavailable,
            ..
        }
    ));
}

#[test]
fn every_crash_state_survives_or_recovers_safely() {
    let directory = tempdir().expect("tempdir");
    let path = checkpoint_path(&directory);
    let initial_authorization = authorization(0x54, 7);
    let job_id = initial_authorization.job_id();

    let mut outbox = ProviderIngestOutbox::open(&path, policy()).expect("open");
    outbox.enqueue(initial_authorization.clone()).unwrap();
    drop(outbox);
    outbox = ProviderIngestOutbox::open(&path, policy()).expect("pending restart");
    assert!(matches!(
        outbox.status(job_id).unwrap().state,
        ProviderIngestDeliveryStateV1::PendingSource { attempts: 0 }
    ));

    let first_claim = outbox
        .claim_source(job_id, owner(1), 100, cursor(7))
        .unwrap();
    drop(outbox);
    outbox = ProviderIngestOutbox::open(&path, policy()).expect("claim restart");
    assert!(matches!(
        outbox.status(job_id).unwrap().state,
        ProviderIngestDeliveryStateV1::SourceClaimed { generation: 1, .. }
    ));

    let retry = outbox
        .schedule_source_retry(
            &first_claim,
            101,
            cursor(7),
            ProviderIngestFailureClassV1::SourceUnavailable,
        )
        .unwrap();
    assert_eq!(
        retry,
        ProviderIngestRetryOutcomeV1::RetryScheduled {
            attempts: 1,
            next_attempt_at_ms: 111,
        }
    );
    drop(outbox);
    outbox = ProviderIngestOutbox::open(&path, policy()).expect("retry restart");
    assert!(matches!(
        outbox.status(job_id).unwrap().state,
        ProviderIngestDeliveryStateV1::RetryScheduled {
            attempts: 1,
            next_attempt_at_ms: 111,
            ..
        }
    ));

    let second_claim = outbox
        .claim_source(job_id, owner(2), 111, cursor(8))
        .unwrap();
    outbox
        .mark_local_stored(&second_claim, 112, manifest_id(&initial_authorization))
        .unwrap();
    drop(outbox);
    outbox = ProviderIngestOutbox::open(&path, policy()).expect("local restart");
    assert!(matches!(
        outbox.status(job_id).unwrap().state,
        ProviderIngestDeliveryStateV1::LocalStored {
            completion: ProviderIngestCompletionStateV1::Ready { .. },
            ..
        }
    ));

    let interrupted_transaction = signed_completion(&initial_authorization, 8, 8);
    let interrupted_claim =
        claim_for_transaction(&outbox, job_id, &interrupted_transaction, 8, 113, cursor(8));
    drop(outbox);
    outbox = ProviderIngestOutbox::open(&path, policy()).expect("signing restart");
    assert!(matches!(
        outbox.status(job_id).unwrap().state,
        ProviderIngestDeliveryStateV1::LocalStored {
            completion: ProviderIngestCompletionStateV1::Signing { .. },
            ..
        }
    ));
    assert_eq!(
        outbox
            .recover_expired_completion_signing(132, cursor(8))
            .unwrap(),
        0
    );
    assert_eq!(
        outbox
            .recover_expired_completion_signing(133, cursor(8))
            .unwrap(),
        1
    );
    assert_eq!(
        outbox.store_completion_transaction(&interrupted_claim, interrupted_transaction),
        Err(ProviderIngestOutboxError::InvalidSigningClaim)
    );

    let transaction = signed_completion(&initial_authorization, 9, 8);
    let signing_claim = claim_for_transaction(&outbox, job_id, &transaction, 9, 143, cursor(9));
    let transaction_hash = outbox
        .store_completion_transaction(&signing_claim, transaction)
        .unwrap();
    drop(outbox);
    outbox = ProviderIngestOutbox::open(&path, policy()).expect("signed restart");
    assert!(matches!(
        outbox.status(job_id).unwrap().state,
        ProviderIngestDeliveryStateV1::LocalStored {
            completion: ProviderIngestCompletionStateV1::Signed {
                transaction_hash: hash,
                ..
            },
            ..
        } if hash == transaction_hash
    ));

    begin_submission(&outbox, job_id, transaction_hash, 144).unwrap();
    drop(outbox);
    outbox = ProviderIngestOutbox::open(&path, policy()).expect("ambiguous restart");
    assert!(matches!(
        outbox.status(job_id).unwrap().state,
        ProviderIngestDeliveryStateV1::LocalStored {
            completion: ProviderIngestCompletionStateV1::Ambiguous { .. },
            ..
        }
    ));

    outbox
        .mark_completion_submitted(job_id, transaction_hash)
        .unwrap();
    drop(outbox);
    outbox = ProviderIngestOutbox::open(&path, policy()).expect("submitted restart");
    assert!(matches!(
        outbox.status(job_id).unwrap().state,
        ProviderIngestDeliveryStateV1::LocalStored {
            completion: ProviderIngestCompletionStateV1::Submitted { .. },
            ..
        }
    ));

    observe_finalized(&outbox, cursor(10));
    let evidence = finalized_evidence(&initial_authorization, 9, Some(transaction_hash), 10);
    outbox.mark_finalized_complete(job_id, evidence).unwrap();
    drop(outbox);
    outbox = ProviderIngestOutbox::open(&path, policy()).expect("terminal restart");
    assert!(matches!(
        outbox.status(job_id).unwrap().state,
        ProviderIngestDeliveryStateV1::FinalizedCompleted {
            completion_epoch: 9,
            committed_transaction_hash: Some(hash),
            ..
        } if hash == transaction_hash
    ));

    let cancelled = authorization(0x5D, 7);
    outbox.enqueue(cancelled.clone()).unwrap();
    outbox
        .cancel(
            cancelled.job_id(),
            cancellation_evidence(
                &cancelled,
                ProviderIngestCancellationReasonV1::ManifestRetired,
                10,
            ),
        )
        .unwrap();
    let dead = authorization(0x5E, 7);
    outbox.enqueue(dead.clone()).unwrap();
    let dead_claim = outbox
        .claim_source(dead.job_id(), owner(3), 200, cursor(10))
        .unwrap();
    outbox
        .dead_letter_source(
            &dead_claim,
            201,
            cursor(10),
            ProviderIngestDeadLetterReasonV1::BindingMismatch,
            ProviderIngestFailureClassV1::BindingMismatch,
        )
        .unwrap();
    drop(outbox);
    outbox = ProviderIngestOutbox::open(&path, policy()).expect("terminal variants restart");
    assert!(matches!(
        outbox.status(cancelled.job_id()).unwrap().state,
        ProviderIngestDeliveryStateV1::Cancelled {
            reason: ProviderIngestCancellationReasonV1::ManifestRetired,
            ..
        }
    ));
    assert!(matches!(
        outbox.status(dead.job_id()).unwrap().state,
        ProviderIngestDeliveryStateV1::DeadLetter {
            reason: ProviderIngestDeadLetterReasonV1::BindingMismatch,
            ..
        }
    ));
}

#[test]
fn finalized_cursor_high_water_survives_restart_and_rejects_substitution() {
    let directory = tempdir().expect("tempdir");
    let path = checkpoint_path(&directory);
    let outbox = ProviderIngestOutbox::open(&path, policy()).expect("open");
    outbox
        .observe_finalized_snapshot(cursor(8), 8_000)
        .expect("persist high-water");
    outbox
        .observe_finalized_snapshot(cursor(8), 8_000)
        .expect("idempotent high-water");
    assert_eq!(
        outbox.observe_finalized_snapshot(cursor(7), 7_000),
        Err(ProviderIngestOutboxError::StaleFinalizedCursor)
    );
    assert_eq!(
        outbox.observe_finalized_snapshot(cursor(8), 8_001),
        Err(ProviderIngestOutboxError::FinalizedSnapshotConflict)
    );
    let substituted = ProviderIngestFinalizedCursorV1 {
        height: 8,
        block_hash: [0xFE; 32],
    };
    assert_eq!(
        outbox.observe_finalized_snapshot(substituted, 8_000),
        Err(ProviderIngestOutboxError::StaleFinalizedCursor)
    );
    drop(outbox);

    let reopened = ProviderIngestOutbox::open(&path, policy()).expect("restart");
    assert_eq!(
        reopened.finalized_cursor_high_water().unwrap(),
        Some(cursor(8))
    );
    assert_eq!(
        reopened.finalized_snapshot_high_water().unwrap(),
        Some((cursor(8), 8_000))
    );
    assert_eq!(
        reopened.observe_finalized_snapshot(cursor(9), 8_000),
        Err(ProviderIngestOutboxError::FinalizedSnapshotConflict)
    );
    assert_eq!(
        reopened.observe_finalized_snapshot(cursor(9), 7_999),
        Err(ProviderIngestOutboxError::FinalizedSnapshotConflict)
    );
    assert_eq!(
        reopened.finalized_snapshot_high_water().unwrap(),
        Some((cursor(8), 8_000))
    );
    reopened
        .observe_finalized_snapshot(cursor(9), 9_000)
        .expect("advance after restart");
    drop(reopened);
    assert_eq!(
        ProviderIngestOutbox::open(&path, policy())
            .unwrap()
            .finalized_cursor_high_water()
            .unwrap(),
        Some(cursor(9))
    );
}

#[test]
fn retained_finalized_snapshot_validation_fails_closed() {
    enum Expected {
        Invalid,
        Stale,
        Empty,
        Retained,
    }
    use Expected::{Empty, Invalid, Retained, Stale};

    for (
        finalized_cursor_high_water,
        finalized_block_time_ms_high_water,
        retained_cursor,
        expected,
    ) in [
        (None, None, Some(cursor(8)), Stale),
        (None, None, None, Empty),
        (Some(cursor(8)), None, Some(cursor(8)), Invalid),
        (None, Some(8_000), Some(cursor(8)), Invalid),
        (Some(cursor(8)), Some(0), Some(cursor(8)), Invalid),
        (Some(cursor(0)), Some(8_000), Some(cursor(8)), Invalid),
        (Some(cursor(8)), Some(8_000), Some(cursor(9)), Stale),
        (Some(cursor(8)), Some(8_000), Some(cursor(8)), Retained),
    ] {
        let checkpoint = ProviderIngestOutboxCheckpointV1 {
            finalized_cursor_high_water,
            finalized_block_time_ms_high_water,
            ..ProviderIngestOutboxCheckpointV1::default()
        };
        let expected = match expected {
            Invalid => Err(ProviderIngestOutboxError::InvalidCheckpoint),
            Stale => Err(ProviderIngestOutboxError::StaleFinalizedCursor),
            Empty => Ok(None),
            Retained => Ok(Some((cursor(8), 8_000))),
        };
        assert_eq!(
            validate_retained_finalized_snapshot(&checkpoint, retained_cursor),
            expected
        );
    }
}

#[test]
fn finalized_transition_rejects_malformed_snapshot_before_absent_job_lookup() {
    let authorization = authorization(0x7A, 7);
    let evidence = finalized_evidence(&authorization, 8, None, 8);
    for (retained_cursor, retained_block_time_ms) in [
        (Some(cursor(8)), None),
        (None, Some(8_000)),
        (Some(cursor(8)), Some(0)),
    ] {
        let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
        {
            let mut state = outbox.state.lock().unwrap();
            state.checkpoint.finalized_cursor_high_water = retained_cursor;
            state.checkpoint.finalized_block_time_ms_high_water = retained_block_time_ms;
        }
        let malformed = outbox.state.lock().unwrap().checkpoint.clone();
        assert_eq!(
            outbox.finalized_snapshot_high_water(),
            Err(ProviderIngestOutboxError::InvalidCheckpoint)
        );
        assert_eq!(
            outbox.observe_finalized_snapshot(cursor(9), 9_000),
            Err(ProviderIngestOutboxError::InvalidCheckpoint)
        );
        assert_eq!(
            outbox.mark_finalized_complete(authorization.job_id(), evidence.clone()),
            Err(ProviderIngestOutboxError::InvalidCheckpoint)
        );
        assert_eq!(outbox.state.lock().unwrap().checkpoint, malformed);
    }
}

#[test]
fn finalized_transitions_require_snapshot_before_absent_job_lookup() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
    let authorization = authorization(0x7B, 7);
    let finalized_completion = finalized_evidence(&authorization, 8, None, 8);
    let finalized_cancellation = cancellation_evidence(
        &authorization,
        ProviderIngestCancellationReasonV1::OrderExpired,
        8,
    );
    let empty = outbox.state.lock().unwrap().checkpoint.clone();

    assert_eq!(
        outbox.mark_completion_transaction_rejected(
            authorization.job_id(),
            [0xA5; 32],
            100,
            cursor(8),
        ),
        Err(ProviderIngestOutboxError::StaleFinalizedCursor)
    );
    assert_eq!(
        outbox.mark_finalized_complete(authorization.job_id(), finalized_completion),
        Err(ProviderIngestOutboxError::StaleFinalizedCursor)
    );
    assert_eq!(
        outbox.cancel(authorization.job_id(), finalized_cancellation),
        Err(ProviderIngestOutboxError::StaleFinalizedCursor)
    );
    assert_eq!(outbox.state.lock().unwrap().checkpoint, empty);
}

#[test]
fn persistent_outbox_holds_one_hardened_writer_lock_for_its_lifetime() {
    let directory = tempdir().expect("tempdir");
    let path = checkpoint_path(&directory);
    let first = ProviderIngestOutbox::open(&path, policy()).expect("first writer");
    assert!(matches!(
        ProviderIngestOutbox::open(&path, policy()),
        Err(ProviderIngestOutboxError::CheckpointBusy)
    ));
    drop(first);
    let reopened = ProviderIngestOutbox::open(&path, policy()).expect("lock released");
    drop(reopened);

    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let lock_path = provider_ingest_lock_path(&path).expect("lock path");
        fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o644))
            .expect("weaken lock permissions");
        assert!(matches!(
            ProviderIngestOutbox::open(&path, policy()),
            Err(ProviderIngestOutboxError::Checkpoint(_))
        ));
        fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o600))
            .expect("restore lock permissions");

        let alias = directory.path().join("provider-ingest-lock-alias");
        fs::hard_link(&lock_path, &alias).expect("hard-link lock");
        assert!(matches!(
            ProviderIngestOutbox::open(&path, policy()),
            Err(ProviderIngestOutboxError::Checkpoint(_))
        ));
        fs::remove_file(&alias).expect("remove hard-link alias");

        fs::remove_file(&lock_path).expect("remove regular lock");
        let target = directory.path().join("provider-ingest-lock-target");
        fs::write(&target, b"").expect("write lock target");
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600))
            .expect("protect lock target");
        symlink(&target, &lock_path).expect("symlink lock");
        assert!(matches!(
            ProviderIngestOutbox::open(&path, policy()),
            Err(ProviderIngestOutboxError::Checkpoint(_))
        ));
    }
}

#[test]
fn completion_ambiguity_absence_rejection_and_duplicates_are_safe() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
    let authorization = authorization(0x55, 7);
    let job_id = authorization.job_id();
    enqueue_and_store_local(&outbox, &authorization, 100);
    let first_transaction = signed_completion(&authorization, 8, 8);
    let first_claim = claim_for_transaction(&outbox, job_id, &first_transaction, 8, 102, cursor(8));
    let completion_owner = first_claim.context.provider_owner.clone();
    let first_hash = outbox
        .store_completion_transaction(&first_claim, first_transaction)
        .unwrap();
    begin_submission(&outbox, job_id, first_hash, 103).unwrap();
    let ambiguous = stored_completion(&outbox, job_id);
    assert_eq!(
        outbox.mark_completion_not_submitted(job_id, first_hash, 0, cursor(8)),
        Err(ProviderIngestOutboxError::InvalidRuntimeTimestamp)
    );
    assert_eq!(stored_completion(&outbox, job_id), ambiguous);
    outbox
        .mark_completion_submitted(job_id, first_hash)
        .unwrap();
    outbox
        .mark_completion_submitted(job_id, first_hash)
        .expect("duplicate submitted acknowledgement is idempotent");

    observe_finalized(&outbox, cursor(9));
    assert_eq!(
        outbox
            .mark_completion_finalized_absent(job_id, first_hash, 200, cursor(9))
            .unwrap(),
        ProviderIngestRetryOutcomeV1::RetryScheduled {
            attempts: 2,
            next_attempt_at_ms: 220,
        }
    );
    let absence_retry = stored_completion(&outbox, job_id);
    assert_eq!(absence_retry.baseline_finalized_height, 9);
    assert_eq!(
        absence_retry.baseline_finalized_block_hash,
        cursor(9).block_hash
    );
    assert_eq!(
        absence_retry
            .signing_context
            .as_ref()
            .expect("signed retry retains its immutable signing context")
            .baseline_finalized_cursor,
        cursor(8)
    );
    assert_eq!(
        begin_submission(&outbox, job_id, first_hash, 219),
        Err(ProviderIngestOutboxError::StaleFinalizedCursor)
    );
    outbox
        .invalidate_stale_completion_authority(
            job_id,
            Some(&completion_owner),
            ProviderIngestSignerPolicyObservationV1::Active(signer_policy(1)),
            210,
            cursor(9),
        )
        .expect("refresh finalized completion authority");
    assert_eq!(
        begin_submission(&outbox, job_id, first_hash, 219),
        Err(ProviderIngestOutboxError::RetryNotDue)
    );
    begin_submission(&outbox, job_id, first_hash, 220).unwrap();
    observe_finalized(&outbox, cursor(10));
    assert_eq!(
        outbox
            .mark_completion_transaction_rejected(job_id, first_hash, 221, cursor(10),)
            .unwrap(),
        ProviderIngestRetryOutcomeV1::RetryScheduled {
            attempts: 2,
            next_attempt_at_ms: 241,
        }
    );
    let second_transaction = signed_completion(&authorization, 10, 8);
    let second_context = completion_context(&second_transaction, 10, cursor(10));
    assert_eq!(
        outbox.claim_completion_signing(job_id, second_context.clone(), 240),
        Err(ProviderIngestOutboxError::RetryNotDue)
    );

    let second_claim = outbox
        .claim_completion_signing(job_id, second_context, 241)
        .unwrap();
    let second_hash = outbox
        .store_completion_transaction(&second_claim, second_transaction)
        .unwrap();
    assert_ne!(first_hash, second_hash);
    begin_submission(&outbox, job_id, second_hash, 242).unwrap();
    outbox
        .mark_completion_submitted(job_id, second_hash)
        .unwrap();
    observe_finalized(&outbox, cursor(11));
    let evidence = finalized_evidence(&authorization, 10, Some(second_hash), 11);
    outbox
        .mark_finalized_complete(job_id, evidence.clone())
        .unwrap();
    outbox
        .mark_finalized_complete(job_id, evidence.clone())
        .expect("duplicate finalized reconciliation is idempotent");
    observe_finalized(&outbox, cursor(12));
    let finalized = outbox.state.lock().unwrap().checkpoint.clone();
    assert_eq!(
        outbox.mark_finalized_complete(job_id, evidence),
        Err(ProviderIngestOutboxError::StaleFinalizedCursor)
    );
    assert_eq!(outbox.state.lock().unwrap().checkpoint, finalized);
}

#[test]
fn completion_transaction_is_bound_to_provider_order_and_epoch() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
    let authorization = authorization(0x56, 7);
    let job_id = authorization.job_id();
    enqueue_and_store_local(&outbox, &authorization, 100);
    let expected = signed_completion(&authorization, 8, 8);
    let signing_claim = claim_for_transaction(&outbox, job_id, &expected, 8, 102, cursor(8));

    let wrong_provider = signed_completion_for([0x99; 32], authorization.order_id(), 8, 8);
    assert_eq!(
        outbox.store_completion_transaction(&signing_claim, wrong_provider),
        Err(ProviderIngestOutboxError::InvalidSignedTransaction)
    );
    let wrong_order = signed_completion_for(authorization.provider_id(), [0x99; 32], 8, 8);
    assert_eq!(
        outbox.store_completion_transaction(&signing_claim, wrong_order),
        Err(ProviderIngestOutboxError::InvalidSignedTransaction)
    );
    let wrong_epoch =
        signed_completion_for(authorization.provider_id(), authorization.order_id(), 9, 8);
    assert_eq!(
        outbox.store_completion_transaction(&signing_claim, wrong_epoch),
        Err(ProviderIngestOutboxError::InvalidSignedTransaction)
    );
}

#[test]
fn completion_transaction_rejects_envelope_sidecars() {
    let authorization = authorization(0x57, 7);
    let expected = signed_completion(&authorization, 8, 8);
    let context = completion_context(&expected, 8, cursor(8));
    assert!(validate_completion_transaction(&authorization, &context, &expected, policy()).is_ok());

    let key = KeyPair::try_from_seed(vec![8; 32], Algorithm::Ed25519).expect("key");
    let attachments = ProofAttachmentList::try_from(vec![ProofAttachment::new_ref(
        "halo2/ipa".into(),
        ProofBox::new("halo2/ipa".into(), vec![1, 2, 3]),
        VerifyingKeyId::new("halo2/ipa", "vk_1"),
    )])
    .expect("one attachment is a valid bounded proof list");
    let attached = TransactionBuilder::from_payload(expected.payload().clone())
        .expect("rebuild completion payload")
        .with_attachments(attachments)
        .try_sign(key.private_key())
        .expect("sign attached completion");
    assert_eq!(
        validate_completion_transaction(&authorization, &context, &attached, policy()),
        Err(ProviderIngestOutboxError::InvalidSignedTransaction)
    );

    let mut multisig = expected.clone();
    multisig.set_multisig_signatures(MultisigSignatures::new(Vec::new()));
    assert_eq!(
        validate_completion_transaction(&authorization, &context, &multisig, policy()),
        Err(ProviderIngestOutboxError::InvalidSignedTransaction)
    );
}

#[test]
fn rejected_completion_reaches_retry_exhausted_terminal_state() {
    let mut one_attempt = policy();
    one_attempt.max_attempts = 1;
    let outbox = ProviderIngestOutbox::in_memory(one_attempt).expect("outbox");
    let authorization = authorization(0x62, 7);
    let job_id = authorization.job_id();
    enqueue_and_store_local(&outbox, &authorization, 100);
    observe_finalized(&outbox, cursor(8));
    let transaction = signed_completion(&authorization, 8, 8);
    let signing_claim = claim_for_transaction(&outbox, job_id, &transaction, 8, 102, cursor(8));
    let transaction_hash = outbox
        .store_completion_transaction(&signing_claim, transaction)
        .unwrap();
    begin_submission(&outbox, job_id, transaction_hash, 103).unwrap();
    let ambiguous = outbox.state.lock().unwrap().checkpoint.clone();
    assert_eq!(
        outbox.mark_completion_transaction_rejected(job_id, transaction_hash, 104, cursor(9),),
        Err(ProviderIngestOutboxError::StaleFinalizedCursor)
    );
    assert_eq!(outbox.state.lock().unwrap().checkpoint, ambiguous);
    observe_finalized(&outbox, cursor(9));
    assert_eq!(
        outbox
            .mark_completion_transaction_rejected(job_id, transaction_hash, 104, cursor(9),)
            .unwrap(),
        ProviderIngestRetryOutcomeV1::DeadLettered
    );
    assert!(matches!(
        outbox.status(job_id).unwrap().state,
        ProviderIngestDeliveryStateV1::DeadLetter {
            attempts: 1,
            reason: ProviderIngestDeadLetterReasonV1::RetryExhausted,
            last_failure_class: ProviderIngestFailureClassV1::TransactionRejected,
            ..
        }
    ));
}

#[test]
fn retry_exhaustion_rejects_non_retryable_failure_class() {
    let configured_policy = policy();
    let entry = StoredTerminalProviderIngestV1 {
        sequence: 1,
        authorization: authorization(0x63, 7),
        outcome: StoredProviderIngestTerminalOutcomeV1::DeadLetter {
            attempts: configured_policy.max_attempts,
            reason: ProviderIngestDeadLetterReasonV1::RetryExhausted,
            last_failure_class: ProviderIngestFailureClassV1::BindingMismatch,
            observed_finalized_cursor: cursor(8),
        },
    };
    assert_eq!(
        validate_terminal(&entry, configured_policy),
        Err(ProviderIngestOutboxError::InvalidCheckpoint)
    );
}

#[test]
fn protected_terminal_capacity_fails_closed_until_retention_expires() {
    let mut bounded = policy();
    bounded.max_terminal_entries = 2;
    let outbox = ProviderIngestOutbox::in_memory(bounded).expect("outbox");
    for (order, observed_height) in [(1, 10), (2, 11)] {
        let authorization = authorization(order, 7);
        outbox.enqueue(authorization.clone()).unwrap();
        observe_finalized(&outbox, cursor(observed_height));
        outbox
            .cancel(
                authorization.job_id(),
                cancellation_evidence(
                    &authorization,
                    ProviderIngestCancellationReasonV1::OrderExpired,
                    observed_height,
                ),
            )
            .unwrap();
    }
    let protected = authorization(3, 7);
    outbox.enqueue(protected.clone()).unwrap();
    observe_finalized(&outbox, cursor(12));
    assert_eq!(
        outbox.cancel(
            protected.job_id(),
            cancellation_evidence(
                &protected,
                ProviderIngestCancellationReasonV1::OrderExpired,
                12,
            ),
        ),
        Err(ProviderIngestOutboxError::CapacityExhausted)
    );
    assert_eq!(outbox.state.lock().unwrap().checkpoint.terminal.len(), 2);
    assert!(matches!(
        outbox.status(authorization(1, 7).job_id()).unwrap().state,
        ProviderIngestDeliveryStateV1::Cancelled { .. }
    ));
    assert!(matches!(
        outbox.status(protected.job_id()).unwrap().state,
        ProviderIngestDeliveryStateV1::PendingSource { .. }
    ));

    let completed = authorization(5, 7);
    assert_eq!(
        outbox.reconcile_finalized_completion(
            completed.clone(),
            finalized_evidence(&completed, 8, None, 12),
        ),
        Err(ProviderIngestOutboxError::CapacityExhausted)
    );
    assert_eq!(
        outbox.status(completed.job_id()),
        Err(ProviderIngestOutboxError::UnknownJob)
    );
    assert_eq!(outbox.state.lock().unwrap().checkpoint.terminal.len(), 2);

    let active = authorization(4, 7);
    outbox.enqueue(active.clone()).unwrap();
    observe_finalized(&outbox, cursor(20));
    assert_eq!(outbox.prune_terminal(cursor(20)).unwrap(), 2);
    outbox
        .cancel(
            protected.job_id(),
            cancellation_evidence(
                &protected,
                ProviderIngestCancellationReasonV1::OrderExpired,
                20,
            ),
        )
        .unwrap();
    assert!(matches!(
        outbox.status(active.job_id()).unwrap().state,
        ProviderIngestDeliveryStateV1::PendingSource { .. }
    ));
    assert_eq!(outbox.state.lock().unwrap().checkpoint.active.len(), 1);
}

#[test]
fn status_inventory_is_bounded_and_paginated() {
    let mut bounded = policy();
    bounded.max_status_page_size = 2;
    let outbox = ProviderIngestOutbox::in_memory(bounded).expect("outbox");
    for order in 1..=3 {
        outbox.enqueue(authorization(order, 7)).unwrap();
    }
    let first = outbox.statuses_page(None, 2).unwrap();
    assert_eq!(first.rows.len(), 2);
    assert!(first.next_after_job_id.is_some());
    let second = outbox.statuses_page(first.next_after_job_id, 2).unwrap();
    assert_eq!(second.rows.len(), 1);
    assert!(second.next_after_job_id.is_none());
    assert_eq!(
        outbox.statuses_page(None, 3),
        Err(ProviderIngestOutboxError::InvalidPageLimit)
    );
}

#[test]
fn aggregate_counts_are_exact_durable_and_fail_closed_on_an_invalid_seal() {
    let directory = tempdir().expect("tempdir");
    let path = checkpoint_path(&directory);
    let mut outbox = ProviderIngestOutbox::open(&path, policy()).expect("outbox");
    assert_eq!(
        outbox.aggregate_counts().unwrap(),
        ProviderIngestOutboxCountsV1::default()
    );

    let active = authorization(0x31, 7);
    let cancelled = authorization(0x32, 7);
    let dead_letter = authorization(0x33, 7);
    for authorization in [&active, &cancelled, &dead_letter] {
        outbox.enqueue(authorization.clone()).unwrap();
    }
    observe_finalized(&outbox, cursor(8));
    outbox
        .cancel(
            cancelled.job_id(),
            cancellation_evidence(
                &cancelled,
                ProviderIngestCancellationReasonV1::ManifestRetired,
                8,
            ),
        )
        .unwrap();
    let claim = outbox
        .claim_source(dead_letter.job_id(), owner(1), 100, cursor(8))
        .unwrap();
    outbox
        .dead_letter_source(
            &claim,
            101,
            cursor(8),
            ProviderIngestDeadLetterReasonV1::BindingMismatch,
            ProviderIngestFailureClassV1::BindingMismatch,
        )
        .unwrap();
    let expected = ProviderIngestOutboxCountsV1 {
        active: 1,
        terminal: 2,
        dead_letters: 1,
    };
    assert_eq!(outbox.aggregate_counts().unwrap(), expected);

    drop(outbox);
    outbox = ProviderIngestOutbox::open(&path, policy()).expect("restart");
    assert_eq!(outbox.aggregate_counts().unwrap(), expected);

    outbox.state.lock().unwrap().aggregate_counts.active = 2;
    assert_eq!(
        outbox.aggregate_counts(),
        Err(ProviderIngestOutboxError::InvalidCheckpoint)
    );
}

#[test]
fn malformed_corrupt_noncanonical_and_retired_checkpoints_fail_closed() {
    #[derive(Debug, NoritoSerialize, NoritoDeserialize)]
    struct RetiredPreReleaseCheckpointV1 {
        version: u8,
        entries: Vec<u8>,
    }

    let directory = tempdir().expect("tempdir");
    let path = checkpoint_path(&directory);
    let outbox = ProviderIngestOutbox::open(&path, policy()).unwrap();
    outbox.enqueue(authorization(0x57, 7)).unwrap();
    drop(outbox);
    let valid = fs::read(&path).unwrap();

    assert_checkpoint_bytes_rejected(&path, &valid[..valid.len() / 2]);

    let mut corrupt = valid.clone();
    corrupt[0] ^= 0xFF;
    assert_checkpoint_bytes_rejected(&path, &corrupt);

    let mut noncanonical = valid.clone();
    noncanonical.push(0);
    assert_checkpoint_bytes_rejected(&path, &noncanonical);

    let retired = norito::to_bytes(&RetiredPreReleaseCheckpointV1 {
        version: 1,
        entries: Vec::new(),
    })
    .unwrap();
    assert_checkpoint_bytes_rejected(&path, &retired);

    fs::write(&path, &valid).unwrap();
    let restored = ProviderIngestOutbox::open(&path, policy()).unwrap();
    let mut retired_layout = restored.state.lock().unwrap().checkpoint.clone();
    retired_layout.magic = *b"SORAFSINGESTV1\0\0";
    retired_layout.version = 1;
    drop(restored);
    assert_checkpoint_bytes_rejected(&path, &norito::to_bytes(&retired_layout).unwrap());

    fs::write(&path, &valid).unwrap();
    let restored = ProviderIngestOutbox::open(&path, policy()).unwrap();
    let mut malformed = restored.state.lock().unwrap().checkpoint.clone();
    malformed.active.push(malformed.active[0].clone());
    drop(restored);
    assert_checkpoint_bytes_rejected(&path, &norito::to_bytes(&malformed).unwrap());

    let mut tiny = policy();
    tiny.max_active_entries = 1;
    tiny.max_terminal_entries = 1;
    tiny.max_signed_transaction_bytes =
        provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES_MIN;
    tiny.checkpoint_max_bytes = provider_ingest_outbox_defaults::worst_case_checkpoint_bytes_v1(
        tiny.max_active_entries,
        tiny.max_terminal_entries,
        tiny.max_signed_transaction_bytes,
    )
    .expect("tiny checked capacity");
    fs::write(
        &path,
        vec![
            0_u8;
            usize::try_from(tiny.checkpoint_max_bytes + 1)
                .expect("tiny checkpoint bound fits usize")
        ],
    )
    .unwrap();
    assert!(matches!(
        ProviderIngestOutbox::open(&path, tiny),
        Err(ProviderIngestOutboxError::Checkpoint(_))
    ));
}

#[test]
fn illegal_transitions_and_stale_material_are_rejected() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
    let authorization = authorization(0x58, 7);
    let job_id = authorization.job_id();
    outbox.enqueue(authorization.clone()).unwrap();
    let transaction = signed_completion(&authorization, 8, 8);
    let context = completion_context(&transaction, 8, cursor(8));
    assert_eq!(
        outbox.claim_completion_signing(job_id, context, 100),
        Err(ProviderIngestOutboxError::InvalidTransition)
    );

    let claim = outbox
        .claim_source(job_id, owner(1), 100, cursor(7))
        .unwrap();
    let mut stale_claim = claim.clone();
    stale_claim.generation += 1;
    assert_eq!(
        outbox.mark_local_stored(&stale_claim, 101, manifest_id(&authorization)),
        Err(ProviderIngestOutboxError::InvalidSourceClaim)
    );
    assert_eq!(
        outbox.dead_letter_source(
            &claim,
            101,
            cursor(7),
            ProviderIngestDeadLetterReasonV1::RetryExhausted,
            ProviderIngestFailureClassV1::SourceRejected,
        ),
        Err(ProviderIngestOutboxError::InvalidTransition)
    );
    outbox
        .mark_local_stored(&claim, 101, manifest_id(&authorization))
        .unwrap();

    let signing_claim = claim_for_transaction(&outbox, job_id, &transaction, 8, 102, cursor(8));
    let transaction_hash = outbox
        .store_completion_transaction(&signing_claim, transaction)
        .unwrap();
    begin_submission(&outbox, job_id, transaction_hash, 103).unwrap();
    assert_eq!(
        begin_submission(&outbox, job_id, transaction_hash, 103),
        Err(ProviderIngestOutboxError::InvalidTransition)
    );
    observe_finalized(&outbox, cursor(9));
    outbox
        .cancel(
            job_id,
            cancellation_evidence(
                &authorization,
                ProviderIngestCancellationReasonV1::OrderCompletedByOther,
                9,
            ),
        )
        .unwrap();
    assert_eq!(
        outbox.mark_completion_submitted(job_id, transaction_hash),
        Err(ProviderIngestOutboxError::UnknownJob)
    );
}

#[test]
fn uncertain_durability_poison_is_fail_closed() {
    let outbox = ProviderIngestOutbox::in_memory(policy()).expect("outbox");
    outbox.state.lock().unwrap().durability_failure = Some("uncertain".to_owned());
    assert_eq!(
        outbox.statuses_page(None, 1),
        Err(ProviderIngestOutboxError::DurabilityPoisoned)
    );
    assert_eq!(
        outbox.enqueue(authorization(0x59, 7)),
        Err(ProviderIngestOutboxError::DurabilityPoisoned)
    );
}
