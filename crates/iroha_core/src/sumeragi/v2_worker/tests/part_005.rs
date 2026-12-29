#[test]
fn certified_serve_future_slot_blocks_control_and_consensus_replenishment() {
    let (service, keys) = fixture_with_block_payload();
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let request = authenticated_serve_request(
        &service.context,
        &keys[1],
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let request_hash = request.request_hash();
    let requester = request.request().requester.clone();
    let response = certified_serve_response(
        &request,
        payload.manifest().clone(),
        canonical_wire,
        &keys[0],
    );
    let (command_tx, command_rx, _admission) = one_slot_test_io_command_channel(&service.context);
    command_tx
        .try_send_as(
            V2IoAdmissionClass::Auxiliary,
            V2IoCommand::LoadCandidate {
                acquisition_id: LockedCandidateAcquisitionId(1),
                subject: proposal.subject,
            },
        )
        .expect("install the frozen auxiliary predecessor");

    assert!(matches!(
        command_tx.prepare_serve(
            CertifiedServeOwnerKey::Roster(requester.clone()),
            request.clone(),
        ),
        Err(CertifiedServePrepareError::Backpressure)
    ));
    let lifecycle_id = command_tx
        .queue
        .lock()
        .serve_barrier
        .expect("full auxiliary admission installs a future-slot owner");
    assert_eq!(lifecycle_id.admission_ordinal, 1);
    assert_eq!(lifecycle_id.request_hash, request_hash);
    assert_eq!(
        command_tx
            .queue
            .lock()
            .serves
            .get(&lifecycle_id)
            .map(|tracked| tracked.state),
        Some(V2IoServeState::PendingCapacity)
    );

    for occurrence in 2..34 {
        for class in [V2IoAdmissionClass::Consensus, V2IoAdmissionClass::Control] {
            assert!(matches!(
                command_tx.try_send_as(
                    class,
                    V2IoCommand::LoadCandidate {
                        acquisition_id: LockedCandidateAcquisitionId(occurrence),
                        subject: proposal.subject,
                    },
                ),
                Err(V2IoTrySendError::Full(_))
            ));
        }
    }
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::LoadCandidate {
            acquisition_id: LockedCandidateAcquisitionId(1),
            ..
        })
    ));
    assert_eq!(
        command_tx
            .queue
            .lock()
            .serves
            .get(&lifecycle_id)
            .map(|tracked| tracked.state),
        Some(V2IoServeState::Reserved)
    );
    assert!(matches!(
        command_rx.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));

    let prepared = command_tx
        .prepare_serve(CertifiedServeOwnerKey::Roster(requester.clone()), request)
        .expect("materialized future slot is claimed by the exact target");
    assert_eq!(prepared.lifecycle_id, lifecycle_id);
    let source = PeerId::new(KeyPair::random().public_key().clone());
    let mut route_fixture = NetworkReplyRouteTestFixture::new(source.clone());
    let route = route_fixture.mint_via(requester, source.clone());
    commit_and_terminalize_serve(&command_tx, &command_rx, &prepared, source, route, response);
    let state = command_tx.queue.lock();
    assert!(state.serve_barrier.is_none());
    assert!(state.commands.is_empty());
    assert_eq!(
        state.serves.get(&lifecycle_id).map(|tracked| tracked.state),
        Some(V2IoServeState::Terminal)
    );
}

#[test]
fn certified_serve_cross_relay_retry_replays_one_terminal_tombstone() {
    let (service, keys) = fixture_with_block_payload();
    let observer = KeyPair::random();
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let request = authenticated_serve_request(
        &service.context,
        &observer,
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let requester = request.request().requester.clone();
    let source_a = PeerId::new(KeyPair::random().public_key().clone());
    let source_b = PeerId::new(KeyPair::random().public_key().clone());
    let mut route_fixture = NetworkReplyRouteTestFixture::with_source_capacity(source_a.clone(), 2);
    let route_a = route_fixture.mint_via(requester.clone(), source_a.clone());
    let route_b = route_fixture.mint_via(requester.clone(), source_b.clone());
    let response = certified_serve_response(
        &request,
        payload.manifest().clone(),
        canonical_wire,
        &keys[0],
    );
    let expected_response = response.clone();
    let (command_tx, command_rx, _) = test_io_command_channel(4);
    let prepared = command_tx
        .prepare_serve(
            CertifiedServeOwnerKey::AuthenticatedSource(source_a.clone()),
            request.clone(),
        )
        .expect("admit observer Serve lifecycle");
    let lifecycle_id = commit_and_terminalize_serve(
        &command_tx,
        &command_rx,
        &prepared,
        source_a.clone(),
        route_a,
        response,
    );

    let retry = command_tx
        .prepare_serve(
            CertifiedServeOwnerKey::AuthenticatedSource(source_b.clone()),
            request,
        )
        .expect("cross-relay exact retry coalesces");
    assert_eq!(retry.lifecycle_id, lifecycle_id);
    assert_eq!(retry.kind, CertifiedServeAdmissionKind::Existing);
    let message = BlockMessage::V2(wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::CertifiedBodyRequest(retry.request.clone()),
    ));
    let (routes, ownership) = fair_ingress_route_owner(message, requester, source_b, route_b);
    assert!(matches!(
        command_tx
            .commit_serve(&retry, routes, ownership)
            .expect("terminal retry replays cached response"),
        CertifiedServeCommit::Replay { response, .. } if response == expected_response
    ));
    let state = command_tx.queue.lock();
    assert_eq!(state.serves.len(), 1);
    assert_eq!(
        state
            .serves
            .get(&lifecycle_id)
            .map(|tracked| &tracked.owner),
        Some(&CertifiedServeOwnerKey::AuthenticatedSource(source_a))
    );
    assert!(state.commands.is_empty());
}

#[test]
fn certified_serve_terminal_replay_waits_for_barrier_then_bypasses_full_serve_fifo() {
    let (service, keys) = fixture_with_block_payload();
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let terminal_request = authenticated_serve_request(
        &service.context,
        &keys[1],
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let newer_request = authenticated_serve_request(
        &service.context,
        &keys[2],
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let terminal_response = certified_serve_response(
        &terminal_request,
        payload.manifest().clone(),
        canonical_wire.clone(),
        &keys[0],
    );
    let expected_terminal_response = terminal_response.clone();
    let newer_response = certified_serve_response(
        &newer_request,
        payload.manifest().clone(),
        canonical_wire,
        &keys[0],
    );
    let terminal_requester = terminal_request.request().requester.clone();
    let newer_requester = newer_request.request().requester.clone();
    let terminal_source = PeerId::new(KeyPair::random().public_key().clone());
    let newer_source = PeerId::new(KeyPair::random().public_key().clone());
    let mut terminal_routes = NetworkReplyRouteTestFixture::new(terminal_source.clone());
    let mut newer_routes = NetworkReplyRouteTestFixture::new(newer_source.clone());
    let terminal_route =
        terminal_routes.mint_via(terminal_requester.clone(), terminal_source.clone());
    let newer_route = newer_routes.mint_via(newer_requester.clone(), newer_source.clone());
    let (command_tx, command_rx, admission) = one_slot_test_io_command_channel(&service.context);

    let terminal_admission = command_tx
        .prepare_serve(
            CertifiedServeOwnerKey::Roster(terminal_requester.clone()),
            terminal_request.clone(),
        )
        .expect("admit the terminal replay lifecycle");
    let terminal_id = commit_and_terminalize_serve(
        &command_tx,
        &command_rx,
        &terminal_admission,
        terminal_source.clone(),
        terminal_route.clone(),
        terminal_response,
    );
    assert_eq!(terminal_id.admission_ordinal, 1);

    command_tx
        .try_send_as(
            V2IoAdmissionClass::Auxiliary,
            V2IoCommand::LoadCandidate {
                acquisition_id: LockedCandidateAcquisitionId(70),
                subject: proposal.subject,
            },
        )
        .expect("fill the sole auxiliary Serve admission slot");
    assert!(matches!(
        command_tx.prepare_serve(
            CertifiedServeOwnerKey::Roster(newer_requester.clone()),
            newer_request.clone(),
        ),
        Err(CertifiedServePrepareError::Backpressure)
    ));
    let newer_id = command_tx
        .queue
        .lock()
        .serve_barrier
        .expect("newer request owns the single future-slot barrier");
    assert_eq!(newer_id.admission_ordinal, 2);
    assert_eq!(
        command_tx
            .serve_barrier_request_hash()
            .expect("inspect the runner-visible Serve barrier"),
        Some(newer_request.request_hash())
    );
    assert_ne!(terminal_request.request_hash(), newer_id.request_hash);
    {
        let state = command_tx.queue.lock();
        assert_eq!(
            state.serves.get(&terminal_id).map(|tracked| tracked.state),
            Some(V2IoServeState::Terminal)
        );
        assert_eq!(
            state.serves.get(&newer_id).map(|tracked| tracked.state),
            Some(V2IoServeState::PendingCapacity)
        );
        assert_eq!(state.next_serve_admission_ordinal, 2);
    }

    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::LoadCandidate {
            acquisition_id: LockedCandidateAcquisitionId(70),
            ..
        })
    ));
    let newer_admission = command_tx
        .prepare_serve(
            CertifiedServeOwnerKey::Roster(newer_requester.clone()),
            newer_request.clone(),
        )
        .expect("materialized barrier is claimed by the newer request");
    assert_eq!(newer_admission.lifecycle_id, newer_id);
    assert_eq!(newer_admission.kind, CertifiedServeAdmissionKind::New);
    let newer_message = BlockMessage::V2(wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::CertifiedBodyRequest(newer_admission.request.clone()),
    ));
    let (newer_reply_routes, newer_ownership) =
        fair_ingress_route_owner(newer_message, newer_requester, newer_source, newer_route);
    assert!(matches!(
        command_tx
            .commit_serve(&newer_admission, newer_reply_routes, newer_ownership)
            .expect("commit the materialized newer Serve barrier"),
        CertifiedServeCommit::Queued
    ));

    let queued_retry = command_tx
        .prepare_serve(
            CertifiedServeOwnerKey::Roster(terminal_requester.clone()),
            terminal_request.clone(),
        )
        .expect("terminal retry bypasses a queued newer Serve job");
    assert_eq!(queued_retry.lifecycle_id, terminal_id);
    assert_eq!(queued_retry.kind, CertifiedServeAdmissionKind::Existing);
    let queued_retry_route = terminal_routes
        .redeliver(&terminal_route)
        .expect("redeliver the terminal request while newer work is queued");
    let queued_retry_message = BlockMessage::V2(wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::CertifiedBodyRequest(queued_retry.request.clone()),
    ));
    let (queued_retry_routes, queued_retry_ownership) = fair_ingress_route_owner(
        queued_retry_message,
        terminal_requester.clone(),
        terminal_source.clone(),
        queued_retry_route.clone(),
    );
    assert!(matches!(
        command_tx
            .commit_serve(&queued_retry, queued_retry_routes, queued_retry_ownership)
            .expect("queued newer Serve work cannot delay cached replay"),
        CertifiedServeCommit::Replay { response, .. }
            if response == expected_terminal_response
    ));
    {
        let state = command_tx.queue.lock();
        assert_eq!(state.next_serve_admission_ordinal, 2);
        assert_eq!(state.serves.len(), 2);
        assert_eq!(
            state.serves.get(&terminal_id).map(|tracked| tracked.state),
            Some(V2IoServeState::Terminal)
        );
        assert_eq!(
            state.serves.get(&newer_id).map(|tracked| tracked.state),
            Some(V2IoServeState::Queued)
        );
        assert_eq!(
            state
                .commands
                .iter()
                .filter_map(V2IoCommand::serve_lifecycle_id)
                .collect::<Vec<_>>(),
            vec![newer_id]
        );
    }

    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::Serve { lifecycle_id, .. }) if lifecycle_id == newer_id
    ));
    let active_retry = command_tx
        .prepare_serve(
            CertifiedServeOwnerKey::Roster(terminal_requester.clone()),
            terminal_request,
        )
        .expect("terminal retry bypasses an active newer Serve job");
    assert_eq!(active_retry.lifecycle_id, terminal_id);
    assert_eq!(active_retry.kind, CertifiedServeAdmissionKind::Existing);
    let active_retry_route = terminal_routes
        .redeliver(&queued_retry_route)
        .expect("redeliver the terminal request while newer work is active");
    let active_retry_message = BlockMessage::V2(wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::CertifiedBodyRequest(active_retry.request.clone()),
    ));
    let (active_retry_routes, active_retry_ownership) = fair_ingress_route_owner(
        active_retry_message,
        terminal_requester,
        terminal_source,
        active_retry_route,
    );
    assert!(matches!(
        command_tx
            .commit_serve(&active_retry, active_retry_routes, active_retry_ownership)
            .expect("active newer Serve work cannot delay cached replay"),
        CertifiedServeCommit::Replay { response, .. }
            if response == expected_terminal_response
    ));
    {
        let state = command_tx.queue.lock();
        assert_eq!(state.next_serve_admission_ordinal, 2);
        assert_eq!(state.serves.len(), 2);
        assert_eq!(
            state.serves.get(&terminal_id).map(|tracked| tracked.state),
            Some(V2IoServeState::Terminal)
        );
        assert_eq!(
            state.serves.get(&newer_id).map(|tracked| tracked.state),
            Some(V2IoServeState::Active)
        );
        assert!(state.commands.is_empty());
    }
    assert_eq!(admission.queued.load(AtomicOrdering::Acquire), 1);

    command_rx
        .complete_serve_response(newer_id, &newer_response)
        .expect("seal newer terminal Serve response");
    command_tx
        .acknowledge_serve_completion(newer_id, V2IoServeTerminal::Response(newer_response))
        .expect("finish the newer Serve fixture without changing the replay tombstone");
    assert_eq!(admission.queued.load(AtomicOrdering::Acquire), 0);
}

