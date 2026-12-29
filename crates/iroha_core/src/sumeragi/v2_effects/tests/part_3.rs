fn pending_merge_validation(
    fixture: &Fixture,
) -> (
    PendingValidation,
    CertifiedMergeLedgerReference,
    HashOf<MergeLedgerEntry>,
) {
    let parent_hash = HashOf::from_untyped_unchecked(Hash::new(b"merge carrier parent"));
    let round = round(&fixture.context, 3);
    let subject = wire::BlockSubject {
        parent_block_hash: Some(parent_hash),
        ..fixture.manifest.subject
    };
    let manifest = wire::PayloadManifest::derive(
        &fixture.context,
        round,
        subject,
        u64::try_from(fixture.body.len()).expect("body length"),
        std::slice::from_ref(&fixture.body),
    )
    .expect("merge carrier manifest");
    let durable_receipt =
        DurableBodyReceipt::for_test(fixture.context.id(), round, subject, HashOf::new(&manifest));
    let ownership = RuntimeEffectOwnership::fresh_for_test(tag(3), 77);
    let task = BodyValidationTask {
        id: EffectWorkId(77),
        durable_receipt,
        ownership: ownership.clone(),
    };
    let entry_hash = HashOf::from_untyped_unchecked(Hash::new(b"certified merge entry"));
    let reference = CertifiedMergeLedgerReference {
        version: 1,
        entry_hash,
        encoded_len: 512,
        epoch_id: 9,
        execution_batch_hash: None,
        entrypoint_count: None,
        entrypoint_merkle_root: None,
        result_merkle_root: None,
        base_state_height: None,
        base_state_hash: None,
        merge_qc: MergeQuorumCertificate::new(
            round.view,
            9,
            round.height,
            parent_hash,
            Hash::new(b"chain id"),
            1,
            HashOf::new(&Vec::<PeerId>::new()),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Hash::new(b"merge certificate message"),
        ),
    };
    (
        PendingValidation {
            task,
            consumer: Some(ValidationConsumer::Reducer {
                tag: tag(3),
                ownership,
            }),
        },
        reference,
        entry_hash,
    )
}

fn begin_reachable_merge_validation(
    fixture: &Fixture,
    executor: &mut V2EffectExecutor<FakeRuntime>,
    services: &mut FakeServices,
    round: wire::ConsensusRound,
    subject: wire::BlockSubject,
) -> BodyValidationTask {
    let manifest = wire::PayloadManifest::derive(
        &fixture.context,
        round,
        subject,
        u64::try_from(fixture.body.len()).expect("body length"),
        std::slice::from_ref(&fixture.body),
    )
    .expect("reachable merge carrier manifest");
    let durable =
        DurableBodyReceipt::for_test(fixture.context.id(), round, subject, HashOf::new(&manifest));
    let key = (round, subject);
    executor
        .recovered_bodies
        .insert(key, (manifest.clone(), durable.clone()));
    executor.durable_bodies.insert(key, durable.clone());
    executor
        .bind_body_pipeline_owner(tag(round.view), &manifest)
        .expect("bind the exact production validation owner");
    executor
        .begin_validation(
            round,
            subject,
            durable,
            ValidationConsumer::Reducer {
                tag: tag(round.view),
                ownership: RuntimeEffectOwnership::fresh_for_test(
                    tag(round.view),
                    u128::from(round.view),
                ),
            },
            services,
        )
        .expect("start validation through the production admission path");
    services
        .validation_tasks
        .last()
        .expect("production validation task")
        .clone()
}

#[test]
fn local_proposal_async_chain_orders_and_reuses_bounded_work() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 2, 1_048_576, 1));
    for _ in 0..8 {
        executor
            .admit_local_proposal(
                tag(0),
                fixture.manifest.clone(),
                fixture.body.clone(),
                &mut services,
            )
            .expect("retry local store");
    }
    assert_eq!(executor.pending_stores.len(), 1);
    assert!(executor.pending_validations.is_empty());
    assert_eq!(services.store_tasks.len(), 8);
    let store_id = services.store_tasks[0].id();
    assert!(
        services
            .store_tasks
            .iter()
            .all(|task| task.id() == store_id)
    );
    assert!(
        !executor
            .runtime
            .completions
            .iter()
            .any(|completion| matches!(completion, RuntimeCompletion::LocalProposal(..)))
    );

    let store_completion = services.execute_store(store_id);
    let duplicate_store = store_completion.clone();
    executor
        .complete_body_store(store_completion, &mut services)
        .expect("durable completion starts validation");
    assert!(executor.pending_stores.is_empty());
    assert_eq!(executor.pending_validations.len(), 1);
    assert_eq!(services.validation_tasks.len(), 1);
    assert_eq!(
        executor
            .complete_body_store(duplicate_store, &mut services)
            .expect("duplicate durable completion"),
        CompletionDisposition::Stale
    );

    for _ in 0..8 {
        executor
            .admit_local_proposal(
                tag(0),
                fixture.manifest.clone(),
                fixture.body.clone(),
                &mut services,
            )
            .expect("retry local validation");
    }
    assert_eq!(executor.pending_validations.len(), 1);
    let validation_id = services.validation_tasks[0].id();
    assert!(
        services
            .validation_tasks
            .iter()
            .all(|task| task.id() == validation_id)
    );
    let validation_completion = services.execute_validation(validation_id);
    let duplicate_validation = validation_completion.clone();
    executor
        .complete_body_validation(validation_completion, &mut services)
        .expect("validated completion starts proposal");
    assert!(matches!(
        executor.runtime.completions.last(),
        Some(RuntimeCompletion::LocalProposal(completion_tag, manifest, durable, validated))
            if *completion_tag == tag(0)
                && manifest == &fixture.manifest
                && validated.durable() == durable
    ));
    assert_eq!(
        executor
            .complete_body_validation(duplicate_validation, &mut services)
            .expect("duplicate validation completion"),
        CompletionDisposition::Stale
    );
    assert!(!executor.status().fail_closed);
}

#[test]
fn failed_lock_cleanup_keeps_exact_owner_and_requires_restart() {
    let (fixture, mut executor, mut services) =
        fixture_with_certified_fetch("admit superseded body recovery");
    let before = executor.body_ownership_projection();
    let (replacement_subject, _) = distinct_body(&fixture);
    services.fail_on = Some("cancel-fetch");

    assert!(matches!(
        executor.reconcile_locked_body_for_recovery(
            tag(1),
            (round(&fixture.context, 0), replacement_subject),
            &mut services,
        ),
        Err(EffectExecutorError::Service(reason)) if reason.contains("cancel-fetch failed")
    ));
    assert_eq!(executor.body_ownership_projection(), before);
    assert_eq!(executor.protected_lock, None);
    assert!(executor.output_guard.restart_required());
    assert!(executor.status().fail_closed);
    assert_eq!(services.closed.len(), 1);
    assert!(matches!(
        executor.reconcile_locked_body_for_recovery(
            tag(1),
            (round(&fixture.context, 0), replacement_subject),
            &mut services,
        ),
        Err(EffectExecutorError::FailClosed(_))
    ));
    assert_eq!(executor.body_ownership_projection(), before);
    assert_eq!(services.closed.len(), 1);
}

#[test]
fn lock_cleanup_rejects_inconsistent_certified_request_before_mutation() {
    let (fixture, mut executor, mut services) =
        fixture_with_certified_fetch("admit certified body recovery");
    let request_hash = *executor
        .certified_work
        .keys()
        .next()
        .expect("certified request index");
    assert!(executor.outstanding_requests.cancel(request_hash));
    let before = executor.body_ownership_projection();
    let (replacement_subject, _) = distinct_body(&fixture);

    assert!(matches!(
        executor.reconcile_locked_body_for_recovery(
            tag(1),
            (round(&fixture.context, 0), replacement_subject),
            &mut services,
        ),
        Err(EffectExecutorError::Contract(_))
    ));
    assert_eq!(executor.body_ownership_projection(), before);
    assert!(services.cancelled_fetches.is_empty());
    assert_eq!(executor.protected_lock, None);
    assert!(executor.output_guard.restart_required());
    assert_eq!(services.closed.len(), 1);
}

#[test]
fn lock_cleanup_status_failure_preserves_committed_replacement() {
    let (fixture, mut executor, mut services) =
        fixture_with_certified_fetch("admit superseded certified recovery");
    let old_work_id = services.fetch_tasks[0].id();
    let (replacement_subject, _) = distinct_body(&fixture);
    let replacement = (round(&fixture.context, 0), replacement_subject);
    services.fail_on = Some("status");

    assert!(matches!(
        executor.reconcile_locked_body_for_recovery(
            tag(1),
            replacement,
            &mut services,
        ),
        Err(EffectExecutorError::Service(reason)) if reason.contains("status failed")
    ));
    assert_eq!(executor.protected_lock, Some(replacement));
    assert_no_certified_fetch(&executor);
    assert_eq!(services.cancelled_fetches, vec![old_work_id]);
    assert!(executor.output_guard.restart_required());
    assert_eq!(services.closed.len(), 1);
    assert!(matches!(
        executor.reconcile_locked_body_for_recovery(tag(1), replacement, &mut services,),
        Err(EffectExecutorError::FailClosed(_))
    ));
    assert_eq!(services.closed.len(), 1);
}

