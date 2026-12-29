#[test]
fn privacy_release_restart_rejects_cadence_and_delay_rotation() {
    let (cfg, temp_dir) = privacy_aggregate_storage_config_with_temp_dir();
    let root = temp_dir.path().canonicalize().expect("canonical temp dir");
    let anchor = Arc::new(TestPrivacyReleaseAnchor::default());
    let source = NodeHandle::try_new_with_runtime_deps(
        cfg,
        with_fresh_test_fenced_privacy_runtime(test_privacy_crypto_runtime_deps_with_anchor(
            anchor.clone(),
        )),
    )
    .expect("initialise privacy delay-lineage node");
    assert!(matches!(
        source
            .publish_due_configured_privacy_aggregate_cycle_from_source_events(
                privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
                "delay-lineage-cycle-1".to_string(),
            )
            .expect("commit privacy release"),
        PrivacyAggregateScheduleOutcome::Published { .. }
    ));
    drop(source);

    let mut delay_schedule = privacy_aggregate_schedule_config();
    delay_schedule.publish_delay_seconds = delay_schedule.publish_delay_seconds.saturating_add(1);
    let mut first_schedule = privacy_aggregate_schedule_config();
    first_schedule.first_cycle_start_unix = first_schedule
        .first_cycle_start_unix
        .saturating_add(first_schedule.cycle_seconds);
    let mut first_cycle = privacy_aggregate_cycle_config();
    first_cycle.first_cycle_start_unix = first_schedule.first_cycle_start_unix;
    let mut width_schedule = privacy_aggregate_schedule_config();
    width_schedule.cycle_seconds /= 2;
    let mut width_cycle = privacy_aggregate_cycle_config();
    width_cycle.cycle_seconds = width_schedule.cycle_seconds;

    for (case, schedule, policy) in [
        (
            "publish delay",
            delay_schedule,
            privacy_aggregate_policy_config(),
        ),
        (
            "first-cycle activation",
            first_schedule,
            privacy_aggregate_policy_config_for_cycle(first_cycle),
        ),
        (
            "cycle width",
            width_schedule,
            privacy_aggregate_policy_config_for_cycle(width_cycle),
        ),
    ] {
        let rotated_cfg = with_test_signed_governance_config(
            StorageConfig::builder()
                .enabled(true)
                .provider_id(Some(ProviderId::new([0x91; 32])))
                .data_dir(root.join("storage"))
                .privacy_aggregate_schedule(Some(schedule))
                .privacy_aggregate_policy(Some(policy))
                .privacy_cycle_prf_provider_binding(Some(test_privacy_cycle_prf_provider_binding()))
                .privacy_release_anchor_provider_binding(
                    Some(test_privacy_release_anchor_binding()),
                )
                .privacy_leader_lease_provider_binding(Some(
                    test_transparency_leader_lease_binding(),
                ))
                .privacy_fenced_publisher_binding(
                    Some(test_fenced_transparency_provider_binding()),
                ),
            &root,
        )
        .build();
        let error = NodeHandle::try_new_with_runtime_deps(
            rotated_cfg,
            with_fresh_test_fenced_privacy_runtime(test_privacy_crypto_runtime_deps_with_anchor(
                anchor.clone(),
            )),
        )
        .expect_err("cadence rotation must fail the durable query lineage");
        assert!(
            matches!(
                &error,
                NodeInitError::Checkpoint {
                    component: "auxiliary runtime",
                    ..
                }
            ),
            "{case} rotation returned the wrong startup error: {error}"
        );
        assert!(
            error
                .to_string()
                .contains("cadence does not match the configured query lineage"),
            "{case} rotation was not rejected as a lineage conflict: {error}"
        );
    }
}

#[test]
fn privacy_checkpoint_rollback_behind_finalized_release_anchor_fails_closed() {
    let (cfg, _temp_dir) = privacy_aggregate_storage_config_with_temp_dir();
    let checkpoint_path = auxiliary_runtime_checkpoint_path(cfg.data_dir());
    let anchor = Arc::new(TestPrivacyReleaseAnchor::default());
    let source = NodeHandle::try_new_with_runtime_deps(
        cfg.clone(),
        with_fresh_test_fenced_privacy_runtime(test_privacy_crypto_runtime_deps_with_anchor(
            anchor.clone(),
        )),
    )
    .expect("initialise source node");
    record_privacy_source_events(
        &source,
        &[
            privacy_source_event("alpha-1", "jurisdiction-a", 0xA0, 110),
            privacy_source_event("alpha-2", "jurisdiction-a", 0xA0, 120),
        ],
    );
    let rolled_back_checkpoint =
        fs::read(&checkpoint_path).expect("capture pre-release checkpoint");
    assert!(matches!(
        source
            .publish_due_configured_privacy_aggregate_cycle_from_source_events(
                privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
                "rollback-cycle-1".to_string(),
            )
            .expect("commit privacy release"),
        PrivacyAggregateScheduleOutcome::Published { .. }
    ));
    assert_eq!(
        anchor
            .finalized_head([0xB0; 32])
            .expect("read finalized release head")
            .sequence(),
        1
    );
    drop(source);

    fs::write(&checkpoint_path, rolled_back_checkpoint)
        .expect("simulate checkpoint rollback behind finalized head");
    let error = NodeHandle::try_new_with_runtime_deps(
        cfg,
        with_fresh_test_fenced_privacy_runtime(test_privacy_crypto_runtime_deps_with_anchor(
            anchor,
        )),
    )
    .expect_err("rollback behind the finalized release anchor must fail");
    assert!(
        error
            .to_string()
            .contains("behind or equivocates with the finalized anchor")
    );
}

#[test]
fn publish_due_configured_privacy_aggregate_cycle_skips_when_disabled() {
    let cfg = StorageConfig::builder()
        .enabled(false)
        .privacy_aggregate_schedule(None)
        .build();
    let handle = NodeHandle::new(cfg);
    assert_eq!(handle.configured_privacy_aggregate_schedule(), None);

    let outcome = handle
        .publish_due_configured_privacy_aggregate_cycle_from_source_events(
            privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
            "disabled-cycle".to_string(),
        )
        .expect("disabled configured aggregate cycle");
    assert_eq!(outcome, PrivacyAggregateScheduleOutcome::Disabled);
}

#[test]
fn publish_due_privacy_aggregate_cycle_from_source_events_emits_fixed_empty_population_set() {
    let (cfg, _dir) = privacy_aggregate_storage_config_with_temp_dir();
    let handle = node_with_test_privacy_cycle_prf_provider(cfg);
    let empty = handle
        .publish_due_privacy_aggregate_cycle_from_source_events(
            211,
            privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
            "empty-cycle-1".to_string(),
            privacy_aggregate_schedule_config(),
            privacy_aggregate_cycle_config(),
            Some(privacy_composition_budget_policy()),
        )
        .expect("empty due aggregate cycle");
    let publication = match empty {
        PrivacyAggregateScheduleOutcome::Published {
            window,
            publication,
        } => {
            assert_eq!(window.cycle_start_unix, 100);
            assert_eq!(window.cycle_end_unix, 200);
            publication
        }
        other => panic!("expected empty fixed-schema publication, got {other:?}"),
    };
    assert_eq!(publication.block.generated_at_unix, 200);
    assert_eq!(publication.block.entry_count, 2);
    assert_eq!(handle.pending_governance_publication_count(), 0);
}

#[test]
fn governance_publisher_presence_tracks_set_and_clear() {
    let (_dir, handle) = node_with_temp_storage();
    assert!(!handle.has_governance_publisher());

    RecordingPublisher::attach_to(&handle);
    assert!(handle.has_governance_publisher());

    handle.clear_governance_publisher();
    assert!(!handle.has_governance_publisher());
}

#[test]
fn configured_governance_dir_requires_complete_runtime_signing_identity() {
    let (_missing_identity_dir, missing_identity_root) = canonical_temp_dir();
    let missing_identity = StorageConfig::builder()
        .enabled(true)
        .data_dir(missing_identity_root.join("storage"))
        .governance_dir(Some(missing_identity_root.join("governance")))
        .build();
    let error = NodeHandle::try_new(missing_identity)
        .expect_err("governance directory without a signed identity must fail");
    assert!(matches!(
        error,
        NodeInitError::GovernancePublisher(message)
            if message.contains(
                "requires peer id, signer handle, signer revision, signer policy digest, public key"
            )
    ));
    assert!(!missing_identity_root.join("storage").exists());
    assert!(!missing_identity_root.join("governance").exists());

    let signer = Arc::new(TestGovernanceDagSigner::new());
    let (_signed_dir, signed_root) = canonical_temp_dir();
    let signed_config = with_test_signed_governance_config(
        StorageConfig::builder()
            .enabled(true)
            .data_dir(signed_root.join("storage")),
        &signed_root,
    )
    .build();
    let error = NodeHandle::try_new(signed_config.clone())
        .expect_err("configured identity without injected signer must fail");
    assert!(matches!(
        error,
        NodeInitError::GovernancePublisher(message)
            if message.contains("injected runtime signer")
    ));

    let handle = NodeHandle::try_new_with_runtime_deps(
        signed_config,
        test_governance_runtime_deps(signer.clone()),
    )
    .expect("complete runtime-signed Governance DAG publisher starts");
    assert!(handle.has_governance_publisher());
    handle
        .revalidate_fenced_privacy_runtime()
        .expect("startup-pinned signed publisher revalidates");

    let replacement: Arc<dyn GovernancePublisher> = Arc::new(RecordingPublisher::default());
    let error = handle
        .try_set_governance_publisher(replacement)
        .expect_err("startup-pinned signed publisher cannot be replaced");
    assert!(error.to_string().contains("cannot be replaced"));
    handle.clear_governance_publisher();
    assert!(
        handle.has_governance_publisher(),
        "startup-pinned signed publisher cannot be cleared"
    );
    handle
        .revalidate_fenced_privacy_runtime()
        .expect("rejected publisher mutation leaves the exact instance active");

    signer.qualification_refuse.store(true, Ordering::SeqCst);
    let error = handle
        .revalidate_fenced_privacy_runtime()
        .expect_err("post-construction signer revocation must fail preflight");
    assert!(error.to_string().contains("stale"));
    assert!(!error.to_string().contains("must-never-escape"));
    signer.qualification_refuse.store(false, Ordering::SeqCst);
    handle
        .revalidate_fenced_privacy_runtime()
        .expect("restored signer qualification revalidates");
}

#[test]
fn node_restart_recovers_checkpoint_cas_applied_response_error() {
    let (_temp, root) = canonical_temp_dir();
    let config = with_test_signed_governance_config(
        StorageConfig::builder()
            .enabled(true)
            .data_dir(root.join("storage")),
        &root,
    )
    .build();
    let checkpoint_store = Arc::new(TestGovernanceDagCheckpointStore::default());
    let node = NodeHandle::try_new_with_runtime_deps(
        config.clone(),
        test_governance_runtime_deps_with_store(
            Arc::new(TestGovernanceDagSigner::new()),
            checkpoint_store.clone(),
        ),
    )
    .expect("start node with signed producer providers");
    checkpoint_store
        .fail_after_next_checkpoint_cas
        .store(true, Ordering::SeqCst);
    let error = node
        .publish_appeal_finance_weekly_rollup(appeal_finance_weekly_rollup_fixture())
        .expect_err("ambiguous checkpoint CAS response must surface");
    assert!(error.to_string().contains("compare-and-swap failed"));
    assert!(
        checkpoint_store
            .load(GovernanceDagSealedStateSlot::ProducerPublishIntent)
            .expect("load retained producer intent")
            .is_some()
    );
    drop(node);

    let restored = NodeHandle::try_new_with_runtime_deps(
        config,
        test_governance_runtime_deps_with_store(
            Arc::new(TestGovernanceDagSigner::new()),
            checkpoint_store.clone(),
        ),
    )
    .expect("restart authenticates already-committed producer target");
    assert!(
        checkpoint_store
            .load(GovernanceDagSealedStateSlot::ProducerPublishIntent)
            .expect("reload producer intent")
            .is_none()
    );
    restored
        .revalidate_fenced_privacy_runtime()
        .expect("restored signed producer root revalidates");
}

