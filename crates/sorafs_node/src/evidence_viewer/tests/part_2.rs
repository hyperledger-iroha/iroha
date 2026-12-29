#[test]
fn restart_verifies_every_archive_generation_and_rejects_lineage_gaps() {
    fn build_two_generation_archive(
        fixture: &EvidenceViewerFixture,
    ) -> (
        EvidenceViewerServiceV1,
        EvidenceViewerSignedCompactionArchiveHeadV1,
        EvidenceViewerSignedCompactionArchiveHeadV1,
    ) {
        let service = fixture.open();
        for idempotency_key in [[0xE4; 32], [0xE5; 32]] {
            fixture.issue_challenge(
                &service,
                JUROR_ACCOUNT,
                EvidenceViewerRoleV1::Juror,
                idempotency_key,
                BASE_UNIX_MS,
            );
        }
        let cutoff = BASE_UNIX_MS + fixture.config.challenge_ttl_ms;
        let first = service
            .compact_expired_tick(cutoff)
            .expect("first historical archive transition")
            .expect("first expired record");
        let second = service
            .compact_expired_tick(cutoff)
            .expect("second historical archive transition")
            .expect("second expired record");
        (service, first, second)
    }

    let mut missing_fixture = EvidenceViewerFixture::new();
    missing_fixture.config.compaction_max_records = 1;
    let (missing_service, first, second) = build_two_generation_archive(&missing_fixture);
    assert_eq!(second.predecessor_head_digest, Some(first.head_digest));
    assert_eq!(
        second.predecessor_operation_id,
        Some(first.operation_id),
        "the signed successor must retain a recoverable predecessor operation"
    );
    verify_compaction_archive_lineage_link(&second, &first)
        .expect("contiguous authenticated generations");
    let mut jumped = second.clone();
    jumped.generation = jumped.generation.saturating_add(1);
    assert_eq!(
        verify_compaction_archive_lineage_link(&jumped, &first),
        Err(EvidenceViewerErrorV1::InvalidCheckpoint),
        "a signed lineage link must reject generation jumps"
    );
    drop(missing_service);
    missing_fixture
        .compaction_archive
        .remove_artifact(first.operation_id);
    assert_eq!(
        missing_fixture
            .open_with(missing_fixture.config.clone(), missing_fixture.deps.clone(),)
            .expect_err("restart must fail when an old generation is missing"),
        EvidenceViewerErrorV1::RuntimeUnavailable
    );

    let mut corrupt_fixture = EvidenceViewerFixture::new();
    corrupt_fixture.config.compaction_max_records = 1;
    let (corrupt_service, corrupt_first, _) = build_two_generation_archive(&corrupt_fixture);
    drop(corrupt_service);
    let mut corrupt_bytes = corrupt_fixture
        .compaction_archive
        .artifact(corrupt_first.operation_id);
    let last = corrupt_bytes
        .last_mut()
        .expect("non-empty historical archive artifact");
    *last ^= 1;
    corrupt_fixture
        .compaction_archive
        .replace_artifact(corrupt_first.operation_id, corrupt_bytes);
    assert_eq!(
        corrupt_fixture
            .open_with(corrupt_fixture.config.clone(), corrupt_fixture.deps.clone(),)
            .expect_err("restart must fail when an old generation is corrupt"),
        EvidenceViewerErrorV1::InvalidCheckpoint
    );
}

#[test]
fn live_refresh_rejects_a_missing_historical_archive_before_adoption() {
    assert_live_refresh_rejects_historical_archive_damage(
        false,
        EvidenceViewerErrorV1::RuntimeUnavailable,
    );
}

#[test]
fn live_refresh_rejects_a_corrupt_historical_archive_before_adoption() {
    assert_live_refresh_rejects_historical_archive_damage(
        true,
        EvidenceViewerErrorV1::InvalidCheckpoint,
    );
}

#[test]
fn compaction_archive_decode_rejects_a_maximal_nested_length_prefix() {
    let mut fixture = EvidenceViewerFixture::new();
    fixture.config.compaction_max_records = 7;
    let sequence_limit = compaction_archive_sequence_limit(&fixture.config);
    assert_eq!(sequence_limit, 7);

    let framed = norito::core::frame_bare_with_header_flags::<Vec<ChallengeRecordV1>>(
        &u64::MAX.to_le_bytes(),
        0,
    )
    .expect("frame malicious nested sequence prefix");
    let maximum_bytes =
        usize::try_from(compaction_archive_max_bytes(&fixture.config)).expect("byte limit");
    let limits = norito::DecodeLimits::new(
        sequence_limit,
        maximum_bytes,
        sequence_limit.saturating_mul(2),
        maximum_bytes.saturating_mul(4),
        64,
    );
    let error = norito::decode_from_bytes_with_limits::<Vec<ChallengeRecordV1>>(&framed, limits)
        .expect_err("maximal declared record count must fail before allocation");
    assert!(matches!(
        error,
        norito::core::Error::SequenceLengthExceeded {
            length: u64::MAX,
            limit: 7
        }
    ));
}

#[test]
fn archive_policy_drift_during_install_never_prunes_state() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0xE3; 32],
        BASE_UNIX_MS,
    );
    fixture
        .compaction_archive
        .qualification
        .drift_policy_after_next_operation([0xF2; 32]);
    assert_eq!(
        service
            .compact_expired_tick(BASE_UNIX_MS + fixture.config.challenge_ttl_ms)
            .expect_err("archive policy drift must fail closed"),
        EvidenceViewerErrorV1::RuntimeUnavailable
    );
    assert_eq!(
        service
            .audit_status()
            .expect("archive drift preserves source state")
            .challenge_count,
        1
    );
}