#[test]
fn missing_merge_sidecar_retains_exact_validation_until_retry() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let (pending, reference, entry_hash) = pending_merge_validation(&fixture);
    let round = pending.task.round();
    let subject = pending.task.subject();
    let task =
        begin_reachable_merge_validation(&fixture, &mut executor, &mut services, round, subject);
    let work_id = task.id();
    let durable = task.durable_receipt().clone();

    let completion = BodyValidationCompletion::DeferredMergeSidecar {
        work_id,
        reference: reference.clone(),
    };
    assert_eq!(
        executor
            .complete_body_validation(completion.clone(), &mut services)
            .expect("defer validation for exact merge sidecar"),
        CompletionDisposition::Deferred
    );
    assert_eq!(executor.pending_validations.len(), 1);
    let status = executor.status();
    assert_eq!(status.deferred_merge_work, 1);
    assert_eq!(status.deferred_validation_merge_work, 1);
    assert_eq!(status.deferred_application_merge_work, 0);
    assert_eq!(
        services.deferred_merge_sidecars,
        vec![(work_id, round, subject, reference.clone())]
    );
    assert!(executor.runtime.completions.is_empty());
    assert!(services.rejected_validations.is_empty());

    assert_eq!(
        executor
            .complete_body_validation(completion, &mut services)
            .expect("duplicate deferral is idempotent"),
        CompletionDisposition::Deferred
    );
    assert_eq!(services.deferred_merge_sidecars.len(), 1);

    let unrelated_hash =
        HashOf::from_untyped_unchecked(Hash::new(b"unrelated certified merge entry"));
    assert_eq!(
        executor
            .retry_deferred_merge_sidecar(unrelated_hash, &mut services)
            .expect("unrelated sidecar completion is ignored"),
        0
    );
    let status = executor.status();
    assert_eq!(status.deferred_merge_work, 1);
    assert_eq!(status.deferred_validation_merge_work, 1);
    assert_eq!(status.deferred_application_merge_work, 0);
    assert_eq!(
        executor
            .retry_deferred_merge_sidecar(entry_hash, &mut services)
            .expect("retry exact deferred validation"),
        1
    );
    assert_eq!(executor.status().deferred_merge_work, 0);
    assert_eq!(services.validation_tasks.last(), Some(&task));
    assert_eq!(executor.pending_validations.len(), 1);

    assert_eq!(
        executor
            .complete_body_validation(
                BodyValidationCompletion::Validated {
                    work_id,
                    receipt: ValidatedBodyReceipt::for_test(durable),
                },
                &mut services,
            )
            .expect("complete exact retried validation"),
        CompletionDisposition::Accepted
    );
    assert!(executor.pending_validations.is_empty());
    assert_last_validation_succeeded(&executor, tag(3), round, subject);
}

#[test]
fn uniquely_invalid_merge_sidecar_terminally_rejects_exact_deferred_work() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let (pending, reference, entry_hash) = pending_merge_validation(&fixture);
    let round = pending.task.round();
    let subject = pending.task.subject();
    let work_id =
        begin_reachable_merge_validation(&fixture, &mut executor, &mut services, round, subject)
            .id();
    executor
        .complete_body_validation(
            BodyValidationCompletion::DeferredMergeSidecar { work_id, reference },
            &mut services,
        )
        .expect("defer validation");

    let unrelated_hash =
        HashOf::from_untyped_unchecked(Hash::new(b"unrelated certified merge entry"));
    assert_eq!(
        executor
            .reject_deferred_merge_sidecar(unrelated_hash, "invalid unrelated entry", &mut services)
            .expect("ignore unrelated rejection"),
        0
    );
    assert_eq!(executor.pending_validations.len(), 1);
    assert_eq!(
        executor
            .reject_deferred_merge_sidecar(entry_hash, "invalid certified entry", &mut services)
            .expect("reject exact deferred entry"),
        1
    );
    assert!(executor.pending_validations.is_empty());
    assert_eq!(executor.status().deferred_merge_work, 0);
    assert_eq!(
        services.rejected_validations,
        vec!["invalid certified entry".to_owned()]
    );
    assert!(matches!(
        executor.runtime.completions.last(),
        Some(RuntimeCompletion::ValidationFailed(
            completion_tag,
            completion_round,
            completion_subject
        )) if *completion_tag == tag(3)
            && *completion_round == round
            && *completion_subject == subject
    ));
}

#[test]
fn conflicting_reference_registration_rejects_only_its_exact_work_id() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let (first, first_reference, entry_hash) = pending_merge_validation(&fixture);
    let first_round = first.task.round();
    let first_subject = first.task.subject();
    let second_subject = wire::BlockSubject {
        block_hash: HashOf::from_untyped_unchecked(Hash::new(b"conflicting second carrier")),
        ..first_subject
    };
    let mut second_reference = first_reference.clone();
    second_reference.encoded_len += 1;
    let retry_reference = first_reference.clone();
    let first_id = begin_reachable_merge_validation(
        &fixture,
        &mut executor,
        &mut services,
        first_round,
        first_subject,
    )
    .id();
    let second_id = begin_reachable_merge_validation(
        &fixture,
        &mut executor,
        &mut services,
        first_round,
        second_subject,
    )
    .id();

    for (work_id, reference) in [(first_id, first_reference), (second_id, second_reference)] {
        executor
            .complete_body_validation(
                BodyValidationCompletion::DeferredMergeSidecar { work_id, reference },
                &mut services,
            )
            .expect("retain independently keyed deferral");
    }
    assert_eq!(executor.status().deferred_merge_work, 2);

    assert_eq!(
        executor
            .reject_deferred_merge_sidecar_work(
                second_id,
                "conflicting compact reference metadata",
                &mut services,
            )
            .expect("reject only conflicting registration"),
        CompletionDisposition::Accepted
    );
    assert!(!executor.pending_validations.contains_key(&second_id));
    assert!(executor.pending_validations.contains_key(&first_id));
    assert_eq!(
        executor.deferred_merge_work.get(&first_id),
        Some(&entry_hash)
    );
    let status = executor.status();
    assert_eq!(status.deferred_merge_work, 1);
    assert_eq!(status.deferred_validation_merge_work, 1);
    assert_eq!(status.deferred_application_merge_work, 0);

    // A multi-waiter retry is transactional with respect to executor
    // ownership. The first external enqueue may acknowledge before the
    // second fails, but no deferred entry or pending task is committed
    // away until every callback succeeds.
    let third_subject = wire::BlockSubject {
        block_hash: HashOf::from_untyped_unchecked(Hash::new(b"retry third carrier")),
        ..first_subject
    };
    let third_id = begin_reachable_merge_validation(
        &fixture,
        &mut executor,
        &mut services,
        first_round,
        third_subject,
    )
    .id();
    executor
        .complete_body_validation(
            BodyValidationCompletion::DeferredMergeSidecar {
                work_id: third_id,
                reference: retry_reference,
            },
            &mut services,
        )
        .expect("retain a second reachable retry waiter");
    let before = executor.body_ownership_projection();
    let validation_tasks_before = services.validation_tasks.len();
    let validation_calls = services
        .operation_calls
        .get("validation")
        .copied()
        .expect("production validation admissions were counted");
    services.fail_on_call = Some(("validation", validation_calls + 2));

    assert!(matches!(
        executor.retry_deferred_merge_sidecar(entry_hash, &mut services),
        Err(EffectExecutorError::Service(reason))
            if reason.contains("validation call")
    ));
    assert_eq!(executor.body_ownership_projection(), before);
    assert_eq!(services.validation_tasks.len(), validation_tasks_before + 1);
    assert!(executor.deferred_merge_work.contains_key(&first_id));
    assert!(executor.deferred_merge_work.contains_key(&third_id));
    assert!(executor.status().fail_closed);

    // Terminal rejection preflights the complete matching set before the
    // first waiter is completed. A corrupt later owner therefore cannot
    // allow an earlier validation rejection or ownership removal.
    {
        let (mut executor, mut services, round, second_subject, entry_hash) =
            deferred_merge_waiters(
                b"corrupt later waiter",
                "retain each reachable rejection waiter",
            );
        executor
            .body_pipeline_owners
            .get_mut(&(round, second_subject))
            .expect("second exact validation owner")
            .tag = EventTag::new(1, round.view, Generation::new(8));
        let before = executor.body_ownership_projection();

        assert!(matches!(
            executor.reject_deferred_merge_sidecar(
                entry_hash,
                "invalid shared merge entry",
                &mut services,
            ),
            Err(EffectExecutorError::Contract(reason))
                if reason.contains("immutable pipeline owner")
        ));
        assert_eq!(executor.body_ownership_projection(), before);
        assert!(services.rejected_validations.is_empty());
        assert!(executor.runtime.completions.is_empty());
    }

    // Runtime failure is one atomic batch failure, so a later admission
    // cannot leave an earlier ValidationFailed completion visible while
    // every executor waiter is still retained.
    {
        let (mut executor, mut services, _round, _second_subject, entry_hash) =
            deferred_merge_waiters(
                b"runtime second waiter",
                "retain each atomic rejection waiter",
            );
        let before = executor.body_ownership_projection();
        executor.runtime.fail_enqueue = true;

        assert!(
            executor
                .reject_deferred_merge_sidecar(
                    entry_hash,
                    "invalid shared merge entry",
                    &mut services,
                )
                .is_err()
        );
        assert_eq!(executor.body_ownership_projection(), before);
        assert_eq!(executor.runtime.fail_enqueue_hits, 1);
        assert!(services.rejected_validations.is_empty());
    }
}