#[test]
fn governance_signer_qualification_precedes_durable_node_state() {
    let (_temp, root) = canonical_temp_dir();
    let data_dir = root.join("storage");
    let governance_dir = root.join("governance");
    let signer = Arc::new(TestGovernanceDagSigner::new());
    let config = with_test_signed_governance_config(
        StorageConfig::builder()
            .enabled(true)
            .data_dir(data_dir.clone()),
        &root,
    )
    .build();
    signer.qualification_refuse.store(true, Ordering::SeqCst);

    let error = NodeHandle::try_new_with_runtime_deps(config, test_governance_runtime_deps(signer))
        .expect_err("stale signer must fail before node durability opens");
    let rendered = error.to_string();
    assert!(rendered.contains("stale"));
    assert!(!rendered.contains("must-never-escape"));
    assert!(
        !data_dir.exists(),
        "storage must not open before Governance DAG signer qualification"
    );
    assert!(
        !governance_dir.exists(),
        "publisher root must not open before Governance DAG signer qualification"
    );
}

#[test]
fn governance_signer_rejects_test_marked_binding_before_durable_state() {
    let (_temp, root) = canonical_temp_dir();
    let data_dir = root.join("storage");
    let governance_dir = root.join("governance");
    let signer = Arc::new(TestGovernanceDagSigner::new());
    let config = with_test_governance_signer_binding(
        StorageConfig::builder()
            .enabled(true)
            .data_dir(data_dir.clone())
            .governance_dir(Some(governance_dir.clone())),
        &signer,
        "pkcs11:governance-dag:test",
        TestGovernanceDagSigner::expected_qualification(),
    )
    .build();

    let error = NodeHandle::try_new_with_runtime_deps(config, test_governance_runtime_deps(signer))
        .expect_err("test-marked signer handle must fail before node durability opens");
    assert!(error.to_string().contains("test-marked"));
    assert!(!data_dir.exists());
    assert!(!governance_dir.exists());
}

#[test]
fn governance_signer_rejects_substituted_qualification_and_startup_drift_before_state() {
    for (label, configured_handle, expected_qualification, drift_on_second_read, expected_error) in [
        (
            "substituted signer handle",
            "pkcs11:governance-dag:other",
            TestGovernanceDagSigner::expected_qualification(),
            false,
            "handle does not match",
        ),
        (
            "substituted revision",
            "pkcs11:governance-dag:node-primary",
            GovernanceDagRuntimeProviderQualificationV1::new(2, [0x84; 32]),
            false,
            "policy qualification does not match",
        ),
        (
            "substituted policy digest",
            "pkcs11:governance-dag:node-primary",
            GovernanceDagRuntimeProviderQualificationV1::new(1, [0x85; 32]),
            false,
            "policy qualification does not match",
        ),
        (
            "qualification drift",
            "pkcs11:governance-dag:node-primary",
            TestGovernanceDagSigner::expected_qualification(),
            true,
            "policy changed during startup qualification",
        ),
    ] {
        let (_temp, root) = canonical_temp_dir();
        let data_dir = root.join("storage");
        let governance_dir = root.join("governance");
        let signer = Arc::new(TestGovernanceDagSigner::new());
        signer
            .drift_on_second_qualification_read
            .store(drift_on_second_read, Ordering::SeqCst);
        let config = with_test_governance_signer_binding(
            StorageConfig::builder()
                .enabled(true)
                .data_dir(data_dir.clone())
                .governance_dir(Some(governance_dir.clone())),
            &signer,
            configured_handle,
            expected_qualification,
        )
        .build();

        let error =
            NodeHandle::try_new_with_runtime_deps(config, test_governance_runtime_deps(signer))
                .expect_err(label);
        assert!(
            error.to_string().contains(expected_error),
            "{label} produced unexpected error: {error}"
        );
        assert!(!data_dir.exists(), "{label} opened storage state");
        assert!(
            !governance_dir.exists(),
            "{label} opened Governance DAG state"
        );
    }
}

#[test]
fn governance_signer_binding_without_publisher_directory_precedes_durable_state() {
    for complete_binding in [false, true] {
        let label = if complete_binding {
            "complete dormant signer binding"
        } else {
            "partial dormant signer binding"
        };
        let (_temp, root) = canonical_temp_dir();
        let data_dir = root.join("storage");
        let governance_dir = root.join("governance");
        let signer = Arc::new(TestGovernanceDagSigner::new());
        let builder = StorageConfig::builder()
            .enabled(true)
            .data_dir(data_dir.clone());
        let builder = if complete_binding {
            with_test_governance_signer_binding(
                builder,
                &signer,
                signer.handle(),
                TestGovernanceDagSigner::expected_qualification(),
            )
        } else {
            builder.governance_dag_signer_handle(Some(signer.handle().to_owned()))
        };
        let error = NodeHandle::try_new_with_runtime_deps(
            builder.build(),
            NodeRuntimeDeps::default().with_governance_dag_signer(signer),
        )
        .expect_err(label);

        assert!(
            error
                .to_string()
                .contains("forbidden without a configured Governance DAG directory"),
            "{label} produced unexpected error: {error}"
        );
        assert!(!data_dir.exists(), "{label} opened storage state");
        assert!(!governance_dir.exists(), "{label} opened publisher state");
    }
}

#[test]
fn governance_publisher_rejects_disabled_storage_before_durable_state() {
    let (_temp, root) = canonical_temp_dir();
    let data_dir = root.join("storage");
    let governance_dir = root.join("governance");
    let signer = Arc::new(TestGovernanceDagSigner::new());
    let config = with_test_signed_governance_config(
        StorageConfig::builder()
            .enabled(false)
            .data_dir(data_dir.clone()),
        &root,
    )
    .build();

    let error = NodeHandle::try_new_with_runtime_deps(
        config,
        NodeRuntimeDeps::default().with_governance_dag_signer(signer),
    )
    .expect_err("disabled storage must not open a Governance DAG publisher");
    assert!(
        error.to_string().contains("requires storage.enabled"),
        "unexpected disabled-publisher error: {error}"
    );
    assert!(!data_dir.exists());
    assert!(!governance_dir.exists());
}

#[test]
fn publish_appeal_finance_weekly_rollup_writes_governance_publisher() {
    let (_dir, handle, publisher) = node_with_recording_publisher();
    let rollup = appeal_finance_weekly_rollup_fixture();
    let expected = to_bytes(&rollup).expect("encode appeal finance weekly rollup");

    handle
        .publish_appeal_finance_weekly_rollup(rollup)
        .expect("publish appeal finance weekly rollup");

    let published = publisher.take();
    assert_eq!(published, vec![expected]);
}

#[test]
fn publish_appeal_finance_settlement_receipt_writes_governance_publisher() {
    let (_dir, handle, publisher) = node_with_recording_publisher();
    let receipt = appeal_finance_settlement_receipt_fixture();
    let expected = to_bytes(&receipt).expect("encode appeal finance settlement receipt");

    handle
        .publish_appeal_finance_settlement_receipt(receipt)
        .expect("publish appeal finance settlement receipt");

    let published = publisher.take();
    assert_eq!(published, vec![expected]);
}

#[test]
fn publish_por_governance_payloads_use_canonical_outbox_dispatch() {
    let (_dir, handle) = node_with_temp_storage();
    let publisher = Arc::new(RecordingPublisher::default());
    handle
        .try_set_governance_publisher(publisher.clone())
        .expect("register recording publisher");
    let publication = por_challenge_publication_fixture();
    let report = por_weekly_report_fixture();
    let expected_publication = to_bytes(&publication).expect("encode PoR challenge publication");
    let expected_report = to_bytes(&report).expect("encode PoR weekly report");

    handle
        .publish_por_challenge_publication(publication)
        .expect("publish PoR challenge publication");
    handle
        .publish_por_weekly_report(report)
        .expect("publish PoR weekly report");

    assert_eq!(
        publisher.take(),
        vec![expected_publication, expected_report]
    );
    assert_eq!(handle.pending_governance_publication_count(), 0);
}

#[test]
fn por_governance_payloads_remain_ordered_and_retryable_after_publish_failure() {
    let (_dir, handle) = node_with_temp_storage();
    let failing = Arc::new(FailingPublisher::default());
    handle
        .try_set_governance_publisher(failing.clone())
        .expect("register failing publisher before enqueue");
    let publication = por_challenge_publication_fixture();
    let report = por_weekly_report_fixture();
    let expected_publication = to_bytes(&publication).expect("encode PoR challenge publication");
    let expected_report = to_bytes(&report).expect("encode PoR weekly report");

    handle
        .publish_por_challenge_publication(publication)
        .expect_err("challenge publish failure remains durable");
    handle
        .publish_por_weekly_report(report)
        .expect_err("report publish failure remains durable");
    assert_eq!(failing.attempts(), 2);
    assert_eq!(handle.pending_governance_publication_count(), 2);

    let recording = Arc::new(RecordingPublisher::default());
    handle
        .try_set_governance_publisher(recording.clone())
        .expect("retry queued PoR publications");
    assert_eq!(
        recording.take(),
        vec![expected_publication, expected_report]
    );
    assert_eq!(handle.pending_governance_publication_count(), 0);
}

#[test]
fn por_ingestion_status_tracks_backlog_and_history() {
    let (_dir, handle) = node_with_temp_storage();
    let challenge = por_sample_challenge();

    handle
        .record_por_challenge(&challenge)
        .expect("record challenge");

    let initial = handle
        .por_ingestion_status(&challenge.manifest_digest)
        .expect("status before verdict");
    assert_eq!(initial.providers.len(), 1);
    assert_eq!(initial.providers[0].pending_challenges, 1);
    assert_eq!(initial.providers[0].last_success_unix, None);

    let proof = por_sample_proof(&challenge);
    handle
        .record_por_proof(&proof, &por_sample_provider_key())
        .expect("record proof succeeds");
    let verdict = por_sample_verdict(&challenge, proof.proof_digest());
    handle
        .record_por_verdict(
            &verdict,
            &por_sample_auditor_keys(),
            1,
            &SuccessfulPorRepairHandoff,
        )
        .expect("record verdict succeeds");

    let after = handle
        .por_ingestion_status(&challenge.manifest_digest)
        .expect("status after verdict");
    assert_eq!(after.providers.len(), 1);
    let provider = &after.providers[0];
    assert_eq!(provider.pending_challenges, 0);
    assert_eq!(provider.last_success_unix, Some(verdict.decided_at));
    assert_eq!(provider.failures_total, 0);
    assert_eq!(provider.consecutive_failures, 0);
}

