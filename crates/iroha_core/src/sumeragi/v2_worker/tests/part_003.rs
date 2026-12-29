#[test]
fn production_drain_publishes_worker_completion_behind_full_runtime_fifo() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let mut executor = V2EffectExecutor::with_runtime(
        SaturatedCompletionRuntime::new(1, 1),
        BTreeMap::new(),
        service.context.clone(),
        service.local_peer.clone(),
        service.local_validator,
        EffectQueueConfig::default(),
    )
    .expect("construct saturated effect executor");
    assert_eq!(executor.remaining_completion_capacity(), 0);

    let admission = Arc::new(V2IoAdmission::new(1, 1).expect("bounded I/O admission"));
    let channel_capacity = admission.capacity();
    let (command_tx, command_rx) = v2_io_command_channel(
        channel_capacity,
        channel_capacity.max(1),
        channel_capacity.max(1),
        channel_capacity.max(1),
        Arc::clone(&admission),
    );
    let (completion_tx, completion_rx) = mpsc::sync_channel(channel_capacity);
    let (_, _, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let work_id = EffectWorkId::for_test(77);
    let later_work_id = EffectWorkId::for_test(78);
    command_tx
        .try_send(V2IoCommand::Sign {
            task: ConsensusSignTask::for_test(
                work_id.get(),
                tag,
                super::super::v2::SignRequest::Proposal(proposal.clone()),
            ),
            restore_outbound_payload: false,
        })
        .expect("queue runtime-producing work");
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::Sign { .. })
    ));
    command_rx.complete_work(work_id);
    command_tx
        .try_send(V2IoCommand::Sign {
            task: ConsensusSignTask::for_test(
                later_work_id.get(),
                tag,
                super::super::v2::SignRequest::Proposal(proposal),
            ),
            restore_outbound_payload: false,
        })
        .expect("queue later runtime-producing work");
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::Sign { .. })
    ));
    command_rx.complete_work(later_work_id);
    try_send_tracked_completion(
        &completion_tx,
        &admission,
        V2IoCompletion::Signature {
            work_id,
            signature: vec![0x5a],
            outbound_payload: None,
        },
    )
    .expect("retain runtime-producing completion");
    try_send_tracked_completion(&completion_tx, &admission, V2IoCompletion::AuxiliaryNoop)
        .expect("retain auxiliary completion behind runtime work");
    try_send_tracked_completion(
        &completion_tx,
        &admission,
        V2IoCompletion::Signature {
            work_id: later_work_id,
            signature: vec![0x6b],
            outbound_payload: None,
        },
    )
    .expect("retain later runtime completion behind auxiliary work");
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: None,
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    });

    assert_eq!(
        service
            .drain_completions(&mut executor)
            .expect("full runtime still services auxiliary completion"),
        1
    );
    let first = service
        .last_status
        .as_ref()
        .expect("backpressure publishes effect status");
    assert_eq!(first.queued_runtime_completions, 1);
    assert_eq!(first.effect_completion_queue.depth, 2);
    assert_eq!(first.effect_completion_queue.capacity, channel_capacity + 2);
    assert!(first.effect_completion_queue.oldest_age.is_some());
    assert_eq!(first.effect_completion_queue.max_service_debt, 1);
    assert!(matches!(
        service.held_io_completion.as_ref(),
        Some(V2IoCompletion::Signature { work_id: held, .. }) if *held == work_id
    ));
    assert_eq!(
        service
            .io
            .as_ref()
            .expect("attached completion owner")
            .completion_requires_runtime_capacity_at(1),
        Some(true),
        "the later runtime result must remain in the worker FIFO"
    );
    assert_eq!(
        command_rx
            .queue
            .lock()
            .work
            .get(&work_id)
            .map(|work| work.state),
        Some(V2IoWorkState::CompletionPending),
        "the held runtime result must remain unacknowledged"
    );
    assert_eq!(
        command_rx
            .queue
            .lock()
            .work
            .get(&later_work_id)
            .map(|work| work.state),
        Some(V2IoWorkState::CompletionPending),
        "the later runtime result must not be popped or acknowledged"
    );

    assert_eq!(
        service
            .drain_completions(&mut executor)
            .expect("repeated full runtime retains worker result"),
        0
    );
    let second = service
        .last_status
        .as_ref()
        .expect("repeated backpressure republishes effect status");
    assert_eq!(second.effect_completion_queue.depth, 2);
    assert_eq!(second.effect_completion_queue.max_service_debt, 2);
    service.retire_held_io_completion();
    let drained = service
        .io
        .as_ref()
        .expect("attached completion owner")
        .completion_snapshot(Instant::now());
    assert_eq!(drained.depth, 1);
    assert!(
        !command_rx.queue.lock().work.contains_key(&work_id),
        "retiring the consumed held result acknowledges exact work ownership"
    );
    assert_eq!(
        command_rx
            .queue
            .lock()
            .work
            .get(&later_work_id)
            .map(|work| work.state),
        Some(V2IoWorkState::CompletionPending)
    );
    assert!(matches!(
        service
            .io
            .as_ref()
            .expect("attached completion owner")
            .try_recv_completion(),
        Ok(V2IoCompletion::Signature { work_id, .. }) if work_id == later_work_id
    ));
    let drained = service
        .io
        .as_ref()
        .expect("attached completion owner")
        .completion_snapshot(Instant::now());
    assert_eq!(drained.depth, 0);
    assert_eq!(drained.oldest_age, None);
    assert_eq!(drained.max_service_debt, 0);
    drop(service.io.take());
}

#[test]
fn successful_auxiliary_drain_republishes_cleared_completion_ownership() {
    let (mut service, _) = fixture();
    let mut executor = V2EffectExecutor::with_runtime(
        SaturatedCompletionRuntime::new(0, 1),
        BTreeMap::new(),
        service.context.clone(),
        service.local_peer.clone(),
        service.local_validator,
        EffectQueueConfig::default(),
    )
    .expect("construct effect executor");
    let admission = Arc::new(V2IoAdmission::new(1, 1).expect("bounded I/O admission"));
    let channel_capacity = admission.capacity();
    let (command_tx, _command_rx) = v2_io_command_channel(
        channel_capacity,
        channel_capacity.max(1),
        channel_capacity.max(1),
        channel_capacity.max(1),
        Arc::clone(&admission),
    );
    let (completion_tx, completion_rx) = mpsc::sync_channel(channel_capacity);
    try_send_tracked_completion(&completion_tx, &admission, V2IoCompletion::AuxiliaryNoop)
        .expect("retain auxiliary completion");
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: None,
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    });

    assert!(service.last_status.is_none());
    assert_eq!(
        service
            .drain_completions(&mut executor)
            .expect("service auxiliary completion"),
        1
    );
    let published = service
        .last_status
        .as_ref()
        .expect("successful drain republishes service-owned state");
    assert_eq!(published.effect_completion_queue.depth, 0);
    assert_eq!(published.effect_completion_queue.oldest_age, None);
    assert_eq!(published.effect_completion_queue.max_service_debt, 0);
    drop(service.io.take());
}

#[test]
fn auxiliary_completion_drain_is_batch_bounded() {
    let (mut service, _) = fixture();
    let mut executor = V2EffectExecutor::with_runtime(
        SaturatedCompletionRuntime::new(0, 1),
        BTreeMap::new(),
        service.context.clone(),
        service.local_peer.clone(),
        service.local_validator,
        EffectQueueConfig::default(),
    )
    .expect("construct effect executor");
    let admission = Arc::new(
        V2IoAdmission::new(MAX_COMPLETION_DRAIN_BATCH + 1, 1).expect("bounded I/O admission"),
    );
    let channel_capacity = admission.capacity();
    let (command_tx, _command_rx) = v2_io_command_channel(
        channel_capacity,
        channel_capacity.max(1),
        channel_capacity.max(1),
        channel_capacity.max(1),
        Arc::clone(&admission),
    );
    let (completion_tx, completion_rx) = mpsc::sync_channel(channel_capacity);
    for _ in 0..=MAX_COMPLETION_DRAIN_BATCH {
        try_send_tracked_completion(&completion_tx, &admission, V2IoCompletion::AuxiliaryNoop)
            .expect("retain bounded auxiliary burst");
    }
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: None,
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    });

    assert_eq!(
        service
            .drain_completions(&mut executor)
            .expect("drain one bounded batch"),
        MAX_COMPLETION_DRAIN_BATCH
    );
    assert_eq!(
        service
            .last_status
            .as_ref()
            .expect("batch drain republishes status")
            .effect_completion_queue
            .depth,
        1
    );
    assert_eq!(
        service
            .drain_completions(&mut executor)
            .expect("drain remaining auxiliary result"),
        1
    );
    assert_eq!(
        service
            .last_status
            .as_ref()
            .expect("final drain republishes status")
            .effect_completion_queue
            .depth,
        0
    );
    drop(service.io.take());
}

#[test]
fn cancelling_fetch_consumes_queued_reconstruction_owner() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyFetchTask::ordinary_for_test(41, tag, payload.manifest().clone());
    service
        .local_completions
        .push_back(LocalCompletion::Reconstructed {
            task: task.clone(),
            manifest: payload.manifest().clone(),
            body: canonical_wire.into(),
        });

    service
        .cancel_body_fetch(&task)
        .expect("queued reconstruction owns the cancelled fetch");

    assert!(service.fetches.is_empty());
    assert!(service.fetch_by_manifest.is_empty());
    assert!(service.local_completions.is_empty());
    assert!(!service.output_guard.restart_required());
}