#[test]
fn decided_apply_retries_after_exact_merge_sidecar_recovery() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let (pending_validation, reference, entry_hash) = pending_merge_validation(&fixture);
    let mut certificate = fixture.qc(wire::GlobalPhase::Commit);
    certificate.round = pending_validation.task.round();
    certificate.proposal_round = pending_validation.task.round();
    certificate.subject = pending_validation.task.subject();
    let validated_receipt =
        ValidatedBodyReceipt::for_test(pending_validation.task.durable_receipt().clone());
    certificate.execution_commitment = validated_receipt.execution_commitment();
    let manifest = wire::PayloadManifest::derive(
        &fixture.context,
        certificate.proposal_round,
        certificate.subject,
        u64::try_from(fixture.body.len()).expect("body length"),
        std::slice::from_ref(&fixture.body),
    )
    .expect("exact decided-body manifest");
    executor.recovered_bodies.insert(
        (certificate.proposal_round, certificate.subject),
        (manifest, validated_receipt.durable().clone()),
    );
    executor.durable_bodies.insert(
        (certificate.proposal_round, certificate.subject),
        validated_receipt.durable().clone(),
    );
    executor.validated_bodies.insert(
        (certificate.proposal_round, certificate.subject),
        validated_receipt,
    );
    executor.runtime.round_tag = Some(tag(3));
    executor
        .begin_apply(
            tag(3),
            certificate.subject,
            certificate,
            RuntimeEffectOwnership::fresh_for_test(tag(3), 3),
            &mut services,
        )
        .expect("start Apply through the production admission path");
    let task = services.apply_tasks.pop().expect("production Apply task");
    let work_id = task.id();

    assert_eq!(
        executor
            .defer_application_for_merge_sidecar(work_id, &reference, &mut services)
            .expect("defer decided apply"),
        CompletionDisposition::Deferred
    );
    let status = executor.status();
    assert_eq!(status.deferred_merge_work, 1);
    assert_eq!(status.deferred_validation_merge_work, 0);
    assert_eq!(status.deferred_application_merge_work, 1);
    assert!(services.apply_tasks.is_empty());
    assert_eq!(
        executor
            .retry_deferred_merge_sidecar(entry_hash, &mut services)
            .expect("retry decided apply after sidecar persistence"),
        1
    );
    assert_eq!(
        services.apply_tasks.last().map(ApplyTask::id),
        Some(work_id)
    );
    assert_eq!(executor.status().deferred_merge_work, 0);
    assert!(executor.pending_applications.contains_key(&work_id));

    // Application deferral is also an ownership boundary. An internally
    // inconsistent decided task must fail before sidecar registration or
    // a recovery callback can treat it as legitimate pending work.
    executor
        .pending_applications
        .get_mut(&work_id)
        .expect("retained exact Apply owner")
        .task
        .certificate
        .subject = wire::BlockSubject {
        block_hash: HashOf::from_untyped_unchecked(Hash::new(b"corrupt deferred apply")),
        ..task.subject
    };
    let deferred_callbacks = services.deferred_merge_sidecars.len();

    assert!(matches!(
        executor.defer_application_for_merge_sidecar(work_id, &reference, &mut services,),
        Err(EffectExecutorError::Contract(reason))
            if reason.contains("exact decided-body owner")
    ));
    assert!(executor.pending_applications.contains_key(&work_id));
    assert!(executor.deferred_merge_work.is_empty());
    assert_eq!(services.deferred_merge_sidecars.len(), deferred_callbacks);
}

#[test]
fn deferred_merge_sidecar_accepts_earlier_carrier_and_rejects_future_or_foreign() {
    {
        let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
        let (pending, mut reference, _) = pending_merge_validation(&fixture);
        let round = pending.task.round();
        let subject = pending.task.subject();
        let work_id = begin_reachable_merge_validation(
            &fixture,
            &mut executor,
            &mut services,
            round,
            subject,
        )
        .id();
        reference.merge_qc.view = round.view.saturating_sub(1);

        assert_eq!(
            executor
                .complete_body_validation(
                    BodyValidationCompletion::DeferredMergeSidecar { work_id, reference },
                    &mut services,
                )
                .expect("retain a later-round validation for its immutable carrier"),
            CompletionDisposition::Deferred
        );
        assert_eq!(executor.status().deferred_merge_work, 1);
        assert!(!executor.status().fail_closed);
        assert_eq!(services.deferred_merge_sidecars.len(), 1);
    }

    for mismatch in 0..3 {
        let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
        let (pending, mut reference, _) = pending_merge_validation(&fixture);
        let round = pending.task.round();
        let subject = pending.task.subject();
        let work_id = begin_reachable_merge_validation(
            &fixture,
            &mut executor,
            &mut services,
            round,
            subject,
        )
        .id();
        match mismatch {
            0 => {
                reference.merge_qc.carrier_height =
                    reference.merge_qc.carrier_height.saturating_add(1);
            }
            1 => {
                reference.merge_qc.carrier_parent_hash =
                    HashOf::from_untyped_unchecked(Hash::new(b"different merge carrier parent"));
            }
            2 => {
                reference.merge_qc.view = round.view.saturating_add(1);
            }
            _ => unreachable!(),
        }
        assert!(matches!(
            executor.complete_body_validation(
                BodyValidationCompletion::DeferredMergeSidecar { work_id, reference },
                &mut services,
            ),
            Err(EffectExecutorError::BodyStore(_))
        ));
        assert!(executor.status().fail_closed);
        assert_eq!(executor.pending_validations.len(), 1);
        assert_eq!(executor.status().deferred_merge_work, 0);
        assert!(services.deferred_merge_sidecars.is_empty());
        assert!(executor.runtime.completions.is_empty());
    }
}

#[test]
fn certified_view_prunes_unprotected_merge_sidecar_work_but_keeps_high_qc_subject() {
    for protected in [false, true] {
        let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
        let (pending, reference, entry_hash) = pending_merge_validation(&fixture);
        let work_id = pending.task.id();
        let subject = pending.task.subject();
        let round = pending.task.round();
        let durable = pending.task.durable_receipt().clone();
        let manifest = wire::PayloadManifest::derive(
            &fixture.context,
            round,
            subject,
            u64::try_from(fixture.body.len()).expect("body length"),
            std::slice::from_ref(&fixture.body),
        )
        .expect("protected manifest");
        executor
            .recovered_bodies
            .insert((round, subject), (manifest, durable.clone()));
        executor.durable_bodies.insert((round, subject), durable);
        executor.body_pipeline_owners.insert(
            (round, subject),
            BodyPipelineOwner {
                tag: tag(round.view),
                manifest_hash: Some(pending.task.durable_receipt().manifest_hash()),
            },
        );
        executor.pending_validations.insert(work_id, pending);
        executor
            .complete_body_validation(
                BodyValidationCompletion::DeferredMergeSidecar { work_id, reference },
                &mut services,
            )
            .expect("defer exact prior-view work");

        let mut timeout = timeout_at_view(&fixture, round.view);
        if protected {
            let mut highest = fixture.qc(wire::GlobalPhase::Prepare);
            highest.round = round;
            highest.proposal_round = round;
            highest.subject = subject;
            timeout.groups[0].highest_prepare_qc = Some(highest);
        }
        let protected_body = protected.then_some((round, subject));
        executor
            .install_view(tag(round.view + 1), timeout, protected_body, &mut services)
            .expect("install certified next view");

        assert_eq!(
            executor.retains_deferred_merge_sidecar(work_id, round, subject, entry_hash),
            protected
        );
        assert_eq!(
            executor.pending_validations.contains_key(&work_id),
            protected
        );
        assert_eq!(
            executor.status().deferred_merge_work,
            if protected { 1 } else { 0 }
        );
        assert!(
            !executor
                .body_pipeline_owners
                .contains_key(&(round, subject))
        );
        if protected {
            assert!(executor.pending_validations[&work_id].consumer.is_none());
        }
        assert!(
            services.cancelled_validations.is_empty(),
            "a completed sidecar-deferred validation has no live I/O owner to cancel"
        );
    }
}

#[test]
fn certified_view_protects_only_the_exact_high_qc_round_for_one_subject() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let (first, reference, entry_hash) = pending_merge_validation(&fixture);
    let subject = first.task.subject();
    let first_round = first.task.round();
    let second_round = round(&fixture.context, first_round.view + 1);
    let first_id = begin_reachable_merge_validation(
        &fixture,
        &mut executor,
        &mut services,
        first_round,
        subject,
    )
    .id();
    let second_id = begin_reachable_merge_validation(
        &fixture,
        &mut executor,
        &mut services,
        second_round,
        subject,
    )
    .id();

    let mut second_reference = reference.clone();
    second_reference.merge_qc.view = second_round.view;
    for (work_id, reference) in [(first_id, reference), (second_id, second_reference)] {
        executor
            .complete_body_validation(
                BodyValidationCompletion::DeferredMergeSidecar { work_id, reference },
                &mut services,
            )
            .expect("defer same-subject validation round");
    }

    let mut timeout = timeout_at_view(&fixture, second_round.view);
    let mut highest = fixture.qc(wire::GlobalPhase::Prepare);
    highest.round = second_round;
    highest.proposal_round = second_round;
    highest.subject = subject;
    timeout.groups[0].highest_prepare_qc = Some(highest);
    executor
        .install_view(
            tag(second_round.view + 1),
            timeout,
            Some((second_round, subject)),
            &mut services,
        )
        .expect("install certified view with exact high PrepareQC");

    assert!(!executor.retains_deferred_merge_sidecar(first_id, first_round, subject, entry_hash));
    assert!(executor.retains_deferred_merge_sidecar(second_id, second_round, subject, entry_hash));
    assert_eq!(executor.status().deferred_merge_work, 1);
    assert!(executor.pending_validations[&second_id].consumer.is_none());
}