#[test]
fn por_reputation_admission_replays_without_duplicate_after_ack_checkpoint_failure() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = NodeHandle::new(cfg.clone());
    let challenge = por_sample_challenge();
    let proof = por_sample_proof(&challenge);
    let verdict = por_sample_verdict(&challenge, proof.proof_digest());
    handle
        .record_por_challenge(&challenge)
        .expect("record challenge");
    handle
        .record_por_proof(&proof, &por_sample_provider_key())
        .expect("record proof");
    handle
        .record_por_verdict(
            &verdict,
            &por_sample_auditor_keys(),
            1,
            &SuccessfulPorRepairHandoff,
        )
        .expect("finalize PoR terminal and durable work");
    assert_eq!(handle.pending_por_reputation_terminal_count(), 1);

    let checkpoint_path = auxiliary_runtime_checkpoint_path(cfg.data_dir());
    let before_ack = fs::read(&checkpoint_path).expect("read pre-ack checkpoint");
    fs::remove_file(&checkpoint_path).expect("remove checkpoint to inject target failure");
    fs::create_dir(&checkpoint_path).expect("inject non-file checkpoint target");
    let admission = RecordingReputationAdmission::default();
    assert!(matches!(
        handle.reconcile_next_por_reputation_terminal(&admission),
        Err(PorReputationReconcileErrorV1::Tracker(
            PorTrackerError::RuntimeCheckpoint(_)
        ))
    ));
    assert_eq!(admission.calls.load(Ordering::Relaxed), 1);
    assert!(
        admission.retained.lock().expect("admission lock").is_some(),
        "native admission succeeded before node acknowledgement failed"
    );
    assert_eq!(
        handle.pending_por_reputation_terminal_count(),
        1,
        "failed acknowledgement checkpoint must roll the cursor back"
    );

    fs::remove_dir(&checkpoint_path).expect("remove injected checkpoint directory");
    write_local_checkpoint_atomic(&checkpoint_path, &before_ack)
        .expect("restore exact pre-ack checkpoint");
    drop(handle);

    let restored = NodeHandle::new(cfg.clone());
    let outcome = restored
        .reconcile_next_por_reputation_terminal(&admission)
        .expect("retry exact retained terminal after restart");
    assert!(matches!(
        outcome,
        PorReputationReconcileOutcomeV1::Reconciled {
            admission: reputation::runtime::ReputationJournalEnqueueOutcomeV1::ExactReplay { .. },
            acknowledgement: PorReputationTerminalAckOutcomeV1::Advanced,
            ..
        }
    ));
    assert_eq!(admission.calls.load(Ordering::Relaxed), 2);
    assert_eq!(restored.pending_por_reputation_terminal_count(), 0);
    drop(restored);

    let replay = NodeHandle::new(cfg);
    assert_eq!(replay.pending_por_reputation_terminal_count(), 0);
    assert_eq!(
        replay
            .reconcile_next_por_reputation_terminal(&admission)
            .expect("no work after durable acknowledgement"),
        PorReputationReconcileOutcomeV1::Idle
    );
    assert_eq!(
        admission.calls.load(Ordering::Relaxed),
        2,
        "durable acknowledgement prevents a duplicate native admission"
    );
}

#[test]
fn por_ingestion_status_tracks_failures() {
    let (_dir, handle) = node_with_temp_storage();
    let challenge = por_sample_challenge();
    handle
        .record_por_challenge(&challenge)
        .expect("record challenge");

    let mut verdict = por_sample_verdict(&challenge, [0; 32]);
    verdict.outcome = AuditOutcomeV1::Failed;
    verdict.failure_reason = Some("timeout".to_string());
    verdict.proof_digest = None;
    verdict.decided_at = challenge.deadline_at;
    resign_por_sample_verdict(&mut verdict);
    handle
        .record_por_verdict(
            &verdict,
            &por_sample_auditor_keys(),
            1,
            &SuccessfulPorRepairHandoff,
        )
        .expect("record failure verdict");

    let status = handle
        .por_ingestion_status(&challenge.manifest_digest)
        .expect("status after failure");
    assert_eq!(status.providers.len(), 1);
    let provider = &status.providers[0];
    assert_eq!(provider.pending_challenges, 0);
    assert_eq!(provider.failures_total, 1);
    assert_eq!(provider.consecutive_failures, 1);
    assert_eq!(provider.last_failure_unix, Some(verdict.decided_at));
    assert!(provider.last_success_unix.is_none());
}

#[test]
fn por_ingestion_overview_reports_pending_and_failures() {
    let (_dir, handle) = node_with_temp_storage();
    let challenge = por_sample_challenge();
    handle
        .record_por_challenge(&challenge)
        .expect("record challenge");

    let overview = handle.por_ingestion_overview();
    assert_eq!(overview.len(), 1);
    assert_eq!(overview[0].pending_challenges, 1);
    assert_eq!(overview[0].failures_total, 0);

    let mut verdict = por_sample_verdict(&challenge, [0; 32]);
    verdict.outcome = AuditOutcomeV1::Failed;
    verdict.failure_reason = Some("missed".to_string());
    verdict.proof_digest = None;
    verdict.decided_at = challenge.deadline_at;
    resign_por_sample_verdict(&mut verdict);
    handle
        .record_por_verdict(
            &verdict,
            &por_sample_auditor_keys(),
            1,
            &SuccessfulPorRepairHandoff,
        )
        .expect("record failure verdict");

    let overview_after = handle.por_ingestion_overview();
    assert_eq!(overview_after.len(), 1);
    assert_eq!(overview_after[0].pending_challenges, 0);
    assert_eq!(overview_after[0].failures_total, 1);
    assert_eq!(
        overview_after[0].last_failure_unix,
        Some(verdict.decided_at)
    );
}

#[test]
fn node_handle_gc_evicts_expired_manifest_and_publishes_audit() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = node_with_bulk_gc(cfg);

    let publisher = RecordingPublisher::attach_to(&handle);

    let declaration = capacity_declaration([0xAB; 32], [0xAA; 32], 100, 1, 2);
    let record = capacity_declaration_record(&declaration, 1, Metadata::default());
    handle
        .record_capacity_declaration(&record)
        .expect("record declaration");

    let payload = b"gc-expired-payload";
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let retention_epoch = 1_700_000_000;
    let now_unix = retention_epoch + 10;
    let mut policy = PinPolicy::default();
    policy.retention_epoch = retention_epoch;
    let manifest = manifest_builder_for_plan(payload, &plan)
        .pin_policy(policy)
        .build()
        .expect("manifest");

    let mut reader = payload.as_slice();
    let manifest_id = handle
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("ingest manifest");
    let manifest_digest: [u8; 32] = manifest.digest().expect("digest").into();

    let report = run_test_gc(&handle, now_unix, &empty_finalized_repair_projection());
    assert_eq!(report.evictions.len(), 1);
    assert_eq!(report.freed_bytes, plan.content_length);
    assert!(handle.manifest_metadata(&manifest_id).is_err());

    let payloads = publisher.take();
    let mut gc_events = Vec::new();
    for payload in payloads {
        if let Ok(event) = norito::decode_from_bytes::<GcAuditEventV1>(&payload) {
            gc_events.push(event);
        }
    }
    assert_eq!(gc_events.len(), 1);
    let event = &gc_events[0];
    assert_eq!(event.version, GC_AUDIT_EVENT_VERSION_V1);
    assert_eq!(event.payload.version, GC_AUDIT_PAYLOAD_VERSION_V1);
    assert_eq!(event.payload.manifest_digest, manifest_digest);
    assert_eq!(event.payload.provider_id, declaration.provider_id);
    assert_eq!(event.payload.freed_bytes, plan.content_length);
    assert!(event.payload.blocked_reason.is_none());
}

#[test]
fn gc_eviction_transaction_prepare_checkpoint_failure_prevents_domain_commit() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = node_with_gc(cfg.clone());
    let now_unix = 1_710_000_050;
    let digest = build_manifest_with_retention(
        vec![0x70; 8],
        now_unix - 1,
        b"gc-prepare-checkpoint-failure",
        &handle,
    );
    let manifest_id = hex::encode(digest);
    ensure_test_capacity_provider(&handle);
    let checkpoint_path = auxiliary_runtime_checkpoint_path(cfg.data_dir());
    let committed = fs::read(&checkpoint_path).expect("read committed auxiliary checkpoint");
    fs::remove_file(&checkpoint_path).expect("remove auxiliary checkpoint");
    fs::create_dir(&checkpoint_path).expect("inject auxiliary checkpoint directory");

    let report = run_test_gc(&handle, now_unix, &empty_finalized_repair_projection());
    assert!(report.evictions.is_empty());
    assert_eq!(report.errors, 1);
    assert!(handle.manifest_metadata(&manifest_id).is_ok());
    assert_eq!(handle.storage.as_ref().unwrap().gc_counters(), (0, 0));
    assert_eq!(handle.pending_governance_publication_count(), 0);
    assert!(
        handle
            .gc_eviction_intents
            .read()
            .expect("intent lock")
            .entries
            .is_empty()
    );
    assert!(handle.durability_failure_reason().is_none());

    fs::remove_dir(&checkpoint_path).expect("remove injected checkpoint directory");
    write_local_checkpoint_atomic(&checkpoint_path, &committed)
        .expect("restore committed checkpoint");
    drop(handle);
    let restored = node_with_gc(cfg);
    assert!(restored.manifest_metadata(&manifest_id).is_ok());
    assert_eq!(restored.pending_governance_publication_count(), 0);
}

#[test]
fn gc_eviction_transaction_discards_pre_domain_crash_intent() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = node_with_gc(cfg.clone());
    let now_unix = 1_710_000_100;
    let digest =
        build_manifest_with_retention(vec![0x71; 8], now_unix - 1, b"gc-pre-domain-crash", &handle);
    let manifest_id = hex::encode(digest);
    let storage = handle.storage.as_ref().expect("storage backend");
    let target = storage.manifest(&manifest_id).expect("GC target");
    {
        let (_gc_guard, _drain_guard, intent) =
            prepare_test_gc_eviction_intent(&handle, storage, &target, now_unix);
        assert_eq!(intent.reserved_outbox_slots, 1);
    }
    assert_eq!(
        handle
            .gc_eviction_intents
            .read()
            .expect("intent lock")
            .entries
            .len(),
        1
    );
    assert_eq!(handle.pending_governance_publication_count(), 0);
    assert!(storage.manifest(&manifest_id).is_some());
    drop(target);
    drop(handle);

    let restored = node_with_gc(cfg);
    assert!(restored.manifest_metadata(&manifest_id).is_ok());
    assert_eq!(restored.storage.as_ref().unwrap().gc_counters(), (0, 0));
    assert_eq!(restored.pending_governance_publication_count(), 0);
    assert!(
        restored
            .gc_eviction_intents
            .read()
            .expect("restored intent lock")
            .entries
            .is_empty()
    );
    assert!(
        restored
            .gc_eviction_audit_links
            .read()
            .expect("restored link lock")
            .is_empty()
    );
}

#[test]
fn gc_eviction_transaction_fail_closes_storage_generation_drift() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = node_with_gc(cfg.clone());
    let now_unix = 1_710_000_150;
    let digest = build_manifest_with_retention(
        vec![0x7B; 8],
        now_unix - 1,
        b"gc-generation-drift-target",
        &handle,
    );
    let manifest_id = hex::encode(digest);
    let storage = handle.storage.as_ref().expect("storage backend");
    let target = storage.manifest(&manifest_id).expect("GC target");
    let (gc_guard, drain_guard, intent) =
        prepare_test_gc_eviction_intent(&handle, storage, &target, now_unix);
    build_manifest_with_retention(
        vec![0x7C; 8],
        now_unix + 100,
        b"gc-generation-drift-interloper",
        &handle,
    );

    let error = handle
        .settle_gc_eviction_intent_against_storage(&gc_guard, &drain_guard, storage, &intent, true)
        .expect_err("unexpected storage generation must fail closed");
    assert!(error.to_string().contains("storage generation drift"));
    assert!(handle.durability_failure_reason().is_some());
    assert!(storage.manifest(&manifest_id).is_some());
    assert_eq!(storage.gc_counters(), (0, 0));
    assert_eq!(handle.pending_governance_publication_count(), 0);
    assert_eq!(
        handle
            .gc_eviction_intents
            .read()
            .expect("intent lock")
            .entries
            .len(),
        1
    );
    drop(drain_guard);
    drop(gc_guard);
    drop(target);
    drop(handle);

    let error = try_node_with_gc(cfg).expect_err("ambiguous GC generation must also fail startup");
    assert!(error.to_string().contains("storage generation drift"));
}

