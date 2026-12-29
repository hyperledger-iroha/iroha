#[test]
fn ready_body_backpressure_retains_exact_ingress_until_capacity_retry() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::new(8, 1, 1, 4));
    consume_effect(
        ordinary_fetch_effect(tag(0), fixture.manifest.clone()),
        &mut executor,
        &mut services,
    )
    .expect("fetch");
    let fetch_task = services.fetch_tasks[0].clone();
    assert!(matches!(
        executor.complete_body_reconstruction(
            &fetch_task,
            fixture.manifest.clone(),
            fixture.body.clone(),
            &mut services,
        ),
        Err(EffectTransportError::Backpressure)
    ));
    assert!(!executor.status().fail_closed);
    let mut wrong = fixture.body.clone();
    wrong[0] ^= 1;
    assert!(matches!(
        executor.complete_body_reconstruction(
            &fetch_task,
            fixture.manifest.clone(),
            wrong,
            &mut services,
        ),
        Err(EffectTransportError::BodyMismatch(_))
    ));

    let prepare = fixture.qc(wire::GlobalPhase::Prepare);
    let sources = certified_sources(&fixture, &prepare);
    consume_effect(
        fetch_with_manifest_effect(tag(0), fixture.manifest.clone(), sources, Some(prepare)),
        &mut executor,
        &mut services,
    )
    .expect("upgrade the retained fetch with certified authority");
    let request = services
        .fetch_tasks
        .last()
        .and_then(BodyFetchTask::certified_request)
        .expect("signed certified request");
    let response = fixture.signed_response(HashOf::new(request));

    let responder = fixture.context.roster[0].validator.clone();
    let (_leader_wire_directory, leader_wire_ingress, leader_wire_gate, ingress_ownership) =
        certified_response_runtime_ingress_ownership(&fixture, &response, responder.clone());
    let expected_terminal = LeaderWireRuntimeTerminal::Volatile(
        ingress_ownership
            .leader_wire_runtime_receipt()
            .expect("production response owns a runtime receipt")
            .clone(),
    );
    let response_envelope = wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::CertifiedBodyResponse(response.clone()),
    );
    assert!(matches!(
        executor.accept_certified_body_response_with_ingress_ownership(
            response,
            &responder,
            &ingress_ownership,
            &mut services,
        ),
        Err(EffectTransportError::Backpressure)
    ));
    assert_eq!(executor.pending_fetches.len(), 1);
    assert_eq!(executor.certified_work.len(), 1);
    assert_eq!(executor.outstanding_requests.len(), 1);
    assert!(executor.has_retained_certified_body_response());
    let retained_scheduler_ordinal = executor
        .retained_certified_body_response_scheduler_ordinal()
        .expect("read retained response ordinal")
        .expect("retained response owns one scheduler position");
    assert!(!executor.can_admit_local_proposal());
    assert!(
        !executor.retained_dispatch_allows_network_ingress(&response_envelope.payload),
        "later ingress remains behind the exact retained completion"
    );
    assert!(
        executor.outstanding_requests.response_claim_count() == 0,
        "capacity rejection precedes response-occurrence acquisition"
    );
    assert!(services.leader_wire_terminals.is_empty());
    assert!(
        leader_wire_gate
            .earliest_ingress_scheduler_ordinal()
            .expect("read live response gate")
            .is_some(),
        "capacity backpressure must not tombstone the runtime owner"
    );
    assert!(matches!(
        leader_wire_ingress.try_push(InboundBlockMessage::new(
            BlockMessage::V2(response_envelope.clone()),
            Some(responder.clone()),
        )),
        Ok(crate::sumeragi::FairV2IngressPushDisposition::Coalesced)
    ));
    assert!(
        leader_wire_ingress.try_recv().is_none(),
        "an exact retransmission coalesces into the retained runtime owner"
    );
    assert!(!executor.status().fail_closed);

    executor.config.max_ready_body_bytes = u64::try_from(fixture.body.len()).expect("body length");
    services.retry_certified_fetch_once = true;
    assert_eq!(
        executor.retry_retained_certified_body_response(&mut services),
        Err(EffectTransportError::Backpressure),
        "the typed retryable service boundary retains the production carrier",
    );
    assert!(executor.has_retained_certified_body_response());
    assert_eq!(
        executor
            .retained_certified_body_response_scheduler_ordinal()
            .expect("read typed-retry response ordinal"),
        Some(retained_scheduler_ordinal),
        "typed retry preserves the original leader-wire ticket",
    );
    assert_eq!(executor.outstanding_requests.response_claim_count(), 1);
    assert_eq!(executor.pending_fetches.len(), 1);
    assert_eq!(executor.certified_work.len(), 1);
    let retained_runtime_token = executor
        .body_ownership_projection()
        .runtime_body_reservation
        .expect("typed retry retains the successfully reserved runtime token");
    assert_eq!(retained_runtime_token.tag(), tag(0));
    assert_eq!(retained_runtime_token.manifest(), &fixture.manifest);
    assert!(services.completed_certified_fetches.is_empty());
    assert!(services.leader_wire_terminals.is_empty());
    assert!(
        leader_wire_gate
            .earliest_ingress_scheduler_ordinal()
            .expect("read typed-retry response gate")
            .is_some(),
        "typed retry cannot tombstone the retained leader-wire ticket",
    );
    assert!(!executor.status().fail_closed);

    assert_eq!(
        executor
            .retry_retained_certified_body_response(&mut services)
            .expect("same response succeeds after capacity is available"),
        Some(CompletionDisposition::Accepted)
    );
    assert!(!executor.has_retained_certified_body_response());
    assert_eq!(
        services.leader_wire_terminals,
        vec![expected_terminal.clone()]
    );
    let LeaderWireRuntimeTerminal::Volatile(runtime) = &expected_terminal else {
        panic!("certified response completion must publish a volatile terminal");
    };
    leader_wire_ingress
        .mark_leader_wire_volatile_terminal(runtime)
        .expect("production terminal hook retires the response runtime owner");
    assert_eq!(
        leader_wire_gate
            .earliest_ingress_scheduler_ordinal()
            .expect("read retired response gate"),
        None
    );
    assert!(matches!(
        leader_wire_ingress.try_push(InboundBlockMessage::new(
            BlockMessage::V2(response_envelope),
            Some(responder),
        )),
        Ok(crate::sumeragi::FairV2IngressPushDisposition::Coalesced)
    ));
    assert!(
        leader_wire_ingress.try_recv().is_none(),
        "the volatile tombstone cannot resurrect the drained response stage"
    );
    assert_no_certified_fetch(&executor);
    assert_eq!(services.completed_certified_fetches, vec![fetch_task.id()]);
}

