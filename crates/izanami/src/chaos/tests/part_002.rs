async fn target_block_test_network(seed: u64) -> Result<Option<Network>> {
    if !allow_net_for_tests() {
        return Ok(None);
    }
    crate::config::init_tracing_with_filter("warn");
    init_instruction_registry();
    let config = ChaosConfig {
        duration: Duration::from_secs(4),
        pipeline_time: Some(Duration::from_millis(250)),
        fault_interval: Duration::from_secs(5)..=Duration::from_secs(5),
        ..stable_chaos_config(2, seed, None)
    };
    start_network_for_test(prepared_network_builder(&config)?).await
}

#[test]
fn endpoint_pool_queue_timeout_sticky_cooldown_clears_on_success_when_all_endpoints_unhealthy() {
    let (pool, _) = endpoint_health_pool_with_config(
        &["http://127.0.0.1:41"],
        1,
        1,
        Duration::from_secs(5),
        Duration::from_millis(500),
    );
    let start = Instant::now();
    let first: Result<()> = pool.run_with_failover_at("submit", start, |_idx, _| {
        Err(eyre!("transaction queued for too long"))
    });
    assert!(first.is_err(), "first queue-timeout should fail");
    let state_after_failure = pool.endpoint_state(0);
    let cooldown_until = state_after_failure
        .unhealthy_until
        .expect("queue-timeout should set cooldown");
    assert!(
        cooldown_until > start,
        "cooldown should extend beyond initial failure timestamp"
    );

    let early = start + Duration::from_secs(1);
    let second: Result<&'static str> =
        pool.run_with_failover_at("submit", early, |_idx, _| Ok("ok"));
    assert_eq!(
        second.expect("early probe success should still complete request"),
        "ok"
    );
    let state_after_early_success = pool.endpoint_state(0);
    assert!(
        state_after_early_success.unhealthy_until.is_none(),
        "successful probe should immediately clear sticky cooldown when all endpoints were unhealthy"
    );

    let after_expiry = cooldown_until + Duration::from_millis(1);
    let third: Result<&'static str> =
        pool.run_with_failover_at("submit", after_expiry, |_idx, _| Ok("ok"));
    assert_eq!(
        third.expect("endpoint should recover after sticky cooldown expiry"),
        "ok"
    );
    assert!(
        pool.endpoint_state(0).unhealthy_until.is_none(),
        "sticky queue-timeout cooldown should clear after expiry"
    );
}

#[test]
fn endpoint_pool_queue_timeout_cooldown_uses_configured_unhealthy_cooldown() {
    let (pool, _) = endpoint_health_pool_with_config(
        &["http://127.0.0.1:51"],
        1,
        1,
        Duration::from_secs(1),
        Duration::from_millis(500),
    );
    let start = Instant::now();
    let result: Result<()> = pool.run_with_failover_at("submit", start, |_idx, _| {
        Err(eyre!("transaction queued for too long"))
    });
    assert!(result.is_err(), "queue-timeout failure should bubble up");
    let state = pool.endpoint_state(0);
    let unhealthy_until = state
        .unhealthy_until
        .expect("queue-timeout failure should set unhealthy cooldown");
    assert!(
        unhealthy_until.saturating_duration_since(start) >= Duration::from_secs(1),
        "queue-timeout cooldown should respect configured unhealthy cooldown"
    );
    assert!(
        unhealthy_until.saturating_duration_since(start) < Duration::from_secs(2),
        "queue-timeout cooldown should not be stretched to status-timeout floor"
    );
}

#[test]
fn seeded_rng_honors_same_and_different_seed_cases() {
    for (seed_a, seed_b, same) in [(777, 777, true), (1, 2, false)] {
        let mut rng_a = seeded_rng_from_seed(Some(seed_a)).expect("seeded RNG A");
        let mut rng_b = seeded_rng_from_seed(Some(seed_b)).expect("seeded RNG B");
        let sample_a: [u64; 3] = [rng_a.next_u64(), rng_a.next_u64(), rng_a.next_u64()];
        let sample_b: [u64; 3] = [rng_b.next_u64(), rng_b.next_u64(), rng_b.next_u64()];
        if same {
            assert_eq!(
                sample_a, sample_b,
                "identical seeds must yield same sequence"
            );
        } else {
            assert_ne!(
                sample_a, sample_b,
                "different seeds should produce different sequences"
            );
        }
    }
}

#[test]
fn progress_state_tracks_stalls() {
    let start = Instant::now();
    let mut state = ProgressState::new(start);
    assert!(!state.stalled(start, Duration::from_secs(5)));
    assert!(state.update(start, 0).is_none());
    assert!(!state.stalled(start + Duration::from_secs(2), Duration::from_secs(5)));
    assert!(state.update(start + Duration::from_secs(3), 2).is_some());
    assert!(!state.stalled(start + Duration::from_secs(6), Duration::from_secs(5)));
    assert!(state.stalled(start + Duration::from_secs(9), Duration::from_secs(5)));
}

#[test]
fn divergence_state_trips_after_sustained_window() {
    let start = Instant::now();
    let mut state = HeightDivergenceState::new();
    let threshold = 2;
    let window = Duration::from_secs(30);

    assert!(state.observe(start, 3, threshold));
    assert!(!state.violated(start + Duration::from_secs(29), window));
    assert!(state.violated(start + Duration::from_secs(30), window));
}

#[test]
fn divergence_state_resets_when_converged() {
    let start = Instant::now();
    let mut state = HeightDivergenceState::new();
    let threshold = 2;
    let window = Duration::from_secs(30);

    assert!(state.observe(start, 4, threshold));
    assert!(!state.observe(start + Duration::from_secs(10), 1, threshold));
    assert!(!state.violated(start + Duration::from_secs(40), window));
    assert!(
        state.observe(start + Duration::from_secs(41), 5, threshold),
        "fresh divergence window should start after convergence reset"
    );
    assert!(!state.violated(start + Duration::from_secs(60), window));
    assert!(state.violated(start + Duration::from_secs(71), window));
}

#[test]
fn tolerated_peer_failures_matches_bft_window() {
    assert_eq!(tolerated_peer_failures(0), 0);
    assert_eq!(tolerated_peer_failures(1), 0);
    assert_eq!(tolerated_peer_failures(3), 0);
    assert_eq!(tolerated_peer_failures(4), 1);
    assert_eq!(tolerated_peer_failures(7), 2);
}

#[test]
fn effective_tolerated_peer_failures_honors_configured_fault_budget() {
    assert_eq!(effective_tolerated_peer_failures(4, 0), 0);
    assert_eq!(effective_tolerated_peer_failures(4, 1), 1);
    assert_eq!(
        effective_tolerated_peer_failures(7, 1),
        1,
        "strict guard should only tolerate the configured injected-fault budget"
    );
    assert_eq!(
        effective_tolerated_peer_failures(7, 5),
        2,
        "configured budget must still remain bounded by protocol tolerance"
    );
}

