#[test]
fn ordinary_fetch_authenticates_chunks_and_runs_store_validate_pipeline() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    consume_effect(
        ordinary_fetch_effect(tag(0), fixture.manifest.clone()),
        &mut executor,
        &mut services,
    )
    .expect("begin fetch");
    let fetch_task = services.fetch_tasks[0].clone();
    let work_id = fetch_task.id();
    let chunk = signed_payload_chunk(&fixture);
    let sender = fixture.context.roster[0].validator.clone();
    let ingress_ownership = payload_chunk_ingress_ownership(&chunk, sender.clone());
    executor
        .accept_payload_chunk_with_ingress_ownership(
            work_id,
            chunk,
            &sender,
            &ingress_ownership,
            &mut services,
        )
        .expect("authenticated chunk");
    assert_eq!(services.chunks, vec![work_id]);
    executor
        .complete_body_reconstruction(
            &fetch_task,
            fixture.manifest.clone(),
            fixture.body.clone(),
            &mut services,
        )
        .expect("body reconstruction");
    assert_last_body_available(&executor, tag(0), &fixture.manifest);

    for _ in 0..8 {
        consume_effect(
            store_manifest_effect(tag(0), &fixture.manifest),
            &mut executor,
            &mut services,
        )
        .expect("retry store body");
    }
    assert_eq!(executor.pending_stores.len(), 1);
    assert!(
        services
            .store_tasks
            .iter()
            .all(|task| task.id() == services.store_tasks[0].id())
    );
    let store_id = services.store_tasks.last().expect("store task").id();
    execute_store_completion(
        &mut executor,
        &mut services,
        store_id,
        "durable store completion",
    );
    assert!(matches!(
        executor.runtime.completions.last(),
        Some(RuntimeCompletion::BodyStored(completion_tag, round, subject, receipt))
            if *completion_tag == tag(0)
                && *round == fixture.manifest.round
                && *subject == fixture.manifest.subject
                && receipt.subject() == fixture.manifest.subject
    ));
    for _ in 0..8 {
        consume_effect(
            validate_manifest_effect(tag(0), &fixture.manifest),
            &mut executor,
            &mut services,
        )
        .expect("retry validation");
    }
    assert_eq!(executor.pending_validations.len(), 1);
    assert!(
        services
            .validation_tasks
            .iter()
            .all(|task| task.id() == services.validation_tasks[0].id())
    );
    let validation_id = services
        .validation_tasks
        .last()
        .expect("validation task")
        .id();
    execute_validation_completion(
        &mut executor,
        &mut services,
        validation_id,
        "validation completion",
    );
    assert!(matches!(
        executor.runtime.completions.last(),
        Some(RuntimeCompletion::ValidationSucceeded(completion_tag, round, subject, receipt))
            if *completion_tag == tag(0)
                && *round == fixture.manifest.round
                && *subject == fixture.manifest.subject
                && receipt.durable().subject() == fixture.manifest.subject
    ));
}

#[test]
fn owned_payload_chunk_rejects_source_swap_before_service_and_keeps_unknown_work_nonfatal() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let chunk = signed_payload_chunk(&fixture);
    let sender = fixture.context.roster[0].validator.clone();
    let unknown = EffectWorkId::for_test(999);
    let exact_ownership = payload_chunk_ingress_ownership(&chunk, sender.clone());

    assert_eq!(
        executor.accept_payload_chunk_with_ingress_ownership(
            unknown,
            chunk.clone(),
            &sender,
            &exact_ownership,
            &mut services,
        ),
        Err(EffectTransportError::UnknownWork(unknown))
    );
    assert!(!executor.status().fail_closed);
    assert!(services.chunks.is_empty());

    let foreign_origin = fixture.context.roster[1].validator.clone();
    let swapped_ownership = payload_chunk_ingress_ownership(&chunk, foreign_origin);
    assert!(matches!(
        executor.accept_payload_chunk_with_ingress_ownership(
            unknown,
            chunk,
            &sender,
            &swapped_ownership,
            &mut services,
        ),
        Err(EffectTransportError::FailClosed(reason))
            if reason.contains("fair-ingress ownership")
    ));
    assert!(services.chunks.is_empty());
    assert!(executor.status().fail_closed);
}

#[test]
fn validation_rejection_enqueues_failure_without_success_receipt() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    executor
        .admit_ready_body_for_test(&fixture, &mut services)
        .expect("ready body");
    consume_effect(
        store_manifest_effect(tag(0), &fixture.manifest),
        &mut executor,
        &mut services,
    )
    .expect("store body");
    let store_id = services.store_tasks.last().expect("store task").id();
    execute_store_completion(&mut executor, &mut services, store_id, "store completion");
    services.validation_error = Some("invalid transaction".to_owned());
    consume_effect(
        validate_manifest_effect(tag(0), &fixture.manifest),
        &mut executor,
        &mut services,
    )
    .expect("queue validation");
    let validation_id = services
        .validation_tasks
        .last()
        .expect("validation task")
        .id();
    execute_validation_completion(
        &mut executor,
        &mut services,
        validation_id,
        "validation rejection is protocol input",
    );
    assert!(matches!(
        executor.runtime.completions.last(),
        Some(RuntimeCompletion::ValidationFailed(completion_tag, round, subject))
            if *completion_tag == tag(0)
                && *round == fixture.manifest.round
                && *subject == fixture.manifest.subject
    ));
    assert_eq!(services.rejected_validations, vec!["invalid transaction"]);
    assert!(!executor.status().fail_closed);
}

#[test]
fn proposal_reconstruction_rejects_noncanonical_manifest_without_fail_close() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let alternate_manifest = alternate_manifest(&fixture);

    consume_effect(
        fetch_body_effect(
            tag(0),
            fixture.manifest.round,
            fixture.manifest.subject,
            Some(alternate_manifest.clone()),
            Vec::new(),
            None,
        ),
        &mut executor,
        &mut services,
    )
    .expect("proposal starts body acquisition");
    let fetch_task = services.fetch_tasks[0].clone();

    assert_eq!(
        executor
            .complete_body_reconstruction(
                &fetch_task,
                alternate_manifest,
                fixture.body.clone(),
                &mut services,
            )
            .expect("noncanonical proposal data is a recoverable remote rejection"),
        CompletionDisposition::Rejected
    );
    assert!(executor.pending_fetches.is_empty());
    assert!(executor.ready_bodies.is_empty());
    assert!(executor.body_pipeline_owners.is_empty());
    assert!(executor.runtime.completions.is_empty());
    assert!(services.closed.is_empty());
    assert!(!executor.status().fail_closed);
}

#[test]
fn certified_response_is_bound_to_exact_request_and_consumed_once() {
    let (fixture, mut executor, mut services) = fixture_with_certified_fetch("certified fetch");
    let work_id = services.fetch_tasks[0].id();
    let request = services.fetch_tasks[0]
        .certified_request()
        .expect("signed request")
        .clone();
    let response = fixture.signed_response(HashOf::new(&request));
    let responder = fixture.context.roster[0].validator.clone();
    let ingress_ownership = certified_response_ingress_ownership(&response, responder.clone());
    assert_eq!(
        executor
            .accept_certified_body_response_with_ingress_ownership(
                response.clone(),
                &responder,
                &ingress_ownership,
                &mut services,
            )
            .expect("authenticated certified response"),
        CompletionDisposition::Accepted
    );
    assert_no_certified_fetch(&executor);
    assert_eq!(services.completed_certified_fetches, vec![work_id]);
    assert!(matches!(
        executor.accept_certified_body_response(response, &responder, &mut services,),
        Err(EffectTransportError::Authentication(
            V2TransportError::UnsolicitedResponse(_)
        ))
    ));
}

#[test]
fn certified_body_response_carrier_swap_fails_closed_before_fetch_mutation() {
    let (fixture, mut executor, mut services) = fixture_with_certified_fetch("certified fetch");
    let task = services.fetch_tasks[0].clone();
    let response = signed_certified_response(
        &fixture,
        &task,
        fixture.manifest.clone(),
        fixture.body.clone(),
        0,
    );
    let mut other = response.clone();
    other.body.push(0xFF);
    let responder = fixture.context.roster[0].validator.clone();
    let swapped_ownership = certified_response_ingress_ownership(&other, responder.clone());
    let pending_before = executor.pending_fetches.clone();
    let certified_before = executor.certified_work.clone();
    let outstanding_before = executor.outstanding_requests.hashes();

    assert!(matches!(
        executor.accept_certified_body_response_with_ingress_ownership(
            response,
            &responder,
            &swapped_ownership,
            &mut services,
        ),
        Err(EffectTransportError::FailClosed(reason))
            if reason.contains("fair-ingress ownership")
    ));
    assert_eq!(executor.pending_fetches, pending_before);
    assert_eq!(executor.certified_work, certified_before);
    assert_eq!(executor.outstanding_requests.hashes(), outstanding_before);
    assert!(services.completed_certified_fetches.is_empty());
    assert!(executor.status().fail_closed);
}