#[test]
fn archive_compaction_rejects_forgery_forks_rollback_and_trailing_data() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    let archive = fixture.compaction_archive.clone();
    fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0xD2; 32],
        BASE_UNIX_MS,
    );
    let request = EvidenceViewerCompactionArchiveRequestV1 {
        expected_checkpoint_anchor: service
            .audit_status()
            .expect("source audit status")
            .checkpoint_anchor,
        expected_archive_head_digest: None,
        compacted_through_unix_ms: BASE_UNIX_MS + 120_000,
        maximum_records: 1,
    };
    let substituted_archive = Arc::new(MockCompactionArchive::new(
        "object-lock:prod-evidence-archive-secondary",
    ));
    let mut substituted_deps = fixture.deps.clone();
    substituted_deps.compaction_archive = substituted_archive.clone();
    assert_eq!(
        fixture
            .open_with(fixture.config.clone(), substituted_deps)
            .expect_err("substituted archive identity must fail"),
        EvidenceViewerErrorV1::InvalidConfig
    );
    assert_eq!(substituted_archive.install_call_count(), 0);

    let checkpoint_cas_calls = fixture.checkpoint_store.cas_call_count();
    archive.append_trailing_on_next_read();
    assert_eq!(
        service
            .compact_expired_with_archive(request.clone())
            .expect_err("trailing archive data must fail closed"),
        EvidenceViewerErrorV1::InvalidCheckpoint
    );
    assert_eq!(
        fixture.checkpoint_store.cas_call_count(),
        checkpoint_cas_calls
    );
    assert_eq!(
        service
            .audit_status()
            .expect("trailing readback cannot prune")
            .challenge_count,
        1
    );

    let operation_id = archive.sole_operation_id();
    let canonical = archive.artifact(operation_id);
    let mut forged =
        decode_local_checkpoint_canonical::<EvidenceViewerCompactionArchiveArtifactV1>(
            &canonical,
            compaction_archive_max_bytes(&fixture.config),
            compaction_archive_sequence_limit(&fixture.config),
        )
        .expect("decode canonical archive fixture");
    forged.head.signature[0] ^= 1;
    archive.replace_artifact(
        operation_id,
        norito::to_bytes(&forged).expect("encode forged canonical artifact"),
    );
    assert_eq!(
        service
            .compact_expired_with_archive(request.clone())
            .expect_err("forged signed readback must fail closed"),
        EvidenceViewerErrorV1::InvalidCheckpoint
    );
    assert_eq!(
        fixture.checkpoint_store.cas_call_count(),
        checkpoint_cas_calls
    );
    assert_eq!(
        service
            .audit_status()
            .expect("forged readback cannot prune")
            .challenge_count,
        1
    );

    archive.replace_artifact(operation_id, canonical);
    let head = service
        .compact_expired_with_archive(request)
        .expect("install verified artifact after adversarial readbacks");
    let mut forged_head = head.clone();
    forged_head.signature[0] ^= 1;
    assert_eq!(
        forged_head.verify(
            &fixture.config.receipt_signer_handle,
            fixture.config.receipt_signer_public_key,
        ),
        Err(EvidenceViewerErrorV1::InvalidCheckpoint)
    );
    archive.corrupt_signature(head.operation_id);
    assert_eq!(
        service
            .compact_expired_with_archive(EvidenceViewerCompactionArchiveRequestV1 {
                expected_checkpoint_anchor: head.source_checkpoint_anchor.clone(),
                expected_archive_head_digest: head.predecessor_head_digest,
                compacted_through_unix_ms: head.compacted_through_unix_ms,
                maximum_records: head.maximum_records,
            })
            .expect_err("forged archive receipt signature must fail closed"),
        EvidenceViewerErrorV1::InvalidCheckpoint
    );
    assert_eq!(
        fixture
            .open_with(fixture.config.clone(), fixture.deps.clone())
            .expect_err("restart must re-read and verify the current archive artifact"),
        EvidenceViewerErrorV1::InvalidCheckpoint
    );

    let mut skipped_generation = head.clone();
    skipped_generation.generation = 2;
    skipped_generation.predecessor_head_digest = None;
    skipped_generation.operation_id = [0; 32];
    skipped_generation.signature = [0; 64];
    skipped_generation.head_digest = [0; 32];
    skipped_generation.archive_signature = [0; 64];
    skipped_generation.operation_id =
        compaction_archive_operation_id(&skipped_generation).expect("operation id");
    skipped_generation.signature = fixture
        .signer
        .signing_key
        .sign(
            &compaction_archive_signature_message(&skipped_generation)
                .expect("archive signing message"),
        )
        .to_bytes();
    skipped_generation.head_digest =
        compaction_archive_head_digest(&skipped_generation).expect("archive head digest");
    skipped_generation.archive_signature = archive
        .signing_key
        .sign(&compaction_archive_receipt_message(&skipped_generation))
        .to_bytes();
    assert_eq!(
        skipped_generation.verify(
            &fixture.config.receipt_signer_handle,
            fixture.config.receipt_signer_public_key,
        ),
        Err(EvidenceViewerErrorV1::InvalidCheckpoint),
        "even a correctly signed skipped generation must be rejected"
    );

    fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0xD3; 32],
        BASE_UNIX_MS + 1,
    );
    let current_anchor = service
        .audit_status()
        .expect("post-compaction source")
        .checkpoint_anchor;
    let install_calls = archive.install_call_count();
    for substituted_predecessor in [None, Some([0xD4; 32])] {
        assert_eq!(
            service
                .compact_expired_with_archive(EvidenceViewerCompactionArchiveRequestV1 {
                    expected_checkpoint_anchor: current_anchor.clone(),
                    expected_archive_head_digest: substituted_predecessor,
                    compacted_through_unix_ms: BASE_UNIX_MS + 120_001,
                    maximum_records: 1,
                })
                .expect_err("rollback/forked archive predecessor must fail"),
            EvidenceViewerErrorV1::CheckpointChanged
        );
    }
    assert_eq!(
        archive.install_call_count(),
        install_calls,
        "forked or rolled-back fences must fail before archive installation"
    );
}

#[test]
fn ambiguous_checkpoint_cas_is_resolved_only_by_exact_readback() {
    let committed_fixture = EvidenceViewerFixture::new();
    let committed_service = committed_fixture.open();
    committed_fixture
        .checkpoint_store
        .set_next_cas_mode(MockCheckpointCasMode::AmbiguousCommit);
    committed_fixture.issue_challenge(
        &committed_service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0xC1; 32],
        BASE_UNIX_MS,
    );
    assert_eq!(
        committed_service
            .audit_status()
            .expect("exact committed readback is accepted")
            .challenge_count,
        1
    );
    assert_eq!(
        committed_fixture
            .checkpoint_store
            .current()
            .expect("committed ambiguous successor")
            .generation,
        2
    );

    let unchanged_fixture = EvidenceViewerFixture::new();
    let unchanged_service = unchanged_fixture.open();
    let predecessor = unchanged_fixture
        .checkpoint_store
        .current()
        .expect("unchanged predecessor");
    unchanged_fixture
        .checkpoint_store
        .set_next_cas_mode(MockCheckpointCasMode::AmbiguousNoCommit);
    assert_eq!(
        unchanged_service
            .issue_challenge(EvidenceViewerChallengeRequestV1 {
                case_id: CASE_ID.to_owned(),
                round_id: ROUND_ID.to_owned(),
                quarantine_id: unchanged_fixture.quarantine_id,
                viewer_account: JUROR_ACCOUNT.to_owned(),
                role: EvidenceViewerRoleV1::Juror,
                purpose: REVIEW_PURPOSE.to_owned(),
                idempotency_key: [0xC2; 32],
                now_unix_ms: BASE_UNIX_MS,
            })
            .expect_err("unchanged readback must not claim a commit"),
        EvidenceViewerErrorV1::CheckpointChanged
    );
    assert_eq!(
        unchanged_fixture.checkpoint_store.current(),
        Some(predecessor)
    );
    assert_eq!(
        unchanged_service
            .audit_status()
            .expect("definite unchanged predecessor permits rollback")
            .challenge_count,
        0
    );
}

#[test]
fn two_live_replicas_adopt_a_verified_authoritative_cas_successor() {
    let fixture = EvidenceViewerFixture::new();
    let writer = fixture.open();
    let mut replica_config = fixture.config.clone();
    replica_config.checkpoint_path = fixture
        .config
        .checkpoint_path
        .with_file_name("evidence-viewer-race-replica.to");
    let replica = fixture
        .open_with(replica_config, fixture.deps.clone())
        .expect("open second live replica");
    let predecessor = fixture
        .checkpoint_store
        .current()
        .expect("race predecessor");
    let competing = replica
        .sign_checkpoint_store_record(
            predecessor.checkpoint_digest,
            predecessor.checkpoint_bytes.clone(),
            Some(&predecessor),
        )
        .expect("sign competing valid successor");
    fixture
        .checkpoint_store
        .set_next_cas_mode(MockCheckpointCasMode::RaceWith(Box::new(competing.clone())));

    assert_eq!(
        writer
            .issue_challenge(EvidenceViewerChallengeRequestV1 {
                case_id: CASE_ID.to_owned(),
                round_id: ROUND_ID.to_owned(),
                quarantine_id: fixture.quarantine_id,
                viewer_account: JUROR_ACCOUNT.to_owned(),
                role: EvidenceViewerRoleV1::Juror,
                purpose: REVIEW_PURPOSE.to_owned(),
                idempotency_key: [0xC3; 32],
                now_unix_ms: BASE_UNIX_MS,
            })
            .expect_err("competing authoritative successor must fail the local writer"),
        EvidenceViewerErrorV1::CheckpointChanged
    );
    assert_eq!(
        writer
            .audit_status()
            .expect("writer adopts the authenticated competing successor")
            .challenge_count,
        0
    );
    assert_eq!(
        writer
            .state
            .lock()
            .expect("writer state lock")
            .checkpoint_record
            .as_ref(),
        Some(&competing)
    );
    assert_eq!(
        read_local_checkpoint_store_record(&fixture.config, &writer.checkpoint_store)
            .expect("read automatically refreshed writer cache"),
        Some(competing.clone())
    );
    assert_eq!(
        replica
            .audit_status()
            .expect_err("the other live replica is now fenced"),
        EvidenceViewerErrorV1::CheckpointChanged
    );
    replica
        .refresh_authoritative_checkpoint()
        .expect("second replica adopts the exact direct successor");
    assert_eq!(
        replica
            .audit_status()
            .expect("both live replicas remain usable")
            .challenge_count,
        0
    );
}