#[test]
fn certified_serve_terminal_replay_source_retains_retired_route_and_reconnects() {
    let (service, keys) = fixture_with_block_payload();
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let request = authenticated_serve_request(
        &service.context,
        &keys[1],
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let requester = request.request().requester.clone();
    let source = PeerId::new(KeyPair::random().public_key().clone());
    let mut route_fixture = NetworkReplyRouteTestFixture::new(source.clone());
    let initial_route = route_fixture.mint_via(requester.clone(), source.clone());
    let response = certified_serve_response(
        &request,
        payload.manifest().clone(),
        canonical_wire,
        &keys[0],
    );
    let (command_tx, command_rx, _admission) = one_slot_test_io_command_channel(&service.context);
    let original = command_tx
        .prepare_serve(
            CertifiedServeOwnerKey::Roster(requester.clone()),
            request.clone(),
        )
        .expect("admit original exact Serve request");
    let lifecycle_id = commit_and_terminalize_serve(
        &command_tx,
        &command_rx,
        &original,
        source.clone(),
        initial_route.clone(),
        response,
    );

    let retired_retry = command_tx
        .prepare_serve(
            CertifiedServeOwnerKey::Roster(requester.clone()),
            request.clone(),
        )
        .expect("prepare terminal exact retry");
    assert_eq!(retired_retry.lifecycle_id, lifecycle_id);
    assert_eq!(retired_retry.kind, CertifiedServeAdmissionKind::Existing);
    let retired_route = route_fixture
        .redeliver(&initial_route)
        .expect("redeliver exact request on its retained tenure");
    let request_message = BlockMessage::V2(wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::CertifiedBodyRequest(retired_retry.request.clone()),
    ));
    let (routes, ownership) = fair_ingress_route_owner(
        request_message,
        requester.clone(),
        source.clone(),
        retired_route.clone(),
    );
    assert!(
        route_fixture.retire(&retired_route),
        "sole retry route retires before terminal replay commit"
    );
    let (recipient, routes, ownership, response) = match command_tx
        .commit_serve(&retired_retry, routes, ownership)
        .expect("retired-route exact retry coalesces with its tombstone")
    {
        CertifiedServeCommit::Replay {
            recipient,
            reply_routes,
            ingress_ownership,
            response,
        } => (recipient, reply_routes, ingress_ownership, response),
        _ => panic!("terminal exact retry must replay its retained response"),
    };
    assert!(routes.is_empty());
    service
        .post_to_peer_on_reply_routes(
            recipient,
            routes,
            ownership,
            wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::CertifiedBodyResponse(
                response,
            )),
        )
        .expect("empty validated retry routes remain source-retained");
    assert!(!service.output_guard.restart_required());
    assert!(
        !service
            .has_pending_exact_output()
            .expect("inspect empty replay fanout"),
        "a retired sole route cannot create an empty exact-output fanout"
    );

    let reconnected = command_tx
        .prepare_serve(CertifiedServeOwnerKey::Roster(requester.clone()), request)
        .expect("prepare retry after requester reconnect");
    assert_eq!(reconnected.lifecycle_id, lifecycle_id);
    let reconnected_route = route_fixture.mint_via(requester.clone(), source.clone());
    let request_message = BlockMessage::V2(wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::CertifiedBodyRequest(reconnected.request.clone()),
    ));
    let (routes, ownership) =
        fair_ingress_route_owner(request_message, requester, source, reconnected_route);
    let (recipient, routes, ownership, response) = match command_tx
        .commit_serve(&reconnected, routes, ownership)
        .expect("reconnected exact retry merges into its tombstone")
    {
        CertifiedServeCommit::Replay {
            recipient,
            reply_routes,
            ingress_ownership,
            response,
        } => (recipient, reply_routes, ingress_ownership, response),
        _ => panic!("reconnected terminal exact retry must replay"),
    };
    assert!(!routes.is_empty());
    service
        .post_to_peer_on_reply_routes(
            recipient,
            routes,
            ownership,
            wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::CertifiedBodyResponse(
                response,
            )),
        )
        .expect("reconnected exact retry acquires an active replay route");
    assert!(!service.output_guard.restart_required());
}

#[test]
fn certified_serve_terminal_rejects_mismatched_response_hash_without_releasing_owner() {
    let (service, keys) = fixture_with_block_payload();
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let request = authenticated_serve_request(
        &service.context,
        &keys[1],
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let requester = request.request().requester.clone();
    let mut response = certified_serve_response(
        &request,
        payload.manifest().clone(),
        canonical_wire,
        &keys[0],
    );
    let correct_response = response.clone();
    response.request_hash =
        HashOf::from_untyped_unchecked(Hash::new(b"wrong Serve response request hash"));
    let (command_tx, command_rx, admission) = one_slot_test_io_command_channel(&service.context);
    let prepared = command_tx
        .prepare_serve(CertifiedServeOwnerKey::Roster(requester.clone()), request)
        .expect("prepare exact Serve lifecycle");
    let source = PeerId::new(KeyPair::random().public_key().clone());
    let mut route_fixture = NetworkReplyRouteTestFixture::new(source.clone());
    let route = route_fixture.mint_via(requester.clone(), source.clone());
    let message = BlockMessage::V2(wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::CertifiedBodyRequest(prepared.request.clone()),
    ));
    let (routes, ownership) = fair_ingress_route_owner(message, requester, source, route);
    assert!(matches!(
        command_tx
            .commit_serve(&prepared, routes, ownership)
            .expect("commit exact Serve lifecycle"),
        CertifiedServeCommit::Queued
    ));
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::Serve { lifecycle_id, .. })
            if lifecycle_id == prepared.lifecycle_id
    ));
    command_rx
        .complete_serve_response(prepared.lifecycle_id, &correct_response)
        .expect("seal exact terminal response");

    let error = command_tx
        .serve_completion_ownership(prepared.lifecycle_id, response.request_hash)
        .expect_err("wrong request hash cannot acquire pre-send ownership");
    assert!(error.contains("changed its exact Serve request hash before delivery"));
    command_tx
        .serve_completion_ownership(prepared.lifecycle_id, correct_response.request_hash)
        .expect("correct request hash retains pre-send ownership");

    let error = command_tx
        .acknowledge_serve_completion(prepared.lifecycle_id, V2IoServeTerminal::Response(response))
        .expect_err("wrong request hash cannot become a replay tombstone");
    assert!(error.contains("changed its exact Serve request hash"));
    assert_eq!(
        command_tx
            .queue
            .lock()
            .serves
            .get(&prepared.lifecycle_id)
            .map(|tracked| tracked.state),
        Some(V2IoServeState::CompletionPending)
    );
    assert_eq!(admission.queued.load(AtomicOrdering::Acquire), 1);

    command_tx
        .acknowledge_serve_completion(
            prepared.lifecycle_id,
            V2IoServeTerminal::Response(correct_response),
        )
        .expect("correct exact response becomes the terminal tombstone");
    assert_eq!(admission.queued.load(AtomicOrdering::Acquire), 0);
}