#[test]
fn certified_manifest_mismatch_is_recoverable_in_both_authority_orders() {
    for proposal_first in [true, false] {
        let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
        let prepare = fixture.qc(wire::GlobalPhase::Prepare);
        let sources = certified_sources(&fixture, &prepare);

        if proposal_first {
            consume_effect(
                ordinary_fetch_effect(tag(0), fixture.manifest.clone()),
                &mut executor,
                &mut services,
            )
            .expect("proposal starts body acquisition");
        }
        consume_effect(
            fetch_body_effect(
                tag(0),
                fixture.manifest.round,
                fixture.manifest.subject,
                proposal_first.then(|| fixture.manifest.clone()),
                sources.clone(),
                Some(prepare.clone()),
            ),
            &mut executor,
            &mut services,
        )
        .expect("certificate adds body authority");
        if !proposal_first {
            consume_effect(
                fetch_with_manifest_effect(
                    tag(0),
                    fixture.manifest.clone(),
                    sources,
                    Some(prepare),
                ),
                &mut executor,
                &mut services,
            )
            .expect("proposal adds manifest authority");
        }

        let work_id = services.fetch_tasks[0].id();
        let request = services
            .fetch_tasks
            .last()
            .and_then(BodyFetchTask::certified_request)
            .expect("signed certified request")
            .clone();
        let alternate_manifest = alternate_manifest(&fixture);
        assert_ne!(alternate_manifest, fixture.manifest);

        let mismatched = fixture.signed_response_with(HashOf::new(&request), alternate_manifest, 0);
        mismatched
            .validate_against(
                &fixture.context,
                &request,
                &fixture.context.roster[0].validator,
            )
            .expect("alternate manifest passes request-level authentication");
        assert!(matches!(
            executor.accept_certified_body_response(
                mismatched,
                &fixture.context.roster[0].validator,
                &mut services,
            ),
            Err(EffectTransportError::BodyMismatch(
                "certified response manifest differs from proposal authority"
            ))
        ));
        assert_eq!(executor.pending_fetches.len(), 1);
        assert_eq!(executor.certified_work.len(), 1);
        assert_eq!(executor.outstanding_requests.len(), 1);
        assert!(
            executor.outstanding_requests.response_claim_count() == 0,
            "authenticated junk cannot acquire the physical response occurrence"
        );
        assert!(services.completed_certified_fetches.is_empty());
        assert!(services.closed.is_empty());
        assert!(!executor.status().fail_closed);
        assert!(executor.runtime.completions.is_empty());

        let correct =
            fixture.signed_response_with(HashOf::new(&request), fixture.manifest.clone(), 1);
        assert_eq!(
            executor
                .accept_certified_body_response(
                    correct,
                    &fixture.context.roster[1].validator,
                    &mut services,
                )
                .expect("another frozen-roster archive supplies the authoritative manifest"),
            CompletionDisposition::Accepted
        );
        assert_no_certified_fetch(&executor);
        assert_eq!(services.completed_certified_fetches, vec![work_id]);
        assert_last_body_available(&executor, tag(0), &fixture.manifest);
    }
}

#[test]
fn certificate_first_response_rederives_manifest_before_proposal_authority() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let prepare = fixture.qc(wire::GlobalPhase::Prepare);
    let sources = certified_sources(&fixture, &prepare);
    consume_effect(
        fetch_body_effect(
            tag(0),
            fixture.manifest.round,
            fixture.manifest.subject,
            None,
            sources,
            Some(prepare),
        ),
        &mut executor,
        &mut services,
    )
    .expect("certificate starts acquisition before proposal authority");

    let work_id = services.fetch_tasks[0].id();
    let request = services.fetch_tasks[0]
        .certified_request()
        .expect("signed certified request")
        .clone();
    let alternate_manifest = alternate_manifest(&fixture);

    let mismatched = fixture.signed_response_with(HashOf::new(&request), alternate_manifest, 0);
    mismatched
        .validate_against(
            &fixture.context,
            &request,
            &fixture.context.roster[0].validator,
        )
        .expect("alternate manifest passes request-level authentication");
    assert!(matches!(
        executor.accept_certified_body_response(
            mismatched,
            &fixture.context.roster[0].validator,
            &mut services,
        ),
        Err(EffectTransportError::BodyMismatch(
            "certified response manifest is not canonical for its body"
        ))
    ));
    assert_eq!(executor.pending_fetches.len(), 1);
    assert_eq!(executor.certified_work.len(), 1);
    assert_eq!(executor.outstanding_requests.len(), 1);
    assert!(
        executor.outstanding_requests.response_claim_count() == 0,
        "a noncanonical response cannot pin the physical response occurrence"
    );
    assert!(services.completed_certified_fetches.is_empty());
    assert!(services.closed.is_empty());
    assert!(!executor.status().fail_closed);

    assert_eq!(
        executor
            .accept_certified_body_response(
                fixture.signed_response_with(HashOf::new(&request), fixture.manifest.clone(), 1,),
                &fixture.context.roster[1].validator,
                &mut services,
            )
            .expect("another frozen-roster archive supplies the canonical manifest"),
        CompletionDisposition::Accepted
    );
    assert_no_certified_fetch(&executor);
    assert_eq!(services.completed_certified_fetches, vec![work_id]);
}

#[test]
fn certified_response_retirement_failure_is_fail_closed_after_authentication() {
    let (fixture, mut executor, mut services) = fixture_with_certified_fetch("hybrid fetch");
    let request = services.fetch_tasks[0]
        .certified_request()
        .expect("signed request")
        .clone();
    let response = fixture.signed_response(HashOf::new(&request));
    let before = executor.body_ownership_projection();
    services.fail_on = Some("complete-certified-fetch");

    assert!(matches!(
        executor.accept_certified_body_response(
            response,
            &fixture.context.roster[0].validator,
            &mut services,
        ),
        Err(EffectTransportError::FailClosed(_))
    ));
    assert!(executor.status().fail_closed);
    let mut after = executor.body_ownership_projection();
    let retained = after
        .runtime_body_reservation
        .take()
        .expect("failed service transfer retains the exact runtime token");
    assert_eq!(retained.tag(), tag(0));
    assert_eq!(retained.manifest(), &fixture.manifest);
    assert_eq!(
        after, before,
        "no ownership other than the explicit retry token changes",
    );
    assert!(
        services.fail_on.is_none(),
        "failure injection was not consumed"
    );
    assert_eq!(services.closed.len(), 1);
}

#[test]
fn retryable_certified_fetch_transfer_retains_claim_token_and_exact_service_owner() {
    let (fixture, mut executor, mut services) = fixture_with_certified_fetch("hybrid fetch");
    let task = services.fetch_tasks[0].clone();
    let exact_response = signed_certified_response(
        &fixture,
        &task,
        fixture.manifest.clone(),
        fixture.body.clone(),
        0,
    );
    let exact_responder = fixture.context.roster[0].validator.clone();
    let service_owners_before = services.fetch_tasks.clone();
    let ownership_before = executor.body_ownership_projection();
    services.retry_certified_fetch_once = true;

    assert_eq!(
        executor.accept_certified_body_response(
            exact_response.clone(),
            &exact_responder,
            &mut services,
        ),
        Err(EffectTransportError::Backpressure),
        "only the typed retryable service disposition reopens the handoff",
    );
    assert_eq!(executor.outstanding_requests.response_claim_count(), 1);
    assert_eq!(executor.outstanding_requests.len(), 1);
    assert_eq!(executor.pending_fetches.len(), 1);
    assert_eq!(services.fetch_tasks, service_owners_before);
    assert!(services.completed_certified_fetches.is_empty());
    assert!(services.closed.is_empty());
    assert!(!executor.status().fail_closed);
    let ownership_after_retryable = executor.body_ownership_projection();
    let retained = ownership_after_retryable
        .runtime_body_reservation
        .as_ref()
        .expect("retryable service handoff retains the exact runtime token");
    assert_eq!(retained.tag(), tag(0));
    assert_eq!(retained.manifest(), &fixture.manifest);
    let mut without_token = ownership_after_retryable.clone();
    without_token.runtime_body_reservation = None;
    assert_eq!(
        without_token, ownership_before,
        "the typed retryable boundary changes only the explicit unpublished token",
    );

    let competing_response = signed_certified_response(
        &fixture,
        &task,
        fixture.manifest.clone(),
        fixture.body.clone(),
        1,
    );
    let competing_responder = fixture.context.roster[1].validator.clone();
    assert!(matches!(
        executor.accept_certified_body_response(
            competing_response,
            &competing_responder,
            &mut services,
        ),
        Err(EffectTransportError::Authentication(
            V2TransportError::ConflictingCertifiedBodyResponseClaim { .. }
        ))
    ));
    assert_eq!(
        executor.body_ownership_projection(),
        ownership_after_retryable,
        "a losing authenticated occurrence cannot transfer any exact owner",
    );
    assert_eq!(executor.outstanding_requests.response_claim_count(), 1);
    assert_eq!(services.fetch_tasks, service_owners_before);
    assert!(services.completed_certified_fetches.is_empty());
    assert!(!executor.status().fail_closed);

    assert_eq!(
        executor
            .accept_certified_body_response(exact_response, &exact_responder, &mut services,)
            .expect("the identical claimed response resumes the same handoff"),
        CompletionDisposition::Accepted,
    );
    assert_eq!(services.completed_certified_fetches, vec![task.id()]);
    assert_no_certified_fetch(&executor);
    assert_eq!(executor.outstanding_requests.response_claim_count(), 0);
    assert!(
        executor
            .body_ownership_projection()
            .runtime_body_reservation
            .is_none()
    );
    assert!(!executor.status().fail_closed);
}

