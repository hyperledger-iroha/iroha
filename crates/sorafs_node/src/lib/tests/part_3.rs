#[test]
fn moderation_evidence_viewer_audit_report_publish_due_reports_empty_and_bad_schedules() {
    let cfg = StorageConfig::builder().enabled(false).build();
    let empty = NodeHandle::new(cfg);
    let schedule = PrivacyAggregateScheduleConfig {
        first_cycle_start_unix: 1_800_000_000,
        cycle_seconds: 100,
        publish_delay_seconds: 10,
    };
    let outcome = empty
        .publish_due_moderation_evidence_viewer_audit_report(
            1_800_000_110,
            schedule,
            "local-daily".to_string(),
            None,
            None,
        )
        .expect("empty due check");
    assert!(matches!(
        outcome,
        ModerationEvidenceViewerAuditScheduleOutcome::NoSourceEvents { .. }
    ));

    let err = empty
        .publish_due_moderation_evidence_viewer_audit_report(
            1_800_000_110,
            PrivacyAggregateScheduleConfig {
                first_cycle_start_unix: 1_800_000_000,
                cycle_seconds: 0,
                publish_delay_seconds: 10,
            },
            "local-daily".to_string(),
            None,
            None,
        )
        .expect_err("zero cycle rejected");
    assert!(err.to_string().contains("evidence viewer audit schedule"));

    let (cfg, _dir) = storage_config_with_temp_dir_and_quarantine_key_provider();
    let handle = node_with_test_quarantine_key_wrapper(cfg);
    seed_moderation_evidence_viewer_activity(
        &handle,
        "cid:bafy-evidence-viewer-oversized-due-report",
        b"evidence viewer oversized due report fixture",
        1_800_000_000_000,
        1_800_000_060_000,
        &[(
            ModerationEvidenceViewerAccessKind::Viewed,
            1_800_000_010_000,
        )],
    );
    let oversized = PrivacyAggregateScheduleConfig {
        first_cycle_start_unix: 1_799_992_033,
        cycle_seconds: 86_401,
        publish_delay_seconds: 1,
    };
    let due_at_unix = oversized
        .event_window(1_800_000_010)
        .expect("oversized event window")
        .due_at_unix;
    let err = handle
        .publish_due_moderation_evidence_viewer_audit_report(
            due_at_unix,
            oversized,
            "local-daily".to_string(),
            None,
            None,
        )
        .expect_err("oversized report window rejected");
    assert!(
        err.to_string()
            .contains("record evidence viewer audit report")
    );
}

#[test]
fn moderation_evidence_viewer_audit_report_rejects_unsafe_and_tampered_inputs() {
    let cfg = StorageConfig::builder().enabled(false).build();
    let handle = NodeHandle::new(cfg);
    let mut unsafe_input =
        moderation_evidence_viewer_audit_report_input(1_800_000_000, 1_800_086_400, 1_800_086_401);
    unsafe_input.viewer_accounts_included = true;
    let err = handle
        .build_moderation_evidence_viewer_audit_report(unsafe_input)
        .expect_err("viewer account export rejected");
    assert!(matches!(
        err,
        ModerationEvidenceViewerError::PayloadSafetyViolation { .. }
    ));

    let err = handle
        .build_moderation_evidence_viewer_audit_report(
            moderation_evidence_viewer_audit_report_input(
                1_800_000_000,
                1_800_172_801,
                1_800_172_802,
            ),
        )
        .expect_err("oversized report window rejected");
    assert!(matches!(
        err,
        ModerationEvidenceViewerError::InvalidInput { .. }
    ));

    let mut report = handle
        .build_moderation_evidence_viewer_audit_report(
            moderation_evidence_viewer_audit_report_input(
                1_800_000_000,
                1_800_086_400,
                1_800_086_401,
            ),
        )
        .expect("empty report is valid");
    report.access_event_count = 1;
    assert!(
        moderation_evidence_viewer_audit_report_source_entry(&report)
            .expect_err("tampered report rejected")
            .to_string()
            .contains("access-kind counts do not sum")
    );
}

#[test]
fn moderation_quarantine_release_requires_review() {
    let cfg = StorageConfig::builder().enabled(false).build();
    let handle = NodeHandle::new(cfg);
    let outcome = handle
        .record_moderation_screening_result(moderation_screening_input_fixture(
            "cid:bafy-release-before-review",
            ModerationScreeningVerdict::Quarantine,
        ))
        .expect("record quarantine result");
    let quarantine_id = outcome.quarantine.expect("quarantine record").quarantine_id;

    let err = handle
        .release_moderation_quarantine_record(moderation_quarantine_release_input(quarantine_id))
        .expect_err("release before review rejected");
    assert!(matches!(
        err,
        ModerationScreeningError::InvalidTransition { .. }
    ));
    assert_eq!(
        handle
            .export_moderation_screening_snapshot()
            .expect("export moderation screening snapshot")
            .quarantine_records
            .first()
            .map(|record| record.state),
        Some(ModerationQuarantineState::PendingReview)
    );
}

#[test]
fn moderation_screening_restore_rejects_tampered_digest() {
    let cfg = StorageConfig::builder().enabled(false).build();
    let handle = NodeHandle::new(cfg);
    let outcome = handle
        .record_moderation_screening_result(moderation_screening_input_fixture(
            "cid:bafy-tamper",
            ModerationScreeningVerdict::Quarantine,
        ))
        .expect("record screening result");
    let mut tampered = outcome.record;
    tampered.record_digest[0] ^= 0xFF;
    let err = handle
        .restore_moderation_screening_snapshot(ModerationScreeningSnapshot {
            screening_records: vec![tampered],
            quarantine_records: Vec::new(),
            authenticated_admissions: Vec::new(),
        })
        .expect_err("tampered digest rejected");
    assert!(matches!(
        err,
        ModerationScreeningError::InvalidSnapshot { .. }
    ));
}

#[test]
fn manifest_metadata_resolves_by_digest() {
    let (_dir, handle) = node_with_temp_storage();

    let payload = b"digest-lookup-fixture";
    let (manifest_id, manifest) = ingest_test_payload(&handle, payload, "ingest manifest");
    let manifest_digest: [u8; 32] = manifest.digest().expect("manifest digest").into();

    let by_id = handle
        .manifest_metadata(&manifest_id)
        .expect("lookup by id");
    let by_digest = handle
        .manifest_metadata_by_digest(&manifest_digest)
        .expect("lookup by digest");

    assert_eq!(by_digest.manifest_id(), manifest_id);
    assert_eq!(by_digest.manifest_digest(), &manifest_digest);
    assert_eq!(by_id.manifest_digest(), by_digest.manifest_digest());
}

#[test]
fn moderation_state_limit_allows_boundary_replays_and_existing_updates() {
    let cfg = StorageConfig::builder()
        .enabled(false)
        .runtime_retention(RuntimeRetentionPolicy::new(1, 1, 1024 * 1024))
        .build();
    let handle = NodeHandle::new(cfg);

    let repro = moderation_repro_manifest_fixture(0x11, 0x31);
    let admitted = handle
        .admit_moderation_repro_manifest(repro.clone())
        .expect("admit repro at boundary");
    assert_eq!(
        handle
            .admit_moderation_repro_manifest(repro)
            .expect("replay repro at capacity"),
        admitted
    );
    assert!(matches!(
        handle
            .admit_moderation_repro_manifest(moderation_repro_manifest_fixture(0x12, 0x32,))
            .expect_err("new repro above capacity must fail"),
        ModerationModelRegistryError::ResourceExhausted {
            resource: "reproducibility_manifests",
            limit: 1
        }
    ));

    let corpus = adversarial_corpus_manifest_fixture();
    let admitted = handle
        .admit_moderation_corpus_manifest(corpus.clone())
        .expect("admit corpus at boundary");
    assert_eq!(
        handle
            .admit_moderation_corpus_manifest(corpus.clone())
            .expect("replay corpus at capacity"),
        admitted
    );
    let mut second_corpus = corpus;
    second_corpus.issued_at_unix += 1;
    assert!(matches!(
        handle
            .admit_moderation_corpus_manifest(second_corpus)
            .expect_err("new corpus above capacity must fail"),
        ModerationModelRegistryError::ResourceExhausted {
            resource: "adversarial_corpora",
            limit: 1
        }
    ));

    let screening =
        moderation_screening_input_fixture("limit-subject", ModerationScreeningVerdict::Quarantine);
    let first = handle
        .record_moderation_screening_result(screening.clone())
        .expect("record screening at boundary");
    assert_eq!(
        handle
            .record_moderation_screening_result(screening)
            .expect("replay screening at capacity")
            .record,
        first.record
    );
    let quarantine_id = first
        .quarantine
        .expect("quarantine at boundary")
        .quarantine_id;
    handle
        .review_moderation_quarantine_record(moderation_quarantine_review_input(quarantine_id))
        .expect("review existing quarantine at capacity");
    handle
        .release_moderation_quarantine_record(moderation_quarantine_release_input(quarantine_id))
        .expect("release existing quarantine at capacity");
    assert!(matches!(
        handle
            .record_moderation_screening_result(moderation_screening_input_fixture(
                "second-subject",
                ModerationScreeningVerdict::Pass,
            ))
            .expect_err("new screening above capacity must fail"),
        ModerationScreeningError::ResourceExhausted {
            resource: "screening_records",
            limit: 1
        }
    ));
}

#[test]
fn moderation_object_viewer_limits_and_checkpoints_survive_restart() {
    let (base, _dir) = storage_config_with_temp_dir();
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(base.data_dir().clone())
        .moderation_quarantine_key_provider(Some(test_quarantine_key_provider_config()))
        .runtime_retention(RuntimeRetentionPolicy::new(2, 2, 2 * 1024 * 1024))
        .build();
    let handle = node_with_test_quarantine_key_wrapper(cfg.clone());
    let mut sessions = Vec::new();
    let mut session_inputs = Vec::new();
    for index in 0_u8..2 {
        let payload = vec![index.saturating_add(1); 32];
        let mut screening = moderation_screening_input_fixture(
            &format!("restart-viewer-{index}"),
            ModerationScreeningVerdict::Quarantine,
        );
        screening.subject_digest = *blake3::hash(&payload).as_bytes();
        screening.evidence_digest = Some([0xE1_u8.saturating_add(index); 32]);
        let quarantine_id = handle
            .record_moderation_screening_result(screening)
            .expect("record screening at boundary")
            .quarantine
            .expect("quarantine record")
            .quarantine_id;
        handle
            .store_moderation_quarantine_object(ModerationQuarantineObjectInput {
                quarantine_id,
                payload,
                captured_at_unix: 1_800_000_100 + u64::from(index),
                content_type: None,
                notes: None,
            })
            .expect("store object at boundary");
        let input = moderation_evidence_viewer_session_input(
            quarantine_id,
            1_800_000_100_000 + u64::from(index) * 1_000,
            1_800_000_200_000 + u64::from(index) * 1_000,
        );
        let session = handle
            .create_moderation_evidence_viewer_session(input.clone())
            .expect("create session at boundary");
        let mut access = moderation_evidence_viewer_access_input(
            session.session_id,
            ModerationEvidenceViewerAccessKind::Viewed,
            input.issued_at_unix_ms + 1,
        );
        access.request_digest = [0xD7_u8.saturating_add(index); 32];
        handle
            .record_moderation_evidence_viewer_access(access)
            .expect("record access at boundary");
        sessions.push(session);
        session_inputs.push(input);
    }

    assert_eq!(
        handle
            .create_moderation_evidence_viewer_session(session_inputs[0].clone())
            .expect("replay session at capacity"),
        sessions[0]
    );
    let mut third_session = session_inputs[0].clone();
    third_session.session_nonce_digest = [0xF1; 32];
    assert!(matches!(
        handle
            .create_moderation_evidence_viewer_session(third_session)
            .expect_err("new session above capacity must fail"),
        ModerationEvidenceViewerError::ResourceExhausted {
            resource: "evidence_viewer_sessions",
            limit: 2
        }
    ));
    assert!(matches!(
        handle
            .record_moderation_evidence_viewer_access(moderation_evidence_viewer_access_input(
                sessions[0].session_id,
                ModerationEvidenceViewerAccessKind::Seeked,
                session_inputs[0].issued_at_unix_ms + 2,
            ),)
            .expect_err("new access event above capacity must fail"),
        ModerationEvidenceViewerError::ResourceExhausted {
            resource: "evidence_viewer_access_events",
            limit: 2
        }
    ));
    let objects = handle
        .export_moderation_quarantine_object_snapshot()
        .expect("export moderation quarantine object snapshot");
    let viewer = handle
        .export_moderation_evidence_viewer_snapshot()
        .expect("export moderation evidence viewer snapshot");
    assert_eq!(objects.objects.len(), 2);
    assert_eq!(viewer.sessions.len(), 2);
    assert_eq!(viewer.access_events.len(), 2);
    drop(handle);

    let restored = node_with_test_quarantine_key_wrapper(cfg);
    let screening = restored
        .export_moderation_screening_snapshot()
        .expect("export restored moderation screening snapshot");
    let objects = restored
        .export_moderation_quarantine_object_snapshot()
        .expect("export restored moderation quarantine object snapshot");
    let viewer = restored
        .export_moderation_evidence_viewer_snapshot()
        .expect("export restored moderation evidence viewer snapshot");
    assert_eq!(screening.screening_records.len(), 2);
    assert_eq!(objects.objects.len(), 2);
    assert_eq!(viewer.sessions.len(), 2);
    assert_eq!(viewer.access_events.len(), 2);
    assert_eq!(
        restored
            .create_moderation_evidence_viewer_session(session_inputs[0].clone())
            .expect("replay restored session at capacity"),
        sessions[0]
    );
}

