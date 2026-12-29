#[test]
fn applied_height_handoff_counts_and_clears_parked_reply_cursor_atomically() {
    let (service, keys) = fixture();
    let (_, artifact) = durable_finality_fixture(&service, &keys);
    let requester = service.context.roster[1].validator.clone();
    let message =
        ProductionV2Services::preencode_v2_network_message(global_commit_qc_message(&artifact))
            .expect("encode global CommitQC response");
    let class = exact_output_class(&message).expect("classify global CommitQC response");
    let mut routes = NetworkReplyRouteTestFixture::new(requester.clone());
    let route = routes.mint(requester.clone());
    let source = ExactTargetRoute::Reply(route.clone()).source(&requester, class);
    let mut pending =
        PendingExactOutput::new(1, 1, 1, &[]).expect("one parked applied-height response corridor");
    pending
        .enqueue(
            PendingExactFanout::claimed_with_routes(
                vec![message.clone()],
                vec![requester.clone()],
                vec![ExactTargetRoute::Reply(route.clone())],
                ExactOutputRolloverClaim::GlobalV2(service.exact_output_scope()),
            )
            .expect("valid routed global finality claim")
            .expect("one routed global response"),
        )
        .expect("retain the routed global response");
    let fifo_id = pending.fanouts[0]
        .fifo_id
        .expect("routed response owns stable FIFO age");
    assert!(routes.retire(&route));
    assert_eq!(
        pending.drive_with(|_post, _ticket, _route| {
            panic!("inactive response route must park before actor admission")
        }),
        Ok(None)
    );
    let parked = &pending.fanouts[0].targets[0];
    assert!(parked.parked);
    assert_eq!(parked.message_index, 0);
    assert!(parked.current.is_none());
    assert!(parked.ticket.is_none());
    assert!(!pending.is_pending());
    assert_eq!(pending.ownership_units, 1);
    assert_eq!(pending.shared_ownership_units, 1);
    assert_eq!(pending.reservation_owner_counts.values().sum::<usize>(), 1);
    assert_eq!(
        pending.source_fifo_owners.get(&source),
        Some(&BTreeSet::from([fifo_id]))
    );

    assert_eq!(
        pending
            .handoff_applied_height_to_durable_reconstruction(&artifact, None, None)
            .expect("durable finality counts and supersedes the parked cursor"),
        1
    );
    assert!(pending.fanouts.is_empty());
    assert!(pending.source_fifo_owners.is_empty());
    assert!(pending.reservation_owner_counts.is_empty());
    assert_eq!(pending.ownership_units, 0);
    assert_eq!(pending.shared_ownership_units, 0);

    let active_route = routes.mint(requester.clone());
    let mut rejected = PendingExactOutput::new(1, 1, 1, &[])
        .expect("one tampered applied-height response corridor");
    rejected
        .enqueue(
            PendingExactFanout::claimed_with_routes(
                vec![message],
                vec![requester],
                vec![ExactTargetRoute::Reply(active_route)],
                ExactOutputRolloverClaim::GlobalV2(service.exact_output_scope()),
            )
            .expect("valid active routed global finality claim")
            .expect("one active routed global response"),
        )
        .expect("retain the active routed global response");
    rejected.fanouts[0].targets[0].parked = true;
    let fifo_before = rejected.source_fifo_owners.clone();
    let reservations_before = rejected.reservation_owner_counts.clone();
    let error = rejected
        .handoff_applied_height_to_durable_reconstruction(&artifact, None, None)
        .expect_err("an active route cannot masquerade as a parked source");
    assert!(error.contains("parked reply source changed"));
    assert_eq!(rejected.fanouts.len(), 1);
    assert_eq!(rejected.source_fifo_owners, fifo_before);
    assert_eq!(rejected.reservation_owner_counts, reservations_before);
    assert_eq!(rejected.ownership_units, 1);
    assert_eq!(rejected.shared_ownership_units, 1);
}

#[test]
fn applied_height_handoff_rejects_unbound_lane_output_atomically() {
    let (service, keys) = fixture();
    let peer = service.context.roster[1].validator.clone();
    let (_, artifact) = durable_finality_fixture(&service, &keys);
    let mut pending = PendingExactOutput::new(2, 1, 1, &[]).expect("two-fanout corridor");
    let global =
        ProductionV2Services::preencode_v2_network_message(global_commit_qc_message(&artifact))
            .expect("encode global CommitQC");
    let lane_output = lane_commit_qc_block_message(peer.clone());
    let BlockMessage::LaneBlockQc(lane_qc) = &lane_output else {
        unreachable!("lane output fixture must be a CommitQC")
    };
    let lane_message = NetworkMessage::SumeragiBlock(Arc::new(
        BlockMessageWire::try_preencoded(Arc::new(lane_output.clone()))
            .expect("encode lane CommitQC"),
    ));
    pending
        .enqueue(
            PendingExactFanout::claimed(
                vec![global],
                vec![peer.clone()],
                ExactOutputRolloverClaim::GlobalV2(service.exact_output_scope()),
            )
            .expect("valid global claim")
            .expect("global fanout"),
        )
        .expect("retain covered global fanout");
    pending
        .enqueue(
            PendingExactFanout::claimed(
                vec![lane_message],
                vec![peer],
                ExactOutputRolloverClaim::Lane(service.exact_output_scope()),
            )
            .expect("valid lane claim")
            .expect("unbound lane fanout"),
        )
        .expect("retain unbound lane fanout");

    let error = pending
        .handoff_applied_height_to_durable_reconstruction(&artifact, None, None)
        .expect_err("a global finality artifact cannot clear unbound lane output");

    assert!(error.contains("typed durable rollover authority"));
    assert_eq!(pending.fanouts.len(), 2, "handoff must be all-or-nothing");

    let missing = DurableLaneRolloverAuthority::missing_winning_witness_for_test(
        &artifact,
        lane_qc.body.proposal_hash,
    );
    let error = pending
        .handoff_applied_height_to_durable_reconstruction(&artifact, Some(&missing), None)
        .expect_err("a winning lane output requires its durable session witness");
    assert!(error.contains("lacks its exact durable session witness"));
    assert_eq!(pending.fanouts.len(), 2, "handoff must be all-or-nothing");

    let mut wrong_qc = lane_qc.clone();
    wrong_qc.bls_aggregate_signature.push(2);
    let wrong =
        DurableLaneRolloverAuthority::for_test(&artifact, &BlockMessage::LaneBlockQc(wrong_qc));
    let error = pending
        .handoff_applied_height_to_durable_reconstruction(&artifact, Some(&wrong), None)
        .expect_err("a wrong exact lane witness cannot clear retained output");
    assert!(error.contains("does not match its exact durable session witness"));
    assert_eq!(pending.fanouts.len(), 2, "handoff must be all-or-nothing");
}

#[test]
fn applied_height_handoff_rejects_wrong_height_global_output() {
    let (service, keys) = fixture();
    let peer = service.context.roster[1].validator.clone();
    let (_, artifact) = durable_finality_fixture(&service, &keys);
    let mut wrong_height = artifact.commit_qc.clone();
    wrong_height.round.height = wrong_height.round.height.saturating_add(1);
    let message =
        ProductionV2Services::preencode_v2_network_message(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::QuorumCertificate(wrong_height),
        ))
        .expect("encode wrong-height global certificate");
    let mut pending = PendingExactOutput::new(1, 1, 1, &[]).expect("one-fanout corridor");
    pending
        .enqueue(
            PendingExactFanout::claimed(
                vec![message],
                vec![peer],
                ExactOutputRolloverClaim::GlobalV2(service.exact_output_scope()),
            )
            .expect("valid creation claim")
            .expect("wrong-height fanout"),
        )
        .expect("retain wrong-height fanout");

    let error = pending
        .handoff_applied_height_to_durable_reconstruction(&artifact, None, None)
        .expect_err("wrong-height output has no applied-height witness");

    assert!(error.contains("not bound to the applied height"));
    assert!(pending.is_pending());
}

