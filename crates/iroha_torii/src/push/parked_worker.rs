//! Observe an actual restart worker against a stopped validator's original push files.
//! This read-only replay stops before the cursor can advance. The validator remains
//! the sole owner of publication, provider dispatch and acknowledgement.

use super::*;
use eyre::{Result, ensure, eyre};
use iroha_allocation::{AllocationBudget, release::ReleaseWait};
use std::task::{Context, Waker};

/// Require a parked successor and observe a capacity refusal, a foreign
/// refund, a one-byte original refund and a second refusal of the same read.
/// The caller supplies an isolated history reader and a stopped Torii data
/// directory. Call on the synchronous harness thread outside a Tokio runtime.
///
/// # Errors
/// Rejects a changed job, cursor, read, allocation owner or task, and a
/// worker that cannot stop and return its charges under the original hold.
pub fn verify_parked_push_worker(state: Arc<State>, torii_dir: &Path) -> Result<()> {
    ensure!(
        tokio::runtime::Handle::try_current().is_err(),
        "run the parked observer outside any asynchronous context"
    );
    let cursor_path = torii_dir.join(PUSH_DIR).join(APPLIED_BLOCK_CURSOR_FILE);
    let cursor_bytes = read_bounded_stable_file(&cursor_path, MAX_PUSH_APPLIED_BLOCK_CURSOR_BYTES)?;
    let mut bridge = PushBridge::new_in(
        actual::Push {
            enabled: true,
            ..Default::default()
        },
        torii_dir,
    )
    .map_err(|_| eyre!("stopped push store could not be opened"))?;
    let cursor = bridge.applied_block_cursor.lock().clone();
    let target = usize::try_from(cursor.height)?;
    ensure!(
        target >= 2 && target.checked_add(1) == Some(state.committed_height()),
        "parked payment must immediately follow the authenticated cursor"
    );
    let key = {
        let parked = bridge.mutation_guard.lock();
        ensure!(parked.len() == 1, "expected exactly one unpublished job");
        let (key, job) = parked
            .first_key_value()
            .ok_or_else(|| eyre!("missing parked job"))?;
        ensure!(
            cursor.height.checked_add(1) == Some(job.payload.block_height)
                && bridge
                    .devices
                    .get(&job.token_fingerprint)
                    .is_some_and(|d| job.matches_device(&d)),
            "parked job lost its owner or successor height"
        );
        key.clone()
    };
    let job_path = bridge.job_path(&key);
    let job_bytes = read_bounded_stable_file(&job_path, MAX_PUSH_QUEUE_JOB_BYTES)?;
    let check_parked = |bridge: &PushBridge| -> Result<()> {
        ensure!(
            bridge.queue.is_empty()
                && bridge.mutation_guard.lock().contains_key(&key)
                && *bridge.applied_block_cursor.lock() == cursor
                && read_bounded_stable_file(&job_path, MAX_PUSH_QUEUE_JOB_BYTES)? == job_bytes
                && read_bounded_stable_file(&cursor_path, MAX_PUSH_APPLIED_BLOCK_CURSOR_BYTES)?
                    == cursor_bytes,
            "worker changed or published the parked payment"
        );
        Ok(())
    };
    check_parked(&bridge)?;

    let frame = state
        .block_by_height(NonZeroUsize::MIN)?
        .ok_or_else(|| eyre!("missing genesis frame"))?
        .encode_wire()?
        .len();
    let counts = (1, u64::try_from(frame)?);
    let pool = state.ivm_execution_budget();
    let baseline = pool.reserved_bytes();
    let layout = ReleaseRegistration::allocation_layout();
    let mut prepaid = pool.try_reserve(layout)?;
    let mut witness = ReleaseRegistration::from_reservation(&mut prepaid)?;
    drop(prepaid);
    // Leave only the worker's registration and its first encoded body.
    let limit = pool.limit_bytes();
    let mut held = pool.try_reserve_bytes(
        limit
            .checked_sub(pool.reserved_bytes())
            .and_then(|bytes| bytes.checked_sub(layout.size()))
            .and_then(|bytes| bytes.checked_sub(frame))
            .filter(|bytes| *bytes > 1)
            .ok_or_else(|| eyre!("insufficient room for one worker frame"))?,
    )?;
    let requested = SharedSignedBlock::allocation_layout().size();
    ensure!(requested > 1);
    let foreign = AllocationBudget::new(limit);
    let unrelated = foreign.try_reserve_bytes(1)?;
    state.kura().reset_canonical_query_reads_for_test();

    // A retry may report Resumed and Waiting in one poll. The private runtime
    // drops all tasks before the hold even if a probe fails or times out.
    let (probe, mut observations) = tokio::sync::mpsc::channel(2);
    bridge.replay_probe = Some(probe);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let (events, _) = tokio::sync::broadcast::channel(1);
        let shutdown = ShutdownSignal::new();
        let worker = bridge
            .start_event_worker(Arc::clone(&state), &events, shutdown.clone())?
            .ok_or_else(|| eyre!("missing push worker"))?;
        let task = worker.id();
        let waiting = |event: Option<WorkerReplay>, free: usize| {
            let Some(WorkerReplay::Waiting(
                id,
                height,
                AllocationRefusal::Capacity {
                    requested_bytes,
                    reserved_bytes,
                    limit_bytes,
                    release,
                },
            )) = event
            else {
                return Err(eyre!("expected the worker's own capacity refusal"));
            };
            ensure!(
                id == task
                    && height.get() == target
                    && requested_bytes == requested
                    && limit_bytes == limit
                    && reserved_bytes == limit - free
                    && pool.reserved_bytes() == reserved_bytes
                    && pool.is_source_of(&release)
                    && !foreign.is_source_of(&release)
                    && state.kura().canonical_query_reads_for_test() == counts,
                "worker changed its task, read, charge or original pool"
            );
            check_parked(&bridge)?;
            Ok(release)
        };
        let timeout = Duration::from_secs(90);
        let observed = tokio::time::timeout(timeout, async {
            let first = waiting(observations.recv().await, 0)?;
            let poll = |waiter: &mut ReleaseRegistration, token: &ReleaseWait| {
                waiter.poll_wait(token, &mut Context::from_waker(Waker::noop()))
            };
            ensure!(poll(&mut witness, &first).is_pending());
            drop(unrelated);
            tokio::task::yield_now().await;
            ensure!(
                poll(&mut witness, &first).is_pending()
                    && pool.reserved_bytes() == limit
                    && observations.is_empty()
                    && !worker.is_finished(),
                "foreign refund woke or funded the worker"
            );
            check_parked(&bridge)?;
            drop(held.try_partition_bytes(1)?);
            ensure!(poll(&mut witness, &first).is_ready());
            ensure!(
                matches!(observations.recv().await, Some(WorkerReplay::Resumed(id, height))
                    if id == task && height.get() == target),
                "original refund did not wake the same worker and target"
            );
            let next = waiting(observations.recv().await, 1)?;
            ensure!(poll(&mut witness, &next).is_pending());
            Ok::<(), eyre::Report>(())
        })
        .await;
        shutdown.send();
        let exit = tokio::time::timeout(timeout, worker).await??;
        observed??;
        ensure!(
            exit == crate::ToriiCriticalWorkerExit::StoppedByShutdown
                && observations.is_empty()
                && state.kura().canonical_query_reads_for_test() == counts,
            "worker reread the frame or did not stop on the second refusal"
        );
        Ok::<(), eyre::Report>(())
    })?;
    drop(runtime);
    drop(witness);
    drop(held);
    ensure!(
        pool.reserved_bytes() == baseline,
        "worker leaked pool charges"
    );
    check_parked(&bridge)
}