#[test]
fn body_fetch_authority_upgrades_monotonically_in_both_orders() {
    let fixture = Fixture::new();
    let prepare = fixture.qc(wire::GlobalPhase::Prepare);
    let sources = certified_sources(&fixture, &prepare);

    let (mut executor, mut services) = fixture.executor_and_services(EffectQueueConfig::default());
    consume_effect(
        ordinary_fetch_effect(tag(0), fixture.manifest.clone()),
        &mut executor,
        &mut services,
    )
    .expect("proposal starts ordinary acquisition");
    let work_id = services.fetch_tasks[0].id();
    consume_effect(
        fetch_with_manifest_effect(
            tag(0),
            fixture.manifest.clone(),
            sources.clone(),
            Some(prepare.clone()),
        ),
        &mut executor,
        &mut services,
    )
    .expect("PrepareQC adds certified authority");
    let upgraded = services.fetch_tasks.last().expect("upgraded task");
    assert_eq!(upgraded.id(), work_id);
    assert_eq!(upgraded.manifest(), Some(&fixture.manifest));
    assert_eq!(
        upgraded
            .certified_request()
            .map(|request| &request.certificate),
        Some(&prepare)
    );
    assert_eq!(executor.pending_fetches.len(), 1);
    assert_eq!(executor.outstanding_requests.len(), 1);

    let first_request = upgraded
        .certified_request()
        .expect("first certified authority")
        .clone();
    let commit = fixture.qc(wire::GlobalPhase::Commit);
    consume_effect(
        fetch_with_manifest_effect(
            tag(0),
            fixture.manifest.clone(),
            sources.clone(),
            Some(commit),
        ),
        &mut executor,
        &mut services,
    )
    .expect("later same-subject QC retransmits first authority");
    assert_eq!(
        services
            .fetch_tasks
            .last()
            .and_then(BodyFetchTask::certified_request),
        Some(&first_request)
    );
    assert_eq!(executor.outstanding_requests.len(), 1);

    let (mut executor, mut services) = fixture.executor_and_services(EffectQueueConfig::default());
    consume_effect(
        fetch_body_effect(
            tag(0),
            fixture.manifest.round,
            fixture.manifest.subject,
            None,
            sources.clone(),
            Some(prepare.clone()),
        ),
        &mut executor,
        &mut services,
    )
    .expect("PrepareQC starts certified acquisition");
    let work_id = services.fetch_tasks[0].id();
    consume_effect(
        fetch_with_manifest_effect(
            tag(0),
            fixture.manifest.clone(),
            sources,
            Some(prepare.clone()),
        ),
        &mut executor,
        &mut services,
    )
    .expect("proposal adds manifest authority");
    let upgraded = services.fetch_tasks.last().expect("upgraded task");
    assert_eq!(upgraded.id(), work_id);
    assert_eq!(upgraded.manifest(), Some(&fixture.manifest));
    assert_eq!(
        upgraded
            .certified_request()
            .map(|request| &request.certificate),
        Some(&prepare)
    );
    assert_eq!(executor.pending_fetches.len(), 1);
    assert_eq!(executor.outstanding_requests.len(), 1);
}

#[test]
fn hybrid_reconstruction_wins_and_retires_certified_request() {
    let (fixture, mut executor, mut services) =
        fixture_with_certified_fetch("start hybrid acquisition");
    let task = services.fetch_tasks[0].clone();

    assert_eq!(
        executor
            .complete_body_reconstruction(
                &task,
                fixture.manifest.clone(),
                fixture.body.clone(),
                &mut services,
            )
            .expect("authenticated reconstruction wins"),
        CompletionDisposition::Accepted
    );
    assert_no_certified_fetch(&executor);
    assert!(services.completed_certified_fetches.is_empty());
}