#[test]
fn fetch_consumer_rebind_preserves_live_or_queued_reconstruction_owner() {
    let (mut service, keys) = fixture();
    let _chunk_root = install_temporary_chunk_root(&mut service);
    allow_fixture_block_payload(&mut service.context);
    let (_, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyFetchTask::ordinary_for_test(47, tag, payload.manifest().clone());
    let rebound_tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height + 1),
    );
    let rebound = task
        .rebind_consumer(rebound_tag)
        .expect("later same-view generation rebinds immutable fetch work");
    service
        .enqueue_body_fetch(task.clone())
        .expect("open exact live reconstruction session");
    service
        .rebind_body_fetch(&task, rebound.clone())
        .expect("rebind live reconstruction consumer");
    assert_eq!(service.fetches[&task.id()].task, rebound);
    assert_eq!(
        service
            .fetch_by_manifest
            .get(&HashOf::new(payload.manifest())),
        Some(&task.id())
    );
    assert!(!service.output_guard.restart_required());

    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyFetchTask::ordinary_for_test(48, tag, payload.manifest().clone());
    let rebound_tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height + 1),
    );
    let rebound = task
        .rebind_consumer(rebound_tag)
        .expect("later same-view generation rebinds queued reconstruction");
    service
        .local_completions
        .push_back(LocalCompletion::Reconstructed {
            task: task.clone(),
            manifest: payload.manifest().clone(),
            body: canonical_wire.into(),
        });
    service
        .rebind_body_fetch(&task, rebound.clone())
        .expect("rebind queued reconstruction consumer");
    assert!(service.fetches.is_empty());
    assert!(service.fetch_by_manifest.is_empty());
    assert!(matches!(
        service.take_next_completion(true),
        IoCompletionTake {
            completion: Some(PendingServiceCompletion::Local(
                LocalCompletion::Reconstructed { task, manifest, .. }
            )),
            ..
        } if task == rebound && manifest == *payload.manifest()
    ));
    assert!(!service.output_guard.restart_required());
}

#[test]
fn invalid_fetch_consumer_rebind_fails_closed_without_consuming_owner() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyFetchTask::ordinary_for_test(49, tag, payload.manifest().clone());
    service
        .local_completions
        .push_back(LocalCompletion::Reconstructed {
            task: task.clone(),
            manifest: payload.manifest().clone(),
            body: canonical_wire.into(),
        });

    let error = service
        .rebind_body_fetch(&task, task.clone())
        .expect_err("same-view consumer rebind must fail closed");

    assert!(error.contains("invalid consumer rebind"));
    assert_eq!(service.local_completions.len(), 1);
    assert!(service.output_guard.restart_required());
}

#[test]
fn retransmitting_fetch_with_queued_reconstruction_is_idempotent() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyFetchTask::ordinary_for_test(45, tag, payload.manifest().clone());
    service
        .local_completions
        .push_back(LocalCompletion::Reconstructed {
            task: task.clone(),
            manifest: payload.manifest().clone(),
            body: canonical_wire.into(),
        });

    service
        .enqueue_body_fetch(task)
        .expect("queued reconstruction makes retransmission idempotent");

    assert!(service.fetches.is_empty());
    assert!(service.fetch_by_manifest.is_empty());
    assert_eq!(service.local_completions.len(), 1);
    assert!(!service.output_guard.restart_required());
}

#[test]
fn retransmitting_fetch_with_conflicting_queued_manifest_fails_closed() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyFetchTask::ordinary_for_test(46, tag, payload.manifest().clone());
    let mut conflicting_manifest = payload.manifest().clone();
    conflicting_manifest.payload_size_bytes = conflicting_manifest
        .payload_size_bytes
        .checked_add(1)
        .expect("small fixture payload size");
    service
        .local_completions
        .push_back(LocalCompletion::Reconstructed {
            task: task.clone(),
            manifest: conflicting_manifest,
            body: canonical_wire.into(),
        });

    let error = service
        .enqueue_body_fetch(task)
        .expect_err("conflicting queued result must fail closed");

    assert!(error.contains("inconsistent manifest ownership"));
    assert!(service.fetches.is_empty());
    assert!(service.fetch_by_manifest.is_empty());
    assert_eq!(service.local_completions.len(), 1);
    assert!(service.output_guard.restart_required());
}