#[test]
fn publish_reputation_snapshot_updates_cache_and_governance_publisher() {
    let (cfg, _dir) = storage_config_with_reputation_policy();
    let handle = NodeHandle::new(cfg);
    let publisher = RecordingPublisher::attach_to(&handle);
    let envelope = signed_reputation_snapshot_fixture();
    let snapshot = envelope.snapshot.clone();
    let expected = envelope
        .canonical_bytes()
        .expect("encode signed reputation snapshot");
    let mut event_receiver = handle.subscribe_reputation_events();

    handle
        .publish_signed_reputation_snapshot(envelope.clone())
        .expect("publish signed reputation snapshot");

    let published = publisher.take();
    assert_eq!(published, vec![expected]);
    let cached = handle
        .latest_reputation_snapshot()
        .expect("latest reputation snapshot");
    assert_eq!(cached.snapshot_id, snapshot.snapshot_id);
    assert_eq!(cached.merkle_root, snapshot.merkle_root);
    let historical = handle
        .reputation_snapshot(snapshot.snapshot_id)
        .expect("historical reputation snapshot");
    assert_eq!(historical.snapshot_id, snapshot.snapshot_id);
    assert_eq!(historical.merkle_root, snapshot.merkle_root);
    assert_eq!(
        handle.latest_signed_reputation_snapshot(),
        Some(envelope.clone())
    );
    assert_eq!(
        handle.signed_reputation_snapshot(snapshot.snapshot_id),
        Some(envelope)
    );
    let events = handle.reputation_events_since(None, 10);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].sequence, 1);
    assert_eq!(events[0].snapshot_id, snapshot.snapshot_id);
    assert_eq!(events[0].merkle_root, snapshot.merkle_root);
    assert_eq!(handle.latest_reputation_event_sequence(), Some(1));
    let live_event = event_receiver
        .try_recv()
        .expect("live reputation event broadcast");
    assert_eq!(live_event.sequence, 1);
    assert_eq!(live_event.snapshot_id, snapshot.snapshot_id);
    assert!(handle.reputation_events_since(Some(1), 10).is_empty());
}

#[test]
fn signed_reputation_admission_fails_closed_without_policy_and_on_adversarial_envelopes() {
    let (unconfigured, _dir) = storage_config_with_temp_dir();
    let unconfigured_handle = NodeHandle::new(unconfigured);
    let error = unconfigured_handle
        .publish_signed_reputation_snapshot(signed_reputation_snapshot_fixture())
        .expect_err("missing external policy must fail closed");
    assert!(error.to_string().contains("no external trust policy"));
    assert!(
        unconfigured_handle
            .latest_signed_reputation_snapshot()
            .is_none()
    );

    let (configured, _dir) = storage_config_with_reputation_policy();
    let handle = NodeHandle::new(configured);
    let now = unix_now_secs();
    let mut adversarial = Vec::new();

    let mut bad_signature = signed_reputation_snapshot_fixture_with([0x51; 16], now, None);
    bad_signature.signatures[0].signature[0] ^= 0x80;
    adversarial.push(bad_signature);

    let mut wrong_policy = signed_reputation_snapshot_fixture_with([0x52; 16], now, None);
    wrong_policy.policy_digest[0] ^= 0x40;
    adversarial.push(wrong_policy);

    adversarial.push(signed_reputation_snapshot_fixture_with(
        [0x53; 16],
        now.saturating_sub(601),
        None,
    ));
    adversarial.push(signed_reputation_snapshot_fixture_with(
        [0x54; 16],
        now.saturating_add(60),
        None,
    ));

    let mut tampered_evidence = signed_reputation_snapshot_fixture_with([0x55; 16], now, None);
    tampered_evidence.scoring_evidence.provider_inputs[0]
        .metrics
        .por_success_bps -= 1;
    adversarial.push(tampered_evidence);

    let mut untrusted_signer = signed_reputation_snapshot_fixture_with([0x56; 16], now, None);
    untrusted_signer.signatures[0].signer_id = "attacker".to_owned();
    adversarial.push(untrusted_signer);

    let mut no_quorum = signed_reputation_snapshot_fixture_with([0x57; 16], now, None);
    no_quorum.signatures.clear();
    adversarial.push(no_quorum);

    for envelope in adversarial {
        handle
            .publish_signed_reputation_snapshot(envelope)
            .expect_err("adversarial signed envelope must be rejected");
        assert!(handle.latest_reputation_snapshot().is_none());
        assert_eq!(handle.pending_governance_publication_count(), 0);
    }
}

#[test]
fn reputation_trust_policy_loading_rejects_missing_noncanonical_and_unsafe_files() {
    let (_temp_dir, root) = canonical_temp_dir();
    let missing = root.join("missing-policy.to");
    let missing_config = disabled_reputation_policy_config(missing);
    assert!(matches!(
        NodeHandle::try_new(missing_config),
        Err(NodeInitError::ReputationTrustPolicy { .. })
    ));

    let malformed = root.join("malformed-policy.to");
    write_local_checkpoint_atomic(&malformed, b"not canonical Norito")
        .expect("write malformed policy");
    let malformed_config = disabled_reputation_policy_config(malformed);
    assert!(matches!(
        NodeHandle::try_new(malformed_config),
        Err(NodeInitError::ReputationTrustPolicy { .. })
    ));

    let oversized = root.join("oversized-policy.to");
    let oversized_bytes = vec![0_u8; MAX_REPUTATION_TRUST_POLICY_ENCODED_BYTES + 1];
    write_local_checkpoint_atomic(&oversized, &oversized_bytes).expect("write oversized policy");
    let oversized_config = disabled_reputation_policy_config(oversized);
    assert!(matches!(
        NodeHandle::try_new(oversized_config),
        Err(NodeInitError::ReputationTrustPolicy { .. })
    ));

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let target = root.join("valid-policy.to");
        write_local_checkpoint_atomic(
            &target,
            &reputation_trust_policy_fixture()
                .canonical_bytes()
                .expect("encode valid policy"),
        )
        .expect("write valid policy");

        let symlink_path = root.join("policy-symlink.to");
        symlink(&target, &symlink_path).expect("create policy symlink");
        let symlink_config = disabled_reputation_policy_config(symlink_path);
        assert!(matches!(
            NodeHandle::try_new(symlink_config),
            Err(NodeInitError::ReputationTrustPolicy { .. })
        ));

        let writable_path = root.join("writable-policy.to");
        write_local_checkpoint_atomic(
            &writable_path,
            &reputation_trust_policy_fixture()
                .canonical_bytes()
                .expect("encode writable policy"),
        )
        .expect("write policy before permission tamper");
        fs::set_permissions(&writable_path, fs::Permissions::from_mode(0o666))
            .expect("make policy writable by other users");
        let writable_config = disabled_reputation_policy_config(writable_path);
        assert!(matches!(
            NodeHandle::try_new(writable_config),
            Err(NodeInitError::ReputationTrustPolicy { .. })
        ));

        let hardlink_path = root.join("policy-hardlink.to");
        fs::hard_link(&target, &hardlink_path).expect("create policy hard link");
        let hardlink_config = disabled_reputation_policy_config(hardlink_path);
        assert!(matches!(
            NodeHandle::try_new(hardlink_config),
            Err(NodeInitError::ReputationTrustPolicy { .. })
        ));
    }
}

#[test]
fn reputation_snapshot_rejects_conflicting_ids_and_evicts_only_unreferenced_history() {
    let (base, _dir) = storage_config_with_reputation_policy();
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(base.data_dir().clone())
        .reputation_trust_policy_path(base.reputation_trust_policy_path().cloned())
        .runtime_retention(RuntimeRetentionPolicy::new(1, 1, 1024 * 1024))
        .build();
    let handle = NodeHandle::new(cfg);
    handle.set_governance_publisher(Arc::new(RecordingPublisher::default()));
    let first = signed_reputation_snapshot_fixture();
    handle
        .publish_signed_reputation_snapshot(first.clone())
        .expect("publish first snapshot");

    let conflicting = signed_reputation_snapshot_fixture_with(
        first.snapshot.snapshot_id,
        first.snapshot.generated_at_unix + 1,
        None,
    );
    let conflict_error = handle
        .publish_signed_reputation_snapshot(conflicting)
        .expect_err("conflicting canonical bytes under one id must fail");
    assert!(conflict_error.to_string().contains("conflicts"));

    let broken_head = signed_reputation_snapshot_fixture_with(
        [0x43; 16],
        first.snapshot.generated_at_unix + 1,
        None,
    );
    let head_error = handle
        .publish_signed_reputation_snapshot(broken_head)
        .expect_err("snapshot must extend current head");
    assert!(head_error.to_string().contains("exact retained head"));

    let next = signed_reputation_snapshot_fixture_with(
        [0x44; 16],
        first.snapshot.generated_at_unix + 1,
        Some(first.snapshot.snapshot_id),
    );
    handle
        .publish_signed_reputation_snapshot(next)
        .expect("unreferenced predecessor can be safely evicted");
    assert_eq!(
        handle
            .latest_reputation_snapshot()
            .map(|snapshot| snapshot.snapshot_id),
        Some([0x44; 16])
    );
    assert!(
        handle
            .reputation_snapshot(first.snapshot.snapshot_id)
            .is_none()
    );
    assert_eq!(handle.reputation_events_since(None, 10).len(), 1);
    assert_eq!(
        handle.reputation_events_since(None, 10)[0].snapshot_id,
        [0x44; 16]
    );
}

#[test]
fn reputation_snapshot_publish_failure_keeps_durable_state_for_exact_retry() {
    let (cfg, _dir) = storage_config_with_reputation_policy();
    let handle = NodeHandle::new(cfg.clone());
    let failing = Arc::new(FailingPublisher::default());
    handle.set_governance_publisher(failing.clone());
    let envelope = signed_reputation_snapshot_fixture();
    let snapshot = envelope.snapshot.clone();

    handle
        .publish_signed_reputation_snapshot(envelope.clone())
        .expect_err("external publisher failure is surfaced");
    assert_eq!(failing.attempts(), 1);
    assert_eq!(handle.pending_governance_publication_count(), 1);
    assert_eq!(
        handle.latest_reputation_snapshot(),
        Some(snapshot.clone()),
        "local commit must survive publication failure"
    );
    assert_eq!(handle.reputation_events_since(None, 10).len(), 1);
    drop(handle);

    let restored = NodeHandle::new(cfg);
    assert_eq!(
        restored.latest_reputation_snapshot(),
        Some(snapshot.clone())
    );
    assert_eq!(restored.reputation_events_since(None, 10).len(), 1);
    assert_eq!(
        restored.latest_signed_reputation_snapshot(),
        Some(envelope.clone())
    );
    assert_eq!(restored.pending_governance_publication_count(), 1);
    let recording = Arc::new(RecordingPublisher::default());
    restored
        .try_set_governance_publisher(recording.clone())
        .expect("publisher registration replays durable pending snapshot");
    assert_eq!(
        recording.take(),
        vec![envelope.canonical_bytes().expect("encode signed snapshot")]
    );
    assert_eq!(restored.pending_governance_publication_count(), 0);
    assert_eq!(restored.reputation_events_since(None, 10).len(), 1);
}