#[test]
fn applied_height_handoff_accepts_historical_kura_global_responses_atomically() {
    let history = durable_history_fixture();
    let mut service = successor_service_for_history_as(
        Arc::clone(&history.kura),
        &history.artifact,
        &history.validators,
        3,
    );
    let (receipt, applied_artifact) = durable_finality_fixture(&service, &history.validators);
    let commit_message =
        ProductionV2Services::preencode_v2_network_message(history.commit_response.clone())
            .expect("encode historical CommitQC response");
    let mut manual = PendingExactOutput::new(1, 1, 1, &[]).expect("one manual response");
    manual
        .enqueue(
            PendingExactFanout::new(
                vec![commit_message.clone()],
                vec![history.requester.clone()],
            )
            .expect("manual historical response"),
        )
        .expect("retain manual historical response");
    let error = manual
        .handoff_applied_height_to_durable_reconstruction(
            &applied_artifact,
            None,
            Some(history.kura.as_ref()),
        )
        .expect_err("Kura presence cannot authorize an untyped manual response");
    assert!(error.contains("no typed applied-height rollover claim"));
    assert!(manual.is_pending());

    service.set_exact_output_admission_hook(|post, ticket| {
        Err(NetworkActorAdmissionError::Backpressured {
            message: post,
            ticket,
            rank: 1,
        })
    });
    for response in [
        history.commit_response.clone(),
        history.body_response.clone(),
    ] {
        let guard = Arc::clone(&service.output_guard);
        let operation = guard
            .begin_fail_stop_operation()
            .expect("valid historical response operation");
        service
            .post_durable_history_response_with_permit(
                history.requester.clone(),
                response,
                operation.permit(),
            )
            .expect("live emitter accepts exact Kura response");
        operation.complete();
    }
    let pending = service
        .lock_pending_exact_output()
        .expect("inspect live historical output");
    assert_eq!(
        pending.fanouts.len(),
        2,
        "both live responses remain retained behind target pressure"
    );
    assert!(matches!(
        pending.fanouts[0].rollover_claim,
        ExactOutputRolloverClaim::DurableCommitCertificateResponse { .. }
    ));
    assert!(matches!(
        pending.fanouts[1].rollover_claim,
        ExactOutputRolloverClaim::DurableCertifiedBodyResponse { .. }
    ));
    let wire::ConsensusMessageV2Payload::CertifiedBodyResponse(archive_body_response) =
        &history.body_response.payload
    else {
        panic!("history fixture must contain a certified body response")
    };
    assert_eq!(
        archive_body_response.responder, 3,
        "durable rollover must retain a frozen-roster archive that did not sign the old QC"
    );
    assert!(
        !history
            .artifact
            .commit_qc
            .signers
            .contains(&archive_body_response.responder),
        "the regression must exercise archive authority independently of QC signing"
    );
    drop(pending);
    let lane_authority = DurableLaneRolloverAuthority::missing_winning_witness_for_test(
        &applied_artifact,
        Hash::new(b"unused historical global-response lane witness"),
    );
    assert_eq!(
        service
            .handoff_applied_height_output_to_durable_reconstruction(
                &receipt,
                &applied_artifact,
                &lane_authority,
            )
            .expect("rollover independently rereads both Kura sources"),
        2
    );
    assert!(!service.has_pending_exact_output().expect("inspect handoff"));

    let wire::ConsensusMessageV2Payload::CommitCertificateResponse(mut substituted_commit) =
        history.commit_response.payload.clone()
    else {
        panic!("history fixture must contain a CommitQC response")
    };
    substituted_commit.certificate.aggregate_signature[0] ^= 0x01;
    substituted_commit.signature = Signature::new(
        history.validators[3].private_key(),
        &substituted_commit.signature_preimage(),
    )
    .payload()
    .to_vec();
    let substituted_message =
        ProductionV2Services::preencode_v2_network_message(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::CommitCertificateResponse(substituted_commit.clone()),
        ))
        .expect("encode substituted historical CommitQC response");
    let mut mismatched = PendingExactOutput::new(1, 1, 1, &[]).expect("one mismatched response");
    mismatched
        .enqueue(
            PendingExactFanout::claimed(
                vec![substituted_message],
                vec![history.requester.clone()],
                ExactOutputRolloverClaim::DurableCommitCertificateResponse {
                    scope: service.exact_output_scope(),
                    target: history.requester.clone(),
                    responder: substituted_commit.responder.clone(),
                    source_height: substituted_commit.certificate.round.height,
                    source_context_id: substituted_commit.certificate.round.context_id,
                    response_hash: HashOf::new(&substituted_commit),
                },
            )
            .expect("self-consistent substituted CommitQC claim")
            .expect("substituted CommitQC fanout"),
        )
        .expect("retain substituted CommitQC response");
    let error = mismatched
        .handoff_applied_height_to_durable_reconstruction(
            &applied_artifact,
            None,
            Some(history.kura.as_ref()),
        )
        .expect_err("handoff must independently reject a non-Kura CommitQC");
    assert!(error.contains("differs from its Kura finality source"));
    assert!(mismatched.is_pending(), "failed handoff remains atomic");

    let mut rejected_commit_service = successor_service_for_history_as(
        Arc::clone(&history.kura),
        &history.artifact,
        &history.validators,
        3,
    );
    let commit_attempts = Arc::new(AtomicUsize::new(0));
    let commit_attempts_for_hook = Arc::clone(&commit_attempts);
    rejected_commit_service.set_exact_output_admission_hook(move |post, ticket| {
        commit_attempts_for_hook.fetch_add(1, Ordering::Relaxed);
        Err(NetworkActorAdmissionError::Backpressured {
            message: post,
            ticket,
            rank: 1,
        })
    });
    let guard = Arc::clone(&rejected_commit_service.output_guard);
    let operation = guard
        .begin_fail_stop_operation()
        .expect("invalid CommitQC response operation");
    let error = rejected_commit_service
        .post_durable_history_response_with_permit(
            history.requester.clone(),
            wire::ConsensusMessageV2::new(
                wire::ConsensusMessageV2Payload::CommitCertificateResponse(substituted_commit),
            ),
            operation.permit(),
        )
        .expect_err("substituted CommitQC must fail before actor admission");
    drop(operation);
    assert!(error.contains("differs from its Kura finality source"));
    assert_eq!(commit_attempts.load(Ordering::Relaxed), 0);
    assert!(
        !rejected_commit_service
            .has_pending_exact_output()
            .expect("inspect rejected CommitQC response")
    );
    assert!(rejected_commit_service.output_guard.restart_required());

    let mut rejected_service = successor_service_for_history_as(
        Arc::clone(&history.kura),
        &history.artifact,
        &history.validators,
        3,
    );
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_hook = Arc::clone(&attempts);
    rejected_service.set_exact_output_admission_hook(move |post, ticket| {
        attempts_for_hook.fetch_add(1, Ordering::Relaxed);
        Err(NetworkActorAdmissionError::Backpressured {
            message: post,
            ticket,
            rank: 1,
        })
    });
    let wire::ConsensusMessageV2Payload::CertifiedBodyResponse(mut wrong_responder) =
        history.body_response.payload.clone()
    else {
        panic!("history fixture must contain a certified body response")
    };
    wrong_responder.responder = 1;
    wrong_responder.signature = Signature::new(
        history.validators[1].private_key(),
        &wrong_responder.signature_preimage(),
    )
    .payload()
    .to_vec();
    let guard = Arc::clone(&rejected_service.output_guard);
    let operation = guard
        .begin_fail_stop_operation()
        .expect("invalid historical response operation");
    let error = rejected_service
        .post_durable_history_response_with_permit(
            history.requester.clone(),
            wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::CertifiedBodyResponse(
                wrong_responder,
            )),
            operation.permit(),
        )
        .expect_err("wrong historical responder must fail before actor admission");
    drop(operation);
    assert!(error.contains("serving network identity"));
    assert_eq!(attempts.load(Ordering::Relaxed), 0);
    assert!(
        !rejected_service
            .has_pending_exact_output()
            .expect("inspect rejected body response")
    );
    assert!(rejected_service.output_guard.restart_required());

    let mut rejected_body_service = successor_service_for_history_as(
        Arc::clone(&history.kura),
        &history.artifact,
        &history.validators,
        3,
    );
    let body_attempts = Arc::new(AtomicUsize::new(0));
    let body_attempts_for_hook = Arc::clone(&body_attempts);
    rejected_body_service.set_exact_output_admission_hook(move |post, ticket| {
        body_attempts_for_hook.fetch_add(1, Ordering::Relaxed);
        Err(NetworkActorAdmissionError::Backpressured {
            message: post,
            ticket,
            rank: 1,
        })
    });
    let wire::ConsensusMessageV2Payload::CertifiedBodyResponse(mut substituted_body) =
        history.body_response.payload
    else {
        panic!("history fixture must contain a certified body response")
    };
    substituted_body.body[0] ^= 0x01;
    let substituted_subject = wire::BlockSubject {
        payload_hash: Hash::new(&substituted_body.body),
        ..substituted_body.manifest.subject
    };
    let (substituted_manifest, _) = encode_payload(
        &history.artifact.height_context,
        substituted_body.manifest.round,
        substituted_subject,
        &substituted_body.body,
    )
    .expect("encode self-consistent substituted historical body")
    .into_parts();
    substituted_body.manifest = substituted_manifest;
    substituted_body.signature = Signature::new(
        history.validators[3].private_key(),
        &substituted_body.signature_preimage(),
    )
    .payload()
    .to_vec();
    let guard = Arc::clone(&rejected_body_service.output_guard);
    let operation = guard
        .begin_fail_stop_operation()
        .expect("invalid body response operation");
    let error = rejected_body_service
        .post_durable_history_response_with_permit(
            history.requester,
            wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::CertifiedBodyResponse(
                substituted_body,
            )),
            operation.permit(),
        )
        .expect_err("substituted canonical body must fail before actor admission");
    drop(operation);
    assert!(error.contains("differs from its Kura finality source"));
    assert_eq!(body_attempts.load(Ordering::Relaxed), 0);
    assert!(
        !rejected_body_service
            .has_pending_exact_output()
            .expect("inspect rejected canonical body response")
    );
    assert!(rejected_body_service.output_guard.restart_required());
}

#[test]
fn applied_height_handoff_accepts_only_exact_historical_kura_lane_certificate() {
    let lane_history = durable_lane_history_fixture();
    let lane_kura = lane_history.kura;
    let certificate = lane_history.certificate;
    let lane_context = lane_history.context;
    let lane_validators = lane_history.validators;
    let parent_service =
        service_for_history_context(Arc::clone(&lane_kura), lane_context, &lane_validators);
    let (_, parent_artifact) = durable_finality_fixture(&parent_service, &lane_validators);
    let mut service =
        successor_service_for_history(Arc::clone(&lane_kura), &parent_artifact, &lane_validators);
    let (receipt, applied_artifact) = durable_finality_fixture(&service, &lane_validators);
    let target = service.context.roster[1].validator.clone();
    service.set_exact_output_admission_hook(|post, ticket| {
        Err(NetworkActorAdmissionError::Backpressured {
            message: post,
            ticket,
            rank: 1,
        })
    });
    service
        .post_durable_lane_certificate(target.clone(), certificate.clone())
        .expect("live emitter accepts exact certified Kura lane response");
    let pending = service
        .lock_pending_exact_output()
        .expect("inspect live lane response");
    assert_eq!(pending.fanouts.len(), 1);
    assert!(matches!(
        pending.fanouts[0].rollover_claim,
        ExactOutputRolloverClaim::DurableLaneCertificateResponse { .. }
    ));
    drop(pending);
    let lane_authority = DurableLaneRolloverAuthority::missing_winning_witness_for_test(
        &applied_artifact,
        Hash::new(b"unused historical lane-response witness"),
    );
    assert_eq!(
        service
            .handoff_applied_height_output_to_durable_reconstruction(
                &receipt,
                &applied_artifact,
                &lane_authority,
            )
            .expect("rollover independently rereads the certified Kura lane artifact"),
        1
    );

    let mut substituted = certificate;
    substituted.commit_qc.bls_aggregate_signature[0] ^= 0x01;
    let mut rejected_service =
        successor_service_for_history(Arc::clone(&lane_kura), &parent_artifact, &lane_validators);
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_hook = Arc::clone(&attempts);
    rejected_service.set_exact_output_admission_hook(move |post, ticket| {
        attempts_for_hook.fetch_add(1, Ordering::Relaxed);
        Err(NetworkActorAdmissionError::Backpressured {
            message: post,
            ticket,
            rank: 1,
        })
    });
    let error = rejected_service
        .post_durable_lane_certificate(target, substituted)
        .expect_err("a modified lane proof must fail before actor admission");
    assert!(error.contains("differs from its certified Kura source"));
    assert_eq!(attempts.load(Ordering::Relaxed), 0);
    assert!(
        !rejected_service
            .has_pending_exact_output()
            .expect("inspect rejected lane response")
    );
    assert!(rejected_service.output_guard.restart_required());
}

