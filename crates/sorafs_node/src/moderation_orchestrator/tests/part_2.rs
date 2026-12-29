#[test]
fn expired_work_lease_rejects_stale_signer_completion() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(1)));
    let orchestrator = ModerationOrchestratorV1::open(
        config(&temp, "stale-signer-lease.norito"),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    let operation_id = seed_policy_operation(&orchestrator, 1, 1, [0x49; 32]);
    let stale = {
        let mut state = orchestrator.state.lock().expect("orchestrator state");
        orchestrator
            .prepare_next_external_work_locked(&mut state, &BTreeSet::new(), &BTreeSet::new())
            .expect("prepare stale signer")
            .expect("stale signer claim")
    };
    assert!(matches!(
        &stale,
        PreparedExternalWorkV1::Sign { identity, claim, .. }
            if identity.identity == operation_id && claim.generation == 1
    ));

    reader.replace(empty_snapshot_at(
        2,
        [2; 32],
        1 + MODERATION_EXTERNAL_WORK_LEASE_MS_V1,
    ));
    orchestrator
        .reconcile()
        .expect("new generation reclaims expired signer lease");
    let before_stale_completion =
        fs::read(&orchestrator.config.checkpoint_path).expect("checkpoint before stale result");
    orchestrator
        .execute_external_work(stale)
        .expect("stale completion is ignored");
    let after_stale_completion =
        fs::read(&orchestrator.config.checkpoint_path).expect("checkpoint after stale result");

    assert_eq!(before_stale_completion, after_stale_completion);
    assert_eq!(submitter.sign_calls(), 2);
    assert_eq!(submitter.calls(), 1);
    let state = orchestrator.state.lock().expect("orchestrator state");
    let entry = state
        .outbox
        .iter()
        .find(|entry| entry.operation_id == operation_id)
        .expect("submitted entry");
    assert_eq!(entry.state, StoredOutboxStateV1::Submitted);
    assert!(entry.work_generation >= 3);
    assert!(entry.work_claim.is_none());
}

#[test]
fn expired_ingress_lease_fences_stale_receipt_and_duplicate_effect() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(2)));
    let orchestrator = ModerationOrchestratorV1::open(
        config(&temp, "stale-ingress-lease.norito"),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    let operation_id = seed_policy_operation(&orchestrator, 1, 1, [0x4B; 32]);
    execute_one_prepared_sign(&orchestrator, operation_id);
    let stale = prepare_one_submit(&orchestrator, operation_id);
    assert!(matches!(
        &stale,
        PreparedExternalWorkV1::Submit { claim, .. }
            if claim.generation == 2
    ));

    reader.replace(empty_snapshot_at(
        2,
        [2; 32],
        1 + MODERATION_EXTERNAL_WORK_LEASE_MS_V1,
    ));
    orchestrator
        .reconcile()
        .expect("lookup and exact retry reclaim expired ingress lease");
    let before_stale_completion =
        fs::read(&orchestrator.config.checkpoint_path).expect("checkpoint before stale receipt");
    orchestrator
        .execute_external_work(stale)
        .expect("stale ingress receipt is ignored");
    let after_stale_completion =
        fs::read(&orchestrator.config.checkpoint_path).expect("checkpoint after stale receipt");

    assert_eq!(before_stale_completion, after_stale_completion);
    assert_eq!(submitter.sign_calls(), 1);
    assert_eq!(submitter.calls(), 1);
    let state = orchestrator.state.lock().expect("orchestrator state");
    let entry = state
        .outbox
        .iter()
        .find(|entry| entry.operation_id == operation_id)
        .expect("submitted entry");
    assert_eq!(entry.state, StoredOutboxStateV1::Submitted);
    assert_eq!(entry.attempts, 2);
    assert!(entry.work_claim.is_none());
}

#[test]
fn tampered_external_work_claim_fails_closed_on_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown));
    let checkpoint = config(&temp, "tampered-external-claim.norito");
    let orchestrator = ModerationOrchestratorV1::open(
        checkpoint.clone(),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    let operation_id = seed_policy_operation(&orchestrator, 1, 1, [0x4A; 32]);
    let claimed = {
        let mut state = orchestrator.state.lock().expect("orchestrator state");
        orchestrator
            .prepare_next_external_work_locked(&mut state, &BTreeSet::new(), &BTreeSet::new())
            .expect("prepare signer claim")
            .expect("one signer claim")
    };
    assert!(matches!(
        claimed,
        PreparedExternalWorkV1::Sign { identity, .. }
            if identity.identity == operation_id
    ));
    drop(orchestrator);

    let bytes = fs::read(&checkpoint.checkpoint_path).expect("read claimed checkpoint");
    let mut state: ModerationOrchestratorCheckpointV1 =
        norito::decode_from_bytes(&bytes).expect("decode claimed checkpoint");
    state.outbox[0]
        .work_claim
        .as_mut()
        .expect("retained work claim")
        .lease_token[0] ^= 0x80;
    write_atomic(
        &checkpoint.checkpoint_path,
        &norito::to_bytes(&state).expect("encode tampered claim"),
    )
    .expect("write tampered claim");

    assert!(matches!(
        ModerationOrchestratorV1::open(checkpoint, deps(reader, submitter)),
        Err(ModerationOrchestratorError::CheckpointCorrupt(message))
            if message.contains("external-work claim")
    ));
}

#[test]
fn restart_submits_the_exact_envelope_persisted_before_ingress() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(1)));
    let checkpoint = config(&temp, "signed-before-ingress.norito");
    let orchestrator = ModerationOrchestratorV1::open(
        checkpoint.clone(),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    let operation_id = seed_policy_operation(&orchestrator, 1, 1, [0x51; 32]);
    execute_one_prepared_sign(&orchestrator, operation_id);
    let (retained_id, retained_digest, retained_bytes) = {
        let state = orchestrator.state.lock().expect("orchestrator state");
        let entry = state
            .outbox
            .iter()
            .find(|entry| entry.operation_id == operation_id)
            .expect("signed entry");
        assert_eq!(entry.state, StoredOutboxStateV1::Signed);
        (
            entry.transaction_id.expect("transaction id"),
            entry.signed_transaction_digest.expect("transaction digest"),
            entry
                .signed_transaction_bytes
                .clone()
                .expect("signed transaction bytes"),
        )
    };
    assert_eq!(submitter.sign_calls(), 1);
    assert_eq!(submitter.calls(), 0);
    drop(orchestrator);

    let restarted =
        ModerationOrchestratorV1::open(checkpoint, deps(reader, Arc::clone(&submitter)))
            .expect("restart from signed checkpoint");
    restarted
        .reconcile()
        .expect("submit retained envelope after restart");
    let state = restarted.state.lock().expect("restarted state");
    let entry = state
        .outbox
        .iter()
        .find(|entry| entry.operation_id == operation_id)
        .expect("submitted entry");
    assert_eq!(entry.state, StoredOutboxStateV1::Submitted);
    assert_eq!(entry.transaction_id, Some(retained_id));
    assert_eq!(entry.signed_transaction_digest, Some(retained_digest));
    assert_eq!(
        entry.signed_transaction_bytes.as_deref(),
        Some(retained_bytes.as_slice())
    );
    assert_eq!(submitter.sign_calls(), 1);
    assert_eq!(submitter.calls(), 1);
}