#[test]
fn authenticated_genesis_satisfies_later_view_fetch_through_normal_body_pipeline() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    executor
        .install_authenticated_genesis_body(&fixture.block)
        .expect("retain authenticated staged genesis");

    let manifest = manifest_at_view(&fixture, 5);
    let round = manifest.round;
    let subject = manifest.subject;
    consume_effect(
        fetch_body_effect(
            tag(5),
            round,
            subject,
            Some(manifest.clone()),
            Vec::new(),
            None,
        ),
        &mut executor,
        &mut services,
    )
    .expect("derive the later-view manifest from authenticated genesis");

    assert!(services.fetch_tasks.is_empty());
    assert!(executor.pending_fetches.is_empty());
    assert_eq!(executor.ready_bodies.len(), 1);
    assert_eq!(executor.ready_bodies[&(round, subject)].manifest, manifest);
    assert_eq!(
        executor.ready_bodies[&(round, subject)].bytes.as_ref(),
        fixture.body.as_slice()
    );
    assert!(executor.durable_bodies.is_empty());
    assert!(executor.validated_bodies.is_empty());
    assert_only_body_available(&executor, tag(5), &manifest);

    consume_effect(
        store_body_effect(tag(5), round, subject),
        &mut executor,
        &mut services,
    )
    .expect("enter the ordinary durable-store stage");
    assert_eq!(services.store_tasks.len(), 1);
    assert_eq!(services.store_tasks[0].manifest(), &manifest);
    assert_eq!(
        services.store_tasks[0].canonical_wire(),
        fixture.body.as_slice()
    );
    let store_id = services.store_tasks[0].id();
    execute_store_completion(
        &mut executor,
        &mut services,
        store_id,
        "complete the current-round durable store",
    );
    assert_eq!(executor.durable_bodies[&(round, subject)].round(), round);

    consume_effect(
        validate_body_effect(tag(5), round, subject),
        &mut executor,
        &mut services,
    )
    .expect("enter ordinary deterministic validation");
    assert_eq!(services.validation_tasks.len(), 1);
    assert_eq!(services.validation_tasks[0].round(), round);
    assert_eq!(services.validation_tasks[0].subject(), subject);
    assert!(executor.validated_bodies.is_empty());
}

#[test]
fn authenticated_genesis_satisfies_manifestless_certified_decision_fetch_locally() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    executor
        .install_authenticated_genesis_body(&fixture.block)
        .expect("retain authenticated staged genesis");

    let certificate = fixture.qc(wire::GlobalPhase::Commit);
    let sources = certified_sources(&fixture, &certificate);
    consume_effect(
        fetch_body_effect(
            tag(0),
            fixture.manifest.round,
            fixture.manifest.subject,
            None,
            sources,
            Some(certificate),
        ),
        &mut executor,
        &mut services,
    )
    .expect("consume certified Decision from authenticated local genesis");

    assert!(services.fetch_tasks.is_empty());
    assert_no_certified_fetch(&executor);
    assert_eq!(
        executor.ready_bodies[&(fixture.manifest.round, fixture.manifest.subject)].manifest,
        fixture.manifest
    );
    assert_only_body_available(&executor, tag(0), &fixture.manifest);
}

#[test]
fn authenticated_genesis_cache_does_not_satisfy_a_different_subject() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    executor
        .install_authenticated_genesis_body(&fixture.block)
        .expect("retain authenticated staged genesis");

    let proposal_round = round(&fixture.context, 4);
    let (subject, body) = distinct_body(&fixture);
    let manifest = wire::PayloadManifest::derive(
        &fixture.context,
        proposal_round,
        subject,
        u64::try_from(body.len()).expect("distinct body length"),
        std::slice::from_ref(&body),
    )
    .expect("distinct current-round manifest");
    consume_effect(
        fetch_body_effect(
            tag(4),
            proposal_round,
            subject,
            Some(manifest.clone()),
            Vec::new(),
            None,
        ),
        &mut executor,
        &mut services,
    )
    .expect("unrelated proposal uses network acquisition");

    assert_eq!(services.fetch_tasks.len(), 1);
    assert_eq!(services.fetch_tasks[0].manifest(), Some(&manifest));
    assert_eq!(executor.pending_fetches.len(), 1);
    assert!(executor.ready_bodies.is_empty());
    assert!(executor.runtime.completions.is_empty());
}

#[test]
fn retained_exact_body_pipeline_prevents_reacquisition_at_every_stage() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let fetch = ordinary_fetch_effect(tag(0), fixture.manifest.clone());
    consume_effect(fetch.clone(), &mut executor, &mut services)
        .expect("start one exact acquisition");
    let task = services.fetch_tasks[0].clone();
    executor
        .complete_body_reconstruction(
            &task,
            fixture.manifest.clone(),
            fixture.body.clone(),
            &mut services,
        )
        .expect("retain reconstructed body");
    assert_eq!(executor.runtime.queued_commands(), 1);

    consume_effect(fetch.clone(), &mut executor, &mut services)
        .expect("ready body makes FetchBody idempotent");
    assert_eq!(services.fetch_tasks.len(), 1);
    assert!(executor.pending_fetches.is_empty());
    assert_eq!(executor.ready_bodies.len(), 1);
    assert_eq!(executor.runtime.queued_commands(), 1);

    consume_effect(
        store_manifest_effect(tag(0), &fixture.manifest),
        &mut executor,
        &mut services,
    )
    .expect("advance body into exact store ownership");
    consume_effect(fetch.clone(), &mut executor, &mut services)
        .expect("pending store makes FetchBody idempotent");
    assert_eq!(services.fetch_tasks.len(), 1);
    assert_eq!(executor.pending_stores.len(), 1);
    assert_eq!(executor.runtime.queued_commands(), 1);

    let store_id = services.store_tasks[0].id();
    execute_store_completion(
        &mut executor,
        &mut services,
        store_id,
        "advance body into durable ownership",
    );
    assert_eq!(executor.runtime.queued_commands(), 2);
    consume_effect(fetch, &mut executor, &mut services)
        .expect("durable receipt makes FetchBody idempotent");
    assert_eq!(services.fetch_tasks.len(), 1);
    assert!(executor.pending_fetches.is_empty());
    assert_eq!(executor.durable_bodies.len(), 1);
    assert_eq!(executor.runtime.queued_commands(), 2);

    let mut conflicting_manifest = fixture.manifest.clone();
    conflicting_manifest.payload_size_bytes = conflicting_manifest
        .payload_size_bytes
        .checked_add(1)
        .expect("small fixture body");
    let conflicting_result = consume_effect(
        fetch_body_effect(
            tag(0),
            fixture.manifest.round,
            fixture.manifest.subject,
            Some(conflicting_manifest),
            Vec::new(),
            None,
        ),
        &mut executor,
        &mut services,
    );
    assert!(
        matches!(conflicting_result, Err(EffectExecutorError::Contract(_))),
        "conflicting retained manifest must fail closed: {conflicting_result:?}"
    );
    assert_eq!(services.fetch_tasks.len(), 1);
    assert!(executor.status().fail_closed);
}