#[test]
fn closed_network_actor_fails_stop_before_later_output() {
    let (service, _) = fixture();
    let peer = service.context.roster[1].validator.clone();
    service
        .lock_pending_exact_output()
        .expect("lock output corridor")
        .enqueue(
            PendingExactFanout::new(vec![lane_commit_qc_message(peer.clone())], vec![peer])
                .expect("non-empty final QC fanout"),
        )
        .expect("retain final QC before actor admission");

    let error = service
        .retry_pending_exact_output()
        .expect_err("a permanently closed network actor must fail stop");

    assert!(error.contains("network actor closed"));
    assert!(service.output_guard.restart_required());
    let pending = service
        .lock_pending_exact_output()
        .expect("inspect fail-stop output ownership");
    assert_eq!(pending.fanouts.len(), 1);
    let retained = pending.fanouts[0].targets[0]
        .current
        .as_ref()
        .expect("closed actor returned the exact final QC post");
    assert!(matches!(&retained.data, NetworkMessage::SumeragiBlock(_)));
}

#[test]
fn full_exact_output_corridor_does_not_disguise_non_progress_routes_as_backpressure() {
    let (service, _) = fixture();
    let peer = service.context.roster[1].validator.clone();
    let mut pending = PendingExactOutput::new(1, 1, 1, &[]).expect("one-fanout corridor");
    assert_eq!(
        pending
            .enqueue(
                PendingExactFanout::new(
                    vec![lane_commit_qc_message(peer.clone())],
                    vec![peer.clone()],
                )
                .expect("valid progress fanout"),
            )
            .expect("valid fanout enters corridor"),
        ExactFanoutOwnership::Owned
    );
    let error = PendingExactFanout::classified_with_routes(
        vec![NetworkMessage::Health],
        vec![peer],
        vec![ExactTargetRoute::Topology],
    )
    .expect_err("a non-progress route has no reliable scheduler class");

    assert!(error.contains("no reliable progress class"));
    assert_eq!(pending.fanouts.len(), 1);
    assert!(!service.output_guard.restart_required());
}

fn locked_candidate_subject(label: &[u8]) -> wire::BlockSubject {
    wire::BlockSubject {
        parent_block_hash: None,
        block_hash: HashOf::from_untyped_unchecked(Hash::new(label)),
        payload_hash: Hash::new(label),
    }
}

fn locked_candidate_tag(view: u64) -> EventTag {
    EventTag::new(1, view, Generation::new(view + 1))
}

fn locked_candidate_round(service: &ProductionV2Services, view: u64) -> wire::ConsensusRound {
    wire::ConsensusRound {
        context_id: service.context.id(),
        height: service.context.height,
        view,
    }
}

fn attach_locked_candidate_io(
    service: &mut ProductionV2Services,
    capacity: usize,
) -> V2IoCommandReceiver {
    let (command_tx, command_rx, admission) = test_io_command_channel(capacity);
    let (_completion_tx, completion_rx) = mpsc::sync_channel(capacity);
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: None,
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    });
    command_rx
}

fn detach_locked_candidate_io(service: &mut ProductionV2Services) {
    drop(service.io.take());
}

#[test]
fn locked_candidate_requests_coalesce_by_immutable_subject() {
    let (mut service, _) = fixture();
    let command_rx = attach_locked_candidate_io(&mut service, 4);
    let subject = locked_candidate_subject(b"coalesced locked candidate");

    service
        .request_locked_candidate(
            locked_candidate_tag(0),
            locked_candidate_round(&service, 0),
            subject,
        )
        .expect("queue the one physical acquisition");
    service
        .request_locked_candidate(
            locked_candidate_tag(0),
            locked_candidate_round(&service, 0),
            subject,
        )
        .expect("coalesce an exact retransmission");
    service
        .request_locked_candidate(
            locked_candidate_tag(1),
            locked_candidate_round(&service, 0),
            subject,
        )
        .expect("rebind the same acquisition to a later view");
    let same_view_rebound = EventTag::new(1, 1, Generation::new(3));
    service
        .request_locked_candidate(
            same_view_rebound,
            locked_candidate_round(&service, 0),
            subject,
        )
        .expect("rebind the same acquisition to a newer same-view generation");

    let commands = command_rx.try_iter().collect::<Vec<_>>();
    assert!(matches!(
        commands.as_slice(),
        [V2IoCommand::LoadCandidate { subject: queued, .. }] if *queued == subject
    ));
    let acquisition = service
        .locked_candidate_acquisition
        .as_ref()
        .expect("one acquisition owner");
    assert_eq!(acquisition.subject, subject);
    assert_eq!(acquisition.consumer, same_view_rebound);
    assert_eq!(acquisition.pending_count(), 1);
    detach_locked_candidate_io(&mut service);
}