#[test]
fn restart_recovers_signing_claim_to_unsigned_ready_only() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown));
    let checkpoint = config(&temp, "interrupted-signing.norito");
    let orchestrator = ModerationOrchestratorV1::open(
        checkpoint.clone(),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    let operation_id = seed_policy_operation(&orchestrator, 1, 1, [0x52; 32]);
    let interrupted = {
        let mut state = orchestrator.state.lock().expect("orchestrator state");
        orchestrator
            .prepare_next_external_work_locked(&mut state, &BTreeSet::new(), &BTreeSet::new())
            .expect("prepare interrupted signer work")
            .expect("one interrupted signer claim")
    };
    assert!(matches!(
        interrupted,
        PreparedExternalWorkV1::Sign { identity, .. }
            if identity.identity == operation_id
    ));
    drop(orchestrator);

    let restarted = ModerationOrchestratorV1::open(checkpoint, deps(reader, submitter))
        .expect("recover signer-only crash state");
    let state = restarted.state.lock().expect("restarted state");
    let entry = state
        .outbox
        .iter()
        .find(|entry| entry.operation_id == operation_id)
        .expect("recovered entry");
    assert_eq!(entry.state, StoredOutboxStateV1::Ready);
    assert_eq!(entry.baseline_finalized_height, 0);
    assert_eq!(entry.baseline_finalized_block_hash, [0; 32]);
    assert!(entry.transaction_id.is_none());
    assert!(entry.signed_transaction_digest.is_none());
    assert!(entry.signed_transaction_bytes.is_none());
    assert_eq!(entry.attempts, 0);
}

#[test]
fn tampered_retained_transaction_bytes_digest_and_hash_fail_closed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown));
    let checkpoint = config(&temp, "tampered-signed.norito");
    let orchestrator = ModerationOrchestratorV1::open(
        checkpoint.clone(),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    let operation_id = seed_policy_operation(&orchestrator, 1, 1, [0x53; 32]);
    execute_one_prepared_sign(&orchestrator, operation_id);
    drop(orchestrator);

    let original = fs::read(&checkpoint.checkpoint_path).expect("read canonical signed checkpoint");
    for tamper in 0_u8..3 {
        let mut state: ModerationOrchestratorCheckpointV1 =
            norito::decode_from_bytes(&original).expect("decode checkpoint");
        let entry = state.outbox.first_mut().expect("signed outbox entry");
        match tamper {
            0 => {
                let bytes = entry
                    .signed_transaction_bytes
                    .as_mut()
                    .expect("signed bytes");
                let last = bytes.last_mut().expect("non-empty signed bytes");
                *last ^= 0x80;
                let digest = signed_transaction_digest(bytes);
                entry.signed_transaction_digest = Some(digest);
            }
            1 => {
                entry
                    .signed_transaction_digest
                    .as_mut()
                    .expect("signed digest")[0] ^= 0x80;
            }
            2 => {
                entry.transaction_id.as_mut().expect("transaction id")[0] ^= 0x80;
                state.operations[0]
                    .transaction_id
                    .as_mut()
                    .expect("operation transaction id")[0] ^= 0x80;
            }
            _ => unreachable!(),
        }
        write_atomic(
            &checkpoint.checkpoint_path,
            &norito::to_bytes(&state).expect("encode tampered checkpoint"),
        )
        .expect("write tampered checkpoint");
        assert!(matches!(
            ModerationOrchestratorV1::open(
                checkpoint.clone(),
                deps(Arc::clone(&reader), Arc::clone(&submitter)),
            ),
            Err(ModerationOrchestratorError::CheckpointCorrupt(_))
        ));
        write_atomic(&checkpoint.checkpoint_path, &original).expect("restore checkpoint");
    }
}