#[test]
fn protected_deferred_validation_retags_consumer_across_view_churn_before_retry() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let (pending, reference, entry_hash) = pending_merge_validation(&fixture);
    let work_id = pending.task.id();
    let round = pending.task.round();
    let subject = pending.task.subject();
    let durable = pending.task.durable_receipt().clone();
    let manifest = wire::PayloadManifest::derive(
        &fixture.context,
        round,
        subject,
        u64::try_from(fixture.body.len()).expect("body length"),
        std::slice::from_ref(&fixture.body),
    )
    .expect("protected manifest");
    executor
        .recovered_bodies
        .insert((round, subject), (manifest.clone(), durable.clone()));
    executor
        .durable_bodies
        .insert((round, subject), durable.clone());
    executor.body_pipeline_owners.insert(
        (round, subject),
        BodyPipelineOwner {
            tag: tag(round.view),
            manifest_hash: Some(durable.manifest_hash()),
        },
    );
    executor.pending_validations.insert(work_id, pending);
    assert_eq!(
        executor
            .complete_body_validation(
                BodyValidationCompletion::DeferredMergeSidecar { work_id, reference },
                &mut services,
            )
            .expect("defer protected validation"),
        CompletionDisposition::Deferred
    );

    let mut high_prepare = fixture.qc(wire::GlobalPhase::Prepare);
    high_prepare.round = round;
    high_prepare.proposal_round = round;
    high_prepare.subject = subject;
    let sources = certified_sources(&fixture, &high_prepare);

    for entering_view in [round.view + 1, round.view + 2] {
        let timeout = timeout_with_high_prepare(&fixture, entering_view - 1, high_prepare.clone());
        executor
            .consume_effects(
                vec![
                    enter_view_effect(tag(entering_view), timeout, Some((round, subject))),
                    fetch_body_effect(
                        tag(entering_view),
                        round,
                        subject,
                        Some(manifest.clone()),
                        sources.clone(),
                        Some(high_prepare.clone()),
                    ),
                ],
                &mut services,
            )
            .expect("replay protected body in current view");
        assert!(executor.pending_validations[&work_id].consumer.is_none());

        executor
            .consume_effects(
                vec![
                    store_body_effect(tag(entering_view), round, subject),
                    validate_body_effect(tag(entering_view), round, subject),
                ],
                &mut services,
            )
            .expect("adopt deferred validation in current view");
        assert!(matches!(
            &executor.pending_validations[&work_id].consumer,
            Some(ValidationConsumer::Reducer { tag: consumer, .. })
                if *consumer == tag(entering_view)
        ));
        assert_eq!(
            executor.deferred_merge_work.get(&work_id),
            Some(&entry_hash)
        );
    }

    assert_eq!(
        executor
            .retry_deferred_merge_sidecar(entry_hash, &mut services)
            .expect("retry protected validation after sidecar recovery"),
        1
    );
    assert_eq!(services.validation_tasks.len(), 1);
    assert_eq!(services.validation_tasks[0].id(), work_id);
    assert_eq!(
        executor
            .complete_body_validation(
                BodyValidationCompletion::Validated {
                    work_id,
                    receipt: ValidatedBodyReceipt::for_test(durable),
                },
                &mut services,
            )
            .expect("route retried validation to latest consumer"),
        CompletionDisposition::Accepted
    );
    assert_last_validation_succeeded(&executor, tag(round.view + 2), round, subject);
    assert!(executor.pending_validations.is_empty());
    assert!(executor.deferred_merge_work.is_empty());
    assert_executor_open(&executor, &services);
}

#[test]
fn certified_view_rebinds_inflight_high_qc_validation_through_current_fifo() {
    let (fixture, mut executor, mut services, work_id) =
        fixture_with_validation("admit old-view body", "start old-view validation");

    let prepare = fixture.qc(wire::GlobalPhase::Prepare);
    let sources = certified_sources(&fixture, &prepare);
    let timeout = timeout_with_high_prepare(&fixture, fixture.manifest.round.view, prepare.clone());
    executor
        .consume_effects(
            vec![
                enter_view_effect(
                    tag(1),
                    timeout,
                    Some((fixture.manifest.round, fixture.manifest.subject)),
                ),
                fetch_with_manifest_effect(
                    tag(1),
                    fixture.manifest.clone(),
                    sources,
                    Some(prepare),
                ),
            ],
            &mut services,
        )
        .expect("install view and replay locked-body acquisition");

    assert_eq!(executor.pending_validations.len(), 1);
    assert!(executor.pending_validations[&work_id].consumer.is_none());
    assert_eq!(
        executor
            .body_pipeline_owners
            .get(&(fixture.manifest.round, fixture.manifest.subject))
            .map(|owner| owner.tag),
        Some(tag(1))
    );
    assert_last_body_available(&executor, tag(1), &fixture.manifest);

    executor
        .consume_effects(
            vec![
                store_manifest_effect(tag(1), &fixture.manifest),
                validate_manifest_effect(tag(1), &fixture.manifest),
            ],
            &mut services,
        )
        .expect("current view adopts retained immutable validation");
    assert!(matches!(
        &executor.pending_validations[&work_id].consumer,
        Some(ValidationConsumer::Reducer { tag: consumer, .. })
            if *consumer == tag(1)
    ));
    assert_eq!(services.validation_tasks.len(), 2);
    assert!(
        services
            .validation_tasks
            .iter()
            .all(|task| task.id() == work_id)
    );

    let completed = services.execute_validation(work_id);
    assert_eq!(
        executor
            .complete_body_validation(completed, &mut services)
            .expect("route retained completion to current consumer"),
        CompletionDisposition::Accepted
    );
    assert_last_validation_succeeded(
        &executor,
        tag(1),
        fixture.manifest.round,
        fixture.manifest.subject,
    );
    assert_executor_open(&executor, &services);
}

#[test]
fn detached_validation_outcomes_replay_only_after_current_consumer_attaches() {
    for reject in [false, true] {
        let (fixture, mut executor, mut services, work_id) =
            fixture_with_validation("admit old-view body", "start old-view validation");

        let prepare = fixture.qc(wire::GlobalPhase::Prepare);
        let timeout =
            timeout_with_high_prepare(&fixture, fixture.manifest.round.view, prepare.clone());
        enter_view_ok(
            &mut executor,
            &mut services,
            tag(1),
            timeout,
            Some((fixture.manifest.round, fixture.manifest.subject)),
            "detach protected validation",
        );
        assert!(executor.pending_validations[&work_id].consumer.is_none());

        executor.runtime.completions.clear();
        if reject {
            services.validation_error = Some("detached rejection".to_owned());
        }
        let completion = services.execute_validation(work_id);
        assert_eq!(
            executor
                .complete_body_validation(completion, &mut services)
                .expect("cache detached terminal outcome"),
            CompletionDisposition::Accepted
        );
        assert!(executor.runtime.completions.is_empty());
        assert!(executor.pending_validations.is_empty());

        let sources = certified_sources(&fixture, &prepare);
        executor
            .consume_effects(
                vec![
                    fetch_with_manifest_effect(
                        tag(1),
                        fixture.manifest.clone(),
                        sources,
                        Some(prepare),
                    ),
                    store_manifest_effect(tag(1), &fixture.manifest),
                    validate_manifest_effect(tag(1), &fixture.manifest),
                ],
                &mut services,
            )
            .expect("replay cached outcome through current FIFO");
        if reject {
            assert!(matches!(
                executor.runtime.completions.last(),
                Some(RuntimeCompletion::ValidationFailed(
                    completion_tag,
                    completion_round,
                    completion_subject
                )) if *completion_tag == tag(1)
                    && *completion_round == fixture.manifest.round
                    && *completion_subject == fixture.manifest.subject
            ));
            assert!(
                executor
                    .rejected_bodies
                    .contains_key(&(fixture.manifest.round, fixture.manifest.subject))
            );
        } else {
            assert_last_validation_succeeded(
                &executor,
                tag(1),
                fixture.manifest.round,
                fixture.manifest.subject,
            );
        }
        assert_eq!(services.validation_tasks.len(), 1);
        assert!(!executor.status().fail_closed);
    }
}