#[test]
fn gc_eviction_transaction_recovers_post_domain_crash_exactly_once() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = node_with_gc(cfg.clone());
    let now_unix = 1_710_000_200;
    let payload = b"gc-post-domain-crash";
    let digest = build_manifest_with_retention(vec![0x72; 8], now_unix - 1, payload, &handle);
    let manifest_id = hex::encode(digest);
    let storage = handle.storage.as_ref().expect("storage backend");
    let target = storage.manifest(&manifest_id).expect("GC target");
    {
        let (_gc_guard, _drain_guard, _intent) =
            prepare_test_gc_eviction_intent(&handle, storage, &target, now_unix);
        assert_eq!(
            storage
                .evict_manifest(&manifest_id)
                .expect("commit storage eviction"),
            u64::try_from(payload.len()).unwrap()
        );
    }
    assert_eq!(storage.gc_counters(), (payload.len() as u64, 1));
    assert_eq!(handle.pending_governance_publication_count(), 0);
    drop(target);
    drop(handle);

    let restored = node_with_gc(cfg.clone());
    assert!(restored.manifest_metadata(&manifest_id).is_err());
    assert_eq!(restored.pending_governance_publication_count(), 1);
    assert_eq!(
        restored
            .gc_eviction_audit_links
            .read()
            .expect("link lock")
            .len(),
        1
    );
    assert!(
        restored
            .gc_eviction_intents
            .read()
            .expect("intent lock")
            .entries
            .is_empty()
    );
    let publisher = Arc::new(RecordingPublisher::default());
    restored
        .try_set_governance_publisher(publisher.clone())
        .expect("publish recovered GC audit");
    let published = publisher.take();
    assert_eq!(published.len(), 1);
    let audit: GcAuditEventV1 =
        norito::decode_from_bytes(&published[0]).expect("decode recovered GC audit");
    audit.validate().expect("recovered audit validates");
    assert_eq!(audit.payload.manifest_digest, digest);
    assert_eq!(audit.payload.freed_bytes, payload.len() as u64);
    drop(restored);

    let acknowledged = node_with_gc(cfg);
    assert_eq!(acknowledged.pending_governance_publication_count(), 0);
    assert_eq!(
        acknowledged.storage.as_ref().unwrap().gc_counters(),
        (payload.len() as u64, 1)
    );
    assert_eq!(
        acknowledged
            .gc_eviction_audit_links
            .read()
            .expect("acknowledged link lock")
            .len(),
        1
    );
}

#[test]
fn gc_eviction_transaction_finalization_checkpoint_failure_fail_stops_and_recovers() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = node_with_gc(cfg.clone());
    let now_unix = 1_710_000_250;
    let payload = b"gc-finalization-checkpoint-failure";
    let digest = build_manifest_with_retention(vec![0x7A; 8], now_unix - 1, payload, &handle);
    let manifest_id = hex::encode(digest);
    let storage = handle.storage.as_ref().expect("storage backend");
    let target = storage.manifest(&manifest_id).expect("GC target");
    let (gc_guard, drain_guard, intent) =
        prepare_test_gc_eviction_intent(&handle, storage, &target, now_unix);
    let checkpoint_path = auxiliary_runtime_checkpoint_path(cfg.data_dir());
    let prepared = fs::read(&checkpoint_path).expect("read prepared GC checkpoint");
    assert_eq!(
        storage
            .evict_manifest(&manifest_id)
            .expect("commit storage eviction"),
        payload.len() as u64
    );
    fs::remove_file(&checkpoint_path).expect("remove prepared auxiliary checkpoint");
    fs::create_dir(&checkpoint_path).expect("inject auxiliary checkpoint directory");

    let error = handle
        .settle_gc_eviction_intent_against_storage(&gc_guard, &drain_guard, storage, &intent, true)
        .expect_err("GC publication checkpoint failure must surface");
    assert!(
        error
            .to_string()
            .contains("storage state may have committed without its audit publication")
    );
    assert!(handle.durability_failure_reason().is_some());
    assert_eq!(handle.pending_governance_publication_count(), 0);
    assert_eq!(
        handle
            .gc_eviction_intents
            .read()
            .expect("rolled-back intent lock")
            .entries
            .len(),
        1
    );
    assert!(
        handle
            .gc_eviction_audit_links
            .read()
            .expect("rolled-back link lock")
            .is_empty()
    );
    drop(drain_guard);
    drop(gc_guard);
    let publisher = Arc::new(RecordingPublisher::default());
    assert!(
        handle
            .try_set_governance_publisher(publisher.clone())
            .is_err()
    );
    assert!(publisher.take().is_empty());

    drop(target);
    fs::remove_dir(&checkpoint_path).expect("remove injected checkpoint directory");
    write_local_checkpoint_atomic(&checkpoint_path, &prepared)
        .expect("restore prepared GC checkpoint");
    drop(handle);

    let restored = node_with_gc(cfg);
    assert!(restored.manifest_metadata(&manifest_id).is_err());
    assert_eq!(restored.storage.as_ref().unwrap().gc_counters().1, 1);
    assert_eq!(restored.pending_governance_publication_count(), 1);
    assert!(
        restored
            .gc_eviction_intents
            .read()
            .expect("restored intent lock")
            .entries
            .is_empty()
    );
    assert_eq!(
        restored
            .gc_eviction_audit_links
            .read()
            .expect("restored link lock")
            .len(),
        1
    );
}

#[test]
fn gc_eviction_transaction_reservation_survives_full_outbox_restart() {
    let (base, _dir) = storage_config_with_temp_dir();
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(base.data_dir().clone())
        .runtime_retention(RuntimeRetentionPolicy::new(1, 2, 2 * 1024 * 1024))
        .build();
    let handle = node_with_gc(cfg.clone());
    let now_unix = 1_710_000_300;
    let digest = build_manifest_with_retention(
        vec![0x73; 8],
        now_unix - 1,
        b"gc-full-outbox-restart",
        &handle,
    );
    let manifest_id = hex::encode(digest);
    let issuance = proof_token_issuance_fixture();
    handle
        .publish_proof_token_issuance(issuance)
        .expect("occupy first outbox slot");
    let storage = handle.storage.as_ref().expect("storage backend");
    let target = storage.manifest(&manifest_id).expect("GC target");
    {
        let (_gc_guard, _drain_guard, _intent) =
            prepare_test_gc_eviction_intent(&handle, storage, &target, now_unix);

        let mut competing = proof_token_issuance_fixture();
        competing.token_id = [0xD1; 16];
        competing.token_blake3 = [0xD2; 32];
        let error = handle
            .enqueue_governance_outbox(
                GovernanceOutboxKindV1::ProofTokenIssuance,
                norito::to_bytes(&competing).expect("encode competing publication"),
            )
            .expect_err("competing publication cannot consume GC reservation");
        assert!(error.to_string().contains("slots are reserved"));
        storage
            .evict_manifest(&manifest_id)
            .expect("commit storage eviction");
    }
    assert_eq!(handle.pending_governance_publication_count(), 1);
    drop(target);
    drop(handle);

    let restored = node_with_gc(cfg.clone());
    assert_eq!(restored.pending_governance_publication_count(), 2);
    assert!(
        restored
            .gc_eviction_intents
            .read()
            .expect("restored intent lock")
            .entries
            .is_empty()
    );
    let publisher = Arc::new(RecordingPublisher::default());
    restored
        .try_set_governance_publisher(publisher.clone())
        .expect("drain full recovered outbox");
    assert_eq!(publisher.take().len(), 2);
    drop(restored);

    let acknowledged = node_with_gc(cfg);
    assert_eq!(acknowledged.pending_governance_publication_count(), 0);
    assert_eq!(acknowledged.storage.as_ref().unwrap().gc_counters().1, 1);
}

#[test]
fn gc_eviction_transaction_rejects_intent_binding_and_counter_tampering() {
    for tamper_counter in [false, true] {
        let (cfg, _dir) = storage_config_with_temp_dir();
        let handle = node_with_gc(cfg.clone());
        let now_unix = if tamper_counter {
            1_710_000_401
        } else {
            1_710_000_400
        };
        let digest = build_manifest_with_retention(
            vec![if tamper_counter { 0x75 } else { 0x74 }; 8],
            now_unix - 1,
            if tamper_counter {
                b"gc-counter-tamper".as_slice()
            } else {
                b"gc-binding-tamper".as_slice()
            },
            &handle,
        );
        let manifest_id = hex::encode(digest);
        let storage = handle.storage.as_ref().expect("storage backend");
        let target = storage.manifest(&manifest_id).expect("GC target");
        {
            let (_gc_guard, _drain_guard, _intent) =
                prepare_test_gc_eviction_intent(&handle, storage, &target, now_unix);
        }
        let path = auxiliary_runtime_checkpoint_path(cfg.data_dir());
        let bytes = fs::read(&path).expect("read GC intent checkpoint");
        let mut checkpoint: AuxiliaryRuntimeCheckpointV3 =
            norito::decode_from_bytes(&bytes).expect("decode GC intent checkpoint");
        let intent = checkpoint
            .gc_eviction_intents
            .first_mut()
            .expect("GC intent");
        if tamper_counter {
            intent.storage_after.gc_evictions_total =
                intent.storage_after.gc_evictions_total.saturating_add(1);
            intent.binding_digest =
                gc_eviction_intent_binding_digest(intent).expect("rebind forged intent");
        } else {
            intent.binding_digest[0] ^= 0x80;
        }
        write_local_checkpoint_atomic(
            &path,
            &norito::to_bytes(&checkpoint).expect("encode tampered GC checkpoint"),
        )
        .expect("write tampered GC checkpoint");
        drop(target);
        drop(handle);

        let error = try_node_with_gc(cfg).expect_err("tampered GC intent must fail startup");
        let message = error.to_string();
        assert!(
            message.contains("binding digest mismatch") || message.contains("one exact eviction"),
            "unexpected error: {message}"
        );
    }
}

#[test]
fn gc_eviction_transaction_rejects_acknowledged_link_counter_tampering() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = node_with_gc(cfg.clone());
    let now_unix = 1_710_000_500;
    build_manifest_with_retention(
        vec![0x76; 8],
        now_unix - 1,
        b"gc-link-counter-tamper",
        &handle,
    );
    let publisher = Arc::new(RecordingPublisher::default());
    handle
        .try_set_governance_publisher(publisher)
        .expect("install publisher");
    let report = run_test_gc(&handle, now_unix, &empty_finalized_repair_projection());
    assert_eq!(report.evictions.len(), 1);
    assert_eq!(handle.pending_governance_publication_count(), 0);
    let path = auxiliary_runtime_checkpoint_path(cfg.data_dir());
    let bytes = fs::read(&path).expect("read linked GC checkpoint");
    let mut checkpoint: AuxiliaryRuntimeCheckpointV3 =
        norito::decode_from_bytes(&bytes).expect("decode linked GC checkpoint");
    let link = checkpoint
        .gc_eviction_audit_links
        .first_mut()
        .expect("GC audit link");
    link.storage_gc_evictions_total = link.storage_gc_evictions_total.saturating_add(1);
    link.binding_digest = gc_eviction_audit_link_binding_digest(link);
    write_local_checkpoint_atomic(
        &path,
        &norito::to_bytes(&checkpoint).expect("encode forged GC link checkpoint"),
    )
    .expect("write forged GC link checkpoint");
    drop(handle);

    let error =
        try_node_with_gc(cfg).expect_err("forged GC storage counter linkage must fail startup");
    assert!(error.to_string().contains("storage counter generation"));
}

#[test]
fn gc_blocks_shared_chunks_with_zero_byte_audit() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = node_with_gc(cfg);
    let now_unix = 1_710_000_600;
    let payload = b"gc-shared-chunk-zero-byte-audit";
    build_manifest_with_retention(vec![0x76; 8], now_unix + 60, payload, &handle);
    build_manifest_with_retention(vec![0x77; 8], now_unix - 1, payload, &handle);

    let report = run_test_gc(&handle, now_unix, &empty_finalized_repair_projection());
    assert_eq!(report.errors, 0);
    assert!(report.evictions.is_empty());
    assert_eq!(report.freed_bytes, 0);
    assert!(
        report
            .skipped
            .iter()
            .any(|skip| skip.reason == GC_AUDIT_BLOCKED_SHARED_CHUNKS_V1)
    );
    assert_eq!(handle.storage.as_ref().unwrap().gc_counters(), (0, 0));
    let outbox = handle.governance_outbox.read().expect("outbox lock");
    let entry = outbox.entries.values().next().expect("GC audit entry");
    let audit: GcAuditEventV1 =
        norito::decode_from_bytes(&entry.payload_bytes).expect("decode zero-byte audit");
    audit.validate().expect("zero-byte GC audit validates");
    assert_eq!(audit.payload.freed_bytes, 0);
    assert_eq!(
        audit.payload.blocked_reason.as_deref(),
        Some(GC_AUDIT_BLOCKED_SHARED_CHUNKS_V1)
    );
}