#[test]
fn different_subject_decision_supersedes_protected_lock_and_frees_losing_capacity() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 4, 1 << 20, 2));
    let losing_lock = admit_distinct_certified_fetch(
        &fixture,
        &mut executor,
        &mut services,
        "fill the only pending-work slot with a losing fetch",
    );
    let losing_id = services.fetch_tasks[0].id();
    executor.protected_lock = Some(losing_lock);

    let commit = fixture.qc(wire::GlobalPhase::Commit);
    executor.runtime.decided_body = Some(durable_decision(&commit));
    let commit_certified_sources = certified_sources(&fixture, &commit);
    consume_effect(
        certified_fetch_effect(tag(0), commit_certified_sources, commit.clone()),
        &mut executor,
        &mut services,
    )
    .expect("Decision cleanup frees capacity before decided-body recovery");

    assert_eq!(
        executor.protected_decision,
        Some((
            commit.round,
            commit.proposal_round,
            commit.subject,
            commit.execution_commitment,
        ))
    );
    assert_eq!(
        executor.protected_lock,
        Some((commit.proposal_round, commit.subject))
    );
    assert_eq!(executor.pending_fetches.len(), 1);
    assert!(executor.pending_fetches.values().all(|pending| {
        pending.task.round == commit.round && pending.task.subject == commit.subject
    }));
    assert_eq!(services.cancelled_fetches, vec![losing_id]);
    assert_eq!(services.retired_all_outbound, 1);
    assert_eq!(services.retired_candidate_work, 1);
    assert_eq!(services.durable_serve_decision, Some(commit.subject));
    assert!(!services.decision_serve_reconciliation_pending);
    assert_executor_open(&executor, &services);
}

#[test]
fn decision_installed_by_same_runtime_step_retires_stale_terminal_effects() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let commit = fixture.qc(wire::GlobalPhase::Commit);
    executor.runtime.decision_on_next_step = Some(durable_decision(&commit));
    executor
        .runtime
        .steps
        .push_back(Ok(RuntimeStep::Advanced(vec![
            AdapterEffect::Broadcast(proposal(&fixture)),
            sign_effect(tag(0), SignRequest::Vote(vote(&fixture))),
        ])));
    services.fail_on = Some("broadcast");

    assert_eq!(
        executor
            .step(Instant::now(), &mut services)
            .expect("durable Decision retires stale in-flight effects"),
        EffectExecutorStep::Advanced { effects: 0 }
    );
    assert_eq!(services.fail_on, Some("broadcast"));
    assert!(services.broadcasts.is_empty());
    assert!(services.sign_tasks.is_empty());
    assert_eq!(services.retired_all_outbound, 1);
    assert_eq!(services.retired_candidate_work, 1);
    assert_eq!(services.durable_serve_decision, Some(commit.subject));
    assert!(!services.decision_serve_reconciliation_pending);
    assert_executor_open(&executor, &services);
}

#[test]
fn decision_installed_by_same_runtime_step_keeps_exact_commit_and_body_work() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let commit = fixture.qc(wire::GlobalPhase::Commit);
    let decision = durable_decision(&commit);
    let exact_commit_message = wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::QuorumCertificate(commit.clone()),
    );
    let (losing_subject, _) = distinct_body(&fixture);
    let mut losing_commit = commit.clone();
    losing_commit.subject = losing_subject;
    let losing_commit_message = wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::QuorumCertificate(losing_commit),
    );
    let certified_sources = certified_sources(&fixture, &commit);
    executor.runtime.decision_on_next_step = Some(decision);
    executor
        .runtime
        .steps
        .push_back(Ok(RuntimeStep::Advanced(vec![
            AdapterEffect::Broadcast(proposal(&fixture)),
            AdapterEffect::Broadcast(losing_commit_message),
            AdapterEffect::Broadcast(exact_commit_message.clone()),
            fetch_body_effect(tag(0), commit.round, losing_subject, None, Vec::new(), None),
            certified_fetch_effect(tag(0), certified_sources, commit.clone()),
            sign_effect(tag(0), SignRequest::Vote(vote(&fixture))),
        ])));

    assert_eq!(
        executor
            .step(Instant::now(), &mut services)
            .expect("dispatch only exact post-Decision effects"),
        EffectExecutorStep::Advanced { effects: 2 }
    );
    assert_eq!(services.broadcasts, vec![exact_commit_message]);
    assert!(services.sign_tasks.is_empty());
    assert_eq!(services.fetch_tasks.len(), 1);
    assert_eq!(services.fetch_tasks[0].round, commit.round);
    assert_eq!(services.fetch_tasks[0].subject, commit.subject);
    assert_eq!(services.retired_all_outbound, 1);
    assert_eq!(services.retired_candidate_work, 1);
    assert_executor_open(&executor, &services);
}

#[test]
fn failed_decision_cleanup_keeps_losing_owner_and_requires_restart() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    admit_distinct_certified_fetch(
        &fixture,
        &mut executor,
        &mut services,
        "admit losing body recovery",
    );
    let commit = fixture.qc(wire::GlobalPhase::Commit);
    let durable_decision = durable_decision(&commit);
    executor.runtime.decided_body = Some(durable_decision);
    let before = executor.body_ownership_projection();
    services.fail_on = Some("cancel-fetch");

    assert!(matches!(
        executor.consume_effects(Vec::new(), &mut services),
        Err(EffectExecutorError::Service(reason)) if reason.contains("cancel-fetch failed")
    ));
    assert_eq!(executor.body_ownership_projection(), before);
    assert_eq!(executor.runtime.decided_body, Some(durable_decision));
    assert_eq!(executor.protected_decision, None);
    assert!(executor.output_guard.restart_required());
    assert!(executor.status().fail_closed);
    assert_eq!(services.closed.len(), 1);
    assert!(matches!(
        executor.consume_effects(Vec::new(), &mut services),
        Err(EffectExecutorError::FailClosed(_))
    ));
    assert_eq!(executor.body_ownership_projection(), before);
    assert_eq!(services.closed.len(), 1);
}

#[test]
fn decision_cleanup_fetch_failure_preserves_exact_local_pipeline_consumer() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    executor
        .admit_local_proposal(
            tag(0),
            fixture.manifest.clone(),
            fixture.body.clone(),
            &mut services,
        )
        .expect("start exact decided local store");
    admit_distinct_certified_fetch(
        &fixture,
        &mut executor,
        &mut services,
        "admit losing certified recovery beside decided local work",
    );
    let commit = fixture.qc(wire::GlobalPhase::Commit);
    executor.runtime.decided_body = Some(durable_decision(&commit));
    let before = executor.body_ownership_projection();
    services.fail_on = Some("cancel-fetch");

    assert!(matches!(
        executor.consume_effects(Vec::new(), &mut services),
        Err(EffectExecutorError::Service(reason)) if reason.contains("cancel-fetch failed")
    ));
    assert_eq!(executor.body_ownership_projection(), before);
    assert_eq!(executor.pending_stores.len(), 1);
    assert!(matches!(
        executor
            .pending_stores
            .values()
            .next()
            .and_then(|pending| pending.consumer.as_ref()),
        Some(StoreConsumer::LocalProposal { .. })
    ));
    assert!(executor.output_guard.restart_required());
    assert_eq!(services.closed.len(), 1);
}

#[test]
fn decision_cleanup_rejects_inconsistent_certified_request_before_mutation() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    admit_distinct_certified_fetch(
        &fixture,
        &mut executor,
        &mut services,
        "admit losing certified recovery",
    );
    let request_hash = *executor
        .certified_work
        .keys()
        .next()
        .expect("certified request index");
    assert!(executor.outstanding_requests.cancel(request_hash));
    let commit = fixture.qc(wire::GlobalPhase::Commit);
    let durable_decision = durable_decision(&commit);
    executor.runtime.decided_body = Some(durable_decision);
    let before = executor.body_ownership_projection();

    assert!(matches!(
        executor.consume_effects(Vec::new(), &mut services),
        Err(EffectExecutorError::Contract(_))
    ));
    assert_eq!(executor.body_ownership_projection(), before);
    assert_eq!(executor.runtime.decided_body, Some(durable_decision));
    assert_eq!(executor.protected_decision, None);
    assert!(services.cancelled_fetches.is_empty());
    assert_eq!(services.retired_all_outbound, 0);
    assert_eq!(services.retired_candidate_work, 0);
    assert!(executor.output_guard.restart_required());
    assert_eq!(services.closed.len(), 1);
}

#[test]
fn decision_preserves_current_tag_local_proposal_for_direct_apply() {
    let (fixture, mut executor, mut services) = fixture_with_completed_local_proposal(
        EffectQueueConfig::default(),
        "start exact local proposal",
    );
    assert!(matches!(
        executor.runtime.completions.as_slice(),
        [RuntimeCompletion::LocalProposal(_, manifest, ..)]
            if manifest == &fixture.manifest
    ));

    let commit = fixture.qc(wire::GlobalPhase::Commit);
    executor.runtime.decided_body = Some(durable_decision(&commit));
    let certified_sources = certified_sources(&fixture, &commit);
    consume_effect(
        certified_fetch_effect(tag(0), certified_sources, commit),
        &mut executor,
        &mut services,
    )
    .expect("preserve the exact local completion across Decision cleanup");

    assert!(matches!(
        executor.runtime.completions.as_slice(),
        [RuntimeCompletion::LocalProposal(completion_tag, manifest, ..)]
            if *completion_tag == tag(0) && manifest == &fixture.manifest
    ));
    assert_eq!(executor.body_pipeline_owners.len(), 1);
    assert!(services.fetch_tasks.is_empty());
    assert_eq!(services.retired_all_outbound, 1);
    assert_eq!(services.retired_candidate_work, 1);

    executor
        .consume_effects(Vec::new(), &mut services)
        .expect("Decision reconciliation is idempotent");
    assert_eq!(services.retired_all_outbound, 1);
    assert_eq!(services.retired_candidate_work, 1);
    assert!(!executor.status().fail_closed);
}