#[test]
fn definitely_not_submitted_reuses_retained_envelope_without_resigning() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(1)));
    submitter.set_failure(Some(ModerationSubmissionFailureV1::NotSubmittedUnavailable));
    let orchestrator = ModerationOrchestratorV1::open(
        config(&temp, "not-submitted.norito"),
        deps(reader, Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    orchestrator
        .submit(account(1), policy_action(policy(1)), [0x54; 32])
        .expect("retain exact envelope after pre-ingress failure");
    let retained = {
        let state = orchestrator.state.lock().expect("orchestrator state");
        let [entry] = state.outbox.as_slice() else {
            panic!("one retained outbox entry");
        };
        assert_eq!(entry.state, StoredOutboxStateV1::Signed);
        moderation_signed_transaction(entry).expect("retained envelope")
    };
    assert_eq!(submitter.sign_calls(), 1);
    assert_eq!(submitter.calls(), 1);

    submitter.set_failure(None);
    orchestrator
        .reconcile()
        .expect("retry the exact retained envelope");
    let state = orchestrator.state.lock().expect("orchestrator state");
    let [entry] = state.outbox.as_slice() else {
        panic!("one submitted outbox entry");
    };
    assert_eq!(entry.state, StoredOutboxStateV1::Submitted);
    assert_eq!(
        moderation_signed_transaction(entry).expect("submitted retained envelope"),
        retained
    );
    assert_eq!(submitter.sign_calls(), 1);
    assert_eq!(submitter.calls(), 2);
}

#[test]
fn ambiguous_submission_is_reconciled_after_restart_without_resubmit() {
    let temp = tempfile::tempdir().expect("tempdir");
    let authority = account(1);
    let active_policy = policy(1);
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::ambiguous_applied(not_found(1)));
    let checkpoint = config(&temp, "checkpoint.norito");
    let retained_transaction_id;
    let retained_transaction_digest;
    {
        let orchestrator = ModerationOrchestratorV1::open(
            checkpoint.clone(),
            deps(Arc::clone(&reader), Arc::clone(&submitter)),
        )
        .expect("orchestrator");
        orchestrator
            .submit(authority.clone(), policy_action(active_policy), [0x11; 32])
            .expect("ambiguous submit remains pending");
        let state = orchestrator.state.lock().expect("orchestrator state");
        let [entry] = state.outbox.as_slice() else {
            panic!("one ambiguous outbox entry must remain");
        };
        assert_eq!(entry.state, StoredOutboxStateV1::Ambiguous);
        retained_transaction_id = entry.transaction_id.expect("retained transaction id");
        retained_transaction_digest = entry
            .signed_transaction_digest
            .expect("retained transaction digest");
        let retained_bytes = entry
            .signed_transaction_bytes
            .as_deref()
            .expect("retained signed bytes");
        assert_eq!(
            signed_transaction_digest(retained_bytes),
            retained_transaction_digest
        );
    }

    reader.replace(empty_snapshot(2, [2; 32]));
    let restarted = ModerationOrchestratorV1::open(
        checkpoint.clone(),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("restart with retained exact transaction");
    restarted
        .reconcile()
        .expect("exact transaction lookup after restart");
    {
        let state = restarted.state.lock().expect("restarted state");
        let [entry] = state.outbox.as_slice() else {
            panic!("one submitted outbox entry must remain");
        };
        assert_eq!(entry.state, StoredOutboxStateV1::Submitted);
        assert_eq!(entry.transaction_id, Some(retained_transaction_id));
        assert_eq!(
            entry.signed_transaction_digest,
            Some(retained_transaction_digest)
        );
    }
    assert_eq!(submitter.calls(), 1);
    assert_eq!(submitter.sign_calls(), 1);

    reader.replace(snapshot_with_policy(
        3,
        [3; 32],
        active_policy,
        authority.clone(),
    ));
    restarted.reconcile().expect("finalized reconciliation");
    let replay = restarted
        .submit(authority, policy_action(active_policy), [0x11; 32])
        .expect("finalized replay");

    assert_eq!(submitter.calls(), 1);
    assert_eq!(submitter.sign_calls(), 1);
    assert_eq!(replay.status, ModerationOperationStatusV1::Finalized);
    assert!(replay.replay);
}

#[test]
fn terminal_handoff_crash_after_effect_retries_same_id_after_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let governance = account(99);
    let finalized = finalized_case_snapshot(
        activated_case_snapshot(2, [2; 32], governance.clone()),
        3,
        [3; 32],
        governance,
    );
    let reader = Arc::new(MockSnapshotReader::new(finalized));
    let submitter = Arc::new(MockSubmitter::new(not_found(3)));
    let settlement = Arc::new(MockHandoffSink::default());
    let publication = Arc::new(MockHandoffSink::default());
    let checkpoint = config(&temp, "handoff-crash-after-effect.norito");
    let runtime_deps = || ModerationOrchestratorDepsV1 {
        checkpoint_store: reader.checkpoint_store.clone(),
        submitter: submitter.clone(),
        snapshot_reader: reader.clone(),
        settlement_sink: settlement.clone(),
        publication_sink: publication.clone(),
        panel_notification_sink: Arc::new(MockPanelNotificationSink::default()),
    };
    let orchestrator =
        ModerationOrchestratorV1::open(checkpoint.clone(), runtime_deps()).expect("orchestrator");
    let (snapshot, digest) = orchestrator
        .read_validated_finalized_snapshot()
        .expect("read finalized snapshot");
    {
        let mut state = orchestrator.state.lock().expect("orchestrator state");
        orchestrator
            .install_finalized_snapshot_locked(&mut state, snapshot, digest)
            .expect("queue terminal handoffs");
    }
    let interrupted = {
        let mut state = orchestrator.state.lock().expect("orchestrator state");
        orchestrator
            .prepare_next_external_work_locked(&mut state, &BTreeSet::new(), &BTreeSet::new())
            .expect("prepare terminal handoff")
            .expect("one terminal handoff claim")
    };
    let handoff = match &interrupted {
        PreparedExternalWorkV1::Handoff { handoff, .. } => handoff.clone(),
        _ => unreachable!("terminal handoff claim"),
    };
    assert_eq!(handoff.kind, ModerationTerminalHandoffKindV1::Settlement);
    settlement
        .deliver(&handoff)
        .expect("sink effect before checkpoint finalization");
    drop(interrupted);
    drop(orchestrator);

    let restarted = ModerationOrchestratorV1::open(checkpoint, runtime_deps()).expect("restart");
    restarted
        .reconcile()
        .expect("retry identical terminal handoff after crash");
    assert_eq!(settlement.calls(), 2);
    assert_eq!(settlement.delivered(), vec![handoff.handoff_id]);
    assert_eq!(publication.calls(), 1);
    assert_eq!(publication.delivered().len(), 1);
    let state = restarted.state.lock().expect("restarted state");
    assert!(state.pending_handoffs.is_empty());
    assert_eq!(state.completed_handoffs.len(), 2);
}

#[test]
fn terminal_finalization_converges_after_restart_and_split_peer_replay() {
    let temp = tempfile::tempdir().expect("tempdir");
    let governance = account(99);
    let open_snapshot = activated_case_snapshot(2, [2; 32], governance.clone());
    let finalized_snapshot =
        finalized_case_snapshot(open_snapshot.clone(), 3, [3; 32], governance.clone());
    let reader = Arc::new(MockSnapshotReader::new(open_snapshot));
    let submitter = Arc::new(MockSubmitter::new(not_found(2)));
    let settlement_sink = Arc::new(MockHandoffSink::default());
    let publication_sink = Arc::new(MockHandoffSink::default());
    let runtime_deps = || ModerationOrchestratorDepsV1 {
        checkpoint_store: reader.checkpoint_store.clone(),
        submitter: submitter.clone(),
        snapshot_reader: reader.clone(),
        settlement_sink: settlement_sink.clone(),
        publication_sink: publication_sink.clone(),
        panel_notification_sink: Arc::new(MockPanelNotificationSink::default()),
    };
    let first_checkpoint = config(&temp, "terminal-first.norito");
    let second_checkpoint = config(&temp, "terminal-second.norito");
    let action = ModerationNativeActionV1::FinalizeCase(FinalizeSorafsModerationCase::new(
        "case-failover".to_owned(),
        "round-1".to_owned(),
    ));

    let first = ModerationOrchestratorV1::open(first_checkpoint.clone(), runtime_deps())
        .expect("first orchestrator");
    let second = ModerationOrchestratorV1::open(second_checkpoint, runtime_deps())
        .expect("second orchestrator");
    let first_submit = first
        .submit(governance.clone(), action.clone(), [0x11; 32])
        .expect("first terminal submit");
    let split_peer_submit = second
        .submit(governance.clone(), action.clone(), [0x22; 32])
        .expect("split-peer terminal replay");
    assert_eq!(first_submit.status, ModerationOperationStatusV1::Pending);
    assert_eq!(
        split_peer_submit.status,
        ModerationOperationStatusV1::Pending
    );
    assert_eq!(first_submit.operation_id, split_peer_submit.operation_id);
    assert_eq!(
        first_submit.transaction_id,
        split_peer_submit.transaction_id
    );
    assert_eq!(submitter.calls(), 1);

    drop(first);
    reader.replace(finalized_snapshot);
    let restarted = ModerationOrchestratorV1::open(first_checkpoint, runtime_deps())
        .expect("restarted orchestrator");
    restarted
        .reconcile()
        .expect("restart reconciles finalized case");
    second
        .reconcile()
        .expect("split peer reconciles finalized case");
    let restarted_replay = restarted
        .submit(governance.clone(), action.clone(), [0x11; 32])
        .expect("restarted finalized replay");
    let split_peer_replay = second
        .submit(governance, action, [0x22; 32])
        .expect("split-peer finalized replay");
    assert_eq!(
        restarted_replay.status,
        ModerationOperationStatusV1::Finalized
    );
    assert_eq!(
        split_peer_replay.status,
        ModerationOperationStatusV1::Finalized
    );
    assert!(restarted_replay.replay);
    assert!(split_peer_replay.replay);
    assert_eq!(submitter.calls(), 1);

    let restarted_case = restarted
        .case("case-failover", "round-1")
        .expect("restarted case projection");
    let split_peer_case = second
        .case("case-failover", "round-1")
        .expect("split-peer case projection");
    assert!(restarted_case.outcome.is_some());
    assert_eq!(
        norito::to_bytes(&restarted_case).expect("encode restarted projection"),
        norito::to_bytes(&split_peer_case).expect("encode split-peer projection")
    );
    assert_eq!(settlement_sink.delivered().len(), 1);
    assert_eq!(publication_sink.delivered().len(), 1);

    restarted.reconcile().expect("idempotent restart reconcile");
    second.reconcile().expect("idempotent split-peer reconcile");
    assert_eq!(settlement_sink.delivered().len(), 1);
    assert_eq!(publication_sink.delivered().len(), 1);
}