#[test]
fn contradictory_terminal_validation_catalogues_fail_closed() {
    for conflicting_receipt in [false, true] {
        let (_fixture, mut executor, mut services, work_id) = fixture_with_validation(
            "start exact-body pipeline",
            "start deterministic validation",
        );
        let durable = executor.pending_validations[&work_id]
            .task
            .durable_receipt()
            .clone();

        let error = if conflicting_receipt {
            let first = services.execute_validation(work_id);
            let first_receipt = first
                .validated_receipt()
                .expect("validated completion")
                .clone();
            executor
                .complete_body_validation(first, &mut services)
                .expect("record first validation receipt");
            let conflicting = ValidatedBodyReceipt::for_test(durable);
            assert_ne!(conflicting, first_receipt);
            executor
                .complete_body_validation(
                    BodyValidationCompletion::Validated {
                        work_id,
                        receipt: conflicting,
                    },
                    &mut services,
                )
                .expect_err("conflicting validation receipts must fail closed")
        } else {
            executor
                .complete_body_validation(
                    BodyValidationCompletion::Rejected {
                        work_id,
                        reason: "deterministic rejection".to_owned(),
                    },
                    &mut services,
                )
                .expect("record deterministic rejection");
            executor
                .complete_body_validation(
                    BodyValidationCompletion::Validated {
                        work_id,
                        receipt: ValidatedBodyReceipt::for_test(durable),
                    },
                    &mut services,
                )
                .expect_err("validated and rejected outcomes must fail closed")
        };

        assert!(matches!(
            error,
            EffectExecutorError::Contract(_) | EffectExecutorError::BodyStore(_)
        ));
        assert!(executor.status().fail_closed);
        assert_eq!(services.closed.len(), 1);
    }
}

#[test]
fn queued_protected_store_keeps_one_work_id_across_repeated_tcs() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 2, 1_048_576, 1));
    executor
        .admit_local_proposal(
            EventTag::new(1, 0, Generation::new(60)),
            fixture.manifest.clone(),
            fixture.body.clone(),
            &mut services,
        )
        .expect("queue the exact locked-body store");
    let original_task = services.store_tasks[0].clone();
    let protected = (fixture.manifest.round, fixture.manifest.subject);
    let mut high_prepare = fixture.qc(wire::GlobalPhase::Prepare);
    high_prepare.round = protected.0;
    high_prepare.subject = protected.1;

    for (view, generation) in [(1, 61), (2, 62)] {
        let timeout = timeout_with_high_prepare(&fixture, view - 1, high_prepare.clone());
        enter_view_ok(
            &mut executor,
            &mut services,
            EventTag::new(1, view, Generation::new(generation)),
            timeout,
            Some(protected),
            "preserve queued protected storage across the TC",
        );
        assert_eq!(executor.pending_stores.len(), 1);
        assert_eq!(
            executor.pending_stores[&original_task.id()].task,
            original_task
        );
        assert!(
            executor.pending_stores[&original_task.id()]
                .consumer
                .is_none()
        );
        assert!(services.cancelled_stores.is_empty());
        assert_eq!(services.store_tasks.len(), 1);
    }

    let current_tag = EventTag::new(1, 2, Generation::new(62));
    let sources = certified_sources(&fixture, &high_prepare);
    executor
        .consume_effects(
            vec![
                fetch_body_effect(
                    current_tag,
                    protected.0,
                    protected.1,
                    Some(fixture.manifest.clone()),
                    sources,
                    Some(high_prepare),
                ),
                store_body_effect(current_tag, protected.0, protected.1),
            ],
            &mut services,
        )
        .expect("the current reducer consumer adopts the immutable queued store");
    assert_eq!(services.store_tasks.len(), 1);
    assert!(matches!(
        &executor.pending_stores[&original_task.id()].consumer,
        Some(StoreConsumer::Reducer { tag: consumer, .. }) if *consumer == current_tag
    ));

    let completion = services.execute_store(original_task.id());
    assert_eq!(completion.tag(), original_task.tag());
    assert_eq!(
        executor
            .complete_body_store(completion, &mut services)
            .expect("the original immutable task routes to the latest consumer"),
        CompletionDisposition::Accepted
    );
    assert!(matches!(
        executor.runtime.completions.last(),
        Some(RuntimeCompletion::BodyStored(completion_tag, _, _, _))
            if *completion_tag == current_tag
    ));
    assert_eq!(executor.pending_store_bytes, 0);
}

#[test]
fn active_old_view_store_rebinds_current_consumer_before_late_completion() {
    let (fixture, mut executor, mut services, store_id) = fixture_with_inflight_store();

    let prepare = fixture.qc(wire::GlobalPhase::Prepare);
    let sources = certified_sources(&fixture, &prepare);
    let timeout = timeout_with_high_prepare(&fixture, fixture.manifest.round.view, prepare.clone());
    enter_view_ok(
        &mut executor,
        &mut services,
        tag(1),
        timeout,
        Some((fixture.manifest.round, fixture.manifest.subject)),
        "detach active old-view store consumer",
    );

    assert!(
        services.cancelled_stores.is_empty(),
        "the effective durable lock owns immutable store work across the TC"
    );
    assert_eq!(executor.pending_stores.len(), 1);
    assert!(executor.pending_stores[&store_id].consumer.is_none());
    assert_eq!(
        executor.pending_store_bytes,
        u64::try_from(fixture.body.len()).expect("body length")
    );
    assert!(executor.body_pipeline_owners.is_empty());

    consume_effect(
        fetch_with_manifest_effect(tag(1), fixture.manifest.clone(), sources, Some(prepare)),
        &mut executor,
        &mut services,
    )
    .expect("current view adopts retained store through FetchBody");
    assert!(services.fetch_tasks.is_empty());
    assert_last_body_available(&executor, tag(1), &fixture.manifest);
    assert_eq!(
        executor
            .body_pipeline_owners
            .get(&(fixture.manifest.round, fixture.manifest.subject))
            .map(|owner| owner.tag),
        Some(tag(1))
    );

    consume_effect(
        store_manifest_effect(tag(1), &fixture.manifest),
        &mut executor,
        &mut services,
    )
    .expect("attach current reducer consumer without duplicate I/O");
    assert!(matches!(
        &executor.pending_stores[&store_id].consumer,
        Some(StoreConsumer::Reducer { tag: consumer, .. }) if *consumer == tag(1)
    ));
    assert_eq!(services.store_tasks.len(), 1);

    let late_completion = services.execute_store(store_id);
    assert_eq!(late_completion.tag(), tag(0));
    assert_eq!(
        executor
            .complete_body_store(late_completion, &mut services)
            .expect("route late immutable completion to current consumer"),
        CompletionDisposition::Accepted
    );
    assert!(executor.pending_stores.is_empty());
    assert_eq!(executor.pending_store_bytes, 0);
    assert!(matches!(
        executor.runtime.completions.last(),
        Some(RuntimeCompletion::BodyStored(
            completion_tag,
            completion_round,
            completion_subject,
            _
        )) if *completion_tag == tag(1)
            && *completion_round == fixture.manifest.round
            && *completion_subject == fixture.manifest.subject
    ));
    assert_executor_open(&executor, &services);
}

#[test]
fn active_old_view_store_completes_between_current_fetch_and_store() {
    let (fixture, mut executor, mut services, store_id) = fixture_with_inflight_store();

    let prepare = fixture.qc(wire::GlobalPhase::Prepare);
    let sources = certified_sources(&fixture, &prepare);
    let timeout = timeout_with_high_prepare(&fixture, fixture.manifest.round.view, prepare.clone());
    enter_view_ok(
        &mut executor,
        &mut services,
        tag(1),
        timeout,
        Some((fixture.manifest.round, fixture.manifest.subject)),
        "detach active old-view store consumer",
    );
    assert!(executor.pending_stores[&store_id].consumer.is_none());

    consume_effect(
        fetch_with_manifest_effect(tag(1), fixture.manifest.clone(), sources, Some(prepare)),
        &mut executor,
        &mut services,
    )
    .expect("current FetchBody adopts detached store");
    assert_last_body_available(&executor, tag(1), &fixture.manifest);
    assert!(executor.pending_stores[&store_id].consumer.is_none());
    assert_eq!(services.store_tasks.len(), 1);

    let late_completion = services.execute_store(store_id);
    assert_eq!(late_completion.tag(), tag(0));
    let expected_receipt = late_completion.receipt().clone();
    assert_eq!(
        executor
            .complete_body_store(late_completion, &mut services)
            .expect("catalog detached store before current StoreBody"),
        CompletionDisposition::Accepted
    );
    let key = (fixture.manifest.round, fixture.manifest.subject);
    assert!(executor.pending_stores.is_empty());
    assert_eq!(executor.pending_store_bytes, 0);
    assert_eq!(executor.durable_bodies.get(&key), Some(&expected_receipt));
    assert_eq!(
        executor.recovered_bodies.get(&key),
        Some(&(fixture.manifest.clone(), expected_receipt.clone()))
    );
    assert_last_body_available(&executor, tag(1), &fixture.manifest);

    consume_effect(
        store_manifest_effect(tag(1), &fixture.manifest),
        &mut executor,
        &mut services,
    )
    .expect("current StoreBody uses catalogued durable receipt");
    assert_eq!(services.store_tasks.len(), 1);
    assert!(executor.pending_stores.is_empty());
    assert!(matches!(
        executor.runtime.completions.last(),
        Some(RuntimeCompletion::BodyStored(
            completion_tag,
            completion_round,
            completion_subject,
            receipt
        )) if *completion_tag == tag(1)
            && *completion_round == fixture.manifest.round
            && *completion_subject == fixture.manifest.subject
            && receipt == &expected_receipt
    ));
    assert_executor_open(&executor, &services);
}