#[test]
fn decision_commitment_mismatch_fails_closed_before_apply() {
    let (fixture, mut executor, mut services) = fixture_with_completed_local_proposal(
        EffectQueueConfig::default(),
        "start exact local proposal",
    );
    let conflicting_commitment = wire::ExecutionCommitment::without_topups_or_merge_carrier(
        Hash::new(b"Decision conflict parent state"),
        Hash::new(b"Decision conflict post state"),
        Hash::new(b"Decision conflict ordinary writes"),
        1,
        Hash::new(b"Decision conflict executed block"),
    );
    assert_ne!(conflicting_commitment, fixture_execution_commitment());
    executor.runtime.decided_body = Some((
        fixture.manifest.round,
        fixture.manifest.round,
        fixture.manifest.subject,
        conflicting_commitment,
    ));

    assert!(matches!(
        executor.consume_effects(Vec::new(), &mut services),
        Err(EffectExecutorError::Runtime(reason))
            if reason.contains("conflicts with the durable Decision")
    ));
    assert!(executor.status().fail_closed);
    assert!(services.apply_tasks.is_empty());
    assert!(services.fetch_tasks.is_empty());
    assert!(matches!(
        executor.runtime.completions.as_slice(),
        [RuntimeCompletion::LocalProposal(completion_tag, manifest, ..)]
            if *completion_tag == tag(0) && manifest == &fixture.manifest
    ));
}

#[test]
fn reconciled_decision_rejects_same_round_subject_commitment_drift() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let first = (
        fixture.manifest.round,
        fixture.manifest.round,
        fixture.manifest.subject,
        fixture_execution_commitment(),
    );
    executor.runtime.decided_body = Some(first);
    executor
        .consume_effects(Vec::new(), &mut services)
        .expect("install the first full durable Decision identity");
    assert_eq!(executor.protected_decision, Some(first));
    let retired_outbound = services.retired_all_outbound;
    let retired_candidate = services.retired_candidate_work;

    let drifted_commitment = wire::ExecutionCommitment::without_topups_or_merge_carrier(
        Hash::new(b"drifted Decision parent state"),
        Hash::new(b"drifted Decision post state"),
        Hash::new(b"drifted Decision ordinary writes"),
        1,
        Hash::new(b"drifted Decision executed block"),
    );
    assert_ne!(drifted_commitment, first.3);
    executor.runtime.decided_body = Some((first.0, first.1, first.2, drifted_commitment));

    assert!(matches!(
        executor.consume_effects(Vec::new(), &mut services),
        Err(EffectExecutorError::Contract(reason))
            if reason.contains("two different durable Decision identities")
    ));
    assert_eq!(executor.protected_decision, Some(first));
    assert_eq!(services.retired_all_outbound, retired_outbound);
    assert_eq!(services.retired_candidate_work, retired_candidate);
    assert!(executor.output_guard.restart_required());
    assert!(executor.status().fail_closed);
    assert_eq!(services.closed.len(), 1);
}

#[test]
fn stale_generation_local_completion_uses_durable_recovery() {
    let (fixture, mut executor, mut services) = fixture_with_completed_local_proposal(
        EffectQueueConfig::default(),
        "start old-generation local proposal",
    );
    let current_tag = EventTag::new(1, 1, Generation::new(8));
    executor.runtime.round_tag = Some(current_tag);
    let commit = fixture.qc(wire::GlobalPhase::Commit);
    executor.runtime.decided_body = Some(durable_decision(&commit));
    let certified_sources = certified_sources(&fixture, &commit);

    consume_effect(
        certified_fetch_effect(current_tag, certified_sources, commit),
        &mut executor,
        &mut services,
    )
    .expect("stale completion falls back to durable body reconstruction");

    assert_only_body_available(&executor, current_tag, &fixture.manifest);
    assert!(services.apply_tasks.is_empty());
    assert!(services.fetch_tasks.is_empty());
    assert_eq!(executor.body_pipeline_owners.len(), 1);
    assert!(!executor.status().fail_closed);
}

#[test]
fn decision_rebinds_exact_local_validation_to_reducer_progress() {
    let (fixture, mut executor, mut services, validation_id) = fixture_with_validation(
        "start exact local proposal",
        "advance exact local proposal to validation",
    );
    assert!(matches!(
        &executor.pending_validations[&validation_id].consumer,
        Some(ValidationConsumer::LocalProposal { .. })
    ));

    let commit = fixture.qc(wire::GlobalPhase::Commit);
    executor.runtime.decided_body = Some(durable_decision(&commit));
    let certified_sources = certified_sources(&fixture, &commit);
    consume_effect(
        certified_fetch_effect(tag(0), certified_sources, commit),
        &mut executor,
        &mut services,
    )
    .expect("Decision detaches the exact local validation consumer");
    assert!(
        executor.pending_validations[&validation_id]
            .consumer
            .is_none()
    );
    assert!(matches!(
        executor.runtime.completions.as_slice(),
        [RuntimeCompletion::BodyAvailable(_, manifest)] if manifest == &fixture.manifest
    ));

    executor.runtime.completions.clear();
    consume_effect(
        store_manifest_effect(tag(0), &fixture.manifest),
        &mut executor,
        &mut services,
    )
    .expect("decided reducer adopts the exact durable body");
    executor.runtime.completions.clear();
    consume_effect(
        validate_manifest_effect(tag(0), &fixture.manifest),
        &mut executor,
        &mut services,
    )
    .expect("decided reducer reattaches exact validation work");
    assert!(matches!(
        &executor.pending_validations[&validation_id].consumer,
        Some(ValidationConsumer::Reducer { tag: consumer, .. }) if *consumer == tag(0)
    ));
    assert_eq!(
        services.validation_tasks.last().map(BodyValidationTask::id),
        Some(validation_id)
    );
    assert!(!executor.status().fail_closed);
}

#[test]
fn apply_requires_validated_body_and_typed_exact_kura_completion() {
    let (fixture, mut executor, mut services) =
        fixture_with_completed_local_proposal(EffectQueueConfig::default(), "local proposal");
    assert!(matches!(
        executor.runtime.completions.last(),
        Some(RuntimeCompletion::LocalProposal(completion_tag, manifest, durable, validated))
            if *completion_tag == tag(0)
                && manifest == &fixture.manifest
                && durable.subject() == fixture.manifest.subject
                && validated.durable() == durable
    ));
    let commit = fixture.qc(wire::GlobalPhase::Commit);
    consume_effect(
        apply_effect(tag(0), fixture.manifest.subject, commit.clone()),
        &mut executor,
        &mut services,
    )
    .expect("begin application");
    let task = &services.apply_tasks[0];
    assert_eq!(task.tag(), tag(0));
    assert_eq!(task.subject(), fixture.manifest.subject);
    assert_eq!(task.certificate(), &commit);
    assert_eq!(
        task.validated_receipt().durable().subject(),
        fixture.manifest.subject
    );
    let work_id = task.id();
    let artifact = wire::finality::V2FinalityArtifact::new(
        fixture.context.clone(),
        fixture.manifest.subject,
        commit,
        vec![vec![0x5C]; fixture.context.roster.len()],
    );
    let receipt = KuraV2CommitReceipt::for_test(&artifact);
    assert_eq!(
        executor
            .complete_application(
                DurableApplyCompletion::new(work_id, receipt, artifact.clone()),
                &mut services,
            )
            .expect("durable application"),
        CompletionDisposition::Accepted
    );
    assert!(matches!(
        executor.runtime.completions.last(),
        Some(RuntimeCompletion::Application(completion_tag, subject))
            if *completion_tag == tag(0) && *subject == fixture.manifest.subject
    ));
    assert_eq!(
        executor.durable_finality().expect("durable finality").1,
        &artifact
    );
}