#[test]
fn outbox_capacity_exhaustion_is_fail_closed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown));
    let mut bounds = config(&temp, "checkpoint.norito");
    bounds.max_outbox_entries = 1;
    let orchestrator =
        ModerationOrchestratorV1::open(bounds, deps(reader, submitter)).expect("orchestrator");
    let authority = account(1);
    orchestrator
        .submit(authority.clone(), policy_action(policy(1)), [0x11; 32])
        .expect("first pending operation");

    let error = orchestrator
        .submit(authority, policy_action(policy(2)), [0x22; 32])
        .expect_err("second pending operation must exceed the bound");
    assert!(matches!(
        error,
        ModerationOrchestratorError::ResourceExhausted {
            resource: "native transaction outbox",
            limit: 1
        }
    ));
}

#[test]
fn no_show_failover_uses_one_stable_native_activation() {
    let temp = tempfile::tempdir().expect("tempdir");
    let governance = account(99);
    let (snapshot, expected_sortition_digest) =
        awaiting_acceptance_snapshot(2, [2; 32], governance.clone());
    let reader = Arc::new(MockSnapshotReader::new(snapshot));
    let submitter = Arc::new(MockSubmitter::new(not_found(2)));
    let orchestrator = ModerationOrchestratorV1::open(
        config(&temp, "checkpoint.norito"),
        deps(reader, Arc::clone(&submitter)),
    )
    .expect("orchestrator");

    let first = orchestrator
        .run_maintenance(governance.clone(), 1)
        .expect("first failover scan");
    let replay = orchestrator
        .run_maintenance(governance, 1)
        .expect("replayed failover scan");

    assert_eq!(first.len(), 1);
    assert_eq!(replay.len(), 1);
    assert_eq!(first[0].operation_id, replay[0].operation_id);
    assert!(replay[0].replay);
    assert_eq!(submitter.calls(), 1);
    let actions = submitter.actions();
    let [ModerationNativeActionV1::ActivateCase(activation)] = actions.as_slice() else {
        panic!("expected one native activation action");
    };
    assert_eq!(activation.case_id(), "case-failover");
    assert_eq!(activation.round_id(), "round-1");
    assert_eq!(*activation.sortition_digest(), expected_sortition_digest);
}

#[test]
fn same_finalized_tip_produces_byte_identical_maintenance_actions_across_replicas() {
    let temp = tempfile::tempdir().expect("tempdir");
    let governance = account(100);
    let (snapshot, _) = awaiting_acceptance_snapshot(2, [2; 32], governance.clone());
    let first_submitter = Arc::new(MockSubmitter::new(not_found(2)));
    let second_submitter = Arc::new(MockSubmitter::new(not_found(2)));
    let first = ModerationOrchestratorV1::open(
        config(&temp, "replica-a.norito"),
        deps(
            Arc::new(MockSnapshotReader::new(snapshot.clone())),
            Arc::clone(&first_submitter),
        ),
    )
    .expect("first replica");
    let second = ModerationOrchestratorV1::open(
        config(&temp, "replica-b.norito"),
        deps(
            Arc::new(MockSnapshotReader::new(snapshot)),
            Arc::clone(&second_submitter),
        ),
    )
    .expect("second replica");

    let first_outcomes = first
        .run_maintenance(governance.clone(), 1)
        .expect("first replica maintenance");
    let second_outcomes = second
        .run_maintenance(governance, 1)
        .expect("second replica maintenance");
    let first_actions = first_submitter.actions();
    let second_actions = second_submitter.actions();

    assert_eq!(first_outcomes.len(), 1);
    assert_eq!(second_outcomes.len(), 1);
    assert_eq!(
        first_outcomes[0].operation_id,
        second_outcomes[0].operation_id
    );
    assert_eq!(first_actions, second_actions);
    assert_eq!(
        norito::to_bytes(&first_actions).expect("encode first actions"),
        norito::to_bytes(&second_actions).expect("encode second actions")
    );
}

#[test]
fn finalized_panel_notifications_are_operation_bound_payload_free_and_byte_identical() {
    let temp = tempfile::tempdir().expect("tempdir");
    let governance = account(99);
    let (snapshot, _) = awaiting_acceptance_snapshot(2, [0x22; 32], governance.clone());
    let selection = snapshot.appeals[0]
        .appeal
        .selection
        .as_ref()
        .expect("selection")
        .clone();
    let expected_source_operation =
        ModerationNativeActionV1::FinalizeSortition(FinalizeSorafsModerationSortition::new(
            "case-failover".to_owned(),
            "round-1".to_owned(),
            snapshot.appeals[0].appeal.pop_snapshot_digest,
            selection.randomness_anchor,
            selection.jurors.clone(),
            selection.waitlist.clone(),
        ))
        .operation_id(&ChainId::from("moderation-orchestrator-test"), &governance)
        .expect("source operation");
    let first = ModerationOrchestratorV1::open(
        config(&temp, "panel-replica-a.norito"),
        deps(
            Arc::new(MockSnapshotReader::new(snapshot.clone())),
            Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown)),
        ),
    )
    .expect("first orchestrator");
    let second = ModerationOrchestratorV1::open(
        config(&temp, "panel-replica-b.norito"),
        deps(
            Arc::new(MockSnapshotReader::new(snapshot)),
            Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown)),
        ),
    )
    .expect("second orchestrator");
    first.reconcile().expect("first reconciliation");
    second.reconcile().expect("second reconciliation");

    let first_entries = first
        .state
        .lock()
        .expect("first state")
        .panel_notifications
        .clone();
    let second_entries = second
        .state
        .lock()
        .expect("second state")
        .panel_notifications
        .clone();
    assert_eq!(first_entries.len(), 3);
    assert_eq!(
        first_entries
            .iter()
            .filter(|entry| {
                entry.notification.kind == ModerationPanelNotificationKindV1::PrimaryAssignment
            })
            .count(),
        2
    );
    assert_eq!(
        first_entries
            .iter()
            .filter(|entry| {
                entry.notification.kind == ModerationPanelNotificationKindV1::WaitlistStandby
            })
            .count(),
        1
    );
    assert!(first_entries.iter().all(|entry| {
        entry.notification.source_operation_id == expected_source_operation
            && entry.notification.finalized_event_cursor.sequence == 5
            && entry.notification.source_occurred_at_unix_ms == 21
    }));
    let first_bytes = norito::to_bytes(&first_entries).expect("encode first notifications");
    let second_bytes = norito::to_bytes(&second_entries).expect("encode second notifications");
    assert_eq!(first_bytes, second_bytes);
    assert_eq!(
        std::fs::read(&first.config().checkpoint_path).expect("read first checkpoint"),
        std::fs::read(&second.config().checkpoint_path).expect("read second checkpoint")
    );
    for forbidden in [b"case-failover".as_slice(), b"round-1", b"ipfs://"] {
        assert!(
            !first_bytes
                .windows(forbidden.len())
                .any(|window| window == forbidden),
            "payload-free checkpoint leaked {}",
            String::from_utf8_lossy(forbidden)
        );
    }
    for forbidden_digest in [[0x41; 32], [0x43; 32]] {
        assert!(
            !first_bytes
                .windows(forbidden_digest.len())
                .any(|window| window == forbidden_digest.as_slice()),
            "payload-free checkpoint retained a private intake digest"
        );
    }
}