#[test]
fn locked_candidate_completion_uses_latest_consumer_without_reloading() {
    let (mut service, _) = fixture();
    let command_rx = attach_locked_candidate_io(&mut service, 4);
    let subject = locked_candidate_subject(b"rebound locked candidate");
    let canonical_wire = b"exact durable body".to_vec();

    service
        .request_locked_candidate(
            locked_candidate_tag(0),
            locked_candidate_round(&service, 0),
            subject,
        )
        .expect("queue initial load");
    let acquisition_id = match command_rx.try_recv() {
        Ok(V2IoCommand::LoadCandidate {
            acquisition_id,
            subject: queued,
        }) if queued == subject => acquisition_id,
        _ => panic!("expected the one exact-subject candidate load"),
    };
    service
        .complete_locked_candidate_load(LockedCandidateLoad {
            acquisition_id,
            subject,
            canonical_wire: canonical_wire.clone(),
        })
        .expect("complete the physical load");
    service
        .request_locked_candidate(
            locked_candidate_tag(3),
            locked_candidate_round(&service, 0),
            subject,
        )
        .expect("advance the ready result consumer");

    let first = service
        .take_loaded_candidate()
        .expect("deliver ready bytes to the latest view");
    assert_eq!(first.tag(), locked_candidate_tag(3));
    assert_eq!(first.round(), locked_candidate_round(&service, 0));
    assert_eq!(first.subject(), subject);
    assert_eq!(first.into_canonical_wire(), canonical_wire);
    assert!(service.take_loaded_candidate().is_none());

    service
        .request_locked_candidate(
            locked_candidate_tag(4),
            locked_candidate_round(&service, 0),
            subject,
        )
        .expect("rebind retained ready bytes once more");
    let second = service
        .take_loaded_candidate()
        .expect("redeliver retained bytes without another read");
    assert_eq!(second.tag(), locked_candidate_tag(4));
    assert_eq!(second.subject(), subject);
    assert!(matches!(
        command_rx.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    detach_locked_candidate_io(&mut service);
}

#[test]
fn locked_candidate_consumer_rebind_rejects_stale_or_regressive_tags() {
    let (mut service, _) = fixture();
    let command_rx = attach_locked_candidate_io(&mut service, 4);
    let subject = locked_candidate_subject(b"monotonic locked candidate");
    service
        .request_locked_candidate(
            locked_candidate_tag(2),
            locked_candidate_round(&service, 0),
            subject,
        )
        .expect("queue current-view acquisition");

    let stale = service
        .request_locked_candidate(
            locked_candidate_tag(1),
            locked_candidate_round(&service, 0),
            subject,
        )
        .expect_err("a stale consumer must not replace the latest binding");
    assert!(stale.contains("did not advance monotonically"));
    let acquisition = service
        .locked_candidate_acquisition
        .as_ref()
        .expect("original acquisition remains owned");
    assert_eq!(acquisition.consumer, locked_candidate_tag(2));
    assert!(service.output_guard.restart_required());
    assert_eq!(command_rx.try_iter().count(), 1);
    detach_locked_candidate_io(&mut service);
}

#[test]
fn locked_candidate_duplicate_or_wrong_completion_is_rejected() {
    let (mut service, _) = fixture();
    let command_rx = attach_locked_candidate_io(&mut service, 4);
    let subject = locked_candidate_subject(b"owned locked candidate");
    let wrong = locked_candidate_subject(b"conflicting locked candidate");
    service
        .request_locked_candidate(
            locked_candidate_tag(0),
            locked_candidate_round(&service, 0),
            subject,
        )
        .expect("queue owned acquisition");
    let acquisition_id = match command_rx.try_recv() {
        Ok(V2IoCommand::LoadCandidate {
            acquisition_id,
            subject: queued,
        }) if queued == subject => acquisition_id,
        _ => panic!("expected the owned candidate load"),
    };

    let completion_error = service
        .complete_locked_candidate_load(LockedCandidateLoad {
            acquisition_id,
            subject: wrong,
            canonical_wire: b"wrong body".to_vec(),
        })
        .expect_err("wrong-subject completion must be rejected");
    assert!(completion_error.contains("different acquisition subject"));
    let acquisition = service
        .locked_candidate_acquisition
        .as_ref()
        .expect("exact acquisition remains owned");
    assert_eq!(acquisition.subject, subject);
    assert!(matches!(
        &acquisition.state,
        LockedCandidateAcquisitionState::Loading { .. }
    ));

    service
        .complete_locked_candidate_load(LockedCandidateLoad {
            acquisition_id,
            subject,
            canonical_wire: b"exact body".to_vec(),
        })
        .expect("complete the exact acquisition");
    let duplicate = service
        .complete_locked_candidate_load(LockedCandidateLoad {
            acquisition_id,
            subject,
            canonical_wire: b"exact body".to_vec(),
        })
        .expect_err("duplicate completion must be rejected");
    assert!(duplicate.contains("completed more than once"));
    detach_locked_candidate_io(&mut service);
}

#[test]
fn locked_candidate_future_completion_is_rejected_without_replacing_owner() {
    let (mut service, _) = fixture();
    let command_rx = attach_locked_candidate_io(&mut service, 4);
    let subject = locked_candidate_subject(b"future completion owner");
    service
        .request_locked_candidate(
            locked_candidate_tag(0),
            locked_candidate_round(&service, 0),
            subject,
        )
        .expect("queue owned acquisition");
    let acquisition_id = match command_rx.try_recv() {
        Ok(V2IoCommand::LoadCandidate {
            acquisition_id,
            subject: queued,
        }) if queued == subject => acquisition_id,
        _ => panic!("expected the owned candidate load"),
    };
    let future_id = LockedCandidateAcquisitionId(
        acquisition_id
            .0
            .checked_add(1)
            .expect("test acquisition ID has a successor"),
    );

    let future = service
        .complete_locked_candidate_load(LockedCandidateLoad {
            acquisition_id: future_id,
            subject,
            canonical_wire: b"forged future body".to_vec(),
        })
        .expect_err("an unissued future completion must fail closed");
    assert!(future.contains("unknown future acquisition ID"));
    let acquisition = service
        .locked_candidate_acquisition
        .as_ref()
        .expect("the issued acquisition remains owned");
    assert_eq!(acquisition.subject, subject);
    assert!(matches!(
        acquisition.state,
        LockedCandidateAcquisitionState::Loading {
            acquisition_id: owned,
            subject: owned_subject,
        } if owned == acquisition_id && owned_subject == subject
    ));
    assert!(service.take_loaded_candidate().is_none());
    detach_locked_candidate_io(&mut service);
}

#[test]
fn higher_different_lock_replaces_load_and_retires_stale_completion() {
    let (mut service, _) = fixture();
    let command_rx = attach_locked_candidate_io(&mut service, 4);
    let original = locked_candidate_subject(b"original locked candidate");
    let replacement = locked_candidate_subject(b"higher locked candidate");
    service
        .request_locked_candidate(
            locked_candidate_tag(1),
            locked_candidate_round(&service, 0),
            original,
        )
        .expect("queue original acquisition");
    let original_id = match command_rx.try_recv() {
        Ok(V2IoCommand::LoadCandidate {
            acquisition_id,
            subject,
        }) if subject == original => acquisition_id,
        _ => panic!("expected original candidate load"),
    };

    service
        .request_locked_candidate(
            locked_candidate_tag(1),
            locked_candidate_round(&service, 1),
            replacement,
        )
        .expect("a higher lock replaces the desired subject");
    assert!(matches!(
        command_rx.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    assert_eq!(
        service
            .complete_locked_candidate_load(LockedCandidateLoad {
                acquisition_id: original_id,
                subject: original,
                canonical_wire: b"superseded body".to_vec(),
            })
            .expect("retire superseded physical result"),
        None
    );
    let replacement_id = match command_rx.try_recv() {
        Ok(V2IoCommand::LoadCandidate {
            acquisition_id,
            subject,
        }) if subject == replacement => acquisition_id,
        _ => panic!("expected one replacement candidate load"),
    };
    assert!(replacement_id > original_id);

    assert_eq!(
        service
            .complete_locked_candidate_load(LockedCandidateLoad {
                acquisition_id: original_id,
                subject: original,
                canonical_wire: b"late duplicate".to_vec(),
            })
            .expect("late superseded completion is non-fatal"),
        None
    );
    assert_eq!(
        service
            .complete_locked_candidate_load(LockedCandidateLoad {
                acquisition_id: replacement_id,
                subject: replacement,
                canonical_wire: b"replacement body".to_vec(),
            })
            .expect("complete replacement acquisition"),
        Some(locked_candidate_tag(1))
    );
    let loaded = service
        .take_loaded_candidate()
        .expect("deliver only the higher locked body");
    assert_eq!(loaded.tag(), locked_candidate_tag(1));
    assert_eq!(loaded.round(), locked_candidate_round(&service, 1));
    assert_eq!(loaded.subject(), replacement);
    assert!(matches!(
        command_rx.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    detach_locked_candidate_io(&mut service);
}

#[test]
fn superseded_locked_candidate_failure_starts_latest_acquisition() {
    let (mut service, _) = fixture();
    let command_rx = attach_locked_candidate_io(&mut service, 4);
    let original = locked_candidate_subject(b"failing original candidate");
    let replacement = locked_candidate_subject(b"replacement after failure");
    service
        .request_locked_candidate(
            locked_candidate_tag(1),
            locked_candidate_round(&service, 0),
            original,
        )
        .expect("queue original acquisition");
    let original_id = match command_rx.try_recv() {
        Ok(V2IoCommand::LoadCandidate {
            acquisition_id,
            subject,
        }) if subject == original => acquisition_id,
        _ => panic!("expected original candidate load"),
    };
    service
        .request_locked_candidate(
            locked_candidate_tag(1),
            locked_candidate_round(&service, 1),
            replacement,
        )
        .expect("install higher same-incarnation lock");

    assert_eq!(
        service
            .locked_candidate_load_failed(
                original_id,
                original,
                "superseded read failure".to_owned(),
            )
            .expect("superseded failure must retire non-fatally"),
        None
    );
    assert!(!service.output_guard.restart_required());
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::LoadCandidate { subject, .. }) if subject == replacement
    ));
    detach_locked_candidate_io(&mut service);
}

#[test]
fn unavailable_locked_candidate_waits_for_matching_durable_store() {
    let (mut service, _) = fixture();
    let command_rx = attach_locked_candidate_io(&mut service, 4);
    let subject = locked_candidate_subject(b"not-yet-durable locked candidate");
    service
        .request_locked_candidate(
            locked_candidate_tag(0),
            locked_candidate_round(&service, 0),
            subject,
        )
        .expect("queue initial acquisition");
    let acquisition_id = match command_rx.try_recv() {
        Ok(V2IoCommand::LoadCandidate {
            acquisition_id,
            subject: queued,
        }) if queued == subject => acquisition_id,
        _ => panic!("expected initial candidate load"),
    };

    assert_eq!(
        service
            .locked_candidate_load_unavailable(acquisition_id, subject)
            .expect("local absence is a recoverable state"),
        None
    );
    let acquisition = service
        .locked_candidate_acquisition
        .as_ref()
        .expect("waiting acquisition remains owned");
    assert!(matches!(
        &acquisition.state,
        LockedCandidateAcquisitionState::Waiting { .. }
    ));
    assert_eq!(acquisition.pending_count(), 1);
    assert!(!service.output_guard.restart_required());

    service
        .request_locked_candidate(
            locked_candidate_tag(0),
            locked_candidate_round(&service, 0),
            subject,
        )
        .expect("same request coalesces while certified recovery runs");
    assert!(matches!(
        command_rx.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    service
        .retry_locked_candidate_after_store(locked_candidate_subject(b"unrelated body"))
        .expect("unrelated store cannot steal retry ownership");
    assert!(matches!(
        command_rx.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    service
        .retry_locked_candidate_after_store(subject)
        .expect("matching durable store requeues exactly once");
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::LoadCandidate { subject: queued, .. }) if queued == subject
    ));
    detach_locked_candidate_io(&mut service);
}

#[test]
fn unavailable_locked_candidate_rebinds_latest_consumer_before_retry() {
    let (mut service, _) = fixture();
    let command_rx = attach_locked_candidate_io(&mut service, 4);
    let subject = locked_candidate_subject(b"waiting rebound candidate");
    let canonical_wire = b"recovered exact body".to_vec();
    service
        .request_locked_candidate(
            locked_candidate_tag(0),
            locked_candidate_round(&service, 0),
            subject,
        )
        .expect("queue initial acquisition");
    let initial_id = match command_rx.try_recv() {
        Ok(V2IoCommand::LoadCandidate {
            acquisition_id,
            subject: queued,
        }) if queued == subject => acquisition_id,
        _ => panic!("expected initial candidate load"),
    };
    service
        .locked_candidate_load_unavailable(initial_id, subject)
        .expect("local absence waits for certified recovery");

    service
        .request_locked_candidate(
            locked_candidate_tag(7),
            locked_candidate_round(&service, 0),
            subject,
        )
        .expect("same lock rebinds while durable recovery is pending");
    let acquisition = service
        .locked_candidate_acquisition
        .as_ref()
        .expect("waiting acquisition remains owned");
    assert_eq!(acquisition.consumer, locked_candidate_tag(7));
    assert!(matches!(
        acquisition.state,
        LockedCandidateAcquisitionState::Waiting {
            acquisition_id,
            subject: waiting_subject,
        } if acquisition_id == initial_id && waiting_subject == subject
    ));
    assert!(matches!(
        command_rx.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));

    service
        .retry_locked_candidate_after_store(subject)
        .expect("matching durable store starts one replacement read");
    let retry_id = match command_rx.try_recv() {
        Ok(V2IoCommand::LoadCandidate {
            acquisition_id,
            subject: queued,
        }) if queued == subject => acquisition_id,
        _ => panic!("expected the matching durable retry"),
    };
    assert!(retry_id > initial_id);
    assert_eq!(
        service
            .complete_locked_candidate_load(LockedCandidateLoad {
                acquisition_id: retry_id,
                subject,
                canonical_wire: canonical_wire.clone(),
            })
            .expect("complete the recovered exact acquisition"),
        Some(locked_candidate_tag(7))
    );
    let loaded = service
        .take_loaded_candidate()
        .expect("deliver recovered bytes only to the latest consumer");
    assert_eq!(loaded.tag(), locked_candidate_tag(7));
    assert_eq!(loaded.round(), locked_candidate_round(&service, 0));
    assert_eq!(loaded.subject(), subject);
    assert_eq!(loaded.into_canonical_wire(), canonical_wire);
    assert!(service.take_loaded_candidate().is_none());
    assert!(matches!(
        command_rx.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    detach_locked_candidate_io(&mut service);
}

fn proposal_body_and_payload(
    context: &wire::HeightContext,
    keys: &[KeyPair],
) -> (Vec<u8>, EncodedV2Payload, wire::Proposal) {
    let (canonical_wire, payload) = proposal_body_and_payload_at_view(context, keys, 0);
    let round = payload.manifest().round;
    let proposer = context.leader(round.view);
    let proposal = wire::Proposal {
        round,
        proposer,
        subject: payload.manifest().subject,
        manifest: payload.manifest().clone(),
        justification: wire::ProposalJustification::ParentCommit(wire::ParentCommitJustification {
            certificate: None,
        }),
        signature: Vec::new(),
    };
    (canonical_wire, payload, proposal)
}

fn proposal_body_and_payload_at_view(
    context: &wire::HeightContext,
    keys: &[KeyPair],
    view: u64,
) -> (Vec<u8>, EncodedV2Payload) {
    let round = wire::ConsensusRound {
        context_id: context.id(),
        height: context.height,
        view,
    };
    let proposer = context.leader(round.view);
    let proposer_index = usize::try_from(proposer).expect("fixture proposer index");
    // The immutable body was created by the genesis authority in view 0;
    // `view` is the certified round in which that exact body is proposed
    // or reproposed after restart.
    let header = BlockHeader::new(
        NonZeroU64::new(round.height).expect("non-zero fixture height"),
        None,
        None,
        None,
        1_000,
        0,
    );
    let signature = SignatureOf::try_from_hash(keys[proposer_index].private_key(), header.hash())
        .expect("sign fixture block header");
    let block = SignedBlock::presigned(
        BlockSignature::new(u64::from(proposer), signature),
        header,
        Vec::new(),
    );
    let canonical_wire = block.encode_wire().expect("canonical fixture block");
    let subject = wire::BlockSubject {
        parent_block_hash: None,
        block_hash: block.hash(),
        payload_hash: Hash::new(&canonical_wire),
    };
    let payload = encode_payload(context, round, subject, &canonical_wire)
        .expect("encode fixture proposal payload");
    (canonical_wire, payload)
}

fn allow_fixture_block_payload(context: &mut wire::HeightContext) {
    context.da_layout = wire::DataAvailabilityLayout {
        encoding: wire::PayloadEncoding::Plain,
        chunk_size_bytes: 1_024,
        data_shards: 0,
        parity_shards: 0,
        max_payload_size_bytes: 16_384,
        max_chunk_count: 16,
    };
    context.validate().expect("widened fixture context");
}

fn fixture_with_block_payload() -> (ProductionV2Services, Vec<KeyPair>) {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    (service, keys)
}

fn install_temporary_chunk_root(service: &mut ProductionV2Services) -> TempDir {
    let directory = TempDir::new().expect("temporary chunk root");
    service.chunk_root = directory.path().to_path_buf();
    directory
}

fn certified_fetch_task(
    service: &ProductionV2Services,
    id: u64,
    tag: EventTag,
    manifest: Option<wire::PayloadManifest>,
    round: wire::ConsensusRound,
    subject: wire::BlockSubject,
) -> BodyFetchTask {
    let certificate = wire::QuorumCertificate {
        round,
        proposal_round: round,
        phase: wire::GlobalPhase::Prepare,
        subject,
        execution_commitment: wire::ExecutionCommitment::without_topups_or_merge_carrier(
            Hash::new(b"fetch fixture parent state"),
            Hash::new(b"fetch fixture post state"),
            Hash::new(b"fetch fixture writes"),
            1,
            Hash::new(b"fetch fixture block"),
        ),
        signers: vec![0],
        aggregate_signature: vec![1],
    };
    let request = wire::CertifiedBodyRequest {
        round,
        subject,
        certificate,
        requester: service.local_peer.clone(),
        signature: vec![1],
    };
    BodyFetchTask::certified_for_test(id, tag, manifest, vec![service.local_peer.clone()], request)
}

#[test]
fn certified_fetch_fans_out_to_every_frozen_roster_archive() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let (_, _, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let request = certified_fetch_task(&service, 62, tag, None, proposal.round, proposal.subject)
        .certified_request()
        .expect("fixture certified request")
        .clone();
    assert_eq!(request.certificate.signers, vec![0]);
    let sources = service
        .context
        .roster
        .iter()
        .map(|entry| entry.validator.clone())
        .collect::<Vec<_>>();
    let expected_targets = sources
        .iter()
        .filter(|peer| *peer != &service.local_peer)
        .cloned()
        .collect::<Vec<_>>();
    let task = BodyFetchTask::certified_for_test(62, tag, None, sources.clone(), request);
    let admitted = Arc::new(Mutex::new(Vec::new()));
    let admitted_for_hook = Arc::clone(&admitted);
    service.set_exact_output_admission_hook(move |post, ticket| {
        assert!(ticket.is_none());
        let NetworkMessage::SumeragiBlock(envelope) = &post.data else {
            panic!("certified archive fanout emitted a non-Sumeragi message")
        };
        assert!(matches!(
            envelope.as_message(),
            BlockMessage::V2(message)
                if matches!(
                    &message.payload,
                    wire::ConsensusMessageV2Payload::CertifiedBodyRequest(_)
                )
        ));
        admitted_for_hook
            .lock()
            .expect("record frozen-roster archive target")
            .push(post.peer_id);
        Ok(())
    });

    service
        .enqueue_body_fetch(task.clone())
        .expect("fan out one certified request to every remote archive");

    assert_eq!(task.sources(), sources.as_slice());
    assert_eq!(
        admitted
            .lock()
            .expect("inspect frozen-roster archive targets")
            .as_slice(),
        expected_targets.as_slice()
    );
    assert_eq!(
        expected_targets,
        service.context.roster[1..]
            .iter()
            .map(|entry| entry.validator.clone())
            .collect::<Vec<_>>(),
        "every remote fixture archive is intentionally outside the one-signer QC"
    );
}

#[test]
fn replayed_proposal_signature_restores_exact_durable_payload() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let directory = TempDir::new().expect("temporary body store");
    let mut body_store =
        V2BodyStore::open(directory.path(), service.context.clone()).expect("open body store");
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let _receipt = body_store
        .store(payload.manifest().clone(), canonical_wire)
        .expect("store exact proposal body");
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let proposer = usize::try_from(proposal.proposer).expect("fixture proposer index");
    let task =
        ConsensusSignTask::for_test(7, tag, super::super::v2::SignRequest::Proposal(proposal));
    let expected_work_id = task.id();
    let completion =
        sign_consensus_task(&body_store, &service.context, &keys[proposer], task, true)
            .expect("sign replayed proposal");

    let V2IoCompletion::Signature {
        work_id,
        signature,
        outbound_payload: Some(restored),
    } = completion
    else {
        panic!("proposal replay must restore its outbound payload");
    };
    assert_eq!(work_id, expected_work_id);
    assert!(!signature.is_empty());
    assert_eq!(restored, payload);
}

#[cfg(feature = "bls")]
#[test]
fn nonzero_view_proposal_intent_replays_through_production_services() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let context = service.context.clone();
    let target_view = (1_u64
        ..=u64::try_from(context.roster.len()).expect("fixture roster length fits u64"))
        .find(|view| context.leader(*view) == 0)
        .expect("round-robin leader rotation returns to genesis authority");
    let local_validator = context.leader(target_view);
    let local_index = usize::try_from(local_validator).expect("fixture leader index");
    assert_eq!(local_index, 0);
    service.local_validator = Some(local_validator);
    service.local_peer = context.roster[local_index].validator.clone();
    service.key_pair = keys[local_index].clone();
    let signature_policy =
        BlockSignaturePolicy::GenesisAuthority(keys[local_index].public_key().clone());

    let proofs_of_possession = keys
        .iter()
        .map(|key| {
            iroha_crypto::bls_normal_pop_prove(key.private_key())
                .expect("fixture proof of possession")
        })
        .collect::<Vec<_>>();
    let fingerprints = AdapterFingerprints {
        node: Hash::new(b"nonzero-view-restart-node"),
        build: Hash::new(b"nonzero-view-restart-build"),
        config: Hash::new(b"nonzero-view-restart-config"),
    };
    let consensus_key_hash = [0xA6; 32];
    let directory = TempDir::new().expect("restart storage root");
    let wal_path = directory
        .path()
        .join("wal")
        .join("00000000000000000001.wal");
    let body_root = directory.path().join("bodies");
    std::fs::create_dir_all(wal_path.parent().expect("WAL parent directory"))
        .expect("create WAL parent directory");
    let verified = VerifiedHeightContext::genesis(context.clone(), proofs_of_possession.clone())
        .expect("verify restart context");
    let (mut adapter, startup) = SumeragiV2Adapter::open(
        wal_path.clone(),
        verified,
        Some(local_validator),
        Generation::new(context.height),
        consensus_key_hash,
        fingerprints,
        DeferredAdmissionOrdinalSource::new(0),
    )
    .expect("open pre-crash adapter");
    assert!(startup.is_empty());

    let timeout_round = wire::ConsensusRound {
        context_id: context.id(),
        height: context.height,
        view: target_view - 1,
    };
    let timeout_signers = vec![0, 1, 2];
    let timeout_shares = timeout_signers
        .iter()
        .map(|signer| {
            let vote = wire::TimeoutVote {
                round: timeout_round,
                highest_prepare_qc: None,
                signer: *signer,
                signature: Vec::new(),
            };
            Signature::new(
                keys[usize::try_from(*signer).expect("fixture timeout signer")].private_key(),
                &vote.signature_preimage(),
            )
            .payload()
            .to_vec()
        })
        .collect::<Vec<_>>();
    let timeout_share_refs = timeout_shares.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let timeout_certificate = wire::TimeoutCertificate {
        round: timeout_round,
        groups: vec![wire::TimeoutVoteGroup {
            highest_prepare_qc: None,
            signers: timeout_signers,
            aggregate_signature: iroha_crypto::bls_normal_aggregate_signatures(&timeout_share_refs)
                .expect("aggregate fixture timeout certificate"),
        }],
    };
    let authenticated_timeout = adapter
        .authenticate(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::TimeoutCertificate(timeout_certificate.clone()),
        ))
        .expect("authenticate timeout certificate");
    let view_effects = adapter
        .receive_authenticated(authenticated_timeout)
        .expect("durably install timeout certificate")
        .into_effects();
    let pre_crash_tag = view_effects
        .iter()
        .find_map(|effect| match effect {
            AdapterEffect::EnterView { tag, .. } => Some(*tag),
            _ => None,
        })
        .expect("timeout certificate enters its successor view");
    assert_eq!(pre_crash_tag.view(), target_view);
    let directive = adapter
        .local_proposal_directive()
        .expect("read post-timeout proposal directive");
    assert_eq!(directive.tag(), pre_crash_tag);
    assert_eq!(directive.leader(), local_validator);

    let (canonical_wire, payload) = proposal_body_and_payload_at_view(&context, &keys, target_view);
    let proposal_round = payload.manifest().round;
    let proposal_subject = payload.manifest().subject;
    let mut body_store =
        V2BodyStore::open_with_policy(&body_root, context.clone(), signature_policy.clone())
            .expect("open pre-crash body store");
    let durable = body_store
        .store(payload.manifest().clone(), canonical_wire)
        .expect("persist exact nonzero-view body");
    let validation_commitment = wire::ExecutionCommitment::without_topups_or_merge_carrier(
        Hash::new(b"restart parent state"),
        Hash::new(b"restart post state"),
        Hash::new(b"restart ordinary writes"),
        1,
        Hash::new(b"restart executed block wire"),
    );
    let validated = body_store
        .validate(&durable, |_| Ok::<_, &'static str>(validation_commitment))
        .expect("persist exact nonzero-view validation marker");
    let signing = adapter
        .local_proposal_ready(
            directive.tag(),
            payload.manifest().clone(),
            &durable,
            &validated,
        )
        .expect("persist nonzero-view proposal intent")
        .into_effects();
    assert!(matches!(
        signing.as_slice(),
        [AdapterEffect::Sign {
            tag,
            request: SignRequest::Proposal(proposal),
        }] if *tag == pre_crash_tag
            && proposal.round == proposal_round
            && proposal.subject == proposal_subject
            && matches!(
                &proposal.justification,
                wire::ProposalJustification::Timeout(timeout)
                    if timeout.timeout_certificate == timeout_certificate
            )
    ));
    drop(adapter);
    drop(body_store);

    let verified = VerifiedHeightContext::genesis(context.clone(), proofs_of_possession)
        .expect("reverify restart context");
    let (adapter, startup_effects) = SumeragiV2Adapter::open(
        wal_path,
        verified,
        Some(local_validator),
        Generation::new(context.height),
        consensus_key_hash,
        fingerprints,
        DeferredAdmissionOrdinalSource::new(0),
    )
    .expect("reopen adapter from safety WAL");
    let replayed_tag = match startup_effects.as_slice() {
        [
            AdapterEffect::Sign {
                tag,
                request: SignRequest::Proposal(proposal),
            },
        ] => {
            assert_eq!(proposal.round, proposal_round);
            assert_eq!(proposal.subject, proposal_subject);
            assert!(matches!(
                &proposal.justification,
                wire::ProposalJustification::Timeout(timeout)
                    if timeout.timeout_certificate == timeout_certificate
            ));
            *tag
        }
        effects => panic!("unexpected nonzero-view startup effects: {effects:?}"),
    };
    let expected_replayed_tag =
        EventTag::new(context.height, target_view, Generation::new(context.height));
    assert_eq!(replayed_tag, expected_replayed_tag);

    let started_at = Instant::now();
    let (runtime, startup_effects) = SerializedV2Runtime::new(
        adapter,
        startup_effects,
        started_at,
        Duration::from_secs(2),
        RuntimeQueueConfig::new(8, 2, 2),
    )
    .expect("construct replay runtime");
    let output_guard = ConsensusOutputGuard::isolated();
    let (mut executor, reopened_body_store) = V2EffectExecutor::open(
        runtime,
        &body_root,
        context.clone(),
        service.local_peer.clone(),
        Some(local_validator),
        signature_policy,
        Arc::clone(&output_guard),
        EffectQueueConfig::default(),
    )
    .expect("reopen exact-body executor");
    assert_eq!(executor.current_tag(), replayed_tag);
    assert!(
        reopened_body_store
            .recovered(proposal_round, proposal_subject)
            .expect("read recovered proposal body")
            .is_some()
    );

    let (command_tx, command_rx, admission) = test_io_command_channel(4);
    let (completion_tx, completion_rx) = mpsc::sync_channel(4);
    service.active_tag = replayed_tag;
    service.output_guard = Arc::clone(&output_guard);
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: None,
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    });
    let expected_targets = service.remote_voters().into_iter().collect::<BTreeSet<_>>();
    let admitted_posts = Arc::new(Mutex::new(Vec::new()));
    let admitted_posts_for_hook = Arc::clone(&admitted_posts);
    service.set_exact_output_admission_hook(move |post, ticket| {
        assert!(ticket.is_none());
        admitted_posts_for_hook
            .lock()
            .expect("lock admitted replay outputs")
            .push(post);
        Ok(())
    });
    executor
        .consume_effects(startup_effects, &mut service)
        .expect("dispatch replayed proposal signature");
    assert_eq!(executor.status().pending_signatures, 1);
    let (proposal_work_id, proposal_completion) = match command_rx.try_recv() {
        Ok(V2IoCommand::Sign {
            task,
            restore_outbound_payload,
        }) => {
            assert!(restore_outbound_payload);
            assert_eq!(task.tag(), replayed_tag);
            assert!(matches!(
                task.request(),
                SignRequest::Proposal(proposal)
                    if proposal.round == proposal_round
                        && proposal.subject == proposal_subject
            ));
            let work_id = task.id();
            let completion = sign_consensus_task(
                &reopened_body_store,
                &context,
                &service.key_pair,
                task,
                restore_outbound_payload,
            )
            .expect("sign replayed production proposal");
            (work_id, completion)
        }
        _ => panic!("expected replayed production proposal signature"),
    };
    command_rx.complete_work(proposal_work_id);
    completion_tx
        .try_send(proposal_completion)
        .expect("return production signature completion");
    assert_eq!(
        service
            .drain_completions(&mut executor)
            .expect("restore replayed outbound chunks"),
        1
    );
    let retained = service
        .outbound_chunks
        .get(&HashOf::new(payload.manifest()))
        .expect("replayed proposal restores exact outbound chunks before broadcast");
    assert_eq!(retained.owner, replayed_tag);
    assert_eq!(retained.round, proposal_round);
    assert_eq!(retained.subject, proposal_subject);

    executor
        .arm_live_clocks(started_at)
        .expect("arm post-recovery pacemaker");
    assert_eq!(
        executor
            .step(started_at, &mut service)
            .expect("broadcast replayed proposal and continue consensus"),
        EffectExecutorStep::Advanced { effects: 2 }
    );
    let prepare = match command_rx.try_recv() {
        Ok(V2IoCommand::Sign {
            task,
            restore_outbound_payload: false,
        }) => task,
        _ => panic!("proposal broadcast must re-enter progress with a Prepare vote"),
    };
    assert_eq!(prepare.tag(), replayed_tag);
    assert!(matches!(
        prepare.request(),
        SignRequest::Vote(vote)
            if vote.phase == wire::GlobalPhase::Prepare
                && vote.round == proposal_round
                && vote.subject == proposal_subject
    ));
    assert_eq!(executor.current_tag(), replayed_tag);
    assert_eq!(service.active_tag, replayed_tag);
    assert_eq!(executor.status().pending_signatures, 1);
    let admitted_posts = admitted_posts
        .lock()
        .expect("inspect admitted replay outputs");
    let mut proposal_targets = BTreeSet::new();
    let mut chunk_targets = BTreeSet::new();
    for post in admitted_posts.iter() {
        let NetworkMessage::SumeragiBlock(envelope) = &post.data else {
            panic!("replayed proposal emitted a non-Sumeragi message");
        };
        let BlockMessage::V2(message) = envelope.as_message() else {
            panic!("replayed proposal emitted a lane message");
        };
        match &message.payload {
            wire::ConsensusMessageV2Payload::Proposal(proposal) => {
                assert_eq!(proposal.round, proposal_round);
                assert_eq!(proposal.subject, proposal_subject);
                assert!(proposal_targets.insert(post.peer_id.clone()));
            }
            wire::ConsensusMessageV2Payload::PayloadChunk(chunk) => {
                assert_eq!(chunk.manifest_hash, HashOf::new(payload.manifest()));
                chunk_targets.insert(post.peer_id.clone());
            }
            payload => panic!("unexpected replay output payload: {payload:?}"),
        }
    }
    assert_eq!(proposal_targets, expected_targets);
    assert_eq!(chunk_targets, expected_targets);
    drop(service.io.take());
}

#[test]
fn replayed_proposal_signature_rejects_missing_durable_payload() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let directory = TempDir::new().expect("temporary body store");
    let body_store = V2BodyStore::open(directory.path(), service.context.clone())
        .expect("open empty body store");
    let (_, _, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let proposer = usize::try_from(proposal.proposer).expect("fixture proposer index");
    let error = match sign_consensus_task(
        &body_store,
        &service.context,
        &keys[proposer],
        ConsensusSignTask::for_test(8, tag, super::super::v2::SignRequest::Proposal(proposal)),
        true,
    ) {
        Ok(_) => panic!("missing durable proposal body must fail closed"),
        Err(error) => error,
    };
    assert!(error.contains("no durable exact body"));
}

#[test]
fn proposal_signing_restores_chunks_only_when_outbound_payload_is_absent() {
    let (mut service, keys) = fixture();
    allow_fixture_block_payload(&mut service.context);
    let (command_tx, command_rx, admission) = test_io_command_channel(2);
    let (_completion_tx, completion_rx) = mpsc::sync_channel(2);
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: None,
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    });
    let (_, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );

    service
        .enqueue_consensus_sign(ConsensusSignTask::for_test(
            9,
            tag,
            super::super::v2::SignRequest::Proposal(proposal.clone()),
        ))
        .expect("queue replayed proposal signature");
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::Sign {
            restore_outbound_payload: true,
            ..
        })
    ));

    service
        .register_outbound_payload(tag, payload)
        .expect("register live proposal payload");
    service
        .enqueue_consensus_sign(ConsensusSignTask::for_test(
            10,
            tag,
            super::super::v2::SignRequest::Proposal(proposal),
        ))
        .expect("queue live proposal signature");
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::Sign {
            restore_outbound_payload: false,
            ..
        })
    ));

    // No worker owns this synthetic channel; remove it before service Drop
    // attempts the production shutdown handshake.
    drop(service.io.take());
}