#[test]
fn certified_serve_observer_owner_contains_prepare_and_commit_subfamilies() {
    let (service, keys) = fixture_with_block_payload();
    let observer = KeyPair::random();
    let other_observer = KeyPair::random();
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let prepare = authenticated_serve_request(
        &service.context,
        &observer,
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let commit = authenticated_serve_request(
        &service.context,
        &observer,
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Commit,
    );
    let source_a = PeerId::new(KeyPair::random().public_key().clone());
    let source_b = PeerId::new(KeyPair::random().public_key().clone());
    let requester = prepare.request().requester.clone();
    let mut route_fixture = NetworkReplyRouteTestFixture::new(source_a.clone());
    let route = route_fixture.mint_via(requester, source_a.clone());
    let response = certified_serve_response(
        &prepare,
        payload.manifest().clone(),
        canonical_wire,
        &keys[0],
    );
    let admission = Arc::new(V2IoAdmission::new(1, 1).expect("one auxiliary owner"));
    let (command_tx, command_rx) =
        v2_io_command_channel(admission.capacity(), 0, 1, 1, Arc::clone(&admission));
    let prepared = command_tx
        .prepare_serve(
            CertifiedServeOwnerKey::AuthenticatedSource(source_a.clone()),
            prepare,
        )
        .expect("observer Prepare family");
    commit_and_terminalize_serve(
        &command_tx,
        &command_rx,
        &prepared,
        source_a.clone(),
        route,
        response,
    );

    let commit_admission = command_tx
        .prepare_serve(
            CertifiedServeOwnerKey::AuthenticatedSource(source_b),
            commit,
        )
        .expect("same observer owns an independent Commit subfamily");
    assert_eq!(commit_admission.lifecycle_id.admission_ordinal, 2);
    assert_eq!(
        command_tx
            .queue
            .lock()
            .serves
            .get(&commit_admission.lifecycle_id)
            .map(|tracked| tracked.owner.clone()),
        Some(CertifiedServeOwnerKey::AuthenticatedSource(
            source_a.clone()
        ))
    );
    command_tx
        .abort_serve(commit_admission)
        .expect("abort observer ownership replacement");

    let other = authenticated_serve_request(
        &service.context,
        &other_observer,
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    assert!(matches!(
        command_tx.prepare_serve(
            CertifiedServeOwnerKey::AuthenticatedSource(source_a),
            other,
        ),
        Err(CertifiedServePrepareError::Rejected(reason))
            if reason.contains("bounded Serve quota")
    ));
}

struct TerminalRosterServeFixture {
    context: wire::HeightContext,
    requester_key: KeyPair,
    proposal: wire::Proposal,
    original: AuthenticatedCertifiedBodyRequest,
    requester: PeerId,
    command_tx: V2IoCommandSender,
    command_rx: Option<V2IoCommandReceiver>,
    admission: Arc<V2IoAdmission>,
    original_id: CertifiedServeLifecycleId,
}

impl TerminalRosterServeFixture {
    fn new(one_slot: bool) -> Self {
        let (service, keys) = fixture_with_block_payload();
        let (canonical_wire, payload, proposal) =
            proposal_body_and_payload(&service.context, &keys);
        let requester_key = keys[1].clone();
        let original = authenticated_serve_request(
            &service.context,
            &requester_key,
            proposal.round,
            proposal.subject,
            wire::GlobalPhase::Prepare,
        );
        let requester = original.request().requester.clone();
        let source = PeerId::new(KeyPair::random().public_key().clone());
        let mut routes = NetworkReplyRouteTestFixture::new(source.clone());
        let route = routes.mint_via(requester.clone(), source.clone());
        let response = certified_serve_response(
            &original,
            payload.manifest().clone(),
            canonical_wire,
            &keys[0],
        );
        let (command_tx, command_rx, admission) = if one_slot {
            one_slot_test_io_command_channel(&service.context)
        } else {
            test_io_command_channel(4)
        };
        let original_admission = command_tx
            .prepare_serve(
                CertifiedServeOwnerKey::Roster(requester.clone()),
                original.clone(),
            )
            .expect("admit original view");
        let original_id = commit_and_terminalize_serve(
            &command_tx,
            &command_rx,
            &original_admission,
            source,
            route,
            response,
        );
        Self {
            context: service.context.clone(),
            requester_key,
            proposal,
            original,
            requester,
            command_tx,
            command_rx: Some(command_rx),
            admission,
            original_id,
        }
    }

    fn higher_request(&self) -> AuthenticatedCertifiedBodyRequest {
        authenticated_serve_request(
            &self.context,
            &self.requester_key,
            wire::ConsensusRound {
                view: self.proposal.round.view + 1,
                ..self.proposal.round
            },
            self.proposal.subject,
            wire::GlobalPhase::Prepare,
        )
    }

    fn start_pending_replacement(&self, acquisition_id: u64) -> CertifiedServeLifecycleId {
        self.command_tx
            .try_send_as(
                V2IoAdmissionClass::Auxiliary,
                V2IoCommand::LoadCandidate {
                    acquisition_id: LockedCandidateAcquisitionId(acquisition_id),
                    subject: self.proposal.subject,
                },
            )
            .expect("fill the auxiliary prefix before replacement");
        assert!(matches!(
            self.command_tx.prepare_serve(
                CertifiedServeOwnerKey::Roster(self.requester.clone()),
                self.higher_request(),
            ),
            Err(CertifiedServePrepareError::Backpressure)
        ));
        let replacement_id = self
            .command_tx
            .queue
            .lock()
            .serve_barrier
            .expect("replacement owns an off-queue future slot");
        assert_eq!(
            self.command_tx
                .queue
                .lock()
                .serves
                .get(&replacement_id)
                .map(|tracked| tracked.state),
            Some(V2IoServeState::PendingCapacity)
        );
        replacement_id
    }

    fn materialize_replacement(
        &self,
        acquisition_id: u64,
        replacement_id: CertifiedServeLifecycleId,
    ) {
        assert!(matches!(
            self.command_rx.as_ref().expect("open receiver").try_recv(),
            Ok(V2IoCommand::LoadCandidate {
                acquisition_id: observed,
                ..
            }) if observed == LockedCandidateAcquisitionId(acquisition_id)
        ));
        assert_eq!(
            self.command_tx
                .queue
                .lock()
                .serves
                .get(&replacement_id)
                .map(|tracked| tracked.state),
            Some(V2IoServeState::Reserved)
        );
    }

    fn close_receiver(&mut self) {
        drop(self.command_rx.take());
    }

    fn assert_closed_rollback(&self) {
        let state = self.command_tx.queue.lock();
        assert!(!state.receiver_open);
        assert!(state.serve_barrier.is_none());
        assert!(state.serve_replacements.is_empty());
        assert!(state.pending_serve_requests.is_empty());
        assert!(state.commands.is_empty());
        assert_eq!(state.serves.len(), 1);
        assert_eq!(
            state
                .serves
                .get(&self.original_id)
                .map(|tracked| tracked.state),
            Some(V2IoServeState::Terminal)
        );
        assert_eq!(self.admission.queued.load(AtomicOrdering::Acquire), 0);
    }
}

#[test]
fn certified_serve_higher_view_abort_restores_terminal_high_watermark() {
    let fixture = TerminalRosterServeFixture::new(false);
    let higher = fixture.higher_request();
    let higher_hash = higher.request_hash();
    let higher_admission = fixture
        .command_tx
        .prepare_serve(
            CertifiedServeOwnerKey::Roster(fixture.requester.clone()),
            higher,
        )
        .expect("transactionally replace terminal high-watermark");
    assert_ne!(higher_admission.lifecycle_id, fixture.original_id);
    fixture
        .command_tx
        .abort_serve(higher_admission)
        .expect("abort materialized terminal replacement");

    let state = fixture.command_tx.queue.lock();
    assert_eq!(state.serves.len(), 1);
    assert_eq!(
        state.serve_by_request.get(&fixture.original.request_hash()),
        Some(&fixture.original_id)
    );
    assert!(!state.serve_by_request.contains_key(&higher_hash));
    assert_eq!(
        state
            .serves
            .get(&fixture.original_id)
            .map(|tracked| tracked.state),
        Some(V2IoServeState::Terminal)
    );
}

#[test]
fn certified_serve_receiver_close_aborts_reserved_replacement_without_orphan() {
    let mut fixture = TerminalRosterServeFixture::new(true);
    let replacement = fixture
        .command_tx
        .prepare_serve(
            CertifiedServeOwnerKey::Roster(fixture.requester.clone()),
            fixture.higher_request(),
        )
        .expect("reserve replacement before receiver closes");
    fixture.close_receiver();
    let error = fixture
        .command_tx
        .abort_serve(replacement)
        .expect_err("receiver teardown already settled the replacement");
    assert!(
        error.contains("lost its logical lifecycle"),
        "unexpected redundant-abort error: {error}"
    );

    fixture.assert_closed_rollback();
}

#[test]
fn certified_serve_receiver_close_rolls_back_pending_capacity_replacement() {
    let mut fixture = TerminalRosterServeFixture::new(true);
    fixture.start_pending_replacement(90);
    assert_eq!(fixture.admission.queued.load(AtomicOrdering::Acquire), 1);

    // The pending request never reserved a physical admission unit. Closing
    // the receiver releases only the predecessor while rolling back the
    // higher-view transaction and restoring its displaced tombstone.
    fixture.close_receiver();
    fixture.assert_closed_rollback();
}

#[test]
fn certified_serve_receiver_close_rolls_back_materialized_unclaimed_replacement() {
    let mut fixture = TerminalRosterServeFixture::new(true);
    let replacement_id = fixture.start_pending_replacement(91);
    fixture.materialize_replacement(91, replacement_id);

    // No second prepare occurred, so no admission token exists outside
    // the queue. Receiver teardown itself must roll back the transaction.
    fixture.close_receiver();
    fixture.assert_closed_rollback();
}

#[test]
fn certified_serve_shutdown_rolls_back_materialized_unclaimed_replacement() {
    let mut fixture = TerminalRosterServeFixture::new(true);
    let replacement_id = fixture.start_pending_replacement(92);
    let command_rx = fixture.command_rx.take().expect("open receiver");
    let admission = Arc::clone(&fixture.admission);
    let original_id = fixture.original_id;
    let command_tx = fixture.command_tx;

    let channel_capacity = admission.capacity();
    let (completion_tx, completion_rx) = mpsc::sync_channel(channel_capacity);
    let worker_admission = Arc::clone(&admission);
    let join = thread::spawn(move || {
        while let Ok(command) = command_rx.recv() {
            match command {
                V2IoCommand::LoadCandidate {
                    acquisition_id: LockedCandidateAcquisitionId(92),
                    ..
                } => {
                    send_tracked_completion(
                        &completion_tx,
                        &worker_admission,
                        V2IoCompletion::AuxiliaryNoop,
                    )
                    .expect("publish predecessor completion");
                }
                V2IoCommand::Shutdown => break,
                V2IoCommand::Serve { .. } => {
                    panic!("shutdown must retire an unclaimed reserved Serve")
                }
                _ => panic!("shutdown fixture received an unexpected I/O command"),
            }
        }
    });
    let queue = Arc::clone(&command_tx.queue);
    let io = V2IoHandle {
        command_tx,
        completion_rx,
        join: Some(join),
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission: Arc::clone(&admission),
    };
    assert!(matches!(
        io.recv_completion_timeout(Duration::from_secs(5)),
        Ok(V2IoCompletion::AuxiliaryNoop)
    ));
    assert_eq!(
        queue
            .lock()
            .serves
            .get(&replacement_id)
            .map(|tracked| tracked.state),
        Some(V2IoServeState::Reserved)
    );

    io.shutdown()
        .expect("shutdown retires the materialized unclaimed replacement");
    let state = queue.lock();
    assert!(!state.receiver_open);
    assert!(state.serve_barrier.is_none());
    assert!(state.serve_replacements.is_empty());
    assert!(state.pending_serve_requests.is_empty());
    assert!(state.commands.is_empty());
    assert_eq!(state.serves.len(), 1);
    assert_eq!(
        state.serves.get(&original_id).map(|tracked| tracked.state),
        Some(V2IoServeState::Terminal)
    );
    assert_eq!(admission.queued.load(AtomicOrdering::Acquire), 0);
}

#[test]
fn certified_serve_delayed_lower_view_cross_relay_cannot_resurrect() {
    let (service, keys) = fixture_with_block_payload();
    let observer = KeyPair::random();
    let (canonical_wire, payload, proposal) = proposal_body_and_payload(&service.context, &keys);
    let lower = authenticated_serve_request(
        &service.context,
        &observer,
        proposal.round,
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let requester = lower.request().requester.clone();
    let source_a = PeerId::new(KeyPair::random().public_key().clone());
    let source_b = PeerId::new(KeyPair::random().public_key().clone());
    let mut route_fixture = NetworkReplyRouteTestFixture::with_source_capacity(source_a.clone(), 2);
    let route_lower = route_fixture.mint_via(requester.clone(), source_a.clone());
    let route_higher = route_fixture.mint_via(requester.clone(), source_a.clone());
    let route_delayed = route_fixture.mint_via(requester.clone(), source_b.clone());
    let lower_response = certified_serve_response(
        &lower,
        payload.manifest().clone(),
        canonical_wire.clone(),
        &keys[0],
    );
    let (command_tx, command_rx, _) = test_io_command_channel(4);
    let lower_admission = command_tx
        .prepare_serve(
            CertifiedServeOwnerKey::AuthenticatedSource(source_a.clone()),
            lower.clone(),
        )
        .expect("admit lower view");
    commit_and_terminalize_serve(
        &command_tx,
        &command_rx,
        &lower_admission,
        source_a.clone(),
        route_lower,
        lower_response,
    );

    let higher = authenticated_serve_request(
        &service.context,
        &observer,
        wire::ConsensusRound {
            view: proposal.round.view + 1,
            ..proposal.round
        },
        proposal.subject,
        wire::GlobalPhase::Prepare,
    );
    let higher_response = certified_serve_response(
        &higher,
        payload.manifest().clone(),
        canonical_wire,
        &keys[0],
    );
    let higher_admission = command_tx
        .prepare_serve(
            CertifiedServeOwnerKey::AuthenticatedSource(source_a.clone()),
            higher,
        )
        .expect("replace terminal at higher view");
    let higher_id = commit_and_terminalize_serve(
        &command_tx,
        &command_rx,
        &higher_admission,
        source_a,
        route_higher,
        higher_response,
    );

    let stale = command_tx
        .prepare_serve(
            CertifiedServeOwnerKey::AuthenticatedSource(source_b.clone()),
            lower,
        )
        .expect("delayed lower view resolves to the retained high-watermark");
    assert_eq!(stale.kind, CertifiedServeAdmissionKind::Stale);
    assert_eq!(stale.lifecycle_id, higher_id);
    let message = BlockMessage::V2(wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::CertifiedBodyRequest(stale.request.clone()),
    ));
    let (routes, ownership) = fair_ingress_route_owner(message, requester, source_b, route_delayed);
    assert!(matches!(
        command_tx
            .commit_serve(&stale, routes, ownership)
            .expect("stale carrier is consumed without resurrection"),
        CertifiedServeCommit::Ignored
    ));
    let state = command_tx.queue.lock();
    assert_eq!(state.serves.len(), 1);
    assert_eq!(
        state.serves.get(&higher_id).map(|tracked| tracked.state),
        Some(V2IoServeState::Terminal)
    );
}

#[test]
fn remote_auxiliary_flood_cannot_consume_consensus_or_control_reservations() {
    let admission = Arc::new(V2IoAdmission::new(1, 2).expect("bounded I/O admission"));
    assert_eq!(admission.capacity(), 4);
    let (command_tx, command_rx) = v2_io_command_channel(
        admission.capacity(),
        admission.capacity(),
        admission.capacity(),
        admission.capacity(),
        Arc::clone(&admission),
    );
    let (_completion_tx, completion_rx) = mpsc::sync_channel(admission.capacity());
    let io = V2IoHandle {
        command_tx,
        completion_rx,
        join: None,
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    };
    let subject = wire::BlockSubject {
        parent_block_hash: None,
        block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(b"reserved I/O block")),
        payload_hash: Hash::new(b"reserved I/O payload"),
    };
    let command = |view| V2IoCommand::LoadCandidate {
        acquisition_id: LockedCandidateAcquisitionId(view),
        subject,
    };
    assert_eq!(command(97).admission_class(), V2IoAdmissionClass::Control);
    assert!(V2IoAdmission::new(usize::MAX, 1).is_err());

    io.try_enqueue_as(V2IoAdmissionClass::Auxiliary, command(0))
        .expect("first authenticated service request occupies its prefix");
    assert!(!io.can_enqueue_as(V2IoAdmissionClass::Auxiliary));
    assert!(io.can_enqueue_as(V2IoAdmissionClass::Consensus));
    assert!(io.can_enqueue_as(V2IoAdmissionClass::Control));
    assert!(matches!(
        io.try_enqueue_as(V2IoAdmissionClass::Auxiliary, command(99)),
        Err(V2IoTrySendError::Full(_))
    ));
    io.try_enqueue_as(V2IoAdmissionClass::Consensus, command(1))
        .expect("first reserved consensus command");
    io.try_enqueue_as(V2IoAdmissionClass::Consensus, command(2))
        .expect("second reserved consensus command");
    assert!(matches!(
        io.try_enqueue_as(V2IoAdmissionClass::Consensus, command(98)),
        Err(V2IoTrySendError::Full(_))
    ));
    io.try_enqueue_as(V2IoAdmissionClass::Control, command(3))
        .expect("trusted local control reserve");

    let subjects = command_rx
        .try_iter()
        .map(|command| match command {
            V2IoCommand::LoadCandidate { subject, .. } => subject,
            _ => panic!("unexpected command in admission test"),
        })
        .collect::<Vec<_>>();
    assert_eq!(subjects, vec![subject; 4]);
    assert_eq!(io.admission.queued.load(AtomicOrdering::Acquire), 0);
    assert!(io.can_enqueue_as(V2IoAdmissionClass::Auxiliary));
    io.try_enqueue_as(V2IoAdmissionClass::Auxiliary, command(4))
        .expect("worker receive releases auxiliary admission");
    assert!(matches!(
        command_rx.try_recv(),
        Ok(V2IoCommand::LoadCandidate { subject: queued, .. }) if queued == subject
    ));
}

#[test]
fn abnormal_service_drop_shuts_worker_down_before_blocking_final_drain() {
    let (mut service, _) = fixture();
    service.clean_teardown = false;
    let output_guard = Arc::clone(&service.output_guard);
    let permit_guard = Arc::clone(&output_guard);
    let (permit_ready_tx, permit_ready_rx) = mpsc::sync_channel(1);
    let (release_permit_tx, release_permit_rx) = mpsc::sync_channel(1);
    let permit_holder = thread::spawn(move || {
        let admitted_output = permit_guard.acquire().expect("admit earlier output");
        permit_ready_tx.send(()).expect("publish admitted output");
        release_permit_rx
            .recv()
            .expect("release admitted output after worker shutdown");
        drop(admitted_output);
    });
    permit_ready_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("earlier output must be admitted before abnormal teardown");
    let (command_tx, command_rx, admission) = test_io_command_channel(1);
    let (completion_tx, completion_rx) = mpsc::sync_channel(1);
    let (shutdown_seen_tx, shutdown_seen_rx) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        assert!(matches!(command_rx.recv(), Ok(V2IoCommand::Shutdown)));
        shutdown_seen_tx.send(()).expect("publish worker shutdown");
        release_permit_tx
            .send(())
            .expect("release output after worker shutdown");
        drop(completion_tx);
    });
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: Some(worker),
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    });

    drop(service);

    shutdown_seen_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("abnormal teardown must stop the worker before draining admitted output");
    permit_holder.join().expect("join admitted-output holder");
    assert!(output_guard.restart_required());
    assert!(output_guard.acquire().is_none());
}