#[test]
fn qualified_notification_sink_delivers_and_checkpoints_the_due_batch() {
    let temp = tempfile::tempdir().expect("tempdir");
    let governance = account(99);
    let (snapshot, _) = awaiting_acceptance_snapshot(2, [0x26; 32], governance);
    let sink = Arc::new(MockPanelNotificationSink::default());
    let orchestrator = ModerationOrchestratorV1::open(
        config(&temp, "panel-qualified-sink.norito"),
        ModerationOrchestratorDepsV1 {
            checkpoint_store: Arc::new(MockCheckpointStore::default()),
            submitter: Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown)),
            snapshot_reader: Arc::new(MockSnapshotReader::new(snapshot)),
            settlement_sink: Arc::new(MockHandoffSink::default()),
            publication_sink: Arc::new(MockHandoffSink::default()),
            panel_notification_sink: sink.clone(),
        },
    )
    .expect("orchestrator");
    orchestrator.reconcile().expect("queue notifications");

    assert_eq!(
        orchestrator
            .deliver_due_panel_notifications(1_000, 3)
            .expect("deliver qualified notification batch"),
        3
    );
    assert_eq!(sink.calls(), 3);
    assert_eq!(sink.unique_deliveries(), 3);
    assert_eq!(
        orchestrator
            .deliver_due_panel_notifications(1_001, 3)
            .expect("delivered notifications are not re-claimed"),
        0
    );
    assert!(
        orchestrator
            .state
            .lock()
            .expect("state")
            .panel_notifications
            .iter()
            .all(|entry| entry.state == StoredPanelNotificationStateV1::Delivered)
    );
}

#[test]
fn finalized_activation_notifies_only_the_authoritative_ballot_roster() {
    let temp = tempfile::tempdir().expect("tempdir");
    let governance = account(99);
    let snapshot = activated_case_snapshot(3, [0x27; 32], governance.clone());
    let selection = snapshot.appeals[0]
        .appeal
        .selection
        .as_ref()
        .expect("selection");
    let expected_source_operation =
        ModerationNativeActionV1::ActivateCase(ActivateSorafsModerationCase::new(
            "case-failover".to_owned(),
            "round-1".to_owned(),
            selection.sortition_digest,
        ))
        .operation_id(&ChainId::from("moderation-orchestrator-test"), &governance)
        .expect("activation operation");
    let expected_recipients = snapshot.cases[0]
        .case
        .spec
        .jurors
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    let orchestrator = ModerationOrchestratorV1::open(
        config(&temp, "panel-activation.norito"),
        deps(
            Arc::new(MockSnapshotReader::new(snapshot)),
            Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown)),
        ),
    )
    .expect("orchestrator");
    orchestrator.reconcile().expect("queue activation notices");
    let state = orchestrator.state.lock().expect("state");
    let actual_recipients = state
        .panel_notifications
        .iter()
        .map(|entry| entry.notification.recipient.clone())
        .collect::<BTreeSet<_>>();
    assert_eq!(actual_recipients, expected_recipients);
    assert_eq!(state.panel_notifications.len(), 2);
    assert!(state.panel_notifications.iter().all(|entry| {
        entry.notification.kind == ModerationPanelNotificationKindV1::BallotActivated
            && entry.notification.source_operation_id == expected_source_operation
            && entry.notification.finalized_event_cursor.sequence == 6
    }));
}

struct SaturatedPanelNotificationFixture {
    bounds: ModerationOrchestratorConfigV1,
    governance: AccountId,
    reader: Arc<MockSnapshotReader>,
    orchestrator: ModerationOrchestratorV1,
}

fn saturated_delivered_panel_notifications(
    temp: &TempDir,
    checkpoint_name: &str,
) -> SaturatedPanelNotificationFixture {
    let governance = account(99);
    let (awaiting, _) = awaiting_acceptance_snapshot(2, [0x29; 32], governance.clone());
    let reader = Arc::new(MockSnapshotReader::new(awaiting));
    let mut bounds = config(temp, checkpoint_name);
    bounds.max_handoffs = 3;
    let orchestrator = ModerationOrchestratorV1::open(
        bounds.clone(),
        deps(
            Arc::clone(&reader),
            Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown)),
        ),
    )
    .expect("orchestrator");
    orchestrator.reconcile().expect("queue assignments");

    let sink = MockPanelNotificationSink::default();
    let assignments = orchestrator
        .claim_panel_notifications([0xA1; 32], 1_000, 3)
        .expect("claim assignments");
    assert_eq!(assignments.len(), 3);
    for claim in &assignments {
        let receipt = sink.deliver(claim, 1_001);
        orchestrator
            .finalize_panel_notification_delivery(
                claim.worker_id,
                claim.lease_token,
                receipt,
                1_001,
            )
            .expect("finalize assignment");
    }
    {
        let state = orchestrator.state.lock().expect("state");
        assert_eq!(state.panel_notifications.len(), 3);
        assert!(
            state
                .panel_notifications
                .iter()
                .all(|entry| entry.state == StoredPanelNotificationStateV1::Delivered)
        );
    }

    SaturatedPanelNotificationFixture {
        bounds,
        governance,
        reader,
        orchestrator,
    }
}