#[test]
fn uncertified_fetch_rejects_spurious_certified_sources() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());

    assert!(matches!(
        consume_effect(
            fetch_with_manifest_effect(
                tag(0),
                fixture.manifest.clone(),
                vec![fixture.context.roster[0].validator.clone()],
                None,
            ),
            &mut executor,
            &mut services,
        ),
        Err(EffectExecutorError::Contract(_))
    ));
    assert!(services.fetch_tasks.is_empty());
    assert!(executor.status().fail_closed);
}

#[test]
fn fetch_retransmissions_reuse_one_work_slot_and_one_signed_request() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 2, 1_048_576, 1));
    let prepare = fixture.qc(wire::GlobalPhase::Prepare);
    let sources = certified_sources(&fixture, &prepare);
    let expected_sources = fixture
        .context
        .roster
        .iter()
        .map(|entry| entry.validator.clone())
        .collect::<Vec<_>>();
    assert_eq!(sources, expected_sources);
    assert!(
        !prepare.signers.contains(&3) && sources.contains(&fixture.context.roster[3].validator),
        "the immutable archive fanout includes a frozen-roster non-QC signer"
    );
    let effect = fetch_body_effect(
        tag(0),
        fixture.manifest.round,
        fixture.manifest.subject,
        None,
        sources.clone(),
        Some(prepare),
    );
    consume_effect(effect.clone(), &mut executor, &mut services)
        .expect("admit the exact certified fetch");
    executor.runtime.effect_owners.clear();
    let lifecycle_ordinal_after_first = executor.runtime.next_lifecycle_ordinal;
    assert_eq!(
        consume_effect(effect, &mut executor, &mut services,)
            .expect("coalesce one retransmission from a distinct runtime lifecycle"),
        1
    );
    assert_eq!(executor.pending_fetches.len(), 1);
    assert_eq!(executor.outstanding_requests.len(), 1);
    assert_eq!(services.fetch_tasks.len(), 2);
    let first_id = services.fetch_tasks[0].id();
    let first_request = services.fetch_tasks[0]
        .certified_request()
        .expect("certified request")
        .clone();
    assert!(services.fetch_tasks.iter().all(|task| {
        task.id() == first_id
            && task.certified_request() == Some(&first_request)
            && task.sources() == sources.as_slice()
    }));
    let first_lifecycle_ordinal = services.fetch_tasks[0].lifecycle_ordinal();
    assert!(
        services
            .fetch_tasks
            .iter()
            .all(|task| task.lifecycle_ordinal() == first_lifecycle_ordinal),
        "every retry must retain the incumbent fetch's original owner"
    );
    assert_eq!(
        executor.runtime.next_lifecycle_ordinal,
        lifecycle_ordinal_after_first + 1,
        "the regression must exercise a distinct incoming owner"
    );
    assert_eq!(executor.status().effect_dispatch_queue.depth, 0);
    assert!(executor.retained_effect_batch.is_none());
}

#[test]
fn conflicting_fetch_retransmission_fails_closed() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let effect = ordinary_fetch_effect(tag(0), fixture.manifest.clone());
    consume_effect(effect, &mut executor, &mut services).expect("first fetch");
    assert!(matches!(
        consume_effect(
            ordinary_fetch_effect(
                EventTag::new(1, 0, Generation::new(8)),
                fixture.manifest.clone(),
            ),
            &mut executor,
            &mut services,
        ),
        Err(EffectExecutorError::Contract(_))
    ));
    assert_eq!(services.fetch_tasks.len(), 1);
    assert!(executor.status().fail_closed);
}

#[test]
fn apply_retransmissions_reuse_one_work_slot() {
    let (fixture, mut executor, mut services) = fixture_with_completed_local_proposal(
        EffectQueueConfig::new(1, 2, 1_048_576, 1),
        "local proposal",
    );
    let certificate = fixture.qc(wire::GlobalPhase::Commit);
    let effect = apply_effect(tag(0), fixture.manifest.subject, certificate.clone());
    executor.runtime.effect_owners.clear();
    let lifecycle_ordinal_before = executor.runtime.next_lifecycle_ordinal;
    for _ in 0..8 {
        // Production can rediscover the same durable Apply from an
        // independent periodic-timer lifecycle while application is in
        // flight. Force that ownership shape instead of relying on the
        // fake runtime's semantic-effect owner cache.
        executor.runtime.effect_owners.clear();
        consume_effect(effect.clone(), &mut executor, &mut services)
            .expect("coalesce the exact Apply across runtime lifecycles");
    }
    assert_eq!(executor.pending_applications.len(), 1);
    assert_eq!(services.apply_tasks.len(), 8);
    let id = services.apply_tasks[0].id();
    assert!(services.apply_tasks.iter().all(|task| task.id() == id));
    let lifecycle_ordinal = services.apply_tasks[0].lifecycle_ordinal();
    assert!(
        services
            .apply_tasks
            .iter()
            .all(|task| task.lifecycle_ordinal() == lifecycle_ordinal),
        "every retry must retain the incumbent task's original owner"
    );
    assert_eq!(
        executor.runtime.next_lifecycle_ordinal,
        lifecycle_ordinal_before + 8,
        "the regression must exercise eight distinct incoming owners"
    );

    let mut alternate_evidence = fixture.qc(wire::GlobalPhase::Commit);
    alternate_evidence.aggregate_signature = vec![2];
    executor.runtime.effect_owners.clear();
    consume_effect(
        apply_effect(tag(0), fixture.manifest.subject, alternate_evidence),
        &mut executor,
        &mut services,
    )
    .expect("coalesce alternate valid evidence for the same committed decision");
    assert_eq!(services.apply_tasks.len(), 9);
    assert_eq!(services.apply_tasks[8].certificate(), &certificate);
    assert!(!executor.status().fail_closed);

    let conflicting = conflicting_apply_certificate(&fixture);
    executor.runtime.effect_owners.clear();
    assert!(matches!(
        consume_effect(
            apply_effect(
                tag(0),
                fixture.manifest.subject,
                conflicting,
            ),
            &mut executor,
            &mut services,
        ),
        Err(EffectExecutorError::Contract(reason))
            if reason.contains("conflicting Apply retransmission")
    ));
    assert_eq!(services.apply_tasks.len(), 9);
}