#[test]
fn reproposal_commit_qc_applies_the_exact_unchanged_body() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let mut commit = fixture.qc(wire::GlobalPhase::Commit);
    commit.round.view = fixture
        .manifest
        .round
        .view
        .checked_add(2)
        .expect("fixture reproposal view increment");
    commit.proposal_round = commit.round;
    let reproposal_manifest = wire::PayloadManifest::derive(
        &fixture.context,
        commit.round,
        fixture.manifest.subject,
        u64::try_from(fixture.body.len()).expect("fixture body length"),
        std::slice::from_ref(&fixture.body),
    )
    .expect("derive exact same-body reproposal manifest");
    assert!(executor.protected_lock.is_none());
    executor.runtime.decided_body = Some(durable_decision(&commit));
    let certified_sources = certified_sources(&fixture, &commit);
    consume_effect(
        fetch_body_effect(
            tag(0),
            commit.proposal_round,
            fixture.manifest.subject,
            None,
            certified_sources,
            Some(commit.clone()),
        ),
        &mut executor,
        &mut services,
    )
    .expect("lockless follower fetches the authenticated reproposal body");
    let fetch = services
        .fetch_tasks
        .last()
        .expect("certified fetch task")
        .clone();
    assert_eq!(fetch.round, commit.proposal_round);
    executor
        .complete_body_reconstruction(
            &fetch,
            reproposal_manifest,
            fixture.body.clone(),
            &mut services,
        )
        .expect("reproposal body arrives");
    consume_effect(
        store_body_effect(tag(0), commit.proposal_round, commit.subject),
        &mut executor,
        &mut services,
    )
    .expect("store the authenticated reproposal body");
    let store_id = services.store_tasks.last().expect("store task").id();
    execute_store_completion(
        &mut executor,
        &mut services,
        store_id,
        "durable reproposal body",
    );
    consume_effect(
        validate_body_effect(tag(0), commit.proposal_round, commit.subject),
        &mut executor,
        &mut services,
    )
    .expect("validate the authenticated reproposal body");
    let validation_id = services
        .validation_tasks
        .last()
        .expect("validation task")
        .id();
    execute_validation_completion(
        &mut executor,
        &mut services,
        validation_id,
        "reproposal validation completes",
    );
    consume_effect(
        apply_effect(tag(0), commit.subject, commit.clone()),
        &mut executor,
        &mut services,
    )
    .expect("reproposal CommitQC applies after its exact body arrives");

    let task = services.apply_tasks.last().expect("application task");
    assert_eq!(task.tag(), tag(0));
    assert_eq!(task.authorized_owner_tag(), tag(0));
    assert_eq!(task.certificate(), &commit);
    assert_eq!(
        task.validated_receipt().durable().round(),
        commit.proposal_round
    );
    assert_eq!(task.validated_receipt().durable().round(), commit.round);
    assert!(!executor.status().fail_closed);
}

#[test]
fn apply_accepts_decided_old_view_but_rejects_wrong_height_tag() {
    let (fixture, mut executor, mut services) =
        fixture_with_completed_local_proposal(EffectQueueConfig::default(), "local proposal");

    let commit = fixture.qc(wire::GlobalPhase::Commit);
    assert!(matches!(
        executor.begin_apply(
            EventTag::new(2, 3, Generation::new(7)),
            fixture.manifest.subject,
            commit.clone(),
            RuntimeEffectOwnership::fresh_for_test(tag(3), 30),
            &mut services,
        ),
        Err(EffectExecutorError::Contract(_))
    ));
    assert!(executor.pending_applications.is_empty());
    assert!(services.apply_tasks.is_empty());

    executor.runtime.round_tag = Some(tag(3));
    assert!(matches!(
        executor.begin_apply(
            tag(2),
            fixture.manifest.subject,
            commit.clone(),
            RuntimeEffectOwnership::fresh_for_test(tag(2), 31),
            &mut services,
        ),
        Err(EffectExecutorError::Contract(_))
    ));
    executor
        .begin_apply(
            tag(3),
            fixture.manifest.subject,
            commit.clone(),
            RuntimeEffectOwnership::fresh_for_test(tag(3), 32),
            &mut services,
        )
        .expect("a delayed decided CommitQC remains actionable");
    assert_eq!(executor.pending_applications.len(), 1);
    assert_eq!(services.apply_tasks.len(), 1);
    assert_eq!(services.apply_tasks[0].tag(), tag(3));
    assert_eq!(services.apply_tasks[0].authorized_owner_tag(), tag(3));
    assert_eq!(services.apply_tasks[0].certificate(), &commit);
}

#[test]
fn apply_rejects_matching_commit_qc_from_foreign_context_without_scheduling_work() {
    let (fixture, mut executor, mut services) =
        fixture_with_completed_local_proposal(EffectQueueConfig::default(), "local proposal");

    let mut foreign_context = fixture.context.clone();
    foreign_context.chain_id = "foreign-v2-effect-executor-test".into();
    let mut foreign_commit = fixture.qc(wire::GlobalPhase::Commit);
    foreign_commit.round.context_id = foreign_context.id();
    foreign_commit.proposal_round.context_id = foreign_context.id();
    assert_eq!(foreign_commit.round.height, fixture.manifest.round.height);
    assert_eq!(foreign_commit.round.view, fixture.manifest.round.view);
    assert_eq!(foreign_commit.subject, fixture.manifest.subject);
    assert!(
        foreign_commit.validate(&foreign_context).is_ok(),
        "the adversarial certificate must be internally valid for its foreign context"
    );

    assert!(matches!(
        executor.begin_apply(
            tag(0),
            fixture.manifest.subject,
            foreign_commit,
            RuntimeEffectOwnership::fresh_for_test(tag(0), 33),
            &mut services,
        ),
        Err(EffectExecutorError::Contract(reason))
            if reason.contains("frozen height's exact CommitQC")
    ));
    assert!(executor.pending_applications.is_empty());
    assert!(services.apply_tasks.is_empty());
}