#[test]
fn completion_sources_alternate_under_simultaneous_bursts() {
    let (mut service, _) = fixture();
    let (command_tx, _command_rx, admission) = test_io_command_channel(2);
    let (completion_tx, completion_rx) = mpsc::sync_channel(2);
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: None,
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    });
    completion_tx
        .try_send(V2IoCompletion::AuxiliaryNoop)
        .expect("first I/O completion");
    completion_tx
        .try_send(V2IoCompletion::AuxiliaryNoop)
        .expect("second I/O completion");

    let payload = b"completion fairness body";
    let subject = wire::BlockSubject {
        parent_block_hash: None,
        block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
            b"completion fairness block",
        )),
        payload_hash: Hash::new(payload),
    };
    let round = wire::ConsensusRound {
        context_id: service.context.id(),
        height: service.context.height,
        view: 0,
    };
    let manifest = encode_payload(&service.context, round, subject, payload)
        .expect("encode completion fairness body")
        .manifest()
        .clone();
    let completion_tag = EventTag::new(
        service.context.height,
        round.view,
        Generation::new(service.context.height),
    );
    for id in 1..=2 {
        service
            .local_completions
            .push_back(LocalCompletion::Reconstructed {
                task: BodyFetchTask::ordinary_for_test(id, completion_tag, manifest.clone()),
                manifest: manifest.clone(),
                body: payload.to_vec().into(),
            });
    }

    assert!(matches!(
        service.take_next_completion(true),
        IoCompletionTake {
            completion: Some(PendingServiceCompletion::Io { .. }),
            ..
        }
    ));
    let first_local = service.take_next_completion(true);
    let IoCompletionTake {
        completion:
            Some(PendingServiceCompletion::Local(LocalCompletion::Reconstructed {
                task: first_task,
                ..
            })),
        ..
    } = first_local
    else {
        panic!("the local source must follow the first I/O completion");
    };
    service
        .complete_body_reconstruction_fetch(&first_task)
        .expect("successful reducer admission retires the exact local owner");
    assert!(matches!(
        service.take_next_completion(true),
        IoCompletionTake {
            completion: Some(PendingServiceCompletion::Io { .. }),
            ..
        }
    ));
    let second_local = service.take_next_completion(true);
    let IoCompletionTake {
        completion:
            Some(PendingServiceCompletion::Local(LocalCompletion::Reconstructed {
                task: second_task,
                ..
            })),
        ..
    } = second_local
    else {
        panic!("the local source must follow the second I/O completion");
    };
    service
        .complete_body_reconstruction_fetch(&second_task)
        .expect("successful reducer admission retires the exact local owner");
    assert!(matches!(
        service.take_next_completion(true),
        IoCompletionTake {
            completion: None,
            retained_runtime: false
        }
    ));

    drop(service.io.take());
}