#[test]
fn apply_retransmission_after_durable_finality_does_not_schedule_a_second_write() {
    let (fixture, mut executor, mut services) =
        fixture_with_completed_local_proposal(EffectQueueConfig::default(), "local proposal");
    let certificate = fixture.qc(wire::GlobalPhase::Commit);
    let effect = apply_effect(tag(0), fixture.manifest.subject, certificate.clone());
    consume_effect(effect.clone(), &mut executor, &mut services).expect("begin application");
    let work_id = services.apply_tasks[0].id();
    let artifact = wire::finality::V2FinalityArtifact::new(
        fixture.context.clone(),
        fixture.manifest.subject,
        certificate,
        vec![vec![0x5C]; fixture.context.roster.len()],
    );
    let receipt = KuraV2CommitReceipt::for_test(&artifact);
    executor
        .complete_application(
            DurableApplyCompletion::new(work_id, receipt, artifact.clone()),
            &mut services,
        )
        .expect("durable application");
    assert!(executor.pending_applications.is_empty());
    assert_eq!(services.apply_tasks.len(), 1);
    let completions_before = executor.runtime.completions.clone();

    // Keep ApplicationCompleted queued in the fake runtime and reproduce
    // the production timer/CommitQC race which rediscovered Apply first.
    executor.runtime.effect_owners.clear();
    consume_effect(effect, &mut executor, &mut services)
        .expect("coalesce post-finality Apply retransmission");

    assert!(executor.pending_applications.is_empty());
    assert_eq!(services.apply_tasks.len(), 1);
    assert_eq!(executor.runtime.completions, completions_before);
    assert_eq!(
        executor.durable_finality().expect("durable finality").1,
        &artifact
    );
    assert!(!executor.status().fail_closed);

    let mut alternate_evidence = fixture.qc(wire::GlobalPhase::Commit);
    alternate_evidence.aggregate_signature = vec![2];
    executor.runtime.effect_owners.clear();
    consume_effect(
        apply_effect(tag(0), fixture.manifest.subject, alternate_evidence),
        &mut executor,
        &mut services,
    )
    .expect("coalesce alternate evidence for the durable committed decision");
    assert_eq!(services.apply_tasks.len(), 1);
    assert!(!executor.status().fail_closed);

    let conflicting = conflicting_apply_certificate(&fixture);
    executor.runtime.effect_owners.clear();
    assert!(matches!(
        consume_effect(
            apply_effect(
                tag(0),
                fixture.manifest.subject,
                conflicting,
            ),
            &mut executor,
            &mut services,
        ),
        Err(EffectExecutorError::Contract(reason))
            if reason.contains("conflicting Apply retransmission after durable finality")
    ));
    assert_eq!(services.apply_tasks.len(), 1);
    assert!(executor.status().fail_closed);
}

#[test]
fn tc_body_rebind_preserves_the_exact_fetch_until_reconstruction_completes() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 2, 1_048_576, 1));
    let high_prepare = fixture.qc(wire::GlobalPhase::Prepare);
    let consumer_tag = |view| EventTag::new(1, view, Generation::new(7 + view));
    let sources = certified_sources(&fixture, &high_prepare);
    let fetch =
        |view| certified_fetch_effect(consumer_tag(view), sources.clone(), high_prepare.clone());

    consume_effect(fetch(0), &mut executor, &mut services).expect("begin exact high-QC fetch");
    let work_id = services.fetch_tasks[0].id();

    for view in 0..3 {
        let timeout = timeout_with_high_prepare(&fixture, view, high_prepare.clone());
        enter_view_ok(
            &mut executor,
            &mut services,
            consumer_tag(view + 1),
            timeout,
            Some((high_prepare.round, high_prepare.subject)),
            "rebind protected fetch across certified view",
        );
        assert_eq!(executor.pending_fetches.len(), 1);
        assert_eq!(
            executor.pending_fetches[&work_id].task.tag,
            consumer_tag(view + 1)
        );
        assert_eq!(
            services.fetch_tasks.last().map(BodyFetchTask::id),
            Some(work_id)
        );
        assert_eq!(
            services.fetch_tasks.last().map(|task| task.tag),
            Some(consumer_tag(view + 1))
        );
        assert!(services.cancelled_fetches.is_empty());
        assert_eq!(executor.pending_fetches.len(), 1);
        assert_eq!(executor.pending_work(), 1);
    }

    let same_view_tag = EventTag::new(1, 3, Generation::new(11));
    let timeout_upgrade = timeout_with_high_prepare(&fixture, 2, high_prepare.clone());
    enter_view_ok(
        &mut executor,
        &mut services,
        same_view_tag,
        timeout_upgrade,
        Some((high_prepare.round, high_prepare.subject)),
        "rebind the protected fetch across a same-view generation upgrade",
    );

    let task = executor.pending_fetches[&work_id].task.clone();
    assert_eq!(task.tag, same_view_tag);
    assert_eq!(
        executor
            .complete_body_reconstruction(
                &task,
                fixture.manifest.clone(),
                fixture.body.clone(),
                &mut services,
            )
            .expect("complete once after repeated TC rebinding"),
        CompletionDisposition::Accepted
    );
    assert!(executor.pending_fetches.is_empty());
    assert_eq!(executor.ready_bodies.len(), 1);
    assert_only_body_available(&executor, same_view_tag, &fixture.manifest);
    assert!(!executor.status().fail_closed);
}