#[test]
fn pending_kura_tip_requires_exact_decision_body_and_validation_replay() {
    let fixture = Fixture::new();
    let directory = TempDir::new().expect("body-store directory");
    let mut store = V2BodyStore::open_with_policy(
        directory.path(),
        fixture.context.clone(),
        BlockSignaturePolicy::GenesisAuthority(fixture.validator_keys[0].public_key().clone()),
    )
    .expect("open body store");
    let durable = store
        .store(fixture.manifest.clone(), fixture.body.clone())
        .expect("persist exact body");
    let validated = store
        .validate(&durable, |_| {
            Ok::<_, &'static str>(
                ValidatedBodyReceipt::for_test(durable.clone()).execution_commitment(),
            )
        })
        .expect("persist validation marker");
    drop(store);
    let reopened = V2BodyStore::open_with_policy(
        directory.path(),
        fixture.context.clone(),
        BlockSignaturePolicy::GenesisAuthority(fixture.validator_keys[0].public_key().clone()),
    )
    .expect("reopen exact body store");
    let recovered = reopened.recovery_catalog().expect("recovery catalog");
    let validations = reopened.validated_recovery_catalog();
    assert_eq!(
        validations
            .get(&(fixture.manifest.round, fixture.manifest.subject))
            .map(ValidatedBodyReceipt::durable),
        Some(&durable)
    );
    let expected = PendingKuraApply::for_test(
        fixture.context.id(),
        fixture.context.height,
        fixture.block.hash(),
    );
    let decision = Some((
        fixture.manifest.round,
        fixture.manifest.round,
        fixture.manifest.subject,
        validated.execution_commitment(),
    ));
    let mut certificate = fixture.qc(wire::GlobalPhase::Commit);
    certificate.execution_commitment = validated.execution_commitment();

    let (authenticated_genesis_context, evidence) = verify_pending_kura_apply_parts(
        &fixture.context,
        decision,
        &recovered,
        &validations,
        expected,
        tag(0),
        tag(0),
        certificate.clone(),
        Some(&fixture.manifest),
    )
    .expect("exact replay binding");
    let authenticated_genesis_context = authenticated_genesis_context
        .expect("height-one replay mints a genesis projection capability");
    assert_eq!(
        authenticated_genesis_context.hash(),
        fixture.context.nexus_amx_context_hash
    );
    assert_eq!(evidence.expected(), expected);
    assert_eq!(evidence.expected().state_height(), 0);
    assert_eq!(evidence.frozen_context_id(), fixture.context.id());
    assert_eq!(evidence.frozen_height(), fixture.context.height);
    assert_eq!(evidence.replay_tag(), tag(0));
    assert_eq!(evidence.owner_tag(), tag(0));
    assert_eq!(evidence.replay_generation(), tag(0).generation().get());
    assert_eq!(evidence.commit_qc(), &certificate);
    assert_eq!(evidence.commit_round(), certificate.round);
    assert_eq!(evidence.commit_phase(), wire::GlobalPhase::Commit);
    assert_eq!(evidence.commit_subject(), certificate.subject);
    assert_eq!(
        evidence.execution_commitment(),
        certificate.execution_commitment
    );
    assert_eq!(evidence.commit_signers(), certificate.signers.as_slice());
    assert_eq!(
        evidence.commit_aggregate_signature(),
        certificate.aggregate_signature.as_slice()
    );
    assert_eq!(evidence.manifest(), &fixture.manifest);
    assert_eq!(evidence.manifest_hash(), HashOf::new(&fixture.manifest));
    assert_eq!(evidence.durable_receipt(), &durable);
    assert_eq!(
        evidence.durable_receipt().frame_hash(),
        durable.frame_hash()
    );
    assert_eq!(evidence.validated_receipt(), &validated);
    assert_eq!(
        evidence.stage(),
        PendingKuraApplyRecoveryStage::CertifiedFetch
    );
    let (_, delayed_evidence) = verify_pending_kura_apply_parts(
        &fixture.context,
        decision,
        &recovered,
        &validations,
        expected,
        tag(3),
        tag(3),
        certificate.clone(),
        Some(&fixture.manifest),
    )
    .expect("historical CommitQC remains replayable by the current owner");
    assert_eq!(delayed_evidence.replay_tag(), tag(3));
    assert_eq!(delayed_evidence.owner_tag(), tag(3));

    let mut later_certificate = certificate.clone();
    later_certificate.round.view = fixture
        .manifest
        .round
        .view
        .checked_add(2)
        .expect("fixture reproposal view increment");
    later_certificate.proposal_round = later_certificate.round;
    let later_decision = Some((
        later_certificate.round,
        later_certificate.proposal_round,
        later_certificate.subject,
        later_certificate.execution_commitment,
    ));
    let alias_round = wire::ConsensusRound {
        view: fixture
            .manifest
            .round
            .view
            .checked_add(1)
            .expect("fixture alias view increment"),
        ..fixture.manifest.round
    };
    let alias_manifest = wire::PayloadManifest::derive(
        &fixture.context,
        alias_round,
        fixture.manifest.subject,
        u64::try_from(fixture.body.len()).expect("fixture body length"),
        std::slice::from_ref(&fixture.body),
    )
    .expect("derive redundant exact-body alias");
    let alias_durable = DurableBodyReceipt::for_test(
        fixture.context.id(),
        alias_round,
        fixture.manifest.subject,
        HashOf::new(&alias_manifest),
    );
    let alias_validated = ValidatedBodyReceipt::for_test_with_commitment(
        alias_durable.clone(),
        validated.execution_commitment(),
    );
    let later_manifest = wire::PayloadManifest::derive(
        &fixture.context,
        later_certificate.round,
        fixture.manifest.subject,
        u64::try_from(fixture.body.len()).expect("fixture body length"),
        std::slice::from_ref(&fixture.body),
    )
    .expect("derive exact same-body reproposal manifest");
    let later_durable = DurableBodyReceipt::for_test(
        fixture.context.id(),
        later_certificate.round,
        fixture.manifest.subject,
        HashOf::new(&later_manifest),
    );
    let later_validated = ValidatedBodyReceipt::for_test_with_commitment(
        later_durable.clone(),
        validated.execution_commitment(),
    );
    let mut recovered_with_alias = recovered.clone();
    recovered_with_alias.insert(
        (alias_round, fixture.manifest.subject),
        (alias_manifest, alias_durable),
    );
    recovered_with_alias.insert(
        (later_certificate.round, fixture.manifest.subject),
        (later_manifest.clone(), later_durable),
    );
    let mut validations_with_alias = validations.clone();
    validations_with_alias.insert((alias_round, fixture.manifest.subject), alias_validated);
    validations_with_alias.insert(
        (later_certificate.round, fixture.manifest.subject),
        later_validated,
    );
    let (_, later_finality_evidence) = verify_pending_kura_apply_parts(
        &fixture.context,
        later_decision,
        &recovered_with_alias,
        &validations_with_alias,
        expected,
        tag(0),
        tag(0),
        later_certificate.clone(),
        Some(&later_manifest),
    )
    .expect("reproposal CommitQC selects its same-round body among exact aliases");
    assert_eq!(
        later_finality_evidence.durable_round(),
        later_certificate.round
    );
    assert_eq!(
        later_finality_evidence.commit_round(),
        later_certificate.round
    );
    assert!(later_finality_evidence.is_exact(&fixture.context));

    let mut conflicting_body = fixture.body.clone();
    let first_byte = conflicting_body
        .first_mut()
        .expect("fixture body is non-empty");
    *first_byte ^= 0xff;
    let conflicting_manifest = wire::PayloadManifest::derive(
        &fixture.context,
        alias_round,
        fixture.manifest.subject,
        u64::try_from(conflicting_body.len()).expect("fixture body length"),
        std::slice::from_ref(&conflicting_body),
    )
    .expect("derive conflicting same-subject alias");
    let conflicting_durable = DurableBodyReceipt::for_test(
        fixture.context.id(),
        alias_round,
        fixture.manifest.subject,
        HashOf::new(&conflicting_manifest),
    );
    let mut recovered_with_conflict = recovered_with_alias.clone();
    recovered_with_conflict.insert(
        (alias_round, fixture.manifest.subject),
        (conflicting_manifest, conflicting_durable),
    );
    assert!(matches!(
        verify_pending_kura_apply_parts(
            &fixture.context,
            later_decision,
            &recovered_with_conflict,
            &validations_with_alias,
            expected,
            tag(0),
            tag(0),
            later_certificate.clone(),
            Some(&later_manifest),
        ),
        Err(EffectExecutorError::PendingApplyRecoveryMismatch(reason))
            if reason.contains("aliases conflict")
    ));

    let later_sources = certified_sources(&fixture, &later_certificate);
    assert_eq!(
        later_finality_evidence
            .transition_for_effect(&fetch_body_effect(
                tag(0),
                later_certificate.round,
                fixture.manifest.subject,
                Some(later_manifest),
                later_sources,
                Some(later_certificate),
            ))
            .expect("same-round reproposal Fetch is authorized by its CommitQC"),
        PendingKuraApplyRecoveryStage::DurableStore
    );
    assert!(matches!(
        verify_pending_kura_apply_parts(
            &fixture.context,
            decision,
            &recovered,
            &validations,
            expected,
            tag(3),
            tag(2),
            certificate.clone(),
            Some(&fixture.manifest),
        ),
        Err(EffectExecutorError::PendingApplyRecoveryMismatch(reason))
            if reason.contains("frozen reducer incarnation")
    ));
    let mut altered_generation = evidence.clone();
    altered_generation.replay_generation = altered_generation
        .replay_generation
        .checked_add(1)
        .expect("fixture generation increment");
    assert!(!altered_generation.is_exact(&fixture.context));
    let mut altered_manifest = evidence.clone();
    altered_manifest.manifest.chunk_root = Hash::new(b"altered recovery manifest root");
    assert!(!altered_manifest.is_exact(&fixture.context));
    let mut altered_frame = evidence.clone();
    altered_frame.durable_receipt = DurableBodyReceipt::for_test(
        fixture.context.id(),
        fixture.manifest.round,
        fixture.manifest.subject,
        HashOf::new(&fixture.manifest),
    );
    assert_ne!(
        altered_frame.durable_receipt().frame_hash(),
        altered_frame.durable_frame_hash()
    );
    assert!(!altered_frame.is_exact(&fixture.context));

    let exact_apply_effect = apply_effect(tag(0), fixture.manifest.subject, certificate.clone());
    let certified_sources = certified_sources(&fixture, &certificate);
    let recovery_sequence = [
        fetch_body_effect(
            tag(0),
            fixture.manifest.round,
            fixture.manifest.subject,
            None,
            certified_sources,
            Some(certificate.clone()),
        ),
        store_manifest_effect(tag(0), &fixture.manifest),
        validate_manifest_effect(tag(0), &fixture.manifest),
        exact_apply_effect.clone(),
    ];
    let mut staged = evidence.clone();
    for effect in &recovery_sequence {
        staged.stage = staged
            .transition_for_effect(effect)
            .expect("exact recovery stage transition");
    }
    assert_eq!(
        staged.stage(),
        PendingKuraApplyRecoveryStage::ApplicationDispatched
    );

    let mut direct_apply_executor = fixture.executor(EffectQueueConfig::default());
    direct_apply_executor.validated_bodies = validations.clone();
    direct_apply_executor.pending_tip_recovery = Some(evidence.clone());
    let mut direct_apply_services = fixture.services();
    assert!(matches!(
        direct_apply_executor.consume_pending_tip_recovery_effects(
            vec![exact_apply_effect.clone()],
            &mut direct_apply_services,
        ),
        Err(EffectExecutorError::Contract(reason))
            if reason.contains("does not match its exact authenticated stage")
    ));

    let mut apply_stage = evidence.clone();
    apply_stage.stage = PendingKuraApplyRecoveryStage::Apply;
    assert_eq!(
        apply_stage
            .transition_for_effect(&exact_apply_effect)
            .expect("exact Apply advances the closed-ingress stage"),
        PendingKuraApplyRecoveryStage::ApplicationDispatched
    );
    let mut altered_signers = certificate.clone();
    altered_signers.signers.swap(0, 1);
    assert!(
        apply_stage
            .transition_for_effect(&apply_effect(
                tag(0),
                fixture.manifest.subject,
                altered_signers,
            ))
            .is_err(),
        "recovery must compare the complete canonical signer evidence"
    );
    let mut altered_signature = certificate.clone();
    altered_signature.aggregate_signature.push(0xA5);
    assert!(
        apply_stage
            .transition_for_effect(&apply_effect(
                tag(0),
                fixture.manifest.subject,
                altered_signature,
            ))
            .is_err(),
        "recovery must compare the complete aggregate-signature evidence"
    );

    for effects in [
        Vec::new(),
        vec![exact_apply_effect.clone(), exact_apply_effect.clone()],
    ] {
        let mut executor = fixture.executor(EffectQueueConfig::default());
        executor.validated_bodies = validations.clone();
        executor.pending_tip_recovery = Some(apply_stage.clone());
        let mut services = fixture.services();
        assert!(matches!(
            executor.consume_pending_tip_recovery_effects(effects, &mut services),
            Err(EffectExecutorError::Contract(reason))
                if reason.contains("must emit exactly one effect")
        ));
    }

    let mut wrong_context = fixture.context.clone();
    wrong_context.nexus_amx_context_hash = Hash::new(b"different frozen Nexus/AMX context");
    assert_ne!(
        wrong_context.id(),
        fixture.context.id(),
        "height-context identity must bind the Nexus/AMX projection"
    );
    assert!(matches!(
        verify_pending_kura_apply_parts(
            &wrong_context,
            decision,
            &recovered,
            &validations,
            expected,
            tag(0),
            tag(0),
            certificate.clone(),
            Some(&fixture.manifest),
        ),
        Err(EffectExecutorError::PendingApplyRecoveryMismatch(reason))
            if reason.contains("different frozen height context")
    ));
    assert!(matches!(
        verify_pending_kura_apply_parts(
            &fixture.context,
            None,
            &recovered,
            &validations,
            expected,
            tag(0),
            tag(0),
            certificate.clone(),
            Some(&fixture.manifest),
        ),
        Err(EffectExecutorError::PendingApplyRecoveryMismatch(reason))
            if reason.contains("no complete durable Decision")
    ));

    let wrong_tip = PendingKuraApply::for_test(
        fixture.context.id(),
        fixture.context.height,
        HashOf::from_untyped_unchecked(Hash::new(b"different Kura tip")),
    );
    assert!(matches!(
        verify_pending_kura_apply_parts(
            &fixture.context,
            decision,
            &recovered,
            &validations,
            wrong_tip,
            tag(0),
            tag(0),
            certificate.clone(),
            Some(&fixture.manifest),
        ),
        Err(EffectExecutorError::PendingApplyRecoveryMismatch(reason))
            if reason.contains("does not identify the canonical")
    ));

    assert!(matches!(
        verify_pending_kura_apply_parts(
            &fixture.context,
            decision,
            &recovered,
            &BTreeMap::new(),
            expected,
            tag(0),
            tag(0),
            certificate.clone(),
            Some(&fixture.manifest),
        ),
        Err(EffectExecutorError::PendingApplyRecoveryMismatch(reason))
            if reason.contains("no matching durable validation marker")
    ));

    let mismatched_execution_commitment = fixture_execution_commitment();
    assert_ne!(
        mismatched_execution_commitment,
        validated.execution_commitment(),
        "the adversarial Decision fixture must change the consensus-bound execution result"
    );
    let mut mismatched_certificate = certificate.clone();
    mismatched_certificate.execution_commitment = mismatched_execution_commitment;
    assert!(matches!(
        verify_pending_kura_apply_parts(
            &fixture.context,
            Some((
                fixture.manifest.round,
                fixture.manifest.round,
                fixture.manifest.subject,
                mismatched_execution_commitment,
            )),
            &recovered,
            &validations,
            expected,
            tag(0),
            tag(0),
            mismatched_certificate,
            Some(&fixture.manifest),
        ),
        Err(EffectExecutorError::PendingApplyRecoveryMismatch(reason))
            if reason.contains("Decision commitment differs")
    ));
    assert_eq!(validated.durable(), &durable);
}