#[test]
fn exact_serve_predecessor_episode_services_older_local_without_admitting_later_io() {
    let (mut service, _) = fixture();
    let (command_tx, _command_rx, admission) = test_io_command_channel(2);
    let (completion_tx, completion_rx) = mpsc::sync_channel(2);
    let later_ordinal = 70_u128;
    let later_work_id = EffectWorkId::for_test(70);
    try_send_tracked_completion_with_lifecycle_ordinal(
        &completion_tx,
        &admission,
        V2IoCompletion::Signature {
            work_id: later_work_id,
            signature: vec![0x70],
            outbound_payload: None,
        },
        Some(later_ordinal),
    )
    .expect("retain a completion created after the exact Serve ticket");
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: None,
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    });

    let payload = b"older local reconstruction";
    let subject = wire::BlockSubject {
        parent_block_hash: None,
        block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
            b"older local reconstruction block",
        )),
        payload_hash: Hash::new(payload),
    };
    let round = wire::ConsensusRound {
        context_id: service.context.id(),
        height: service.context.height,
        view: 0,
    };
    let manifest = encode_payload(&service.context, round, subject, payload)
        .expect("encode older local reconstruction")
        .manifest()
        .clone();
    let tag = EventTag::new(
        service.context.height,
        round.view,
        Generation::new(service.context.height),
    );
    let older_task = BodyFetchTask::ordinary_for_test(7, tag, manifest.clone());
    service
        .local_completions
        .push_back(LocalCompletion::Reconstructed {
            task: older_task.clone(),
            manifest,
            body: payload.to_vec().into(),
        });

    let first_ticket_ordinal = 50;
    let IoCompletionTake {
        completion:
            Some(PendingServiceCompletion::Local(LocalCompletion::Reconstructed { task, .. })),
        retained_runtime: false,
    } = service.take_exact_serve_predecessor_completion(true, first_ticket_ordinal)
    else {
        panic!("the strictly older local reconstruction must own the bounded episode");
    };
    assert_eq!(task, older_task);
    service
        .complete_body_reconstruction_fetch(&task)
        .expect("successful predecessor admission retires the exact local owner");
    assert!(service.local_completions.is_empty());
    assert!(service.held_io_completion.is_none());
    assert_eq!(
        service
            .io
            .as_ref()
            .expect("attached completion corridor")
            .completion_snapshot(Instant::now())
            .depth,
        1,
        "the later I/O completion must remain outside runtime"
    );

    for fresh_ticket_ordinal in first_ticket_ordinal..=later_ordinal {
        assert!(matches!(
            service.take_exact_serve_predecessor_completion(true, fresh_ticket_ordinal),
            IoCompletionTake {
                completion: None,
                retained_runtime: false,
            }
        ));
        assert!(service.held_io_completion.is_none());
    }
    assert_eq!(
        service
            .io
            .as_ref()
            .expect("attached completion corridor")
            .completion_snapshot(Instant::now())
            .depth,
        1,
        "retransmission churn cannot let an equal-or-later completion overtake its ticket"
    );

    assert!(matches!(
        service.take_exact_serve_predecessor_completion(true, later_ordinal + 1),
        IoCompletionTake {
            completion: Some(PendingServiceCompletion::Io {
                completion: V2IoCompletion::Signature { work_id, .. },
                ownership_position: 0,
            }),
            retained_runtime: false,
        } if work_id == later_work_id
    ));
    service
        .io
        .as_ref()
        .expect("attached completion corridor")
        .admission
        .acknowledge_completion_at(0);
    drop(service.io.take());
}