#[test]
fn reputation_restart_rejects_missing_or_changed_external_policy() {
    let (cfg, _dir) = storage_config_with_reputation_policy();
    let envelope = signed_reputation_snapshot_fixture();
    let handle = NodeHandle::new(cfg.clone());
    handle
        .publish_signed_reputation_snapshot(envelope)
        .expect("persist signed reputation envelope");
    drop(handle);

    let no_policy_config = StorageConfig::builder()
        .enabled(true)
        .data_dir(cfg.data_dir().clone())
        .build();
    assert!(matches!(
        NodeHandle::try_new(no_policy_config),
        Err(NodeInitError::Checkpoint {
            component: "auxiliary runtime",
            ..
        })
    ));

    let policy_path = cfg
        .reputation_trust_policy_path()
        .expect("configured reputation policy");
    let mut changed_policy = reputation_trust_policy_fixture();
    changed_policy.policy_id[0] ^= 0x01;
    write_local_checkpoint_atomic(
        policy_path,
        &changed_policy
            .canonical_bytes()
            .expect("encode changed policy"),
    )
    .expect("replace reputation policy");
    assert!(matches!(
        NodeHandle::try_new(cfg),
        Err(NodeInitError::Checkpoint {
            component: "auxiliary runtime",
            ..
        })
    ));
}

#[test]
fn reputation_restart_reuses_original_admission_time_for_freshness() {
    let mut short_policy = reputation_trust_policy_fixture();
    short_policy.max_snapshot_age_secs = 1;
    let (cfg, _dir) = storage_config_with_reputation_policy_fixture(&short_policy);
    let handle = NodeHandle::new(cfg.clone());
    let envelope = signed_reputation_snapshot_fixture_for_policy(
        &short_policy,
        [0x61; 16],
        unix_now_secs(),
        None,
    );
    handle
        .publish_signed_reputation_snapshot(envelope.clone())
        .expect("admit fresh signed envelope");
    drop(handle);

    std::thread::sleep(Duration::from_secs(2));
    let restored =
        NodeHandle::try_new(cfg).expect("restart replays the persisted original admission time");
    assert_eq!(restored.latest_signed_reputation_snapshot(), Some(envelope));
}

#[test]
fn governance_outbox_survives_restart_without_a_publisher_and_replays_on_registration() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let issuance = proof_token_issuance_fixture();
    let expected = to_bytes(&issuance).expect("encode proof-token issuance");
    let handle = NodeHandle::new(cfg.clone());

    handle
        .publish_proof_token_issuance(issuance)
        .expect("durably queue without a publisher");
    assert_eq!(handle.pending_governance_publication_count(), 1);
    drop(handle);

    let restored = NodeHandle::new(cfg.clone());
    assert_eq!(restored.pending_governance_publication_count(), 1);
    let recording = Arc::new(RecordingPublisher::default());
    restored
        .try_set_governance_publisher(recording.clone())
        .expect("replay pending issuance");
    assert_eq!(recording.take(), vec![expected]);
    assert_eq!(restored.pending_governance_publication_count(), 0);
    drop(restored);

    let acknowledged = NodeHandle::new(cfg);
    assert_eq!(acknowledged.pending_governance_publication_count(), 0);
}

#[test]
fn governance_outbox_deduplicates_pending_payloads_and_fails_closed_at_retention_limit() {
    let (base, _dir) = storage_config_with_temp_dir();
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(base.data_dir().clone())
        .runtime_retention(RuntimeRetentionPolicy::new(1, 1, 1024 * 1024))
        .build();
    let handle = NodeHandle::new(cfg);
    let first = proof_token_issuance_fixture();

    handle
        .publish_proof_token_issuance(first.clone())
        .expect("queue first issuance");
    handle
        .publish_proof_token_issuance(first)
        .expect("exact pending retry is idempotent");
    assert_eq!(handle.pending_governance_publication_count(), 1);

    let mut second = proof_token_issuance_fixture();
    second.token_id = [0x71; 16];
    second.token_blake3 = [0x72; 32];
    let err = handle
        .publish_proof_token_issuance(second)
        .expect_err("outbox retention exhaustion must fail closed");
    assert!(err.to_string().contains("retention exhausted"));
    assert_eq!(handle.pending_governance_publication_count(), 1);
}

#[test]
fn governance_outbox_replays_at_least_once_after_publish_before_ack_crash() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let issuance = proof_token_issuance_fixture();
    let expected = to_bytes(&issuance).expect("encode proof-token issuance");
    let handle = NodeHandle::new(cfg.clone());
    handle
        .publish_proof_token_issuance(issuance)
        .expect("queue issuance");
    let checkpoint_path = auxiliary_runtime_checkpoint_path(cfg.data_dir());
    let before_ack = fs::read(&checkpoint_path).expect("read pending checkpoint");

    let recording = Arc::new(RecordingPublisher::default());
    handle
        .try_set_governance_publisher(recording.clone())
        .expect("publish and acknowledge issuance");
    assert_eq!(handle.pending_governance_publication_count(), 0);

    write_local_checkpoint_atomic(&checkpoint_path, &before_ack)
        .expect("simulate crash before acknowledgement became durable");
    drop(handle);
    let restored = NodeHandle::new(cfg);
    restored
        .try_set_governance_publisher(recording.clone())
        .expect("at-least-once replay succeeds");
    assert_eq!(recording.take(), vec![expected.clone(), expected]);
    assert_eq!(restored.pending_governance_publication_count(), 0);
}

#[test]
fn governance_outbox_checkpoint_rejects_digest_kind_and_sequence_tampering() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = NodeHandle::new(cfg.clone());
    handle
        .publish_proof_token_issuance(proof_token_issuance_fixture())
        .expect("queue issuance");
    drop(handle);

    let path = auxiliary_runtime_checkpoint_path(cfg.data_dir());
    let original = fs::read(&path).expect("read auxiliary checkpoint");
    for tamper in 0..3 {
        let mut checkpoint: AuxiliaryRuntimeCheckpointV3 =
            norito::decode_from_bytes(&original).expect("decode auxiliary checkpoint");
        let entry = checkpoint
            .governance_outbox_entries
            .first_mut()
            .expect("pending outbox entry");
        match tamper {
            0 => entry.payload_digest[0] ^= 0x80,
            1 => entry.kind = GovernanceOutboxKindV1::DealSettlement,
            2 => entry.sequence = checkpoint.governance_outbox_next_sequence,
            _ => unreachable!(),
        }
        write_tampered_auxiliary_checkpoint(&path, &checkpoint);
        assert!(matches!(
            NodeHandle::try_new(cfg.clone()),
            Err(NodeInitError::Checkpoint {
                component: "auxiliary runtime",
                ..
            })
        ));
    }
    write_local_checkpoint_atomic(&path, &original).expect("restore original checkpoint");
    assert!(NodeHandle::try_new(cfg).is_ok());
}

#[test]
fn governance_outbox_checkpoint_rejects_semantically_tampered_audit_header() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = NodeHandle::new(cfg.clone());
    handle
        .publish_gc_audit_event(GcAuditPayloadV1 {
            version: GC_AUDIT_PAYLOAD_VERSION_V1,
            manifest_digest: [0x81; 32],
            provider_id: [0; 32],
            evicted_at_unix: 1_800_000_000,
            freed_bytes: 0,
            reason: GC_AUDIT_REASON_RETENTION_EXPIRED_PROVIDER_MISSING_V1.to_owned(),
            blocked_reason: Some(GC_AUDIT_BLOCKED_REPAIR_ACTIVE_V1.to_owned()),
        })
        .expect("queue blocked GC audit");
    assert_eq!(handle.pending_governance_publication_count(), 1);
    drop(handle);

    let (path, mut checkpoint) = read_auxiliary_checkpoint(&cfg);
    let entry = checkpoint
        .governance_outbox_entries
        .first_mut()
        .expect("pending audit entry");
    let mut audit: GcAuditEventV1 =
        norito::decode_from_bytes(&entry.payload_bytes).expect("decode GC audit event");
    audit.header.signer = "attacker".to_owned();
    entry.payload_bytes = norito::to_bytes(&audit).expect("encode tampered audit event");
    entry.payload_digest = *blake3::hash(&entry.payload_bytes).as_bytes();
    entry.binding_digest = governance_outbox_binding_digest(
        entry.version,
        entry.sequence,
        entry.kind,
        entry.payload_digest,
    );
    write_tampered_auxiliary_checkpoint(&path, &checkpoint);

    assert!(matches!(
        NodeHandle::try_new(cfg),
        Err(NodeInitError::Checkpoint {
            component: "auxiliary runtime",
            ..
        })
    ));
}

#[test]
fn reputation_checkpoint_rejects_event_snapshot_metadata_tampering() {
    let (cfg, _dir) = storage_config_with_reputation_policy();
    let handle = NodeHandle::new(cfg.clone());
    handle
        .publish_signed_reputation_snapshot(signed_reputation_snapshot_fixture())
        .expect("publish signed snapshot");
    drop(handle);

    let (path, mut checkpoint) = read_auxiliary_checkpoint(&cfg);
    checkpoint.reputation_events[0].snapshot_id = [0x99; 16];
    write_tampered_auxiliary_checkpoint(&path, &checkpoint);

    assert!(matches!(
        NodeHandle::try_new(cfg),
        Err(NodeInitError::Checkpoint {
            component: "auxiliary runtime",
            ..
        })
    ));
}

#[test]
fn reputation_checkpoint_rejects_envelope_admission_and_outbox_tampering() {
    let (cfg, _dir) = storage_config_with_reputation_policy();
    let handle = NodeHandle::new(cfg.clone());
    handle
        .publish_signed_reputation_snapshot(signed_reputation_snapshot_fixture())
        .expect("persist signed reputation envelope");
    drop(handle);

    let path = auxiliary_runtime_checkpoint_path(cfg.data_dir());
    let original = fs::read(&path).expect("read auxiliary checkpoint");
    for case in 0..7_u8 {
        let mut checkpoint: AuxiliaryRuntimeCheckpointV3 =
            norito::decode_from_bytes(&original).expect("decode auxiliary checkpoint");
        match case {
            0 => {
                checkpoint.reputation_snapshots[0].version ^= 1;
            }
            1 => checkpoint.reputation_snapshots[0].admitted_at_unix = 0,
            2 => {
                checkpoint.reputation_snapshots[0].envelope.signatures[0].signature[0] ^= 0x80;
            }
            3 => checkpoint.reputation_snapshots[0].envelope.policy_digest[0] ^= 0x40,
            4 => {
                checkpoint.reputation_snapshots[0]
                    .envelope
                    .scoring_evidence_digest[0] ^= 0x20;
            }
            5 => checkpoint.reputation_snapshots[0].encoded_len ^= 1,
            6 => {
                let replacement =
                    signed_reputation_snapshot_fixture_with([0x7A; 16], unix_now_secs(), None);
                let entry = checkpoint
                    .governance_outbox_entries
                    .first_mut()
                    .expect("pending reputation outbox entry");
                entry.payload_bytes = replacement
                    .canonical_bytes()
                    .expect("encode replacement signed envelope");
                entry.payload_digest = *blake3::hash(&entry.payload_bytes).as_bytes();
                entry.binding_digest = governance_outbox_binding_digest(
                    entry.version,
                    entry.sequence,
                    entry.kind,
                    entry.payload_digest,
                );
            }
            _ => unreachable!("bounded checkpoint tamper case"),
        }
        write_tampered_auxiliary_checkpoint(&path, &checkpoint);
        assert!(matches!(
            NodeHandle::try_new(cfg.clone()),
            Err(NodeInitError::Checkpoint {
                component: "auxiliary runtime",
                ..
            })
        ));
    }
}