#[test]
fn checkpoint_race_with_a_generation_jump_remains_poisoned() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    let predecessor = fixture
        .checkpoint_store
        .current()
        .expect("race predecessor");
    let mut jumped = service
        .sign_checkpoint_store_record(
            predecessor.checkpoint_digest,
            predecessor.checkpoint_bytes.clone(),
            Some(&predecessor),
        )
        .expect("sign candidate successor");
    jumped.generation = jumped.generation.saturating_add(1);
    jumped.signature = fixture
        .signer
        .signing_key
        .sign(&checkpoint_store_record_signature_message(&jumped))
        .to_bytes();
    jumped.revision = checkpoint_store_record_revision(&jumped);
    verify_checkpoint_store_record(&fixture.config, &service.checkpoint_store, &jumped)
        .expect("the isolated record is signed but its predecessor step is unverifiable");
    fixture
        .checkpoint_store
        .set_next_cas_mode(MockCheckpointCasMode::RaceWith(Box::new(jumped)));

    assert_eq!(
        service
            .issue_challenge(EvidenceViewerChallengeRequestV1 {
                case_id: CASE_ID.to_owned(),
                round_id: ROUND_ID.to_owned(),
                quarantine_id: fixture.quarantine_id,
                viewer_account: JUROR_ACCOUNT.to_owned(),
                role: EvidenceViewerRoleV1::Juror,
                purpose: REVIEW_PURPOSE.to_owned(),
                idempotency_key: [0xCC; 32],
                now_unix_ms: BASE_UNIX_MS,
            })
            .expect_err("generation-jump race must be treated as unverifiable"),
        EvidenceViewerErrorV1::CheckpointUnavailable
    );
    assert_eq!(
        service
            .audit_status()
            .expect_err("unverifiable race must poison process-local state"),
        EvidenceViewerErrorV1::CheckpointUnavailable
    );
}

#[test]
fn restart_accepts_only_exact_or_single_predecessor_local_cache() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    let genesis = fixture.checkpoint_store.current().expect("cache genesis");
    fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0xC4; 32],
        BASE_UNIX_MS,
    );
    let authoritative = fixture.checkpoint_store.current().expect("cache successor");
    write_local_checkpoint_store_record(&fixture.config, &genesis)
        .expect("install one-generation-behind cache");
    drop(service);

    let restarted = fixture.open();
    assert_eq!(
        restarted
            .audit_status()
            .expect("single predecessor cache is repaired")
            .challenge_count,
        1
    );
    assert_eq!(
        read_local_checkpoint_store_record(&fixture.config, &restarted.checkpoint_store)
            .expect("read repaired cache"),
        Some(authoritative.clone())
    );
    drop(restarted);

    std::fs::remove_file(&fixture.config.checkpoint_path).expect("remove local cache");
    let cacheless_restart = fixture.open();
    assert_eq!(
        cacheless_restart
            .state
            .lock()
            .expect("cacheless restart state lock")
            .checkpoint_record
            .as_ref(),
        Some(&authoritative)
    );
}

#[test]
fn restart_rejects_a_local_cache_more_than_one_generation_behind() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    let genesis = fixture.checkpoint_store.current().expect("stale genesis");
    fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0xC6; 32],
        BASE_UNIX_MS,
    );
    fixture.issue_challenge(
        &service,
        LEGAL_ACCOUNT,
        EvidenceViewerRoleV1::Legal,
        [0xC7; 32],
        BASE_UNIX_MS + 1,
    );
    assert_eq!(
        fixture
            .checkpoint_store
            .current()
            .expect("two-generation successor")
            .generation,
        3
    );
    write_local_checkpoint_store_record(&fixture.config, &genesis)
        .expect("install cache two generations behind");
    drop(service);
    assert_eq!(
        fixture
            .open_with(fixture.config.clone(), fixture.deps.clone())
            .expect_err("multi-generation stale cache must fail closed"),
        EvidenceViewerErrorV1::CheckpointChanged
    );
}

#[test]
fn tampered_authoritative_checkpoint_records_fail_before_local_cache_use() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    drop(service);
    let original = fixture
        .checkpoint_store
        .current()
        .expect("checkpoint record to tamper");
    let mut signature_tamper = original.clone();
    signature_tamper.signature[0] ^= 1;
    signature_tamper.revision = checkpoint_store_record_revision(&signature_tamper);
    let mut revision_tamper = original.clone();
    revision_tamper.revision[0] ^= 1;
    let mut checkpoint_tamper = original;
    checkpoint_tamper.checkpoint_bytes[0] ^= 1;
    checkpoint_tamper.revision = checkpoint_store_record_revision(&checkpoint_tamper);
    for tampered in [signature_tamper, revision_tamper, checkpoint_tamper] {
        fixture.checkpoint_store.replace_latest(Some(tampered));
        assert_eq!(
            fixture
                .open_with(fixture.config.clone(), fixture.deps.clone())
                .expect_err("forged authoritative record must fail startup"),
            EvidenceViewerErrorV1::InvalidCheckpoint
        );
    }
}