#[test]
fn gc_eviction_transaction_publisher_failure_retries_durable_audit() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = node_with_gc(cfg.clone());
    let now_unix = 1_710_000_700;
    build_manifest_with_retention(vec![0x78; 8], now_unix - 1, b"gc-publisher-retry", &handle);
    let failing = Arc::new(FailingPublisher::default());
    handle
        .try_set_governance_publisher(failing.clone())
        .expect("install initially idle failing publisher");

    let report = run_test_gc(&handle, now_unix, &empty_finalized_repair_projection());
    assert_eq!(report.evictions.len(), 1);
    assert_eq!(report.errors, 1);
    assert!(failing.attempts() >= 1);
    assert_eq!(handle.pending_governance_publication_count(), 1);
    handle.clear_governance_publisher();
    let recording = Arc::new(RecordingPublisher::default());
    handle
        .try_set_governance_publisher(recording.clone())
        .expect("retry durable GC audit");
    assert_eq!(recording.take().len(), 1);
    assert_eq!(handle.pending_governance_publication_count(), 0);
    drop(handle);

    let restored = node_with_gc(cfg);
    assert_eq!(restored.storage.as_ref().unwrap().gc_counters().1, 1);
    assert_eq!(
        restored
            .gc_eviction_audit_links
            .read()
            .expect("restored link lock")
            .len(),
        1
    );
}

#[test]
fn gc_eviction_transaction_serializes_concurrent_sweeps() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = node_with_gc(cfg);
    let now_unix = 1_710_000_800;
    for index in 0_u8..4 {
        let payload = vec![0x80 + index; 32];
        build_manifest_with_retention(vec![0x80 + index; 8], now_unix - 1, &payload, &handle);
    }
    let barrier = Arc::new(Barrier::new(8));
    let workers = (0..8)
        .map(|_| {
            let handle = handle.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                run_test_gc(&handle, now_unix, &empty_finalized_repair_projection())
            })
        })
        .collect::<Vec<_>>();
    let reports = workers
        .into_iter()
        .map(|worker| worker.join().expect("GC worker joins"))
        .collect::<Vec<_>>();
    assert_eq!(
        reports
            .iter()
            .map(|report| report.evictions.len())
            .sum::<usize>(),
        4
    );
    assert_eq!(reports.iter().map(|report| report.errors).sum::<u32>(), 0);
    let storage = handle.storage.as_ref().expect("storage backend");
    assert_eq!(storage.manifest_count(), 0);
    assert_eq!(storage.gc_counters(), (128, 4));
    assert_eq!(handle.pending_governance_publication_count(), 4);
    assert_eq!(
        handle
            .gc_eviction_audit_links
            .read()
            .expect("link lock")
            .len(),
        4
    );
}

#[test]
fn gc_blocked_audit_full_outbox_is_reported_without_eviction() {
    let (base, _dir) = storage_config_with_temp_dir();
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(base.data_dir().clone())
        .runtime_retention(RuntimeRetentionPolicy::new(1, 1, 2 * 1024 * 1024))
        .build();
    let handle = node_with_gc(cfg);
    handle
        .publish_proof_token_issuance(proof_token_issuance_fixture())
        .expect("fill governance outbox");
    let now_unix = 1_710_000_900;
    let payload = b"gc-blocked-full-outbox";
    let first = build_manifest_with_retention(vec![0x91; 8], now_unix - 1, payload, &handle);
    let second = build_manifest_with_retention(vec![0x92; 8], now_unix - 1, payload, &handle);

    let report = run_test_gc(&handle, now_unix, &empty_finalized_repair_projection());
    assert!(report.evictions.is_empty());
    assert_eq!(report.errors, 1);
    assert!(
        report
            .skipped
            .iter()
            .any(|skip| skip.reason == GC_AUDIT_BLOCKED_SHARED_CHUNKS_V1)
    );
    assert!(handle.manifest_metadata(&hex::encode(first)).is_ok());
    assert!(handle.manifest_metadata(&hex::encode(second)).is_ok());
    assert_eq!(handle.storage.as_ref().unwrap().gc_counters(), (0, 0));
    assert_eq!(handle.pending_governance_publication_count(), 1);
}

#[test]
fn node_handle_reconciliation_emits_report() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = NodeHandle::new_with_policies(cfg, enabled_repair_config(1), GcConfig::default());

    let publisher = RecordingPublisher::attach_to(&handle);

    let declaration = capacity_declaration([0x11; 32], [0x22; 32], 100, 1, 2);
    let record = capacity_declaration_record(&declaration, 1, Metadata::default());
    handle
        .record_capacity_declaration(&record)
        .expect("record declaration");

    let payload = b"reconciliation-payload";
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let mut policy = PinPolicy::default();
    policy.retention_epoch = 1_700_000_000;
    let manifest = manifest_builder_for_plan(payload, &plan)
        .pin_policy(policy)
        .build()
        .expect("manifest");
    let manifest_digest: [u8; 32] = manifest.digest().expect("digest").into();
    let mut reader = payload.as_slice();
    handle
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("ingest manifest");

    let repair_projection = finalized_repair_projection(vec![active_native_repair_task(
        manifest_digest,
        declaration.provider_id,
    )]);
    publisher.take();

    let now_unix = 1_700_000_200;
    let reconciliation = handle
        .run_reconciliation_once(now_unix, &repair_projection)
        .expect("reconciliation report");
    assert_eq!(
        reconciliation.version,
        SORAFS_RECONCILIATION_REPORT_VERSION_V1
    );
    assert_eq!(reconciliation.provider_id, declaration.provider_id);
    assert_eq!(reconciliation.generated_at_unix, now_unix);
    assert_eq!(reconciliation.repair_task_count, 1);
    assert_eq!(reconciliation.retention_manifest_count, 1);
    assert_eq!(reconciliation.gc_evictions_total, 0);
    assert_eq!(reconciliation.gc_freed_bytes_total, 0);
    assert_eq!(reconciliation.divergence_count, 0);
    assert!(reconciliation.appeal_finance.is_none());

    let payloads = publisher.take();
    let decoded = payloads
        .iter()
        .find_map(|payload| norito::decode_from_bytes::<SorafsReconciliationReportV1>(payload).ok())
        .expect("reconciliation payload");
    assert_eq!(decoded, reconciliation);

    let reconciliation_again = handle
        .run_reconciliation_once(now_unix, &repair_projection)
        .expect("reconciliation report");
    assert_eq!(
        reconciliation_again.repair_snapshot_hash,
        reconciliation.repair_snapshot_hash
    );
    assert_eq!(
        reconciliation_again.retention_snapshot_hash,
        reconciliation.retention_snapshot_hash
    );
    assert_eq!(
        reconciliation_again.gc_snapshot_hash,
        reconciliation.gc_snapshot_hash
    );
}

fn reconciliation_handle_with_governance(root: &Path) -> NodeHandle {
    let signer = Arc::new(TestGovernanceDagSigner::new());
    let cfg = with_test_signed_governance_config(
        StorageConfig::builder()
            .enabled(true)
            .data_dir(root.join("storage")),
        root,
    )
    .build();
    let handle = NodeHandle::try_new_with_policies_and_runtime_deps(
        cfg,
        enabled_repair_config(1),
        GcConfig::default(),
        test_governance_runtime_deps(signer),
    )
    .expect("runtime-signed governance publisher");
    ensure_test_capacity_provider(&handle);
    assert!(handle.has_governance_publisher());
    handle
}

fn weekly_rollup_publish_index_entry(root: &Path) -> JsonValue {
    let index_path = root.join("governance").join("publish-index.json");
    let index = norito::json::from_slice::<JsonValue>(
        &fs::read(&index_path).expect("read governance publish index"),
    )
    .expect("decode governance publish index");
    index
        .get("entries")
        .and_then(JsonValue::as_array)
        .expect("governance publish-index entries")
        .iter()
        .find(|entry| {
            entry.get("payload_kind").and_then(JsonValue::as_str)
                == Some("appeal_finance_weekly_rollup")
        })
        .cloned()
        .expect("weekly rollup publish-index entry")
}

fn indexed_governance_artifact(root: &Path, entry: &JsonValue, field: &str) -> PathBuf {
    let relative = entry
        .get(field)
        .and_then(JsonValue::as_str)
        .expect("governance artifact path");
    root.join("governance").join(relative)
}

fn rewrite_test_digest_sidecar(path: &Path) {
    let bytes = fs::read(path).expect("read governance artifact");
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map_or_else(
            || "blake3".to_string(),
            |extension| format!("{extension}.blake3"),
        );
    fs::write(
        path.with_extension(extension),
        format!("{}\n", blake3::hash(&bytes).to_hex()),
    )
    .expect("rewrite governance artifact digest");
}

#[test]
fn node_handle_reconciliation_includes_appeal_finance_rollups() {
    let (_temp_dir, root) = canonical_temp_dir();
    let handle = reconciliation_handle_with_governance(&root);

    let rollup = appeal_finance_weekly_rollup_fixture();
    handle
        .publish_appeal_finance_weekly_rollup(rollup.clone())
        .expect("publish appeal finance weekly rollup");

    let reconciliation = handle
        .run_reconciliation_once(1_700_000_300, &empty_finalized_repair_projection())
        .expect("reconciliation report");
    let appeal_finance = reconciliation
        .appeal_finance
        .as_ref()
        .expect("appeal finance reconciliation summary");
    assert_eq!(appeal_finance.rollup_count, 1);
    assert_ne!(appeal_finance.rollup_snapshot_hash, [0u8; 32]);
    assert_eq!(appeal_finance.source_report_count, rollup.report_count);
    assert_eq!(appeal_finance.case_count, rollup.case_count);
    assert_eq!(appeal_finance.total_treasury_xor, rollup.total_treasury_xor);
    assert_eq!(
        appeal_finance.total_rewards_forfeited_treasury_xor,
        rollup.total_rewards_forfeited_treasury_xor
    );
}

#[test]
fn node_handle_reconciliation_ignores_tampered_rollup_json_mirror() {
    let (_temp_dir, root) = canonical_temp_dir();
    let handle = reconciliation_handle_with_governance(&root);
    let rollup = appeal_finance_weekly_rollup_fixture();
    handle
        .publish_appeal_finance_weekly_rollup(rollup.clone())
        .expect("publish appeal finance weekly rollup");

    let index_entry = weekly_rollup_publish_index_entry(&root);
    let json_path = indexed_governance_artifact(&root, &index_entry, "json_path");
    fs::write(
        &json_path,
        br#"{"metadata":{"cycle":"2099-W52","report_count":999999,"case_count":999999,"total_treasury_xor":"999999999","total_rewards_forfeited_treasury_xor":"999999999"}}"#,
    )
    .expect("replace display-only rollup JSON");
    rewrite_test_digest_sidecar(&json_path);

    let reconciliation = handle
        .run_reconciliation_once(1_700_000_301, &empty_finalized_repair_projection())
        .expect("reconciliation authenticates the signed canonical rollup");
    let summary = reconciliation
        .appeal_finance
        .expect("appeal finance reconciliation summary");
    assert_eq!(summary.rollup_count, 1);
    assert_eq!(summary.source_report_count, rollup.report_count);
    assert_eq!(summary.case_count, rollup.case_count);
    assert_eq!(summary.total_treasury_xor, rollup.total_treasury_xor);
    assert_eq!(
        summary.total_rewards_forfeited_treasury_xor,
        rollup.total_rewards_forfeited_treasury_xor
    );
}