#[test]
fn tc_body_rebind_preserves_certified_request_ownership_through_signed_response() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 2, 1_048_576, 1));
    let prepare = fixture.qc(wire::GlobalPhase::Prepare);
    let original_tag = EventTag::new(1, 0, Generation::new(70));
    let rebound_tag = EventTag::new(1, 1, Generation::new(71));
    let sources = certified_sources(&fixture, &prepare);

    consume_effect(
        fetch_body_effect(
            original_tag,
            prepare.round,
            prepare.subject,
            Some(fixture.manifest.clone()),
            sources,
            Some(prepare.clone()),
        ),
        &mut executor,
        &mut services,
    )
    .expect("begin exact certified acquisition");
    let original = services.fetch_tasks[0].clone();
    let work_id = original.id();
    let request = original
        .certified_request()
        .expect("certified acquisition owns one signed request")
        .clone();
    let request_hash = HashOf::new(&request);
    assert_eq!(executor.certified_work.get(&request_hash), Some(&work_id));
    assert_eq!(executor.outstanding_requests.len(), 1);

    let timeout = timeout_with_high_prepare(&fixture, 0, prepare.clone());
    enter_view_ok(
        &mut executor,
        &mut services,
        rebound_tag,
        timeout,
        Some((prepare.round, prepare.subject)),
        "rebind the certified acquisition across TC installation",
    );

    let rebound = executor.pending_fetches[&work_id].task.clone();
    assert!(rebound.rebinds_consumer_of(&original));
    assert_eq!(rebound.certified_request(), Some(&request));
    assert_eq!(executor.certified_work.get(&request_hash), Some(&work_id));
    assert_eq!(executor.outstanding_requests.len(), 1);

    let response = fixture.signed_response(request_hash);
    assert_eq!(
        executor
            .accept_certified_body_response(
                response,
                &fixture.context.roster[0].validator,
                &mut services,
            )
            .expect("the original signed request authorizes the rebound response"),
        CompletionDisposition::Accepted
    );
    assert_no_certified_fetch(&executor);
    assert_eq!(services.completed_certified_fetches, vec![work_id]);
    assert_only_body_available(&executor, rebound_tag, &fixture.manifest);
    assert!(!executor.status().fail_closed);
}

#[test]
fn tc_body_rebind_uses_the_effective_local_lock_when_the_tc_omits_or_lowers_it() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 2, 1_048_576, 1));
    let manifest = manifest_at_view(&fixture, 1);
    let mut local_lock = fixture.qc(wire::GlobalPhase::Prepare);
    local_lock.round = manifest.round;
    local_lock.proposal_round = manifest.round;
    local_lock.subject = manifest.subject;
    let sources = certified_sources(&fixture, &local_lock);
    let consumer_tag = |view| EventTag::new(1, view, Generation::new(20 + view));
    let fetch =
        |view| certified_fetch_effect(consumer_tag(view), sources.clone(), local_lock.clone());

    consume_effect(fetch(1), &mut executor, &mut services).expect("begin local-lock fetch");
    let work_id = services.fetch_tasks[0].id();

    let omitted = timeout_at_view(&fixture, 1);
    enter_view_ok(
        &mut executor,
        &mut services,
        consumer_tag(2),
        omitted,
        Some((local_lock.round, local_lock.subject)),
        "an omitted TC high cannot lower the effective local lock",
    );

    let lowered = timeout_with_high_prepare(&fixture, 2, fixture.qc(wire::GlobalPhase::Prepare));
    enter_view_ok(
        &mut executor,
        &mut services,
        consumer_tag(3),
        lowered,
        Some((local_lock.round, local_lock.subject)),
        "a lower TC high cannot replace the effective local lock",
    );

    assert_eq!(executor.pending_fetches.len(), 1);
    assert_eq!(executor.pending_fetches[&work_id].task.tag, consumer_tag(3));
    assert!(services.fetch_tasks.iter().all(|task| task.id() == work_id));
    assert!(services.cancelled_fetches.is_empty());

    let task = executor.pending_fetches[&work_id].task.clone();
    assert_eq!(
        executor
            .complete_body_reconstruction(&task, manifest, fixture.body.clone(), &mut services,)
            .expect("the once-rebound local-lock work completes"),
        CompletionDisposition::Accepted
    );
    assert!(matches!(
        executor.runtime.completions.as_slice(),
        [RuntimeCompletion::BodyAvailable(completion_tag, _)]
            if *completion_tag == consumer_tag(3)
    ));
}

#[test]
fn enter_view_rejects_a_tc_high_without_an_effective_protected_body() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let timeout = timeout_with_high_prepare(&fixture, 0, fixture.qc(wire::GlobalPhase::Prepare));

    assert!(matches!(
        consume_effect(
            enter_view_without_lock(
                tag(1),
                timeout,
            ),
            &mut executor,
            &mut services,
        ),
        Err(EffectExecutorError::Contract(reason))
            if reason.contains("omitted the body protected")
    ));
    assert!(executor.status().fail_closed);
}