#[test]
fn checkpoint_store_substitution_and_staleness_fail_before_cache_access() {
    let substituted_fixture = EvidenceViewerFixture::new();
    let substituted = Arc::new(MockCheckpointStore::new(
        "sealed:prod-unexpected-evidence-checkpoints",
    ));
    assert_eq!(
        EvidenceViewerServiceV1::open_with_checkpoint_store(
            substituted_fixture.config.clone(),
            substituted_fixture.deps.clone(),
            substituted_fixture.node.clone(),
            TEST_CHECKPOINT_STORE_HANDLE.to_owned(),
            TEST_CHECKPOINT_STORE_QUALIFICATION,
            substituted.clone(),
        )
        .expect_err("substituted checkpoint store must fail startup"),
        EvidenceViewerErrorV1::InvalidConfig
    );
    assert_eq!(substituted.load_call_count(), 0);
    assert!(!substituted_fixture.config.checkpoint_path.exists());

    let test_marked_fixture = EvidenceViewerFixture::new();
    let test_marked = Arc::new(MockCheckpointStore::new("sealed:test-evidence-checkpoints"));
    assert_eq!(
        EvidenceViewerServiceV1::open_with_checkpoint_store(
            test_marked_fixture.config.clone(),
            test_marked_fixture.deps.clone(),
            test_marked_fixture.node.clone(),
            "sealed:test-evidence-checkpoints".to_owned(),
            TEST_CHECKPOINT_STORE_QUALIFICATION,
            test_marked.clone(),
        )
        .expect_err("test-marked checkpoint store must fail startup"),
        EvidenceViewerErrorV1::InvalidConfig
    );
    assert_eq!(test_marked.load_call_count(), 0);
    assert!(!test_marked_fixture.config.checkpoint_path.exists());

    let stale_fixture = EvidenceViewerFixture::new();
    let stale = Arc::new(MockCheckpointStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    stale.qualification.set_failure(Some(
        EvidenceViewerRuntimeProviderReadinessErrorV1::Unavailable,
    ));
    assert_eq!(
        EvidenceViewerServiceV1::open_with_checkpoint_store(
            stale_fixture.config.clone(),
            stale_fixture.deps.clone(),
            stale_fixture.node.clone(),
            TEST_CHECKPOINT_STORE_HANDLE.to_owned(),
            TEST_CHECKPOINT_STORE_QUALIFICATION,
            stale.clone(),
        )
        .expect_err("stale checkpoint store must fail startup"),
        EvidenceViewerErrorV1::RuntimeUnavailable
    );
    assert_eq!(stale.load_call_count(), 0);
    assert!(!stale_fixture.config.checkpoint_path.exists());
}

#[test]
fn rejected_checkpoint_cas_rolls_back_receipt_grant_and_anchor() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    let challenge = fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0xA0; 32],
        BASE_UNIX_MS,
    );
    let issued = fixture
        .create_session(
            &service,
            challenge.challenge.expose(),
            b"valid-webauthn-assertion-checkpoint",
            [0xA1; 32],
            BASE_UNIX_MS + 1,
        )
        .expect("create checkpoint rollback session");
    let initial_grant = issued.grant.expose().to_owned();
    let checkpoint_digest = current_checkpoint_digest(&service);
    let before = service
        .transparency_projection(checkpoint_digest, None, 16)
        .expect("projection before rejected CAS");
    fixture
        .checkpoint_store
        .set_next_cas_mode(MockCheckpointCasMode::RejectedNoCommit);

    fixture
        .authorization
        .set_finalized_anchor(78, [0xA2; 32], BASE_UNIX_MS);
    assert_eq!(
        service
            .manifest(
                issued.session.local_session.session_id,
                JUROR_ACCOUNT,
                &opaque(&initial_grant),
                [0xA3; 32],
                [0xA4; 32],
                BASE_UNIX_MS + 2,
            )
            .expect_err("rejected checkpoint CAS must suppress access response"),
        EvidenceViewerErrorV1::CheckpointChanged
    );
    assert_eq!(
        service
            .transparency_projection(checkpoint_digest, None, 16)
            .expect("projection rolls back after precommit failure"),
        before
    );
    let rolled_back_session = service
        .state
        .lock()
        .expect("service state lock")
        .sessions
        .get(&issued.session.local_session.session_id)
        .cloned()
        .expect("rolled-back session");
    assert_eq!(rolled_back_session.finalized_height, 77);
    assert_eq!(rolled_back_session.finalized_block_hash, [0x92; 32]);
    assert_eq!(rolled_back_session.grant_generation, 1);
    let issued_tokens = fixture.grants.issued_tokens();
    let replacement = issued_tokens
        .last()
        .expect("replacement grant was attempted");
    assert!(fixture.grants.was_revoked(replacement));
    assert!(!fixture.grants.was_revoked(&initial_grant));

    drop(service);
    let restarted = fixture.open();
    assert_eq!(
        restarted
            .transparency_projection(checkpoint_digest, None, 16)
            .expect("restart from pre-access checkpoint"),
        before
    );
    fixture
        .authorization
        .set_finalized_anchor(78, [0xA2; 32], BASE_UNIX_MS);
    restarted
        .manifest(
            issued.session.local_session.session_id,
            JUROR_ACCOUNT,
            &opaque(&initial_grant),
            [0xA3; 32],
            [0xA4; 32],
            BASE_UNIX_MS + 3,
        )
        .expect("original grant remains usable after rollback and restart");
}

#[test]
fn challenge_assertion_role_account_and_purpose_substitution_are_denied() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    let challenge = fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0x11; 32],
        BASE_UNIX_MS,
    );
    let challenge_token = challenge.challenge.expose().to_owned();
    let substituted = service.create_session(EvidenceViewerSessionRequestV1 {
        case_id: CASE_ID.to_owned(),
        round_id: ROUND_ID.to_owned(),
        quarantine_id: fixture.quarantine_id,
        viewer_account: JUROR_ACCOUNT.to_owned(),
        role: EvidenceViewerRoleV1::Juror,
        purpose: "substituted purpose".to_owned(),
        challenge: opaque(&challenge_token),
        webauthn_assertion: b"valid-webauthn-assertion".to_vec(),
        idempotency_key: [0x12; 32],
        now_unix_ms: BASE_UNIX_MS + 1,
    });
    assert_eq!(
        substituted.expect_err("purpose substitution must fail"),
        EvidenceViewerErrorV1::AuthenticationRejected
    );

    let issued = fixture
        .create_session(
            &service,
            &challenge_token,
            b"valid-webauthn-assertion",
            [0x13; 32],
            BASE_UNIX_MS + 2,
        )
        .expect("unmodified challenge remains usable");
    assert_eq!(
        fixture
            .create_session(
                &service,
                &challenge_token,
                b"different-assertion",
                [0x14; 32],
                BASE_UNIX_MS + 3,
            )
            .expect_err("consumed challenge must not replay"),
        EvidenceViewerErrorV1::AuthenticationRejected
    );

    let second_challenge = fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0x15; 32],
        BASE_UNIX_MS + 4,
    );
    assert_eq!(
        fixture
            .create_session(
                &service,
                second_challenge.challenge.expose(),
                b"valid-webauthn-assertion",
                [0x16; 32],
                BASE_UNIX_MS + 5,
            )
            .expect_err("assertion bytes must not be reused across challenges"),
        EvidenceViewerErrorV1::AuthenticationRejected
    );
    let stale_challenge = fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0x19; 32],
        BASE_UNIX_MS + 6,
    );
    assert_eq!(
        fixture
            .create_session(
                &service,
                stale_challenge.challenge.expose(),
                b"valid-webauthn-assertion-stale",
                [0x1A; 32],
                stale_challenge.expires_at_unix_ms,
            )
            .expect_err("challenge must expire at its exact boundary"),
        EvidenceViewerErrorV1::AuthenticationRejected
    );
    assert_eq!(
        service
            .manifest(
                issued.session.local_session.session_id,
                LEGAL_ACCOUNT,
                &opaque(issued.grant.expose()),
                [0x17; 32],
                [0xB7; 32],
                stale_challenge.expires_at_unix_ms + 1,
            )
            .expect_err("account substitution must fail"),
        EvidenceViewerErrorV1::SessionInactive
    );
    assert_eq!(
        service
            .issue_challenge(EvidenceViewerChallengeRequestV1 {
                case_id: CASE_ID.to_owned(),
                round_id: ROUND_ID.to_owned(),
                quarantine_id: fixture.quarantine_id,
                viewer_account: JUROR_ACCOUNT.to_owned(),
                role: EvidenceViewerRoleV1::Legal,
                purpose: REVIEW_PURPOSE.to_owned(),
                idempotency_key: [0x18; 32],
                now_unix_ms: stale_challenge.expires_at_unix_ms + 2,
            })
            .expect_err("role substitution must fail"),
        EvidenceViewerErrorV1::Forbidden
    );
}