#[test]
fn panel_notification_capacity_without_signed_archive_is_fail_closed_and_non_mutating() {
    let temp = tempfile::tempdir().expect("tempdir");
    let SaturatedPanelNotificationFixture {
        bounds,
        governance,
        reader,
        orchestrator,
    } = saturated_delivered_panel_notifications(&temp, "panel-capacity-fail-closed.norito");
    let before_state = orchestrator.state.lock().expect("state").clone();
    let before_checkpoint =
        std::fs::read(&bounds.checkpoint_path).expect("read saturated checkpoint");

    reader.replace(activated_case_snapshot(3, [0x2A; 32], governance));
    assert!(matches!(
        orchestrator.reconcile(),
        Err(ModerationOrchestratorError::ResourceExhausted {
            resource: "panel notifications",
            limit: 3
        })
    ));

    let after_state = orchestrator.state.lock().expect("state").clone();
    let after_checkpoint =
        std::fs::read(&bounds.checkpoint_path).expect("read checkpoint after exhaustion");
    assert_eq!(after_state, before_state);
    assert_eq!(after_checkpoint, before_checkpoint);
}

#[test]
fn panel_notification_capacity_failure_is_restart_stable_and_preserves_terminal_receipts() {
    let temp = tempfile::tempdir().expect("tempdir");
    let SaturatedPanelNotificationFixture {
        bounds,
        governance,
        reader,
        orchestrator,
    } = saturated_delivered_panel_notifications(&temp, "panel-capacity-restart.norito");
    let expected_state = orchestrator.state.lock().expect("state").clone();
    let expected_checkpoint =
        std::fs::read(&bounds.checkpoint_path).expect("read saturated checkpoint");

    reader.replace(activated_case_snapshot(3, [0x2A; 32], governance));
    assert!(matches!(
        orchestrator.reconcile(),
        Err(ModerationOrchestratorError::ResourceExhausted {
            resource: "panel notifications",
            limit: 3
        })
    ));
    drop(orchestrator);

    let restarted = ModerationOrchestratorV1::open(
        bounds.clone(),
        deps(
            Arc::clone(&reader),
            Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown)),
        ),
    )
    .expect("restart from saturated checkpoint");
    assert_eq!(
        restarted.state.lock().expect("restarted state").clone(),
        expected_state
    );
    assert_eq!(
        std::fs::read(&bounds.checkpoint_path).expect("read restarted checkpoint"),
        expected_checkpoint
    );

    assert!(matches!(
        restarted.reconcile(),
        Err(ModerationOrchestratorError::ResourceExhausted {
            resource: "panel notifications",
            limit: 3
        })
    ));
    assert_eq!(
        restarted.state.lock().expect("restarted state").clone(),
        expected_state
    );
    assert_eq!(
        std::fs::read(&bounds.checkpoint_path).expect("read checkpoint after restarted exhaustion"),
        expected_checkpoint
    );
}

#[test]
fn panel_notification_claims_recover_crashes_and_finalize_one_stable_receipt() {
    let temp = tempfile::tempdir().expect("tempdir");
    let governance = account(99);
    let (snapshot, _) = awaiting_acceptance_snapshot(2, [0x23; 32], governance);
    let reader = Arc::new(MockSnapshotReader::new(snapshot));
    let submitter = Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown));
    let checkpoint = config(&temp, "panel-crash-recovery.norito");
    let orchestrator = ModerationOrchestratorV1::open(
        checkpoint.clone(),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    orchestrator.reconcile().expect("queue notifications");
    let first_claims = orchestrator
        .claim_panel_notifications([0xA1; 32], 1_000, 3)
        .expect("first worker claims all notifications");
    assert_eq!(first_claims.len(), 3);
    assert!(first_claims.iter().all(|claim| claim.attempt_limit == 3));
    assert!(
        orchestrator
            .claim_panel_notifications([0xB2; 32], 1_000, 3)
            .expect("duplicate worker scan")
            .is_empty()
    );
    let sink = MockPanelNotificationSink::default();
    let first_receipt = sink.deliver(&first_claims[0], 1_001);
    let target_id = first_claims[0].notification.notification_id;
    drop(orchestrator);

    let restarted = ModerationOrchestratorV1::open(checkpoint, deps(reader, submitter))
        .expect("restart with durable claims");
    assert!(
        restarted
            .claim_panel_notifications([0xB2; 32], 30_999, 3)
            .expect("leases remain exclusive before expiry")
            .is_empty()
    );
    assert!(
        restarted
            .claim_panel_notifications([0xB2; 32], 31_000, 3)
            .expect("expiry begins deterministic backoff")
            .is_empty()
    );
    let second_claims = restarted
        .claim_panel_notifications([0xB2; 32], 32_000, 3)
        .expect("expired claims are reclaimed after backoff");
    assert_eq!(second_claims.len(), 3);
    assert!(second_claims.iter().all(|claim| claim.attempt == 2));
    let second_claim = second_claims
        .iter()
        .find(|claim| claim.notification.notification_id == target_id)
        .expect("same notification reclaimed");
    let deduplicated_receipt = sink.deliver(second_claim, 32_001);
    assert_eq!(deduplicated_receipt, first_receipt);
    assert_eq!(sink.calls(), 2);
    assert_eq!(sink.unique_deliveries(), 1);

    assert!(matches!(
        restarted.finalize_panel_notification_delivery(
            first_claims[0].worker_id,
            first_claims[0].lease_token,
            first_receipt,
            32_001,
        ),
        Err(ModerationOrchestratorError::PanelNotificationClaimConflict {
            notification_id
        }) if notification_id == target_id
    ));
    assert_eq!(
        restarted
            .finalize_panel_notification_delivery(
                second_claim.worker_id,
                second_claim.lease_token,
                deduplicated_receipt,
                32_001,
            )
            .expect("reclaimed receipt finalization"),
        ModerationPanelNotificationFinalizeOutcomeV1::Delivered
    );
    assert_eq!(
        restarted
            .finalize_panel_notification_delivery(
                second_claim.worker_id,
                second_claim.lease_token,
                deduplicated_receipt,
                32_002,
            )
            .expect("idempotent receipt replay"),
        ModerationPanelNotificationFinalizeOutcomeV1::AlreadyDelivered
    );
    let mut substituted = deduplicated_receipt;
    substituted.receipt_digest = [0xEE; 32];
    assert!(matches!(
        restarted.finalize_panel_notification_delivery(
            second_claim.worker_id,
            second_claim.lease_token,
            substituted,
            32_003,
        ),
        Err(ModerationOrchestratorError::PanelNotificationReceiptConflict {
            notification_id
        }) if notification_id == target_id
    ));
    assert!(matches!(
        restarted
            .panel_notification_status(target_id)
            .expect("durable status"),
        Some(ModerationPanelNotificationStatusV1::Delivered {
            receipt_digest,
            attempts: 2,
            ..
        }) if receipt_digest == first_receipt.receipt_digest
    ));
}