#[test]
fn mismatched_kura_completion_fails_closed_before_application_ack() {
    let (fixture, mut executor, mut services) =
        fixture_with_completed_local_proposal(EffectQueueConfig::default(), "local proposal");
    let commit = fixture.qc(wire::GlobalPhase::Commit);
    consume_effect(
        apply_effect(tag(0), fixture.manifest.subject, commit.clone()),
        &mut executor,
        &mut services,
    )
    .expect("begin apply");
    let work_id = services.apply_tasks[0].id();
    let mut artifact = wire::finality::V2FinalityArtifact::new(
        fixture.context.clone(),
        fixture.manifest.subject,
        commit,
        vec![vec![0x5D]; fixture.context.roster.len()],
    );
    artifact.block_hash = HashOf::from_untyped_unchecked(Hash::new(b"wrong block"));
    let receipt = KuraV2CommitReceipt::for_test(&artifact);
    let completions_before = executor.runtime.completions.len();
    assert!(matches!(
        executor.complete_application(
            DurableApplyCompletion::new(work_id, receipt, artifact),
            &mut services,
        ),
        Err(EffectExecutorError::InvalidApplyCompletion)
    ));
    assert_eq!(executor.runtime.completions.len(), completions_before);
    assert!(executor.status().fail_closed);
}

#[test]
fn service_runtime_body_store_and_status_failures_close_executor() {
    let fixture = Fixture::new();

    let (mut service_executor, mut services) =
        fixture.executor_and_services(EffectQueueConfig::default());
    services.fail_on = Some("broadcast");
    let message = wire::ConsensusMessageV2 {
        protocol_version: wire::PROTOCOL_VERSION,
        payload: wire::ConsensusMessageV2Payload::Vote(wire::Vote {
            signature: vec![1],
            ..vote(&fixture)
        }),
    };
    assert!(matches!(
        consume_effect(
            AdapterEffect::Broadcast(message),
            &mut service_executor,
            &mut services,
        ),
        Err(EffectExecutorError::Service(_))
    ));
    assert!(service_executor.status().fail_closed);
    assert!(
        services.fail_on.is_none(),
        "failure injection was not consumed"
    );

    let (mut runtime_executor, mut runtime_services) =
        fixture.executor_and_services(EffectQueueConfig::default());
    runtime_executor
        .runtime
        .steps
        .push_back(Err("driver failed".to_owned()));
    assert!(matches!(
        runtime_executor.step(Instant::now(), &mut runtime_services),
        Err(EffectExecutorError::Runtime(_))
    ));

    let (mut body_executor, mut body_services) =
        fixture.executor_and_services(EffectQueueConfig::default());
    body_executor
        .admit_local_proposal(
            tag(0),
            fixture.manifest.clone(),
            fixture.body.clone(),
            &mut body_services,
        )
        .expect("queue asynchronous body store");
    let store_id = body_services.store_tasks[0].id();
    assert!(matches!(
        body_executor.body_service_failed(store_id, "fsync failed", &mut body_services,),
        Err(EffectExecutorError::BodyStore(_))
    ));

    let (mut status_executor, mut status_services) =
        fixture.executor_and_services(EffectQueueConfig::default());
    status_services.fail_on = Some("status");
    assert!(matches!(
        status_executor.consume_effects(Vec::new(), &mut status_services),
        Err(EffectExecutorError::Service(_))
    ));
    assert!(status_executor.status().fail_closed);
    assert!(
        status_services.fail_on.is_none(),
        "failure injection was not consumed"
    );
}

#[test]
fn proposal_fanout_retires_active_producer_only_after_service_acceptance() {
    let fixture = Fixture::new();
    let message = proposal(&fixture);

    let mut failed = fixture.executor(EffectQueueConfig::default());
    failed.runtime.active_view_producer_retained = true;
    let mut failed_services = fixture.services();
    failed_services.fail_on = Some("broadcast");
    assert!(matches!(
        consume_effect(
            AdapterEffect::Broadcast(message.clone()),
            &mut failed,
            &mut failed_services,
        ),
        Err(EffectExecutorError::Service(_))
    ));
    assert!(
        failed.runtime.active_view_producer_retained,
        "a rejected fanout must retain the exact producer fence"
    );
    assert!(failed.runtime.completed_proposal_fanouts.is_empty());
    assert!(failed_services.broadcasts.is_empty());

    let mut accepted = fixture.executor(EffectQueueConfig::default());
    accepted.runtime.active_view_producer_retained = true;
    let mut accepted_services = fixture.services();
    consume_effect(
        AdapterEffect::Broadcast(message.clone()),
        &mut accepted,
        &mut accepted_services,
    )
    .expect("guarded Proposal fanout accepts the exact source owner");
    assert!(!accepted.runtime.active_view_producer_retained);
    assert_eq!(accepted_services.broadcasts, vec![message]);
    let [(round, ownership)] = accepted.runtime.completed_proposal_fanouts.as_slice() else {
        panic!("one accepted Proposal fanout must retire one active producer")
    };
    assert_eq!(*round, fixture.manifest.round);
    assert_ne!(ownership.owner().lifecycle_ordinal(), 0);
}