#[test]
fn legal_hold_precedes_retention_and_erasure_then_release_allows_exactly_once_commit() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    let challenge = fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0x21; 32],
        BASE_UNIX_MS,
    );
    let issued = fixture
        .create_session(
            &service,
            challenge.challenge.expose(),
            b"valid-webauthn-assertion",
            [0x22; 32],
            BASE_UNIX_MS + 1,
        )
        .expect("create session protected by legal hold");
    let session_id = issued.session.local_session.session_id;
    let active_grant = issued.grant.expose().to_owned();

    let (hold, placement) = service
        .place_legal_hold(
            CASE_ID,
            ROUND_ID,
            fixture.quarantine_id,
            LEGAL_ACCOUNT,
            [0x23; 32],
            [0x24; 32],
            BASE_UNIX_MS + 2,
        )
        .expect("place legal hold");
    assert_eq!(
        placement.body.kind,
        EvidenceViewerReceiptKindV1::LegalHoldPlaced
    );
    let retain_until =
        issued.session.local_session.expires_at_unix_ms + fixture.config.retention_after_expiry_ms;
    let (retention, _) = service
        .record_retention(
            CASE_ID,
            ROUND_ID,
            fixture.quarantine_id,
            LEGAL_ACCOUNT,
            retain_until,
            [0x25; 32],
            [0xB5; 32],
            BASE_UNIX_MS + 3,
        )
        .expect("record legal-hold-aware retention");
    assert!(retention.legal_hold_precedence);
    assert!(
        service
            .retention_due(retain_until, 16)
            .expect("evaluate retention under hold")
            .is_empty()
    );

    assert_eq!(
        service
            .erase(
                CASE_ID,
                ROUND_ID,
                fixture.quarantine_id,
                LEGAL_ACCOUNT,
                [0x26; 32],
                [0xB6; 32],
                BASE_UNIX_MS + 4,
            )
            .expect_err("active legal hold must prevent erasure"),
        EvidenceViewerErrorV1::LegalHoldPrecedence
    );
    assert_eq!(fixture.erasure.call_count(), 0);
    let denial_receipts = service.receipts(None, 16).expect("read denial receipt");
    assert_eq!(
        denial_receipts.last().map(|receipt| receipt.body.kind),
        Some(EvidenceViewerReceiptKindV1::ErasureDeniedLegalHold)
    );

    let (released, _) = service
        .release_legal_hold(
            CASE_ID,
            ROUND_ID,
            hold.hold_id,
            LEGAL_ACCOUNT,
            [0x27; 32],
            [0xB7; 32],
            BASE_UNIX_MS + 5,
        )
        .expect("release legal hold");
    assert_eq!(released.released_at_unix_ms, Some(BASE_UNIX_MS + 5));
    assert_eq!(
        service
            .erase(
                CASE_ID,
                ROUND_ID,
                fixture.quarantine_id,
                LEGAL_ACCOUNT,
                [0x28; 32],
                [0xB8; 32],
                BASE_UNIX_MS + 6,
            )
            .expect_err("retention deadline must prevent early erasure"),
        EvidenceViewerErrorV1::RetentionActive
    );
    assert_eq!(fixture.erasure.call_count(), 0);
    assert_eq!(
        service
            .retention_due(retain_until, 16)
            .expect("evaluate retention after release"),
        vec![fixture.quarantine_id]
    );
    let (erasure, receipt) = service
        .erase(
            CASE_ID,
            ROUND_ID,
            fixture.quarantine_id,
            LEGAL_ACCOUNT,
            [0x28; 32],
            [0xB8; 32],
            retain_until,
        )
        .expect("erase at exact retention boundary");
    assert_eq!(fixture.erasure.call_count(), 1);
    assert_eq!(
        receipt.body.kind,
        EvidenceViewerReceiptKindV1::ErasureCompleted
    );
    assert_eq!(erasure.receipt_digest, receipt.receipt_digest);
    assert_eq!(
        service
            .erase(
                CASE_ID,
                ROUND_ID,
                fixture.quarantine_id,
                LEGAL_ACCOUNT,
                [0x28; 32],
                [0xB8; 32],
                retain_until + 1,
            )
            .expect_err("completed erasure idempotency key must not replay"),
        EvidenceViewerErrorV1::AuthenticationRejected
    );
    assert_eq!(fixture.erasure.call_count(), 1);
    assert!(
        service
            .state
            .lock()
            .expect("service state lock")
            .sessions
            .get(&session_id)
            .expect("persisted session")
            .revoked
    );
    assert_eq!(
        service
            .manifest(
                session_id,
                JUROR_ACCOUNT,
                &opaque(&active_grant),
                [0x2A; 32],
                [0xBA; 32],
                retain_until + 2,
            )
            .expect_err("erasure must revoke active sessions"),
        EvidenceViewerErrorV1::SessionInactive
    );

    drop(service);
    let restarted = fixture.open();
    let status = restarted.audit_status().expect("restart audit projection");
    assert_eq!(status.session_count, 1);
    assert_eq!(status.receipt_count, 6);
    assert_eq!(status.active_legal_hold_count, 0);
    assert_eq!(status.retention_count, 1);
    assert_eq!(status.erasure_count, 1);
    let receipts = restarted.receipts(None, 16).expect("restart receipt chain");
    assert_receipt_chain(&receipts, &fixture.config);
    assert_eq!(
        receipts
            .iter()
            .map(|receipt| receipt.body.kind)
            .collect::<Vec<_>>(),
        vec![
            EvidenceViewerReceiptKindV1::SessionIssued,
            EvidenceViewerReceiptKindV1::LegalHoldPlaced,
            EvidenceViewerReceiptKindV1::RetentionEvaluated,
            EvidenceViewerReceiptKindV1::ErasureDeniedLegalHold,
            EvidenceViewerReceiptKindV1::LegalHoldReleased,
            EvidenceViewerReceiptKindV1::ErasureCompleted,
        ]
    );
}

#[test]
fn default_retention_uses_latest_session_expiry_and_never_erases_without_a_deadline() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    assert_eq!(
        service
            .erase(
                CASE_ID,
                ROUND_ID,
                fixture.quarantine_id,
                LEGAL_ACCOUNT,
                [0x61; 32],
                [0xD1; 32],
                BASE_UNIX_MS,
            )
            .expect_err("object without a retention basis must not be erased"),
        EvidenceViewerErrorV1::RetentionActive
    );
    assert_eq!(fixture.erasure.call_count(), 0);

    let first_challenge = fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0x62; 32],
        BASE_UNIX_MS + 1,
    );
    let first = fixture
        .create_session(
            &service,
            first_challenge.challenge.expose(),
            b"valid-webauthn-assertion-first",
            [0x63; 32],
            BASE_UNIX_MS + 2,
        )
        .expect("create first retained session");
    let second_challenge = fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0x64; 32],
        BASE_UNIX_MS + 10,
    );
    let second = fixture
        .create_session(
            &service,
            second_challenge.challenge.expose(),
            b"valid-webauthn-assertion-second",
            [0x65; 32],
            BASE_UNIX_MS + 11,
        )
        .expect("create later retained session");
    let first_deadline =
        first.session.local_session.expires_at_unix_ms + fixture.config.retention_after_expiry_ms;
    let latest_deadline =
        second.session.local_session.expires_at_unix_ms + fixture.config.retention_after_expiry_ms;
    assert!(latest_deadline > first_deadline);
    assert!(
        service
            .retention_due(first_deadline, 16)
            .expect("evaluate first-session deadline")
            .is_empty(),
        "the later session must extend default retention"
    );
    assert_eq!(
        service
            .erase(
                CASE_ID,
                ROUND_ID,
                fixture.quarantine_id,
                LEGAL_ACCOUNT,
                [0x66; 32],
                [0xD6; 32],
                first_deadline,
            )
            .expect_err("latest session must extend erasure deadline"),
        EvidenceViewerErrorV1::RetentionActive
    );
    assert_eq!(fixture.erasure.call_count(), 0);
    assert_eq!(
        service
            .retention_due(latest_deadline, 16)
            .expect("evaluate exact latest deadline"),
        vec![fixture.quarantine_id]
    );
    service
        .erase(
            CASE_ID,
            ROUND_ID,
            fixture.quarantine_id,
            LEGAL_ACCOUNT,
            [0x67; 32],
            [0xD7; 32],
            latest_deadline,
        )
        .expect("erase at exact latest-session retention boundary");
    assert_eq!(fixture.erasure.call_count(), 1);
}