#[test]
fn panel_notification_backoff_poison_and_retry_exhaustion_are_bounded() {
    let temp = tempfile::tempdir().expect("tempdir");
    let governance = account(99);
    let (snapshot, _) = awaiting_acceptance_snapshot(2, [0x24; 32], governance.clone());
    let orchestrator = ModerationOrchestratorV1::open(
        config(&temp, "panel-retry.norito"),
        deps(
            Arc::new(MockSnapshotReader::new(snapshot.clone())),
            Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown)),
        ),
    )
    .expect("retry orchestrator");
    orchestrator.reconcile().expect("queue retry fixtures");
    let first = orchestrator
        .claim_panel_notifications([0xA1; 32], 1_000, 3)
        .expect("first claims");
    for claim in &first {
        orchestrator
            .release_panel_notification_claim(
                claim.notification.notification_id,
                claim.worker_id,
                claim.lease_token,
                ModerationPanelNotificationFailureV1::NotDelivered,
                1_001,
            )
            .expect("first safe failure");
    }
    assert!(
        orchestrator
            .claim_panel_notifications([0xB2; 32], 2_000, 3)
            .expect("backoff scan")
            .is_empty()
    );
    let second = orchestrator
        .claim_panel_notifications([0xB2; 32], 2_001, 3)
        .expect("second claims");
    for claim in &second {
        orchestrator
            .release_panel_notification_claim(
                claim.notification.notification_id,
                claim.worker_id,
                claim.lease_token,
                ModerationPanelNotificationFailureV1::Ambiguous,
                2_002,
            )
            .expect("ambiguous delivery is safely retryable by identity");
        assert!(matches!(
            orchestrator
                .panel_notification_status(claim.notification.notification_id)
                .expect("ambiguous delivery status"),
            Some(ModerationPanelNotificationStatusV1::Pending { attempts: 2, .. })
        ));
    }
    let third = orchestrator
        .claim_panel_notifications([0xC3; 32], 4_002, 3)
        .expect("third claims");
    for claim in &third {
        orchestrator
            .release_panel_notification_claim(
                claim.notification.notification_id,
                claim.worker_id,
                claim.lease_token,
                ModerationPanelNotificationFailureV1::NotDelivered,
                4_003,
            )
            .expect("exhaust final attempt");
        assert!(matches!(
            orchestrator
                .panel_notification_status(claim.notification.notification_id)
                .expect("retry terminal status"),
            Some(ModerationPanelNotificationStatusV1::DeadLetter {
                reason: ModerationPanelNotificationDeadLetterReasonV1::RetryExhausted,
                attempts: 3,
                ..
            })
        ));
    }

    let poison_cursor = snapshot.anchor();
    let poison = ModerationOrchestratorV1::open(
        config(&temp, "panel-poison.norito"),
        deps(
            Arc::new(MockSnapshotReader::new(snapshot)),
            Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown)),
        ),
    )
    .expect("poison orchestrator");
    poison.reconcile().expect("queue poison fixture");
    let poison_claim = poison
        .claim_panel_notifications([0xD4; 32], 1_000, 1)
        .expect("poison claim")
        .into_iter()
        .next()
        .expect("one poison claim");
    poison
        .release_panel_notification_claim(
            poison_claim.notification.notification_id,
            poison_claim.worker_id,
            poison_claim.lease_token,
            ModerationPanelNotificationFailureV1::Permanent,
            1_001,
        )
        .expect("permanent failure dead letters");
    assert!(matches!(
        poison
            .panel_notification_status(poison_claim.notification.notification_id)
            .expect("poison status"),
        Some(ModerationPanelNotificationStatusV1::DeadLetter {
            reason: ModerationPanelNotificationDeadLetterReasonV1::PermanentRejection,
            attempts: 1,
            ..
        })
    ));
    let health = poison
        .durable_health()
        .expect("payload-free durable health");
    assert_eq!(health.finalized_cursor, Some(poison_cursor));
    assert_eq!(health.panel_notification_dead_letters, 1);
    assert!(health.has_dead_letters());
}

#[test]
fn panel_notification_claim_inputs_tokens_and_clock_are_fail_closed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let governance = account(99);
    let (snapshot, _) = awaiting_acceptance_snapshot(2, [0x28; 32], governance);
    let mut bounds = config(&temp, "panel-negative-inputs.norito");
    bounds.max_handoffs = 3;
    let orchestrator = ModerationOrchestratorV1::open(
        bounds,
        deps(
            Arc::new(MockSnapshotReader::new(snapshot)),
            Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown)),
        ),
    )
    .expect("orchestrator");
    orchestrator.reconcile().expect("queue notifications");
    assert_eq!(
        orchestrator.claim_panel_notifications([0; 32], 1_000, 1),
        Err(ModerationOrchestratorError::InvalidPanelNotificationClaim)
    );
    assert!(matches!(
        orchestrator.claim_panel_notifications([0xA1; 32], 1_000, 4),
        Err(ModerationOrchestratorError::ResourceExhausted {
            resource: "panel notification claim batch",
            limit: 3
        })
    ));
    assert_eq!(
        orchestrator.claim_panel_notifications([0xA1; 32], u64::MAX, 1),
        Err(ModerationOrchestratorError::GenerationOverflow)
    );
    let claim = orchestrator
        .claim_panel_notifications([0xA1; 32], 1_000, 1)
        .expect("valid claim")
        .into_iter()
        .next()
        .expect("one valid claim");
    assert_eq!(
        orchestrator.claim_panel_notifications([0xB2; 32], 999, 1),
        Err(
            ModerationOrchestratorError::PanelNotificationClockRollback {
                current: 1_000,
                observed: 999,
            }
        )
    );
    assert!(matches!(
        orchestrator.release_panel_notification_claim(
            claim.notification.notification_id,
            [0xB2; 32],
            claim.lease_token,
            ModerationPanelNotificationFailureV1::NotDelivered,
            1_001,
        ),
        Err(ModerationOrchestratorError::PanelNotificationClaimConflict {
            notification_id
        }) if notification_id == claim.notification.notification_id
    ));
    assert_eq!(
        orchestrator.finalize_panel_notification_delivery(
            claim.worker_id,
            claim.lease_token,
            ModerationPanelNotificationDeliveryReceiptV1 {
                notification_id: claim.notification.notification_id,
                receipt_digest: [0; 32],
                delivered_at_unix_ms: 1_001,
            },
            1_001,
        ),
        Err(ModerationOrchestratorError::InvalidPanelNotificationReceipt)
    );
}