#[test]
fn recovery_gate_is_cross_thread_and_precedes_fatal_completion() {
    let gate = ConsensusOutputGuard::isolated();
    let admitted_output = gate.acquire().expect("initial output permit");
    let worker_gate = Arc::clone(&gate);
    let (completion_tx, completion_rx) = mpsc::sync_channel(1);
    let later_candidate_published = Arc::new(AtomicBool::new(false));
    let worker_candidate_published = Arc::clone(&later_candidate_published);
    let worker = thread::spawn(move || {
        let fatal_operation = worker_gate
            .begin_fail_stop_operation()
            .expect("fatal worker output operation");
        drop(fatal_operation);
        let _ = completion_tx.try_send(V2IoCompletion::RecoveryRequired(
            "committed marker requires restart".to_owned(),
        ));
        assert!(worker_gate.restart_required());
        if worker_gate.acquire().is_some() {
            worker_candidate_published.store(true, Ordering::Release);
        }
    });

    let completion = completion_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("fatal completion must follow recovery admission closure");
    assert!(matches!(
        completion,
        V2IoCompletion::RecoveryRequired(reason)
            if reason == "committed marker requires restart"
    ));
    assert!(
        gate.restart_required(),
        "the guard must close before publishing the fatal completion"
    );
    assert!(
        gate.acquire().is_none(),
        "a second output must not enter while fatal recovery activation drains"
    );
    drop(admitted_output);
    worker.join().expect("join recovery worker");
    assert!(gate.restart_required());
    assert!(gate.acquire().is_none());
    assert!(
        !later_candidate_published.load(Ordering::Acquire),
        "no candidate may be published after the fatal durability transition"
    );
}