#[test]
fn session_expiry_compaction_preserves_default_retention_until_erasure() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    let challenge = fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0x68; 32],
        BASE_UNIX_MS,
    );
    let issued = fixture
        .create_session(
            &service,
            challenge.challenge.expose(),
            b"retention-floor-compaction-assertion",
            [0x69; 32],
            BASE_UNIX_MS + 1,
        )
        .expect("create session with a default retention floor");
    let session_expiry = issued.session.local_session.expires_at_unix_ms;
    let retention_deadline = session_expiry + fixture.config.retention_after_expiry_ms;
    let head = service
        .compact_expired_tick(session_expiry)
        .expect("archive expired session")
        .expect("expired session is eligible");
    assert_eq!(head.session_count, 1);
    {
        let state = service.state.lock().expect("compacted state lock");
        assert!(state.sessions.is_empty());
        assert_eq!(
            state
                .default_retention_floors
                .get(&fixture.quarantine_id)
                .map(|floor| floor.retain_until_unix_ms),
            Some(retention_deadline)
        );
    }
    drop(service);

    let reopened = fixture.open();
    assert_eq!(
        reopened
            .erase(
                CASE_ID,
                ROUND_ID,
                fixture.quarantine_id,
                LEGAL_ACCOUNT,
                [0x6A; 32],
                [0xDA; 32],
                retention_deadline - 1,
            )
            .expect_err("compaction must not erase the default retention floor"),
        EvidenceViewerErrorV1::RetentionActive
    );
    assert_eq!(fixture.erasure.call_count(), 0);
    assert_eq!(
        reopened
            .retention_due(retention_deadline, 16)
            .expect("compacted object becomes due at the retained boundary"),
        vec![fixture.quarantine_id]
    );
    reopened
        .erase(
            CASE_ID,
            ROUND_ID,
            fixture.quarantine_id,
            LEGAL_ACCOUNT,
            [0x6B; 32],
            [0xDB; 32],
            retention_deadline,
        )
        .expect("erase at the retained boundary");
    assert_eq!(fixture.erasure.call_count(), 1);
    assert!(
        reopened
            .state
            .lock()
            .expect("post-erasure state lock")
            .default_retention_floors
            .get(&fixture.quarantine_id)
            .is_none(),
        "a completed erasure removes the no-longer-needed retention floor"
    );
}

#[test]
fn erasure_before_compaction_does_not_recreate_a_retention_floor() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    let challenge = fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0x6C; 32],
        BASE_UNIX_MS,
    );
    let issued = fixture
        .create_session(
            &service,
            challenge.challenge.expose(),
            b"erasure-before-compaction-assertion",
            [0x6D; 32],
            BASE_UNIX_MS + 1,
        )
        .expect("create session before erasure");
    let retention_deadline =
        issued.session.local_session.expires_at_unix_ms + fixture.config.retention_after_expiry_ms;
    service
        .erase(
            CASE_ID,
            ROUND_ID,
            fixture.quarantine_id,
            LEGAL_ACCOUNT,
            [0x6E; 32],
            [0xDE; 32],
            retention_deadline,
        )
        .expect("erase before expired session compaction");
    let source_generation = fixture
        .checkpoint_store
        .current()
        .expect("post-erasure checkpoint")
        .generation;

    let head = service
        .compact_expired_tick(retention_deadline)
        .expect("compaction after terminal erasure")
        .expect("erased session remains eligible for archival");
    assert_eq!(head.session_count, 1);
    assert_eq!(fixture.compaction_archive.retained_artifact_count(), 1);
    assert_eq!(
        fixture
            .checkpoint_store
            .current()
            .expect("committable post-compaction checkpoint")
            .generation,
        source_generation + 1,
        "the installed archive must have a matching committed checkpoint"
    );
    {
        let state = service.state.lock().expect("post-compaction state lock");
        assert!(state.sessions.is_empty());
        assert!(state.erasures.contains_key(&fixture.quarantine_id));
        assert!(
            !state
                .default_retention_floors
                .contains_key(&fixture.quarantine_id),
            "terminal erasure must suppress compacted default-retention state"
        );
    }
    drop(service);

    let reopened = fixture.open();
    assert_eq!(
        reopened
            .audit_status()
            .expect("restart from erasure-compaction checkpoint")
            .erasure_count,
        1
    );
    assert!(
        reopened
            .state
            .lock()
            .expect("reopened erasure-compaction state")
            .default_retention_floors
            .is_empty()
    );
}

#[test]
fn ambiguous_erasure_commit_recovers_from_durable_intent_without_repeating_commit() {
    let fixture = EvidenceViewerFixture::new();
    let service = fixture.open();
    let retain_until = BASE_UNIX_MS + 10;
    service
        .record_retention(
            CASE_ID,
            ROUND_ID,
            fixture.quarantine_id,
            LEGAL_ACCOUNT,
            retain_until,
            [0x71; 32],
            [0x72; 32],
            BASE_UNIX_MS,
        )
        .expect("record erasure recovery retention");

    fixture.erasure.commit_then_unavailable_once();
    assert_eq!(
        service
            .erase(
                CASE_ID,
                ROUND_ID,
                fixture.quarantine_id,
                LEGAL_ACCOUNT,
                [0x73; 32],
                [0x74; 32],
                retain_until,
            )
            .expect_err("ambiguous external result must fail closed"),
        EvidenceViewerErrorV1::RuntimeUnavailable
    );
    assert_eq!(fixture.erasure.call_count(), 1);
    assert_eq!(fixture.erasure.commit_count(), 1);
    assert_eq!(
        service
            .audit_status()
            .expect_err("uncertain in-process state must remain unavailable"),
        EvidenceViewerErrorV1::CheckpointUnavailable
    );

    drop(service);
    let recovered = fixture.open();
    let status = recovered
        .audit_status()
        .expect("durable intent must reconcile on restart");
    assert_eq!(fixture.erasure.call_count(), 2);
    assert_eq!(
        fixture.erasure.commit_count(),
        1,
        "stable operation id must suppress a second irreversible commit"
    );
    assert_eq!(status.erasure_count, 1);
    assert_eq!(status.retention_count, 1);
    assert_eq!(status.receipt_count, 2);
    drop(recovered);

    let stable_restart = fixture.open();
    assert_eq!(
        stable_restart
            .audit_status()
            .expect("terminal erasure survives restart")
            .erasure_count,
        1
    );
    assert_eq!(fixture.erasure.call_count(), 2);
    assert_eq!(fixture.erasure.commit_count(), 1);
}