#[test]
fn quorum_min_height_respects_effective_tolerance() {
    assert_eq!(quorum_min_height_from_samples(vec![], 0), 0);
    assert_eq!(
        quorum_min_height_from_samples(vec![246, 316, 316, 316], 0),
        246,
        "healthy runs should fail-open on no unexpected stragglers"
    );
    assert_eq!(
        quorum_min_height_from_samples(vec![246, 316, 316, 316], 1),
        316
    );
    assert_eq!(
        quorum_min_height_from_samples(vec![0, 0, 316, 316], 1),
        0,
        "two failed peers should not be hidden for a 4-peer run"
    );
    assert_eq!(quorum_min_height_from_samples(vec![9, 10, 11], 0), 9);
}

#[test]
fn strict_divergence_reference_height_trims_only_effectively_tolerated_outliers() {
    assert_eq!(
        strict_divergence_reference_height_from_samples(vec![], 0),
        0
    );
    assert_eq!(
        strict_divergence_reference_height_from_samples(vec![120, 149, 149, 149], 1),
        149,
        "single lagging outlier should not lower the strict divergence reference"
    );
    assert_eq!(
        strict_divergence_reference_height_from_samples(vec![120, 149, 149, 149], 0),
        149,
        "zero tolerated failures should anchor the strict reference on the highest healthy sample"
    );
    assert_eq!(
        strict_divergence_reference_height_from_samples(vec![120, 121, 149, 149], 1),
        149,
        "two lagging peers should keep the strict reference on the healthy quorum side"
    );
    assert_eq!(
        strict_divergence_reference_height_from_samples(vec![120, 120, 120, 149], 1),
        120,
        "single leading outlier should not raise the strict divergence reference"
    );
}

#[test]
fn strict_divergence_lagging_peer_count_respects_threshold() {
    let strict_reference = 149_u64;
    assert_eq!(
        strict_divergence_lagging_peer_count(&[141, 149, 149, 149], strict_reference, 16),
        0,
        "lag below threshold should not count as strict divergence"
    );
    assert_eq!(
        strict_divergence_lagging_peer_count(&[141, 149, 149, 149], strict_reference, 2),
        1,
        "lag above threshold should be counted"
    );
}

#[test]
fn strict_divergence_guard_requires_more_than_tolerated_outliers() {
    let heights_one_outlier = vec![120_u64, 149, 149, 149];
    let strict_reference_one =
        strict_divergence_reference_height_from_samples(heights_one_outlier.clone(), 1);
    let lagging_one =
        strict_divergence_lagging_peer_count(&heights_one_outlier, strict_reference_one, 16);
    assert_eq!(lagging_one, 1);
    assert!(
        lagging_one <= tolerated_peer_failures(heights_one_outlier.len()),
        "a single outlier in a 4-peer run should stay within tolerated failures"
    );

    let heights_two_outliers = vec![120_u64, 121, 149, 149];
    let strict_reference_two =
        strict_divergence_reference_height_from_samples(heights_two_outliers.clone(), 1);
    assert_eq!(
        strict_reference_two, 149,
        "strict reference should stay on the healthy quorum side for two lagging peers"
    );
    let lagging_two =
        strict_divergence_lagging_peer_count(&heights_two_outliers, strict_reference_two, 16);
    assert_eq!(lagging_two, 2);
    assert!(
        lagging_two > tolerated_peer_failures(heights_two_outliers.len()),
        "strict divergence guard should activate once outliers exceed tolerated failures"
    );
}