#[test]
fn io_command_panic_latches_restart_required_before_unwinding() {
    let output_guard = ConsensusOutputGuard::isolated();
    let unwind = std::panic::catch_unwind({
        let output_guard = Arc::clone(&output_guard);
        move || {
            let _ = execute_fail_stop_io_command(&output_guard, || {
                panic!("model I/O command panic");
            });
        }
    });

    assert!(unwind.is_err());
    assert!(output_guard.restart_required());
    assert!(output_guard.acquire().is_none());
}

#[test]
fn retire_panic_closes_gate_before_inflight_output_drains() {
    let output_guard = ConsensusOutputGuard::isolated();
    let admitted_output = output_guard.acquire().expect("admit earlier output");
    let worker_guard = Arc::clone(&output_guard);
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        let unwind = std::panic::catch_unwind(move || {
            let _ = execute_retire_io_command(&worker_guard, || {
                entered_tx.send(()).expect("publish Retire entry");
                panic!("model Retire panic");
            });
        });
        assert!(unwind.is_err());
    });

    entered_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("Retire operation entered");
    let activation_deadline = Instant::now() + Duration::from_secs(1);
    while !output_guard.restart_required() && Instant::now() < activation_deadline {
        thread::yield_now();
    }
    assert!(
        output_guard.restart_required(),
        "Retire panic must close admission while earlier output still drains"
    );
    assert!(
        output_guard.acquire().is_none(),
        "no later output may cross the gate after the Retire panic"
    );

    drop(admitted_output);
    worker.join().expect("join panicking Retire model");
    assert!(output_guard.acquire().is_none());
}

#[test]
fn retire_failure_is_nonfatal_and_leaves_output_guard_open() {
    let output_guard = ConsensusOutputGuard::isolated();
    let mut worker_failure_guard =
        V2IoWorkerFailureGuard::new(Arc::clone(&output_guard), Arc::new(AtomicBool::new(false)));
    let completion = execute_retire_io_command(&output_guard, || {
        Err("injected post-finality retirement failure".to_owned())
    })
    .expect("open guard admits Retire");
    assert!(matches!(
        completion,
        V2IoCompletion::RetirementFailed(reason)
            if reason == "injected post-finality retirement failure"
    ));
    worker_failure_guard.disarm();
    drop(worker_failure_guard);

    assert!(!output_guard.restart_required());
    assert!(output_guard.acquire().is_some());
}

#[test]
fn io_worker_lifetime_guard_latches_panic_after_success_before_completion_delivery() {
    let output_guard = ConsensusOutputGuard::isolated();
    let unwind = std::panic::catch_unwind({
        let output_guard = Arc::clone(&output_guard);
        move || {
            let _worker_failure_guard = V2IoWorkerFailureGuard::new(
                Arc::clone(&output_guard),
                Arc::new(AtomicBool::new(false)),
            );
            let completion =
                execute_fail_stop_io_command(&output_guard, || Ok(V2IoCompletion::AuxiliaryNoop))
                    .expect("model successful I/O operation");
            assert!(matches!(completion, V2IoCompletion::AuxiliaryNoop));
            panic!("model panic before completion delivery");
        }
    });

    assert!(unwind.is_err());
    assert!(output_guard.restart_required());
    assert!(output_guard.acquire().is_none());
}

#[test]
fn io_worker_explicit_shutdown_leaves_output_guard_open() {
    let output_guard = ConsensusOutputGuard::isolated();
    let mut worker_failure_guard =
        V2IoWorkerFailureGuard::new(Arc::clone(&output_guard), Arc::new(AtomicBool::new(false)));
    worker_failure_guard.disarm();
    drop(worker_failure_guard);

    assert!(!output_guard.restart_required());
    assert!(output_guard.acquire().is_some());
}

#[test]
fn flagged_finalized_disconnect_leaves_output_guard_open() {
    let output_guard = ConsensusOutputGuard::isolated();
    let allow_finalized_disconnect = Arc::new(AtomicBool::new(false));
    allow_finalized_disconnect.store(true, AtomicOrdering::Release);
    let worker_failure_guard =
        V2IoWorkerFailureGuard::new(Arc::clone(&output_guard), allow_finalized_disconnect);

    drop(worker_failure_guard);

    assert!(!output_guard.restart_required());
    assert!(output_guard.acquire().is_some());
}

#[test]
fn flagged_worker_panic_closes_gate_before_inflight_output_drains() {
    let output_guard = ConsensusOutputGuard::isolated();
    let admitted_output = output_guard.acquire().expect("admit earlier output");
    let allow_finalized_disconnect = Arc::new(AtomicBool::new(true));
    let worker_output_guard = Arc::clone(&output_guard);
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        let _worker_failure_guard =
            V2IoWorkerFailureGuard::new(worker_output_guard, allow_finalized_disconnect);
        entered_tx.send(()).expect("publish worker entry");
        panic!("model flagged finalized-cleanup worker panic");
    });

    entered_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("flagged worker entered");
    let activation_deadline = Instant::now() + Duration::from_secs(1);
    while !output_guard.restart_required() && Instant::now() < activation_deadline {
        thread::yield_now();
    }
    assert!(output_guard.restart_required());
    assert!(
        output_guard.acquire().is_none(),
        "the finalized-disconnect flag must never suppress panic closure"
    );

    drop(admitted_output);
    assert!(worker.join().is_err());
    assert!(output_guard.acquire().is_none());
}

#[test]
fn flagged_worker_fail_stop_error_still_latches_restart_required() {
    let output_guard = ConsensusOutputGuard::isolated();
    let allow_finalized_disconnect = Arc::new(AtomicBool::new(true));
    let worker_failure_guard =
        V2IoWorkerFailureGuard::new(Arc::clone(&output_guard), allow_finalized_disconnect);

    assert!(
        execute_fail_stop_io_command(&output_guard, || {
            Err("injected fail-stop I/O error".to_owned())
        })
        .is_err()
    );
    drop(worker_failure_guard);

    assert!(output_guard.restart_required());
    assert!(output_guard.acquire().is_none());
}

#[test]
fn recovery_gate_rejects_service_outputs_and_candidate_delivery() {
    let (mut service, _) = fixture();
    let (command_tx, command_rx, admission) = test_io_command_channel(1);
    let (completion_tx, completion_rx) = mpsc::sync_channel(1);
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: None,
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    });
    let encoded = encode_payload(
        &service.context,
        wire::ConsensusRound {
            context_id: service.context.id(),
            height: service.context.height,
            view: 0,
        },
        wire::BlockSubject {
            parent_block_hash: None,
            block_hash: HashOf::from_untyped_unchecked(Hash::new(b"blocked block")),
            payload_hash: Hash::new(b"blocked body"),
        },
        b"blocked body",
    )
    .expect("encode bounded payload");
    service
        .prepared_candidates
        .push_back(PreparedCandidateBody {
            tag: EventTag::new(1, 0, Generation::new(1)),
            subject: wire::BlockSubject {
                parent_block_hash: None,
                block_hash: HashOf::from_untyped_unchecked(Hash::new(b"blocked candidate")),
                payload_hash: Hash::new(b"blocked payload"),
            },
        });
    service.output_guard.activate_restart_required();

    assert!(service.take_prepared_candidate().is_none());
    let blocked_subject = wire::BlockSubject {
        parent_block_hash: None,
        block_hash: HashOf::from_untyped_unchecked(Hash::new(b"blocked load block")),
        payload_hash: Hash::new(b"blocked load payload"),
    };
    assert!(
        service
            .request_locked_candidate(
                EventTag::new(1, 0, Generation::new(1)),
                locked_candidate_round(&service, 0),
                blocked_subject,
            )
            .is_err()
    );
    assert!(service.locked_candidate_acquisition.is_none());
    assert!(
        command_rx.try_recv().is_err(),
        "post-latch service work must not mutate the ordered I/O queue"
    );
    assert!(
        service
            .register_outbound_payload(service.active_tag, encoded)
            .is_err(),
        "recovery must reject new proposal material before publication"
    );
    assert!(service.output_permit().is_err());
    drop(completion_tx);
}

fn manifest_hash(label: &[u8]) -> HashOf<wire::PayloadManifest> {
    HashOf::from_untyped_unchecked(Hash::new(label))
}

/// Build exact finality and Kura-receipt authority for sibling rollover tests.
pub(in crate::sumeragi) fn durable_finality_fixture(
    service: &ProductionV2Services,
    keys: &[KeyPair],
) -> (KuraV2CommitReceipt, wire::finality::V2FinalityArtifact) {
    let subject = wire::BlockSubject {
        parent_block_hash: service
            .context
            .parent_commit_qc
            .as_ref()
            .map(|parent| parent.subject.block_hash),
        block_hash: HashOf::from_untyped_unchecked(Hash::new(b"finalized worker block")),
        payload_hash: Hash::new(b"finalized worker payload"),
    };
    let round = wire::ConsensusRound {
        context_id: service.context.id(),
        height: service.context.height,
        view: 0,
    };
    let execution_commitment = wire::ExecutionCommitment::without_topups_or_merge_carrier(
        Hash::new(b"worker parent state"),
        Hash::new(b"worker post state"),
        Hash::new(b"worker ordinary writes"),
        1,
        Hash::new(b"worker executed block wire"),
    );
    let preimage = wire::Vote {
        round,
        proposal_round: round,
        phase: wire::GlobalPhase::Commit,
        subject,
        execution_commitment,
        signer: 0,
        signature: Vec::new(),
    }
    .signature_preimage();
    let signature_shares = keys[..3]
        .iter()
        .map(|key| {
            Signature::new(key.private_key(), &preimage)
                .payload()
                .to_vec()
        })
        .collect::<Vec<_>>();
    let signature_refs = signature_shares
        .iter()
        .map(Vec::as_slice)
        .collect::<Vec<_>>();
    let certificate = wire::QuorumCertificate {
        round,
        proposal_round: round,
        phase: wire::GlobalPhase::Commit,
        subject,
        execution_commitment,
        signers: vec![0, 1, 2],
        aggregate_signature: iroha_crypto::bls_normal_aggregate_signatures(&signature_refs)
            .expect("aggregate valid worker CommitQC"),
    };
    let artifact = wire::finality::V2FinalityArtifact::new(
        service.context.clone(),
        subject,
        certificate,
        keys.iter()
            .map(|key| {
                iroha_crypto::bls_normal_pop_prove(key.private_key())
                    .expect("worker fixture validator PoP")
            })
            .collect(),
    );
    artifact.validate().expect("valid worker finality artifact");
    (KuraV2CommitReceipt::for_test(&artifact), artifact)
}

fn durable_receipt(service: &ProductionV2Services, keys: &[KeyPair]) -> KuraV2CommitReceipt {
    durable_finality_fixture(service, keys).0
}