#[test]
fn publish_appeal_finance_report_writes_governance_publisher() {
    let (_dir, handle, publisher) = node_with_recording_publisher();
    let report = appeal_finance_report_fixture();
    let expected = to_bytes(&report).expect("encode appeal finance report");

    handle
        .publish_appeal_finance_report(report.clone())
        .expect("publish appeal finance report");

    let published = publisher.take();
    assert_eq!(published, vec![expected]);
}

#[test]
fn publish_transparency_ledger_publication_writes_governance_publisher() {
    let (_dir, handle, publisher) = node_with_recording_publisher();
    let publication = transparency_ledger_publication_fixture();
    let expected = to_bytes(&publication).expect("encode transparency ledger publication");

    handle
        .publish_transparency_ledger_publication(publication.clone())
        .expect("publish transparency ledger publication");

    let published = publisher.take();
    assert_eq!(published, vec![expected]);
    let decoded: ModerationLedgerCyclePublicationV1 =
        norito::decode_from_bytes(&published[0]).expect("decode transparency ledger publication");
    assert_eq!(decoded.block.entry_count, 2);
    decoded.validate().expect("publication validates");
}

#[test]
fn direct_privacy_publication_rejects_unfenced_outbox_mutation() {
    let (_dir, handle, publisher) = node_with_recording_publisher();
    let publication = NodeHandle::build_privacy_aggregate_publication(
        *b"cycle-2026-wk-03",
        1_800_000_000,
        1_800_604_800,
        1_800_604_800,
        None,
        vec![privacy_aggregate_fixture("sfm4c-jurisdiction-a", 0xA0)],
    )
    .expect("build privacy aggregate publication");

    let error = handle
        .publish_transparency_ledger_publication(publication)
        .expect_err("direct privacy publication must not bypass leader fencing");
    assert!(
        error
            .to_string()
            .contains("must use the finalized release scheduler")
    );
    assert_eq!(handle.pending_governance_publication_count(), 0);
    assert!(publisher.take().is_empty());
}

#[test]
fn publish_proof_token_issuance_writes_governance_publisher() {
    let (_dir, handle, publisher) = node_with_recording_publisher();
    let issuance = proof_token_issuance_fixture();
    let expected = to_bytes(&issuance).expect("encode proof-token issuance");

    handle
        .publish_proof_token_issuance(issuance.clone())
        .expect("publish proof-token issuance");

    let published = publisher.take();
    assert_eq!(published, vec![expected]);
    let decoded: ProofTokenIssuanceV1 =
        norito::decode_from_bytes(&published[0]).expect("decode proof-token issuance");
    assert_eq!(decoded, issuance);
    decoded.validate().expect("issuance validates");
}

#[test]
fn publish_proof_token_base64_issuance_derives_and_writes_governance_publisher() {
    let (_dir, handle, publisher) = node_with_recording_publisher();

    let issuance = handle
        .publish_proof_token_base64_issuance(
            VALID_PROOF_TOKEN_B64,
            proof_token_signer_key_fixture(),
            Some([0x65; 32]),
            Some([0x66; 32]),
            vec![
                iroha_data_model::sorafs::transparency::ModerationLedgerMetadataV1 {
                    key: "issuer".to_string(),
                    value: "gateway-a".to_string(),
                },
            ],
        )
        .expect("publish proof-token issuance from base64");

    assert_eq!(issuance.token_id, [0x61; 16]);
    assert_eq!(issuance.issued_at_unix, 1_800_000_030);
    assert_eq!(issuance.expires_at_unix, Some(1_800_086_430));
    assert_eq!(issuance.moderation_action_code, 2);
    assert_eq!(issuance.signer_key, proof_token_signer_key_fixture());
    assert_eq!(issuance.blinded_digest, [0x64; 32]);
    assert_eq!(
        issuance.entry_ids,
        vec!["denylist/global".to_string(), "gar/policy/42".to_string()]
    );

    let published = publisher.take();
    assert_eq!(published.len(), 1);
    let decoded: ProofTokenIssuanceV1 =
        norito::decode_from_bytes(&published[0]).expect("decode proof-token issuance");
    assert_eq!(decoded, issuance);
}

#[test]
fn record_transparency_ledger_source_entry_is_idempotent_and_rejects_conflicts() {
    use iroha_data_model::sorafs::transparency::ModerationLedgerEntryKindV1;

    let (_dir, handle) = node_with_temp_storage();
    let entry = transparency_ledger_source_entry(
        "gar-1",
        1_800_000_010,
        ModerationLedgerEntryKindV1::GarEnforcementReceipt,
        "gar-receipt-1",
        0x50,
    );

    handle
        .record_transparency_ledger_source_entry(entry.clone())
        .expect("record source entry");
    handle
        .record_transparency_ledger_source_entry(entry.clone())
        .expect("exact duplicate is idempotent");

    let mut conflicting = entry;
    conflicting.payload_digest = [0xA5; 32];
    let err = handle
        .record_transparency_ledger_source_entry(conflicting)
        .expect_err("conflicting source entry rejected");

    assert!(
        err.to_string()
            .contains("conflicts with retained canonical data")
    );
    assert_eq!(handle.transparency_ledger_source_entry_count(), 1);
}

#[test]
fn publish_transparency_ledger_source_entries_builds_and_publishes_publication() {
    use iroha_data_model::sorafs::transparency::ModerationLedgerEntryKindV1;

    let (_dir, handle, publisher) = node_with_recording_publisher();
    for entry in [
        transparency_ledger_source_entry(
            "redaction-1",
            1_800_000_030,
            ModerationLedgerEntryKindV1::Redaction,
            "redaction-case-1",
            0x70,
        ),
        transparency_ledger_source_entry(
            "gar-1",
            1_800_000_010,
            ModerationLedgerEntryKindV1::GarEnforcementReceipt,
            "gar-receipt-1",
            0x50,
        ),
        transparency_ledger_source_entry(
            "hold-1",
            1_800_000_030,
            ModerationLedgerEntryKindV1::LegalHold,
            "hold-case-1",
            0x60,
        ),
        transparency_ledger_source_entry(
            "appeal-1",
            1_800_000_005,
            ModerationLedgerEntryKindV1::AppealOutcome,
            "appeal-case-1",
            0x40,
        ),
        transparency_ledger_source_entry(
            "future-1",
            1_800_604_900,
            ModerationLedgerEntryKindV1::EvidenceAccess,
            "evidence-view-1",
            0x80,
        ),
    ] {
        handle
            .record_transparency_ledger_source_entry(entry)
            .expect("record source entry");
    }

    let publication = handle
        .publish_transparency_ledger_cycle_from_source_entries(
            *b"cycle-src-pub001",
            1_800_000_000,
            1_800_604_800,
            1_800_604_801,
            Some([0x44; 32]),
        )
        .expect("publish transparency source cycle");

    publication.validate().expect("publication validates");
    assert_eq!(publication.block.entry_count, 4);
    assert_eq!(publication.block.previous_block_hash, Some([0x44; 32]));
    let subjects = publication
        .proofs
        .iter()
        .map(|proof| proof.entry.subject.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        subjects,
        vec![
            "appeal-case-1",
            "gar-receipt-1",
            "hold-case-1",
            "redaction-case-1"
        ]
    );
    for (index, proof) in publication.proofs.iter().enumerate() {
        assert_eq!(proof.entry.sequence, u64::try_from(index).unwrap() + 1);
        assert_eq!(proof.entry.cycle_id, publication.block.cycle_id);
        assert_ne!(proof.entry.entry_id, [0; 16]);
    }

    let published = publisher.take();
    assert_eq!(published.len(), 1);
    let decoded: ModerationLedgerCyclePublicationV1 =
        norito::decode_from_bytes(&published[0]).expect("decode transparency source publication");
    assert_eq!(decoded, publication);
}

#[test]
fn publish_transparency_ledger_source_entries_rejects_empty_window() {
    let (_dir, handle, publisher) = node_with_recording_publisher();

    let err = handle
        .publish_transparency_ledger_cycle_from_source_entries(
            *b"cycle-src-pub001",
            1_800_000_000,
            1_800_604_800,
            1_800_604_801,
            None,
        )
        .expect_err("empty source window rejected");

    assert!(err.to_string().contains("no source entries"));
    assert!(publisher.take().is_empty());
}

#[test]
fn record_concrete_transparency_source_entries_builds_publication() {
    use iroha_data_model::sorafs::{
        gar::GarEnforcementActionV1, transparency::ModerationLedgerEntryKindV1,
    };

    let (_dir, handle) = node_with_temp_storage();
    handle
        .record_gar_enforcement_receipt_transparency_entry(&gar_enforcement_receipt_fixture(
            GarEnforcementActionV1::LegalHold,
        ))
        .expect("record GAR receipt source entry");
    let moderation_event = SoraFsModerationBallotGovernanceEventV1 {
        version: SORAFS_MODERATION_BALLOT_GOVERNANCE_EVENT_VERSION_V1,
        sequence: 7,
        kind: SoraFsModerationBallotGovernanceEventKindV1::BallotTallied,
        generated_at_unix_ms: 1_800_000_020_000,
        case_id: "case-42".to_string(),
        round_id: "round-1".to_string(),
        juror_id: None,
        committed_count: 3,
        revealed_count: 3,
        challenge_count: 0,
        tally: Some(SoraFsModerationBallotGovernanceTallyV1 {
            case_id: "case-42".to_string(),
            round_id: "round-1".to_string(),
            counts: SoraFsModerationVoteCountsV1 {
                uphold: 1,
                overturn: 2,
                modify: 0,
                escalate: 0,
            },
            votes_total: 3,
            quorum: 2,
            winning_choice: Some(SoraFsModerationVoteChoiceV1::Overturn),
            contested: false,
            tallied_at_unix_ms: 1_800_000_020_000,
        }),
        challenge: None,
    };
    handle
        .record_moderation_ballot_governance_transparency_entry(&moderation_event)
        .expect("record moderation governance source entry");
    let report = appeal_finance_report_fixture();
    handle
        .record_appeal_finance_report_transparency_entry(&report)
        .expect("record appeal report source entry");
    let receipt = appeal_finance_settlement_receipt_fixture();
    handle
        .record_appeal_finance_settlement_receipt_transparency_entry(&receipt)
        .expect("record appeal settlement source entry");

    assert_eq!(handle.transparency_ledger_source_entry_count(), 4);
    let publication = handle
        .publish_transparency_ledger_cycle_from_source_entries(
            *b"cycle-src-pub002",
            1_800_000_000,
            1_800_604_800,
            1_800_604_801,
            None,
        )
        .expect("publish concrete source cycle");

    publication.validate().expect("publication validates");
    assert_eq!(publication.block.entry_count, 4);
    let kinds = publication
        .proofs
        .iter()
        .map(|proof| proof.entry.kind.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        kinds,
        vec![
            ModerationLedgerEntryKindV1::LegalHold,
            ModerationLedgerEntryKindV1::ModerationAction,
            ModerationLedgerEntryKindV1::AppealOutcome,
            ModerationLedgerEntryKindV1::AppealOutcome,
        ]
    );
    assert!(
        publication
            .proofs
            .iter()
            .any(|proof| proof.entry.subject == "docs.sora@docs.gateway.sora.net")
    );
    assert!(
        publication
            .proofs
            .iter()
            .any(|proof| proof.entry.subject == "case-42:drawdown_non_refund")
    );
}

