impl TestRuntime {
    /// Scan once, let every transfer end, and complete what they stored.
    async fn tick(&mut self) -> Result<ProviderIngestTickOutcomeV1, ProviderIngestRuntimeErrorV1> {
        let running = AtomicBool::new(false);
        let position = (self.scan_after_order_id, self.scan_cursor);
        let started = self.tick_with_shutdown(&running).await;
        if self.transfers.running() == 0 {
            return started;
        }
        while self.transfers.next_end().await.is_some() {}
        let started = started?;
        (self.scan_after_order_id, self.scan_cursor) = position;
        let ended = self.tick_with_source_budget(&running, 0).await?;
        // Both scans see the same rows, and only one of them does each piece of work.
        Ok(ProviderIngestTickOutcomeV1 {
            rows_scanned: started.rows_scanned.max(ended.rows_scanned),
            rows_failed: started.rows_failed.max(ended.rows_failed),
            rows_deferred: started.rows_deferred.max(ended.rows_deferred),
            jobs_inserted: started.jobs_inserted + ended.jobs_inserted,
            jobs_finalized: started.jobs_finalized.max(ended.jobs_finalized),
            jobs_cancelled: started.jobs_cancelled.max(ended.jobs_cancelled),
            source_jobs_claimed: started.source_jobs_claimed + ended.source_jobs_claimed,
            manifests_stored: started.manifests_stored + ended.manifests_stored,
            completions_signed: started.completions_signed + ended.completions_signed,
            completion_submissions: started.completion_submissions + ended.completion_submissions,
        })
    }
}
fn job_of(row: &ProviderIngestFinalizedAssignmentV1) -> [u8; 32] {
    validate_assignment(row, cursor(8), LOCAL_PROVIDER)
        .unwrap()
        .authorization
        .job_id()
}
/// A remote runtime whose fetches wait for `release`, with one row per order seed.
fn blocked_runtime(
    seeds: &[u8],
) -> (
    TestRuntime,
    Arc<TestLedger>,
    Arc<TestFetch>,
    Vec<ProviderIngestFinalizedAssignmentV1>,
) {
    let rows: Vec<_> = seeds.iter().map(|seed| fixture_row(*seed)).collect();
    let (runtime, ledger, fetch, _) = test_runtime(
        rows[0].clone(),
        false,
        Ok(vec![0xA5]),
        0,
        ProviderIngestIngressDispositionV1::Submitted,
        false,
    );
    ledger.page.lock().unwrap().rows.clone_from(&rows);
    fetch.block.store(true, Ordering::SeqCst);
    (runtime, ledger, fetch, rows)
}
/// Await `event`, or fail the test. The clock is paused, so this takes no real time.
async fn soon<T>(event: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(60), event)
        .await
        .expect("the transfer moves on")
}
#[tokio::test(start_paused = true)]
async fn one_slow_transfer_does_not_hold_up_another_assignment() {
    let running = AtomicBool::new(false);
    let (mut runtime, ledger, fetch, rows) = blocked_runtime(&[0x10]);
    let slow = job_of(&rows[0]);
    let outcome = runtime.tick_with_shutdown(&running).await.unwrap();
    assert_eq!(outcome.source_jobs_claimed, 1);
    soon(fetch.entered.notified()).await;

    // A new assignment arrives while the first payload is still on its way.
    let newcomer = fixture_row(0x20);
    ledger.page.lock().unwrap().rows.push(newcomer.clone());
    fetch.block.store(false, Ordering::SeqCst);
    let outcome = runtime.tick_with_shutdown(&running).await.unwrap();
    assert_eq!((outcome.source_jobs_claimed, outcome.jobs_inserted), (1, 1));
    soon(runtime.payload_stored()).await;
    let outcome = runtime.tick_with_shutdown(&running).await.unwrap();
    assert_eq!(outcome.manifests_stored, 1);
    assert_eq!(
        outcome.source_jobs_claimed, 0,
        "the first transfer keeps its claim"
    );
    assert!(matches!(
        runtime.outbox.status(job_of(&newcomer)).unwrap().state,
        ProviderIngestDeliveryStateV1::LocalStored { .. }
    ));
    assert!(matches!(
        runtime.outbox.status(slow).unwrap().state,
        ProviderIngestDeliveryStateV1::SourceClaimed {
            generation: 1,
            attempts: 0,
            ..
        }
    ));

    fetch.release.notify_one();
    let outcome = runtime.finish_transfers().await.unwrap();
    assert_eq!(outcome.manifests_stored, 1);
    assert_eq!(fetch.calls.load(Ordering::SeqCst), 2);
}
#[tokio::test(start_paused = true)]
async fn running_transfers_stay_within_the_configured_number() {
    let running = AtomicBool::new(false);
    let (mut runtime, _, fetch, rows) = blocked_runtime(&[0x10, 0x20, 0x30, 0x40]);
    runtime.policy.max_source_jobs_per_tick = 2;
    for claimed in [2, 0, 0] {
        let outcome = runtime.tick_with_shutdown(&running).await.unwrap();
        assert_eq!(outcome.source_jobs_claimed, claimed);
        assert_eq!(runtime.transfers.running(), 2);
        tokio::task::yield_now().await;
    }
    assert!(matches!(
        runtime.outbox.status(job_of(&rows[2])).unwrap().state,
        ProviderIngestDeliveryStateV1::PendingSource { attempts: 0 }
    ));
    fetch.block.store(false, Ordering::SeqCst);
    fetch.release.notify_waiters();
    let outcome = runtime.finish_transfers().await.unwrap();
    assert_eq!(outcome.manifests_stored, 2);
    let outcome = runtime.tick_with_shutdown(&running).await.unwrap();
    assert_eq!(outcome.source_jobs_claimed, 2);
}
/// A second order for the manifest of `row`.
fn another_order(
    row: &ProviderIngestFinalizedAssignmentV1,
    order_seed: u8,
) -> ProviderIngestFinalizedAssignmentV1 {
    let mut other = row.clone();
    let mut body = decode_from_bytes_with_limits::<ReplicationOrderV1>(
        &row.order.canonical_order,
        REPLICATION_ORDER_DECODE_LIMITS_V1,
    )
    .unwrap();
    body.order_id = [order_seed; 32];
    other.order.order_id = ReplicationOrderId::new(body.order_id);
    other.order.canonical_order = norito::encode_canonical(&body).unwrap();
    other
}
#[tokio::test(start_paused = true)]
async fn two_orders_for_one_manifest_share_one_transfer() {
    let running = AtomicBool::new(false);
    let (mut runtime, ledger, fetch, rows) = blocked_runtime(&[0x10]);
    let second = another_order(&rows[0], 0x20);
    let job = job_of(&second);
    assert_ne!(job, job_of(&rows[0]));
    ledger.page.lock().unwrap().rows.push(second);
    // Far more scans than the retry budget has attempts.
    for claimed in [1, 0, 0, 0, 0, 0, 0] {
        let outcome = runtime.tick_with_shutdown(&running).await.unwrap();
        assert_eq!(outcome.source_jobs_claimed, claimed);
        assert_eq!(outcome.rows_failed, 0);
        assert_eq!(runtime.transfers.running(), 1);
        assert_eq!(
            runtime.outbox.status(job).unwrap().state,
            ProviderIngestDeliveryStateV1::PendingSource { attempts: 0 }
        );
        tokio::task::yield_now().await;
    }
    fetch.release.notify_one();
    soon(runtime.payload_stored()).await;
    runtime.storage.existing.store(true, Ordering::SeqCst);
    // The second order takes the stored payload and fetches nothing.
    let outcome = runtime.tick_with_shutdown(&running).await.unwrap();
    assert_eq!(outcome.source_jobs_claimed, 1);
    let outcome = runtime.finish_transfers().await.unwrap();
    assert_eq!((outcome.manifests_stored, outcome.rows_failed), (1, 0));
    assert_eq!(fetch.calls.load(Ordering::SeqCst), 1);
    assert!(matches!(
        runtime.outbox.status(job).unwrap().state,
        ProviderIngestDeliveryStateV1::LocalStored { .. }
    ));
}
#[tokio::test(start_paused = true)]
async fn a_source_that_never_answers_does_not_use_up_the_retry_budget() {
    let (mut runtime, _, fetch, rows) = blocked_runtime(&[0x10]);
    let limit = usize::try_from(runtime.outbox.policy().max_attempts).unwrap();
    for attempt in 1..=limit + 2 {
        let outcome = runtime.tick().await.expect("silent source");
        assert_eq!(outcome.rows_failed, 0);
        assert_eq!(fetch.calls.load(Ordering::SeqCst), attempt);
        let ProviderIngestDeliveryStateV1::RetryScheduled {
            attempts: 0,
            next_attempt_at_ms,
            failure_class: ProviderIngestFailureClassV1::SourceUnavailable,
        } = runtime.outbox.status(job_of(&rows[0])).unwrap().state
        else {
            panic!("a silent source must wait without a charge");
        };
        let waited = next_attempt_at_ms - runtime.clock.now_ms();
        runtime.clock.base_ms.fetch_add(waited, Ordering::SeqCst);
    }
}
#[tokio::test(start_paused = true)]
async fn a_transfer_that_ended_between_scans_frees_its_place_at_once() {
    let running = AtomicBool::new(false);
    let (mut runtime, _, fetch, _) = blocked_runtime(&[0x10, 0x20]);
    runtime.policy.max_source_jobs_per_tick = 1;
    fetch.block.store(false, Ordering::SeqCst);
    let outcome = runtime.tick_with_shutdown(&running).await.unwrap();
    assert_eq!(outcome.source_jobs_claimed, 1);
    // Nobody waits for the first transfer. It ends on its own.
    tokio::time::sleep(Duration::from_millis(1)).await;
    let outcome = runtime.tick_with_shutdown(&running).await.unwrap();
    assert_eq!(
        (outcome.manifests_stored, outcome.source_jobs_claimed),
        (1, 1)
    );
}
#[tokio::test(start_paused = true)]
async fn orders_that_keep_failing_do_not_keep_later_orders_out() {
    let (mut runtime, _, fetch, rows) = blocked_runtime(&[0x10, 0x20, 0x30]);
    runtime.policy.max_source_jobs_per_tick = 1;
    fetch.block.store(false, Ordering::SeqCst);
    *fetch.result.lock().unwrap() = Err(ProviderIngestSourceFetchErrorV1::Unavailable);
    // Every order is due at every scan, and there is room for one transfer.
    let mut claimed = Vec::new();
    for _ in 0..6 {
        let outcome = runtime.tick().await.unwrap();
        claimed.push(outcome.source_jobs_claimed);
        runtime.clock.base_ms.fetch_add(1_000_000, Ordering::SeqCst);
    }
    assert_eq!(claimed, [1; 6]);
    assert_eq!(fetch.calls.load(Ordering::SeqCst), 6);
    for row in &rows {
        let claim = runtime
            .outbox
            .claim_source(
                job_of(row),
                ProviderIngestClaimOwnerV1::new([0xDD; 32]).unwrap(),
                runtime.clock.now_ms(),
                cursor(8),
            )
            .unwrap();
        assert!(claim.generation() > 1, "every order had a turn");
    }
}
#[tokio::test(start_paused = true)]
async fn an_order_cancelled_during_its_transfer_ends_without_a_second_writer() {
    let running = AtomicBool::new(false);
    // Order 0x3E spends 300 ms in its storage write.
    let (mut runtime, ledger, fetch, rows) = blocked_runtime(&[0x3E]);
    fetch.block.store(false, Ordering::SeqCst);
    runtime.tick_with_shutdown(&running).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    {
        let mut page = ledger.page.lock().unwrap();
        page.rows[0].pin.manifest.retire(8, None);
        page.rows[0].order.status = ReplicationOrderStatus::Cancelled(8);
    }
    let outcome = runtime.tick_with_shutdown(&running).await.unwrap();
    assert_eq!(outcome.jobs_cancelled, 1);
    // The renewal fails at once, but the write is awaited until it ends.
    tokio::time::sleep(Duration::from_millis(50)).await;
    runtime.tick_with_shutdown(&running).await.unwrap();
    assert_eq!(runtime.transfers.running(), 1);
    let outcome = runtime.finish_transfers().await.unwrap();
    assert_eq!((outcome.manifests_stored, outcome.rows_failed), (0, 0));
    assert!(matches!(
        runtime.outbox.status(job_of(&rows[0])).unwrap().state,
        ProviderIngestDeliveryStateV1::Cancelled {
            reason: ProviderIngestCancellationReasonV1::ManifestRetired,
            ..
        }
    ));
}
#[tokio::test(start_paused = true)]
async fn an_expired_claim_is_not_taken_again_while_its_transfer_runs() {
    let running = AtomicBool::new(false);
    let (mut runtime, _, fetch, rows) = blocked_runtime(&[0x3E]);
    fetch.block.store(false, Ordering::SeqCst);
    runtime.tick_with_shutdown(&running).await.unwrap();
    tokio::time::sleep(Duration::from_millis(7)).await;
    runtime
        .clock
        .base_ms
        .fetch_add(outbox_policy().source_lease_ttl_ms, Ordering::SeqCst);
    let outcome = runtime.tick_with_shutdown(&running).await.unwrap();
    assert_eq!(outcome.source_jobs_claimed, 0);
    assert_eq!(fetch.calls.load(Ordering::SeqCst), 1);
    let outcome = runtime.finish_transfers().await.unwrap();
    assert_eq!(outcome.manifests_stored, 0);
    let outcome = runtime.tick_with_shutdown(&running).await.unwrap();
    assert_eq!(outcome.source_jobs_claimed, 1);
    assert_eq!(
        runtime.outbox.status(job_of(&rows[0])).unwrap().state,
        ProviderIngestDeliveryStateV1::SourceClaimed {
            attempts: 1,
            generation: 2,
            lease_expires_at_ms: runtime.clock.now_ms() + outbox_policy().source_lease_ttl_ms,
        }
    );
}
#[tokio::test(start_paused = true)]
async fn a_cancelled_wait_for_a_payload_keeps_its_result() {
    let running = AtomicBool::new(false);
    let (mut runtime, _, fetch, _) = blocked_runtime(&[0x10]);
    // Nothing runs yet, so there is nothing to wait for.
    tokio::time::timeout(Duration::from_millis(1), runtime.payload_stored())
        .await
        .expect_err("no transfer can store a payload");
    runtime.tick_with_shutdown(&running).await.unwrap();
    tokio::time::timeout(Duration::from_millis(1), runtime.payload_stored())
        .await
        .expect_err("the transfer is still blocked");
    fetch.release.notify_one();
    soon(runtime.payload_stored()).await;
    let outcome = runtime.tick_with_shutdown(&running).await.unwrap();
    assert_eq!(outcome.manifests_stored, 1);
    assert_eq!(outcome.completions_signed, 1);
}
#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn a_failed_renewal_keeps_a_claim_whose_lease_still_runs() {
    use std::os::unix::fs::PermissionsExt as _;
    let policy = (outbox_policy(), runtime_policy());
    assert_eq!(policy.0.source_lease_ttl_ms, 20);
    assert_eq!(policy.1.source_lease_renew_interval_ms, 5);
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let (state, away) = (root.join("state"), root.join("away"));
    std::fs::create_dir(&state).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    let running = AtomicBool::new(false);
    let (mut runtime, _, fetch, rows) = blocked_runtime(&[0x10]);
    runtime.outbox = ProviderIngestOutbox::open(state.join("outbox"), policy.0).unwrap();
    runtime.tick_with_shutdown(&running).await.unwrap();
    soon(fetch.entered.notified()).await;

    // Two renewals cannot be written. The claim outlives them, and the next one succeeds.
    std::fs::rename(&state, &away).unwrap();
    tokio::time::sleep(Duration::from_millis(12)).await;
    std::fs::rename(&away, &state).unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    fetch.release.notify_one();
    soon(runtime.payload_stored()).await;
    assert!(matches!(
        runtime.outbox.status(job_of(&rows[0])).unwrap().state,
        ProviderIngestDeliveryStateV1::LocalStored { .. }
    ));

    // A lease that ran out in the meantime is lost.
    let (mut runtime, _, fetch, rows) = blocked_runtime(&[0x20]);
    runtime.outbox = ProviderIngestOutbox::open(state.join("second"), policy.0).unwrap();
    runtime.tick_with_shutdown(&running).await.unwrap();
    soon(fetch.entered.notified()).await;
    std::fs::rename(&state, &away).unwrap();
    tokio::time::sleep(Duration::from_millis(27)).await;
    std::fs::rename(&away, &state).unwrap();
    fetch.release.notify_one();
    let outcome = runtime.finish_transfers().await.unwrap();
    assert_eq!(outcome.manifests_stored, 0);
    assert!(matches!(
        runtime.outbox.status(job_of(&rows[0])).unwrap().state,
        ProviderIngestDeliveryStateV1::SourceClaimed { generation: 1, .. }
    ));
}
#[tokio::test(start_paused = true)]
async fn a_full_disk_waits_without_using_up_the_retry_budget() {
    // Storage answers that it has no room for this order.
    let (mut runtime, _, fetch, ingress) = test_runtime(
        fixture_row(0x48),
        false,
        Ok(vec![0xA5]),
        0,
        ProviderIngestIngressDispositionV1::Submitted,
        false,
    );
    let limit = usize::try_from(runtime.outbox.policy().max_attempts).unwrap();
    for attempt in 1..=limit + 2 {
        let outcome = runtime.tick().await.expect("no room");
        assert_eq!(outcome.rows_failed, 0);
        assert_eq!(fetch.calls.load(Ordering::SeqCst), attempt);
        let ProviderIngestDeliveryStateV1::RetryScheduled {
            attempts: 0,
            next_attempt_at_ms,
            failure_class: ProviderIngestFailureClassV1::StorageFull,
        } = runtime.outbox.status(ingress.job_id).unwrap().state
        else {
            panic!("a full disk must wait without a charge");
        };
        runtime
            .clock
            .base_ms
            .store(next_attempt_at_ms, Ordering::SeqCst);
    }
}
#[tokio::test(start_paused = true)]
async fn storage_that_answers_for_another_payload_ends_the_job() {
    // Order 0x49 is stored under another identity, order 0x4A under none.
    for order in [0x49, 0x4A] {
        let (mut runtime, _, _, ingress) = test_runtime(
            fixture_row(order),
            false,
            Ok(vec![0xA5]),
            0,
            ProviderIngestIngressDispositionV1::Submitted,
            false,
        );
        let outcome = runtime.tick().await.expect("the scan itself is sound");
        assert_eq!((outcome.rows_failed, outcome.manifests_stored), (1, 0));
        assert!(matches!(
            runtime.outbox.status(ingress.job_id).unwrap().state,
            ProviderIngestDeliveryStateV1::DeadLetter {
                reason: ProviderIngestDeadLetterReasonV1::StorageRejected,
                last_failure_class: ProviderIngestFailureClassV1::StorageRejected,
                ..
            }
        ));
    }
}