#[test]
fn repeated_exact_serve_claims_close_all_older_sources_before_later_io() {
    let (mut service, keys) = fixture_with_block_payload();
    let (_, _, proposal) = proposal_body_and_payload(&service.context, &keys);
    let request = authenticated_serve_request(
        &service.context,
        &keys[1],
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let via = service.context.roster[0].validator.clone();
    let (command_tx, _command_rx, admission) = test_io_command_channel(4);
    for expected in 1_u128..=4 {
        assert_eq!(
            command_tx
                .queue
                .lifecycle_ordinals
                .reserve_one()
                .expect("reserve pre-ticket lifecycle ordinal"),
            expected
        );
    }
    let (ingress, gate) = gated_fair_ingress(&service.context, &command_tx);
    assert!(matches!(
        ingress.try_push(certified_serve_inbound(request.request(), via)),
        Ok(FairV2IngressPushDisposition::Enqueued)
    ));
    let barrier = command_tx
        .serve_barrier()
        .expect("inspect repeated-claim barrier")
        .expect("admitted exact request owns a barrier");
    assert_eq!(barrier.scheduler_ordinal(), 5);
    assert_eq!(
        command_tx
            .queue
            .lifecycle_ordinals
            .reserve_one()
            .expect("reserve adversarial post-ticket lifecycle ordinal"),
        6
    );

    let (completion_tx, completion_rx) = mpsc::sync_channel(2);
    let older_io_work_id = EffectWorkId::for_test(1);
    try_send_tracked_completion_with_lifecycle_ordinal(
        &completion_tx,
        &admission,
        V2IoCompletion::Signature {
            work_id: older_io_work_id,
            signature: vec![0x01],
            outbound_payload: None,
        },
        Some(1),
    )
    .expect("retain first strictly older I/O completion");
    let later_io_work_id = EffectWorkId::for_test(6);
    try_send_tracked_completion_with_lifecycle_ordinal(
        &completion_tx,
        &admission,
        V2IoCompletion::Signature {
            work_id: later_io_work_id,
            signature: vec![0x06],
            outbound_payload: None,
        },
        Some(6),
    )
    .expect("retain later-rank I/O completion");
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: None,
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    });

    let payload = b"same-rank replacement source";
    let subject = wire::BlockSubject {
        parent_block_hash: None,
        block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
            b"same-rank replacement source block",
        )),
        payload_hash: Hash::new(payload),
    };
    let round = wire::ConsensusRound {
        context_id: service.context.id(),
        height: service.context.height,
        view: 0,
    };
    let manifest = encode_payload(&service.context, round, subject, payload)
        .expect("encode same-rank replacement source")
        .manifest()
        .clone();
    let tag = EventTag::new(
        service.context.height,
        round.view,
        Generation::new(service.context.height),
    );
    let older_local_task = BodyFetchTask::ordinary_for_test(1, tag, manifest.clone());
    service
        .local_completions
        .push_back(LocalCompletion::Reconstructed {
            task: older_local_task.clone(),
            manifest,
            body: payload.to_vec().into(),
        });

    assert!(
        service
            .claim_certified_serve_runtime_episode(barrier)
            .expect("claim first bounded predecessor turn")
    );
    assert!(matches!(
        service.take_exact_serve_predecessor_completion(
            true,
            barrier.scheduler_ordinal()
        ),
        IoCompletionTake {
            completion: Some(PendingServiceCompletion::Io {
                completion: V2IoCompletion::Signature { work_id, .. },
                ownership_position: 0,
            }),
            retained_runtime: false,
        } if work_id == older_io_work_id
    ));
    service
        .io
        .as_ref()
        .expect("attached completion corridor")
        .admission
        .acknowledge_completion_at(0);
    service
        .finish_certified_serve_runtime_episode_turn(barrier, true)
        .expect("remaining same-rank local owner reopens the episode");

    assert!(
        service
            .claim_certified_serve_runtime_episode(barrier)
            .expect("claim second bounded predecessor turn")
    );
    let IoCompletionTake {
        completion:
            Some(PendingServiceCompletion::Local(LocalCompletion::Reconstructed { task, .. })),
        retained_runtime: false,
    } = service.take_exact_serve_predecessor_completion(true, barrier.scheduler_ordinal())
    else {
        panic!("the second turn must select the same-rank replacement owner");
    };
    assert_eq!(task, older_local_task);
    service
        .complete_body_reconstruction_fetch(&task)
        .expect("retire second strictly older source");
    assert!(matches!(
        service.take_exact_serve_predecessor_completion(true, barrier.scheduler_ordinal()),
        IoCompletionTake {
            completion: None,
            retained_runtime: false,
        }
    ));
    service
        .finish_certified_serve_runtime_episode_turn(barrier, false)
        .expect("later-rank I/O cannot keep the older-owner episode open");
    assert!(
        !service
            .claim_certified_serve_runtime_episode(barrier)
            .expect("completed episode cannot be reclaimed")
    );
    assert_eq!(
        service
            .io
            .as_ref()
            .expect("attached completion corridor")
            .completion_snapshot(Instant::now())
            .depth,
        1,
        "later-rank completion remains outside runtime until after target ingress"
    );
    assert!(matches!(
        service.take_exact_serve_predecessor_completion(true, barrier.scheduler_ordinal()),
        IoCompletionTake {
            completion: None,
            retained_runtime: false,
        }
    ));

    ingress.close();
    ingress
        .unbind_certified_serve_gate(&gate)
        .expect("retire repeated-claim gate");
    drop(service.io.take());
}