#[test]
fn publish_privacy_aggregate_cycle_builds_and_publishes_publication() {
    use iroha_data_model::sorafs::transparency::ModerationLedgerEntryKindV1;

    let (_dir, handle, publisher) = node_with_recording_publisher();
    let cycle_id = *b"cycle-2026-wk-03";
    let aggregate_b = privacy_aggregate_fixture("sfm4c-jurisdiction-b", 0xB0);
    let aggregate_a = privacy_aggregate_fixture("sfm4c-jurisdiction-a", 0xA0);

    let publication = handle
        .publish_privacy_aggregate_cycle(
            cycle_id,
            1_800_000_000,
            1_800_604_800,
            1_800_604_801,
            None,
            vec![aggregate_b, aggregate_a],
        )
        .expect("publish privacy aggregate cycle");

    publication.validate().expect("publication validates");
    assert_eq!(publication.block.entry_count, 2);
    let subjects = publication
        .proofs
        .iter()
        .map(|proof| proof.entry.subject.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        subjects,
        vec!["sfm4c-jurisdiction-a", "sfm4c-jurisdiction-b"]
    );
    assert!(
        publication
            .proofs
            .iter()
            .all(|proof| proof.entry.kind == ModerationLedgerEntryKindV1::PrivacyAggregate)
    );

    let published = publisher.take();
    assert_eq!(published.len(), 1);
    let decoded: ModerationLedgerCyclePublicationV1 =
        norito::decode_from_bytes(&published[0]).expect("decode privacy aggregate publication");
    assert_eq!(decoded, publication);
}

#[test]
fn privacy_aggregate_publication_rejects_mixed_cycle_policy_or_randomness() {
    use iroha_data_model::sorafs::transparency::{
        ModerationPrivacyNoiseSourceV1, ModerationPrivacyThresholdPrfCommitmentV1,
    };

    let aggregate_a = privacy_aggregate_fixture("sfm4c-jurisdiction-a", 0xA0);
    let mut aggregate_b = privacy_aggregate_fixture("sfm4c-jurisdiction-b", 0xB0);
    aggregate_b.policy_digest = [0xD0; 32];
    let err = NodeHandle::build_privacy_aggregate_publication(
        *b"cycle-2026-wk-03",
        1_800_000_000,
        1_800_604_800,
        1_800_604_800,
        None,
        vec![aggregate_a.clone(), aggregate_b.clone()],
    )
    .expect_err("mixed policy digests are rejected");
    assert!(err.to_string().contains("mixed policy digests"));

    aggregate_b.policy_digest = aggregate_a.policy_digest;
    aggregate_b.noise_source =
        ModerationPrivacyNoiseSourceV1::ThresholdPrf(ModerationPrivacyThresholdPrfCommitmentV1 {
            commitment: [0xDD; 32],
        });
    let err = NodeHandle::build_privacy_aggregate_publication(
        *b"cycle-2026-wk-03",
        1_800_000_000,
        1_800_604_800,
        1_800_604_800,
        None,
        vec![aggregate_a, aggregate_b],
    )
    .expect_err("mixed privacy randomness commitments are rejected");
    assert!(err.to_string().contains("mixed privacy noise sources"));
}

#[test]
fn publish_privacy_aggregate_cycle_rejects_out_of_window_without_publishing() {
    let (_dir, handle, publisher) = node_with_recording_publisher();
    let mut aggregate = privacy_aggregate_fixture("sfm4c-jurisdiction-a", 0xA0);
    aggregate.window_start_unix = 1_799_999_999;

    let err = handle
        .publish_privacy_aggregate_cycle(
            *b"cycle-2026-wk-03",
            1_800_000_000,
            1_800_604_800,
            1_800_604_801,
            None,
            vec![aggregate],
        )
        .expect_err("out-of-window aggregate is rejected");

    assert!(
        err.to_string()
            .contains("window must equal the publication cycle")
    );
    assert!(publisher.take().is_empty());
}

#[test]
fn record_privacy_aggregate_source_event_is_idempotent_and_rejects_equivocation() {
    let (_dir, handle) = node_with_temp_storage();
    let event = privacy_source_event("event-a", "jurisdiction-a", 0xA0, 1_800_000_010);

    assert_eq!(
        handle
            .record_privacy_aggregate_source_event(event.clone())
            .expect("record source event"),
        PrivacySourceEventRecordOutcomeV1::Recorded
    );
    assert_eq!(
        handle
            .record_privacy_aggregate_source_event(event.clone())
            .expect("exact retry is idempotent"),
        PrivacySourceEventRecordOutcomeV1::AlreadyRecorded
    );
    let mut equivocation = event;
    equivocation.occurred_at_unix += 1;
    let err = handle
        .record_privacy_aggregate_source_event(equivocation)
        .expect_err("changed bytes under one event id are rejected");

    assert!(err.to_string().contains("idempotency key equivocation"));
    assert_eq!(handle.privacy_aggregate_source_event_count(), 1);
}

#[test]
fn publish_privacy_aggregate_cycle_from_source_events_suppresses_and_publishes() {
    use iroha_data_model::sorafs::transparency::{
        MODERATION_PRIVACY_RANDOMNESS_COMMITMENT_METADATA_KEY_V1, ModerationLedgerEntryKindV1,
    };

    let (_dir, handle, publisher) = node_with_recording_publisher();
    record_privacy_source_events(
        &handle,
        &[
            privacy_source_event("alpha-1", "jurisdiction-a", 0xA0, 1_800_000_010),
            privacy_source_event("alpha-2", "jurisdiction-a", 0xA0, 1_800_000_020),
            privacy_source_event("beta-1", "jurisdiction-b", 0xB0, 1_800_000_030),
            privacy_source_event("future-1", "jurisdiction-c", 0xC0, 1_800_604_900),
        ],
    );

    let config = privacy_aggregate_cycle_config();
    let cycle_prf_input = privacy_cycle_prf_input(
        &config,
        1_800_000_000,
        1_800_604_800,
        1_800_604_801,
        [0x5A; 32],
    );
    let publication = handle
        .publish_privacy_aggregate_cycle_from_source_events(PrivacyAggregateSourceCycleInput {
            cycle_id: *b"cycle-2026-wk-04",
            cycle_start_unix: 1_800_000_000,
            cycle_end_unix: 1_800_604_800,
            previous_block_hash: None,
            config,
            cycle_prf_input: Some(cycle_prf_input),
        })
        .expect("publish aggregate cycle from source events");

    publication.validate().expect("publication validates");
    assert_eq!(publication.block.entry_count, 2);
    let entry = &publication.proofs[0].entry;
    assert_eq!(entry.kind, ModerationLedgerEntryKindV1::PrivacyAggregate);
    assert!(entry.subject.contains("jurisdiction-a"));
    assert_eq!(entry.evidence_uris.len(), 0);
    assert!(
        entry
            .metadata
            .iter()
            .any(|item| { item.key == MODERATION_PRIVACY_RANDOMNESS_COMMITMENT_METADATA_KEY_V1 })
    );
    assert!(
        entry.metadata.iter().all(|item| !matches!(
            item.key.as_str(),
            "source_event_count" | "source_subject_count" | "suppressed_count"
        )),
        "public ledger metadata must not disclose exact private counts"
    );

    let published = publisher.take();
    assert_eq!(published.len(), 1);
    let decoded: ModerationLedgerCyclePublicationV1 =
        norito::decode_from_bytes(&published[0]).expect("decode aggregate publication");
    assert_eq!(decoded, publication);
}

#[test]
fn publish_privacy_aggregate_cycle_from_source_events_requires_cycle_prf_output() {
    let (_dir, handle, publisher) = node_with_recording_publisher();
    handle
        .record_privacy_aggregate_source_event(privacy_source_event(
            "alpha-1",
            "jurisdiction-a",
            0xA0,
            1_800_000_010,
        ))
        .expect("record source event");
    handle
        .record_privacy_aggregate_source_event(privacy_source_event(
            "alpha-2",
            "jurisdiction-a",
            0xA0,
            1_800_000_020,
        ))
        .expect("record source event");

    let err = handle
        .publish_privacy_aggregate_cycle_from_source_events(PrivacyAggregateSourceCycleInput {
            cycle_id: *b"cycle-2026-wk-04",
            cycle_start_unix: 1_800_000_000,
            cycle_end_unix: 1_800_604_800,
            previous_block_hash: None,
            config: privacy_aggregate_cycle_config(),
            cycle_prf_input: None,
        })
        .expect_err("missing cycle PRF output rejected");

    assert!(err.to_string().contains("hidden cycle PRF output"));
    assert!(publisher.take().is_empty());
}

#[test]
fn publish_due_privacy_aggregate_cycle_from_source_events_publishes_once() {
    let (cfg, _dir) = privacy_aggregate_storage_config_with_temp_dir();
    let handle = node_with_test_privacy_cycle_prf_provider(cfg);
    record_privacy_source_events(
        &handle,
        &[
            privacy_source_event("alpha-1", "jurisdiction-a", 0xA0, 110),
            privacy_source_event("alpha-2", "jurisdiction-a", 0xA0, 120),
            privacy_source_event("future-1", "jurisdiction-a", 0xA0, 220),
        ],
    );

    let outcome = handle
        .publish_due_privacy_aggregate_cycle_from_source_events(
            211,
            privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
            "publish-once".to_string(),
            privacy_aggregate_schedule_config(),
            privacy_aggregate_cycle_config(),
            Some(privacy_composition_budget_policy()),
        )
        .expect("publish due aggregate cycle");
    let publication = match outcome {
        PrivacyAggregateScheduleOutcome::Published {
            window,
            publication,
        } => {
            assert_eq!(window.cycle_start_unix, 100);
            assert_eq!(window.cycle_end_unix, 200);
            publication
        }
        other => panic!("expected published outcome, got {other:?}"),
    };
    assert_eq!(publication.block.cycle_start_unix, 100);
    assert_eq!(publication.block.cycle_end_unix, 200);
    assert_eq!(publication.block.generated_at_unix, 200);
    assert_eq!(publication.block.entry_count, 2);

    let repeated = handle
        .publish_due_privacy_aggregate_cycle_from_source_events(
            211,
            privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
            "publish-once".to_string(),
            privacy_aggregate_schedule_config(),
            privacy_aggregate_cycle_config(),
            Some(privacy_composition_budget_policy()),
        )
        .expect("repeat due aggregate cycle");
    assert!(matches!(
        repeated,
        PrivacyAggregateScheduleOutcome::Published { .. }
    ));
    assert_eq!(handle.pending_governance_publication_count(), 0);
    assert_eq!(
        handle
            .privacy_composition_budget_snapshot()
            .expect("privacy budget after exact replay")
            .chains[0]
            .charges
            .len(),
        1
    );
}