#[test]
fn tc_body_rebind_retags_a_queued_body_available_completion() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 2, 1_048_576, 1));
    let high_prepare = fixture.qc(wire::GlobalPhase::Prepare);
    let consumer_tag = |view| EventTag::new(1, view, Generation::new(7 + view));
    let sources = certified_sources(&fixture, &high_prepare);
    let fetch =
        |view| certified_fetch_effect(consumer_tag(view), sources.clone(), high_prepare.clone());

    consume_effect(fetch(0), &mut executor, &mut services).expect("begin exact high-QC fetch");
    let task = services.fetch_tasks[0].clone();
    executor
        .complete_body_reconstruction(
            &task,
            fixture.manifest.clone(),
            fixture.body.clone(),
            &mut services,
        )
        .expect("queue old-view body completion");
    assert!(executor.pending_fetches.is_empty());
    assert_eq!(executor.ready_bodies.len(), 1);

    for view in 0..3 {
        let timeout = timeout_with_high_prepare(&fixture, view, high_prepare.clone());
        enter_view_ok(
            &mut executor,
            &mut services,
            consumer_tag(view + 1),
            timeout,
            Some((high_prepare.round, high_prepare.subject)),
            "rebind protected terminal completion",
        );
        consume_effect(fetch(view + 1), &mut executor, &mut services)
            .expect("new reducer incarnation adopts the ready body");
        assert_eq!(executor.ready_bodies.len(), 1);
        assert!(executor.pending_fetches.is_empty());
        assert!(services.cancelled_fetches.is_empty());
        assert_only_body_available(&executor, consumer_tag(view + 1), &fixture.manifest);
    }
    assert_eq!(executor.ready_body_bytes, fixture.body.len() as u64);
    assert_eq!(executor.pending_work(), 0);
    assert!(!executor.status().fail_closed);
}

#[test]
fn tc_body_rebind_retires_a_superseded_completion_and_releases_capacity() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 1, 1_048_576, 1));
    let original = fixture.qc(wire::GlobalPhase::Prepare);
    let original_sources = certified_sources(&fixture, &original);
    consume_effect(
        certified_fetch_effect(
            EventTag::new(1, 0, Generation::new(30)),
            original_sources,
            original.clone(),
        ),
        &mut executor,
        &mut services,
    )
    .expect("start original fetch");
    let original_task = services.fetch_tasks[0].clone();
    executor
        .complete_body_reconstruction(
            &original_task,
            fixture.manifest.clone(),
            fixture.body.clone(),
            &mut services,
        )
        .expect("queue original BodyAvailable");
    assert_eq!(executor.runtime.completions.len(), 1);
    assert_eq!(executor.ready_bodies.len(), 1);

    let replacement_manifest = manifest_at_view(&fixture, 1);
    let mut replacement = original;
    replacement.round = replacement_manifest.round;
    replacement.proposal_round = replacement_manifest.round;
    replacement.subject = replacement_manifest.subject;
    let timeout = timeout_with_high_prepare(&fixture, 1, replacement.clone());
    enter_view_ok(
        &mut executor,
        &mut services,
        EventTag::new(1, 2, Generation::new(32)),
        timeout,
        Some((replacement.round, replacement.subject)),
        "supersede the old completion with a higher exact lock",
    );

    assert!(executor.runtime.completions.is_empty());
    assert!(executor.ready_bodies.is_empty());
    assert_eq!(executor.ready_body_bytes, 0);
    assert!(executor.body_pipeline_owners.is_empty());

    let replacement_sources = certified_sources(&fixture, &replacement);
    consume_effect(
        certified_fetch_effect(
            EventTag::new(1, 2, Generation::new(32)),
            replacement_sources,
            replacement,
        ),
        &mut executor,
        &mut services,
    )
    .expect("the replacement claims the released one-item work capacity");
    assert_eq!(executor.pending_fetches.len(), 1);
    assert_eq!(executor.pending_work(), 1);
}