#[test]
fn retired_store_and_current_fetch_completion_are_order_independent() {
    for store_finishes_first in [true, false] {
        let (fixture, mut executor, mut services, store_id) = fixture_with_inflight_store();
        enter_view_ok(
            &mut executor,
            &mut services,
            tag(1),
            timeout_certificate(&fixture),
            None,
            "retire unprotected active store consumer",
        );
        assert!(executor.pending_stores.is_empty());
        assert!(executor.body_pipeline_owners.is_empty());

        let prepare = fixture.qc(wire::GlobalPhase::Prepare);
        let sources = certified_sources(&fixture, &prepare);
        consume_effect(
            fetch_with_manifest_effect(tag(1), fixture.manifest.clone(), sources, Some(prepare)),
            &mut executor,
            &mut services,
        )
        .expect("start current fetch without a detached store");
        let fetch_task = services.fetch_tasks.last().expect("current fetch").clone();
        let request = fetch_task
            .certified_request()
            .expect("signed certified request")
            .clone();
        let response = fixture.signed_response(HashOf::new(&request));

        let late_completion = services.execute_store(store_id);
        let durable = late_completion.receipt().clone();
        if store_finishes_first {
            assert_eq!(
                executor
                    .complete_body_store(late_completion.clone(), &mut services)
                    .expect("catalog old store while current fetch is pending"),
                CompletionDisposition::Stale
            );
        }

        assert_eq!(
            executor
                .accept_certified_body_response(
                    response,
                    &fixture.context.roster[0].validator,
                    &mut services,
                )
                .expect("matching durable or empty state accepts current response"),
            CompletionDisposition::Accepted
        );
        let key = (fixture.manifest.round, fixture.manifest.subject);
        if store_finishes_first {
            assert!(executor.ready_bodies.is_empty());
            assert_eq!(executor.ready_body_bytes, 0);
        } else {
            assert_eq!(executor.ready_bodies.len(), 1);
            assert_eq!(
                executor
                    .complete_body_store(late_completion, &mut services)
                    .expect("catalog old store after current fetch completion"),
                CompletionDisposition::Stale
            );
            assert_eq!(executor.ready_bodies.len(), 1);
        }
        assert_eq!(executor.durable_bodies.get(&key), Some(&durable));
        assert_eq!(
            executor.recovered_bodies.get(&key),
            Some(&(fixture.manifest.clone(), durable.clone()))
        );
        assert_last_body_available(&executor, tag(1), &fixture.manifest);

        consume_effect(
            store_manifest_effect(tag(1), &fixture.manifest),
            &mut executor,
            &mut services,
        )
        .expect("current StoreBody reuses exact durable receipt");
        assert_eq!(services.store_tasks.len(), 1);
        assert!(executor.ready_bodies.is_empty());
        assert_eq!(executor.ready_body_bytes, 0);
        assert!(matches!(
            executor.runtime.completions.last(),
            Some(RuntimeCompletion::BodyStored(
                completion_tag,
                completion_round,
                completion_subject,
                receipt
            )) if *completion_tag == tag(1)
                && *completion_round == fixture.manifest.round
                && *completion_subject == fixture.manifest.subject
                && receipt == &durable
        ));
        assert_no_certified_fetch(&executor);
        assert_eq!(services.completed_certified_fetches, vec![fetch_task.id()]);
        assert_executor_open(&executor, &services);
    }
}

#[test]
fn current_fetch_fails_closed_on_conflicting_retired_store_receipt() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let alternate_manifest = alternate_manifest(&fixture);
    assert_ne!(alternate_manifest, fixture.manifest);
    executor
        .admit_local_proposal(
            tag(0),
            alternate_manifest.clone(),
            fixture.body.clone(),
            &mut services,
        )
        .expect("start old-view alternate store");
    let store_id = services.store_tasks[0].id();
    services.inflight_stores.insert(store_id);
    enter_view_ok(
        &mut executor,
        &mut services,
        tag(1),
        timeout_certificate(&fixture),
        None,
        "retire unprotected alternate store",
    );

    let prepare = fixture.qc(wire::GlobalPhase::Prepare);
    let sources = certified_sources(&fixture, &prepare);
    consume_effect(
        fetch_with_manifest_effect(tag(1), fixture.manifest.clone(), sources, Some(prepare)),
        &mut executor,
        &mut services,
    )
    .expect("start current canonical fetch");
    let request = services
        .fetch_tasks
        .last()
        .and_then(BodyFetchTask::certified_request)
        .expect("signed certified request")
        .clone();
    let late_completion = services.execute_store(store_id);
    let alternate_receipt = late_completion.receipt().clone();
    assert_eq!(
        executor
            .complete_body_store(late_completion, &mut services)
            .expect("catalog retired alternate store"),
        CompletionDisposition::Stale
    );

    let response = fixture.signed_response(HashOf::new(&request));
    assert!(matches!(
        executor.accept_certified_body_response(
            response,
            &fixture.context.roster[0].validator,
            &mut services,
        ),
        Err(EffectTransportError::FailClosed(reason))
            if reason.contains("retained durable body identity")
    ));
    let key = (fixture.manifest.round, fixture.manifest.subject);
    assert_eq!(
        executor.recovered_bodies.get(&key),
        Some(&(alternate_manifest, alternate_receipt.clone()))
    );
    assert_eq!(executor.durable_bodies.get(&key), Some(&alternate_receipt));
    assert!(executor.ready_bodies.is_empty());
    assert!(executor.runtime.completions.is_empty());
    assert!(executor.status().fail_closed);
    assert_eq!(services.closed.len(), 1);
}

#[test]
fn matching_ready_body_winner_makes_fetch_completion_idempotent() {
    let fixture = Fixture::new();
    let body_len = u64::try_from(fixture.body.len()).expect("body length");
    let (mut executor, mut services) =
        fixture.executor_and_services(EffectQueueConfig::new(8, 1, body_len, 4));
    consume_effect(
        ordinary_fetch_effect(tag(0), fixture.manifest.clone()),
        &mut executor,
        &mut services,
    )
    .expect("start one exact fetch");
    let task = services.fetch_tasks[0].clone();
    let key = (fixture.manifest.round, fixture.manifest.subject);
    let ready = ReadyBody::derive(
        &fixture.context,
        fixture.manifest.round,
        fixture.manifest.subject,
        fixture.body.clone(),
    )
    .expect("derive exact ready body");
    assert_eq!(ready.manifest, fixture.manifest);
    executor.ready_bodies.insert(key, ready);
    executor.ready_body_bytes = body_len;

    assert_eq!(
        executor
            .complete_body_reconstruction(
                &task,
                fixture.manifest.clone(),
                fixture.body.clone(),
                &mut services,
            )
            .expect("matching ready winner is idempotent at full capacity"),
        CompletionDisposition::Accepted
    );
    assert_eq!(executor.ready_bodies.len(), 1);
    assert_eq!(executor.ready_body_bytes, body_len);
    assert!(executor.pending_fetches.is_empty());
    assert_last_body_available(&executor, tag(0), &fixture.manifest);
    assert_executor_open(&executor, &services);
}

#[test]
fn late_retired_store_cannot_overwrite_current_pending_manifest() {
    let (fixture, mut executor, mut services, retired_id) = fixture_with_inflight_store();
    enter_view_ok(
        &mut executor,
        &mut services,
        tag(1),
        timeout_certificate(&fixture),
        None,
        "retire unprotected active store consumer",
    );
    assert!(executor.pending_stores.is_empty());

    let alternate_manifest = alternate_manifest(&fixture);
    assert_ne!(alternate_manifest, fixture.manifest);
    executor
        .admit_local_proposal(
            tag(1),
            alternate_manifest.clone(),
            fixture.body.clone(),
            &mut services,
        )
        .expect("current view owns alternate exact manifest");
    let current_id = services.store_tasks.last().expect("current store").id();
    assert_ne!(current_id, retired_id);
    assert_eq!(executor.pending_stores.len(), 1);

    let late_completion = services.execute_store(retired_id);
    assert!(matches!(
        executor.complete_body_store(late_completion, &mut services),
        Err(EffectExecutorError::BodyStore(reason))
            if reason.contains("conflicts with retained exact-body ownership")
    ));
    assert_eq!(
        executor.pending_stores[&current_id].task.manifest(),
        &alternate_manifest
    );
    assert!(executor.recovered_bodies.is_empty());
    assert!(executor.durable_bodies.is_empty());
    assert!(executor.status().fail_closed);
    assert_eq!(services.closed.len(), 1);
}

#[test]
fn active_losing_store_releases_capacity_for_high_qc_fetch() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 2, 1_048_576, 1));
    executor
        .admit_local_proposal(
            tag(0),
            fixture.manifest.clone(),
            fixture.body.clone(),
            &mut services,
        )
        .expect("start losing old-view body store");
    let store_id = services.store_tasks[0].id();
    services.inflight_stores.insert(store_id);

    let high_subject = wire::BlockSubject {
        block_hash: HashOf::from_untyped_unchecked(Hash::new(b"high-QC block")),
        ..fixture.manifest.subject
    };
    let mut high_prepare = fixture.qc(wire::GlobalPhase::Prepare);
    high_prepare.subject = high_subject;
    let sources = certified_sources(&fixture, &high_prepare);
    let timeout =
        timeout_with_high_prepare(&fixture, fixture.manifest.round.view, high_prepare.clone());
    enter_view_ok(
        &mut executor,
        &mut services,
        tag(1),
        timeout,
        Some((high_prepare.round, high_prepare.subject)),
        "release active losing-store ownership",
    );

    assert_eq!(services.cancelled_stores, vec![store_id]);
    assert!(executor.pending_stores.is_empty());
    assert_eq!(executor.pending_store_bytes, 0);
    assert!(executor.body_pipeline_owners.is_empty());

    consume_effect(
        fetch_body_effect(
            tag(1),
            high_prepare.round,
            high_subject,
            None,
            sources,
            Some(high_prepare),
        ),
        &mut executor,
        &mut services,
    )
    .expect("high-QC fetch uses the released bounded slot");
    assert_eq!(executor.pending_fetches.len(), 1);
    assert_eq!(executor.pending_work(), 1);

    let late_completion = services.execute_store(store_id);
    assert_eq!(late_completion.tag(), tag(0));
    assert_eq!(
        executor
            .complete_body_store(late_completion, &mut services)
            .expect("catalogue late losing-store completion"),
        CompletionDisposition::Stale
    );
    assert_eq!(executor.pending_fetches.len(), 1);
    assert!(executor.runtime.completions.is_empty());
    assert_executor_open(&executor, &services);
}