#[test]
fn publish_due_privacy_aggregate_cycle_from_source_events_catches_up_stale_windows() {
    let (cfg, _dir) = privacy_aggregate_storage_config_with_temp_dir();
    let handle = node_with_test_privacy_cycle_prf_provider(cfg);
    record_privacy_source_events(
        &handle,
        &[
            privacy_source_event("alpha-1", "jurisdiction-a", 0xA0, 110),
            privacy_source_event("alpha-2", "jurisdiction-a", 0xA0, 120),
            privacy_source_event("beta-1", "jurisdiction-b", 0xB0, 210),
            privacy_source_event("beta-2", "jurisdiction-b", 0xB0, 220),
        ],
    );

    let first = handle
        .publish_due_privacy_aggregate_cycle_from_source_events(
            311,
            privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
            "catchup-cycle-1".to_string(),
            privacy_aggregate_schedule_config(),
            privacy_aggregate_cycle_config(),
            Some(privacy_composition_budget_policy()),
        )
        .expect("publish first stale aggregate cycle");
    let first_publication = match first {
        PrivacyAggregateScheduleOutcome::Published {
            window,
            publication,
        } => {
            assert_eq!(window.cycle_start_unix, 100);
            assert_eq!(window.cycle_end_unix, 200);
            assert_eq!(publication.block.cycle_start_unix, 100);
            assert_eq!(publication.block.cycle_end_unix, 200);
            assert_eq!(publication.block.generated_at_unix, 200);
            publication
        }
        other => panic!("expected stale published outcome, got {other:?}"),
    };

    let second = handle
        .publish_due_privacy_aggregate_cycle_from_source_events(
            311,
            privacy_aggregate_cycle_id([0xB0; 32], 200, 300),
            "catchup-cycle-2".to_string(),
            privacy_aggregate_schedule_config(),
            privacy_aggregate_cycle_config(),
            Some(privacy_composition_budget_policy()),
        )
        .expect("publish latest aggregate cycle after catch-up");
    match second {
        PrivacyAggregateScheduleOutcome::Published {
            window,
            publication,
        } => {
            assert_eq!(window.cycle_start_unix, 200);
            assert_eq!(window.cycle_end_unix, 300);
            assert_eq!(publication.block.cycle_start_unix, 200);
            assert_eq!(publication.block.cycle_end_unix, 300);
            assert_eq!(publication.block.generated_at_unix, 300);
        }
        other => panic!("expected latest published outcome, got {other:?}"),
    }

    let replayed = handle
        .publish_due_privacy_aggregate_cycle_from_source_events(
            311,
            privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
            "catchup-cycle-1".to_string(),
            privacy_aggregate_schedule_config(),
            privacy_aggregate_cycle_config(),
            Some(privacy_composition_budget_policy()),
        )
        .expect("old exact request replays after the head advances");
    let replayed_publication = match replayed {
        PrivacyAggregateScheduleOutcome::Published { publication, .. } => publication,
        other => panic!("expected replayed publication, got {other:?}"),
    };
    assert_eq!(
        norito::to_bytes(&replayed_publication).expect("encode replayed publication"),
        norito::to_bytes(&first_publication).expect("encode original publication")
    );

    let mut rotated_delay = privacy_aggregate_schedule_config();
    rotated_delay.publish_delay_seconds = rotated_delay.publish_delay_seconds.saturating_add(1);
    let rotated_replay = handle
        .publish_due_privacy_aggregate_cycle_from_source_events(
            311,
            privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
            "catchup-cycle-1".to_string(),
            rotated_delay,
            privacy_aggregate_cycle_config(),
            Some(privacy_composition_budget_policy()),
        )
        .expect_err("old exact request cannot replay under a rotated release cadence");
    assert!(
        rotated_replay
            .to_string()
            .contains("cadence does not match the configured query lineage")
    );

    let stale_fresh = handle
        .publish_due_privacy_aggregate_cycle_from_source_events(
            411,
            privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
            "catchup-stale-fresh".to_string(),
            privacy_aggregate_schedule_config(),
            privacy_aggregate_cycle_config(),
            Some(privacy_composition_budget_policy()),
        )
        .expect_err("a fresh key cannot target an old terminal release");
    assert!(
        stale_fresh
            .to_string()
            .contains("does not match the direct successor")
    );

    let mismatched_old_key = handle
        .publish_due_privacy_aggregate_cycle_from_source_events(
            411,
            privacy_aggregate_cycle_id([0xB0; 32], 200, 300),
            "catchup-cycle-1".to_string(),
            privacy_aggregate_schedule_config(),
            privacy_aggregate_cycle_config(),
            Some(privacy_composition_budget_policy()),
        )
        .expect_err("an old key cannot be rebound to another cycle");
    assert!(
        mismatched_old_key
            .to_string()
            .contains("idempotency key equivocation")
    );
    assert_eq!(handle.pending_governance_publication_count(), 0);
    assert_eq!(
        handle
            .privacy_composition_budget_snapshot()
            .expect("privacy budget after catch-up")
            .chains[0]
            .charges
            .len(),
        2
    );
}

#[test]
fn privacy_cycle_prf_derives_distinct_requests_for_catch_up_windows() {
    let (cfg, _temp_dir) = privacy_aggregate_storage_config_with_temp_dir();
    let provider = Arc::new(TestPrivacyCyclePrfProvider::bound());
    let trait_provider: Arc<dyn ProductionPrivacyCyclePrfProviderV1> = provider.clone();
    let handle = NodeHandle::try_new_with_runtime_deps(
        cfg,
        with_fresh_test_fenced_privacy_runtime(test_privacy_crypto_runtime_deps(
            trait_provider,
            test_privacy_release_anchor(),
        )),
    )
    .expect("initialise node with recording threshold PRF provider");
    record_privacy_source_events(
        &handle,
        &[
            privacy_source_event("alpha-1", "jurisdiction-a", 0xA0, 110),
            privacy_source_event("beta-1", "jurisdiction-b", 0xB0, 210),
            privacy_source_event("beta-2", "jurisdiction-b", 0xB0, 220),
        ],
    );

    let first = handle
        .publish_due_privacy_aggregate_cycle_from_source_events(
            311,
            privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
            "prf-cycle-1".to_string(),
            privacy_aggregate_schedule_config(),
            privacy_aggregate_cycle_config(),
            Some(privacy_composition_budget_policy()),
        )
        .expect("publish first due aggregate cycle");
    match first {
        PrivacyAggregateScheduleOutcome::Published {
            window,
            publication,
        } => {
            assert_eq!(window.cycle_start_unix, 100);
            assert_eq!(window.cycle_end_unix, 200);
            assert_eq!(publication.block.entry_count, 2);
        }
        other => panic!("expected first published outcome, got {other:?}"),
    }
    let second = handle
        .publish_due_privacy_aggregate_cycle_from_source_events(
            311,
            privacy_aggregate_cycle_id([0xB0; 32], 200, 300),
            "prf-cycle-2".to_string(),
            privacy_aggregate_schedule_config(),
            privacy_aggregate_cycle_config(),
            Some(privacy_composition_budget_policy()),
        )
        .expect("publish second due aggregate cycle");
    match second {
        PrivacyAggregateScheduleOutcome::Published {
            window,
            publication,
        } => {
            assert_eq!(window.cycle_start_unix, 200);
            assert_eq!(window.cycle_end_unix, 300);
            assert_eq!(publication.block.entry_count, 2);
        }
        other => panic!("expected second published outcome, got {other:?}"),
    }
    assert_eq!(handle.pending_governance_publication_count(), 0);
    let requests = provider.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].policy_digest(), [0xC0; 32]);
    assert_eq!(requests[1].policy_digest(), [0xC0; 32]);
    assert_eq!(
        (requests[0].cycle_start_unix(), requests[0].cycle_end_unix()),
        (100, 200)
    );
    assert_eq!(
        (requests[1].cycle_start_unix(), requests[1].cycle_end_unix()),
        (200, 300)
    );
    assert_ne!(requests[0].cycle_id(), requests[1].cycle_id());
    assert_ne!(requests[0].binding_digest(), requests[1].binding_digest());
}

#[test]
fn privacy_cycle_prf_startup_requires_runtime_provider() {
    let (cfg, _temp_dir) = privacy_aggregate_storage_config_with_temp_dir();
    assert!(matches!(
        NodeHandle::try_new(cfg),
        Err(NodeInitError::PrivacyCyclePrfProviderQualification {
            error: TransparencyRuntimeProviderQualificationErrorV1::MissingProvider,
        })
    ));
}

#[test]
fn privacy_cycle_prf_qualification_fails_before_persistence() {
    let cases: [(
        Arc<dyn ProductionPrivacyCyclePrfProviderV1>,
        TransparencyRuntimeProviderQualificationErrorV1,
    ); 5] = [
        (
            Arc::new(TestPrivacyCyclePrfProvider::with_qualification(
                "threshold-prf:transparency:secondary",
                1,
                [0xC7; 32],
                false,
            )),
            TransparencyRuntimeProviderQualificationErrorV1::SubstitutedProvider,
        ),
        (
            Arc::new(TestPrivacyCyclePrfProvider::with_qualification(
                TEST_PRIVACY_CYCLE_PRF_PROVIDER_HANDLE,
                2,
                [0xC7; 32],
                false,
            )),
            TransparencyRuntimeProviderQualificationErrorV1::ConfiguredQualificationMismatch,
        ),
        (
            Arc::new(TestPrivacyCyclePrfProvider::with_qualification(
                TEST_PRIVACY_CYCLE_PRF_PROVIDER_HANDLE,
                1,
                [0xC8; 32],
                false,
            )),
            TransparencyRuntimeProviderQualificationErrorV1::ConfiguredQualificationMismatch,
        ),
        (
            Arc::new(TestPrivacyCyclePrfProvider::with_qualification(
                "threshold-prf:test:primary",
                1,
                [0xC7; 32],
                false,
            )),
            TransparencyRuntimeProviderQualificationErrorV1::TestMarkedProviderHandle,
        ),
        (
            Arc::new(TestPrivacyCyclePrfProvider::with_qualification(
                TEST_PRIVACY_CYCLE_PRF_PROVIDER_HANDLE,
                1,
                [0xC7; 32],
                true,
            )),
            TransparencyRuntimeProviderQualificationErrorV1::UnavailableOrStale,
        ),
    ];

    for (provider, expected) in cases {
        let (_temp_dir, root) = canonical_temp_dir();
        let cfg = privacy_aggregate_storage_config(&root);
        let data_dir = cfg.data_dir().clone();
        assert!(!data_dir.exists());
        let error = NodeHandle::try_new_with_runtime_deps(
            cfg,
            test_privacy_crypto_runtime_deps(provider, test_privacy_release_anchor()),
        )
        .expect_err("invalid production threshold-PRF qualification must fail startup");
        assert!(matches!(
            &error,
            NodeInitError::PrivacyCyclePrfProviderQualification { error }
                if *error == expected
        ));
        assert!(!error.to_string().contains("must-never-escape"));
        assert!(!format!("{error:?}").contains("must-never-escape"));
        assert!(
            !data_dir.exists(),
            "provider qualification must complete before persistence opens"
        );
    }
}

#[test]
fn differential_privacy_startup_requires_finalized_release_anchor() {
    let (cfg, _temp_dir) = privacy_aggregate_storage_config_with_temp_dir();
    assert!(matches!(
        NodeHandle::try_new_with_runtime_deps(
            cfg,
            NodeRuntimeDeps::default()
                .with_privacy_cycle_prf_provider(test_privacy_cycle_prf_provider()),
        ),
        Err(NodeInitError::PrivacyReleaseAnchorQualification {
            error: TransparencyRuntimeProviderQualificationErrorV1::MissingProvider,
        })
    ));
}

#[test]
fn differential_privacy_startup_requires_transparency_leader_lease_provider() {
    let (cfg, _temp_dir) = privacy_aggregate_storage_config_with_temp_dir();
    assert!(matches!(
        NodeHandle::try_new_with_runtime_deps(
            cfg,
            NodeRuntimeDeps::default()
                .with_privacy_cycle_prf_provider(test_privacy_cycle_prf_provider())
                .with_privacy_release_anchor(test_privacy_release_anchor()),
        ),
        Err(
            NodeInitError::TransparencyLeaderLeaseProviderQualification {
                error: TransparencyLeaderLeaseErrorV1::ProviderQualification(
                    TransparencyRuntimeProviderQualificationErrorV1::MissingProvider
                ),
            }
        )
    ));
}

#[test]
fn differential_privacy_startup_requires_fused_target_binding_and_both_runtime_roles() {
    let (_temp_dir, root) = canonical_temp_dir();
    let data_dir = root.join("storage");
    let without_binding = with_test_signed_governance_config(
        StorageConfig::builder()
            .enabled(true)
            .provider_id(Some(ProviderId::new([0x91; 32])))
            .data_dir(data_dir.clone())
            .privacy_aggregate_schedule(Some(privacy_aggregate_schedule_config()))
            .privacy_aggregate_policy(Some(privacy_aggregate_policy_config()))
            .privacy_cycle_prf_provider_binding(Some(test_privacy_cycle_prf_provider_binding()))
            .privacy_release_anchor_provider_binding(Some(test_privacy_release_anchor_binding()))
            .privacy_leader_lease_provider_binding(Some(test_transparency_leader_lease_binding())),
        &root,
    )
    .build();
    let error = NodeHandle::try_new_with_runtime_deps(
        without_binding,
        test_privacy_runtime_deps_without_fenced_target(),
    )
    .expect_err("privacy publication must require its configured fused target binding");
    assert!(
        error
            .to_string()
            .contains("requires an exact configured fused target binding")
    );
    assert!(!data_dir.exists());

    for (label, inject_writer, inject_reader, expected) in [
        (
            "missing writer",
            false,
            true,
            "requires an injected fused target writer",
        ),
        (
            "missing reader",
            true,
            false,
            "requires an injected authenticated authoritative-head reader",
        ),
    ] {
        let (_temp_dir, root) = canonical_temp_dir();
        let config = privacy_aggregate_storage_config(&root);
        let data_dir = config.data_dir().clone();
        let provider = Arc::new(TestFencedTransparencyProvider::bound());
        let mut deps = test_privacy_runtime_deps_without_fenced_target();
        if inject_writer {
            let writer: Arc<dyn FencedTransparencyPublisherV1> = provider.clone();
            deps = deps.with_fenced_transparency_publisher(writer);
        }
        if inject_reader {
            let reader: Arc<dyn FencedTransparencyAuthoritativeHeadReaderV1> = provider;
            deps = deps.with_fenced_transparency_head_reader(reader);
        }
        let error = NodeHandle::try_new_with_runtime_deps(config, deps).expect_err(label);
        assert!(
            error.to_string().contains(expected),
            "{label} produced unexpected error: {error}"
        );
        assert!(!data_dir.exists(), "{label} opened durable state");
    }
}