#[test]
fn live_refresh_reconciliation_failures_poison_the_adopted_state() {
    for (label, injected_result, expected_commits) in [
        (
            "unavailable",
            MockErasureInjectedResult::Unavailable,
            0_usize,
        ),
        (
            "zero-digest",
            MockErasureInjectedResult::ZeroDigest,
            0_usize,
        ),
        (
            "ambiguous-commit",
            MockErasureInjectedResult::CommitThenUnavailable,
            1_usize,
        ),
    ] {
        let fixture = EvidenceViewerFixture::new();
        let writer = fixture.open();
        let mut stale_config = fixture.config.clone();
        stale_config.checkpoint_path = fixture
            .config
            .checkpoint_path
            .with_file_name(format!("erasure-reconcile-{label}.to"));
        let stale = fixture
            .open_with(stale_config, fixture.deps.clone())
            .expect("open pre-intent replica");
        let intent = test_erasure_intent(
            fixture.quarantine_id,
            fixture.object.object_id,
            fixture.object.payload_digest,
            [0x81; 32],
            [0x82; 32],
            BASE_UNIX_MS,
        );
        persist_test_erasure_intents(&writer, [intent]);
        fixture.erasure.inject_results(&[injected_result]);

        assert_eq!(
            stale
                .refresh_authoritative_checkpoint()
                .expect_err("failed reconciliation must reject refreshed service state"),
            EvidenceViewerErrorV1::RuntimeUnavailable,
            "{label}"
        );
        assert_eq!(fixture.erasure.commit_count(), expected_commits, "{label}");
        assert!(
            stale
                .state
                .lock()
                .expect("failed reconciliation state lock")
                .durability_uncertain,
            "{label}"
        );
        assert_eq!(
            stale
                .audit_status()
                .expect_err("subsequent reads must fail after uncertain reconciliation"),
            EvidenceViewerErrorV1::CheckpointUnavailable,
            "{label}"
        );
        assert_eq!(
            stale
                .retention_due(BASE_UNIX_MS, 1)
                .expect_err("subsequent projections must fail after reconciliation"),
            EvidenceViewerErrorV1::CheckpointUnavailable,
            "{label}"
        );
    }
}

#[test]
fn partial_multi_intent_live_refresh_reconciliation_remains_poisoned() {
    let fixture = EvidenceViewerFixture::new();
    let writer = fixture.open();
    let mut stale_config = fixture.config.clone();
    stale_config.checkpoint_path = fixture
        .config
        .checkpoint_path
        .with_file_name("erasure-reconcile-partial.to");
    let stale = fixture
        .open_with(stale_config, fixture.deps.clone())
        .expect("open pre-intent replica");
    let first = test_erasure_intent(
        [0x01; 16],
        [0x11; 16],
        [0x21; 32],
        [0x31; 32],
        [0x41; 32],
        BASE_UNIX_MS,
    );
    let second = test_erasure_intent(
        [0xF1; 16],
        [0xF2; 16],
        [0xF3; 32],
        [0xF4; 32],
        [0xF5; 32],
        BASE_UNIX_MS + 1,
    );
    persist_test_erasure_intents(&writer, [first, second]);
    fixture.erasure.inject_results(&[
        MockErasureInjectedResult::Pass,
        MockErasureInjectedResult::Unavailable,
    ]);

    assert_eq!(
        stale
            .refresh_authoritative_checkpoint()
            .expect_err("second intent failure must reject a partially reconciled refresh"),
        EvidenceViewerErrorV1::RuntimeUnavailable
    );
    assert_eq!(fixture.erasure.call_count(), 2);
    assert_eq!(fixture.erasure.commit_count(), 1);
    {
        let state = stale
            .state
            .lock()
            .expect("partial reconciliation state lock");
        assert!(state.durability_uncertain);
        assert_eq!(state.erasures.len(), 1);
        assert_eq!(state.erasure_intents.len(), 1);
        assert_eq!(state.receipts.len(), 1);
        assert_eq!(state.idempotency.len(), 1);
    }
    let (_, authoritative_checkpoint, _) = stale
        .load_authoritative_checkpoint()
        .expect("read authoritative pending-intent checkpoint")
        .expect("authoritative pending-intent checkpoint");
    assert_eq!(authoritative_checkpoint.erasure_intents.len(), 2);
    assert!(authoritative_checkpoint.erasures.is_empty());
    assert_eq!(
        stale
            .audit_status()
            .expect_err("partial reconciliation must poison later service reads"),
        EvidenceViewerErrorV1::CheckpointUnavailable
    );
    assert_eq!(
        stale
            .receipts(None, 1)
            .expect_err("partial reconciliation must poison later receipt reads"),
        EvidenceViewerErrorV1::CheckpointUnavailable
    );
}

#[test]
fn provider_identity_and_signature_drift_fail_closed_across_restart() {
    let fixture = EvidenceViewerFixture::new();
    let valid_service = fixture.open();
    fixture.issue_challenge(
        &valid_service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0x31; 32],
        BASE_UNIX_MS,
    );
    drop(valid_service);

    let drifted_webauthn = EvidenceViewerRuntimeDepsV1 {
        webauthn: Arc::new(MockWebAuthn::new("webauthn:unexpected-provider")),
        ..fixture.deps.clone()
    };
    assert_eq!(
        fixture
            .open_with(fixture.config.clone(), drifted_webauthn)
            .expect_err("WebAuthn identity drift must fail closed"),
        EvidenceViewerErrorV1::InvalidConfig
    );
    let drifted_grants = EvidenceViewerRuntimeDepsV1 {
        grants: Arc::new(MockGrantBoundary::new("kms:unexpected-grants")),
        ..fixture.deps.clone()
    };
    assert_eq!(
        fixture
            .open_with(fixture.config.clone(), drifted_grants)
            .expect_err("grant identity drift must fail closed"),
        EvidenceViewerErrorV1::InvalidConfig
    );
    let drifted_erasure = EvidenceViewerRuntimeDepsV1 {
        erasure: Arc::new(MockErasureBoundary::new("kms:unexpected-erasure")),
        ..fixture.deps.clone()
    };
    assert_eq!(
        fixture
            .open_with(fixture.config.clone(), drifted_erasure)
            .expect_err("erasure identity drift must fail closed"),
        EvidenceViewerErrorV1::InvalidConfig
    );
    let wrong_signer = Arc::new(MockReceiptSigner::new(
        "pkcs11:unexpected-receipts",
        SigningKey::from_bytes(&[0x52; 32]),
    ));
    let drifted_signer = EvidenceViewerRuntimeDepsV1 {
        receipt_signer: wrong_signer,
        ..fixture.deps.clone()
    };
    assert_eq!(
        fixture
            .open_with(fixture.config.clone(), drifted_signer)
            .expect_err("receipt signer identity drift must fail closed"),
        EvidenceViewerErrorV1::InvalidConfig
    );
    let substituted_archive_id = EvidenceViewerRuntimeDepsV1 {
        compaction_archive: Arc::new(MockCompactionArchive::with_identity(
            TEST_COMPACTION_ARCHIVE_HANDLE,
            [0xF1; 32],
            TEST_COMPACTION_ARCHIVE_SIGNING_SEED,
        )),
        ..fixture.deps.clone()
    };
    assert_eq!(
        fixture
            .open_with(fixture.config.clone(), substituted_archive_id)
            .expect_err("archive namespace substitution must fail closed"),
        EvidenceViewerErrorV1::InvalidConfig
    );
    let substituted_archive_key = EvidenceViewerRuntimeDepsV1 {
        compaction_archive: Arc::new(MockCompactionArchive::with_identity(
            TEST_COMPACTION_ARCHIVE_HANDLE,
            TEST_COMPACTION_ARCHIVE_ID,
            [0x53; 32],
        )),
        ..fixture.deps.clone()
    };
    assert_eq!(
        fixture
            .open_with(fixture.config.clone(), substituted_archive_key)
            .expect_err("archive verification-key substitution must fail closed"),
        EvidenceViewerErrorV1::InvalidConfig
    );

    let service = fixture.open();
    let challenge = fixture.issue_challenge(
        &service,
        JUROR_ACCOUNT,
        EvidenceViewerRoleV1::Juror,
        [0x32; 32],
        BASE_UNIX_MS + 1,
    );
    fixture.signer.set_corrupt_signatures(true);
    assert_eq!(
        fixture
            .create_session(
                &service,
                challenge.challenge.expose(),
                b"valid-webauthn-assertion",
                [0x33; 32],
                BASE_UNIX_MS + 2,
            )
            .expect_err("invalid receipt signature must abort the session"),
        EvidenceViewerErrorV1::RuntimeUnavailable
    );
    let issued_tokens = fixture.grants.issued_tokens();
    assert_eq!(issued_tokens.len(), 1);
    assert!(fixture.grants.was_revoked(&issued_tokens[0]));
    let status = service
        .audit_status()
        .expect("state rolled back after signer drift");
    assert_eq!(status.session_count, 0);
    assert_eq!(status.receipt_count, 0);
}