fn leader_wire_runtime_terminal_fixture(
    fixture: &Fixture,
    scheduler_ordinal: u128,
) -> (TempDir, LeaderWireRuntimeTerminal) {
    let directory = TempDir::new().expect("temporary leader-wire terminal directory");
    let origin = fixture.context.roster[0].validator.clone();
    let phase = super::super::FairV2IngressLeaderWirePhase::PrepareVote;
    let token = super::super::FairV2IngressLeaderWireToken {
        identity: super::super::FairV2IngressLeaderWireIdentity {
            context_id: fixture.context.id(),
            height: fixture.context.height,
            view: fixture.manifest.round.view,
            subject_hash: Hash::new(b"effect-dispatch leader-wire subject"),
            manifest_hash: None,
            phase,
            semantic_origin: origin.clone(),
            canonical_wire_hash: Hash::new(b"effect-dispatch leader-wire bytes"),
        },
        slot: super::super::FairV2IngressLeaderWireSlot {
            semantic_origin: origin,
            phase,
            chunk_index: None,
        },
        admission_ordinal: 1,
        scheduler_ordinal,
        source_class: super::super::FairV2IngressLeaderWireSourceClass::Control,
    };
    let owner =
        [u8::try_from(scheduler_ordinal).expect("leader-wire fixture ordinal fits one byte"); 32];
    let capacity =
        super::super::serviced_candidate_store::LeaderWireLifecycleStoreGate::derived_capacity(
            fixture.context.roster.len(),
            fixture.context.da_layout.max_chunk_count,
        )
        .expect("finite leader-wire effect fixture capacity");
    let recovery_authority =
        super::super::serviced_candidate_store::LeaderWireRecoveryAuthority::from_replayed_adapter(
            fixture.context.id(),
            fixture.context.height,
            owner,
            fixture.manifest.round.view,
            false,
        );
    let (gate, _) = super::super::serviced_candidate_store::LeaderWireLifecycleStoreGate::open(
        &directory.path().join("effect-dispatch.wal"),
        fixture.context.id(),
        fixture.context.height,
        owner,
        fixture
            .context
            .roster
            .iter()
            .map(|entry| entry.validator.clone())
            .collect(),
        capacity,
        fixture.context.da_layout.max_chunk_count,
        recovery_authority,
        &[],
        &[],
    )
    .expect("open leader-wire effect fixture");
    gate.reserve(token.clone())
        .expect("reserve leader-wire effect owner");
    gate.mark_ingress(&token)
        .expect("transfer leader-wire effect owner to ingress");
    let runtime_owner = super::super::serviced_candidate_store::LeaderWireRuntimeOwner::new(
        token.identity_hash(),
        token.scheduler_ordinal(),
    )
    .expect("construct leader-wire effect runtime owner");
    let receipt = gate
        .mark_runtime(&token, runtime_owner)
        .expect("transfer leader-wire effect owner to runtime");
    (directory, LeaderWireRuntimeTerminal::Volatile(receipt))
}

fn retained_timeout_terminal_fixture(
    scheduler_ordinal: u128,
) -> (
    TempDir,
    LeaderWireRuntimeTerminal,
    V2EffectExecutor<FakeRuntime>,
    FakeServices,
) {
    let fixture = Fixture::new();
    let (directory, terminal) = leader_wire_runtime_terminal_fixture(&fixture, scheduler_ordinal);
    let (mut executor, mut services) =
        fixture.executor_and_services(EffectQueueConfig::new(1, 4, 1 << 20, 4));
    assert_eq!(
        executor
            .consume_effects(
                vec![timeout_sign(&fixture, 0), timeout_sign(&fixture, 0)],
                &mut services,
            )
            .expect("retain the second timeout-sign effect at pending-work capacity"),
        1
    );
    assert!(executor.retained_effect_batch.is_some());
    let commit = fixture.qc(wire::GlobalPhase::Commit);
    executor.runtime.decided_body = Some(durable_decision(&commit));
    executor.runtime.leader_wire_terminal_after_decision = Some(terminal.clone());
    (directory, terminal, executor, services)
}

fn assert_decision_terminal_transferred(
    executor: &V2EffectExecutor<FakeRuntime>,
    services: &FakeServices,
    terminal: &LeaderWireRuntimeTerminal,
) {
    assert_eq!(
        services.leader_wire_terminals.as_slice(),
        std::slice::from_ref(terminal)
    );
    assert!(
        executor
            .runtime
            .leader_wire_terminal_after_decision
            .is_none()
    );
    assert!(executor.runtime.leader_wire_terminal_batches.is_empty());
}

#[test]
fn effect_dispatch_consumes_leader_wire_terminal_created_while_batch_drains() {
    let fixture = Fixture::new();
    let (_directory, terminal) = leader_wire_runtime_terminal_fixture(&fixture, 97);
    let mut executor = fixture.executor(EffectQueueConfig::default());
    executor
        .runtime
        .leader_wire_terminal_batches
        .push_back(Vec::new());
    executor
        .runtime
        .leader_wire_terminal_batches
        .push_back(vec![terminal.clone()]);
    let mut services = fixture.services();
    assert_eq!(
        consume_effect(
            equivocation_effect(
                fixture.context.roster[1].validator.clone(),
                fixture.manifest.round,
                EquivocationKind::Vote,
            ),
            &mut executor,
            &mut services,
        )
        .expect("dispatch batch and consume its late terminal"),
        1
    );
    assert_eq!(services.leader_wire_terminals, vec![terminal]);
    assert!(executor.runtime.leader_wire_terminal_batches.is_empty());
    assert_eq!(
        executor
            .step(Instant::now(), &mut services)
            .expect("a consumed terminal cannot fail-close the next scheduler turn"),
        EffectExecutorStep::Idle
    );
}

#[test]
fn lock_reconciliation_consumes_retirement_terminal_before_the_next_turn() {
    let fixture = Fixture::new();
    let (_directory, terminal) = leader_wire_runtime_terminal_fixture(&fixture, 96);
    let mut executor = fixture.executor(EffectQueueConfig::default());
    executor.runtime.leader_wire_terminal_after_lock = Some(terminal.clone());
    let mut services = fixture.services();

    executor
        .reconcile_locked_body_for_recovery(
            tag(fixture.manifest.round.view),
            (fixture.manifest.round, fixture.manifest.subject),
            &mut services,
        )
        .expect("lock retirement transfers its terminal in the same synchronous call");

    assert_eq!(services.leader_wire_terminals, vec![terminal]);
    assert!(executor.runtime.leader_wire_terminal_after_lock.is_none());
    assert!(executor.runtime.leader_wire_terminal_batches.is_empty());
    assert_eq!(
        executor
            .step(Instant::now(), &mut services)
            .expect("the next scheduler turn cannot overtake a lock-retirement terminal"),
        EffectExecutorStep::Idle
    );
}

#[test]
fn leader_wire_terminal_batch_attempts_every_owner_after_one_transfer_fails() {
    let fixture = Fixture::new();
    let (_first_directory, first) = leader_wire_runtime_terminal_fixture(&fixture, 95);
    let (_second_directory, second) = leader_wire_runtime_terminal_fixture(&fixture, 96);
    let mut executor = fixture.executor(EffectQueueConfig::default());
    executor
        .runtime
        .leader_wire_terminal_batches
        .push_back(vec![first, second.clone()]);
    let mut services = fixture.services();
    services.fail_on = Some("leader-wire-terminal");

    assert!(
        executor.consume_effects(Vec::new(), &mut services).is_err(),
        "the first injected terminal-transfer failure must fail closed"
    );
    assert_eq!(
        services.leader_wire_terminals,
        vec![second],
        "a failed first transfer cannot drop later independent runtime owners"
    );
    assert!(executor.runtime.leader_wire_terminal_batches.is_empty());
    assert!(executor.status().fail_closed);
}

#[test]
fn retained_live_retry_consumes_decision_retirement_terminal_same_cycle() {
    let (_directory, terminal, mut executor, mut services) = retained_timeout_terminal_fixture(98);

    assert_eq!(
        executor
            .step(Instant::now(), &mut services)
            .expect("Decision retires the retained suffix and transfers its runtime terminal"),
        EffectExecutorStep::Idle
    );
    assert_decision_terminal_transferred(&executor, &services, &terminal);
    assert!(executor.retained_effect_batch.is_none());
    assert!(executor.pending_signatures.is_empty());
    assert!(!executor.status().fail_closed);
}

#[test]
fn retained_drain_failure_transfers_decision_terminal_before_fail_close() {
    let (_directory, terminal, mut executor, mut services) = retained_timeout_terminal_fixture(100);
    services.fail_on = Some("cancel-sign");

    assert!(
        executor.step(Instant::now(), &mut services).is_err(),
        "the injected retained-suffix cancellation failure must fail closed"
    );
    assert_decision_terminal_transferred(&executor, &services, &terminal);
    assert!(executor.status().fail_closed);
}

#[test]
fn retained_recovery_retry_consumes_decision_retirement_terminal_same_cycle() {
    let fixture = Fixture::new();
    let (_directory, terminal) = leader_wire_runtime_terminal_fixture(&fixture, 99);
    let (mut executor, mut services) =
        fixture.executor_and_services(EffectQueueConfig::new(1, 4, 1 << 20, 4));
    let fetch = ordinary_fetch_effect(tag(0), fixture.manifest.clone());
    assert_eq!(
        executor
            .consume_effects(vec![timeout_sign(&fixture, 0), fetch], &mut services)
            .expect("retain the exact recovery fetch at pending-work capacity"),
        1
    );
    assert!(executor.retained_effect_batch.is_some());

    let durable = DurableBodyReceipt::for_test(
        fixture.context.id(),
        fixture.manifest.round,
        fixture.manifest.subject,
        HashOf::new(&fixture.manifest),
    );
    executor.recovered_bodies.insert(
        (fixture.manifest.round, fixture.manifest.subject),
        (fixture.manifest.clone(), durable),
    );
    let commit = fixture.qc(wire::GlobalPhase::Commit);
    executor.runtime.decided_body = Some(durable_decision(&commit));
    executor.runtime.leader_wire_terminal_after_decision = Some(terminal.clone());

    assert_eq!(
        executor
            .step_pending_tip_recovery(Instant::now(), &mut services)
            .expect("recovery retry consumes the Decision retirement terminal"),
        EffectExecutorStep::Advanced { effects: 1 }
    );
    assert_decision_terminal_transferred(&executor, &services, &terminal);
    assert!(executor.retained_effect_batch.is_none());
    assert!(executor.pending_signatures.is_empty());
    assert_eq!(
        executor.status().pending_tip_recovery_last_result,
        Some(PendingTipRecoveryAttemptResult::Advanced)
    );
    assert!(!executor.status().fail_closed);
}