#[test]
fn fused_privacy_target_qualification_fails_before_persistence() {
    for (label, provider, expected) in [
        (
            "substituted handle",
            TestFencedTransparencyProvider::with_qualification(
                "governance-cas:transparency:privacy-secondary",
                GovernanceDagRuntimeProviderQualificationV1::new(1, [0xF7; 32]),
                false,
            ),
            "identity or policy does not match configuration",
        ),
        (
            "substituted revision",
            TestFencedTransparencyProvider::with_qualification(
                TEST_FENCED_TRANSPARENCY_PROVIDER_HANDLE,
                GovernanceDagRuntimeProviderQualificationV1::new(2, [0xF7; 32]),
                false,
            ),
            "identity or policy does not match configuration",
        ),
        (
            "substituted policy",
            TestFencedTransparencyProvider::with_qualification(
                TEST_FENCED_TRANSPARENCY_PROVIDER_HANDLE,
                GovernanceDagRuntimeProviderQualificationV1::new(1, [0xF8; 32]),
                false,
            ),
            "identity or policy does not match configuration",
        ),
        (
            "test-marked provider",
            TestFencedTransparencyProvider::with_qualification(
                "governance-cas:transparency:test",
                GovernanceDagRuntimeProviderQualificationV1::new(1, [0xF7; 32]),
                false,
            ),
            "identity or policy does not match configuration",
        ),
        (
            "stale provider",
            TestFencedTransparencyProvider::with_qualification(
                TEST_FENCED_TRANSPARENCY_PROVIDER_HANDLE,
                GovernanceDagRuntimeProviderQualificationV1::new(1, [0xF7; 32]),
                true,
            ),
            "unavailable, stale, or unqualified",
        ),
    ] {
        let (_temp_dir, root) = canonical_temp_dir();
        let config = privacy_aggregate_storage_config(&root);
        let data_dir = config.data_dir().clone();
        let provider = Arc::new(provider);
        let error = NodeHandle::try_new_with_runtime_deps(
            config,
            with_test_fenced_privacy_runtime(
                test_privacy_runtime_deps_without_fenced_target(),
                provider,
            ),
        )
        .expect_err(label);
        assert!(
            error.to_string().contains(expected),
            "{label} produced unexpected error: {error}"
        );
        assert!(!error.to_string().contains("must-never-escape"));
        assert!(!format!("{error:?}").contains("must-never-escape"));
        assert!(!data_dir.exists(), "{label} opened durable state");
    }
}

#[test]
fn fused_privacy_head_reader_must_match_the_writer_binding() {
    let (config, _temp_dir) = privacy_aggregate_storage_config_with_temp_dir();
    let data_dir = config.data_dir().clone();
    let writer: Arc<dyn FencedTransparencyPublisherV1> =
        Arc::new(TestFencedTransparencyProvider::bound());
    let reader: Arc<dyn FencedTransparencyAuthoritativeHeadReaderV1> =
        Arc::new(TestFencedTransparencyProvider::with_qualification(
            "governance-cas:transparency:privacy-secondary",
            GovernanceDagRuntimeProviderQualificationV1::new(1, [0xF7; 32]),
            false,
        ));
    let error = NodeHandle::try_new_with_runtime_deps(
        config,
        test_privacy_runtime_deps_without_fenced_target()
            .with_fenced_transparency_publisher(writer)
            .with_fenced_transparency_head_reader(reader),
    )
    .expect_err("substituted authoritative-head reader must fail startup");
    assert!(
        error
            .to_string()
            .contains("head reader identity or policy does not match configuration")
    );
    assert!(!data_dir.exists());
}

#[test]
fn disabled_privacy_publication_rejects_unrequested_fused_target_inputs() {
    for (label, config_binding, writer, reader, expected) in [
        (
            "configured binding",
            true,
            false,
            false,
            "binding is unexpected",
        ),
        ("runtime writer", false, true, false, "writer is unexpected"),
        ("runtime reader", false, false, true, "reader is unexpected"),
    ] {
        let (_temp_dir, root) = canonical_temp_dir();
        let mut builder = StorageConfig::builder().data_dir(root.join("storage"));
        if config_binding {
            builder = builder.privacy_fenced_publisher_binding(Some(
                test_fenced_transparency_provider_binding(),
            ));
        }
        let provider = Arc::new(TestFencedTransparencyProvider::bound());
        let mut deps = NodeRuntimeDeps::default();
        if writer {
            let provider: Arc<dyn FencedTransparencyPublisherV1> = provider.clone();
            deps = deps.with_fenced_transparency_publisher(provider);
        }
        if reader {
            let provider: Arc<dyn FencedTransparencyAuthoritativeHeadReaderV1> = provider;
            deps = deps.with_fenced_transparency_head_reader(provider);
        }
        let error = NodeHandle::try_new_with_runtime_deps(builder.build(), deps).expect_err(label);
        assert!(
            error.to_string().contains(expected),
            "{label} produced unexpected error: {error}"
        );
    }
}

#[test]
fn privacy_startup_without_explicit_signed_governance_root_fails_before_state() {
    let (_temp_dir, root) = canonical_temp_dir();
    let data_dir = root.join("storage");
    let governance_dir = root.join("governance");
    let config = StorageConfig::builder()
        .enabled(true)
        .provider_id(Some(ProviderId::new([0x91; 32])))
        .data_dir(data_dir.clone())
        .privacy_aggregate_schedule(Some(privacy_aggregate_schedule_config()))
        .privacy_aggregate_policy(Some(privacy_aggregate_policy_config()))
        .privacy_cycle_prf_provider_binding(Some(test_privacy_cycle_prf_provider_binding()))
        .privacy_release_anchor_provider_binding(Some(test_privacy_release_anchor_binding()))
        .privacy_leader_lease_provider_binding(Some(test_transparency_leader_lease_binding()))
        .privacy_fenced_publisher_binding(Some(test_fenced_transparency_provider_binding()))
        .build();
    assert!(config.governance_dir().is_none());
    let provider = Arc::new(TestFencedTransparencyProvider::bound());
    let error = NodeHandle::try_new_with_runtime_deps(
        config,
        with_test_fenced_privacy_runtime(
            test_privacy_runtime_deps_without_fenced_target(),
            Arc::clone(&provider),
        ),
    )
    .expect_err("privacy publication must not derive an unsigned local publisher root");
    assert!(
        error
            .to_string()
            .contains("requires an explicit signed Governance DAG directory"),
        "unexpected startup error: {error}"
    );
    assert!(!data_dir.exists());
    assert!(!governance_dir.exists());
    let state = provider.state.lock().expect("fused target state");
    assert!(state.head.is_none());
    assert!(state.publications.is_empty());
    assert!(state.receipts.is_empty());
}

#[test]
fn disabled_privacy_publication_rejects_unrequested_leader_lease_provider() {
    let (_temp_dir, root) = canonical_temp_dir();
    let cfg = StorageConfig::builder()
        .data_dir(root.join("storage"))
        .build();
    assert!(matches!(
        NodeHandle::try_new_with_runtime_deps(
            cfg,
            NodeRuntimeDeps::default().with_transparency_leader_lease_provider(
                test_transparency_leader_lease_provider(),
            ),
        ),
        Err(
            NodeInitError::TransparencyLeaderLeaseProviderQualification {
                error: TransparencyLeaderLeaseErrorV1::ProviderQualification(
                    TransparencyRuntimeProviderQualificationErrorV1::UnexpectedProvider
                ),
            }
        )
    ));
}

#[test]
fn privacy_cycle_prf_rejects_zero_output_before_provider_boundary() {
    assert_eq!(
        PrivacyCyclePrfOutputV1::new([0; 32]).expect_err("zero output must fail"),
        PrivacyCyclePrfInputErrorV1::ZeroOutput
    );
}

#[test]
fn privacy_cycle_prf_redacts_failed_provider_diagnostics() {
    let (cfg, _temp_dir) = privacy_aggregate_storage_config_with_temp_dir();
    let provider: Arc<dyn ProductionPrivacyCyclePrfProviderV1> = Arc::new(
        TestPrivacyCyclePrfProvider::failing(PrivacyCyclePrfProviderErrorV1::Internal),
    );
    let handle = NodeHandle::try_new_with_runtime_deps(
        cfg,
        with_fresh_test_fenced_privacy_runtime(test_privacy_crypto_runtime_deps(
            provider,
            test_privacy_release_anchor(),
        )),
    )
    .expect("initialise node with error-injecting threshold PRF provider");
    record_privacy_source_events(
        &handle,
        &[
            privacy_source_event("alpha-1", "jurisdiction-a", 0xA0, 110),
            privacy_source_event("alpha-2", "jurisdiction-a", 0xA0, 120),
        ],
    );
    let error = handle
        .publish_due_configured_privacy_aggregate_cycle_from_source_events(
            privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
            "failed-provider".to_string(),
        )
        .expect_err("failed provider output must fail closed");
    assert_eq!(
        error.to_string(),
        "runtime threshold PRF provider internal failure"
    );
    assert!(
        !error
            .to_string()
            .contains("TEST-PRF-VENDOR-DIAGNOSTIC-MUST-NOT-LEAK")
    );
}

#[test]
fn privacy_cycle_prf_debug_redacts_runtime_crypto_provider_implementations() {
    let (_temp_dir, root) = canonical_temp_dir();
    let config = with_test_signed_governance_config(
        StorageConfig::builder()
            .enabled(true)
            .provider_id(Some(ProviderId::new([0x91; 32])))
            .data_dir(root.join("storage"))
            .moderation_quarantine_key_provider(Some(test_quarantine_key_provider_config()))
            .privacy_aggregate_schedule(Some(privacy_aggregate_schedule_config()))
            .privacy_aggregate_policy(Some(privacy_aggregate_policy_config()))
            .privacy_cycle_prf_provider_binding(Some(test_privacy_cycle_prf_provider_binding()))
            .privacy_release_anchor_provider_binding(Some(test_privacy_release_anchor_binding()))
            .privacy_leader_lease_provider_binding(Some(test_transparency_leader_lease_binding()))
            .privacy_fenced_publisher_binding(Some(test_fenced_transparency_provider_binding())),
        &root,
    )
    .build();
    let privacy_provider: Arc<dyn ProductionPrivacyCyclePrfProviderV1> =
        Arc::new(TestPrivacyCyclePrfProvider::bound());
    let quarantine_wrapper = test_quarantine_key_wrapper();
    let runtime_deps = with_fresh_test_fenced_privacy_runtime(
        NodeRuntimeDeps::default()
            .with_moderation_quarantine_key_wrapper(quarantine_wrapper)
            .with_privacy_cycle_prf_provider(privacy_provider)
            .with_privacy_release_anchor(test_privacy_release_anchor())
            .with_transparency_leader_lease_provider(test_transparency_leader_lease_provider()),
    );
    let runtime_debug = format!("{runtime_deps:?}");
    assert!(runtime_debug.contains("fenced_transparency_publisher: true"));
    assert!(runtime_debug.contains("fenced_transparency_head_reader: true"));
    assert!(!runtime_debug.contains("TestFencedTransparencyProvider"));
    let node = NodeHandle::try_new_with_runtime_deps(config, runtime_deps)
        .expect("initialise node with runtime crypto providers");
    let debug = format!("{node:?}");
    assert!(debug.contains("ModerationQuarantineKeyWrapper(<runtime-only>)"));
    assert!(debug.contains("PrivacyCyclePrfProviderV1(<runtime-only>)"));
    assert!(debug.contains("PrivacyReleaseAnchorV1(<runtime-only>)"));
    assert!(debug.contains("TransparencyLeaderLeaseProviderV1(<runtime-only>)"));
    assert!(!debug.contains("kms:test/quarantine-v1"));
    assert!(!debug.contains("TEST-PRF-VENDOR-DIAGNOSTIC-MUST-NOT-LEAK"));
}