#[test]
fn cancelling_fetch_consumes_live_session_and_manifest_owner() {
    let (mut service, keys) = fixture();
    let _chunk_root = install_temporary_chunk_root(&mut service);
    allow_fixture_block_payload(&mut service.context);
    let (_, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyFetchTask::ordinary_for_test(42, tag, payload.manifest().clone());
    service
        .enqueue_body_fetch(task.clone())
        .expect("open exact live reconstruction session");

    service
        .cancel_body_fetch(&task)
        .expect("live reconstruction session owns the cancelled fetch");

    assert!(service.fetches.is_empty());
    assert!(service.fetch_by_manifest.is_empty());
    assert!(service.local_completions.is_empty());
    assert!(!service.output_guard.restart_required());
}

#[test]
fn invalid_reconstruction_waits_for_reducer_authorized_retirement() {
    let (mut service, keys) = fixture();
    let _chunk_root = install_temporary_chunk_root(&mut service);
    allow_fixture_block_payload(&mut service.context);
    let (body, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let mut invalid_body = body.clone();
    invalid_body[0] ^= 1;
    let invalid_manifest = wire::PayloadManifest::derive(
        &service.context,
        proposal.round,
        proposal.subject,
        u64::try_from(body.len()).expect("body length"),
        std::slice::from_ref(&invalid_body),
    )
    .expect("structurally valid invalid manifest");
    assert_ne!(invalid_manifest, *payload.manifest());
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyFetchTask::ordinary_for_test(61, tag, invalid_manifest.clone());
    service
        .enqueue_body_fetch(task.clone())
        .expect("open invalid remote reconstruction session");
    let mut chunk = wire::PayloadChunk {
        manifest_hash: HashOf::new(&invalid_manifest),
        index: 0,
        bytes: invalid_body,
        sender: 0,
        signature: Vec::new(),
    };
    chunk.signature = Signature::new(
        keys[0].private_key(),
        &chunk
            .signature_preimage(&service.context, &invalid_manifest)
            .expect("chunk preimage"),
    )
    .payload()
    .to_vec();
    let sender = service.context.roster[0].validator.clone();
    let authenticated =
        authenticate_payload_chunk(&service.context, &invalid_manifest, chunk, &sender)
            .expect("authenticate chunk committed by invalid manifest");

    assert_eq!(
        service
            .accept_authenticated_chunk(&task, authenticated)
            .expect("invalid remote reconstruction is not a local service failure"),
        AuthenticatedChunkDisposition::Rejected
    );
    assert_eq!(service.fetches[&task.id()].task, task);
    assert_eq!(
        service.fetch_by_manifest[&HashOf::new(&invalid_manifest)],
        task.id()
    );
    assert!(service.local_completions.is_empty());
    assert!(!service.output_guard.restart_required());

    service
        .complete_body_reconstruction_fetch(&task)
        .expect("the reducer retires the exact rejected reconstruction owner");
    assert!(service.fetches.is_empty());
    assert!(service.fetch_by_manifest.is_empty());
    assert!(!service.output_guard.restart_required());
}

#[test]
fn cancelling_unowned_fetch_fails_closed() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let (_, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyFetchTask::ordinary_for_test(43, tag, payload.manifest().clone());

    let error = service
        .cancel_body_fetch(&task)
        .expect_err("missing service ownership must fail closed");

    assert!(error.contains("has no service owner"));
    assert!(service.output_guard.restart_required());
}

#[test]
fn cancelling_fetch_with_overlapping_owners_fails_closed() {
    let (mut service, keys) = fixture();
    let _chunk_root = install_temporary_chunk_root(&mut service);
    allow_fixture_block_payload(&mut service.context);
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyFetchTask::ordinary_for_test(44, tag, payload.manifest().clone());
    let work_id = task.id();
    let manifest_hash = HashOf::new(payload.manifest());
    service
        .enqueue_body_fetch(task.clone())
        .expect("open exact live reconstruction session");
    service
        .local_completions
        .push_back(LocalCompletion::Reconstructed {
            task: task.clone(),
            manifest: payload.manifest().clone(),
            body: canonical_wire.into(),
        });

    let error = service
        .cancel_body_fetch(&task)
        .expect_err("overlapping service ownership must fail closed");

    assert!(error.contains("has conflicting service owners"));
    assert!(service.fetches.contains_key(&work_id));
    assert_eq!(
        service.fetch_by_manifest.get(&manifest_hash),
        Some(&work_id)
    );
    assert_eq!(service.local_completions.len(), 1);
    assert!(service.output_guard.restart_required());
}

#[test]
fn service_monotonically_upgrades_body_fetch_authority_in_both_orders() {
    let (mut service, keys) = fixture();
    let _chunk_root = install_temporary_chunk_root(&mut service);
    allow_fixture_block_payload(&mut service.context);
    let (_, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let ordinary = BodyFetchTask::ordinary_for_test(51, tag, payload.manifest().clone());
    let hybrid = certified_fetch_task(
        &service,
        51,
        tag,
        Some(payload.manifest().clone()),
        proposal.round,
        proposal.subject,
    );
    service
        .enqueue_body_fetch(ordinary)
        .expect("start manifest acquisition");
    service
        .enqueue_body_fetch(hybrid.clone())
        .expect("add certified authority");
    let live = service.fetches.get(&hybrid.id()).expect("hybrid owner");
    assert_eq!(live.task, hybrid);
    assert!(live.chunks.is_some());
    assert_eq!(
        service
            .fetch_by_manifest
            .get(&HashOf::new(payload.manifest())),
        Some(&hybrid.id())
    );

    let (mut service, keys) = fixture();
    let _chunk_root = install_temporary_chunk_root(&mut service);
    allow_fixture_block_payload(&mut service.context);
    let (_, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let certified = certified_fetch_task(&service, 52, tag, None, proposal.round, proposal.subject);
    let hybrid = certified_fetch_task(
        &service,
        52,
        tag,
        Some(payload.manifest().clone()),
        proposal.round,
        proposal.subject,
    );
    service
        .enqueue_body_fetch(certified)
        .expect("start certified acquisition");
    assert!(service.fetch_by_manifest.is_empty());
    service
        .enqueue_body_fetch(hybrid.clone())
        .expect("add manifest authority");
    let live = service.fetches.get(&hybrid.id()).expect("hybrid owner");
    assert_eq!(live.task, hybrid);
    assert!(live.chunks.is_some());
    assert_eq!(
        service
            .fetch_by_manifest
            .get(&HashOf::new(payload.manifest())),
        Some(&hybrid.id())
    );
}

#[test]
fn certified_completion_retires_exact_live_or_reconstructed_owner() {
    let (mut service, keys) = fixture();
    let _chunk_root = install_temporary_chunk_root(&mut service);
    allow_fixture_block_payload(&mut service.context);
    let (body, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let live_task = certified_fetch_task(
        &service,
        53,
        tag,
        Some(payload.manifest().clone()),
        proposal.round,
        proposal.subject,
    );
    service
        .enqueue_body_fetch(live_task.clone())
        .expect("start hybrid fetch");
    service
        .complete_certified_body_fetch(&live_task)
        .expect("certified response retires live owner");
    assert!(service.fetches.is_empty());
    assert!(service.fetch_by_manifest.is_empty());

    let queued_ordinary = BodyFetchTask::ordinary_for_test(54, tag, payload.manifest().clone());
    let queued_task = certified_fetch_task(
        &service,
        54,
        tag,
        Some(payload.manifest().clone()),
        proposal.round,
        proposal.subject,
    );
    service
        .local_completions
        .push_back(LocalCompletion::Reconstructed {
            task: queued_ordinary,
            manifest: payload.manifest().clone(),
            body: body.into(),
        });
    service
        .enqueue_body_fetch(queued_task.clone())
        .expect("queued reconstruction accepts certified upgrade");
    service
        .complete_certified_body_fetch(&queued_task)
        .expect("certified response retires queued reconstruction");
    assert!(service.local_completions.is_empty());
    assert!(!service.output_guard.restart_required());
}

#[test]
fn certified_completion_preflight_rejects_mismatched_task_without_owner_mutation() {
    let (mut service, keys) = fixture();
    let _chunk_root = install_temporary_chunk_root(&mut service);
    allow_fixture_block_payload(&mut service.context);
    let (_, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let live_task = certified_fetch_task(
        &service,
        55,
        tag,
        Some(payload.manifest().clone()),
        proposal.round,
        proposal.subject,
    );
    service
        .enqueue_body_fetch(live_task.clone())
        .expect("start exact hybrid fetch");
    let mismatched_tag = EventTag::new(
        tag.height(),
        tag.view(),
        Generation::new(tag.generation().get().saturating_add(1)),
    );
    let mismatched = certified_fetch_task(
        &service,
        55,
        mismatched_tag,
        Some(payload.manifest().clone()),
        proposal.round,
        proposal.subject,
    );
    let manifest_hash = HashOf::new(payload.manifest());

    let error = service
        .complete_certified_body_fetch(&mismatched)
        .expect_err("a different executor task cannot retire the live service owner");

    assert!(error.contains("differs from executor ownership"));
    assert_eq!(
        service
            .fetches
            .get(&live_task.id())
            .map(|fetch| &fetch.task),
        Some(&live_task),
    );
    assert_eq!(
        service.fetch_by_manifest.get(&manifest_hash),
        Some(&live_task.id()),
    );
    assert!(service.local_completions.is_empty());
    assert!(
        !service.output_guard.restart_required(),
        "preflight rejection occurs before the guarded mutation boundary",
    );
}

#[test]
fn cancellation_rejects_a_different_task_without_consuming_exact_owner() {
    let (mut service, keys) = fixture();
    let _chunk_root = install_temporary_chunk_root(&mut service);
    allow_fixture_block_payload(&mut service.context);
    let (_, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyFetchTask::ordinary_for_test(55, tag, payload.manifest().clone());
    service
        .enqueue_body_fetch(task.clone())
        .expect("start exact fetch");
    let wrong = BodyFetchTask::ordinary_for_test(
        55,
        EventTag::new(
            service.context.height,
            proposal.round.view,
            Generation::new(service.context.height + 1),
        ),
        payload.manifest().clone(),
    );

    let error = service
        .cancel_body_fetch(&wrong)
        .expect_err("different task identity must fail closed");

    assert!(error.contains("differs from executor ownership"));
    assert!(service.fetches.contains_key(&task.id()));
    assert_eq!(
        service
            .fetch_by_manifest
            .get(&HashOf::new(payload.manifest())),
        Some(&task.id())
    );
    assert!(service.output_guard.restart_required());
}

#[test]
fn corrupt_manifest_index_is_preserved_and_fails_closed_before_cancellation() {
    let (mut service, keys) = fixture();
    let _chunk_root = install_temporary_chunk_root(&mut service);
    allow_fixture_block_payload(&mut service.context);
    let (_, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyFetchTask::ordinary_for_test(56, tag, payload.manifest().clone());
    service
        .enqueue_body_fetch(task.clone())
        .expect("start exact fetch");
    let manifest_hash = HashOf::new(payload.manifest());
    let innocent_owner = EffectWorkId::for_test(999);
    service
        .fetch_by_manifest
        .insert(manifest_hash, innocent_owner);

    let error = service
        .cancel_body_fetch(&task)
        .expect_err("corrupt manifest ownership must fail closed");

    assert!(error.contains("mismatched manifest owner"));
    assert_eq!(
        service.fetch_by_manifest.get(&manifest_hash),
        Some(&innocent_owner)
    );
    assert!(service.fetches.contains_key(&task.id()));
    assert!(service.output_guard.restart_required());
}

#[test]
fn duplicate_queued_fetch_owners_fail_closed_without_consumption() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let (body, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyFetchTask::ordinary_for_test(57, tag, payload.manifest().clone());
    for _ in 0..2 {
        service
            .local_completions
            .push_back(LocalCompletion::Reconstructed {
                task: task.clone(),
                manifest: payload.manifest().clone(),
                body: body.clone().into(),
            });
    }

    let error = service
        .cancel_body_fetch(&task)
        .expect_err("duplicate queue ownership must fail closed");

    assert!(error.contains("duplicate queued reconstruction owners"));
    assert_eq!(service.local_completions.len(), 2);
    assert!(service.output_guard.restart_required());
}

#[test]
fn missing_orphan_and_wrong_manifest_indices_fail_closed_without_consumption() {
    let (mut service, keys) = fixture();
    let _chunk_root = install_temporary_chunk_root(&mut service);
    allow_fixture_block_payload(&mut service.context);
    let (_, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyFetchTask::ordinary_for_test(58, tag, payload.manifest().clone());
    service
        .enqueue_body_fetch(task.clone())
        .expect("start exact fetch");
    let manifest_hash = HashOf::new(payload.manifest());
    assert_eq!(
        service.fetch_by_manifest.remove(&manifest_hash),
        Some(task.id())
    );

    let error = service
        .cancel_body_fetch(&task)
        .expect_err("missing manifest index must fail closed");
    assert!(error.contains("mismatched manifest owner"));
    assert!(service.fetch_by_manifest.is_empty());
    assert!(service.fetches.contains_key(&task.id()));
    assert!(service.output_guard.restart_required());

    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let (_, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyFetchTask::ordinary_for_test(59, tag, payload.manifest().clone());
    let manifest_hash = HashOf::new(payload.manifest());
    service.fetch_by_manifest.insert(manifest_hash, task.id());

    let error = service
        .cancel_body_fetch(&task)
        .expect_err("orphan manifest index must fail closed");
    assert!(error.contains("orphaned manifest owner"));
    assert_eq!(
        service.fetch_by_manifest.get(&manifest_hash),
        Some(&task.id())
    );
    assert!(service.fetches.is_empty());
    assert!(service.output_guard.restart_required());

    let (mut service, keys) = fixture();
    let _chunk_root = install_temporary_chunk_root(&mut service);
    allow_fixture_block_payload(&mut service.context);
    let (_, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyFetchTask::ordinary_for_test(60, tag, payload.manifest().clone());
    service
        .enqueue_body_fetch(task.clone())
        .expect("start exact fetch");
    let manifest_hash = HashOf::new(payload.manifest());
    let wrong_owner = EffectWorkId::for_test(1_000);
    service.fetch_by_manifest.insert(manifest_hash, wrong_owner);

    let error = service
        .cancel_body_fetch(&task)
        .expect_err("wrong manifest index must fail closed");
    assert!(error.contains("mismatched manifest owner"));
    assert_eq!(
        service.fetch_by_manifest.get(&manifest_hash),
        Some(&wrong_owner)
    );
    assert!(service.fetches.contains_key(&task.id()));
    assert!(service.output_guard.restart_required());
}

#[test]
fn io_queue_cancellation_frees_capacity_without_reordering_retained_work() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let (_, _, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let sign = |id| V2IoCommand::Sign {
        task: ConsensusSignTask::for_test(
            id,
            tag,
            super::super::v2::SignRequest::Proposal(proposal.clone()),
        ),
        restore_outbound_payload: false,
    };
    let (command_tx, command_rx, admission) = test_io_command_channel(2);

    command_tx
        .try_send(sign(1))
        .expect("queue first signing task");
    command_tx
        .try_send(sign(2))
        .expect("queue retained signing task");
    assert!(matches!(
        command_tx.try_send(sign(3)),
        Err(V2IoTrySendError::Full(_))
    ));
    assert!(
        command_tx
            .cancel(EffectWorkId::for_test(1), V2IoCancellableKind::Sign)
            .expect("cancel queued signing task")
    );
    assert_eq!(admission.queued.load(AtomicOrdering::Acquire), 1);
    command_tx
        .try_send(sign(3))
        .expect("reclaimed slot accepts current-view work");

    for expected in [2, 3] {
        let command = command_rx.try_recv().expect("retained queued command");
        let work_id = command.work_id().expect("signing work identifier");
        assert_eq!(work_id, EffectWorkId::for_test(expected));
        command_rx.complete_work(work_id);
        command_tx.acknowledge_completion(work_id);
    }
    assert!(matches!(
        command_rx.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    assert_eq!(admission.queued.load(AtomicOrdering::Acquire), 0);

    let durable = DurableBodyReceipt::for_test(
        service.context.id(),
        proposal.round,
        proposal.subject,
        HashOf::new(&proposal.manifest),
    );
    let validation = BodyValidationTask::for_test(4, durable);
    let validation_id = validation.id();
    let (command_tx, command_rx, admission) = test_io_command_channel(1);
    let (_completion_tx, completion_rx) = mpsc::sync_channel(1);
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: None,
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission: Arc::clone(&admission),
    });
    service
        .io()
        .expect("synthetic validation queue")
        .enqueue(V2IoCommand::Validate(validation))
        .expect("queue stale validation");
    service
        .cancel_body_validation(validation_id)
        .expect("production callback cancels queued validation");
    assert!(matches!(
        command_rx.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    assert_eq!(admission.queued.load(AtomicOrdering::Acquire), 0);
    drop(service.io.take());
}

#[test]
fn io_queue_reports_active_store_cancellation_as_retained() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let (body, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = BodyStoreTask::for_test(5, tag, payload.manifest().clone(), body);
    let work_id = task.id();
    let (command_tx, command_rx, admission) = test_io_command_channel(1);

    command_tx
        .try_send(V2IoCommand::Store(task))
        .expect("queue body store");
    let active = command_rx.try_recv().expect("activate body store");
    assert_eq!(active.work_id(), Some(work_id));
    assert!(
        !command_tx
            .cancel(work_id, V2IoCancellableKind::Store)
            .expect("active body store remains owned")
    );
    assert_eq!(
        command_tx.queue.lock().work[&work_id].state,
        V2IoWorkState::Active
    );

    command_rx.complete_work(work_id);
    assert!(
        !command_tx
            .cancel(work_id, V2IoCancellableKind::Store)
            .expect("completion-pending body store remains owned")
    );
    assert_eq!(
        command_tx.queue.lock().work[&work_id].state,
        V2IoWorkState::CompletionPending
    );
    command_tx.acknowledge_completion(work_id);
    assert!(command_tx.queue.lock().work.is_empty());
    assert_eq!(admission.queued.load(AtomicOrdering::Acquire), 0);
}

#[test]
fn io_queue_rejects_cancellation_without_tracked_ownership() {
    let (command_tx, _command_rx, _admission) = test_io_command_channel(1);
    let missing = EffectWorkId::for_test(6);

    let error = command_tx
        .cancel(missing, V2IoCancellableKind::Store)
        .expect_err("missing work ownership must not look active");

    assert!(error.contains("has no tracked owner"));
    assert!(command_tx.queue.lock().work.is_empty());
}

#[test]
fn io_queue_validation_identity_is_only_work_id_and_durable_receipt() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let (_, _, proposal) = proposal_body_and_payload(&service.context, &keys);
    let durable = DurableBodyReceipt::for_test(
        service.context.id(),
        proposal.round,
        proposal.subject,
        HashOf::new(&proposal.manifest),
    );
    let exact = BodyValidationTask::for_test(8, durable.clone());
    let conflicting = BodyValidationTask::for_test(
        8,
        DurableBodyReceipt::for_test(
            service.context.id(),
            proposal.round,
            proposal.subject,
            HashOf::from_untyped_unchecked(Hash::new(b"conflicting durable manifest")),
        ),
    );
    let (command_tx, command_rx, admission) = test_io_command_channel(1);

    command_tx
        .try_send(V2IoCommand::Validate(exact.clone()))
        .expect("queue immutable validation");
    command_tx
        .try_send(V2IoCommand::Validate(exact.clone()))
        .expect("coalesce exact immutable retransmission");
    assert_eq!(admission.queued.load(AtomicOrdering::Acquire), 1);
    assert!(matches!(
        command_tx.try_send(V2IoCommand::Validate(conflicting)),
        Err(V2IoTrySendError::ConflictingWorkId { work_id })
            if work_id == EffectWorkId::for_test(8)
    ));

    let command = command_rx.try_recv().expect("single validation command");
    let work_id = command.work_id().expect("validation work identifier");
    assert_eq!(work_id, EffectWorkId::for_test(8));
    command_tx
        .try_send(V2IoCommand::Validate(exact))
        .expect("coalesce immutable validation while active");
    command_rx.complete_work(work_id);
    command_tx.acknowledge_completion(work_id);
    assert!(command_tx.queue.lock().work.is_empty());
}

#[test]
fn io_queue_duplicate_apply_coalesces_and_conflicting_work_id_fails_closed() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let (_, _, proposal) = proposal_body_and_payload(&service.context, &keys);
    let durable = DurableBodyReceipt::for_test(
        service.context.id(),
        proposal.round,
        proposal.subject,
        HashOf::new(&proposal.manifest),
    );
    let validated = ValidatedBodyReceipt::for_test(durable);
    let certificate = wire::QuorumCertificate {
        round: proposal.round,
        proposal_round: proposal.round,
        phase: wire::GlobalPhase::Commit,
        subject: proposal.subject,
        execution_commitment: validated.execution_commitment(),
        signers: vec![0, 1, 2],
        aggregate_signature: vec![1],
    };
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let task = ApplyTask::for_test(
        7,
        tag,
        proposal.subject,
        certificate.clone(),
        validated.clone(),
    );
    let conflicting = ApplyTask::for_test(
        7,
        EventTag::new(
            service.context.height,
            proposal.round.view + 1,
            Generation::new(service.context.height),
        ),
        proposal.subject,
        certificate,
        validated,
    );
    let (command_tx, command_rx, admission) = test_io_command_channel(1);

    command_tx
        .try_send(V2IoCommand::Apply(task.clone()))
        .expect("queue exact apply");
    command_tx
        .try_send(V2IoCommand::Apply(task.clone()))
        .expect("coalesce queued exact apply retransmission");
    assert_eq!(admission.queued.load(AtomicOrdering::Acquire), 1);
    assert!(matches!(
        command_tx.try_send(V2IoCommand::Apply(conflicting)),
        Err(V2IoTrySendError::ConflictingWorkId { work_id })
            if work_id == EffectWorkId::for_test(7)
    ));

    let command = command_rx.try_recv().expect("single coalesced apply");
    let work_id = command.work_id().expect("apply work identifier");
    assert_eq!(work_id, EffectWorkId::for_test(7));
    assert!(matches!(command, V2IoCommand::Apply(_)));
    command_tx
        .try_send(V2IoCommand::Apply(task.clone()))
        .expect("coalesce exact retransmission while apply is active");
    command_rx.complete_work(work_id);
    command_tx
        .try_send(V2IoCommand::Apply(task.clone()))
        .expect("coalesce exact retransmission while completion is pending");
    assert!(matches!(
        command_rx.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    drop(command_rx);
    command_tx.acknowledge_completion(work_id);
    assert!(command_tx.queue.lock().work.is_empty());
}

#[test]
fn selected_serve_target_waits_for_complete_physical_prefix_and_excludes_later_ingress() {
    let (service, keys) = fixture_with_block_payload();
    let (_, _, proposal) = proposal_body_and_payload(&service.context, &keys);
    let request = authenticated_serve_request(
        &service.context,
        &keys[1],
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let requester = request.request().requester.clone();
    let via = service.context.roster[0].validator.clone();
    let later_source = service.context.roster[3].validator.clone();
    let mut route_fixture = NetworkReplyRouteTestFixture::new(via.clone());
    let route = route_fixture.mint_via(requester.clone(), via.clone());
    let (command_tx, _command_rx, _admission) = test_io_command_channel(4);
    let (ingress, _gate) = gated_fair_ingress(&service.context, &command_tx);
    let ordinary = |height, source: &PeerId| {
        InboundBlockMessage::from_transport(
            BlockMessage::V2(wire::ConsensusMessageV2::new(
                wire::ConsensusMessageV2Payload::CommitCertificateRequest(
                    wire::CommitCertificateRequest {
                        protocol_version: wire::PROTOCOL_VERSION,
                        chain_id: service.context.chain_id.clone(),
                        context_id: service.context.id(),
                        height,
                        requester: source.clone(),
                        signature: vec![u8::try_from(height).unwrap_or(u8::MAX)],
                    },
                ),
            )),
            source.clone(),
            source.clone(),
        )
    };
    let predecessor_height = service.context.height.saturating_add(1);
    let later_height = service.context.height.saturating_add(2);

    assert!(matches!(
        ingress.try_push(ordinary(predecessor_height, &via)),
        Ok(FairV2IngressPushDisposition::Enqueued)
    ));
    assert!(matches!(
        ingress.try_push(certified_serve_inbound_with_route(
            request.request(),
            via.clone(),
            route,
        )),
        Ok(FairV2IngressPushDisposition::Enqueued)
    ));
    assert!(matches!(
        ingress.try_push(ordinary(later_height, &later_source)),
        Ok(FairV2IngressPushDisposition::Enqueued)
    ));
    let barrier = command_tx
        .serve_barrier()
        .expect("inspect selected Serve carrier")
        .expect("exact request owns the selected barrier");
    assert_eq!(barrier.carrier_ordinal(), 2);
    assert!(
        ingress
            .try_recv_if(|inbound| {
                matches!(
                    inbound.message(),
                    BlockMessage::V2(wire::ConsensusMessageV2 {
                        payload:
                            wire::ConsensusMessageV2Payload::CommitCertificateRequest(request),
                        ..
                    }) if request.height == later_height
                )
            })
            .is_none(),
        "a post-target occurrence cannot enter the selected Serve union"
    );
    assert!(
        ingress
            .try_recv_if(|inbound| {
                matches!(
                    inbound.message(),
                    BlockMessage::V2(wire::ConsensusMessageV2 {
                        payload:
                            wire::ConsensusMessageV2Payload::CertifiedBodyRequest(candidate),
                        ..
                    }) if HashOf::new(candidate) == request.request_hash()
                )
            })
            .is_none(),
        "a predicate which rejects the predecessor cannot select the exact target"
    );
    let predecessor = ingress
        .try_recv_if(|inbound| {
            matches!(
                inbound.message(),
                BlockMessage::V2(wire::ConsensusMessageV2 {
                    payload:
                        wire::ConsensusMessageV2Payload::CommitCertificateRequest(candidate),
                    ..
                }) if candidate.height == predecessor_height
            )
        })
        .expect("the finite frozen predecessor remains separately serviceable");
    assert!(matches!(
        predecessor.message(),
        BlockMessage::V2(wire::ConsensusMessageV2 {
            payload: wire::ConsensusMessageV2Payload::CommitCertificateRequest(candidate),
            ..
        }) if candidate.height == predecessor_height
    ));

    let mut prepared = None;
    let mut target = ingress
        .try_recv_if(|inbound| {
            let is_target = matches!(
                inbound.message(),
                BlockMessage::V2(wire::ConsensusMessageV2 {
                    payload: wire::ConsensusMessageV2Payload::CertifiedBodyRequest(candidate),
                    ..
                }) if HashOf::new(candidate) == request.request_hash()
            );
            if is_target {
                prepared = Some(
                    command_tx
                        .prepare_reserved_serve(
                            CertifiedServeOwnerKey::Roster(requester.clone()),
                            request.clone(),
                        )
                        .expect("prepare exact selected Serve target"),
                );
            }
            is_target
        })
        .expect("the exact target becomes eligible after its frozen prefix drains");
    let admission = prepared.expect("target predicate prepared its exact reservation");
    let ownership = target
        .take_ingress_ownership()
        .expect("selected target retains fair ownership");
    let (_, _, reply_routes) = target.into_message_sender_and_reply_routes();
    assert!(matches!(
        command_tx
            .commit_serve(
                &admission,
                reply_routes.expect("selected target retains its reply route"),
                ownership,
            )
            .expect("commit selected Serve target"),
        CertifiedServeCommit::Queued
    ));
    assert_eq!(ingress.len(), 1);
}

#[test]
fn selected_serve_physical_carrier_precedes_reactivated_older_leader_lifecycle() {
    let (service, keys) = fixture_with_block_payload();
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let request = authenticated_serve_request(
        &service.context,
        &keys[1],
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let response = certified_serve_response(
        &request,
        payload.manifest().clone(),
        canonical_wire,
        &keys[0],
    );
    let requester = request.request().requester.clone();
    let via = service.context.roster[0].validator.clone();
    let proposer = service.context.roster
        [usize::try_from(proposal.proposer).expect("fixture proposer index fits usize")]
    .validator
    .clone();
    let leader_message = BlockMessage::V2(wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::Proposal(proposal.clone()),
    ));
    let BlockMessage::V2(leader_envelope) = &leader_message else {
        unreachable!("leader fixture is a v2 envelope");
    };

    let (command_tx, command_rx, _admission) = test_io_command_channel(4);
    let leader_scheduler_ordinal = (1_u128..=41)
        .map(|expected| {
            let ordinal = command_tx
                .queue
                .lifecycle_ordinals
                .reserve_one()
                .expect("reserve the pre-restart shared lifecycle prefix");
            assert_eq!(ordinal, expected);
            ordinal
        })
        .last()
        .expect("the shared prefix is non-empty");
    let ingress = FairV2Ingress::new(
        128,
        128 * 1024 * 1024,
        64 * 1024 * 1024,
        8 * 1024 * 1024,
        8 * 1024 * 1024,
    );
    let roster = service
        .context
        .roster
        .iter()
        .map(|entry| entry.validator.clone())
        .collect::<BTreeSet<_>>();
    ingress
        .configure_roster_for_context(
            roster.iter().cloned(),
            &service.context.chain_id,
            service.context.da_layout,
        )
        .expect("configure the combined Serve/leader ingress");
    ingress.require_certified_serve_gate();
    ingress.require_leader_wire_lifecycle_gate();

    let (identity, slot) = {
        let state = ingress.state.lock();
        match super::super::fair_v2_ingress_leader_wire_identity(
            &state,
            &leader_message,
            &proposer,
            Hash::new(leader_envelope.encode()),
        ) {
            super::super::FairV2IngressLeaderWireDerivation::Exact { identity, slot } => {
                (identity, slot)
            }
            _ => panic!("proposal fixture must derive one exact leader lifecycle"),
        }
    };
    let source_class = identity.phase.source_class();
    let leader_token = super::super::FairV2IngressLeaderWireToken {
        identity,
        slot,
        admission_ordinal: 7,
        scheduler_ordinal: leader_scheduler_ordinal,
        source_class,
    };
    assert_eq!(leader_token.scheduler_ordinal(), 41);

    let directory = TempDir::new().expect("temporary combined ingress gate");
    let wal_path = directory.path().join("serve-leader-order.wal");
    let owner = [0xA9; 32];
    let capacity =
        super::super::serviced_candidate_store::LeaderWireLifecycleStoreGate::derived_capacity(
            roster.len(),
            service.context.da_layout.max_chunk_count,
        )
        .expect("derive finite leader lifecycle capacity");
    let recovery_authority =
        super::super::serviced_candidate_store::LeaderWireRecoveryAuthority::from_replayed_adapter(
            service.context.id(),
            service.context.height,
            owner,
            0,
            false,
        );
    let (leader_gate, _) =
        super::super::serviced_candidate_store::LeaderWireLifecycleStoreGate::open(
            &wal_path,
            service.context.id(),
            service.context.height,
            owner,
            roster.clone(),
            capacity,
            service.context.da_layout.max_chunk_count,
            recovery_authority,
            &[],
            &[],
        )
        .expect("open pre-restart leader lifecycle gate");
    leader_gate
        .reserve(leader_token.clone())
        .expect("reserve the pre-restart leader lifecycle");
    drop(leader_gate);

    let recovery_authority =
        super::super::serviced_candidate_store::LeaderWireRecoveryAuthority::from_replayed_adapter(
            service.context.id(),
            service.context.height,
            owner,
            0,
            false,
        );
    let (leader_gate, restore) =
        super::super::serviced_candidate_store::LeaderWireLifecycleStoreGate::open(
            &wal_path,
            service.context.id(),
            service.context.height,
            owner,
            roster,
            capacity,
            service.context.da_layout.max_chunk_count,
            recovery_authority,
            &[],
            &[],
        )
        .expect("restore the dormant leader lifecycle");
    assert_eq!(restore.records().len(), 1);
    assert_eq!(
        restore.records()[0].status(),
        super::super::serviced_candidate_store::LeaderWireLifecycleStatus::Dormant
    );
    let serve_gate = CertifiedServeIngressGate {
        queue: Arc::clone(&command_tx.queue),
    };
    ingress
        .bind_certified_serve_gate(serve_gate.clone())
        .expect("bind the real Serve ingress gate");
    ingress
        .bind_leader_wire_lifecycle_gate(
            Arc::clone(&leader_gate),
            restore,
            command_tx.queue.lifecycle_ordinals.clone(),
            service.context.id(),
            service.context.height,
        )
        .expect("bind the restored leader lifecycle to the shared source");
    ingress
        .open()
        .expect("open the combined production ingress");

    let mut route_fixture = NetworkReplyRouteTestFixture::new(via.clone());
    let route = route_fixture.mint_via(requester.clone(), via.clone());
    assert!(matches!(
        ingress.try_push(certified_serve_inbound_with_route(
            request.request(),
            via,
            route,
        )),
        Ok(FairV2IngressPushDisposition::Enqueued)
    ));
    let serve_barrier = serve_gate
        .selected_barrier()
        .expect("inspect the bound Serve gate")
        .expect("the exact Serve request owns the selected barrier");
    assert_eq!(serve_barrier.scheduler_ordinal(), 42);
    assert_eq!(serve_barrier.carrier_ordinal(), 8);

    assert!(matches!(
        ingress.try_push(InboundBlockMessage::new(leader_message, Some(proposer),)),
        Ok(FairV2IngressPushDisposition::Enqueued)
    ));
    let leader_carrier_ordinal = {
        let state = ingress.state.lock();
        let record = state
            .leader_wire_lifecycles
            .get(&leader_token.slot)
            .expect("reactivated leader lifecycle remains indexed");
        assert_eq!(
            record.status,
            super::super::FairV2IngressLeaderWireStatus::Ingress
        );
        assert_eq!(record.token, leader_token);
        state
            .lanes
            .values()
            .flat_map(|lane| lane.entries.iter())
            .find(|entry| entry.leader_wire_token.as_ref() == Some(&leader_token))
            .expect("reactivated leader owns one exact physical carrier")
            .admission_ordinal
    };
    assert_eq!(leader_carrier_ordinal, 9);
    assert!(
        serve_barrier.scheduler_ordinal() > leader_token.scheduler_ordinal(),
        "the retained leader scheduler identity is older than the selected Serve identity"
    );
    assert!(
        serve_barrier.carrier_ordinal() < leader_carrier_ordinal,
        "the selected Serve occurrence owns the earlier physical position"
    );
    assert_eq!(
        leader_gate
            .earliest_ingress_scheduler_ordinal()
            .expect("inspect durable leader selector"),
        Some(leader_token.scheduler_ordinal())
    );

    assert!(
        ingress
            .try_recv_if_checked(|inbound| {
                matches!(
                    inbound.message(),
                    BlockMessage::V2(wire::ConsensusMessageV2 {
                        payload: wire::ConsensusMessageV2Payload::Proposal(candidate),
                        ..
                    }) if candidate.round == proposal.round
                        && candidate.subject == proposal.subject
                )
            })
            .expect("checked selector preserves both durable gates")
            .is_none(),
        "an older retained scheduler identity cannot cross the earlier Serve carrier"
    );

    let (admission, committed) = drain_and_commit_gated_serve(
        &ingress,
        &command_tx,
        CertifiedServeOwnerKey::Roster(requester),
        &request,
    );
    assert!(matches!(committed, CertifiedServeCommit::Queued));
    assert!(
        serve_gate
            .selected_barrier()
            .expect("inspect Serve gate after physical retirement")
            .is_none()
    );
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::Serve {
            lifecycle_id,
            ..
        }) if lifecycle_id == admission.lifecycle_id
    ));
    command_rx
        .complete_serve_response(admission.lifecycle_id, &response)
        .expect("seal exact Serve response before later leader I/O");
    command_tx
        .acknowledge_serve_completion(
            admission.lifecycle_id,
            V2IoServeTerminal::Response(response),
        )
        .expect("retain the drained logical request as a terminal tombstone");
    assert!(
        command_tx.queue.lock().serves.is_empty(),
        "acknowledged Serve leaves no recreatable live lifecycle"
    );

    let mut leader = ingress
        .try_recv_if_checked(|inbound| {
            matches!(
                inbound.message(),
                BlockMessage::V2(wire::ConsensusMessageV2 {
                    payload: wire::ConsensusMessageV2Payload::Proposal(candidate),
                    ..
                }) if candidate.round == proposal.round
                    && candidate.subject == proposal.subject
            )
        })
        .expect("checked leader dequeue validates the exact durable carrier")
        .expect("leader follows after the selected Serve retires");
    let mut ownership = leader
        .take_ingress_ownership()
        .expect("leader retains its exact fair-ingress ownership");
    assert_eq!(ownership.leader_wire_token(), Some(&leader_token));
    ingress
        .bind_leader_wire_runtime_ownership(&mut ownership)
        .expect("bind the exact leader carrier to runtime");
    let runtime = ownership
        .leader_wire_runtime_receipt()
        .expect("leader runtime receipt is installed");
    assert_eq!(runtime.token(), &leader_token);
    ingress
        .mark_leader_wire_volatile_terminal(runtime)
        .expect("retire the validated leader runtime owner");
    command_tx
        .try_send_as(
            V2IoAdmissionClass::Control,
            V2IoCommand::LoadCandidate {
                acquisition_id: LockedCandidateAcquisitionId(720),
                subject: proposal.subject,
            },
        )
        .expect("leader-caused I/O becomes admissible only after Serve terminalization");
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::LoadCandidate {
            acquisition_id: LockedCandidateAcquisitionId(720),
            ..
        })
    ));
}

#[test]
fn fair_ingress_exact_ticket_coalesces_and_commits_before_later_io_producers() {
    let (service, keys) = fixture_with_block_payload();
    let (_, _, proposal) = proposal_body_and_payload(&service.context, &keys);
    let request = authenticated_serve_request(
        &service.context,
        &keys[1],
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let distinct = authenticated_serve_request(
        &service.context,
        &keys[2],
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let requester = request.request().requester.clone();
    let distinct_requester = distinct.request().requester.clone();
    let via = service.context.roster[0].validator.clone();
    let distinct_via = service.context.roster[3].validator.clone();
    let mut route_fixture = NetworkReplyRouteTestFixture::new(via.clone());
    let route = route_fixture.mint_via(requester.clone(), via.clone());
    let retry_route = route_fixture
        .redeliver(&route)
        .expect("mint exact retry route");
    let distinct_route = route_fixture.mint_via(distinct_requester.clone(), distinct_via.clone());
    let (command_tx, command_rx, _admission) = test_io_command_channel(4);
    let (ingress, gate) = gated_fair_ingress(&service.context, &command_tx);

    let before = fair_ingress_accounting_snapshot(&ingress);
    assert!(matches!(
        ingress.try_push(certified_serve_inbound_with_route(
            request.request(),
            via.clone(),
            route,
        )),
        Ok(FairV2IngressPushDisposition::Enqueued)
    ));
    let admitted = fair_ingress_accounting_snapshot(&ingress);
    assert_eq!(admitted.last_admission_ordinal, 1);
    assert_eq!(admitted.len, 1);
    assert!(
        admitted
            .lanes
            .iter()
            .flat_map(|lane| &lane.entries)
            .all(|entry| { entry.admission_ordinal == 1 && entry.owns_certified_serve_ticket })
    );
    {
        let state = command_tx.queue.lock();
        let reservation = state
            .serve_ingress_reservation
            .as_ref()
            .expect("selector-visible exact request owns its future-slot ticket");
        assert_eq!(
            reservation.state,
            CertifiedServeIngressReservationState::Provisional
        );
        assert_eq!(reservation.projection.request_hash, request.request_hash());
        assert_eq!(reservation.lifecycle_id.admission_ordinal, 1);
        assert_eq!(
            reservation.lifecycle_id.request_hash,
            request.request_hash()
        );
        assert_eq!(state.next_serve_ingress_reservation_ordinal, 1);
        assert_eq!(state.next_serve_admission_ordinal, 1);
    }
    assert_eq!(
        command_tx
            .serve_barrier_request_hash()
            .expect("provisional target is runner-visible"),
        Some(request.request_hash())
    );
    let first_barrier = command_tx
        .serve_barrier()
        .expect("inspect exact actor-global barrier")
        .expect("provisional target retains its barrier");
    assert_eq!(first_barrier.scheduler_ordinal(), 1);
    assert_eq!(first_barrier.carrier_ordinal(), 1);
    let stale_carrier = CertifiedServeBarrier {
        carrier_ordinal: first_barrier
            .carrier_ordinal()
            .checked_add(1)
            .expect("fixture carrier has a successor"),
        ..first_barrier
    };
    assert!(
        command_tx
            .claim_serve_runtime_episode(stale_carrier)
            .expect_err("a different physical carrier cannot claim this exact ticket")
            .contains("changed barrier identity")
    );
    assert!(
        command_tx
            .claim_serve_runtime_episode(first_barrier)
            .expect("claim the bounded predecessor episode")
    );
    assert!(
        !command_tx
            .claim_serve_runtime_episode(first_barrier)
            .expect("same ticket cannot reopen its episode")
    );

    assert!(matches!(
        ingress.try_push(certified_serve_inbound_with_route(
            request.request(),
            via.clone(),
            retry_route,
        )),
        Ok(FairV2IngressPushDisposition::Coalesced)
    ));
    assert_eq!(
        fair_ingress_accounting_snapshot(&ingress),
        admitted,
        "coalescing must retain the ticket, ordinal, and every capacity owner"
    );
    assert_eq!(
        command_tx
            .serve_barrier()
            .expect("exact retry retains the selected barrier"),
        Some(first_barrier)
    );
    assert!(
        !command_tx
            .claim_serve_runtime_episode(first_barrier)
            .expect("carrier retry retains the currently claimed episode turn")
    );
    {
        let state = command_tx.queue.lock();
        assert_eq!(state.next_serve_ingress_reservation_ordinal, 1);
        assert_eq!(
            state
                .serve_ingress_reservation
                .as_ref()
                .map(|reservation| reservation.projection.request_hash),
            Some(request.request_hash())
        );
    }

    assert!(matches!(
        ingress.try_push(certified_serve_inbound_with_route(
            distinct.request(),
            distinct_via,
            distinct_route,
        )),
        Ok(FairV2IngressPushDisposition::Enqueued)
    ));
    {
        let state = command_tx.queue.lock();
        assert_eq!(state.next_serve_ingress_reservation_ordinal, 2);
        assert_eq!(
            state
                .serve_ingress_reservation
                .as_ref()
                .map(|reservation| reservation.projection.request_hash),
            Some(request.request_hash()),
            "the first live fair carrier remains the selected exact target"
        );
        assert_eq!(state.serve_ingress_waiters.len(), 1);
        assert_eq!(state.next_serve_admission_ordinal, 2);
    }
    assert!(
        command_tx
            .queue
            .try_begin_producer_episode()
            .expect("inspect target priority")
            .is_none(),
        "an admitted exact target precedes every later local producer episode"
    );
    assert!(matches!(
        command_tx.try_send_as(
            V2IoAdmissionClass::Control,
            V2IoCommand::LoadCandidate {
                acquisition_id: LockedCandidateAcquisitionId(90),
                subject: proposal.subject,
            },
        ),
        Err(V2IoTrySendError::Full(_))
    ));

    let mut prepared = None;
    let mut popped = ingress
        .try_recv_if(|_| {
            prepared = Some(
                command_tx
                    .prepare_reserved_serve(
                        CertifiedServeOwnerKey::Roster(requester.clone()),
                        request.clone(),
                    )
                    .expect("predicate-time preparation promotes the exact ticket"),
            );
            true
        })
        .expect("prepared exact target drains first");
    let admission = prepared.expect("predicate retained the promoted admission");
    let ingress_ownership = popped
        .take_ingress_ownership()
        .expect("dequeued target retains exact fair ownership");
    let (_, _, reply_routes) = popped.into_message_sender_and_reply_routes();
    assert!(matches!(
        command_tx
            .commit_serve(
                &admission,
                reply_routes.expect("target retains its authenticated reply route"),
                ingress_ownership,
            )
            .expect("commit promoted exact ticket"),
        CertifiedServeCommit::Queued
    ));
    {
        let state = command_tx.queue.lock();
        assert_eq!(
            state
                .serve_ingress_reservation
                .as_ref()
                .map(|reservation| reservation.projection.request_hash),
            Some(distinct.request_hash()),
            "committing one target atomically promotes the next live waiter"
        );
        assert!(state.serve_barrier.is_none());
        assert_eq!(
            state.next_serve_ingress_reservation_ordinal, 2,
            "promotion moves a frozen waiter without minting a replacement"
        );
        assert_eq!(state.next_serve_admission_ordinal, 2);
    }
    assert!(
        command_tx
            .queue
            .try_begin_producer_episode()
            .expect("inspect second target priority")
            .is_none(),
        "the promoted waiter precedes every later local producer episode"
    );

    let mut distinct_prepared = None;
    let mut distinct_popped = ingress
        .try_recv_if(|_| {
            distinct_prepared = Some(
                command_tx
                    .prepare_reserved_serve(
                        CertifiedServeOwnerKey::Roster(distinct_requester.clone()),
                        distinct.clone(),
                    )
                    .expect("prepare the promoted exact waiter"),
            );
            true
        })
        .expect("promoted exact waiter drains second");
    let distinct_admission = distinct_prepared.expect("predicate retained the second admission");
    let distinct_ownership = distinct_popped
        .take_ingress_ownership()
        .expect("second target retains exact fair ownership");
    let (_, _, distinct_routes) = distinct_popped.into_message_sender_and_reply_routes();
    assert!(matches!(
        command_tx
            .commit_serve(
                &distinct_admission,
                distinct_routes.expect("second target retains its authenticated route"),
                distinct_ownership,
            )
            .expect("commit promoted exact waiter"),
        CertifiedServeCommit::Queued
    ));
    {
        let state = command_tx.queue.lock();
        assert!(state.serve_ingress_reservation.is_none());
        assert_eq!(
            state.serve_ingress_waiters.len(),
            0,
            "drained physical tickets retire while logical Serve owners remain indexed"
        );
        assert_eq!(state.next_serve_admission_ordinal, 2);
    }

    let producer_episode = command_tx
        .queue
        .try_begin_producer_episode()
        .expect("open post-target producer episode")
        .expect("committed target releases local producers");
    command_tx
        .try_send_as(
            V2IoAdmissionClass::Control,
            V2IoCommand::LoadCandidate {
                acquisition_id: LockedCandidateAcquisitionId(91),
                subject: proposal.subject,
            },
        )
        .expect("later local work queues behind the committed Serve target");
    {
        let state = command_tx.queue.lock();
        assert!(matches!(
            state.commands.front(),
            Some(V2IoCommand::Serve { lifecycle_id, .. })
                if *lifecycle_id == admission.lifecycle_id
        ));
        assert!(matches!(
            state.commands.get(1),
            Some(V2IoCommand::Serve { lifecycle_id, .. })
                if *lifecycle_id == distinct_admission.lifecycle_id
        ));
        assert!(matches!(
            state.commands.get(2),
            Some(V2IoCommand::LoadCandidate {
                acquisition_id: LockedCandidateAcquisitionId(91),
                ..
            })
        ));
    }
    drop(producer_episode);
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::Serve { lifecycle_id, .. })
            if lifecycle_id == admission.lifecycle_id
    ));
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::Serve { lifecycle_id, .. })
            if lifecycle_id == distinct_admission.lifecycle_id
    ));
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::LoadCandidate {
            acquisition_id: LockedCandidateAcquisitionId(91),
            ..
        })
    ));

    ingress.close();
    ingress
        .unbind_certified_serve_gate(&gate)
        .expect("retire test gate before queue teardown");
    assert_eq!(before.last_admission_ordinal, 0);
}

#[test]
fn drained_exact_retransmission_gets_fresh_scheduler_ordinal() {
    let (service, keys) = fixture_with_block_payload();
    let (_, _, proposal) = proposal_body_and_payload(&service.context, &keys);
    let request = authenticated_serve_request(
        &service.context,
        &keys[1],
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let requester = request.request().requester.clone();
    let via = service.context.roster[0].validator.clone();
    let mut routes = NetworkReplyRouteTestFixture::new(via.clone());
    let first_route = routes.mint_via(requester.clone(), via.clone());
    let retry_route = routes
        .redeliver(&first_route)
        .expect("mint post-drain exact retransmission route");
    let (command_tx, _command_rx, _admission) = test_io_command_channel(4);
    let (ingress, gate) = gated_fair_ingress(&service.context, &command_tx);

    assert!(matches!(
        ingress.try_push(certified_serve_inbound_with_route(
            request.request(),
            via.clone(),
            first_route,
        )),
        Ok(FairV2IngressPushDisposition::Enqueued)
    ));
    let first_barrier = command_tx
        .serve_barrier()
        .expect("inspect first exact barrier")
        .expect("first carrier owns a barrier");
    assert_eq!(first_barrier.carrier_ordinal(), 1);
    assert!(
        command_tx
            .claim_serve_runtime_episode(first_barrier)
            .expect("claim first physical occurrence")
    );
    command_tx
        .finish_serve_runtime_episode_turn(first_barrier, false)
        .expect("seal the drained occurrence after its full predecessor recheck");
    assert!(
        !command_tx
            .claim_serve_runtime_episode(first_barrier)
            .expect("one physical occurrence cannot resurrect its sealed episode")
    );
    let (first_admission, first_commit) = drain_and_commit_gated_serve(
        &ingress,
        &command_tx,
        CertifiedServeOwnerKey::Roster(requester.clone()),
        &request,
    );
    assert!(matches!(first_commit, CertifiedServeCommit::Queued));
    assert_eq!(first_barrier.lifecycle_id(), first_admission.lifecycle_id);
    assert!(command_tx.queue.lock().serve_ingress_waiters.is_empty());

    assert!(matches!(
        ingress.try_push(certified_serve_inbound_with_route(
            request.request(),
            via,
            retry_route,
        )),
        Ok(FairV2IngressPushDisposition::Enqueued)
    ));
    let retry_barrier = command_tx
        .serve_barrier()
        .expect("inspect post-drain retransmission barrier")
        .expect("post-drain retransmission owns a fresh barrier");
    assert_eq!(retry_barrier.request_hash(), first_barrier.request_hash());
    assert!(retry_barrier.scheduler_ordinal() > first_barrier.scheduler_ordinal());
    assert_eq!(
        retry_barrier.lifecycle_id(),
        first_barrier.lifecycle_id(),
        "fresh physical scheduler ownership retains immutable logical lineage"
    );
    assert!(
        retry_barrier.carrier_ordinal() > first_barrier.carrier_ordinal(),
        "a drained exact retransmission receives a fresh physical carrier position"
    );
    assert!(
        command_tx
            .claim_serve_runtime_episode(retry_barrier)
            .expect("fresh physical occurrence owns its own bounded episode")
    );
    command_tx
        .finish_serve_runtime_episode_turn(retry_barrier, false)
        .expect("seal the retransmission occurrence independently");
    assert!(
        !command_tx
            .claim_serve_runtime_episode(retry_barrier)
            .expect("the retransmission cannot reopen its completed episode")
    );
    let (retry_admission, retry_commit) = drain_and_commit_gated_serve(
        &ingress,
        &command_tx,
        CertifiedServeOwnerKey::Roster(requester),
        &request,
    );
    assert_eq!(
        retry_admission.lifecycle_id, first_admission.lifecycle_id,
        "wire retransmission retains the logical Serve lifecycle/tombstone"
    );
    assert!(matches!(retry_commit, CertifiedServeCommit::Coalesced));

    ingress.close();
    ingress
        .unbind_certified_serve_gate(&gate)
        .expect("retire post-drain retransmission gate");
}

#[test]
fn checked_serve_dequeue_persistence_failure_retains_exact_entry() {
    let (service, keys) = fixture_with_block_payload();
    let context = service.context.clone();
    let (_, _, proposal) = proposal_body_and_payload(&context, &keys);
    let request = authenticated_serve_request(
        &context,
        &keys[1],
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let requester = request.request().requester.clone();
    let predecessor_source = context.roster[0].validator.clone();
    let serve_source = context.roster[1].validator.clone();
    let later_source = context.roster[3].validator.clone();
    let mut routes = NetworkReplyRouteTestFixture::new(serve_source.clone());
    let route = routes.mint_via(requester.clone(), serve_source.clone());
    let ordinary = |height, source: &PeerId| {
        InboundBlockMessage::from_transport(
            BlockMessage::V2(wire::ConsensusMessageV2::new(
                wire::ConsensusMessageV2Payload::CommitCertificateRequest(
                    wire::CommitCertificateRequest {
                        protocol_version: wire::PROTOCOL_VERSION,
                        chain_id: context.chain_id.clone(),
                        context_id: context.id(),
                        height,
                        requester: source.clone(),
                        signature: vec![u8::try_from(height).unwrap_or(u8::MAX)],
                    },
                ),
            )),
            source.clone(),
            source.clone(),
        )
    };
    let body_root = TempDir::new().expect("checked-dequeue body root");
    let serve_root = TempDir::new().expect("checked-dequeue Serve root");
    let body_store = V2BodyStore::open(body_root.path(), context.clone()).expect("open body store");
    let (command_tx, _command_rx, _admission) =
        persistent_test_io_command_channel(2, serve_root.path(), &context, &body_store)
            .expect("open checked-dequeue persistent queue");
    let (ingress, gate) = gated_fair_ingress(&context, &command_tx);

    assert!(matches!(
        ingress.try_push(ordinary(
            context.height.saturating_add(1),
            &predecessor_source,
        )),
        Ok(FairV2IngressPushDisposition::Enqueued)
    ));
    assert!(matches!(
        ingress.try_push(certified_serve_inbound_with_route(
            request.request(),
            serve_source,
            route,
        )),
        Ok(FairV2IngressPushDisposition::Enqueued)
    ));
    assert!(matches!(
        ingress.try_push(ordinary(context.height.saturating_add(2), &later_source)),
        Ok(FairV2IngressPushDisposition::Enqueued)
    ));
    let predecessor = ingress
        .try_recv_if(|inbound| {
            matches!(
                inbound.message(),
                BlockMessage::V2(wire::ConsensusMessageV2 {
                    payload:
                        wire::ConsensusMessageV2Payload::CommitCertificateRequest(request),
                    ..
                }) if request.height == context.height.saturating_add(1)
            )
        })
        .expect("drain the frozen physical predecessor before testing target publication");
    assert_eq!(predecessor.sender(), Some(&predecessor_source));
    let admitted = fair_ingress_accounting_snapshot(&ingress);
    assert_eq!(
        admitted.ready.len(),
        2,
        "fixture must cover the failing target and later ready source"
    );
    let barrier = command_tx
        .serve_barrier()
        .expect("inspect checked-dequeue barrier")
        .expect("exact carrier owns the checked-dequeue barrier");
    let temporary_state = serve_root
        .path()
        .join(CERTIFIED_SERVE_STATE_FILE)
        .with_extension("norito.tmp");
    let mut first_lifecycle = None;
    let error = ingress
        .try_recv_if_checked(|inbound| {
            let is_selected_serve = matches!(
                inbound.message(),
                BlockMessage::V2(wire::ConsensusMessageV2 {
                    payload: wire::ConsensusMessageV2Payload::CertifiedBodyRequest(candidate),
                    ..
                }) if HashOf::new(candidate) == request.request_hash()
            );
            if !is_selected_serve {
                return false;
            }
            let admission = command_tx
                .prepare_reserved_serve(
                    CertifiedServeOwnerKey::Roster(requester.clone()),
                    request.clone(),
                )
                .expect("prepare exact lifecycle before forcing drain persistence failure");
            first_lifecycle = Some(admission.lifecycle_id);
            fs::create_dir(&temporary_state).expect("block the atomic Serve-state temporary file");
            true
        })
        .expect_err("failed retirement publication retains the ingress entry");
    assert!(
        error.contains("failed to create Sumeragi v2 Serve temporary state"),
        "unexpected checked-dequeue error: {error}"
    );
    let lifecycle_id = first_lifecycle.expect("failed dequeue prepared one logical lifecycle");
    let retained = fair_ingress_accounting_snapshot(&ingress);
    assert_eq!(retained.ready, admitted.ready);
    assert_eq!(retained.pending_wire_owners, admitted.pending_wire_owners);
    assert_eq!(retained.lanes, admitted.lanes);
    assert_eq!(retained.len, admitted.len);
    assert_eq!(retained.bytes, admitted.bytes);
    {
        let state = command_tx.queue.lock();
        assert_eq!(
            state
                .serve_ingress_reservation
                .as_ref()
                .map(|reservation| (reservation.id.0, reservation.state)),
            Some((
                barrier.scheduler_ordinal(),
                CertifiedServeIngressReservationState::Prepared(lifecycle_id),
            )),
            "failed publication leaves the selected physical occurrence live"
        );
        assert_eq!(state.commands.len(), 1);
    }
    let persisted = command_tx
        .queue
        .serve_state_store
        .as_ref()
        .expect("fixture retains its Serve state store")
        .load(&context)
        .expect("reload pre-drain durable snapshot");
    assert!(
        persisted
            .ingress_waiters
            .iter()
            .any(|waiter| waiter.ingress_ordinal == barrier.scheduler_ordinal()),
        "failed publication must not consume the durable ingress occurrence"
    );
    {
        let mut state = command_tx.queue.lock();
        let before = (
            state.serve_barrier,
            state
                .serve_ingress_reservation
                .as_ref()
                .map(|reservation| (reservation.id, reservation.state)),
            state.serves.get(&lifecycle_id).map(|serve| serve.state),
            state.commands.len(),
        );
        assert!(
            command_tx
                .queue
                .rollback_serve_barrier(&mut state)
                .expect_err("failed rollback persistence must fail stop")
                .contains("failed to create Sumeragi v2 Serve temporary state")
        );
        let after = (
            state.serve_barrier,
            state
                .serve_ingress_reservation
                .as_ref()
                .map(|reservation| (reservation.id, reservation.state)),
            state.serves.get(&lifecycle_id).map(|serve| serve.state),
            state.commands.len(),
        );
        assert_eq!(
            after, before,
            "rollback persistence failure cannot partially mutate the logical handoff"
        );
    }

    fs::remove_dir(&temporary_state).expect("unblock Serve-state retirement publication");
    let mut retried_admission = None;
    let mut inbound = ingress
        .try_recv_if_checked(|inbound| {
            let is_selected_serve = matches!(
                inbound.message(),
                BlockMessage::V2(wire::ConsensusMessageV2 {
                    payload: wire::ConsensusMessageV2Payload::CertifiedBodyRequest(candidate),
                    ..
                }) if HashOf::new(candidate) == request.request_hash()
            );
            if !is_selected_serve {
                return false;
            }
            retried_admission = Some(
                command_tx
                    .prepare_reserved_serve(
                        CertifiedServeOwnerKey::Roster(requester.clone()),
                        request.clone(),
                    )
                    .expect("retry retained exact lifecycle"),
            );
            true
        })
        .expect("retry publishes physical retirement")
        .expect("retry drains the retained exact entry");
    let retried_admission =
        retried_admission.expect("successful checked dequeue retained its admission");
    assert_eq!(retried_admission.lifecycle_id, lifecycle_id);
    {
        let state = command_tx.queue.lock();
        assert_eq!(
            state
                .serve_ingress_reservation
                .as_ref()
                .map(|reservation| reservation.state),
            Some(CertifiedServeIngressReservationState::PhysicallyDrainedPrepared(lifecycle_id))
        );
        assert_eq!(
            state
                .commands
                .iter()
                .filter(|command| command.serve_lifecycle_id() == Some(lifecycle_id))
                .count(),
            1,
            "retrying the checked cut cannot duplicate the prepared command"
        );
    }
    let persisted = command_tx
        .queue
        .serve_state_store
        .as_ref()
        .expect("fixture retains its Serve state store")
        .load(&context)
        .expect("reload post-drain durable snapshot");
    assert!(
        persisted
            .ingress_waiters
            .iter()
            .all(|waiter| waiter.ingress_ordinal != barrier.scheduler_ordinal()),
        "successful checked dequeue publishes retirement before returning"
    );
    let ingress_ownership = inbound
        .take_ingress_ownership()
        .expect("retained entry carries exact fair ownership");
    let (_, _, reply_routes) = inbound.into_message_sender_and_reply_routes();
    assert!(matches!(
        command_tx
            .commit_serve(
                &retried_admission,
                reply_routes.expect("retained entry carries its reply route"),
                ingress_ownership,
            )
            .expect("commit the crash-safe checked dequeue"),
        CertifiedServeCommit::Queued
    ));
    assert!(command_tx.queue.lock().serve_ingress_reservation.is_none());

    ingress.close();
    ingress
        .unbind_certified_serve_gate(&gate)
        .expect("retire checked-dequeue fixture gate");
}

#[test]
fn negative_checked_dequeue_persistence_failure_rolls_back_without_losing_carrier() {
    let (service, keys) = fixture_with_block_payload();
    let context = service.context.clone();
    let (_, _, proposal) = proposal_body_and_payload(&context, &keys);
    let invalid = authenticated_serve_request(
        &context,
        &keys[1],
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let via = context.roster[3].validator.clone();
    let body_root = TempDir::new().expect("negative rollback body root");
    let serve_root = TempDir::new().expect("negative rollback Serve root");
    let body_store = V2BodyStore::open(body_root.path(), context.clone()).expect("open body store");
    let (command_tx, _command_rx, _admission) =
        persistent_test_io_command_channel(2, serve_root.path(), &context, &body_store)
            .expect("open negative rollback queue");
    let (ingress, gate) = gated_fair_ingress(&context, &command_tx);
    assert!(matches!(
        ingress.try_push(certified_serve_inbound(invalid.request(), via.clone())),
        Ok(FairV2IngressPushDisposition::Enqueued)
    ));
    let barrier = command_tx
        .serve_barrier()
        .expect("inspect negative rollback barrier")
        .expect("invalid raw admission owns a selected occurrence");
    let fair_before = fair_ingress_accounting_snapshot(&ingress);
    let state_path = serve_root.path().join(CERTIFIED_SERVE_STATE_FILE);
    let durable_before = fs::read(&state_path).expect("read pre-rejection Serve snapshot");
    let temporary_state = state_path.with_extension("norito.tmp");

    let error = ingress
        .try_recv_if_checked(|inbound| {
            let selected = matches!(
                inbound.message(),
                BlockMessage::V2(wire::ConsensusMessageV2 {
                    payload: wire::ConsensusMessageV2Payload::CertifiedBodyRequest(candidate),
                    ..
                }) if HashOf::new(candidate) == invalid.request_hash()
            );
            if !selected {
                return false;
            }
            command_tx
                .stage_selected_serve_rejection(
                    invalid.request_hash(),
                    CertifiedServeNegativeOutcome::InvalidCertificate,
                )
                .expect("stage deterministic invalid-certificate outcome");
            fs::create_dir(&temporary_state)
                .expect("block atomic negative Serve-state publication");
            true
        })
        .expect_err("failed negative publication retains the exact fair carrier");
    assert!(
        error.contains("failed to create Sumeragi v2 Serve temporary state"),
        "unexpected negative publication error: {error}"
    );
    assert_eq!(
        fair_ingress_accounting_snapshot(&ingress),
        fair_before,
        "failed negative publication cannot consume or reorder the fair carrier"
    );
    {
        let state = command_tx.queue.lock();
        assert_eq!(
            state
                .serve_ingress_reservation
                .as_ref()
                .map(|reservation| (reservation.id.0, reservation.state)),
            Some((
                barrier.scheduler_ordinal(),
                CertifiedServeIngressReservationState::DeterministicallyRejected(
                    CertifiedServeNegativeOutcome::InvalidCertificate,
                ),
            )),
            "the selected negative outcome remains staged for an exact retry"
        );
        let tracked = state
            .serves
            .get(&barrier.lifecycle_id())
            .expect("failed publication retains the logical lifecycle");
        assert_eq!(tracked.state, V2IoServeState::AwaitingRetry);
        assert!(tracked.terminal.is_none());
        assert!(tracked.reply_routes.is_none());
        assert!(tracked.ingress_ownership.is_none());
    }
    assert_eq!(
        fs::read(&state_path).expect("reload failed negative publication"),
        durable_before,
        "failed negative publication cannot alter the last durable snapshot"
    );

    fs::remove_dir(&temporary_state).expect("unblock negative Serve-state publication");
    let drained = ingress
        .try_recv_if_checked(|inbound| {
            let selected = matches!(
                inbound.message(),
                BlockMessage::V2(wire::ConsensusMessageV2 {
                    payload: wire::ConsensusMessageV2Payload::CertifiedBodyRequest(candidate),
                    ..
                }) if HashOf::new(candidate) == invalid.request_hash()
            );
            if selected {
                command_tx
                    .stage_selected_serve_rejection(
                        invalid.request_hash(),
                        CertifiedServeNegativeOutcome::InvalidCertificate,
                    )
                    .expect("retain the exact staged negative outcome");
            }
            selected
        })
        .expect("retry publishes negative retirement")
        .expect("retry drains the retained exact carrier");
    drop(drained);
    {
        let state = command_tx.queue.lock();
        assert!(state.serve_ingress_reservation.is_none());
        let tracked = state
            .serves
            .get(&barrier.lifecycle_id())
            .expect("successful publication retains one negative tombstone");
        assert_eq!(
            tracked.state,
            V2IoServeState::Rejected(CertifiedServeNegativeOutcome::InvalidCertificate)
        );
        assert!(tracked.terminal.is_none());
        assert!(tracked.reply_routes.is_none());
        assert!(tracked.ingress_ownership.is_none());
    }
    let persisted = command_tx
        .queue
        .serve_state_store
        .as_ref()
        .expect("negative rollback fixture retains a durable store")
        .load(&context)
        .expect("reload successful negative publication");
    assert!(persisted.ingress_waiters.is_empty());
    assert!(persisted.unsealed_lifecycles.is_empty());
    assert_eq!(
        persisted
            .negative_tombstones
            .iter()
            .map(|tombstone| (tombstone.lifecycle_id, tombstone.outcome))
            .collect::<Vec<_>>(),
        vec![(
            barrier.lifecycle_id(),
            CertifiedServeNegativeOutcome::InvalidCertificate,
        )]
    );
    let actor_ordinal_after_negative = command_tx.queue.lifecycle_ordinals.next_ordinal_for_test();
    assert!(matches!(
        ingress.try_push(certified_serve_inbound(invalid.request(), via)),
        Err(FairV2IngressPushError::Rejected(_))
    ));
    assert_eq!(
        command_tx.queue.lifecycle_ordinals.next_ordinal_for_test(),
        actor_ordinal_after_negative,
        "an exact negative retry cannot consume another actor-global ordinal"
    );

    ingress.close();
    ingress
        .unbind_certified_serve_gate(&gate)
        .expect("retire negative rollback gate");
}