#[test]
fn panel_notification_checkpoint_tampering_and_old_versions_fail_closed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let governance = account(99);
    let (snapshot, _) = awaiting_acceptance_snapshot(2, [0x25; 32], governance);
    let reader = Arc::new(MockSnapshotReader::new(snapshot));
    let submitter = Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown));
    let bounds = config(&temp, "panel-tamper.norito");
    let orchestrator = ModerationOrchestratorV1::open(
        bounds.clone(),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    orchestrator.reconcile().expect("queue notifications");
    orchestrator
        .claim_panel_notifications([0xA1; 32], 1_000, 3)
        .expect("durable claims");
    drop(orchestrator);

    let original = std::fs::read(&bounds.checkpoint_path).expect("read checkpoint");
    let limits = checkpoint_decode_limits(bounds.checkpoint_max_bytes).expect("decode limits");
    let mut checkpoint =
        decode_from_bytes_with_limits::<ModerationOrchestratorCheckpointV1>(&original, limits)
            .expect("decode checkpoint");
    checkpoint.panel_notifications[0].lease_expires_at_unix_ms = checkpoint.panel_notifications[0]
        .lease_expires_at_unix_ms
        .map(|value| value.saturating_add(1));
    std::fs::write(
        &bounds.checkpoint_path,
        norito::to_bytes(&checkpoint).expect("encode tampered checkpoint"),
    )
    .expect("write tampered checkpoint");
    assert!(matches!(
        ModerationOrchestratorV1::open(
            bounds.clone(),
            deps(Arc::clone(&reader), Arc::clone(&submitter)),
        ),
        Err(ModerationOrchestratorError::CheckpointCorrupt(_))
    ));

    for version in [2, 3, 4] {
        let mut old_checkpoint =
            decode_from_bytes_with_limits::<ModerationOrchestratorCheckpointV1>(&original, limits)
                .expect("decode original checkpoint");
        old_checkpoint.version = version;
        std::fs::write(
            &bounds.checkpoint_path,
            norito::to_bytes(&old_checkpoint).expect("encode old checkpoint"),
        )
        .expect("write old checkpoint");
        assert!(matches!(
            ModerationOrchestratorV1::open(
                bounds.clone(),
                deps(Arc::clone(&reader), Arc::clone(&submitter)),
            ),
            Err(ModerationOrchestratorError::CheckpointCorrupt(message))
                if message.contains("unsupported checkpoint version")
        ));
    }
}

#[test]
fn panel_notification_source_provenance_mismatch_is_rejected() {
    let temp = tempfile::tempdir().expect("tempdir");
    let governance = account(99);
    let (mut snapshot, _) = awaiting_acceptance_snapshot(2, [0x26; 32], governance);
    snapshot.events[0].event = SorafsModerationLedgerEvent::new(
        SorafsModerationLedgerEventKind::SortitionFinalized,
        Some("case-failover".to_owned()),
        Some("round-1".to_owned()),
        account(98),
        21,
    );
    let orchestrator = ModerationOrchestratorV1::open(
        config(&temp, "panel-provenance.norito"),
        deps(
            Arc::new(MockSnapshotReader::new(snapshot)),
            Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown)),
        ),
    )
    .expect("orchestrator");
    assert!(matches!(
        orchestrator.reconcile(),
        Err(ModerationOrchestratorError::InvalidFinalizedSnapshot(message))
            if message.contains("sortition event provenance")
    ));
}

#[test]
fn panel_notification_scan_rejects_cross_snapshot_event_gaps() {
    let temp = tempfile::tempdir().expect("tempdir");
    let governance = account(99);
    let (awaiting, _) = awaiting_acceptance_snapshot(2, [0x2B; 32], governance.clone());
    let reader = Arc::new(MockSnapshotReader::new(awaiting));
    let orchestrator = ModerationOrchestratorV1::open(
        config(&temp, "panel-event-gap.norito"),
        deps(
            Arc::clone(&reader),
            Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown)),
        ),
    )
    .expect("orchestrator");
    orchestrator.reconcile().expect("scan sortition event");
    let activated = activated_case_snapshot(3, [0x2C; 32], governance.clone());
    reader.replace(finalized_case_snapshot(
        activated, 4, [0x2D; 32], governance,
    ));
    assert!(matches!(
        orchestrator.reconcile(),
        Err(ModerationOrchestratorError::InvalidFinalizedSnapshot(message))
            if message.contains("sequence gap")
    ));
}

#[test]
fn same_tip_with_a_changed_finalized_timestamp_is_rejected_as_equivocation() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(2, [2; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(2)));
    let orchestrator = ModerationOrchestratorV1::open(
        config(&temp, "timestamp-equivocation.norito"),
        deps(Arc::clone(&reader), submitter),
    )
    .expect("orchestrator");
    orchestrator.reconcile().expect("initial finalized tip");

    let mut forged = empty_snapshot(2, [2; 32]);
    forged.finalized_at_unix_ms = forged.finalized_at_unix_ms.saturating_add(1);
    reader.replace(forged);

    assert_eq!(
        orchestrator.reconcile(),
        Err(ModerationOrchestratorError::FinalizedEquivocation { height: 2 })
    );
}

#[test]
fn authenticated_request_binding_is_exact_and_canonical() {
    let authority = account(1);
    let action = policy_action(policy(1));
    let first = moderation_request_binding_digest_v1(
        "POST",
        "/v1/sorafs/moderation/actions?revision=1",
        b"body",
        &authority,
        &action,
    )
    .expect("canonical binding");
    let changed_body = moderation_request_binding_digest_v1(
        "POST",
        "/v1/sorafs/moderation/actions?revision=1",
        b"changed",
        &authority,
        &action,
    )
    .expect("canonical binding");
    let changed_query = moderation_request_binding_digest_v1(
        "POST",
        "/v1/sorafs/moderation/actions?revision=2",
        b"body",
        &authority,
        &action,
    )
    .expect("canonical binding");

    assert_ne!(first, changed_body);
    assert_ne!(first, changed_query);
    assert!(matches!(
        moderation_request_binding_digest_v1(
            "post",
            "/v1/sorafs/moderation/actions",
            b"body",
            &authority,
            &action,
        ),
        Err(ModerationOrchestratorError::InvalidRequestBinding)
    ));
    assert!(matches!(
        moderation_request_binding_digest_v1(
            "POST",
            "/v1/sorafs/../moderation/actions",
            b"body",
            &authority,
            &action,
        ),
        Err(ModerationOrchestratorError::InvalidRequestBinding)
    ));
}

#[cfg(unix)]
#[test]
fn checkpoint_failure_latches_the_process_fail_closed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(1)));
    let bounds = config(&temp, "checkpoint.norito");
    let checkpoint_path = bounds.checkpoint_path.clone();
    let orchestrator =
        ModerationOrchestratorV1::open(bounds, deps(reader, submitter)).expect("orchestrator");
    std::fs::remove_file(&checkpoint_path).expect("remove checkpoint cache");
    std::os::unix::fs::symlink(
        checkpoint_path.with_extension("untrusted-target"),
        &checkpoint_path,
    )
    .expect("install checkpoint symlink");

    assert!(matches!(
        orchestrator.reconcile(),
        Err(ModerationOrchestratorError::CheckpointIo(_))
    ));
    std::fs::remove_file(&checkpoint_path).expect("remove checkpoint symlink");
    assert_eq!(
        orchestrator.reconcile(),
        Err(ModerationOrchestratorError::DurabilityFaulted)
    );
    assert!(orchestrator.snapshot().is_none());
}

include!("../terminal_handoff_tests.rs");
include!("../checkpoint_store_tests.rs");