fn seal_empty_exact_output_for_cleanup_test(service: &ProductionV2Services) {
    let pending = service
        .pending_exact_output
        .lock()
        .expect("cleanup fixture exact-output corridor");
    assert!(
        !pending.is_pending(),
        "cleanup fixture must not bypass pending exact output"
    );
    service
        .exact_output_handoff_owner
        .seal()
        .expect("seal the cleanup fixture's empty exact-output corridor");
}

/// Rebind closed-network production services to an exact durable context.
pub(in crate::sumeragi) fn service_for_history_context(
    kura: Arc<Kura>,
    context: wire::HeightContext,
    validators: &[KeyPair],
) -> ProductionV2Services {
    service_for_history_context_with_local_validator(kura, context, validators, 0)
}

/// Rebind a closed-network service to an explicit paired handoff owner.
pub(in crate::sumeragi) fn service_for_history_context_with_handoff_owner(
    kura: Arc<Kura>,
    context: wire::HeightContext,
    validators: &[KeyPair],
    exact_output_handoff_owner: DurableExactOutputServiceOwner,
) -> ProductionV2Services {
    let mut service = service_for_history_context(kura, context, validators);
    service.exact_output_handoff_owner = exact_output_handoff_owner;
    service
}

/// Rebind one explicit validator and pair the service with its exact handoff owner.
pub(in crate::sumeragi) fn service_for_history_context_with_local_validator_and_handoff_owner(
    kura: Arc<Kura>,
    context: wire::HeightContext,
    validators: &[KeyPair],
    local_validator: wire::ValidatorIndex,
    exact_output_handoff_owner: DurableExactOutputServiceOwner,
) -> ProductionV2Services {
    let mut service = service_for_history_context_with_local_validator(
        kura,
        context,
        validators,
        local_validator,
    );
    service.exact_output_handoff_owner = exact_output_handoff_owner;
    service
}

/// Rebind closed-network production services to one validator in an exact durable context.
pub(in crate::sumeragi) fn service_for_history_context_with_local_validator(
    kura: Arc<Kura>,
    context: wire::HeightContext,
    validators: &[KeyPair],
    local_validator: wire::ValidatorIndex,
) -> ProductionV2Services {
    let (mut service, _) = fixture();
    context.validate().expect("valid history-fixture successor");
    let local_index = usize::try_from(local_validator)
        .expect("history-fixture validator index fits this platform");
    let local_key = validators
        .get(local_index)
        .expect("history-fixture validator index belongs to its key roster")
        .clone();
    let local_peer = PeerId::new(local_key.public_key().clone());
    assert_eq!(
        context
            .roster
            .get(local_index)
            .map(|entry| &entry.validator),
        Some(&local_peer),
        "history-fixture key roster must match its durable context"
    );
    service.context = context;
    service.local_peer = local_peer;
    service.local_validator = Some(local_validator);
    service.key_pair = local_key;
    service.kura = kura;
    service.active_tag = EventTag::new(
        service.context.height,
        0,
        Generation::new(service.context.height),
    );
    service
}

fn successor_service_for_history(
    kura: Arc<Kura>,
    parent: &wire::finality::V2FinalityArtifact,
    validators: &[KeyPair],
) -> ProductionV2Services {
    successor_service_for_history_as(kura, parent, validators, 0)
}

fn successor_service_for_history_as(
    kura: Arc<Kura>,
    parent: &wire::finality::V2FinalityArtifact,
    validators: &[KeyPair],
    local_validator: wire::ValidatorIndex,
) -> ProductionV2Services {
    let mut context = parent.height_context.clone();
    context.height = parent.height.saturating_add(1);
    context.parent_commit_qc = Some(parent.commit_qc.clone());
    service_for_history_context_with_local_validator(kura, context, validators, local_validator)
}

#[test]
fn finalized_cleanup_without_exact_output_seal_latches_restart() {
    let (mut service, keys) = fixture();
    let receipt = durable_receipt(&service, &keys);
    let output_guard = Arc::clone(&service.output_guard);
    service.clean_teardown = false;
    let mut supervisor = V2CleanupSupervisor::default();

    let outcome = service.finish_height(receipt, Duration::from_secs(1), &mut supervisor);

    assert!(output_guard.restart_required());
    assert!(
        outcome.warnings().iter().any(|warning| {
            warning.target() == PostFinalityCleanupTarget::CleanupWorker
                && warning.reason().contains("was not sealed")
        }),
        "finalized cleanup must diagnose an unsealed exact-output owner"
    );
}

#[test]
fn finalized_cleanup_reports_absent_worker_and_accumulates_chunk_warning() {
    let (mut service, keys) = fixture();
    let receipt = durable_receipt(&service, &keys);
    seal_empty_exact_output_for_cleanup_test(&service);
    let directory = TempDir::new().expect("cleanup test directory");
    let chunk_root = directory.path().join("chunk-root-is-a-file");
    std::fs::write(&chunk_root, b"not a directory").expect("create adversarial chunk root");
    service.chunk_root = chunk_root;

    let mut supervisor = V2CleanupSupervisor::default();
    let outcome = service.finish_height(receipt, Duration::from_secs(1), &mut supervisor);

    assert_eq!(
        outcome
            .warnings()
            .iter()
            .map(|warning| warning.target())
            .collect::<Vec<_>>(),
        vec![
            PostFinalityCleanupTarget::CleanupWorker,
            PostFinalityCleanupTarget::PayloadChunks,
        ],
        "an unavailable worker must not prevent independent chunk cleanup diagnostics"
    );
    assert!(outcome.warnings()[0].reason().contains("unavailable"));
    assert!(outcome.warnings()[1].reason().contains("chunk root"));
}

#[test]
fn finalized_cleanup_reports_disconnected_worker_without_failing_rollover() {
    let (mut service, keys) = fixture();
    let receipt = durable_receipt(&service, &keys);
    seal_empty_exact_output_for_cleanup_test(&service);
    let directory = TempDir::new().expect("cleanup test directory");
    service.chunk_root = directory.path().join("already-absent-chunks");
    let (command_tx, command_rx, admission) = test_io_command_channel(1);
    drop(command_rx);
    let (_completion_tx, completion_rx) = mpsc::sync_channel(1);
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: None,
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    });

    let mut supervisor = V2CleanupSupervisor::default();
    let outcome = service.finish_height(receipt, Duration::from_secs(1), &mut supervisor);

    assert_eq!(outcome.warnings().len(), 1);
    assert_eq!(
        outcome.warnings()[0].target(),
        PostFinalityCleanupTarget::CleanupWorker
    );
    assert!(outcome.warnings()[0].reason().contains("disconnected"));
}

#[test]
fn prelatched_finalized_cleanup_mutates_neither_queue_nor_chunks() {
    let (mut service, keys) = fixture();
    let receipt = durable_receipt(&service, &keys);
    seal_empty_exact_output_for_cleanup_test(&service);
    let directory = TempDir::new().expect("cleanup test directory");
    let chunk_root = directory.path().join("retained-chunks");
    std::fs::create_dir_all(&chunk_root).expect("seed retained chunk root");
    std::fs::write(chunk_root.join("chunk"), b"retained").expect("seed retained chunk");
    service.chunk_root = chunk_root.clone();
    let (command_tx, command_rx, admission) = test_io_command_channel(1);
    let (_completion_tx, completion_rx) = mpsc::sync_channel(1);
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: None,
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    });
    service.output_guard.activate_restart_required();

    let mut supervisor = V2CleanupSupervisor::default();
    let outcome = service.finish_height(receipt, Duration::from_secs(1), &mut supervisor);

    assert!(command_rx.try_recv().is_err());
    assert!(chunk_root.join("chunk").is_file());
    assert_eq!(outcome.warnings().len(), 2);
    assert!(
        outcome
            .warnings()
            .iter()
            .all(|warning| warning.reason().contains("restart"))
    );
}

#[test]
fn finalized_cleanup_retains_pending_worker_failure_then_confirms_retirement() {
    let (mut service, keys) = fixture();
    let receipt = durable_receipt(&service, &keys);
    seal_empty_exact_output_for_cleanup_test(&service);
    let directory = TempDir::new().expect("cleanup test directory");
    service.chunk_root = directory.path().join("already-absent-chunks");
    let (command_tx, command_rx, admission) = test_io_command_channel(1);
    let (completion_tx, completion_rx) = mpsc::sync_channel(2);
    let join = thread::spawn(move || {
        assert!(matches!(command_rx.recv(), Ok(V2IoCommand::Retire(_))));
        completion_tx
            .send(V2IoCompletion::Failed(
                "late queued service diagnostic".to_owned(),
            ))
            .expect("send retained worker failure");
        completion_tx
            .send(V2IoCompletion::Retired)
            .expect("confirm body retirement");
    });
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: Some(join),
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    });

    let mut supervisor = V2CleanupSupervisor::default();
    let outcome = service.finish_height(receipt, Duration::from_secs(1), &mut supervisor);

    assert_eq!(outcome.warnings().len(), 1);
    assert_eq!(
        outcome.warnings()[0].target(),
        PostFinalityCleanupTarget::CleanupWorker
    );
    assert!(
        outcome.warnings()[0]
            .reason()
            .contains("late queued service diagnostic")
    );
}

#[test]
fn finalized_cleanup_deadline_releases_rollover_and_supervises_silent_worker() {
    let (mut service, keys) = fixture();
    let receipt = durable_receipt(&service, &keys);
    seal_empty_exact_output_for_cleanup_test(&service);
    let directory = TempDir::new().expect("cleanup test directory");
    service.chunk_root = directory.path().join("already-absent-chunks");
    let (command_tx, command_rx, admission) = test_io_command_channel(1);
    let (completion_tx, completion_rx) = mpsc::sync_channel(1);
    let (accepted_tx, accepted_rx) = mpsc::sync_channel(1);
    let join = thread::spawn(move || {
        assert!(matches!(command_rx.recv(), Ok(V2IoCommand::Retire(_))));
        accepted_tx
            .send(())
            .expect("announce accepted retirement request");
        // Deliberately withhold a completion. Closing the command channel
        // at the deadline must still give this worker a supervised exit.
        assert!(command_rx.recv().is_err());
        drop(completion_tx);
    });
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: Some(join),
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    });
    let mut supervisor = V2CleanupSupervisor::default();
    let started = Instant::now();

    let outcome = service.finish_height(receipt, Duration::from_millis(10), &mut supervisor);

    accepted_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("worker accepted the queued Retire request");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "a silent post-finality worker must not hold successor rollover"
    );
    assert_eq!(outcome.warnings().len(), 1);
    assert_eq!(
        outcome.warnings()[0].target(),
        PostFinalityCleanupTarget::CleanupWorker
    );
    assert!(outcome.warnings()[0].reason().contains("deadline"));

    let reap_deadline = Instant::now() + Duration::from_secs(1);
    while supervisor.pending_workers() != 0 && Instant::now() < reap_deadline {
        supervisor.reap_finished();
        thread::yield_now();
    }
    assert_eq!(
        supervisor.pending_workers(),
        0,
        "the timed-out worker must be reaped rather than detached"
    );
}