#[test]
fn publish_due_configured_privacy_aggregate_cycle_uses_storage_config() {
    let (_temp_dir, root) = canonical_temp_dir();
    let schedule = privacy_aggregate_schedule_config();
    let cfg = privacy_aggregate_storage_config(&root);
    let handle = node_with_test_privacy_cycle_prf_provider(cfg);
    assert_eq!(
        handle.configured_privacy_aggregate_schedule(),
        Some(schedule)
    );
    assert!(handle.has_governance_publisher());
    record_privacy_source_events(
        &handle,
        &[
            privacy_source_event("alpha-1", "jurisdiction-a", 0xA0, 110),
            privacy_source_event("alpha-2", "jurisdiction-a", 0xA0, 120),
        ],
    );

    let outcome = handle
        .publish_due_configured_privacy_aggregate_cycle_from_source_events(
            privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
            "configured-cycle-1".to_string(),
        )
        .expect("publish configured aggregate cycle");
    let publication = match outcome {
        PrivacyAggregateScheduleOutcome::Published {
            window,
            publication,
        } => {
            assert_eq!(window.cycle_start_unix, 100);
            assert_eq!(window.cycle_end_unix, 200);
            publication
        }
        other => panic!("expected published outcome, got {other:?}"),
    };
    assert_eq!(publication.block.generated_at_unix, 200);
    assert_eq!(handle.pending_governance_publication_count(), 0);
    assert_eq!(handle.privacy_aggregate_source_event_count(), 0);
    let budget = handle
        .privacy_composition_budget_snapshot()
        .expect("privacy composition budget snapshot");
    assert_eq!(budget.chains.len(), 1);
    assert_eq!(budget.chains[0].charges.len(), 1);
    assert_eq!(
        budget.chains[0].charges[0].cycle_id,
        publication.block.cycle_id
    );
    assert_eq!(
        handle
            .record_privacy_aggregate_source_event(privacy_source_event(
                "alpha-1",
                "jurisdiction-a",
                0xA0,
                110,
            ))
            .expect("processed event retry remains idempotent"),
        PrivacySourceEventRecordOutcomeV1::AlreadyRecorded
    );
    let replay_error = handle
        .record_privacy_aggregate_source_event(privacy_source_event(
            "late-replay",
            "jurisdiction-a",
            0xA0,
            110,
        ))
        .expect_err("a finalized release window must reject later source events");
    assert!(
        replay_error
            .to_string()
            .contains("targets a finalized release window")
    );
    assert_eq!(handle.privacy_aggregate_source_event_count(), 0);
}

#[test]
fn privacy_publication_budget_state_and_fused_head_restore_atomically() {
    let (cfg, _temp_dir) = privacy_aggregate_storage_config_with_temp_dir();
    let anchor = Arc::new(TestPrivacyReleaseAnchor::default());
    let fused_provider = Arc::new(TestFencedTransparencyProvider::bound());
    let source = NodeHandle::try_new_with_runtime_deps(
        cfg.clone(),
        with_test_fenced_privacy_runtime(
            test_privacy_crypto_runtime_deps_with_anchor(anchor.clone()),
            fused_provider.clone(),
        ),
    )
    .expect("initialise source node with shared release anchor");
    record_privacy_source_events(
        &source,
        &[
            privacy_source_event("alpha-1", "jurisdiction-a", 0xA0, 110),
            privacy_source_event("alpha-2", "jurisdiction-a", 0xA0, 120),
        ],
    );

    let published = source
        .publish_due_configured_privacy_aggregate_cycle_from_source_events(
            privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
            "restore-cycle-1".to_string(),
        )
        .expect("commit configured privacy cycle through the fused publisher");
    let cycle_id = match published {
        PrivacyAggregateScheduleOutcome::Published { publication, .. } => {
            publication.block.cycle_id
        }
        other => panic!("expected published outcome, got {other:?}"),
    };
    assert_eq!(source.pending_governance_publication_count(), 0);
    assert_eq!(source.privacy_aggregate_source_event_count(), 0);
    let persisted_fencing_floor = source
        .transparency_leader_lease_fencing_floor()
        .expect("read source leader-lease fencing floor")
        .expect("privacy publication has a leader-lease provider");
    assert!(persisted_fencing_floor > 0);
    source
        .revalidate_fenced_privacy_runtime()
        .expect("current fused head and inclusion revalidate");
    fused_provider.override_authoritative_head(Some(None));
    let error = source
        .revalidate_fenced_privacy_runtime()
        .expect_err("post-construction target rollback must fail preflight");
    assert!(
        error.to_string().contains("authoritative")
            || error.to_string().contains("ancestry")
            || error.to_string().contains("unavailable"),
        "unexpected target rollback error: {error}"
    );
    fused_provider.override_authoritative_head(None);
    source
        .revalidate_fenced_privacy_runtime()
        .expect("restored authoritative target revalidates");
    drop(source);

    let restored = NodeHandle::try_new_with_runtime_deps(
        cfg,
        with_test_fenced_privacy_runtime(
            test_privacy_crypto_runtime_deps_with_anchor(anchor),
            fused_provider,
        ),
    )
    .expect("restore node with shared release anchor");
    assert_eq!(restored.pending_governance_publication_count(), 0);
    assert_eq!(restored.privacy_aggregate_source_event_count(), 0);
    assert_eq!(
        restored
            .transparency_leader_lease_fencing_floor()
            .expect("read restored leader-lease fencing floor"),
        Some(persisted_fencing_floor)
    );
    let budget = restored
        .privacy_composition_budget_snapshot()
        .expect("restored privacy budget");
    assert_eq!(budget.chains.len(), 1);
    assert_eq!(budget.chains[0].charges.len(), 1);
    assert_eq!(budget.chains[0].charges[0].cycle_id, cycle_id);

    let repeated = restored
        .publish_due_configured_privacy_aggregate_cycle_from_source_events(
            privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
            "restore-cycle-1".to_string(),
        )
        .expect("repeat restored privacy cycle");
    assert!(matches!(
        repeated,
        PrivacyAggregateScheduleOutcome::Published { .. }
    ));
    assert_eq!(
        restored
            .privacy_composition_budget_snapshot()
            .expect("budget after replay")
            .chains[0]
            .charges
            .len(),
        1
    );

    assert_eq!(restored.pending_governance_publication_count(), 0);
}

#[test]
fn privacy_publish_receipt_checkpoint_rejects_pre_due_observation_and_delay_tampering() {
    let (cfg, _temp_dir) = privacy_aggregate_storage_config_with_temp_dir();
    let checkpoint_path = auxiliary_runtime_checkpoint_path(cfg.data_dir());
    let anchor = Arc::new(TestPrivacyReleaseAnchor::default());
    let fused_provider = Arc::new(TestFencedTransparencyProvider::bound());
    let source = NodeHandle::try_new_with_runtime_deps(
        cfg.clone(),
        with_test_fenced_privacy_runtime(
            test_privacy_crypto_runtime_deps_with_anchor(anchor.clone()),
            fused_provider.clone(),
        ),
    )
    .expect("initialise privacy receipt source node");
    assert!(matches!(
        source
            .publish_due_configured_privacy_aggregate_cycle_from_source_events(
                privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
                "receipt-tamper-cycle-1".to_string(),
            )
            .expect("commit privacy release"),
        PrivacyAggregateScheduleOutcome::Published { .. }
    ));
    drop(source);

    let original = fs::read(&checkpoint_path).expect("read privacy receipt checkpoint");
    for tamper in 0..2 {
        let mut checkpoint: AuxiliaryRuntimeCheckpointV3 =
            norito::decode_from_bytes(&original).expect("decode privacy receipt checkpoint");
        let receipt = checkpoint
            .privacy_publish_request_receipts
            .first_mut()
            .expect("privacy publish receipt");
        match tamper {
            0 => receipt.requested_now_unix = receipt.due_at_unix.saturating_sub(1),
            1 => {
                receipt.publish_delay_seconds = receipt.publish_delay_seconds.saturating_add(1);
            }
            _ => unreachable!("bounded privacy receipt tamper case"),
        }
        write_local_checkpoint_atomic(
            &checkpoint_path,
            &norito::to_bytes(&checkpoint).expect("encode tampered privacy receipt checkpoint"),
        )
        .expect("write tampered privacy receipt checkpoint");
        let error = NodeHandle::try_new_with_runtime_deps(
            cfg.clone(),
            with_test_fenced_privacy_runtime(
                test_privacy_crypto_runtime_deps_with_anchor(anchor.clone()),
                fused_provider.clone(),
            ),
        )
        .expect_err("tampered privacy publish receipt must fail restart");
        assert!(matches!(
            error,
            NodeInitError::Checkpoint {
                component: "auxiliary runtime",
                ..
            }
        ));
    }
    write_local_checkpoint_atomic(&checkpoint_path, &original)
        .expect("restore canonical privacy receipt checkpoint");
    NodeHandle::try_new_with_runtime_deps(
        cfg,
        with_test_fenced_privacy_runtime(
            test_privacy_crypto_runtime_deps_with_anchor(anchor),
            fused_provider,
        ),
    )
    .expect("canonical privacy receipt checkpoint restores");
}

#[test]
fn privacy_source_receipt_only_checkpoint_rejects_oversized_event_id() {
    let (cfg, _temp_dir) = privacy_aggregate_storage_config_with_temp_dir();
    let checkpoint_path = auxiliary_runtime_checkpoint_path(cfg.data_dir());
    let anchor = Arc::new(TestPrivacyReleaseAnchor::default());
    let source = NodeHandle::try_new_with_runtime_deps(
        cfg.clone(),
        with_fresh_test_fenced_privacy_runtime(test_privacy_crypto_runtime_deps_with_anchor(
            anchor.clone(),
        )),
    )
    .expect("initialise privacy source-receipt node");
    source
        .record_privacy_aggregate_source_event(privacy_source_event(
            "receipt-only-event",
            "jurisdiction-a",
            0xA0,
            110,
        ))
        .expect("record privacy source event");
    assert!(matches!(
        source
            .publish_due_configured_privacy_aggregate_cycle_from_source_events(
                privacy_aggregate_cycle_id([0xB0; 32], 100, 200),
                "receipt-only-cycle-1".to_string(),
            )
            .expect("commit privacy release"),
        PrivacyAggregateScheduleOutcome::Published { .. }
    ));
    assert_eq!(source.privacy_aggregate_source_event_count(), 0);
    drop(source);

    let bytes = fs::read(&checkpoint_path).expect("read receipt-only checkpoint");
    let mut checkpoint: AuxiliaryRuntimeCheckpointV3 =
        norito::decode_from_bytes(&bytes).expect("decode receipt-only checkpoint");
    assert!(checkpoint.privacy_source_events.is_empty());
    checkpoint
        .privacy_source_event_receipts
        .first_mut()
        .expect("retained source-event receipt")
        .event_id = "x".repeat(MODERATION_LEDGER_MAX_PUBLIC_TEXT_BYTES_V1 + 1);
    write_local_checkpoint_atomic(
        &checkpoint_path,
        &norito::to_bytes(&checkpoint).expect("encode oversized receipt-only checkpoint"),
    )
    .expect("write oversized receipt-only checkpoint");

    let error = NodeHandle::try_new_with_runtime_deps(
        cfg,
        with_fresh_test_fenced_privacy_runtime(test_privacy_crypto_runtime_deps_with_anchor(
            anchor,
        )),
    )
    .expect_err("oversized retained source-event receipt must fail restart");
    assert!(matches!(
        error,
        NodeInitError::Checkpoint {
            component: "auxiliary runtime",
            ..
        }
    ));
}