#[test]
fn serialized_runtime_rebinds_busy_deferred_body_completion_before_service() {
    let keys = fixture_validator_keys(Algorithm::BlsNormal, "deterministic BLS validator key");
    let context = fixture_height_context(
        "serialized-body-rebind-test",
        &keys,
        "quorum",
        b"serialized rebind nexus context",
        [0x44; 32],
    );
    let proofs = keys
        .iter()
        .map(|key| {
            iroha_crypto::bls_normal_pop_prove(key.private_key())
                .expect("validator proof of possession")
        })
        .collect::<Vec<_>>();
    let verified =
        VerifiedHeightContext::genesis(context.clone(), proofs).expect("verified context");
    let directory = TempDir::new().expect("temporary runtime directory");
    let (mut adapter, startup) = SumeragiV2Adapter::open(
        directory.path().join("serialized-rebind-safety.wal"),
        verified,
        None,
        Generation::new(1),
        [0x55; 32],
        AdapterFingerprints {
            node: Hash::new(b"serialized rebind node"),
            build: Hash::new(b"serialized rebind build"),
            config: Hash::new(b"serialized rebind config"),
        },
        DeferredAdmissionOrdinalSource::new(0),
    )
    .expect("open observing adapter");
    assert!(startup.is_empty());

    let (_block, body, subject, manifest) = fixture_block_manifest(
        &context,
        &keys,
        3_000,
        "canonical body signature",
        "canonical SignedBlockWire",
        "canonical body manifest",
    );
    let round = manifest.round;
    let execution_commitment = fixture_execution_commitment();
    let prepare = signed_quorum_certificate(
        &keys,
        round,
        subject,
        wire::GlobalPhase::Prepare,
        execution_commitment,
        "aggregate PrepareQC",
    );
    let signed_timeout = |signer: wire::ValidatorIndex| {
        let mut vote = wire::TimeoutVote {
            round,
            highest_prepare_qc: Some(prepare.clone()),
            signer,
            signature: Vec::new(),
        };
        vote.signature = Signature::new(
            keys[usize::try_from(signer).expect("small signer")].private_key(),
            &vote.signature_preimage(),
        )
        .payload()
        .to_vec();
        wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::TimeoutVote(vote))
    };

    for signer in 0_u32..2 {
        let authenticated = adapter
            .authenticate(signed_timeout(signer))
            .expect("authenticate timeout vote");
        adapter
            .receive_authenticated(authenticated)
            .expect("admit timeout share before quorum");
    }
    let original_tag = adapter.current_tag();
    adapter
        .defer_body_available_for_test(original_tag, &manifest)
        .expect("stage Busy-deferred body completion");
    let authenticated = adapter
        .authenticate(signed_timeout(2))
        .expect("authenticate quorum timeout vote");
    let final_effects = adapter
        .receive_authenticated(authenticated)
        .expect("form and install TC before draining the old completion")
        .into_effects();
    let rebound_tag = final_effects
        .iter()
        .find_map(|effect| match effect {
            AdapterEffect::EnterView {
                tag,
                protected_body: Some(protected),
                ..
            } if *protected == (round, subject) => Some(*tag),
            _ => None,
        })
        .expect("effective-lock EnterView effect");

    let started = Instant::now();
    let (runtime, startup_effects) = SerializedV2Runtime::new(
        adapter,
        final_effects.clone(),
        started,
        Duration::from_secs(10),
        RuntimeQueueConfig::new(8, 2, 2),
    )
    .expect("serialized production runtime");
    assert_eq!(startup_effects, final_effects);
    let mut executor = V2EffectExecutor::with_runtime(
        runtime,
        BTreeMap::new(),
        context,
        PeerId::new(keys[3].public_key().clone()),
        None,
        EffectQueueConfig::default(),
    )
    .expect("serialized production executor");
    executor.ready_body_bytes = u64::try_from(body.len()).expect("body length");
    executor.ready_bodies.insert(
        (round, subject),
        ReadyBody {
            manifest: manifest.clone(),
            bytes: body.into(),
        },
    );
    executor.body_pipeline_owners.insert(
        (round, subject),
        BodyPipelineOwner {
            tag: original_tag,
            manifest_hash: Some(HashOf::new(&manifest)),
        },
    );
    let mut services = FakeServices::default();
    executor
        .consume_effects(final_effects, &mut services)
        .expect("executor rebinds the deferred completion before later service");
    assert!(services.fetch_tasks.is_empty());
    assert_eq!(
        executor.body_pipeline_owners[&(round, subject)].tag,
        rebound_tag
    );

    executor
        .arm_live_clocks(started)
        .expect("arm clocks after startup effects");
    assert!(matches!(
        executor
            .step(started + Duration::from_secs(2), &mut services)
            .expect("periodic service drains the rebound completion"),
        EffectExecutorStep::Advanced { .. }
    ));
    assert_eq!(services.store_tasks.len(), 1);
    assert_eq!(services.store_tasks[0].tag(), rebound_tag);
    assert_eq!(services.store_tasks[0].manifest(), &manifest);
    assert!(!executor.status().fail_closed);
}

#[test]
fn decision_serve_fence_rejects_durable_decision_loss_without_reopening() {
    let fixture = Fixture::new();
    let mut services = fixture.services();
    let subject = fixture.manifest.subject;
    services
        .begin_decision_serve_reconciliation()
        .expect("raise the initial Decision/Serve fence");
    services
        .finish_decision_serve_reconciliation(Some(subject))
        .expect("publish the durable Serve Decision");
    services
        .begin_decision_serve_reconciliation()
        .expect("raise the next runtime-step fence");
    let error = services
        .finish_decision_serve_reconciliation(None)
        .expect_err("a durable Decision cannot disappear on a later runtime step");
    assert!(error.contains("lost its durable Decision"));
    assert_eq!(services.durable_serve_decision, Some(subject));
    assert!(
        services.decision_serve_reconciliation_pending,
        "failed reconciliation keeps exact Serve admission fenced"
    );
}

#[test]
fn live_runtime_step_rejects_missing_scheduler_ownership_before_callbacks() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    executor.runtime.omit_scheduler_ownership = true;
    executor
        .runtime
        .steps
        .push_back(Ok(RuntimeStep::Advanced(vec![AdapterEffect::Broadcast(
            wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::Vote(vote(&fixture))),
        )])));

    assert!(matches!(
        executor.step(Instant::now(), &mut services),
        Err(EffectExecutorError::Runtime(reason))
            if reason.contains("scheduler owner was missing")
    ));
    assert!(services.broadcasts.is_empty());
    assert!(services.statuses.is_empty());
    assert!(services.decision_serve_reconciliation_pending);
    assert!(executor.output_guard.restart_required());
}

#[test]
fn recovery_runtime_step_rejects_invalid_scheduler_ownership_before_callbacks() {
    let (_fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    executor.runtime.reject_scheduler_ownership = true;
    executor.runtime.steps.push_back(Ok(RuntimeStep::Idle));

    assert!(matches!(
        executor.step_pending_tip_recovery(Instant::now(), &mut services),
        Err(EffectExecutorError::Runtime(reason))
            if reason.contains("scheduler owner was invalid")
    ));
    assert!(services.statuses.is_empty());
    assert!(services.decision_serve_reconciliation_pending);
    assert!(executor.output_guard.restart_required());
}