#[test]
fn view_change_cancels_non_durable_store_and_unprotected_validation() {
    for corrupt_class in ["store", "ready"] {
        for corruption in ["low", "high"] {
            let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
            match corrupt_class {
                "store" => {
                    executor
                        .admit_local_proposal(
                            tag(0),
                            fixture.manifest.clone(),
                            fixture.body.clone(),
                            &mut services,
                        )
                        .expect("queue stale store");
                    executor.pending_store_bytes = match corruption {
                        "low" => 0,
                        "high" => executor
                            .pending_store_bytes
                            .checked_add(1)
                            .expect("small test counter"),
                        _ => unreachable!("the test enumerates low and high corruption"),
                    };
                }
                "ready" => {
                    executor
                        .admit_ready_body_for_test(&fixture, &mut services)
                        .expect("queue stale BodyAvailable completion");
                    executor.ready_body_bytes = match corruption {
                        "low" => 0,
                        "high" => executor
                            .ready_body_bytes
                            .checked_add(1)
                            .expect("small test counter"),
                        _ => unreachable!("the test enumerates low and high corruption"),
                    };
                }
                _ => unreachable!("the test enumerates both byte-owner classes"),
            }
            let before = executor.body_ownership_projection();

            assert!(matches!(
                consume_effect(
                    enter_view_without_lock(
                        tag(1),
                        timeout_at_view(&fixture, 0),
                    ),
                    &mut executor,
                    &mut services,
                ),
                Err(EffectExecutorError::Contract(reason))
                    if reason.contains("body byte accounting")
            ));
            assert_eq!(
                executor.body_ownership_projection(),
                before,
                "{corrupt_class}/{corruption} accounting corruption must be rejected before ownership mutation"
            );
            assert!(services.cancelled_stores.is_empty());
            assert!(services.cancelled_fetches.is_empty());
            assert!(services.cancelled_validations.is_empty());
        }
    }

    // The counter covers the first ready body only. Without the global
    // preflight, lock reconciliation could retire that exact subset and
    // commit a zero residual before stale-view cleanup discovers the
    // second body's underflow.
    {
        let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
        for (view, generation) in [(0, 30), (2, 32)] {
            let manifest = manifest_at_view(&fixture, view);
            let key = (manifest.round, manifest.subject);
            let ready = ReadyBody::derive(
                &fixture.context,
                manifest.round,
                manifest.subject,
                fixture.body.clone(),
            )
            .expect("derive staged body at the selected view");
            let owner_tag = EventTag::new(1, view, Generation::new(generation));
            executor.body_pipeline_owners.insert(
                key,
                BodyPipelineOwner {
                    tag: owner_tag,
                    manifest_hash: Some(HashOf::new(&ready.manifest)),
                },
            );
            executor
                .runtime
                .completions
                .push(RuntimeCompletion::BodyAvailable(
                    owner_tag,
                    ready.manifest.clone(),
                ));
            executor.ready_bodies.insert(key, ready);
        }
        executor.ready_body_bytes = u64::try_from(fixture.body.len()).expect("one body length");
        let before = executor.body_ownership_projection();
        let mut replacement = fixture.qc(wire::GlobalPhase::Prepare);
        replacement.round = manifest_at_view(&fixture, 1).round;
        let timeout = timeout_with_high_prepare(&fixture, 2, replacement.clone());

        assert!(matches!(
            consume_effect(
                enter_view_effect(
                    EventTag::new(1, 3, Generation::new(33)),
                    timeout,
                    Some((replacement.round, replacement.subject)),
                ),
                &mut executor,
                &mut services,
            ),
            Err(EffectExecutorError::Contract(reason))
                if reason.contains("body byte accounting")
        ));
        assert_eq!(executor.body_ownership_projection(), before);
        assert!(executor.protected_lock.is_none());
        assert!(services.cancelled_stores.is_empty());
        assert!(services.cancelled_fetches.is_empty());
        assert!(services.cancelled_validations.is_empty());
    }

    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 2, 1_048_576, 1));
    executor
        .admit_local_proposal(
            tag(0),
            fixture.manifest.clone(),
            fixture.body.clone(),
            &mut services,
        )
        .expect("queue store");
    let store_id = services.store_tasks[0].id();
    enter_view_ok(
        &mut executor,
        &mut services,
        tag(1),
        timeout_at_view(&fixture, 0),
        None,
        "install view",
    );
    assert!(executor.pending_stores.is_empty());
    assert_eq!(services.cancelled_stores, vec![store_id]);

    let late_completion = services.execute_store(store_id);
    assert_eq!(
        executor
            .complete_body_store(late_completion, &mut services)
            .expect("late durable completion is retained"),
        CompletionDisposition::Stale
    );
    assert!(
        executor
            .durable_bodies
            .contains_key(&(fixture.manifest.round, fixture.manifest.subject))
    );

    executor
        .admit_local_proposal(
            tag(0),
            fixture.manifest.clone(),
            fixture.body.clone(),
            &mut services,
        )
        .expect("durable body starts validation");
    assert_eq!(executor.pending_validations.len(), 1);
    let validation_id = services.validation_tasks[0].id();
    enter_view_ok(
        &mut executor,
        &mut services,
        tag(1),
        timeout_at_view(&fixture, 0),
        None,
        "reinstall view for validation cancellation",
    );
    assert!(
        executor.pending_validations.is_empty(),
        "a durable body remains reusable, but its stale validation survives only when the TC protects its exact high PrepareQC"
    );
    assert!(
        executor
            .durable_bodies
            .contains_key(&(fixture.manifest.round, fixture.manifest.subject))
    );
    assert_eq!(services.cancelled_stores, vec![store_id]);
    assert_eq!(services.cancelled_validations, vec![validation_id]);
}

#[test]
fn vote_signing_requires_the_exact_fsynced_execution_commitment() {
    let fixture = Fixture::new();
    let (mut missing, mut missing_services) =
        fixture.executor_and_services(EffectQueueConfig::default());
    assert!(matches!(
        consume_effect(
            sign_effect(
                tag(0),
                SignRequest::Vote(vote(&fixture)),
            ),
            &mut missing,
            &mut missing_services,
        ),
        Err(EffectExecutorError::Contract(reason))
            if reason.contains("fsynced validation marker")
    ));
    assert!(missing.status().fail_closed);
    assert!(missing_services.sign_tasks.is_empty());

    let (mut drift, mut drift_services) =
        fixture.executor_and_services(EffectQueueConfig::default());
    persist_fsynced_validation_marker(
        &mut drift,
        &mut drift_services,
        &fixture,
        fixture.manifest.clone(),
    );
    let mut drifted_vote = vote(&fixture);
    drifted_vote.execution_commitment = wire::ExecutionCommitment::without_topups_or_merge_carrier(
        Hash::new(b"drifted effects fixture parent state"),
        Hash::new(b"drifted effects fixture post state"),
        Hash::new(b"drifted effects fixture ordinary writes"),
        1,
        Hash::new(b"drifted effects fixture executed block wire"),
    );
    assert!(matches!(
        consume_effect(
            sign_effect(
                tag(0),
                SignRequest::Vote(drifted_vote),
            ),
            &mut drift,
            &mut drift_services,
        ),
        Err(EffectExecutorError::Contract(reason))
            if reason.contains("differs from the durable validation marker")
    ));
    assert!(drift.status().fail_closed);
    assert!(drift_services.sign_tasks.is_empty());
}

#[test]
fn split_round_commit_signing_is_rejected_before_service_dispatch() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    persist_fsynced_validation_marker(
        &mut executor,
        &mut services,
        &fixture,
        fixture.manifest.clone(),
    );
    let mut commit = vote(&fixture);
    commit.round = round(&fixture.context, fixture.manifest.round.view + 2);
    commit.proposal_round = fixture.manifest.round;
    commit.phase = wire::GlobalPhase::Commit;

    assert!(matches!(
        consume_effect(
            sign_effect(
                tag(commit.round.view),
                SignRequest::Vote(commit),
            ),
            &mut executor,
            &mut services,
        ),
        Err(EffectExecutorError::Contract(reason))
            if reason.contains("same-round proposal authority")
    ));

    assert!(services.sign_tasks.is_empty());
}