#[test]
fn node_handle_reconciliation_rejects_rollup_source_substitution() {
    let (_temp_dir, root) = canonical_temp_dir();
    let handle = reconciliation_handle_with_governance(&root);
    handle
        .publish_appeal_finance_weekly_rollup(appeal_finance_weekly_rollup_fixture())
        .expect("publish appeal finance weekly rollup");

    let index_entry = weekly_rollup_publish_index_entry(&root);
    let encoded_path = indexed_governance_artifact(&root, &index_entry, "encoded_path");
    let mut encoded = fs::read(&encoded_path).expect("read canonical weekly rollup");
    let last = encoded.last_mut().expect("weekly rollup is not empty");
    *last ^= 1;
    fs::write(&encoded_path, encoded).expect("substitute canonical weekly rollup");
    rewrite_test_digest_sidecar(&encoded_path);

    let error = handle
        .run_reconciliation_once(1_700_000_302, &empty_finalized_repair_projection())
        .expect_err("signed source substitution must fail closed");
    let message = match error {
        ReconciliationError::AppealFinance(message) => message,
        other => panic!("unexpected reconciliation error: {other}"),
    };
    assert!(
        message.contains("source payload"),
        "unexpected source-substitution error: {message}"
    );
}

#[test]
fn reconciliation_without_provider_binding_fails_without_publication() {
    let (_dir, handle) = node_with_temp_storage();
    let publisher = Arc::new(RecordingPublisher::default());
    handle.set_governance_publisher(publisher.clone());

    let error = handle
        .run_reconciliation_once(1_700_000_301, &empty_finalized_repair_projection())
        .expect_err("unbound reconciliation must fail closed");

    assert!(matches!(
        error,
        ReconciliationError::ProviderBindingUnavailable
    ));
    assert!(publisher.take().is_empty());
    assert_eq!(handle.pending_governance_publication_count(), 0);
}

#[test]
fn appeal_finance_exact_addition_normalizes_scale() {
    let sum = xor("420")
        .checked_add(&xor("80.2500"))
        .expect("exact XOR sum");

    assert_eq!(sum, xor("500.25"));
}

#[test]
fn node_handle_gc_skips_manifest_with_active_repair_task() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = node_with_bulk_gc(cfg);
    let provider_id = ensure_test_capacity_provider(&handle);

    let payload = b"gc-repair-blocked";
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let retention_epoch = 1_700_000_000;
    let now_unix = retention_epoch + 10;
    let mut policy = PinPolicy::default();
    policy.retention_epoch = retention_epoch;
    let manifest = manifest_builder_for_plan(payload, &plan)
        .pin_policy(policy)
        .build()
        .expect("manifest");

    let mut reader = payload.as_slice();
    let manifest_id = handle
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("ingest manifest");
    let manifest_digest: [u8; 32] = manifest.digest().expect("digest").into();

    let repair_projection = finalized_repair_projection(vec![active_native_repair_task(
        manifest_digest,
        provider_id,
    )]);
    let report = run_test_gc(&handle, now_unix, &repair_projection);
    assert!(report.evictions.is_empty());
    assert!(
        report
            .skipped
            .iter()
            .any(|skip| skip.reason == "repair_active")
    );
    assert!(handle.manifest_metadata(&manifest_id).is_ok());
}

#[test]
fn node_handle_gc_blocks_shared_chunks_and_records_metrics() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = node_with_bulk_gc(cfg);

    let payload = b"shared-chunk-payload";
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let retention_epoch = 1_700_000_000;
    let now_unix = retention_epoch + 10;
    let mut policy = PinPolicy::default();
    policy.retention_epoch = retention_epoch;

    let manifest_a = manifest_builder_for_plan(payload, &plan)
        .add_metadata("test.fixture_id", "gc-shared-a")
        .pin_policy(policy.clone())
        .build()
        .expect("manifest a");
    let manifest_b = manifest_builder_for_plan(payload, &plan)
        .add_metadata("test.fixture_id", "gc-shared-b")
        .pin_policy(policy)
        .build()
        .expect("manifest b");

    let mut reader = payload.as_slice();
    handle
        .ingest_manifest(&manifest_a, &plan, &mut reader)
        .expect("ingest manifest a");
    let mut reader = payload.as_slice();
    handle
        .ingest_manifest(&manifest_b, &plan, &mut reader)
        .expect("ingest manifest b");

    let metrics = global_or_default();
    let before = metrics
        .torii_sorafs_gc_blocked_total
        .with_label_values(&["shared_chunks"])
        .get();

    let report = run_test_gc(&handle, now_unix, &empty_finalized_repair_projection());
    assert!(report.evictions.is_empty());
    assert!(
        report
            .skipped
            .iter()
            .any(|skip| skip.reason == "shared_chunks")
    );

    let after = metrics
        .torii_sorafs_gc_blocked_total
        .with_label_values(&["shared_chunks"])
        .get();
    assert!(after >= before.saturating_add(1));
}

#[test]
fn node_handle_reflects_config() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = NodeHandle::new(cfg.clone());

    assert!(handle.is_enabled());
    let observed = handle.config();
    assert_eq!(observed.enabled(), cfg.enabled());
    assert_eq!(observed.data_dir(), cfg.data_dir());
    assert_eq!(observed.max_capacity_bytes().0, cfg.max_capacity_bytes().0);
    assert_eq!(observed.max_parallel_fetches(), cfg.max_parallel_fetches());
    assert_eq!(observed.max_pins(), cfg.max_pins());
    assert_eq!(
        observed.por_sample_interval_secs(),
        cfg.por_sample_interval_secs()
    );
    assert_eq!(observed.alias(), cfg.alias());
    assert_eq!(observed.adverts().topics(), cfg.adverts().topics());
    assert!(handle.storage().is_some());
    assert!(handle.pdp_provider_protocol().is_some());
}

#[test]
fn node_handle_is_disabled_when_backend_is_unavailable() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let mut handle = NodeHandle::new(cfg);

    handle.storage = None;

    assert!(!handle.is_enabled());
}

#[test]
fn node_handle_threads_repair_and_gc_config() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let actual_repair = iroha_config::parameters::actual::SorafsRepair {
        enabled: true,
        claim_ttl_secs: 900,
        heartbeat_interval_secs: 45,
        max_attempts: 6,
        worker_concurrency: 9,
    };

    let actual_gc = iroha_config::parameters::actual::SorafsGc {
        enabled: true,
        interval_secs: 300,
        max_deletions_per_run: 2_000,
        retention_grace_secs: 86_400,
        ..Default::default()
    };

    let repair_cfg = RepairConfig::from(&actual_repair);
    let gc_cfg = GcConfig::from(&actual_gc);
    let handle = NodeHandle::new_with_policies(cfg, repair_cfg.clone(), gc_cfg.clone());

    assert!(handle.repair_config().enabled());
    assert_eq!(handle.repair_config().claim_ttl_secs(), 900);
    assert_eq!(handle.repair_config().heartbeat_interval_secs(), 45);
    assert_eq!(handle.repair_config().max_attempts(), 6);
    assert_eq!(handle.repair_config().worker_concurrency(), 9);

    assert!(handle.gc_config().enabled());
    assert_eq!(handle.gc_config().interval_secs(), 300);
    assert_eq!(handle.gc_config().max_deletions_per_run(), 2_000);
    assert_eq!(handle.gc_config().retention_grace_secs(), 86_400);
}

#[test]
fn native_repair_config_fails_startup_outside_consensus_and_resource_bounds() {
    let baseline = iroha_config::parameters::actual::SorafsRepair {
        enabled: true,
        claim_ttl_secs: 2,
        heartbeat_interval_secs: 1,
        max_attempts: 1,
        worker_concurrency: 1,
    };
    let mut invalid = Vec::new();

    let mut lease_too_small = baseline;
    lease_too_small.claim_ttl_secs = 0;
    invalid.push(("claim_ttl_secs", lease_too_small));
    let mut lease_overflow = baseline;
    lease_overflow.claim_ttl_secs = u64::MAX;
    invalid.push(("overflows", lease_overflow));
    let mut renewal_zero = baseline;
    renewal_zero.heartbeat_interval_secs = 0;
    invalid.push(("heartbeat_interval_secs", renewal_zero));
    let mut renewal_not_below = baseline;
    renewal_not_below.heartbeat_interval_secs = renewal_not_below.claim_ttl_secs;
    invalid.push(("strictly below", renewal_not_below));
    let mut attempts_zero = baseline;
    attempts_zero.max_attempts = 0;
    invalid.push(("max_attempts", attempts_zero));
    let mut attempts_large = baseline;
    attempts_large.max_attempts =
        iroha_config::parameters::defaults::sorafs::repair::MAX_ATTEMPTS_LIMIT + 1;
    invalid.push(("max_attempts", attempts_large));
    let mut concurrency_zero = baseline;
    concurrency_zero.worker_concurrency = 0;
    invalid.push(("worker_concurrency", concurrency_zero));
    let mut concurrency_large = baseline;
    concurrency_large.worker_concurrency =
        iroha_config::parameters::defaults::sorafs::repair::WORKER_CONCURRENCY_LIMIT + 1;
    invalid.push(("worker_concurrency", concurrency_large));
    let mut disabled_but_consumed = baseline;
    disabled_but_consumed.enabled = false;
    disabled_but_consumed.max_attempts = 0;
    invalid.push(("max_attempts", disabled_but_consumed));

    let temp = tempfile::tempdir().expect("temp dir");
    for (expected, repair) in invalid {
        let config = StorageConfig::builder()
            .enabled(false)
            .data_dir(temp.path().join(expected))
            .build();
        let error = NodeHandle::try_new_with_policies(
            config,
            RepairConfig::from(repair),
            GcConfig::default(),
        )
        .expect_err("invalid enabled native repair config must fail startup");
        assert!(matches!(error, NodeInitError::NativeRepairConfig { .. }));
        assert!(error.to_string().contains(expected), "{error}");
    }

    let maximum = iroha_config::parameters::actual::SorafsRepair {
        claim_ttl_secs: REPAIR_LEDGER_MAX_LEASE_MS_V1 / 1_000,
        heartbeat_interval_secs: REPAIR_LEDGER_MAX_LEASE_MS_V1 / 1_000 - 1,
        ..baseline
    };
    validate_native_repair_config(&RepairConfig::from(maximum))
        .expect("maximum bounded native lease config is accepted");
}

#[test]
fn node_handle_records_capacity_declaration() {
    let (_dir, handle) = node_with_temp_storage();

    let declaration = capacity_declaration([0x11; 32], [0xAA; 32], 100, 1, 2);
    let record = capacity_declaration_record(&declaration, 1, Metadata::default());

    handle
        .record_capacity_declaration(&record)
        .expect("record declaration");

    let usage = handle.capacity_usage();
    assert_eq!(usage.provider_id, Some([0x11; 32]));
    assert_eq!(usage.committed_total_gib, 100);
    assert_eq!(usage.available_total_gib, 100);

    let telemetry = handle
        .build_capacity_telemetry()
        .expect("telemetry accumulator present")
        .expect("telemetry payload");
    assert_eq!(telemetry.declared_capacity_gib, 100);
    assert_eq!(telemetry.utilised_capacity_gib, 0);
    assert_eq!(telemetry.successful_replications, 0);
}

#[test]
fn node_handle_completes_replication_order() {
    let (_dir, handle) = node_with_temp_storage();

    let declaration = capacity_declaration([0x22; 32], [0xAA; 32], 200, 1, 100);
    let record = capacity_declaration_record(&declaration, 1, Metadata::default());

    handle
        .record_capacity_declaration(&record)
        .expect("record declaration");

    let order = replication_order_fixture(declaration.provider_id, [0x99; 32], [0x77; 32], 50);

    let plan = handle
        .schedule_replication_order(&order)
        .expect("schedule order")
        .expect("plan produced");
    assert_eq!(plan.assigned_slice_gib, 50);

    let release = handle
        .complete_replication_order(order.order_id)
        .expect("complete order");
    assert_eq!(release.released_gib, 50);
    assert_eq!(release.remaining_total_gib, 200);
}