#[test]
fn provider_qualification_fails_before_checkpoint_access() {
    let fixture = EvidenceViewerFixture::new();
    assert!(!fixture.config.checkpoint_path.exists());

    let test_marked_webauthn = Arc::new(MockWebAuthn::new("webauthn:test-evidence-viewer"));
    let test_marked_deps = EvidenceViewerRuntimeDepsV1 {
        webauthn: test_marked_webauthn,
        ..fixture.deps.clone()
    };
    assert_eq!(
        fixture
            .open_with(fixture.config.clone(), test_marked_deps)
            .expect_err("test-marked WebAuthn provider must fail startup"),
        EvidenceViewerErrorV1::InvalidConfig
    );

    let mismatched_grants = Arc::new(MockGrantBoundary::new(&fixture.config.grant_handle));
    mismatched_grants.qualification.set_revision(2);
    let mismatched_deps = EvidenceViewerRuntimeDepsV1 {
        grants: mismatched_grants,
        ..fixture.deps.clone()
    };
    assert_eq!(
        fixture
            .open_with(fixture.config.clone(), mismatched_deps)
            .expect_err("provider revision outside deployment policy must fail startup"),
        EvidenceViewerErrorV1::RuntimeUnavailable
    );

    let stale_grants = Arc::new(MockGrantBoundary::new(&fixture.config.grant_handle));
    stale_grants.qualification.set_failure(Some(
        EvidenceViewerRuntimeProviderReadinessErrorV1::Unavailable,
    ));
    let stale_deps = EvidenceViewerRuntimeDepsV1 {
        grants: stale_grants,
        ..fixture.deps.clone()
    };
    let stale_error = fixture
        .open_with(fixture.config.clone(), stale_deps)
        .expect_err("stale grant provider must fail startup");
    assert_eq!(stale_error, EvidenceViewerErrorV1::RuntimeUnavailable);
    assert!(!format!("{stale_error:?} {stale_error}").contains(MOCK_PROVIDER_SECRET));

    let unavailable_signer = Arc::new(MockReceiptSigner::new(
        &fixture.config.receipt_signer_handle,
        SigningKey::from_bytes(&[0x51; 32]),
    ));
    unavailable_signer.qualification.set_failure(Some(
        EvidenceViewerRuntimeProviderReadinessErrorV1::Rejected,
    ));
    let unavailable_signer_deps = EvidenceViewerRuntimeDepsV1 {
        receipt_signer: unavailable_signer.clone(),
        ..fixture.deps.clone()
    };
    assert_eq!(
        fixture
            .open_with(fixture.config.clone(), unavailable_signer_deps)
            .expect_err("unqualified receipt signer must fail startup"),
        EvidenceViewerErrorV1::RuntimeUnavailable
    );
    assert_eq!(
        unavailable_signer.public_key_call_count(),
        0,
        "signer metadata must not be trusted before expected qualification"
    );

    let drifting_signer = Arc::new(MockReceiptSigner::new(
        &fixture.config.receipt_signer_handle,
        SigningKey::from_bytes(&[0x51; 32]),
    ));
    drifting_signer
        .qualification
        .drift_policy_after_next_operation([0xB3; 32]);
    let drifting_signer_deps = EvidenceViewerRuntimeDepsV1 {
        receipt_signer: drifting_signer.clone(),
        ..fixture.deps.clone()
    };
    assert_eq!(
        fixture
            .open_with(fixture.config.clone(), drifting_signer_deps)
            .expect_err("qualification drift during signer-key read must fail startup"),
        EvidenceViewerErrorV1::RuntimeUnavailable
    );
    assert_eq!(drifting_signer.public_key_call_count(), 1);
    assert_eq!(drifting_signer.sign_call_count(), 0);

    let invalid_signer = Arc::new(MockReceiptSigner::new(
        &fixture.config.receipt_signer_handle,
        SigningKey::from_bytes(&[0x51; 32]),
    ));
    invalid_signer.qualification.set_policy_digest([0; 32]);
    let invalid_signer_deps = EvidenceViewerRuntimeDepsV1 {
        receipt_signer: invalid_signer,
        ..fixture.deps.clone()
    };
    assert_eq!(
        fixture
            .open_with(fixture.config.clone(), invalid_signer_deps)
            .expect_err("zero signer policy digest must fail startup"),
        EvidenceViewerErrorV1::RuntimeUnavailable
    );

    let invalid_erasure = Arc::new(MockErasureBoundary::new(&fixture.config.erasure_handle));
    invalid_erasure.qualification.set_revision(0);
    let invalid_erasure_deps = EvidenceViewerRuntimeDepsV1 {
        erasure: invalid_erasure,
        ..fixture.deps.clone()
    };
    assert_eq!(
        fixture
            .open_with(fixture.config.clone(), invalid_erasure_deps)
            .expect_err("zero erasure-provider revision must fail startup"),
        EvidenceViewerErrorV1::RuntimeUnavailable
    );

    let stale_archive = Arc::new(MockCompactionArchive::new(
        &fixture.config.compaction_archive_handle,
    ));
    stale_archive.qualification.set_failure(Some(
        EvidenceViewerRuntimeProviderReadinessErrorV1::Rejected,
    ));
    let stale_archive_deps = EvidenceViewerRuntimeDepsV1 {
        compaction_archive: stale_archive,
        ..fixture.deps.clone()
    };
    assert_eq!(
        fixture
            .open_with(fixture.config.clone(), stale_archive_deps)
            .expect_err("unqualified immutable archive must fail startup"),
        EvidenceViewerErrorV1::RuntimeUnavailable
    );

    assert!(
        !fixture.config.checkpoint_path.exists(),
        "qualification must finish before checkpoint creation or loading"
    );
    assert_eq!(
        fixture.signer.sign_call_count(),
        0,
        "qualification failure must precede signer operations"
    );
}

// Keep provider-policy, redaction, and signed-state tamper regressions in this
// test module so their libtest paths and private-helper access remain stable.
include!("../provider_security_tests.rs");