#[test]
fn finalized_cleanup_full_queue_timeout_allows_normal_worker_disconnect() {
    let (mut service, keys) = fixture();
    let receipt = durable_receipt(&service, &keys);
    seal_empty_exact_output_for_cleanup_test(&service);
    let directory = TempDir::new().expect("cleanup test directory");
    service.chunk_root = directory.path().join("already-absent-chunks");
    let output_guard = Arc::clone(&service.output_guard);
    let allow_finalized_disconnect = Arc::new(AtomicBool::new(false));
    let worker_allow_finalized_disconnect = Arc::clone(&allow_finalized_disconnect);
    let (command_tx, command_rx, admission) = test_io_command_channel(1);
    let queued_subject = wire::BlockSubject {
        parent_block_hash: None,
        block_hash: HashOf::from_untyped_unchecked(Hash::new(b"queued cleanup block")),
        payload_hash: Hash::new(b"queued cleanup payload"),
    };
    assert!(
        command_tx
            .try_send(V2IoCommand::LoadCandidate {
                acquisition_id: LockedCandidateAcquisitionId(0),
                subject: queued_subject,
            })
            .is_ok(),
        "fill ordered I/O queue before Retire enqueue"
    );
    let (completion_tx, completion_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    let worker_output_guard = Arc::clone(&output_guard);
    let join = thread::spawn(move || {
        let _worker_failure_guard =
            V2IoWorkerFailureGuard::new(worker_output_guard, worker_allow_finalized_disconnect);
        release_rx
            .recv()
            .expect("release full-queue cleanup worker");
        assert!(matches!(
            command_rx.recv(),
            Ok(V2IoCommand::LoadCandidate { .. })
        ));
        assert!(command_rx.recv().is_err());
        drop(completion_tx);
    });
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: Some(join),
        allow_finalized_disconnect: Arc::clone(&allow_finalized_disconnect),
        admission,
    });
    let mut supervisor = V2CleanupSupervisor::default();

    let outcome = service.finish_height(receipt, Duration::from_millis(10), &mut supervisor);

    assert!(
        allow_finalized_disconnect.load(AtomicOrdering::Acquire),
        "typed-finality timeout must authorize the ensuing normal disconnect"
    );
    assert_eq!(outcome.warnings().len(), 1);
    assert!(outcome.warnings()[0].reason().contains("enqueue exceeded"));
    assert!(!output_guard.restart_required());
    release_tx.send(()).expect("release cleanup worker");
    let reap_deadline = Instant::now() + Duration::from_secs(1);
    while supervisor.pending_workers() != 0 && Instant::now() < reap_deadline {
        supervisor.reap_finished();
        thread::yield_now();
    }
    assert_eq!(supervisor.pending_workers(), 0);
    assert!(!output_guard.restart_required());
    assert!(output_guard.acquire().is_some());
}

#[test]
fn retirement_failure_and_chunk_failure_preserve_typed_warning_order() {
    let (mut service, keys) = fixture();
    let receipt = durable_receipt(&service, &keys);
    seal_empty_exact_output_for_cleanup_test(&service);
    let directory = TempDir::new().expect("cleanup test directory");
    let chunk_root = directory.path().join("chunk-root-is-a-file");
    std::fs::write(&chunk_root, b"not a directory").expect("create adversarial chunk root");
    service.chunk_root = chunk_root;
    let (command_tx, command_rx, admission) = test_io_command_channel(1);
    let (completion_tx, completion_rx) = mpsc::sync_channel(1);
    let join = thread::spawn(move || {
        assert!(matches!(command_rx.recv(), Ok(V2IoCommand::Retire(_))));
        completion_tx
            .send(V2IoCompletion::RetirementFailed(
                "adversarial body retirement failure".to_owned(),
            ))
            .expect("send body retirement failure");
    });
    service.io = Some(V2IoHandle {
        command_tx,
        completion_rx,
        join: Some(join),
        allow_finalized_disconnect: Arc::new(AtomicBool::new(false)),
        admission,
    });
    let mut supervisor = V2CleanupSupervisor::default();

    let outcome = service.finish_height(receipt, Duration::from_secs(1), &mut supervisor);

    assert_eq!(
        outcome
            .warnings()
            .iter()
            .map(|warning| warning.target())
            .collect::<Vec<_>>(),
        vec![
            PostFinalityCleanupTarget::CleanupWorker,
            PostFinalityCleanupTarget::DurableBodies,
            PostFinalityCleanupTarget::PayloadChunks,
        ]
    );
    assert!(outcome.warnings()[1].reason().contains("adversarial"));
    assert!(outcome.warnings()[2].reason().contains("chunk root"));
}

#[test]
fn cleanup_diagnostics_retain_height_context_and_block_hash() {
    let (service, keys) = fixture();
    let receipt = durable_receipt(&service, &keys);

    let identity = CleanupWorkerIdentity::from_receipt(&receipt);

    assert_eq!(identity.height, receipt.height());
    assert_eq!(identity.context_id, receipt.context_id());
    assert_eq!(identity.block_hash, receipt.block_hash());
}

fn merge_sidecar_reference(label: &[u8]) -> CertifiedMergeLedgerReference {
    CertifiedMergeLedgerReference {
        version: 1,
        entry_hash: HashOf::<MergeLedgerEntry>::from_untyped_unchecked(Hash::new(label)),
        encoded_len: 512,
        epoch_id: 9,
        execution_batch_hash: None,
        entrypoint_count: None,
        entrypoint_merkle_root: None,
        result_merkle_root: None,
        base_state_height: None,
        base_state_hash: None,
        merge_qc: MergeQuorumCertificate::new(
            2,
            9,
            1,
            HashOf::from_untyped_unchecked(Hash::new(b"merge parent")),
            Hash::new(b"chain id"),
            1,
            HashOf::new(&Vec::<PeerId>::new()),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Hash::new(b"merge certificate message"),
        ),
    }
}

fn chunk(
    manifest_hash: HashOf<wire::PayloadManifest>,
    index: u32,
    bytes: &[u8],
    sender: wire::ValidatorIndex,
) -> wire::PayloadChunk {
    wire::PayloadChunk {
        manifest_hash,
        index,
        bytes: bytes.to_vec(),
        sender,
        signature: vec![0xA5],
    }
}

fn fair_ingress_route_owner(
    message: BlockMessage,
    semantic_origin: PeerId,
    authenticated_via: PeerId,
    route: NetworkReplyRoute,
) -> (NetworkReplyRoutes, FairV2IngressOwnershipEvidence) {
    let roster = vec![semantic_origin.clone()];
    let mut admitted = fair_v2_ingress_admit_with_roster_for_test(
        InboundBlockMessage::try_from_transport_with_reply_route(
            message,
            semantic_origin,
            authenticated_via,
            route,
        )
        .expect("test route binds fair-ingress ownership"),
        roster,
    );
    let ownership = admitted
        .take_ingress_ownership()
        .expect("fair ingress attaches exact ownership");
    let (_, _, routes) = admitted.into_message_sender_and_reply_routes();
    (
        routes.expect("authenticated test ingress retains its reply route"),
        ownership,
    )
}