#[test]
fn capacity_declaration_reservations_and_meter_survive_restart() {
    let (base, _dir) = storage_config_with_temp_dir();
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(base.data_dir().clone())
        .runtime_retention(RuntimeRetentionPolicy::new(4, 8, 2 * 1024 * 1024))
        .build();
    let declaration = capacity_declaration([0x23; 32], [0xAA; 32], 200, 1, 100);
    let record = capacity_declaration_record(&declaration, 1, Metadata::default());
    let order = replication_order_fixture(declaration.provider_id, [0x9A; 32], [0x78; 32], 50);
    let source = NodeHandle::new(cfg.clone());
    source
        .record_capacity_declaration(&record)
        .expect("persist declaration");
    source
        .schedule_replication_order(&order)
        .expect("persist order")
        .expect("targeted plan");
    drop(source);

    let restored = NodeHandle::new(cfg);
    let usage = restored.capacity_usage();
    assert_eq!(usage.provider_id, Some(declaration.provider_id));
    assert_eq!(usage.allocated_total_gib, 50);
    assert_eq!(usage.outstanding_orders.len(), 1);
    assert_eq!(usage.outstanding_orders[0].issued_at, 10);
    let meter = restored.metering_snapshot();
    assert_eq!(meter.declared_gib, 200);
    assert_eq!(meter.orders_issued, 1);
    assert_eq!(meter.outstanding_orders, 1);
    assert_eq!(meter.outstanding_total_gib, 50);
    assert!(restored.build_capacity_telemetry().is_some());
    let release = restored
        .complete_replication_order(order.order_id)
        .expect("complete restored order");
    assert_eq!(release.released_gib, 50);
    assert_eq!(restored.capacity_usage().allocated_total_gib, 0);
}

#[test]
fn node_handle_meter_tracks_replication_flow() {
    let (_dir, handle) = node_with_temp_storage();

    let declaration = capacity_declaration([0x55; 32], [0xAA; 32], 256, 1, 10);
    let record = capacity_declaration_record(&declaration, 0, Metadata::default());
    handle
        .record_capacity_declaration(&record)
        .expect("record declaration");

    let meter = handle.capacity_meter();
    let snapshot = meter.snapshot();
    assert_eq!(snapshot.declared_gib, 256);
    assert_eq!(snapshot.orders_issued, 0);
    assert_eq!(snapshot.outstanding_orders, 0);

    let mut order = replication_order_fixture(declaration.provider_id, [0x44; 32], [0xCD; 32], 64);
    order.manifest_cid = vec![0xDE, 0xAD];
    order.issued_at = 100;
    order.deadline_at = 400;
    order.sla.min_por_success_percent_milli = 98_000;
    order.metadata = vec![CapacityMetadataEntry {
        key: "priority".into(),
        value: "standard".into(),
    }];

    let plan = handle
        .schedule_replication_order(&order)
        .expect("schedule ok")
        .expect("plan expected");
    assert_eq!(plan.assigned_slice_gib, 64);

    let snapshot_after_schedule = meter.snapshot();
    assert_eq!(snapshot_after_schedule.orders_issued, 1);
    assert_eq!(snapshot_after_schedule.outstanding_orders, 1);
    assert_eq!(snapshot_after_schedule.outstanding_total_gib, 64);

    handle
        .complete_replication_order(order.order_id)
        .expect("complete order");

    let snapshot_after_complete = meter.snapshot();
    assert_eq!(snapshot_after_complete.orders_completed, 1);
    assert_eq!(snapshot_after_complete.utilised_gib, 64);
    assert_eq!(snapshot_after_complete.outstanding_orders, 0);

    handle.update_telemetry(|acc| {
        acc.record_uptime_sample(540, 600).expect("uptime sample");
        acc.record_por_sample(true);
        acc.record_por_sample(false);
    });

    let telemetry = handle
        .build_capacity_telemetry()
        .expect("telemetry accumulator present")
        .expect("payload");
    assert_eq!(telemetry.successful_replications, 1);
    assert_eq!(telemetry.failed_replications, 0);
    assert_eq!(telemetry.uptime_percent_milli, 90_000);
    assert_eq!(telemetry.por_success_percent_milli, 50_000);
}

#[test]
fn node_handle_storage_ingest_and_fetch_range() {
    let (_dir, handle) = node_with_temp_storage();

    let payload = b"node handle storage fetch test";
    let (manifest_id, _manifest) = ingest_test_payload(&handle, payload, "ingest");

    let bytes = handle
        .read_payload_range(&manifest_id, 5, 6)
        .expect("read range");
    assert_eq!(bytes, b"handle"[..]);
}

#[test]
fn node_handle_storage_sample_por() {
    let (_dir, handle) = node_with_temp_storage();

    let payload = b"SoraFS node handle PoR sampling payload";
    let (manifest_id, _manifest) = ingest_test_payload(&handle, payload, "ingest");

    let storage = handle.storage().expect("storage backend");
    let stored = storage.manifest(&manifest_id).expect("stored manifest");
    let expected = stored.por_tree().leaf_count().min(3);

    let samples = handle.sample_por(&manifest_id, 3, 99).expect("sample por");
    assert_eq!(samples.len(), expected);
    let root = *stored.por_tree().root();

    for (_idx, proof) in samples {
        assert!(proof.verify(&root));
    }
}

#[test]
fn node_handle_plan_por_challenges_handles_vrf_and_forced() {
    use std::collections::HashMap;
    let (_dir, handle) = node_with_temp_storage();

    let declaration = capacity_declaration([0x11; 32], [0xAA; 32], 128, 1, 2);
    let provider_metadata = {
        let mut metadata = Metadata::default();
        metadata.insert(
            Name::from_str("profile.sample_multiplier").expect("valid metadata key"),
            2u64,
        );
        metadata
    };
    let record = capacity_declaration_record(&declaration, 1, provider_metadata);
    handle
        .record_capacity_declaration(&record)
        .expect("record declaration");

    let payload = vec![0xEE; 128 * 1024];
    let (_manifest_id, _manifest) = ingest_test_payload(&handle, &payload, "ingest");

    let randomness = PorRandomness {
        epoch_id: 42,
        issued_at_unix: 1_700_000_000,
        response_window_secs: 900,
        drand_round: 12345,
        drand_randomness: [0x33; 32],
        drand_signature: [0x44; 48],
    };

    let plans = handle
        .plan_por_challenges(randomness.clone(), &HashMap::new())
        .expect("forced challenge");
    assert_eq!(plans.len(), 1);
    let forced = &plans[0].challenge;
    assert!(forced.forced);
    assert!(forced.vrf_output.is_none());
    assert!(forced.sample_count > 0);
    assert_eq!(forced.sample_count, 128);

    let mut inert_randomness = randomness.clone();
    inert_randomness.drand_signature = [0; 48];
    assert!(matches!(
        handle.plan_por_challenges(inert_randomness, &HashMap::new()),
        Err(PorChallengePlannerError::InvalidDrandSignature)
    ));

    let mut vrf_records = HashMap::new();
    vrf_records.insert(
        ManifestVrfKey {
            provider_id: forced.provider_id,
            manifest_digest: forced.manifest_digest,
        },
        ManifestVrfBundle {
            provider_id: forced.provider_id,
            manifest_digest: forced.manifest_digest,
            epoch_id: randomness.epoch_id,
            drand_round: randomness.drand_round,
            output: [0x55; 32],
            proof: iroha_crypto::vrf::VrfProof::SigInG1([0x66; 48]),
        },
    );

    let plans_with_vrf = handle
        .plan_por_challenges(randomness.clone(), &vrf_records)
        .expect("vrf-backed challenge");
    let satisfied = &plans_with_vrf[0].challenge;
    assert!(!satisfied.forced);
    assert_eq!(satisfied.vrf_output, Some([0x55; 32]));
    assert_eq!(satisfied.sample_count, 128);
    assert!(matches!(
        satisfied.vrf_proof,
        Some(iroha_crypto::vrf::VrfProof::SigInG1(_))
    ));

    assert!(matches!(
        handle.plan_por_challenges_with_forced_policy(randomness.clone(), &HashMap::new(), false,),
        Err(PorChallengePlannerError::MissingVrfBeforeDeadline { .. })
    ));
}

#[test]
fn node_handle_plan_por_challenges_skips_expired_manifest() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let gc_actual = iroha_config::parameters::actual::SorafsGc {
        retention_grace_secs: 0,
        ..Default::default()
    };
    let handle =
        NodeHandle::new_with_policies(cfg, RepairConfig::default(), GcConfig::from(&gc_actual));

    let declaration = capacity_declaration([0x22; 32], [0xAA; 32], 128, 1, 2);
    let record = capacity_declaration_record(&declaration, 1, Metadata::default());
    handle
        .record_capacity_declaration(&record)
        .expect("record declaration");

    let now_unix = 1_700_000_000;
    let expired_manifest = build_manifest_with_retention(
        vec![0x01; 8],
        now_unix - 10,
        b"expired-por-manifest",
        &handle,
    );
    let active_manifest = build_manifest_with_retention(
        vec![0x02; 8],
        now_unix + 86_400,
        b"active-por-manifest",
        &handle,
    );

    let randomness = PorRandomness {
        epoch_id: 7,
        issued_at_unix: now_unix,
        response_window_secs: 900,
        drand_round: 777,
        drand_randomness: [0x55; 32],
        drand_signature: [0x66; 48],
    };

    let plans = handle
        .plan_por_challenges(randomness, &HashMap::new())
        .expect("plan por");
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].challenge.manifest_digest, active_manifest);
    assert_ne!(plans[0].challenge.manifest_digest, expired_manifest);
}

fn build_manifest_with_retention(
    fixture_id: Vec<u8>,
    retention_epoch: u64,
    payload: &[u8],
    handle: &NodeHandle,
) -> [u8; 32] {
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let mut policy = PinPolicy::default();
    policy.retention_epoch = retention_epoch;
    let manifest = manifest_builder_for_plan(payload, &plan)
        .add_metadata("test.fixture_id", hex::encode(fixture_id))
        .pin_policy(policy)
        .build()
        .expect("manifest");
    let mut reader = payload;
    handle
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("ingest");
    manifest.digest().expect("digest").into()
}