#[test]
fn strict_progress_timeout_enforcement_respects_bft_tolerance() {
    assert!(
        should_enforce_strict_progress_timeout(0, 1),
        "global stalls with no lagging peers must enforce strict-timeout failure"
    );
    assert!(
        !should_enforce_strict_progress_timeout(1, 1),
        "a tolerated single outlier should not force strict-timeout failure"
    );
    assert!(
        should_enforce_strict_progress_timeout(2, 1),
        "strict-timeout should be enforced once lagging peers exceed BFT tolerance"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn drain_ready_submissions_clears_completed_tasks() {
    let mut set = JoinSet::new();
    set.spawn(async {});
    set.spawn(async {});

    let deadline = Instant::now() + Duration::from_secs(1);
    while set.len() > 0 && Instant::now() < deadline {
        tokio::task::yield_now().await;
        drain_ready_submissions(&mut set);
    }
    assert_eq!(
        set.len(),
        0,
        "drain should clear completed submissions within timeout"
    );
}

#[test]
fn submission_backlog_limit_scales_from_max_inflight() {
    assert_eq!(
        submission_backlog_limit(8),
        8 * IZANAMI_SUBMISSION_BACKLOG_MULTIPLIER
    );
    assert_eq!(
        submission_backlog_limit(0),
        IZANAMI_SUBMISSION_BACKLOG_MULTIPLIER
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn submission_permit_scope_does_not_block_precheck_phase() {
    let semaphore = Arc::new(Semaphore::new(1));
    let saturated = semaphore
        .clone()
        .acquire_owned()
        .await
        .expect("must acquire permit");
    let precheck_started = Arc::new(Notify::new());
    let submit_started = Arc::new(Notify::new());

    let semaphore_for_task = Arc::clone(&semaphore);
    let precheck_for_task = Arc::clone(&precheck_started);
    let submit_for_task = Arc::clone(&submit_started);
    let task = tokio::spawn(async move {
        precheck_for_task.notify_one();
        let permit = semaphore_for_task
            .acquire_owned()
            .await
            .expect("submit stage should acquire permit once available");
        submit_for_task.notify_one();
        drop(permit);
    });

    timeout(Duration::from_millis(200), precheck_started.notified())
        .await
        .expect("precheck phase should proceed even when submit permits are saturated");
    assert!(
        timeout(Duration::from_millis(100), submit_started.notified())
            .await
            .is_err(),
        "submit stage should remain blocked while permits are saturated"
    );

    drop(saturated);
    timeout(Duration::from_secs(1), submit_started.notified())
        .await
        .expect("submit stage should proceed after permit release");
    task.await.expect("permit-scope task should finish");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wait_for_submission_capacity_enforces_backlog_bound() {
    let backlog_limit = submission_backlog_limit(1);
    let gate = Arc::new(Notify::new());
    let mut submissions = JoinSet::new();
    for _ in 0..backlog_limit {
        let gate = Arc::clone(&gate);
        submissions.spawn(async move {
            gate.notified().await;
        });
    }
    assert_eq!(submissions.len(), backlog_limit);

    let stop_notify = Notify::new();
    let deadline = Instant::now() + Duration::from_secs(2);
    {
        let wait_future =
            wait_for_submission_capacity(&mut submissions, backlog_limit, &stop_notify, deadline);
        tokio::pin!(wait_future);

        assert!(
            timeout(Duration::from_millis(100), &mut wait_future)
                .await
                .is_err(),
            "capacity wait should block while backlog remains saturated"
        );

        gate.notify_one();

        assert!(
            timeout(Duration::from_secs(1), &mut wait_future)
                .await
                .expect("capacity wait should complete after one task finishes"),
            "capacity wait should continue when stop/deadline are not reached"
        );
    }
    assert!(
        submissions.len() < backlog_limit,
        "draining one completed submission should reduce backlog below the cap"
    );

    let gate_for_new_submission = Arc::clone(&gate);
    submissions.spawn(async move {
        gate_for_new_submission.notified().await;
    });
    assert!(
        submissions.len() <= backlog_limit,
        "queued submissions should stay bounded by max_inflight * backlog multiplier"
    );

    submissions.abort_all();
    while let Some(result) = submissions.join_next().await {
        let _ = result;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wait_for_target_blocks_reaches_target() -> Result<()> {
    let Some(network) = target_block_test_network(9).await? else {
        return Ok(());
    };

    let run_control = RunControl::new(Instant::now() + Duration::from_secs(20));
    let progress = wait_for_target_blocks(
        network.peers(),
        2,
        0,
        Duration::from_millis(200),
        Duration::from_secs(5),
        None,
        &run_control,
        None,
        None,
        false,
        Instant::now(),
        Instant::now(),
    )
    .await?;
    assert!(progress.target_reached);
    network.shutdown().await;

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wait_for_target_blocks_soft_kpi_allows_duration_completion_without_target() -> Result<()> {
    let Some(network) = target_block_test_network(10).await? else {
        return Ok(());
    };

    let run_control = RunControl::new(Instant::now() + Duration::from_secs(3));
    let target_blocks = 10_000;
    let progress = wait_for_target_blocks(
        network.peers(),
        target_blocks,
        0,
        Duration::from_millis(200),
        Duration::from_secs(30),
        None,
        &run_control,
        None,
        None,
        true,
        Instant::now(),
        Instant::now(),
    )
    .await?;
    assert!(
        !progress.target_reached,
        "soft-KPI monitoring should complete duration without forcing a target hit"
    );
    assert!(
        progress.quorum_min_height < target_blocks,
        "expected unmet target for soft-KPI duration test"
    );
    network.shutdown().await;

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wait_for_target_blocks_soft_kpi_enforces_latency_gate_at_duration_end() -> Result<()> {
    let Some(network) = target_block_test_network(11).await? else {
        return Ok(());
    };

    let run_control = RunControl::new(Instant::now() + Duration::from_secs(3));
    let target_blocks = 10_000;
    let result = wait_for_target_blocks(
        network.peers(),
        target_blocks,
        0,
        Duration::from_millis(200),
        Duration::from_secs(30),
        Some(Duration::from_millis(1)),
        &run_control,
        None,
        None,
        true,
        Instant::now(),
        Instant::now(),
    )
    .await;
    network.shutdown().await;

    let err = result.expect_err(
        "soft-KPI runs should fail when the latency p95 gate is exceeded at duration end",
    );
    assert!(
        err.to_string().contains("p95 block interval")
            && err.to_string().contains("checkpoint duration_deadline"),
        "expected duration-end latency gate error, got: {err}"
    );

    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn wait_for_target_blocks_explicit_stop_is_error_even_in_soft_kpi_mode() {
    let run_control = RunControl::new(Instant::now() + Duration::from_secs(30));
    run_control.stop();
    let err = wait_for_target_blocks(
        &[],
        100,
        0,
        Duration::from_millis(5),
        Duration::from_secs(1),
        None,
        &run_control,
        None,
        None,
        true,
        Instant::now(),
        Instant::now(),
    )
    .await
    .expect_err("explicit stop must terminate target monitoring");
    assert!(
        err.to_string()
            .contains("izanami run stopped before target blocks reached"),
        "unexpected stop error: {err}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn allow_net_false_rejects_runner() {
    let config = ChaosConfig {
        allow_net: false,
        tps: 0.1,
        max_inflight: 1,
        ..stable_chaos_config(1, 5, None)
    };

    let err = IzanamiRunner::new(config)
        .await
        .err()
        .expect("runner must reject allow_net=false");
    assert!(
        err.to_string().contains("allow_net=false"),
        "error should mention allow_net guard: {err:?}"
    );
}

#[test]
fn ingress_clients_mark_submit_compatibility_without_capability_probe() {
    let state = Arc::new(StdMutex::new(DataModelCompatibility::Unchecked));

    mark_data_model_submit_compatible(&state);

    let cached = state.lock().expect("data model compatibility lock").clone();
    assert!(
        matches!(cached, DataModelCompatibility::SubmitCompatible),
        "Izanami hot-path clients should skip repeated /v1/node/capabilities probes"
    );
}

#[test]
fn fault_target_selection_is_deterministic() {
    let mut rng_a = StdRng::seed_from_u64(5);
    let mut rng_b = StdRng::seed_from_u64(5);

    let first = select_fault_targets(6, 2, &mut rng_a);
    let second = select_fault_targets(6, 2, &mut rng_b);

    assert_eq!(first, second, "same seed must yield same targets");
    assert_eq!(first.len(), 2);
}

#[test]
fn sumeragi_leader_targeting_detects_leader_isolation_profile() {
    let config = fault_targeting_config(
        None,
        1,
        true,
        false,
        None,
        "leader-isolation profile should parse",
    );

    assert!(
        uses_sumeragi_leader_fault_targeting(&config),
        "single-peer partition-only faults should follow Sumeragi leader telemetry"
    );
}

#[test]
fn sumeragi_leader_targeting_does_not_capture_packet_loss_profile() {
    let config = fault_targeting_config(
        Some(6),
        2,
        false,
        true,
        None,
        "packet-loss profile should parse",
    );

    assert!(
        !uses_sumeragi_leader_fault_targeting(&config),
        "multi-peer packet-loss runs must keep their configured fault target set"
    );
}

#[test]
fn sumeragi_leader_targeting_detects_packet_loss_leader_profile() {
    let config = fault_targeting_config(
        None,
        1,
        false,
        true,
        None,
        "leader packet-loss profile should parse",
    );

    assert!(
        uses_sumeragi_leader_fault_targeting(&config),
        "single-peer packet-loss faults should follow Sumeragi leader telemetry"
    );
}

#[test]
fn fault_config_uses_configured_packet_loss_percent() {
    let config = fault_targeting_config(
        None,
        1,
        false,
        true,
        Some(25),
        "packet-loss profile should parse",
    );

    let fault_config = fault_config_for(&config);

    assert_eq!(
        fault_config
            .network_packet_loss
            .expect("packet loss fault should be enabled")
            .percent,
        25..=25
    );
}

#[test]
fn parses_sumeragi_leader_index_from_status_payload() {
    let value = norito::json!({
        "leader_index": 3,
        "prf": {
            "height": 7,
            "view": 2,
            "epoch_seed": "abcd",
        },
    });

    assert_eq!(parse_sumeragi_leader_index(value), Some(3));
}

#[test]
fn fault_target_selection_diverges_with_different_seeds() {
    let mut rng_a = StdRng::seed_from_u64(11);
    let mut rng_b = StdRng::seed_from_u64(19);

    let first = select_fault_targets(8, 3, &mut rng_a);
    let second = select_fault_targets(8, 3, &mut rng_b);

    assert_eq!(first.len(), 3);
    assert_eq!(second.len(), 3);
    assert_ne!(
        first, second,
        "different seeds should produce different fault targets"
    );
}

#[test]
fn metrics_snapshot_accumulates_counts() {
    let metrics = Metrics::default();
    metrics.set_submitters(3);
    metrics.record_submit_plan_started();
    metrics.record_submit_plan_shutdown_skipped();
    metrics.record_submit_tasks_shutdown_aborted(2);
    metrics.record_submit_latency(Duration::from_millis(10));
    metrics.record_submit_latency(Duration::from_millis(20));
    metrics.record_submit_latency(Duration::from_millis(30));
    metrics.configure_prebuilt_tx_buffer(128, 4);
    metrics.record_prebuilt_tx_built();
    metrics.record_prebuilt_tx_used();
    metrics.record_prebuilt_tx_fallback();
    metrics.record_prebuilt_tx_skipped();
    metrics.record_prebuilt_tx_build_failure();
    metrics.record_ingress_accepted();
    metrics.record_blocking_applied_success();
    metrics.record_confirmation_audit_sampled();
    metrics.record_confirmation_audit_applied();
    metrics.record_confirmation_audit_rejected();
    metrics.record_confirmation_audit_expired();
    metrics.record_confirmation_audit_failed();
    metrics.record_confirmation_audit_budget_skipped();
    metrics.record_confirmation_audit_queue_dropped();
    metrics.record_confirmation_audit_shutdown_noise();
    metrics.record_backlog_spawn();
    metrics.record_inflight_acquired();
    metrics.record_success();
    metrics.record_success();
    metrics.record_failure();
    metrics.record_expected_failure();
    metrics.record_unexpected_success();
    metrics.record_inflight_released();
    metrics.record_backlog_complete();

    let snapshot = metrics.snapshot();
    assert_eq!(snapshot.offered, 1);
    assert_eq!(snapshot.submit_plans_started, 1);
    assert_eq!(snapshot.submit_plans_shutdown_skipped, 1);
    assert_eq!(snapshot.submit_tasks_shutdown_aborted, 2);
    assert_eq!(snapshot.submit_latency_samples, 3);
    assert_eq!(snapshot.submit_latency_p50_ms, 20);
    assert_eq!(snapshot.submit_latency_p95_ms, 30);
    assert_eq!(snapshot.submit_latency_p99_ms, 30);
    assert_eq!(snapshot.submit_latency_max_ms, 30);
    assert_eq!(snapshot.prebuilt_tx_buffer_capacity, 128);
    assert_eq!(snapshot.prebuilt_tx_workers, 4);
    assert_eq!(snapshot.prebuilt_tx_built, 1);
    assert_eq!(snapshot.prebuilt_tx_used, 1);
    assert_eq!(snapshot.prebuilt_tx_fallback, 1);
    assert_eq!(snapshot.prebuilt_tx_skipped, 1);
    assert_eq!(snapshot.prebuilt_tx_build_failures, 1);
    assert_eq!(snapshot.ingress_accepted, 1);
    assert_eq!(snapshot.blocking_applied_success, 1);
    assert_eq!(snapshot.confirmation_sampled, 1);
    assert_eq!(snapshot.confirmation_applied, 1);
    assert_eq!(snapshot.confirmation_rejected, 1);
    assert_eq!(snapshot.confirmation_expired, 1);
    assert_eq!(snapshot.confirmation_failed, 1);
    assert_eq!(snapshot.confirmation_budget_skipped, 1);
    assert_eq!(snapshot.confirmation_queue_dropped, 1);
    assert_eq!(snapshot.confirmation_shutdown_noise, 1);
    assert_eq!(snapshot.successes, 2);
    assert_eq!(snapshot.failures, 1);
    assert_eq!(snapshot.expected_failures, 1);
    assert_eq!(snapshot.unexpected_successes, 1);
    assert_eq!(snapshot.inflight_current, 0);
    assert_eq!(snapshot.inflight_peak, 1);
    assert_eq!(snapshot.backlog_depth, 0);
    assert_eq!(snapshot.backlog_peak, 1);
    assert_eq!(snapshot.submitters, 3);
}

#[test]
fn sumeragi_status_digest_tracks_v2_progress_and_lane_local_execution() {
    let start_json = norito::json!({
        "protocol_version": 4,
        "height": 10,
        "view": 1,
        "phase": "Prepare",
        "leader": 0,
        "locked_prepare_qc": null,
        "highest_prepare_qc": null,
        "last_timeout_certificate": null,
        "body_state": "Validated",
        "pending_persistence_id": null,
        "last_committed_height": 9
    });
    let end_json = norito::json!({
        "protocol_version": 4,
        "height": 13,
        "view": 4,
        "phase": "Commit",
        "leader": 3,
        "locked_prepare_qc": {"height": 13},
        "highest_prepare_qc": {"height": 13},
        "last_timeout_certificate": {"height": 13},
        "body_state": "PendingApply",
        "pending_persistence_id": 7,
        "last_committed_height": 12,
        "pipeline_execution": {
            "tx_vertices_total": 3,
            "tx_edges_total": 2,
            "overlay_count_total": 4,
            "overlay_instr_total": 5,
            "overlay_bytes_total": 4096,
            "rbc_chunks_total": 3,
            "rbc_bytes_total": 3072,
            "detached_prepared_total": 7,
            "detached_merged_total": 6,
            "detached_fallback_total": 1,
            "quarantine_executed_total": 2
        }
    });

    let start = SumeragiStatusDigest::from_json(&start_json);
    let mut end = SumeragiStatusDigest::from_json(&end_json);
    end.apply_json_extras(&end_json);
    let delta = end.delta_from(start);

    assert_eq!(delta.protocol_version, 4);
    assert_eq!(delta.persisted_height, 13);
    assert_eq!(delta.persisted_view, 4);
    assert_eq!(delta.leader, 3);
    assert_eq!(delta.phase, "Commit");
    assert_eq!(delta.body_state, "PendingApply");
    assert!(delta.pending_persistence);
    assert!(delta.has_locked_prepare_qc);
    assert!(delta.has_highest_prepare_qc);
    assert!(delta.has_last_timeout_certificate);
    assert_eq!(delta.last_committed_height, 12);
    assert_eq!(delta.committed_height_advance, 3);
    assert_eq!(delta.lane_rbc_chunks_total, 3);
    assert_eq!(delta.lane_rbc_bytes_total, 3_072);
    assert_eq!(delta.detached_merged_total, 6);
}

#[test]
fn diagnostic_copy_preserves_logs_configs_and_genesis_payloads() -> Result<()> {
    let unique = format!(
        "izanami-diagnostic-copy-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time should be after epoch")
            .as_nanos()
    );
    let source = env::temp_dir().join(&unique).join("source");
    let destination = env::temp_dir().join(&unique).join("destination");
    let peer_dir = source.join("peer-0");
    let storage_dir = peer_dir.join("storage");
    fs::create_dir_all(&storage_dir)?;
    fs::write(peer_dir.join("run-1-stdout.log"), b"stdout")?;
    fs::write(peer_dir.join("run-1-stderr.log"), b"stderr")?;
    fs::write(peer_dir.join("run-1-config.toml"), b"extends = []")?;
    fs::write(peer_dir.join("run-1-genesis.nrt"), b"genesis")?;
    fs::write(storage_dir.join("large-store.log"), b"skip")?;

    copy_selected_diagnostic_files(&source, &source, &destination)?;

    assert!(destination.join("peer-0/run-1-stdout.log").exists());
    assert!(destination.join("peer-0/run-1-stderr.log").exists());
    assert!(destination.join("peer-0/run-1-config.toml").exists());
    assert!(destination.join("peer-0/run-1-genesis.nrt").exists());
    assert!(!destination.join("peer-0/storage/large-store.log").exists());
    fs::remove_dir_all(env::temp_dir().join(unique))?;
    Ok(())
}

#[test]
fn latency_summary_uses_ceil_rank_percentiles() {
    let summary = LatencySummary::from_samples(&[100, 10, 20, 30, 40, 50, 60, 70, 80, 90]);

    assert_eq!(summary.samples, 10);
    assert_eq!(summary.p50_ms, 50);
    assert_eq!(summary.p95_ms, 100);
    assert_eq!(summary.p99_ms, 100);
    assert_eq!(summary.max_ms, 100);
}

#[test]
fn throughput_confirmation_sampling_is_deterministic_for_seed() {
    let hash = [0x5Au8; 32];
    let first = throughput_confirmation_sample_bucket(&hash, 7);
    let second = throughput_confirmation_sample_bucket(&hash, 7);
    assert_eq!(
        first, second,
        "same seed must produce the same sample bucket"
    );
    assert!(
        first < 100,
        "sample bucket must stay within the fixed percentage range"
    );
}

#[test]
fn confirmation_audit_scheduler_skips_when_deadline_budget_is_gone() {
    let metrics = Metrics::default();
    let (tx, _rx) = mpsc::channel(1);
    let run_control = RunControl::new(Instant::now() + Duration::from_millis(1));
    let wait_options = throughput_confirmation_wait_options();

    try_schedule_submission_audit(
        &tx,
        &metrics,
        synthetic_audit_candidate(0xA1),
        &run_control,
        &wait_options,
    );

    let snapshot = metrics.snapshot();
    assert_eq!(snapshot.confirmation_sampled, 0);
    assert_eq!(snapshot.confirmation_budget_skipped, 1);
    assert_eq!(snapshot.confirmation_queue_dropped, 0);
    assert_eq!(snapshot.confirmation_failed, 0);
}

#[test]
fn confirmation_audit_scheduler_counts_full_queue_as_drop() {
    let metrics = Metrics::default();
    let (tx, _rx) = mpsc::channel(1);
    tx.try_send(synthetic_audit_candidate(0xB1))
        .expect("seeded audit queue should have capacity");
    let run_control = RunControl::new(Instant::now() + Duration::from_secs(300));
    let wait_options = throughput_confirmation_wait_options();

    try_schedule_submission_audit(
        &tx,
        &metrics,
        synthetic_audit_candidate(0xB2),
        &run_control,
        &wait_options,
    );

    let snapshot = metrics.snapshot();
    assert_eq!(snapshot.confirmation_sampled, 0);
    assert_eq!(snapshot.confirmation_budget_skipped, 0);
    assert_eq!(snapshot.confirmation_queue_dropped, 1);
    assert_eq!(snapshot.confirmation_failed, 0);
}

#[test]
fn confirmation_audit_scheduler_marks_early_channel_close_as_failure() {
    let metrics = Metrics::default();
    let (tx, rx) = mpsc::channel(1);
    drop(rx);
    let run_control = RunControl::new(Instant::now() + Duration::from_secs(300));
    let wait_options = throughput_confirmation_wait_options();

    try_schedule_submission_audit(
        &tx,
        &metrics,
        synthetic_audit_candidate(0xC1),
        &run_control,
        &wait_options,
    );

    let snapshot = metrics.snapshot();
    assert_eq!(snapshot.confirmation_sampled, 0);
    assert_eq!(snapshot.confirmation_budget_skipped, 0);
    assert_eq!(snapshot.confirmation_queue_dropped, 0);
    assert_eq!(snapshot.confirmation_failed, 1);
}

#[test]
fn submission_audit_budget_caps_then_resets() {
    let mut budget = SubmissionAuditBudget::default();
    let start = Instant::now();
    for offset in 0..IZANAMI_THROUGHPUT_CONFIRMATION_CAP_PER_MINUTE_PER_ENDPOINT {
        assert!(
            budget.acquire_at(start + Duration::from_millis(u64::from(offset))),
            "budget should admit confirmations before the cap"
        );
    }
    assert!(
        !budget.acquire_at(start + Duration::from_secs(1)),
        "budget should reject confirmations after the cap is reached"
    );
    assert!(
        budget.acquire_at(
            start + Duration::from_secs(IZANAMI_THROUGHPUT_CONFIRMATION_WINDOW_SECS + 1)
        ),
        "budget should reset after the window expires"
    );
}

#[test]
fn terminal_confirmation_wait_options_require_applied_terminal_status() {
    let options = terminal_confirmation_wait_options();
    assert_eq!(
        options.timeout,
        Duration::from_millis(IZANAMI_INGRESS_STATUS_TIMEOUT_MS)
    );
    assert!(
        options
            .terminal_statuses
            .contains(&TransactionWaitTerminalStatus::Applied)
    );
    assert!(
        options
            .terminal_statuses
            .contains(&TransactionWaitTerminalStatus::Rejected)
    );
    assert!(
        options
            .terminal_statuses
            .contains(&TransactionWaitTerminalStatus::Expired)
    );
}

#[test]
fn throughput_confirmation_wait_options_use_extended_audit_timeout() {
    let options = throughput_confirmation_wait_options();
    assert_eq!(
        options.timeout,
        Duration::from_millis(IZANAMI_THROUGHPUT_CONFIRMATION_TIMEOUT_MS)
    );
    assert!(
        options.timeout > terminal_confirmation_wait_options().timeout,
        "sampled throughput audits should tolerate local quick-run NPoS tail latency"
    );
    assert!(
        options
            .terminal_statuses
            .contains(&TransactionWaitTerminalStatus::Applied)
    );
}

fn chaos_config_for_audit_window(
    nexus: bool,
    faulty_peers: usize,
    faults: FaultToggles,
) -> ChaosConfig {
    ChaosConfig {
        faulty_peers,
        duration: Duration::from_secs(120),
        tps: 15.0,
        max_inflight: 64,
        submitters: 4,
        fault_interval: Duration::from_secs(5)..=Duration::from_secs(20),
        log_filter: "info".to_string(),
        faults,
        ..stable_chaos_config(
            4,
            7,
            nexus.then(|| NexusProfile::sora_defaults().expect("nexus profile")),
        )
    }
}

#[test]
fn fault_window_uses_run_bounds_when_unset() {
    let config = chaos_config_for_audit_window(false, 1, FaultToggles::default());
    let started = Instant::now();
    let deadline = started + Duration::from_secs(120);

    assert_eq!(fault_window_start_at(&config, started, deadline), started);
    assert_eq!(fault_window_end_at(&config, started, deadline), deadline);
}

#[test]
fn fault_window_resolves_paper_offsets() {
    let mut config = chaos_config_for_audit_window(false, 1, FaultToggles::default());
    config.duration = Duration::from_secs(800);
    config.fault_window_start = Some(Duration::from_secs(133));
    config.fault_window_end = Some(Duration::from_secs(266));
    let started = Instant::now();
    let deadline = started + config.duration;

    assert_eq!(
        fault_window_start_at(&config, started, deadline),
        started + Duration::from_secs(133)
    );
    assert_eq!(
        fault_window_end_at(&config, started, deadline),
        started + Duration::from_secs(266)
    );
}

#[tokio::test]
async fn fault_window_wait_stops_when_run_control_stops() {
    let stop = AtomicBool::new(true);
    let notify = Notify::new();
    let now = Instant::now();

    assert!(
        !wait_for_fault_window_start(
            &stop,
            &notify,
            now + Duration::from_secs(5),
            now + Duration::from_secs(10),
        )
        .await
    );
}

#[test]
fn npos_crash_restart_faults_use_extended_confirmation_window() {
    let config = chaos_config_for_audit_window(
        true,
        1,
        FaultToggles::from_explicit_array([true, false, false, false, false, false, false]),
    );
    let options = throughput_confirmation_wait_options_for(&config);

    assert!(npos_extended_confirmation_window_needed(&config));
    assert_eq!(
        options.timeout,
        Duration::from_millis(IZANAMI_NPOS_RECOVERY_CONFIRMATION_TIMEOUT_MS)
    );
    assert!(
        options.timeout > throughput_confirmation_wait_options().timeout,
        "NPoS restart recovery audits need a longer terminal-status window"
    );
}

#[test]
fn npos_targeted_load_uses_extended_confirmation_window() {
    let config = chaos_config_for_audit_window(
        true,
        0,
        FaultToggles::from_explicit_array([false, false, false, false, false, false, false]),
    );
    let options = throughput_confirmation_wait_options_for(&config);

    assert!(npos_extended_confirmation_window_needed(&config));
    assert_eq!(
        options.timeout,
        Duration::from_millis(IZANAMI_NPOS_RECOVERY_CONFIRMATION_TIMEOUT_MS)
    );
}

#[test]
fn npos_packet_loss_uses_extended_confirmation_window() {
    let config = chaos_config_for_audit_window(
        true,
        1,
        FaultToggles::from_explicit_array_with_packet_loss([
            false, false, false, false, false, true, false, false,
        ]),
    );
    let options = throughput_confirmation_wait_options_for(&config);

    assert!(npos_extended_confirmation_window_needed(&config));
    assert_eq!(
        options.timeout,
        Duration::from_millis(IZANAMI_NPOS_RECOVERY_CONFIRMATION_TIMEOUT_MS)
    );
}

#[test]
fn permissioned_faults_keep_baseline_confirmation_window() {
    let config = chaos_config_for_audit_window(
        false,
        1,
        FaultToggles::from_explicit_array([true, false, false, false, false, false, false]),
    );
    let options = throughput_confirmation_wait_options_for(&config);

    assert!(!npos_extended_confirmation_window_needed(&config));
    assert_eq!(
        options.timeout,
        Duration::from_millis(IZANAMI_THROUGHPUT_CONFIRMATION_TIMEOUT_MS)
    );
}

#[test]
fn worker_shutdown_timeout_covers_confirmation_audit_window() {
    assert!(
        Duration::from_secs(IZANAMI_WORKER_SHUTDOWN_TIMEOUT_SECS)
            > Duration::from_millis(IZANAMI_NPOS_RECOVERY_CONFIRMATION_TIMEOUT_MS),
        "audit workers need enough shutdown grace to finish an in-flight confirmation wait"
    );
}

#[test]
fn confirmation_audit_deadline_budget_requires_full_wait_window() {
    let options = throughput_confirmation_wait_options();
    let now = Instant::now();
    assert!(confirmation_audit_has_deadline_budget(
        now,
        now + options.timeout + options.poll_interval + Duration::from_millis(1),
        &options
    ));
    assert!(!confirmation_audit_has_deadline_budget(
        now,
        now + options.timeout,
        &options
    ));
}

#[test]
fn audit_confirmation_window_elapsed_is_not_a_hard_failure_marker() {
    let timeout = eyre!("transaction did not reach Applied, Rejected, Expired within 150000 ms");
    let route_error = eyre!("route_unavailable: no reachable authoritative peers");

    assert!(is_audit_confirmation_window_elapsed(&timeout));
    assert!(!is_audit_confirmation_window_elapsed(&route_error));
}

#[test]
fn submission_deadline_budget_covers_ingress_retries() {
    let budget = submission_deadline_budget(SubmissionConfirmationMode::AcceptedByIngress);
    let minimum_retry_window = Duration::from_millis(IZANAMI_INGRESS_REQUEST_TIMEOUT_MS)
        .saturating_mul(IZANAMI_INGRESS_MAX_ATTEMPTS as u32);

    assert!(
        budget >= minimum_retry_window,
        "submitter deadline guard must cover the configured ingress retry window"
    );
}

#[test]
fn blocking_submission_deadline_budget_covers_terminal_wait() {
    let accepted = submission_deadline_budget(SubmissionConfirmationMode::AcceptedByIngress);
    let blocking = submission_deadline_budget(SubmissionConfirmationMode::BlockingApplied);
    let wait_options = terminal_confirmation_wait_options();

    assert!(
        blocking >= accepted.saturating_add(wait_options.timeout),
        "blocking submissions need enough budget to finish terminal-status confirmation"
    );
}

#[test]
fn submission_deadline_budget_requires_full_wait_window() {
    let now = Instant::now();
    let budget = submission_deadline_budget(SubmissionConfirmationMode::AcceptedByIngress);

    assert!(submission_has_deadline_budget(
        now,
        now + budget + Duration::from_millis(1),
        SubmissionConfirmationMode::AcceptedByIngress
    ));
    assert!(!submission_has_deadline_budget(
        now,
        now + budget,
        SubmissionConfirmationMode::AcceptedByIngress
    ));
}

#[tokio::test]
async fn wait_for_duration_deadline_completes_when_no_target_blocks_are_set() {
    let run_control = RunControl::new(Instant::now() + Duration::from_millis(5));
    let result =
        wait_for_duration_deadline(&run_control, &[], 0, None, Instant::now(), Instant::now())
            .await
            .expect("duration wait should complete normally");
    assert!(!result.target_reached);
    assert_eq!(result.quorum_min_height, 0);
    assert_eq!(result.strict_min_height, 0);
    assert_eq!(result.quorum_block_interval_p95_ms, None);
    assert_eq!(result.strict_block_interval_p95_ms, None);
    assert_eq!(result.quorum_min_txs_approved, 0);
    assert_eq!(result.strict_min_txs_approved, 0);
    assert_eq!(result.first_progress_after_fault_start_height, None);
    assert_eq!(result.first_progress_after_fault_end_height, None);
}

#[test]
fn duration_deadline_progress_result_does_not_infer_post_fault_progress() {
    let result = duration_deadline_progress_result(&[5, 7, 8, 8], 1);

    assert!(!result.target_reached);
    assert_eq!(result.quorum_min_height, 7);
    assert_eq!(result.strict_min_height, 5);
    assert_eq!(result.max_peer_height_skew, 3);
    assert_eq!(result.quorum_min_txs_approved, 0);
    assert_eq!(result.strict_min_txs_approved, 0);
    assert_eq!(result.first_progress_after_fault_start_height, None);
    assert_eq!(result.first_progress_after_fault_end_height, None);
}

#[tokio::test]
async fn wait_for_duration_deadline_reports_explicit_stop() {
    let run_control = RunControl::new(Instant::now() + Duration::from_secs(60));
    run_control.stop();
    let err =
        wait_for_duration_deadline(&run_control, &[], 0, None, Instant::now(), Instant::now())
            .await
            .expect_err("explicit stop should end duration wait with an error");
    assert!(
        err.to_string().contains("before duration completed"),
        "unexpected duration wait error: {err}"
    );
}

#[test]
fn shutdown_noise_only_applies_to_status_reads_after_stop() {
    let deadline = Instant::now() + Duration::from_secs(5);
    let run_control = RunControl::new(deadline);
    let err = eyre!("connection refused");
    assert!(
        !is_shutdown_noise_status_read_failure("audit_confirmation", &err, &run_control),
        "status reads should not be ignored before shutdown starts"
    );
    let elapsed_run_control = RunControl::new(Instant::now() - Duration::from_secs(1));
    assert!(
        is_shutdown_noise_status_read_failure("audit_confirmation", &err, &elapsed_run_control),
        "status reads should be ignored after the run deadline elapses"
    );
    run_control.stop();
    assert!(
        is_shutdown_noise_status_read_failure("audit_confirmation", &err, &run_control),
        "status reads should be ignored during shutdown"
    );
    let timeout_err = eyre!("transaction did not reach Applied, Rejected, Expired within 90000 ms");
    assert!(
        is_shutdown_noise_status_read_failure("audit_confirmation", &timeout_err, &run_control),
        "status read timeouts should be ignored once shutdown has started"
    );
    assert!(
        !is_shutdown_noise_status_read_failure("submit_transaction_plan", &err, &run_control),
        "submit-path failures must remain visible during shutdown"
    );
}

#[test]
fn endpoint_pool_preferred_endpoint_round_robins_submitters() {
    let (pool, _) = endpoint_health_pool(&[
        "http://127.0.0.1:401",
        "http://127.0.0.1:402",
        "http://127.0.0.1:403",
    ]);

    assert_eq!(
        pool.select_endpoint_preferred("submit", 0)
            .expect("submitter 0 should resolve a preferred endpoint"),
        0
    );
    assert_eq!(
        pool.select_endpoint_preferred("submit", 1)
            .expect("submitter 1 should resolve a preferred endpoint"),
        1
    );
    assert_eq!(
        pool.select_endpoint_preferred("submit", 2)
            .expect("submitter 2 should resolve a preferred endpoint"),
        2
    );
    assert_eq!(
        pool.select_endpoint_preferred("submit", 3)
            .expect("submitter 3 should wrap to the first endpoint"),
        0
    );
}

#[test]
fn endpoint_pool_skips_reserved_fault_target_when_alternate_is_healthy() {
    let (pool, _) = endpoint_health_pool(&[
        "http://127.0.0.1:411",
        "http://127.0.0.1:412",
        "http://127.0.0.1:413",
    ]);
    let now = Instant::now();

    pool.mark_endpoint_sticky_unhealthy_until(0, now + Duration::from_secs(60));

    assert_eq!(
        pool.attempt_order_preview_at_with_preference(now, Some(0)),
        vec![1, 2]
    );
    assert_eq!(
        pool.attempt_order_preview_at_with_preference(now + Duration::from_secs(61), Some(0)),
        vec![0, 1, 2]
    );
}

#[test]
fn submission_metadata_increments_counter() {
    let counter = AtomicU64::new(0);
    let meta_a = submission_metadata(&counter);
    let meta_b = submission_metadata(&counter);
    assert_eq!(counter.load(Ordering::Relaxed), 2);
    let key = SUBMISSION_METADATA_KEY
        .get_or_init(|| "izanami_submission_id".parse().expect("valid metadata key"));
    let value_a = meta_a
        .get(key)
        .and_then(|value| value.try_into_any::<u64>().ok())
        .expect("first metadata entry should decode");
    let value_b = meta_b
        .get(key)
        .and_then(|value| value.try_into_any::<u64>().ok())
        .expect("second metadata entry should decode");
    assert_ne!(value_a, value_b, "each submission should be unique");
}

#[test]
fn make_network_builder_emits_only_strict_sumeragi_v2_config() -> Result<()> {
    init_instruction_registry();
    let pipeline_time = Duration::from_millis(300);
    let config = ChaosConfig {
        pipeline_time: Some(pipeline_time),
        ..stable_chaos_config(4, 17, None)
    };

    let network = prepared_network_builder(&config)?.build();

    assert_eq!(network.block_cadence(), pipeline_time);
    let layers: Vec<Table> = network.config_layers().map(Cow::into_owned).collect();
    let lookup = |path: &[&str]| {
        layers.iter().rev().find_map(|layer| {
            let mut current = layer;
            for (idx, key) in path.iter().enumerate() {
                let value = current.get(*key)?;
                if idx + 1 == path.len() {
                    return Some(value);
                }
                current = value.as_table()?;
            }
            None
        })
    };

    assert!(lookup(&["sumeragi", "round_timeout_ms"]).is_none());
    let cadence_ms = u64::try_from(pipeline_time.as_millis()).expect("cadence fits u64");
    assert_eq!(
        iroha_config::parameters::actual::sumeragi_v2_timing_ms(cadence_ms),
        Ok((3_000, 600)),
        "runtime timing must derive solely from the signed 300ms cadence"
    );
    assert_eq!(
        lookup(&["sumeragi", "role"]).and_then(TomlValue::as_str),
        Some("validator")
    );
    assert_eq!(
        lookup(&["sumeragi", "block", "max_transactions"]).and_then(TomlValue::as_integer),
        Some(
            i64::try_from(config.sumeragi_block_max_transactions)
                .expect("transaction limit fits i64")
        )
    );
    assert_eq!(
        lookup(&["sumeragi", "block", "proposal_queue_scan_multiplier"])
            .and_then(TomlValue::as_integer),
        Some(
            i64::try_from(config.sumeragi_proposal_queue_scan_multiplier)
                .expect("scan multiplier fits i64")
        )
    );
    assert_eq!(
        lookup(&["sumeragi", "queues", "commands"]).and_then(TomlValue::as_integer),
        Some(IZANAMI_SUMERAGI_QUEUE_COMMANDS)
    );
    assert_eq!(
        lookup(&["sumeragi", "queues", "bodies"]).and_then(TomlValue::as_integer),
        Some(IZANAMI_SUMERAGI_QUEUE_BODIES)
    );
    assert_eq!(
        lookup(&["sumeragi", "queues", "chunks"]).and_then(TomlValue::as_integer),
        Some(IZANAMI_SUMERAGI_QUEUE_CHUNKS)
    );
    assert_eq!(
        lookup(&["sumeragi", "queues", "ready_bodies"]).and_then(TomlValue::as_integer),
        Some(IZANAMI_SUMERAGI_QUEUE_READY_BODIES)
    );
    assert_eq!(
        lookup(&["sumeragi", "keys", "allowed_algorithms"])
            .and_then(TomlValue::as_array)
            .and_then(|algorithms| algorithms.first())
            .and_then(TomlValue::as_str),
        Some("bls_normal")
    );

    for layer in &layers {
        let Some(sumeragi) = layer.get("sumeragi").and_then(TomlValue::as_table) else {
            continue;
        };
        for retired in [
            "consensus_mode",
            "protocol_version",
            "da",
            "advanced",
            "recovery",
            "gating",
            "collectors",
            "persistence",
        ] {
            assert!(
                !sumeragi.contains_key(retired),
                "retired sumeragi.{retired} must not be generated"
            );
        }
    }
    Ok(())
}

#[test]
fn make_network_builder_forwards_rust_log_and_sets_peer_base_level() -> Result<()> {
    init_instruction_registry();
    let _env_guard = EnvGuard::set("RUST_LOG", "iroha_p2p=debug,iroha_core=debug");
    let config = stable_chaos_config(2, 19, None);
    let Some(network) = build_network_for_test(prepared_network_builder(&config)?)? else {
        return Ok(());
    };

    let layers: Vec<Table> = network.config_layers().map(Cow::into_owned).collect();
    let filter = latest_config_string(&layers, &["logger", "filter"]);
    assert_eq!(filter.as_deref(), Some("iroha_p2p=debug,iroha_core=debug"));
    let level = latest_config_string(&layers, &["logger", "level"]);
    assert_eq!(level.as_deref(), Some(IZANAMI_PEER_LOG_BASE_LEVEL));

    Ok(())
}

#[test]
fn make_network_builder_derives_nexus_keys() -> Result<()> {
    init_instruction_registry();
    let profile = crate::config::NexusProfile::sora_defaults()?;
    let config = stable_chaos_config(2, 23, Some(profile));
    let _builder = prepared_network_builder(&config)?;
    Ok(())
}

#[test]
fn make_network_builder_injects_npos_parameters() -> Result<()> {
    init_instruction_registry();
    let profile = crate::config::NexusProfile::sora_defaults()?;
    let config = stable_chaos_config(2, 19, Some(profile));
    let Some(network) = build_network_for_test(prepared_network_builder(&config)?)? else {
        return Ok(());
    };

    let mut params = Parameters::default();
    for tx in network.genesis_isi() {
        for isi in tx {
            let Some(set_param) = isi.as_any().downcast_ref::<SetParameter>() else {
                continue;
            };
            params.set_parameter(set_param.inner().clone());
        }
    }

    assert_eq!(
        network.block_cadence(),
        default_nexus_pipeline_time(),
        "nexus runs without explicit pipeline_time should use Izanami fast pipeline defaults"
    );
    let injected_npos_params = params
        .custom()
        .get(&SumeragiNposParameters::parameter_id())
        .and_then(SumeragiNposParameters::from_custom_parameter)
        .expect("nexus runs should inject sumeragi_npos custom parameter");
    assert_eq!(
        injected_npos_params.max_validators(),
        u32::try_from(config.peer_count).unwrap_or(u32::MAX),
        "izanami should cap NPoS election set to active peer count in soak runs"
    );
    let layers: Vec<Table> = network.config_layers().map(Cow::into_owned).collect();
    let expected_gas_account = instructions::nexus_gas_account_id()?.to_string();
    for path in [
        &["pipeline", "gas", "tech_account_id"][..],
        &["nexus", "fees", "fee_sink_account_id"][..],
        &["nexus", "staking", "stake_escrow_account_id"][..],
        &["nexus", "staking", "slash_sink_account_id"][..],
    ] {
        let actual = latest_config_string(&layers, path);
        assert_eq!(
            actual.as_deref(),
            Some(expected_gas_account.as_str()),
            "config override for {:?} should use deterministic Izanami gas account",
            path
        );
    }
    Ok(())
}

#[test]
fn make_network_builder_npos_genesis_stays_within_transaction_cap() -> Result<()> {
    init_instruction_registry();
    let profile = crate::config::NexusProfile::sora_defaults()?;
    let config = stable_chaos_config(4, 23, Some(profile));
    let Some(network) = build_network_for_test(prepared_network_builder(&config)?)? else {
        return Ok(());
    };

    let tx_count = network.genesis().0.transactions_vec().len();
    assert!(
        (1..=16).contains(&tx_count),
        "NPoS genesis must fit Iroha's startup validation cap; got {tx_count} transactions"
    );
    Ok(())
}

#[test]
fn make_network_builder_uses_fast_pipeline_default_without_nexus() -> Result<()> {
    init_instruction_registry();
    let config = stable_chaos_config(2, 71, None);
    let Some(network) = build_network_for_test(prepared_network_builder(&config)?)? else {
        return Ok(());
    };
    assert_eq!(network.block_cadence(), default_izanami_pipeline_time());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn runner_respects_deadline_and_shuts_down() -> Result<()> {
    if !allow_net_for_tests() {
        return Ok(());
    }
    crate::config::init_tracing_with_filter("warn");
    init_instruction_registry();

    let config = ChaosConfig {
        tps: 0.5,
        max_inflight: 2,
        fault_interval: Duration::from_secs(5)..=Duration::from_secs(5),
        ..stable_chaos_config(2, 13, None)
    };

    let runner = match IzanamiRunner::new(config).await {
        Ok(runner) => runner,
        Err(err) => {
            let looks_like_permission_denied = err
                .downcast_ref::<io::Error>()
                .is_some_and(|io_err| io_err.kind() == io::ErrorKind::PermissionDenied)
                || err.to_string().contains("Operation not permitted");
            if looks_like_permission_denied {
                return Ok(());
            }
            return Err(err);
        }
    };

    timeout(Duration::from_secs(20), runner.run())
        .await
        .map_err(|_| eyre!("runner timed out before deadline"))??;
    Ok(())
}