#[test]
fn exact_output_coalescing_preserves_distinct_fair_ingress_admissions() {
    let (service, _) = fixture();
    let requester = service.context.roster[1].validator.clone();
    let hub_a = PeerId::new(KeyPair::random().public_key().clone());
    let hub_b = PeerId::new(KeyPair::random().public_key().clone());
    let mut route_fixture = NetworkReplyRouteTestFixture::with_source_capacity(hub_a.clone(), 2);
    let route_a = route_fixture.mint_via(requester.clone(), hub_a.clone());
    let route_b = route_fixture.mint_via(requester.clone(), hub_b.clone());
    let request = BlockMessage::V2(wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::PayloadChunk(chunk(
            manifest_hash(b"fair output request"),
            0,
            b"owned",
            0,
        )),
    ));
    let (routes_a, ownership_a) =
        fair_ingress_route_owner(request.clone(), requester.clone(), hub_a, route_a.clone());
    let (routes_b, ownership_b) =
        fair_ingress_route_owner(request.clone(), requester.clone(), hub_b, route_b.clone());
    let response = lane_commit_qc_message(service.local_peer.clone());
    let mut retained = PendingExactFanout::claimed_with_reply_routes_and_ingress_ownership(
        vec![response.clone()],
        requester.clone(),
        routes_a,
        Some(ownership_a),
        ExactOutputRolloverClaim::Exact,
    )
    .expect("source A ownership is exact")
    .expect("source A response fanout");
    let candidate = PendingExactFanout::claimed_with_reply_routes_and_ingress_ownership(
        vec![response.clone()],
        requester.clone(),
        routes_b.clone(),
        Some(ownership_b),
        ExactOutputRolloverClaim::Exact,
    )
    .expect("source B ownership is exact")
    .expect("source B response fanout");

    assert!(retained.coalesce_retry(&candidate).expect("lossless merge"));
    assert_eq!(retained.targets.len(), 2);
    let ownership = retained
        .ingress_ownership
        .as_ref()
        .expect("coalesced response retains fair ownership");
    assert!(ownership.validate_exact());
    assert_eq!(ownership.admission_count, 2);
    assert!(ownership.matches_reply_routes(retained.reply_routes.as_ref()));
    assert!(retained.targets.iter().any(|target| {
        matches!(&target.route, ExactTargetRoute::Reply(route) if route.same_delivery(&route_a))
    }));
    assert!(retained.targets.iter().any(|target| {
        matches!(&target.route, ExactTargetRoute::Reply(route) if route.same_delivery(&route_b))
    }));
    let source_a_index = retained
            .targets
            .iter()
            .position(|target| {
                matches!(&target.route, ExactTargetRoute::Reply(route) if route.same_delivery(&route_a))
            })
            .expect("source A target");
    retained
        .mark_admitted(source_a_index)
        .expect("source A advances independently");
    let ownership = retained
        .ingress_ownership
        .as_ref()
        .expect("admission retains fair ownership");
    let source_a_cursor = ownership
        .attempts
        .iter()
        .find(|attempt| attempt.route.same_source(&route_a))
        .expect("source A cursor");
    let source_b_cursor = ownership
        .attempts
        .iter()
        .find(|attempt| attempt.route.same_source(&route_b))
        .expect("source B cursor");
    assert_eq!(source_a_cursor.message_cursor, 1);
    assert_eq!(source_b_cursor.message_cursor, 0);

    {
        let owned_fanout = |authenticated_via: PeerId, route: NetworkReplyRoute| {
            let (reply_routes, ownership) = fair_ingress_route_owner(
                request.clone(),
                requester.clone(),
                authenticated_via,
                route,
            );
            PendingExactFanout::claimed_with_reply_routes_and_ingress_ownership(
                vec![response.clone()],
                requester.clone(),
                reply_routes,
                Some(ownership),
                ExactOutputRolloverClaim::Exact,
            )
            .expect("race source ownership is exact")
            .expect("race source response fanout")
        };

        let hub_c = PeerId::new(KeyPair::random().public_key().clone());
        let hub_d = PeerId::new(KeyPair::random().public_key().clone());
        let route_c = route_fixture.mint_via(requester.clone(), hub_c.clone());
        let route_d = route_fixture.mint_via(requester.clone(), hub_d.clone());
        let mut retained_race = owned_fanout(hub_c, route_c.clone());
        let candidate_race = owned_fanout(hub_d, route_d.clone());
        let plan = retained_race
            .reply_target_merge_plan_after_route_merge(&candidate_race, || {
                assert!(
                    route_fixture.retire(&route_c),
                    "retained source retires after the initial route merge"
                );
            })
            .expect("candidate source survives retained-source retirement");

        assert_eq!(
            plan.targets,
            vec![ReplyTargetMerge::Append { candidate_index: 0 }]
        );
        assert_eq!(
            plan.reply_routes.len(),
            2,
            "a disconnect after reconciliation is deferred to the next bounded snapshot"
        );
        assert!(
            plan.reply_routes
                .iter()
                .any(|route| route.same_delivery(&route_d))
        );
        assert!(
            plan.reply_routes
                .iter()
                .any(|route| route.same_delivery(&route_c))
        );
        let ownership = plan
            .ingress_ownership
            .as_ref()
            .expect("candidate source retains fair-ingress ownership");
        assert!(ownership.validate_exact());
        assert!(ownership.matches_reply_routes(Some(&plan.reply_routes)));
        assert_eq!(ownership.admission_count, 2);
        assert_eq!(ownership.attempts.len(), 2);
        assert!(ownership.attempts.iter().any(|attempt| {
            attempt.route.same_delivery(&route_d)
                && attempt.message_cursor == 0
                && attempt.chunk_cursor == 0
        }));
        let preview = retained_race
            .preview_coalesce_plan(&candidate_race, &plan)
            .expect("snapshot-coherent race plan has valid target geometry");
        retained_race.commit_coalesce_plan(&candidate_race, &plan, preview.current_source_targets);
        assert_eq!(
            retained_race
                .retain_active_unowned_reply_targets()
                .expect("the next service snapshot prunes only retired source C"),
            1
        );
        let retained_routes = retained_race
            .reply_routes
            .as_ref()
            .expect("source D retains route history");
        assert_eq!(retained_routes.len(), 1);
        assert!(
            retained_routes
                .iter()
                .any(|route| route.same_delivery(&route_d))
        );
        assert!(
            retained_race
                .ingress_ownership
                .as_ref()
                .is_some_and(|ownership| ownership.validate_exact()
                    && ownership.matches_reply_routes(Some(retained_routes)))
        );

        let hub_e = PeerId::new(KeyPair::random().public_key().clone());
        let hub_f = PeerId::new(KeyPair::random().public_key().clone());
        let route_e = route_fixture.mint_via(requester.clone(), hub_e.clone());
        let route_f = route_fixture.mint_via(requester.clone(), hub_f.clone());
        let mut retained_race = owned_fanout(hub_e, route_e.clone());
        let candidate_race = owned_fanout(hub_f, route_f.clone());
        let plan = retained_race
            .reply_target_merge_plan_after_route_merge(&candidate_race, || {
                assert!(
                    route_fixture.retire(&route_f),
                    "candidate source retires after the initial route merge"
                );
            })
            .expect("retained source survives candidate-source retirement");

        assert_eq!(
            plan.targets,
            vec![ReplyTargetMerge::Append { candidate_index: 0 }]
        );
        assert_eq!(plan.reply_routes.len(), 2);
        assert!(
            plan.reply_routes
                .iter()
                .any(|route| route.same_delivery(&route_e))
        );
        assert!(
            plan.reply_routes
                .iter()
                .any(|route| route.same_delivery(&route_f))
        );
        let ownership = plan
            .ingress_ownership
            .as_ref()
            .expect("retained source keeps fair-ingress ownership");
        assert!(ownership.validate_exact());
        assert!(ownership.matches_reply_routes(Some(&plan.reply_routes)));
        assert_eq!(ownership.admission_count, 2);
        assert_eq!(ownership.attempts.len(), 2);
        let preview = retained_race
            .preview_coalesce_plan(&candidate_race, &plan)
            .expect("candidate-retirement plan remains snapshot coherent");
        retained_race.commit_coalesce_plan(&candidate_race, &plan, preview.current_source_targets);
        assert_eq!(
            retained_race
                .retain_active_unowned_reply_targets()
                .expect("the next service snapshot prunes only retired source F"),
            1
        );
        let retained_routes = retained_race
            .reply_routes
            .as_ref()
            .expect("source E retains route history");
        assert_eq!(retained_routes.len(), 1);
        assert!(
            retained_routes
                .iter()
                .any(|route| route.same_delivery(&route_e))
        );
        assert!(
            retained_race
                .ingress_ownership
                .as_ref()
                .is_some_and(|ownership| ownership.validate_exact()
                    && ownership.matches_reply_routes(Some(retained_routes)))
        );

        let hub_g = PeerId::new(KeyPair::random().public_key().clone());
        let hub_h = PeerId::new(KeyPair::random().public_key().clone());
        let route_g = route_fixture.mint_via(requester.clone(), hub_g.clone());
        let route_h = route_fixture.mint_via(requester.clone(), hub_h.clone());
        let (routes_g, ownership_g) = fair_ingress_route_owner(
            request.clone(),
            requester.clone(),
            hub_g.clone(),
            route_g.clone(),
        );
        let (routes_h, ownership_h) =
            fair_ingress_route_owner(request.clone(), requester.clone(), hub_h, route_h.clone());
        let repeated_responses = vec![response.clone(), response.clone()];
        let mut retained_cursor =
            PendingExactFanout::claimed_with_reply_routes_and_ingress_ownership(
                repeated_responses.clone(),
                requester.clone(),
                routes_g,
                Some(ownership_g),
                ExactOutputRolloverClaim::Exact,
            )
            .expect("source G cursor ownership is exact")
            .expect("source G response fanout");
        retained_cursor
            .mark_admitted(0)
            .expect("source G advances to its second immutable response");
        let candidate_h = PendingExactFanout::claimed_with_reply_routes_and_ingress_ownership(
            repeated_responses.clone(),
            requester.clone(),
            routes_h,
            Some(ownership_h),
            ExactOutputRolloverClaim::Exact,
        )
        .expect("source H cursor ownership is exact")
        .expect("source H response fanout");
        assert!(
            route_fixture.retire(&route_g),
            "source G retires before the authoritative strict-merge snapshot"
        );
        let plan = retained_cursor
            .reply_target_merge_plan(&candidate_h)
            .expect("source H progresses while retired source G stays owned");
        assert_eq!(
            plan.targets,
            vec![
                ReplyTargetMerge::Park { prior_index: 0 },
                ReplyTargetMerge::Append { candidate_index: 0 },
            ]
        );
        let preview = retained_cursor
            .preview_coalesce_plan(&candidate_h, &plan)
            .expect("parked-source merge preserves bounded geometry");
        retained_cursor.commit_coalesce_plan(&candidate_h, &plan, preview.current_source_targets);
        assert!(retained_cursor.targets[0].parked);
        assert_eq!(retained_cursor.targets[0].message_index, 1);
        let parked_cursor = retained_cursor
            .ingress_ownership
            .as_ref()
            .expect("parked source retains fair ownership")
            .attempts
            .iter()
            .find(|attempt| attempt.route.same_source(&route_g))
            .expect("parked source G retains its cursor");
        assert_eq!(parked_cursor.message_cursor, 1);
        assert_eq!(parked_cursor.chunk_cursor, 0);
        assert!(retained_cursor.targets.iter().any(|target| {
            matches!(&target.route, ExactTargetRoute::Reply(route)
                    if route.same_delivery(&route_h) && !target.parked)
        }));

        let reconnect_g = route_fixture.mint_via(requester.clone(), hub_g.clone());
        let (reconnect_routes, reconnect_ownership) = fair_ingress_route_owner(
            request.clone(),
            requester.clone(),
            hub_g,
            reconnect_g.clone(),
        );
        let reconnect_candidate =
            PendingExactFanout::claimed_with_reply_routes_and_ingress_ownership(
                repeated_responses,
                requester.clone(),
                reconnect_routes,
                Some(reconnect_ownership),
                ExactOutputRolloverClaim::Exact,
            )
            .expect("reconnect ownership is exact")
            .expect("reconnect response fanout");
        let reconnect_plan = retained_cursor
            .reply_target_merge_plan(&reconnect_candidate)
            .expect("reconnect reuses the parked source owner");
        assert_eq!(
            reconnect_plan.targets,
            vec![ReplyTargetMerge::Update {
                prior_index: 0,
                candidate_index: 0,
                update: NetworkReplyRouteSourceUpdate::Reconnected,
            }]
        );
        let reconnect_preview = retained_cursor
            .preview_coalesce_plan(&reconnect_candidate, &reconnect_plan)
            .expect("reconnect preview preserves the current item");
        retained_cursor.commit_coalesce_plan(
            &reconnect_candidate,
            &reconnect_plan,
            reconnect_preview.current_source_targets,
        );
        assert!(!retained_cursor.targets[0].parked);
        assert_eq!(retained_cursor.targets[0].message_index, 1);
        assert!(matches!(
            &retained_cursor.targets[0].route,
            ExactTargetRoute::Reply(route) if route.same_delivery(&reconnect_g)
        ));
        let resumed_cursor = retained_cursor
            .ingress_ownership
            .as_ref()
            .expect("reconnected source retains fair ownership")
            .attempts
            .iter()
            .find(|attempt| attempt.route.same_source(&reconnect_g))
            .expect("reconnected source G retains its cursor");
        assert_eq!(resumed_cursor.message_cursor, 1);
        assert_eq!(resumed_cursor.chunk_cursor, 0);
    }

    let missing = PendingExactFanout::claimed_with_reply_routes(
        vec![response],
        requester,
        routes_b,
        ExactOutputRolloverClaim::Exact,
    )
    .expect("shape-only candidate")
    .expect("shape-only response fanout");
    assert!(retained.coalesce_retry(&missing).is_err());
}