#[test]
fn finalized_native_repair_rejects_stale_leases_and_deduplicates_after_restart() {
    use crate::{
        native_repair_worker::{NativeRepairExecutionErrorV1, NativeRepairTerminalKindV1},
        repair_transaction_forwarder::{
            RepairOperationV1, RepairTransactionContextV1, RepairTransactionEnqueueResultV1,
        },
    };
    use iroha_data_model::{
        ChainId,
        isi::sorafs::SorafsRepairTaskActionV1,
        sorafs::moderation_ledger::{
            REPAIR_LEDGER_TASK_VERSION_V1, RepairFinalizedCursorV1, RepairFinalizedTaskV1,
            RepairLedgerActionReceiptV1, RepairLedgerLeaseV1, RepairLedgerTaskV1,
            sorafs_repair_task_id_v1,
        },
    };

    let (cfg, _dir) = storage_config_with_temp_dir();
    let repair_actual = iroha_config::parameters::actual::SorafsRepair {
        enabled: true,
        ..Default::default()
    };
    let repair_config = RepairConfig::from(&repair_actual);
    let handle =
        NodeHandle::new_with_policies(cfg.clone(), repair_config.clone(), GcConfig::default());
    let provider_id = [0xC1; 32];
    let declaration = capacity_declaration(provider_id, [0xC2; 32], 100, 1, 10);
    let record = capacity_declaration_record(&declaration, 1, Metadata::default());
    handle
        .record_capacity_declaration(&record)
        .expect("bind local provider");

    let payload = b"finalized-native-repair-corrupt-chunk";
    let plan = CarBuildPlan::single_file(payload).expect("chunk plan");
    let build_manifest = |fixture_id: Vec<u8>| {
        manifest_builder_for_plan(payload, &plan)
            .add_metadata("test.fixture_id", hex::encode(fixture_id))
            .pin_policy(PinPolicy::default())
            .build()
            .expect("manifest")
    };
    let target_manifest = build_manifest(vec![0xC3; 16]);
    let source_manifest = build_manifest(vec![0xC4; 16]);
    let mut reader = payload.as_slice();
    handle
        .ingest_manifest(&target_manifest, &plan, &mut reader)
        .expect("ingest target manifest");
    let mut reader = payload.as_slice();
    handle
        .ingest_manifest(&source_manifest, &plan, &mut reader)
        .expect("ingest source manifest");
    let target_digest: [u8; 32] = target_manifest.digest().expect("target digest").into();
    let source_digest: [u8; 32] = source_manifest.digest().expect("source digest").into();
    let target = handle
        .manifest_metadata_by_digest(&target_digest)
        .expect("target metadata")
        .chunk(0)
        .expect("target chunk")
        .clone();
    let source = handle
        .manifest_metadata_by_digest(&source_digest)
        .expect("source metadata")
        .chunk(0)
        .expect("source chunk")
        .clone();
    assert_eq!(target.digest, source.digest);
    assert_ne!(target.path, source.path);
    let corrupt = vec![0xA5; target.length as usize];
    std::fs::write(&target.path, &corrupt).expect("corrupt target chunk");

    let authority_key =
        KeyPair::try_from_seed(vec![0xC5; 32], Algorithm::Ed25519).expect("authority key");
    let authority = AccountId::new(authority_key.public_key().clone());
    let other_key = KeyPair::try_from_seed(vec![0xC6; 32], Algorithm::Ed25519).expect("other key");
    let other = AccountId::new(other_key.public_key().clone());
    let ticket_id = RepairTicketId("REP-NATIVE-FINALIZED-1".to_owned());
    let report = RepairReportV1 {
        version: REPAIR_REPORT_VERSION_V1,
        ticket_id: ticket_id.clone(),
        auditor_account: authority.to_string(),
        submitted_at_unix: 1,
        evidence: RepairEvidenceV1 {
            version: REPAIR_EVIDENCE_VERSION_V1,
            manifest_digest: target_digest,
            provider_id,
            por_history_id: None,
            cause: RepairCauseV1::Manual(RepairManualCauseV1 {
                reason: "corrupt chunk".to_owned(),
            }),
            evidence_json: None,
            notes: None,
        },
        notes: None,
    };
    let source_identity = [0xC7; 32];
    let finalized_cursor = RepairFinalizedCursorV1 {
        height: 7,
        block_hash: [0xC8; 32],
    };
    let finalized_task = RepairFinalizedTaskV1 {
        finalized_cursor,
        task: RepairLedgerTaskV1 {
            version: REPAIR_LEDGER_TASK_VERSION_V1,
            task_id: sorafs_repair_task_id_v1(source_identity),
            source_identity,
            ticket_id: ticket_id.0.clone(),
            canonical_report: to_bytes(&report).expect("encode canonical report"),
            manifest_digest: target_digest,
            provider_id,
            submitted_by: authority.clone(),
            submitted_at_unix_ms: 1_000,
            revision: 2,
            lease: Some(RepairLedgerLeaseV1 {
                owner: authority.clone(),
                generation: 1,
                acquired_at_unix_ms: 1_000,
                renewed_at_unix_ms: 1_000,
                expires_at_unix_ms: 60_000,
            }),
            terminal_outcome: None,
            slash: None,
            appeal: None,
            action_receipts: vec![RepairLedgerActionReceiptV1 {
                idempotency_digest: [0xD1; 32],
                action_digest: [0xD2; 32],
                resulting_revision: 2,
            }],
            updated_at_unix_ms: 1_000,
        },
    };
    let context = RepairTransactionContextV1 {
        chain_id: ChainId::from("native-repair-test-chain"),
        finalized_cursor,
    };
    let stale_context = RepairTransactionContextV1 {
        chain_id: context.chain_id.clone(),
        finalized_cursor: RepairFinalizedCursorV1 {
            height: 8,
            block_hash: [0xC9; 32],
        },
    };
    assert!(matches!(
        handle.execute_finalized_native_repair(&finalized_task, &authority, &stale_context, 2_000,),
        Err(NativeRepairExecutionErrorV1::StaleFinalizedCursor)
    ));
    assert_eq!(
        std::fs::read(&target.path).expect("read corrupt target"),
        corrupt
    );
    assert!(
        handle
            .pending_repair_transactions_after(None, 8)
            .expect("empty forwarder")
            .is_empty()
    );
    assert!(matches!(
        handle.execute_finalized_native_repair(&finalized_task, &other, &context, 2_000,),
        Err(NativeRepairExecutionErrorV1::LeaseOwnerMismatch)
    ));
    assert_eq!(
        std::fs::read(&target.path).expect("read corrupt target"),
        corrupt
    );
    let mut malformed_task = finalized_task.clone();
    malformed_task.task.action_receipts[0].resulting_revision = 3;
    assert!(matches!(
        handle.execute_finalized_native_repair(&malformed_task, &authority, &context, 2_000,),
        Err(NativeRepairExecutionErrorV1::InvalidFinalizedTask)
    ));
    assert_eq!(
        std::fs::read(&target.path).expect("malformed task performs no storage I/O"),
        corrupt
    );

    std::fs::write(&source.path, &corrupt).expect("make every local replica invalid");
    let orchestrator_calls = Arc::new(AtomicUsize::new(0));
    handle.set_repair_orchestrator(Arc::new(FailingRepairOrchestrator {
        calls: Arc::clone(&orchestrator_calls),
    }));
    assert!(matches!(
        handle.execute_finalized_native_repair(&finalized_task, &authority, &context, 2_000,),
        Err(NativeRepairExecutionErrorV1::Orchestrator(_))
    ));
    assert_eq!(orchestrator_calls.load(Ordering::Relaxed), 1);
    assert!(
        handle
            .pending_repair_transactions_after(None, 8)
            .expect("transient orchestrator failure enqueues no terminal action")
            .is_empty()
    );
    assert_eq!(
        std::fs::read(&target.path).expect("orchestrator failure leaves target retryable"),
        corrupt
    );
    handle.clear_repair_orchestrator();
    std::fs::write(&source.path, payload).expect("restore a valid local source replica");

    let first = handle
        .execute_finalized_native_repair(&finalized_task, &authority, &context, 2_000)
        .expect("execute exact finalized native lease");
    assert!(matches!(
        first.enqueue_result,
        RepairTransactionEnqueueResultV1::Inserted { .. }
    ));
    assert!(matches!(
        first.terminal_kind,
        NativeRepairTerminalKindV1::Complete { .. }
    ));
    assert_eq!(first.invalid_chunks_before, 1);
    assert_eq!(first.invalid_chunks_after, 0);
    assert_eq!(
        blake3::hash(&std::fs::read(&target.path).expect("read restored target")).as_bytes(),
        &target.digest
    );

    let replay = handle
        .execute_finalized_native_repair(&finalized_task, &authority, &context, 2_001)
        .expect("deduplicate exact terminal operation");
    assert_eq!(replay.operation_id, first.operation_id);
    assert!(matches!(
        replay.enqueue_result,
        RepairTransactionEnqueueResultV1::Existing { .. }
    ));
    let request = handle
        .repair_transaction_operation_for_reconciliation(first.operation_id)
        .expect("read exact native terminal operation");
    assert_eq!(request.chain_id, context.chain_id);
    assert_eq!(request.authority, authority);
    assert!(matches!(
        request.operation,
        RepairOperationV1::Action(ref instruction)
            if matches!(
                instruction.action(),
                SorafsRepairTaskActionV1::Complete(action)
                    if action.lease_generation == 1
            )
    ));
    drop(handle);

    let restored = NodeHandle::new_with_policies(cfg, repair_config, GcConfig::default());
    let pending = restored
        .pending_repair_transactions_after(None, 8)
        .expect("restore durable native terminal operation");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].operation_id, first.operation_id);
    assert_eq!(pending[0].chain_id, context.chain_id);
}

#[derive(Debug)]
struct TestGovernanceDagSigner {
    handle: String,
    publisher_peer_id: Vec<u8>,
    key_pair: KeyPair,
    qualification_refuse: AtomicBool,
    qualification_reads: AtomicU64,
    drift_on_second_qualification_read: AtomicBool,
}

impl TestGovernanceDagSigner {
    fn new() -> Self {
        Self {
            handle: "pkcs11:governance-dag:node-primary".to_owned(),
            publisher_peer_id: b"12D3KooWNodeTestGovernancePublisher".to_vec(),
            key_pair: KeyPair::try_from_seed(vec![0x39; 32], Algorithm::Ed25519)
                .expect("derive test Governance DAG key"),
            qualification_refuse: AtomicBool::new(false),
            qualification_reads: AtomicU64::new(0),
            drift_on_second_qualification_read: AtomicBool::new(false),
        }
    }

    fn public_key_bytes(&self) -> [u8; 32] {
        let (algorithm, bytes) = self
            .key_pair
            .public_key()
            .try_to_bytes()
            .expect("serialize test Governance DAG public key");
        assert_eq!(algorithm, Algorithm::Ed25519);
        bytes.try_into().expect("Ed25519 public key width")
    }

    fn expected_qualification() -> GovernanceDagRuntimeProviderQualificationV1 {
        GovernanceDagRuntimeProviderQualificationV1::new(1, [0x84; 32])
    }
}

impl GovernanceDagRuntimeSigner for TestGovernanceDagSigner {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(&self) -> Result<GovernanceDagRuntimeProviderQualificationV1, String> {
        if self.qualification_refuse.load(Ordering::SeqCst) {
            return Err("hsm_credential=must-never-escape".to_owned());
        }
        let read_index = self.qualification_reads.fetch_add(1, Ordering::SeqCst);
        if self
            .drift_on_second_qualification_read
            .load(Ordering::SeqCst)
            && read_index == 1
        {
            return Ok(GovernanceDagRuntimeProviderQualificationV1::new(
                2, [0x84; 32],
            ));
        }
        Ok(Self::expected_qualification())
    }

    fn publisher_peer_id(&self) -> &[u8] {
        &self.publisher_peer_id
    }

    fn public_key(&self) -> [u8; 32] {
        self.public_key_bytes()
    }

    fn sign(&self, payload: &[u8]) -> Result<[u8; 64], String> {
        IrohaSignature::try_new(self.key_pair.private_key(), payload)
            .map_err(|_| "test Governance DAG signer refused request".to_owned())?
            .payload()
            .try_into()
            .map_err(|_| "test Governance DAG signature width changed".to_owned())
    }
}

#[derive(Debug)]
struct TestGovernanceDagCheckpointStoreState {
    records: [Option<GovernanceDagSealedStateRecord>; 6],
    generation_floors: [u64; 6],
}

impl Default for TestGovernanceDagCheckpointStoreState {
    fn default() -> Self {
        Self {
            records: std::array::from_fn(|_| None),
            generation_floors: [0; 6],
        }
    }
}

#[derive(Debug, Default)]
struct TestGovernanceDagCheckpointStore {
    state: Mutex<TestGovernanceDagCheckpointStoreState>,
    qualification_refuse: AtomicBool,
    fail_after_next_checkpoint_cas: AtomicBool,
}

impl TestGovernanceDagCheckpointStore {
    const HANDLE: &'static str = "kms:governance-dag:node-producer-checkpoint";

    const fn expected_qualification() -> GovernanceDagRuntimeProviderQualificationV1 {
        GovernanceDagRuntimeProviderQualificationV1::new(1, [0x94; 32])
    }

    const fn slot_index(slot: GovernanceDagSealedStateSlot) -> usize {
        match slot {
            GovernanceDagSealedStateSlot::Checkpoint => 0,
            GovernanceDagSealedStateSlot::PublishIntent => 1,
            GovernanceDagSealedStateSlot::ProducerCheckpoint => 2,
            GovernanceDagSealedStateSlot::ProducerPublishIntent => 3,
            GovernanceDagSealedStateSlot::IpfsRequestReplay => 4,
            GovernanceDagSealedStateSlot::SignedHeadRequestReplay => 5,
        }
    }
}