#[test]
fn reproposal_commit_signing_uses_its_same_round_validation_marker() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let reproposal_round = round(&fixture.context, fixture.manifest.round.view + 2);
    let reproposal_manifest = wire::PayloadManifest::derive(
        &fixture.context,
        reproposal_round,
        fixture.manifest.subject,
        u64::try_from(fixture.body.len()).expect("fixture body length"),
        std::slice::from_ref(&fixture.body),
    )
    .expect("derive exact same-body reproposal manifest");
    persist_fsynced_validation_marker(&mut executor, &mut services, &fixture, reproposal_manifest);
    let mut commit = vote(&fixture);
    commit.round = reproposal_round;
    commit.proposal_round = reproposal_round;
    commit.phase = wire::GlobalPhase::Commit;

    consume_effect(
        sign_effect(
            tag(reproposal_round.view),
            SignRequest::Vote(commit.clone()),
        ),
        &mut executor,
        &mut services,
    )
    .expect("same-round reproposal Commit owns its exact validation marker");

    assert!(matches!(
        services.sign_tasks.as_slice(),
        [task]
            if matches!(task.request(), SignRequest::Vote(vote) if vote == &commit)
    ));
    assert!(!executor.status().fail_closed);
}

#[test]
fn sign_effect_verifies_signature_and_preserves_original_tag() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    persist_fsynced_validation_marker(
        &mut executor,
        &mut services,
        &fixture,
        fixture.manifest.clone(),
    );
    let request = SignRequest::Vote(vote(&fixture));
    consume_effect(
        sign_effect(tag(0), request.clone()),
        &mut executor,
        &mut services,
    )
    .expect("consume sign");
    let task = services.sign_tasks[0].clone();
    let preimage = match task.request() {
        SignRequest::Vote(vote) => vote.signature_preimage(),
        _ => panic!("vote task expected"),
    };
    let signature = Signature::new(fixture.validator_keys[0].private_key(), &preimage)
        .payload()
        .to_vec();
    assert_eq!(
        executor
            .complete_consensus_signature(task.id(), signature.clone(), &mut services)
            .expect("complete signature"),
        CompletionDisposition::Accepted
    );
    assert!(matches!(
        &executor.runtime.completions[0],
        RuntimeCompletion::Signature(completion_tag, completion)
            if *completion_tag == tag(0) && completion == &signature
    ));
    assert_eq!(
        executor
            .complete_consensus_signature(task.id(), signature, &mut services)
            .expect("stale completion"),
        CompletionDisposition::Stale
    );
}

#[test]
fn invalid_signer_completion_fails_closed_without_runtime_input() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    persist_fsynced_validation_marker(
        &mut executor,
        &mut services,
        &fixture,
        fixture.manifest.clone(),
    );
    consume_effect(
        sign_effect(tag(0), SignRequest::Vote(vote(&fixture))),
        &mut executor,
        &mut services,
    )
    .expect("consume sign");
    let id = services.sign_tasks[0].id();
    let wrong = Signature::new(fixture.validator_keys[1].private_key(), b"wrong")
        .payload()
        .to_vec();
    assert!(matches!(
        executor.complete_consensus_signature(id, wrong, &mut services),
        Err(EffectExecutorError::InvalidConsensusSignature(_))
    ));
    assert!(executor.runtime.completions.is_empty());
    assert!(executor.status().fail_closed);
}

#[test]
fn broadcast_view_and_evidence_effects_reach_exact_hooks() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let message = wire::ConsensusMessageV2 {
        protocol_version: wire::PROTOCOL_VERSION,
        payload: wire::ConsensusMessageV2Payload::Vote(wire::Vote {
            signature: vec![1],
            ..vote(&fixture)
        }),
    };
    executor
        .consume_effects(
            vec![
                AdapterEffect::Broadcast(message.clone()),
                enter_view_without_lock(tag(1), timeout_certificate(&fixture)),
                equivocation_effect(
                    fixture.context.roster[1].validator.clone(),
                    fixture.manifest.round,
                    EquivocationKind::Vote,
                ),
                invalid_certified_body_effect(
                    fixture.manifest.subject,
                    fixture.qc(wire::GlobalPhase::Prepare),
                ),
            ],
            &mut services,
        )
        .expect("consume immediate effects");
    assert_eq!(services.broadcasts, vec![message]);
    assert_eq!(services.entered_views, vec![tag(1)]);
    assert_eq!(services.equivocations.len(), 1);
    assert_eq!(services.invalid_bodies, vec![fixture.manifest.subject]);
}

#[test]
fn authenticated_chunk_reconstruction_rejection_retires_fetch_nonfatally() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    consume_effect(
        ordinary_fetch_effect(tag(0), fixture.manifest.clone()),
        &mut executor,
        &mut services,
    )
    .expect("begin fetch");
    let work_id = services.fetch_tasks[0].id();
    services.reject_authenticated_chunks = true;
    let chunk = signed_payload_chunk(&fixture);

    assert!(matches!(
        executor.accept_payload_chunk(
            work_id,
            chunk,
            &fixture.context.roster[0].validator,
            &mut services,
        ),
        Err(EffectTransportError::BodyMismatch(
            "authenticated chunks reconstructed invalid or noncanonical body data"
        ))
    ));
    assert!(executor.pending_fetches.is_empty());
    assert!(executor.body_pipeline_owners.is_empty());
    assert_eq!(services.chunks, vec![work_id]);
    assert!(services.closed.is_empty());
    assert!(!executor.status().fail_closed);
}

#[test]
fn failed_view_cleanup_keeps_stale_fetch_and_requires_restart() {
    let (fixture, mut executor, mut services) =
        fixture_with_certified_fetch("admit prior-view body recovery");
    let before = executor.body_ownership_projection();
    services.fail_on = Some("cancel-fetch");

    assert!(matches!(
        consume_effect(
            enter_view_without_lock(
                tag(1),
                timeout_at_view(&fixture, 0),
            ),
            &mut executor,
            &mut services,
        ),
        Err(EffectExecutorError::Service(reason)) if reason.contains("cancel-fetch failed")
    ));
    assert_eq!(executor.body_ownership_projection(), before);
    assert!(services.entered_views.is_empty());
    assert!(executor.output_guard.restart_required());
    assert!(executor.status().fail_closed);
    assert_eq!(services.closed.len(), 1);
    assert!(matches!(
        consume_effect(
            enter_view_without_lock(tag(1), timeout_at_view(&fixture, 0),),
            &mut executor,
            &mut services,
        ),
        Err(EffectExecutorError::FailClosed(_))
    ));
    assert_eq!(executor.body_ownership_projection(), before);
    assert_eq!(services.closed.len(), 1);
}

#[test]
fn view_cleanup_rejects_inconsistent_protected_request_before_lock_mutation() {
    let (fixture, mut executor, mut services) =
        fixture_with_certified_fetch("admit certified prior-view recovery");
    let request_hash = *executor
        .certified_work
        .keys()
        .next()
        .expect("certified request index");
    assert!(executor.outstanding_requests.cancel(request_hash));
    let before = executor.body_ownership_projection();

    assert!(matches!(
        consume_effect(
            enter_view_effect(
                tag(1),
                timeout_at_view(&fixture, 0),
                Some((fixture.manifest.round, fixture.manifest.subject,)),
            ),
            &mut executor,
            &mut services,
        ),
        Err(EffectExecutorError::Contract(_))
    ));
    assert_eq!(executor.body_ownership_projection(), before);
    assert_eq!(executor.protected_lock, None);
    assert!(services.cancelled_fetches.is_empty());
    assert!(services.entered_views.is_empty());
    assert!(executor.output_guard.restart_required());
    assert_eq!(services.closed.len(), 1);
}

#[test]
fn view_cleanup_second_cancellation_failure_commits_no_fetch_retirement() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let first_prepare = fixture.qc(wire::GlobalPhase::Prepare);
    let first_sources = certified_sources(&fixture, &first_prepare);
    let (second_subject, second_body) = distinct_body(&fixture);
    let second_manifest = wire::PayloadManifest::derive(
        &fixture.context,
        fixture.manifest.round,
        second_subject,
        u64::try_from(second_body.len()).expect("second body length"),
        std::slice::from_ref(&second_body),
    )
    .expect("second manifest");
    let mut second_prepare = fixture.qc(wire::GlobalPhase::Prepare);
    second_prepare.subject = second_manifest.subject;
    let second_sources = certified_sources(&fixture, &second_prepare);
    executor
        .consume_effects(
            vec![
                fetch_with_manifest_effect(
                    tag(0),
                    fixture.manifest.clone(),
                    first_sources,
                    Some(first_prepare),
                ),
                fetch_with_manifest_effect(
                    tag(0),
                    second_manifest,
                    second_sources,
                    Some(second_prepare),
                ),
            ],
            &mut services,
        )
        .expect("admit two stale certified recoveries");
    assert_eq!(executor.pending_fetches.len(), 2);
    let first_work_id = services.fetch_tasks[0].id();
    let before = executor.body_ownership_projection();
    services.fail_on_call = Some(("cancel-fetch", 2));

    assert!(matches!(
        consume_effect(
            enter_view_without_lock(
                tag(1),
                timeout_at_view(&fixture, 0),
            ),
            &mut executor,
            &mut services,
        ),
        Err(EffectExecutorError::Service(reason))
            if reason.contains("cancel-fetch call 2 failed")
    ));
    assert_eq!(executor.body_ownership_projection(), before);
    assert_eq!(services.cancelled_fetches, vec![first_work_id]);
    assert!(services.entered_views.is_empty());
    assert!(executor.output_guard.restart_required());
    assert_eq!(services.closed.len(), 1);
}