#[test]
fn exact_serve_claim_waits_out_full_control_prefix_before_older_causal_admission() {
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
    let (command_tx, command_rx, _admission) = test_io_command_channel(1);
    assert_eq!(
        command_tx
            .queue
            .lifecycle_ordinals
            .reserve_one()
            .expect("reserve the causal predecessor ordinal"),
        1
    );
    command_tx
        .try_send_as(
            V2IoAdmissionClass::Control,
            V2IoCommand::LoadCandidate {
                acquisition_id: LockedCandidateAcquisitionId(90),
                subject: proposal.subject,
            },
        )
        .expect("fill the sole physical slot with a frozen Control predecessor");
    let (ingress, gate) = gated_fair_ingress(&service.context, &command_tx);
    assert!(matches!(
        ingress.try_push(certified_serve_inbound(request.request(), via)),
        Ok(FairV2IngressPushDisposition::Enqueued)
    ));
    let barrier = command_tx
        .serve_barrier()
        .expect("inspect the exact barrier")
        .expect("the admitted target owns a barrier");
    assert_eq!(barrier.scheduler_ordinal(), 2);
    assert!(
        command_tx
            .claim_serve_runtime_episode(barrier)
            .expect("claim the bounded causal predecessor turn")
    );
    assert!(
        !command_tx
            .serve_runtime_predecessor_capacity_available(barrier)
            .expect("inspect the full frozen prefix"),
        "the runner must wait instead of dispatching a retained effect into a full queue"
    );

    let tag = EventTag::new(
        service.context.height,
        proposal.round.view,
        Generation::new(service.context.height),
    );
    let sign = |ordinal| V2IoCommand::Sign {
        task: ConsensusSignTask::for_test(
            ordinal,
            tag,
            super::super::v2::SignRequest::Proposal(proposal.clone()),
        ),
        restore_outbound_payload: false,
    };
    assert!(matches!(
        command_tx.try_send(sign(1)),
        Err(V2IoTrySendError::Full(_))
    ));
    assert!(matches!(
        command_tx.try_send(sign(2)),
        Err(V2IoTrySendError::Full(_))
    ));
    assert!(matches!(
        command_tx.try_send_as(
            V2IoAdmissionClass::Control,
            V2IoCommand::LoadCandidate {
                acquisition_id: LockedCandidateAcquisitionId(91),
                subject: proposal.subject,
            },
        ),
        Err(V2IoTrySendError::Full(_))
    ));

    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::LoadCandidate {
            acquisition_id: LockedCandidateAcquisitionId(90),
            ..
        })
    ));
    assert!(
        command_tx
            .serve_runtime_predecessor_capacity_available(barrier)
            .expect("the drained Control prefix releases causal capacity")
    );
    command_tx
        .try_send(sign(1))
        .expect("the claimed turn admits its strictly older causal owner");
    {
        let state = command_tx.queue.lock();
        assert!(matches!(
            state
                .serve_ingress_reservation
                .as_ref()
                .map(|reservation| reservation.runtime_episode),
            Some(CertifiedServeRuntimeEpisodeState::Claimed {
                predecessor_ordinal: Some(1)
            })
        ));
    }
    assert!(matches!(
        command_tx.try_send(sign(2)),
        Err(V2IoTrySendError::Full(_))
    ));
    assert!(matches!(
        command_tx.try_send(sign(3)),
        Err(V2IoTrySendError::Full(_))
    ));
    assert!(matches!(
        command_tx.try_send_as(
            V2IoAdmissionClass::Control,
            V2IoCommand::LoadCandidate {
                acquisition_id: LockedCandidateAcquisitionId(92),
                subject: proposal.subject,
            },
        ),
        Err(V2IoTrySendError::Full(_))
    ));
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::Sign { task, .. }) if task.id() == EffectWorkId::for_test(1)
    ));
    command_rx.complete_work(EffectWorkId::for_test(1));
    command_tx.acknowledge_completion(EffectWorkId::for_test(1));

    let _prepared = command_tx
        .prepare_reserved_serve(
            CertifiedServeOwnerKey::Roster(requester.clone()),
            request.clone(),
        )
        .expect("materialize the uncommitted exact target");
    {
        let state = command_tx.queue.lock();
        assert!(matches!(
            state.commands.front(),
            Some(V2IoCommand::Serve { .. })
        ));
    }
    assert!(
        command_tx
            .serve_runtime_predecessor_capacity_available(barrier)
            .expect("the older owner can borrow the uncommitted target unit")
    );
    command_tx
        .try_send(sign(1))
        .expect("same-rank causal replacement precedes the materialized target");
    {
        let state = command_tx.queue.lock();
        assert!(matches!(
            state.commands.front(),
            Some(V2IoCommand::Sign { task, .. })
                if task.id() == EffectWorkId::for_test(1)
        ));
        let lifecycle_id = state
            .serve_barrier
            .expect("the exact logical barrier remains installed");
        assert_eq!(
            state.serves.get(&lifecycle_id).map(|serve| serve.state),
            Some(V2IoServeState::PendingCapacity),
            "only the physical target unit transfers to the same-rank predecessor"
        );
    }
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::Sign { task, .. }) if task.id() == EffectWorkId::for_test(1)
    ));
    {
        let state = command_tx.queue.lock();
        assert!(matches!(
            state.commands.front(),
            Some(V2IoCommand::Serve { .. })
        ));
    }
    command_rx.complete_work(EffectWorkId::for_test(1));
    command_tx.acknowledge_completion(EffectWorkId::for_test(1));
    command_tx
        .finish_serve_runtime_episode_turn(barrier, false)
        .expect("the mandatory full recheck seals the exhausted causal episode");
    assert!(
        !command_tx
            .claim_serve_runtime_episode(barrier)
            .expect("sealed causal ownership cannot be resurrected")
    );

    let (admission, committed) = drain_and_commit_gated_serve(
        &ingress,
        &command_tx,
        CertifiedServeOwnerKey::Roster(requester),
        &request,
    );
    assert!(matches!(committed, CertifiedServeCommit::Queued));
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::Serve { lifecycle_id, .. }) if lifecycle_id == admission.lifecycle_id
    ));
    ingress.close();
    ingress
        .unbind_certified_serve_gate(&gate)
        .expect("retire the full Control-prefix fixture gate");
}

#[test]
fn worker_completion_is_retained_behind_a_full_runtime_fifo() {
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
    try_send_tracked_completion(
        &completion_tx,
        &admission,
        V2IoCompletion::Signature {
            work_id: EffectWorkId::for_test(76),
            signature: vec![0x4b],
            outbound_payload: None,
        },
    )
    .expect("retain one completed worker result");
    let snapshot_at = Instant::now() + Duration::from_millis(250);
    let io = V2IoHandle {
        command_tx,
        completion_rx,
        join: None,
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    };

    assert!(
        !io.record_completion_service_attempt(1),
        "a free runtime slot must not accrue completion service debt"
    );
    for expected_debt in 1..=3 {
        assert!(
            io.record_completion_service_attempt(0),
            "the full runtime FIFO must retain the oldest worker completion"
        );
        let snapshot = io.completion_snapshot(snapshot_at);
        assert_eq!(snapshot.depth, 1);
        assert_eq!(snapshot.capacity, channel_capacity + 2);
        assert!(
            snapshot
                .oldest_age
                .is_some_and(|age| age >= Duration::from_millis(250))
        );
        assert_eq!(snapshot.max_service_debt, expected_debt);
    }

    assert!(matches!(
        io.try_recv_completion_unacknowledged(),
        Ok(V2IoCompletion::Signature { work_id, .. })
            if work_id == EffectWorkId::for_test(76)
    ));
    io.admission.acknowledge_completion_at(0);
    let drained = io.completion_snapshot(snapshot_at + Duration::from_millis(250));
    assert_eq!(drained.depth, 0);
    assert_eq!(drained.capacity, channel_capacity + 2);
    assert_eq!(drained.oldest_age, None);
    assert_eq!(drained.max_service_debt, 0);
}
