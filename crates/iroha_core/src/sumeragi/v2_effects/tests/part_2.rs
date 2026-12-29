
#[test]
fn passive_fetch_does_not_block_prepare_qc_or_timeout_in_serialized_runtime() {
    let ProductionTransportFixture {
        context,
        validator_keys,
        requester_key,
        ..
    } = ProductionTransportFixture::new();
    let proofs = validator_keys
        .iter()
        .map(|key| {
            iroha_crypto::bls_normal_pop_prove(key.private_key())
                .expect("validator proof of possession")
        })
        .collect::<Vec<_>>();
    let verified =
        VerifiedHeightContext::genesis(context.clone(), proofs).expect("verified context");
    let directory = TempDir::new().expect("serialized capacity-trace directory");
    let (adapter, startup_effects) = SumeragiV2Adapter::open(
        directory.path().join("capacity-trace-safety.wal"),
        verified,
        Some(0),
        Generation::new(1),
        [0x74; 32],
        AdapterFingerprints {
            node: Hash::new(b"capacity trace node"),
            build: Hash::new(b"capacity trace build"),
            config: Hash::new(b"capacity trace config"),
        },
        DeferredAdmissionOrdinalSource::new(0),
    )
    .expect("open source-faithful adapter");
    assert!(startup_effects.is_empty());
    let started = Instant::now();
    let (runtime, startup_effects) = SerializedV2Runtime::new(
        adapter,
        startup_effects,
        started,
        Duration::from_secs(10),
        RuntimeQueueConfig::new(8, 2, 2),
    )
    .expect("serialized runtime");
    assert!(startup_effects.is_empty());
    let mut executor = V2EffectExecutor::with_runtime(
        runtime,
        BTreeMap::new(),
        context.clone(),
        PeerId::new(requester_key.public_key().clone()),
        Some(0),
        EffectQueueConfig::new(2, 4, 1 << 20, 4),
    )
    .expect("capacity-two executor");
    executor
        .arm_live_clocks(started)
        .expect("arm source-faithful timeout");
    let mut services = FakeServices {
        requester_key: Some(requester_key),
        ..FakeServices::default()
    };

    let round = round(&context, 0);
    let body_a = b"authenticated Proposal A body".to_vec();
    let subject_a = wire::BlockSubject {
        parent_block_hash: None,
        block_hash: HashOf::from_untyped_unchecked(Hash::new(b"Proposal A block")),
        payload_hash: Hash::new(&body_a),
    };
    let manifest_a = wire::PayloadManifest::derive(
        &context,
        round,
        subject_a,
        u64::try_from(body_a.len()).expect("Proposal A length"),
        std::slice::from_ref(&body_a),
    )
    .expect("Proposal A manifest");
    let proposer = context.leader(0);
    let mut proposal_a = wire::Proposal {
        round,
        proposer,
        subject: subject_a,
        manifest: manifest_a,
        justification: wire::ProposalJustification::ParentCommit(wire::ParentCommitJustification {
            certificate: None,
        }),
        signature: Vec::new(),
    };
    proposal_a.signature = Signature::new(
        validator_keys[usize::try_from(proposer).expect("leader index")].private_key(),
        &proposal_a.signature_preimage(),
    )
    .payload()
    .to_vec();
    executor
        .enqueue_network(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::Proposal(proposal_a),
        ))
        .expect("authenticate Proposal A through production ingress");
    for _ in 0..8 {
        let _ = executor
            .step(started, &mut services)
            .expect("drive Proposal A reducer transition");
        if executor.pending_fetches.len() == 1 {
            break;
        }
    }
    assert_eq!(executor.pending_fetches.len(), 1);
    executor
        .publish_external_lifecycle_owners()
        .expect("publish runnable asynchronous ownership");
    assert_eq!(
        executor.runtime.external_lifecycle_owner_count(),
        0,
        "a passive network fetch must not become the actor-global scheduler minimum"
    );
    let proposal_a_work = services.fetch_tasks[0].id();

    let body_b = b"distinct certified subject B".to_vec();
    let subject_b = wire::BlockSubject {
        parent_block_hash: None,
        block_hash: HashOf::from_untyped_unchecked(Hash::new(b"PrepareQC B block")),
        payload_hash: Hash::new(&body_b),
    };
    let commitment_b = fixture_execution_commitment();
    let signers = vec![0, 1, 2];
    let vote_preimage = wire::Vote {
        round,
        proposal_round: round,
        phase: wire::GlobalPhase::Prepare,
        subject: subject_b,
        execution_commitment: commitment_b,
        signer: signers[0],
        signature: Vec::new(),
    }
    .signature_preimage();
    let shares = signers
        .iter()
        .map(|signer| {
            Signature::new(
                validator_keys[usize::try_from(*signer).expect("signer index")].private_key(),
                &vote_preimage,
            )
            .payload()
            .to_vec()
        })
        .collect::<Vec<_>>();
    let share_refs = shares.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let prepare_b = wire::QuorumCertificate {
        round,
        proposal_round: round,
        phase: wire::GlobalPhase::Prepare,
        subject: subject_b,
        execution_commitment: commitment_b,
        signers,
        aggregate_signature: iroha_crypto::bls_normal_aggregate_signatures(&share_refs)
            .expect("aggregate PrepareQC B"),
    };
    executor
        .enqueue_network(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::QuorumCertificate(prepare_b.clone()),
        ))
        .expect("authenticate distinct PrepareQC B through production ingress");
    for _ in 0..8 {
        let _ = executor
            .step(started, &mut services)
            .expect("drive PrepareQC B reducer transition");
        if executor.pending_fetches.len() == 2 {
            break;
        }
    }
    assert_eq!(executor.pending_fetches.len(), 2);

    let timeout_now = started + Duration::from_secs(30);
    for _ in 0..8 {
        let _ = executor
            .step(timeout_now, &mut services)
            .expect("drive durable timeout transition");
        if !executor.pending_signatures.is_empty() {
            break;
        }
    }
    assert_eq!(services.cancelled_fetches, vec![proposal_a_work]);
    assert_eq!(executor.pending_signatures.len(), 1);
    assert_eq!(executor.pending_fetches.len(), 1);
    assert!(executor.pending_fetches.values().all(|pending| {
        pending.task.round == prepare_b.round && pending.task.subject == prepare_b.subject
    }));
    assert!(matches!(
        services.sign_tasks.last().map(|task| &task.request),
        Some(SignRequest::TimeoutVote(_))
    ));
    assert!(!executor.status().fail_closed);
}

#[test]
fn full_capacity_certified_fetch_retains_its_exact_owner_until_capacity_releases() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 4, 1 << 20, 4));
    consume_effect(
        ordinary_fetch_effect(tag(0), fixture.manifest.clone()),
        &mut executor,
        &mut services,
    )
    .expect("fill the only slot with Proposal A reconstruction");
    let proposal_a_task = services.fetch_tasks[0].clone();

    let (subject_b, _) = distinct_body(&fixture);
    let prepare_b = prepare_qc_for_subject(fixture.manifest.round, subject_b);
    let fetch_b = certified_fetch_effect(
        tag(0),
        certified_sources(&fixture, &prepare_b),
        prepare_b.clone(),
    );
    assert_eq!(
        consume_effect(fetch_b, &mut executor, &mut services,)
            .expect("full-capacity Fetch retains its exact reducer effect owner"),
        0
    );
    assert_eq!(services.fetch_tasks.len(), 1);
    assert!(
        !executor
            .body_pipeline_owners
            .contains_key(&(prepare_b.round, prepare_b.subject))
    );
    assert!(executor.retained_effect_batch.is_some());
    assert_eq!(executor.status().effect_dispatch_queue.depth, 1);
    let retained_ownership = executor
        .retained_effect_batch
        .as_ref()
        .and_then(|batch| batch.effects.front())
        .expect("capacity-blocked Fetch B retains its exact FIFO owner")
        .ownership
        .clone();
    assert!(!executor.status().fail_closed);

    executor
        .complete_body_reconstruction(
            &proposal_a_task,
            fixture.manifest.clone(),
            fixture.body.clone(),
            &mut services,
        )
        .expect("Proposal A reconstruction terminates and releases capacity");
    assert_eq!(
        executor
            .step(Instant::now(), &mut services)
            .expect("released capacity drains the already-admitted Fetch B"),
        EffectExecutorStep::Advanced { effects: 1 }
    );
    assert_eq!(services.fetch_tasks.len(), 2);
    let admitted_b = executor
        .pending_fetches
        .values()
        .find(|pending| {
            pending.task.round == prepare_b.round && pending.task.subject == prepare_b.subject
        })
        .expect("Fetch B acquires one pending service owner");
    assert_eq!(admitted_b.task.ownership(), &retained_ownership);
    assert!(executor.retained_effect_batch.is_none());
    assert!(!executor.status().fail_closed);
}
#[derive(Clone, Copy)]
enum BodyPipelineStage {
    Fetch,
    Store,
    Validation,
}

enum LockRetirementCase {
    Higher,
    First,
}

#[test]
fn certified_request_pressure_retains_source_faithful_fetch_ahead_of_timeout_signing() {
    let CertifiedRequestPressureSetup {
        mut fixture,
        started,
        mut services,
        task: _,
        request_hash: request_hash_a,
    } = certified_request_pressure_setup(2, "arm source-faithful timeout/retransmission clocks");
    assert_eq!(fixture.executor.outstanding_requests.len(), 1);

    let body_b = b"source-faithful certified-request debt B".to_vec();
    let subject_b = wire::BlockSubject {
        parent_block_hash: None,
        block_hash: HashOf::from_untyped_unchecked(Hash::new(
            b"source-faithful certified-request block B",
        )),
        payload_hash: Hash::new(&body_b),
    };
    let certificate_b = fixture.quorum_certificate_for(
        fixture.round,
        subject_b,
        wire::GlobalPhase::Prepare,
        fixture.conflicting_commitment,
    );
    fixture
        .executor
        .enqueue_network(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::QuorumCertificate(certificate_b.clone()),
        ))
        .expect("authenticate PrepareQC B through production ingress");
    assert!(matches!(
        fixture
            .executor
            .step(started, &mut services)
            .expect("PrepareQC B emits the source-refined FetchBody"),
        EffectExecutorStep::Advanced { .. }
    ));

    assert_eq!(services.fetch_tasks.len(), 1);
    assert_eq!(fixture.executor.outstanding_requests.len(), 1);
    assert!(fixture.executor.pending_fetches.values().all(|pending| {
        pending.task.round != certificate_b.round || pending.task.subject != certificate_b.subject
    }));
    assert!(
        !fixture
            .executor
            .body_pipeline_owners
            .contains_key(&(certificate_b.round, certificate_b.subject)),
        "request-saturated Fetch B must not gain partial pipeline ownership"
    );
    assert!(fixture.executor.retained_effect_batch.is_some());
    assert_eq!(fixture.executor.status().effect_dispatch_queue.depth, 1);
    let retained_b_ownership = fixture
        .executor
        .retained_effect_batch
        .as_ref()
        .and_then(|batch| batch.effects.front())
        .expect("request-saturated Fetch B retains its exact runtime owner")
        .ownership
        .clone();

    // The admitted Fetch B owns a frozen predecessor position. A later
    // timeout/control producer cannot cross it while request capacity is
    // still held by A.
    let timeout_now = started + Duration::from_secs(30);
    assert_eq!(
        fixture
            .executor
            .step(timeout_now, &mut services)
            .expect("request pressure preserves the exact Fetch B head"),
        EffectExecutorStep::Idle
    );
    assert!(fixture.executor.pending_signatures.is_empty());
    assert!(services.sign_tasks.is_empty());
    assert_eq!(fixture.executor.outstanding_requests.len(), 1);
    assert!(fixture.executor.retained_effect_batch.is_some());

    let response_a = fixture.signed_response(request_hash_a);
    assert_eq!(
        fixture
            .executor
            .accept_certified_body_response(
                response_a,
                &fixture.context.roster[0].validator,
                &mut services,
            )
            .expect("A response releases certified-request capacity"),
        CompletionDisposition::Accepted
    );

    assert_eq!(
        fixture
            .executor
            .step(timeout_now, &mut services)
            .expect("released request capacity drains the admitted Fetch B"),
        EffectExecutorStep::Advanced { effects: 1 }
    );
    let admitted_b = fixture
        .executor
        .pending_fetches
        .values()
        .find(|pending| {
            pending.task.round == certificate_b.round
                && pending.task.subject == certificate_b.subject
        })
        .expect("Fetch B acquires one exact pending owner");
    assert_eq!(admitted_b.task.ownership(), &retained_b_ownership);
    assert_eq!(fixture.executor.outstanding_requests.len(), 1);
    assert_eq!(services.fetch_tasks.len(), 2);
    assert!(services.sign_tasks.is_empty());
    assert!(fixture.executor.retained_effect_batch.is_none());
    assert!(!fixture.executor.status().fail_closed);
}

#[test]
fn serialized_runtime_retained_retry_atomically_upgrades_existing_fetch_after_request_pressure() {
    let CertifiedRequestPressureSetup {
        mut fixture,
        started,
        mut services,
        task: task_a,
        request_hash: request_hash_a,
    } = certified_request_pressure_setup(3, "arm production retransmission clocks");
    assert_eq!(
        fixture.executor.outstanding_requests.hashes(),
        BTreeSet::from([request_hash_a])
    );
    assert_eq!(
        fixture.executor.certified_work,
        BTreeMap::from([(request_hash_a, task_a.id())])
    );
    assert!(
        fixture
            .executor
            .outstanding_requests
            .plan_retirement(request_hash_a)
            .is_ok(),
        "A is present in both exact outstanding-request indexes"
    );

    let proposal_b_message = fixture.signed_normal_proposal(0xb);
    let wire::ConsensusMessageV2Payload::Proposal(proposal_b) = &proposal_b_message.payload else {
        panic!("normal production fixture emits a Proposal")
    };
    let round_b = proposal_b.round;
    let subject_b = proposal_b.subject;
    fixture
        .executor
        .enqueue_network(proposal_b_message)
        .expect("authenticate Proposal B through production ingress");
    for _ in 0..8 {
        let _ = fixture
            .executor
            .step(started, &mut services)
            .expect("drive Proposal B reducer transition");
        if services
            .fetch_tasks
            .iter()
            .any(|task| task.round == round_b && task.subject == subject_b)
        {
            break;
        }
    }
    let ordinary_b = services
        .fetch_tasks
        .iter()
        .find(|task| task.round == round_b && task.subject == subject_b)
        .expect("Proposal B creates an ordinary body-fetch service task")
        .clone();
    let work_id_b = ordinary_b.id();
    assert!(ordinary_b.certified_request().is_none());
    assert!(ordinary_b.sources.is_empty());
    let pending_a_before_upgrade = fixture.executor.pending_fetches[&task_a.id()].clone();
    let pending_b_before_upgrade = fixture.executor.pending_fetches[&work_id_b].clone();
    let pipeline_owners_before_upgrade = fixture.executor.body_pipeline_owners.clone();
    let certified_work_before_upgrade = fixture.executor.certified_work.clone();
    let outstanding_before_upgrade = fixture.executor.outstanding_requests.hashes();
    let next_work_id_before_upgrade = fixture.executor.next_work_id;
    let service_tasks_before_upgrade = services.fetch_tasks.len();
    assert_eq!(service_tasks_before_upgrade, 2);
    assert_eq!(services.operation_calls.get("body-sign").copied(), Some(1));

    let certificate_b = fixture.quorum_certificate_for(
        round_b,
        subject_b,
        wire::GlobalPhase::Prepare,
        fixture.conflicting_commitment,
    );
    fixture
        .executor
        .enqueue_network(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::QuorumCertificate(certificate_b.clone()),
        ))
        .expect("authenticate PrepareQC B through production ingress");
    assert!(matches!(
        fixture
            .executor
            .step(started, &mut services)
            .expect("drive pressured PrepareQC B transition"),
        EffectExecutorStep::Advanced { .. }
    ));

    assert_eq!(fixture.executor.next_work_id, next_work_id_before_upgrade);
    assert_eq!(services.fetch_tasks.len(), service_tasks_before_upgrade);
    assert_eq!(services.operation_calls.get("body-sign").copied(), Some(1));
    assert_eq!(
        fixture.executor.pending_fetches.get(&task_a.id()),
        Some(&pending_a_before_upgrade)
    );
    assert_eq!(
        fixture.executor.pending_fetches.get(&work_id_b),
        Some(&pending_b_before_upgrade),
        "request pressure must leave B's exact ordinary owner unchanged"
    );
    assert_eq!(
        fixture.executor.body_pipeline_owners,
        pipeline_owners_before_upgrade
    );
    assert_eq!(
        fixture.executor.certified_work,
        certified_work_before_upgrade
    );
    assert_eq!(
        fixture.executor.outstanding_requests.hashes(),
        outstanding_before_upgrade
    );
    assert!(
        fixture
            .executor
            .outstanding_requests
            .plan_retirement(request_hash_a)
            .is_ok(),
        "the pressured upgrade preserves A in both request indexes"
    );
    assert!(
        fixture.executor.pending_fetches[&work_id_b]
            .task
            .certified_request()
            .is_none()
    );
    assert!(fixture.executor.retained_effect_batch.is_some());
    assert_eq!(fixture.executor.status().effect_dispatch_queue.depth, 1);

    let response_a = fixture.signed_response(request_hash_a);
    assert_eq!(
        fixture
            .executor
            .accept_certified_body_response(
                response_a,
                &fixture.context.roster[0].validator,
                &mut services,
            )
            .expect("authenticated A response releases request capacity"),
        CompletionDisposition::Accepted
    );
    assert!(fixture.executor.outstanding_requests.is_empty());
    assert!(fixture.executor.certified_work.is_empty());
    assert_eq!(
        fixture.executor.pending_fetches[&work_id_b], pending_b_before_upgrade,
        "releasing A does not replace B's ordinary service owner"
    );

    assert_eq!(
        fixture
            .executor
            .step(started, &mut services)
            .expect("retry the original admitted upgrade after capacity release"),
        EffectExecutorStep::Idle
    );

    let upgraded_b = services
        .fetch_tasks
        .last()
        .expect("retained retry reaches the body-fetch service");
    let request_b = upgraded_b
        .certified_request()
        .expect("retained retry certifies B's existing fetch");
    let request_hash_b = HashOf::new(request_b);
    assert_eq!(upgraded_b.id(), work_id_b);
    assert_eq!(upgraded_b.round, round_b);
    assert_eq!(upgraded_b.subject, subject_b);
    assert_eq!(request_b.certificate, certificate_b);
    assert_eq!(fixture.executor.next_work_id, next_work_id_before_upgrade);
    assert_eq!(services.fetch_tasks.len(), service_tasks_before_upgrade + 1);
    assert_eq!(services.operation_calls.get("body-sign").copied(), Some(2));
    assert_eq!(
        fixture.executor.pending_fetches[&work_id_b].task,
        *upgraded_b
    );
    assert_eq!(
        fixture.executor.pending_fetches[&work_id_b].request_hash,
        Some(request_hash_b)
    );
    assert_eq!(
        fixture.executor.outstanding_requests.hashes(),
        BTreeSet::from([request_hash_b])
    );
    assert_eq!(
        fixture.executor.certified_work,
        BTreeMap::from([(request_hash_b, work_id_b)])
    );
    assert!(
        fixture
            .executor
            .outstanding_requests
            .plan_retirement(request_hash_b)
            .is_ok(),
        "B is atomically installed in both outstanding-request indexes"
    );
    assert_eq!(
        fixture
            .executor
            .body_pipeline_owners
            .get(&(round_b, subject_b)),
        pipeline_owners_before_upgrade.get(&(round_b, subject_b))
    );
    assert!(fixture.executor.retained_effect_batch.is_some());
    assert_eq!(fixture.executor.status().effect_dispatch_queue.depth, 1);
    assert!(!fixture.executor.status().fail_closed);

    assert_eq!(
        fixture
            .executor
            .step(started, &mut services)
            .expect("poll the admitted upgrade without duplicating service work"),
        EffectExecutorStep::Idle
    );
    assert_eq!(
        services.fetch_tasks.len(),
        service_tasks_before_upgrade + 1,
        "the retained lifecycle must coalesce repeated service polls"
    );
    assert_eq!(services.operation_calls.get("body-sign").copied(), Some(2));
    assert!(fixture.executor.retained_effect_batch.is_some());
}

#[test]
fn certified_request_pressure_retains_higher_authority_upgrade_under_one_owner() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(2, 4, 1 << 20, 1));
    let first_prepare = fixture.qc(wire::GlobalPhase::Prepare);
    consume_effect(
        fetch_with_manifest_effect(
            tag(0),
            fixture.manifest.clone(),
            certified_sources(&fixture, &first_prepare),
            Some(first_prepare),
        ),
        &mut executor,
        &mut services,
    )
    .expect("admit the sole certified-request owner");
    let first_task = services.fetch_tasks[0].clone();

    let (second_subject, second_body) = distinct_body(&fixture);
    let second_round = round(&fixture.context, 1);
    let second_manifest = wire::PayloadManifest::derive(
        &fixture.context,
        second_round,
        second_subject,
        u64::try_from(second_body.len()).expect("second body length"),
        std::slice::from_ref(&second_body),
    )
    .expect("second proposal manifest");
    consume_effect(
        fetch_body_effect(
            tag(1),
            second_round,
            second_subject,
            Some(second_manifest.clone()),
            Vec::new(),
            None,
        ),
        &mut executor,
        &mut services,
    )
    .expect("admit ordinary acquisition at the higher view");
    let second_work_id = services.fetch_tasks[1].id();
    let higher_prepare = prepare_qc_for_subject(second_round, second_subject);
    let certified_upgrade = fetch_body_effect(
        tag(1),
        second_round,
        second_subject,
        Some(second_manifest),
        certified_sources(&fixture, &higher_prepare),
        Some(higher_prepare),
    );

    assert_eq!(
        consume_effect(certified_upgrade, &mut executor, &mut services,)
            .expect("request pressure retains the exact authority upgrade"),
        0
    );
    assert_eq!(executor.pending_work(), 2);
    assert_eq!(executor.outstanding_requests.len(), 1);
    assert_eq!(services.fetch_tasks.len(), 2);
    assert_eq!(services.operation_calls.get("body-sign").copied(), Some(1));
    assert!(
        executor
            .pending_fetches
            .get(&second_work_id)
            .is_some_and(|pending| pending.task.certified_request().is_none()),
        "the ordinary acquisition remains live without a partial authority upgrade"
    );
    assert_eq!(executor.status().effect_dispatch_queue.depth, 1);
    assert!(executor.retained_effect_batch.is_some());
    assert!(!executor.status().fail_closed);

    let response = signed_certified_response(
        &fixture,
        &first_task,
        fixture.manifest.clone(),
        fixture.body.clone(),
        0,
    );
    assert_eq!(
        executor
            .accept_certified_body_response(
                response,
                &fixture.context.roster[0].validator,
                &mut services,
            )
            .expect("exact first response releases request capacity"),
        CompletionDisposition::Accepted
    );
    assert!(executor.outstanding_requests.is_empty());

    assert_eq!(
        executor
            .step(Instant::now(), &mut services)
            .expect("capacity release retries the already-admitted authority upgrade"),
        EffectExecutorStep::Idle
    );
    assert_eq!(executor.pending_work(), 1);
    assert_eq!(executor.outstanding_requests.len(), 1);
    assert_eq!(services.fetch_tasks.len(), 3);
    assert_eq!(services.fetch_tasks[2].id(), second_work_id);
    assert!(services.fetch_tasks[2].certified_request().is_some());
    assert_eq!(services.operation_calls.get("body-sign").copied(), Some(2));
    assert!(executor.retained_effect_batch.is_some());
    assert_eq!(executor.status().effect_dispatch_queue.depth, 1);
    assert!(!executor.status().fail_closed);
}

#[test]
fn reconstructible_new_certified_fetch_acquires_ownership_from_retained_admission() {
    let mut fixture = ProductionTransportFixture::new();
    fixture.executor.config = EffectQueueConfig::new(2, 4, 1 << 20, 1);
    fixture.executor.outstanding_requests =
        OutstandingCertifiedBodyRequests::new(1).expect("one certified-request slot");
    fixture.executor.recovered_bodies.clear();
    let mut services = fixture.services();

    let certificate_a =
        fixture.quorum_certificate(wire::GlobalPhase::Prepare, fixture.canonical_commitment);
    let sources_a = fixture.certified_sources(&certificate_a);
    consume_production_effect(
        fetch_body_effect(
            tag(0),
            fixture.round,
            fixture.subject,
            Some(fixture.manifest.clone()),
            sources_a,
            Some(certificate_a),
        ),
        &mut fixture.executor,
        &mut services,
    )
    .expect("A acquires the sole certified-request slot");
    let task_a = services.fetch_tasks[0].clone();
    let request_hash_a = HashOf::new(
        task_a
            .certified_request()
            .expect("A owns a certified request"),
    );
    assert_eq!(fixture.executor.pending_work(), 1);
    assert_eq!(fixture.executor.outstanding_requests.len(), 1);
    assert_eq!(
        fixture.executor.certified_work.get(&request_hash_a),
        Some(&task_a.id())
    );

    let round_b = round(&fixture.context, 1);
    let (subject_b, manifest_b, certificate_b) = fixture.certified_body_fixture(
        round_b,
        b"independent production certified body B".to_vec(),
        b"independent production certified block B",
        "B body length",
        "canonical B manifest",
    );
    let sources_b = fixture.certified_sources(&certificate_b);
    let fetch_b = fetch_body_effect(
        tag(1),
        round_b,
        subject_b,
        Some(manifest_b.clone()),
        sources_b,
        Some(certificate_b),
    );
    let next_work_id_before_b = fixture.executor.next_work_id;
    assert_eq!(
        consume_production_effect(fetch_b, &mut fixture.executor, &mut services)
            .expect("certified-request pressure retains independent Fetch B"),
        0
    );

    assert_eq!(fixture.executor.pending_work(), 1);
    assert_eq!(fixture.executor.next_work_id, next_work_id_before_b);
    assert_eq!(fixture.executor.outstanding_requests.len(), 1);
    assert_eq!(fixture.executor.certified_work.len(), 1);
    assert_eq!(
        fixture.executor.certified_work.get(&request_hash_a),
        Some(&task_a.id())
    );
    assert_eq!(services.fetch_tasks.len(), 1);
    assert_eq!(services.operation_calls.get("body-sign").copied(), Some(1));
    assert!(
        fixture
            .executor
            .pending_fetches
            .values()
            .all(|pending| { pending.task.round != round_b || pending.task.subject != subject_b }),
        "B must not gain partial pending-work ownership"
    );
    assert!(
        !fixture
            .executor
            .body_pipeline_owners
            .contains_key(&(round_b, subject_b)),
        "B must not gain partial pipeline ownership"
    );
    assert_eq!(fixture.executor.status().effect_dispatch_queue.depth, 1);
    assert!(fixture.executor.retained_effect_batch.is_some());
    assert!(!fixture.executor.status().fail_closed);

    let response_a = fixture.signed_response(request_hash_a);
    assert_eq!(
        fixture.accept_response_with_ingress(
            &mut services,
            response_a,
            CertifiedResponseAdmissionCase::TransportCompletion,
            "exact A response releases certified-request capacity",
        ),
        CompletionDisposition::Accepted
    );
    assert!(fixture.executor.outstanding_requests.is_empty());
    assert!(fixture.executor.certified_work.is_empty());

    assert_eq!(
        fixture
            .executor
            .step(Instant::now(), &mut services)
            .expect("released capacity drains the admitted independent Fetch B"),
        EffectExecutorStep::Advanced { effects: 1 }
    );
    let task_b = services
        .fetch_tasks
        .last()
        .expect("B is admitted after A completes");
    let request_hash_b = HashOf::new(
        task_b
            .certified_request()
            .expect("B atomically owns a certified request"),
    );
    assert_eq!(services.fetch_tasks.len(), 2);
    assert_eq!(task_b.round, round_b);
    assert_eq!(task_b.subject, subject_b);
    assert_eq!(fixture.executor.pending_work(), 1);
    assert_eq!(
        fixture.executor.next_work_id,
        next_work_id_before_b
            .checked_add(1)
            .expect("work ID advances once")
    );
    assert_eq!(fixture.executor.outstanding_requests.len(), 1);
    assert_eq!(
        fixture.executor.certified_work.get(&request_hash_b),
        Some(&task_b.id())
    );
    assert!(fixture.executor.pending_fetches.contains_key(&task_b.id()));
    assert!(
        fixture
            .executor
            .body_pipeline_owners
            .contains_key(&(round_b, subject_b))
    );
    assert_eq!(services.operation_calls.get("body-sign").copied(), Some(2));
    assert!(fixture.executor.retained_effect_batch.is_none());
    assert!(!fixture.executor.status().fail_closed);
}

#[test]
fn production_capacity_saturation_admits_response_and_reconstructible_fetch() {
    let mut fixture = ProductionTransportFixture::new();
    fixture.executor.recovered_bodies.clear();
    let mut services = fixture.services();

    let initial_queues = fixture.executor.status().runtime_queues;
    assert_eq!(initial_queues.normal.capacity, 640);
    assert_eq!(initial_queues.progress.capacity, 768);
    assert_eq!(initial_queues.completion.capacity, 1_024);
    assert_eq!(
        fixture.executor.runtime.remaining_completion_capacity(),
        1_024
    );

    let request_capacity = fixture.executor.config.max_certified_requests;
    assert_eq!(request_capacity, 256);
    let generation = fixture.executor.current_tag().generation();
    for view in 0..request_capacity {
        let view = u64::try_from(view).expect("request view");
        let request_round = round(&fixture.context, view);
        let manifest = wire::PayloadManifest::derive(
            &fixture.context,
            request_round,
            fixture.subject,
            u64::try_from(fixture.body.len()).expect("certified body length"),
            std::slice::from_ref(&fixture.body),
        )
        .expect("certified owner manifest");
        let durable = DurableBodyReceipt::for_test(
            fixture.context.id(),
            request_round,
            fixture.subject,
            HashOf::new(&manifest),
        );
        let commitment = ValidatedBodyReceipt::for_test(durable).execution_commitment();
        if view == 0 {
            assert_eq!(manifest, fixture.manifest);
            assert_eq!(commitment, fixture.canonical_commitment);
        }
        let certificate = fixture.quorum_certificate_for(
            request_round,
            fixture.subject,
            wire::GlobalPhase::Prepare,
            commitment,
        );
        let certified_sources = fixture.certified_sources(&certificate);
        assert_eq!(
            consume_production_effect(
                fetch_body_effect(
                    EventTag::new(fixture.context.height, view, generation),
                    request_round,
                    fixture.subject,
                    Some(manifest),
                    certified_sources,
                    Some(certificate),
                ),
                &mut fixture.executor,
                &mut services,
            )
            .expect("fill production certified-request ownership"),
            1
        );
    }
    let task_a = services
        .fetch_tasks
        .first()
        .expect("view-zero certified owner")
        .clone();
    let request_hash_a = HashOf::new(
        task_a
            .certified_request()
            .expect("view-zero fetch owns its request"),
    );
    assert_eq!(task_a.round, fixture.round);
    assert_eq!(task_a.subject, fixture.subject);
    assert_eq!(fixture.executor.pending_work(), request_capacity);
    assert_eq!(
        fixture.executor.outstanding_requests.len(),
        request_capacity
    );
    assert_eq!(fixture.executor.certified_work.len(), request_capacity);
    assert_eq!(services.fetch_tasks.len(), request_capacity);
    assert_eq!(
        services.operation_calls.get("body-sign").copied(),
        Some(request_capacity)
    );

    for ordinal in 0..initial_queues.normal.capacity {
        let message = fixture
            .signed_normal_proposal(u64::try_from(ordinal).expect("normal saturation ordinal"));
        assert!(fixture.executor.can_admit_network_message(&message));
        fixture
            .executor
            .enqueue_network(message)
            .expect("authenticate and admit production Normal ingress");
    }
    let blocked_normal = fixture.signed_normal_proposal(
        u64::try_from(initial_queues.normal.capacity).expect("blocked Normal ordinal"),
    );
    assert!(!fixture.executor.can_admit_network_message(&blocked_normal));

    let progress_reserve = initial_queues
        .progress
        .capacity
        .checked_sub(initial_queues.normal.capacity)
        .expect("production Progress reserve");
    for offset in 0..progress_reserve {
        let view = 10_000_u64
            .checked_add(u64::try_from(offset).expect("progress saturation offset"))
            .expect("progress saturation view");
        let message = fixture.signed_timeout_vote(view);
        assert!(fixture.executor.can_admit_network_message(&message));
        fixture
            .executor
            .enqueue_network(message)
            .expect("authenticate and admit production Progress ingress");
    }
    let blocked_progress = fixture.signed_timeout_vote(
        10_000_u64
            .checked_add(u64::try_from(progress_reserve).expect("blocked Progress offset"))
            .expect("blocked Progress view"),
    );
    assert!(
        !fixture
            .executor
            .can_admit_network_message(&blocked_progress)
    );

    let saturated_queues = fixture.executor.status().runtime_queues;
    assert_eq!(
        saturated_queues.normal.depth,
        initial_queues.normal.capacity
    );
    assert_eq!(saturated_queues.progress.depth, progress_reserve);
    assert_eq!(saturated_queues.completion.depth, 0);
    assert_eq!(
        fixture.executor.runtime.queued_commands(),
        initial_queues.progress.capacity
    );
    assert_eq!(
        fixture.executor.runtime.remaining_completion_capacity(),
        initial_queues
            .completion
            .capacity
            .checked_sub(initial_queues.progress.capacity)
            .expect("production Completion reserve")
    );

    let round_b = round(
        &fixture.context,
        u64::try_from(request_capacity).expect("deferred Fetch B view"),
    );
    let (subject_b, manifest_b, certificate_b) = fixture.certified_body_fixture(
        round_b,
        b"production-saturation deferred certified body B".to_vec(),
        b"production-saturation deferred certified block B",
        "deferred Fetch B body length",
        "deferred Fetch B manifest",
    );
    let sources_b = fixture.certified_sources(&certificate_b);
    let fetch_b = fetch_body_effect(
        EventTag::new(fixture.context.height, round_b.view, generation),
        round_b,
        subject_b,
        Some(manifest_b.clone()),
        sources_b,
        Some(certificate_b),
    );
    let next_work_id_before_b = fixture.executor.next_work_id;
    let pending_fetches_before_b = fixture.executor.pending_fetches.clone();
    let pipeline_owners_before_b = fixture.executor.body_pipeline_owners.clone();
    let certified_work_before_b = fixture.executor.certified_work.clone();
    let outstanding_requests_before_b = fixture.executor.outstanding_requests.hashes();
    assert_eq!(
        consume_production_effect(fetch_b, &mut fixture.executor, &mut services)
            .expect("defer Fetch B at production certified-request capacity"),
        0
    );
    assert_eq!(fixture.executor.next_work_id, next_work_id_before_b);
    assert_eq!(fixture.executor.pending_fetches, pending_fetches_before_b);
    assert_eq!(
        fixture.executor.body_pipeline_owners,
        pipeline_owners_before_b
    );
    assert_eq!(fixture.executor.certified_work, certified_work_before_b);
    assert_eq!(
        fixture.executor.outstanding_requests.hashes(),
        outstanding_requests_before_b
    );
    assert_eq!(fixture.executor.pending_work(), request_capacity);
    assert_eq!(
        fixture.executor.outstanding_requests.len(),
        request_capacity
    );
    assert_eq!(fixture.executor.certified_work.len(), request_capacity);
    assert_eq!(services.fetch_tasks.len(), request_capacity);
    assert_eq!(
        services.operation_calls.get("body-sign").copied(),
        Some(request_capacity)
    );
    assert!(
        fixture
            .executor
            .pending_fetches
            .values()
            .all(|pending| { pending.task.round != round_b || pending.task.subject != subject_b })
    );
    assert!(
        !fixture
            .executor
            .body_pipeline_owners
            .contains_key(&(round_b, subject_b)),
        "deferred Fetch B must not gain partial pipeline ownership"
    );
    assert_eq!(fixture.executor.status().effect_dispatch_queue.depth, 1);
    assert!(fixture.executor.retained_effect_batch.is_some());
    assert!(!fixture.executor.status().fail_closed);

    let response_a = fixture.signed_response(request_hash_a);
    assert_eq!(
        fixture.accept_response_with_ingress(
            &mut services,
            response_a,
            CertifiedResponseAdmissionCase::FullReducerPrefix,
            "reserve and enqueue exact BodyAvailable completion",
        ),
        CompletionDisposition::Accepted
    );
    assert_eq!(services.completed_certified_fetches, vec![task_a.id()]);
    assert_eq!(
        fixture.executor.outstanding_requests.len(),
        request_capacity - 1
    );
    assert_eq!(fixture.executor.certified_work.len(), request_capacity - 1);
    assert!(
        !fixture
            .executor
            .certified_work
            .contains_key(&request_hash_a)
    );
    assert!(!fixture.executor.pending_fetches.contains_key(&task_a.id()));
    assert!(
        fixture
            .executor
            .ready_bodies
            .get(&(fixture.round, fixture.subject))
            .is_some_and(|ready| ready.manifest == fixture.manifest)
    );
    let completion_queues = fixture.executor.status().runtime_queues;
    assert_eq!(
        completion_queues.normal.depth,
        initial_queues.normal.capacity
    );
    assert_eq!(completion_queues.progress.depth, progress_reserve);
    assert_eq!(completion_queues.completion.depth, 1);
    assert_eq!(
        fixture.executor.runtime.queued_commands(),
        initial_queues.progress.capacity + 1
    );
    assert_eq!(
        fixture.executor.runtime.remaining_completion_capacity(),
        initial_queues.completion.capacity - initial_queues.progress.capacity - 1
    );
    assert_eq!(fixture.executor.status().effect_dispatch_queue.depth, 1);
    assert!(!fixture.executor.status().fail_closed);

    assert_eq!(
        fixture
            .executor
            .step(Instant::now(), &mut services)
            .expect("released capacity drains the admitted Fetch B"),
        EffectExecutorStep::Advanced { effects: 1 }
    );
    let task_b = services
        .fetch_tasks
        .last()
        .expect("retained Fetch B reaches the production service");
    let request_hash_b = HashOf::new(
        task_b
            .certified_request()
            .expect("Fetch B atomically owns a certified request"),
    );
    assert_eq!(services.fetch_tasks.len(), request_capacity + 1);
    assert_eq!(task_b.round, round_b);
    assert_eq!(task_b.subject, subject_b);
    assert_eq!(fixture.executor.pending_work(), request_capacity);
    assert_eq!(
        fixture.executor.outstanding_requests.len(),
        request_capacity
    );
    assert_eq!(fixture.executor.certified_work.len(), request_capacity);
    assert_eq!(
        fixture.executor.certified_work.get(&request_hash_b),
        Some(&task_b.id())
    );
    assert_eq!(
        fixture.executor.next_work_id,
        next_work_id_before_b
            .checked_add(1)
            .expect("Fetch B advances work ownership once")
    );
    assert!(fixture.executor.pending_fetches.contains_key(&task_b.id()));
    assert!(
        fixture
            .executor
            .body_pipeline_owners
            .contains_key(&(round_b, subject_b))
    );
    assert_eq!(
        services.operation_calls.get("body-sign").copied(),
        Some(request_capacity + 1)
    );
    assert!(fixture.executor.retained_effect_batch.is_none());
    let final_queues = fixture.executor.status().runtime_queues;
    assert_eq!(final_queues.normal.depth, initial_queues.normal.capacity);
    assert_eq!(final_queues.progress.depth, progress_reserve);
    assert_eq!(final_queues.completion.depth, 1);
    assert_eq!(
        fixture.executor.runtime.remaining_completion_capacity(),
        initial_queues.completion.capacity - initial_queues.progress.capacity - 1
    );
    assert!(!fixture.executor.status().fail_closed);
}

#[test]
fn durable_sign_preemption_orders_speculative_certified_and_locked_fetches() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(4, 8, 1 << 20, 8));
    let speculative_old = manifest_for_payload(&fixture, b"oldest speculative fetch");
    let speculative_new = manifest_for_payload(&fixture, b"newer speculative fetch");
    let certified = manifest_for_payload(&fixture, b"certified non-lock fetch");
    let locked = manifest_for_payload(&fixture, b"durable locked fetch");

    consume_effect(
        ordinary_fetch_effect(tag(0), speculative_old),
        &mut executor,
        &mut services,
    )
    .expect("start oldest speculative fetch");
    consume_effect(
        ordinary_fetch_effect(tag(0), speculative_new),
        &mut executor,
        &mut services,
    )
    .expect("start newer speculative fetch");
    let certified_qc = prepare_qc_for_subject(certified.round, certified.subject);
    consume_effect(
        fetch_body_effect(
            tag(0),
            certified.round,
            certified.subject,
            None,
            certified_sources(&fixture, &certified_qc),
            Some(certified_qc),
        ),
        &mut executor,
        &mut services,
    )
    .expect("start certified non-lock fetch");
    let locked_qc = prepare_qc_for_subject(locked.round, locked.subject);
    executor.protected_lock = Some((locked.round, locked.subject));
    consume_effect(
        fetch_body_effect(
            tag(0),
            locked.round,
            locked.subject,
            None,
            certified_sources(&fixture, &locked_qc),
            Some(locked_qc),
        ),
        &mut executor,
        &mut services,
    )
    .expect("start protected locked fetch");
    let fetch_ids = services
        .fetch_tasks
        .iter()
        .map(BodyFetchTask::id)
        .collect::<Vec<_>>();
    assert_eq!(executor.pending_work(), 4);

    for _ in 0..4 {
        consume_effect(timeout_sign(&fixture, 0), &mut executor, &mut services)
            .expect("each durable Sign owns one deterministically preempted slot");
    }
    assert_eq!(services.cancelled_fetches, fetch_ids);
    assert!(executor.pending_fetches.is_empty());
    assert_eq!(executor.pending_signatures.len(), 4);
    assert!(executor.retained_effect_batch.is_none());
    assert!(!executor.status().fail_closed);

    let (mut executor, mut services) =
        fixture.executor_and_services(EffectQueueConfig::new(1, 2, 1 << 20, 2));
    let decided_qc = fixture.qc(wire::GlobalPhase::Prepare);
    consume_effect(
        certified_fetch_effect(
            tag(0),
            certified_sources(&fixture, &decided_qc),
            decided_qc.clone(),
        ),
        &mut executor,
        &mut services,
    )
    .expect("start the exact decided-body fetch fixture");
    executor.protected_decision = Some((
        decided_qc.round,
        decided_qc.proposal_round,
        decided_qc.subject,
        decided_qc.execution_commitment,
    ));
    consume_effect(timeout_sign(&fixture, 0), &mut executor, &mut services)
        .expect("decided fetch is protected and Sign remains bounded debt");
    assert!(services.cancelled_fetches.is_empty());
    assert_eq!(executor.pending_fetches.len(), 1);
    assert_eq!(executor.status().effect_dispatch_queue.depth, 1);
    assert!(!executor.status().fail_closed);
    let decided_task = services.fetch_tasks[0].clone();
    executor
        .complete_body_reconstruction(
            &decided_task,
            fixture.manifest.clone(),
            fixture.body.clone(),
            &mut services,
        )
        .expect("exact decided Fetch terminates normally");
    assert_eq!(
        executor
            .step(Instant::now(), &mut services)
            .expect("retained Sign drains before another runtime transition"),
        EffectExecutorStep::Advanced { effects: 1 }
    );
    assert!(services.cancelled_fetches.is_empty());
    assert_eq!(executor.pending_fetches.len(), 0);
    assert_eq!(executor.pending_signatures.len(), 1);
    assert!(executor.retained_effect_batch.is_none());
    assert!(!executor.status().fail_closed);
}

#[test]
fn retained_producer_suffix_allows_exact_payload_chunk_to_release_fetch_capacity() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 2, 1 << 20, 2));
    consume_effect(
        ordinary_fetch_effect(tag(0), fixture.manifest.clone()),
        &mut executor,
        &mut services,
    )
    .expect("start exact ordinary body acquisition");
    let task = services.fetch_tasks[0].clone();
    executor.protected_decision = Some((
        fixture.manifest.round,
        fixture.manifest.round,
        fixture.manifest.subject,
        fixture_execution_commitment(),
    ));
    consume_effect(timeout_sign(&fixture, 0), &mut executor, &mut services)
        .expect("retain the producer behind decided-body fetch capacity");
    assert_eq!(executor.status().effect_dispatch_queue.depth, 1);

    let chunk = signed_payload_chunk(&fixture);
    assert!(executor.retained_dispatch_allows_network_ingress(
        &wire::ConsensusMessageV2Payload::PayloadChunk(chunk.clone())
    ));
    assert!(
        !executor.retained_dispatch_allows_network_ingress(&proposal(&fixture).payload),
        "control ingress must not overtake the retained reducer suffix"
    );
    executor
        .accept_payload_chunk(
            task.id(),
            chunk,
            &fixture.context.roster[0].validator,
            &mut services,
        )
        .expect("transport-only chunk reaches the exact live fetch");
    executor
        .complete_body_reconstruction(
            &task,
            fixture.manifest.clone(),
            fixture.body.clone(),
            &mut services,
        )
        .expect("exact chunk reconstruction releases pending-work capacity");
    assert!(executor.pending_fetches.is_empty());
    assert_eq!(executor.status().effect_dispatch_queue.depth, 1);

    assert_eq!(
        executor
            .step(Instant::now(), &mut services)
            .expect("released capacity drains the retained producer"),
        EffectExecutorStep::Advanced { effects: 1 }
    );
    assert_eq!(executor.pending_signatures.len(), 1);
    assert!(executor.retained_effect_batch.is_none());
    assert!(!executor.status().fail_closed);
}

#[test]
fn retained_producer_suffix_allows_exact_certified_response_to_release_fetch_capacity() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 2, 1 << 20, 1));
    let prepare = fixture.qc(wire::GlobalPhase::Prepare);
    consume_effect(
        fetch_with_manifest_effect(
            tag(0),
            fixture.manifest.clone(),
            certified_sources(&fixture, &prepare),
            Some(prepare),
        ),
        &mut executor,
        &mut services,
    )
    .expect("start exact certified body acquisition");
    let task = services.fetch_tasks[0].clone();
    executor.protected_decision = Some((
        fixture.manifest.round,
        fixture.manifest.round,
        fixture.manifest.subject,
        fixture_execution_commitment(),
    ));
    consume_effect(timeout_sign(&fixture, 0), &mut executor, &mut services)
        .expect("retain the producer behind decided-body fetch capacity");
    assert_eq!(executor.status().effect_dispatch_queue.depth, 1);

    let response = signed_certified_response(
        &fixture,
        &task,
        fixture.manifest.clone(),
        fixture.body.clone(),
        0,
    );
    assert!(executor.retained_dispatch_allows_network_ingress(
        &wire::ConsensusMessageV2Payload::CertifiedBodyResponse(response.clone())
    ));
    let discovery_response = wire::CommitCertificateResponse {
        request_hash: HashOf::from_untyped_unchecked(Hash::new(
            b"retained suffix CommitQC request",
        )),
        certificate: fixture.qc(wire::GlobalPhase::Commit),
        responder: fixture.context.roster[0].validator.clone(),
        signature: Vec::new(),
    };
    assert!(
        !executor.retained_dispatch_allows_network_ingress(
            &wire::ConsensusMessageV2Payload::CommitCertificateResponse(discovery_response)
        ),
        "an authenticated discovery response produces reducer CommitQC ingress"
    );
    assert_eq!(
        executor
            .accept_certified_body_response(
                response,
                &fixture.context.roster[0].validator,
                &mut services,
            )
            .expect("transport-only response reaches the exact live fetch"),
        CompletionDisposition::Accepted
    );
    assert!(executor.pending_fetches.is_empty());
    assert!(executor.outstanding_requests.is_empty());
    assert_eq!(executor.status().effect_dispatch_queue.depth, 1);

    assert_eq!(
        executor
            .step(Instant::now(), &mut services)
            .expect("released capacity drains the retained producer"),
        EffectExecutorStep::Advanced { effects: 1 }
    );
    assert_eq!(executor.pending_signatures.len(), 1);
    assert!(executor.retained_effect_batch.is_none());
    assert!(!executor.status().fail_closed);
}

#[test]
fn retained_effect_batch_rejects_overtaking_and_oversize_before_partial_dispatch() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 2, 1 << 20, 2));
    consume_effect(timeout_sign(&fixture, 0), &mut executor, &mut services)
        .expect("fill signing capacity");
    consume_effect(timeout_sign(&fixture, 0), &mut executor, &mut services)
        .expect("retain a second durable Sign");
    assert_eq!(executor.status().effect_dispatch_queue.depth, 1);
    assert!(matches!(
        consume_effect(
            AdapterEffect::Broadcast(proposal(&fixture)),
            &mut executor,
            &mut services,
        ),
        Err(EffectExecutorError::Contract(reason))
            if reason.contains("overtook retained causal dispatch debt")
    ));
    assert!(services.broadcasts.is_empty());

    let (mut executor, mut services) = fixture.executor_and_services(EffectQueueConfig::default());
    let oversized = (0..=MAX_EFFECTS_PER_STEP)
        .map(|_| AdapterEffect::Broadcast(proposal(&fixture)))
        .collect::<Vec<_>>();
    assert!(matches!(
        executor.consume_effects(oversized, &mut services),
        Err(EffectExecutorError::Contract(reason)) if reason.contains("adapter bound")
    ));
    assert!(services.broadcasts.is_empty());
    assert!(executor.status().fail_closed);
}

#[test]
fn retained_effect_tail_is_fifo_and_refilters_after_durable_decision() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 4, 1 << 20, 4));
    consume_effect(timeout_sign(&fixture, 0), &mut executor, &mut services)
        .expect("fill signing capacity");
    services.effect_service_order.clear();
    let message = proposal(&fixture);
    executor
        .consume_effects(
            vec![
                AdapterEffect::Broadcast(message.clone()),
                timeout_sign(&fixture, 0),
                equivocation_effect(
                    fixture.context.roster[1].validator.clone(),
                    fixture.manifest.round,
                    EquivocationKind::Vote,
                ),
            ],
            &mut services,
        )
        .expect("dispatch prefix and retain exact causal suffix");
    assert_eq!(services.effect_service_order, vec!["broadcast"]);
    assert_eq!(executor.status().effect_dispatch_queue.depth, 2);
    let first = services.sign_tasks[0].clone();
    let signature = Signature::new(
        fixture.validator_keys[0].private_key(),
        &first.request.signature_preimage(),
    )
    .payload()
    .to_vec();
    executor
        .complete_consensus_signature(first.id(), signature, &mut services)
        .expect("release retained FIFO head");
    assert_eq!(
        executor
            .step(Instant::now(), &mut services)
            .expect("drain exact retained suffix"),
        EffectExecutorStep::Advanced { effects: 2 }
    );
    assert_eq!(
        services.effect_service_order,
        vec!["broadcast", "sign", "equivocation"]
    );

    let (mut executor, mut services) =
        fixture.executor_and_services(EffectQueueConfig::new(1, 4, 1 << 20, 4));
    consume_effect(timeout_sign(&fixture, 0), &mut executor, &mut services)
        .expect("fill signing capacity before Decision");
    let commit = fixture.qc(wire::GlobalPhase::Commit);
    let exact_commit = wire::ConsensusMessageV2::new(
        wire::ConsensusMessageV2Payload::QuorumCertificate(commit.clone()),
    );
    executor
        .consume_effects(
            vec![
                timeout_sign(&fixture, 0),
                AdapterEffect::Broadcast(proposal(&fixture)),
                AdapterEffect::Broadcast(exact_commit.clone()),
            ],
            &mut services,
        )
        .expect("retain pre-Decision suffix");
    assert_eq!(executor.status().effect_dispatch_queue.depth, 3);
    executor.runtime.decided_body = Some(durable_decision(&commit));
    assert_eq!(
        executor
            .step(Instant::now(), &mut services)
            .expect("Decision refilters retained suffix before retry"),
        EffectExecutorStep::Advanced { effects: 1 }
    );
    assert_eq!(services.broadcasts, vec![exact_commit]);
    assert_eq!(services.sign_tasks.len(), 1);
    assert!(executor.retained_effect_batch.is_none());
    assert!(!executor.status().fail_closed);
}

#[test]
fn retained_effect_tail_stops_at_next_blocked_producer_without_reordering() {
    let (fixture, mut executor, mut services) =
        fixture_parts(EffectQueueConfig::new(1, 4, 1 << 20, 4));
    consume_effect(timeout_sign(&fixture, 0), &mut executor, &mut services)
        .expect("fill signing capacity");
    services.effect_service_order.clear();

    executor
        .consume_effects(
            vec![
                timeout_sign(&fixture, 1),
                equivocation_effect(
                    fixture.context.roster[1].validator.clone(),
                    fixture.manifest.round,
                    EquivocationKind::Vote,
                ),
                timeout_sign(&fixture, 2),
            ],
            &mut services,
        )
        .expect("retain two producer occurrences and their ordered diagnostic");
    assert_eq!(executor.status().effect_dispatch_queue.depth, 3);
    assert!(services.effect_service_order.is_empty());

    let first = services.sign_tasks[0].clone();
    let signature = Signature::new(
        fixture.validator_keys[0].private_key(),
        &first.request.signature_preimage(),
    )
    .payload()
    .to_vec();
    executor
        .complete_consensus_signature(first.id(), signature, &mut services)
        .expect("release the first retained producer");
    assert_eq!(
        executor
            .step(Instant::now(), &mut services)
            .expect("drain through the synchronous prefix only"),
        EffectExecutorStep::Advanced { effects: 2 }
    );
    assert_eq!(services.effect_service_order, vec!["sign", "equivocation"]);
    assert_eq!(executor.status().effect_dispatch_queue.depth, 1);
    assert_eq!(executor.pending_signatures.len(), 1);

    let second = services.sign_tasks[1].clone();
    let signature = Signature::new(
        fixture.validator_keys[0].private_key(),
        &second.request.signature_preimage(),
    )
    .payload()
    .to_vec();
    executor
        .complete_consensus_signature(second.id(), signature, &mut services)
        .expect("release the next retained producer");
    assert_eq!(
        executor
            .step(Instant::now(), &mut services)
            .expect("drain the final producer without overtaking"),
        EffectExecutorStep::Advanced { effects: 1 }
    );
    assert_eq!(
        services.effect_service_order,
        vec!["sign", "equivocation", "sign"]
    );
    assert_eq!(executor.pending_signatures.len(), 1);
    assert!(executor.retained_effect_batch.is_none());
    assert!(!executor.status().fail_closed);
}

#[test]
fn pending_work_producer_inventory_is_exhaustive_and_source_linked() {
    let fixture = Fixture::new();
    let certificate = fixture.qc(wire::GlobalPhase::Commit);
    let cases = [
        (
            timeout_sign(&fixture, 0),
            Some(PendingWorkProducer::Sign),
            RestartEffectSource::DurableConsensusEvidence,
        ),
        (
            ordinary_fetch_effect(tag(0), fixture.manifest.clone()),
            Some(PendingWorkProducer::Fetch),
            RestartEffectSource::BodyReconstruction,
        ),
        (
            store_manifest_effect(tag(0), &fixture.manifest),
            Some(PendingWorkProducer::Store),
            RestartEffectSource::BodyReconstruction,
        ),
        (
            validate_manifest_effect(tag(0), &fixture.manifest),
            Some(PendingWorkProducer::Validate),
            RestartEffectSource::DurableBody,
        ),
        (
            apply_effect(tag(0), fixture.manifest.subject, certificate.clone()),
            Some(PendingWorkProducer::Apply),
            RestartEffectSource::DurableDecision,
        ),
        (
            AdapterEffect::Broadcast(proposal(&fixture)),
            None,
            RestartEffectSource::DurableConsensusEvidence,
        ),
        (
            enter_view_without_lock(tag(1), timeout_at_view(&fixture, 0)),
            None,
            RestartEffectSource::RecoveredView,
        ),
        (
            equivocation_effect(
                fixture.context.roster[1].validator.clone(),
                fixture.manifest.round,
                EquivocationKind::Vote,
            ),
            None,
            RestartEffectSource::DiagnosticOnly,
        ),
        (
            invalid_certified_body_effect(fixture.manifest.subject, certificate),
            None,
            RestartEffectSource::DiagnosticOnly,
        ),
    ];
    for (effect, expected_producer, expected_restart_source) in cases {
        assert_eq!(
            V2EffectExecutor::<FakeRuntime>::pending_work_producer(&effect),
            expected_producer
        );
        assert_eq!(
            V2EffectExecutor::<FakeRuntime>::restart_effect_source(&effect),
            expected_restart_source
        );
    }
}

#[test]
fn retained_locked_body_reenters_its_exact_origin_store_and_validation_pipeline() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let manifest = manifest_at_view(&fixture, 3);
    let current_tag = tag(3);
    let key = (manifest.round, manifest.subject);

    executor
        .reconcile_locked_body_for_recovery(
            current_tag,
            (manifest.round, manifest.subject),
            &mut services,
        )
        .expect("publish the exact protected proposal origin");
    executor
        .retain_locked_body_for_recovery(
            current_tag,
            manifest.round,
            manifest.subject,
            fixture.body.clone(),
            &mut services,
        )
        .expect("stage exact locked bytes under their proposal origin");
    assert_eq!(executor.ready_bodies[&key].manifest, manifest);
    assert!(services.fetch_tasks.is_empty());

    consume_effect(
        ordinary_fetch_effect(current_tag, manifest.clone()),
        &mut executor,
        &mut services,
    )
    .expect("authenticated proposal adopts the retained exact body");
    assert!(services.fetch_tasks.is_empty());
    assert_last_body_available(&executor, current_tag, &manifest);

    consume_effect(
        store_manifest_effect(current_tag, &manifest),
        &mut executor,
        &mut services,
    )
    .expect("current round requests durable storage");
    let store_id = services.store_tasks[0].id();
    execute_store_completion(
        &mut executor,
        &mut services,
        store_id,
        "current-round body store completes",
    );
    consume_effect(
        validate_manifest_effect(current_tag, &manifest),
        &mut executor,
        &mut services,
    )
    .expect("current round starts deterministic validation");
    let validation_id = services.validation_tasks[0].id();
    execute_validation_completion(
        &mut executor,
        &mut services,
        validation_id,
        "current-round validation completion is rebound to the follower",
    );

    assert!(matches!(
        executor.runtime.completions.last(),
        Some(RuntimeCompletion::ValidationSucceeded(
            tag,
            completion_round,
            completion_subject,
            receipt,
        )) if *tag == current_tag
            && *completion_round == manifest.round
            && *completion_subject == manifest.subject
            && receipt.durable().round() == manifest.round
    ));
    assert!(!executor.status().fail_closed);
}

#[test]
fn retained_locked_body_finishes_an_already_started_exact_origin_fetch() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let manifest = manifest_at_view(&fixture, 4);
    let current_tag = tag(4);

    executor
        .reconcile_locked_body_for_recovery(
            current_tag,
            (manifest.round, manifest.subject),
            &mut services,
        )
        .expect("publish the exact protected proposal origin");
    consume_effect(
        ordinary_fetch_effect(current_tag, manifest.clone()),
        &mut executor,
        &mut services,
    )
    .expect("start exact-origin reconstruction");
    let fetch_id = services.fetch_tasks[0].id();
    assert_eq!(executor.pending_fetches.len(), 1);

    executor
        .retain_locked_body_for_recovery(
            current_tag,
            manifest.round,
            manifest.subject,
            fixture.body.clone(),
            &mut services,
        )
        .expect("trusted locked bytes win the exact-origin acquisition race");

    assert!(services.cancelled_fetches.is_empty());
    assert_eq!(services.completed_reconstruction_fetches, vec![fetch_id]);
    assert!(executor.pending_fetches.is_empty());
    assert_eq!(executor.ready_bodies.len(), 1);
    assert_last_body_available(&executor, current_tag, &manifest);
    assert!(!executor.status().fail_closed);
}

#[test]
fn retained_locked_body_cannot_rebind_to_a_later_proposal_origin() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let original_manifest = manifest_at_view(&fixture, 3);
    let later_manifest = manifest_at_view(&fixture, 4);
    let later_tag = tag(4);

    executor
        .reconcile_locked_body_for_recovery(
            tag(3),
            (original_manifest.round, original_manifest.subject),
            &mut services,
        )
        .expect("publish the original protected proposal origin");
    executor
        .retain_locked_body_for_recovery(
            tag(3),
            original_manifest.round,
            original_manifest.subject,
            fixture.body.clone(),
            &mut services,
        )
        .expect("retain exact locked bytes at their immutable origin");
    consume_effect(
        ordinary_fetch_effect(later_tag, later_manifest.clone()),
        &mut executor,
        &mut services,
    )
    .expect("later proposal cannot adopt protected origin bytes");

    assert_eq!(services.fetch_tasks.len(), 1);
    assert!(
        !executor
            .ready_bodies
            .contains_key(&(later_manifest.round, later_manifest.subject))
    );
    assert!(executor.runtime.completions.is_empty());
    assert!(!executor.status().fail_closed);
}

#[test]
fn same_tag_higher_lock_retires_exact_origin_ownership_before_staging() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let consumer = EventTag::new(1, 3, Generation::new(80));
    let first_lock = (round(&fixture.context, 0), fixture.manifest.subject);
    executor
        .reconcile_locked_body_for_recovery(consumer, first_lock, &mut services)
        .expect("publish the initial exact lock rank");
    executor
        .retain_locked_body_for_recovery(
            consumer,
            first_lock.0,
            fixture.manifest.subject,
            fixture.body.clone(),
            &mut services,
        )
        .expect("stage the first lock under its exact proposal origin");
    let staged = manifest_at_view(&fixture, first_lock.0.view);
    consume_effect(
        ordinary_fetch_effect(consumer, staged.clone()),
        &mut executor,
        &mut services,
    )
    .expect("bind the staged cache to a queued reducer completion");
    assert_eq!(first_lock.0, staged.round);
    assert_eq!(executor.ready_bodies.len(), 1);
    assert_eq!(executor.body_pipeline_owners.len(), 1);
    assert_eq!(executor.runtime.completions.len(), 1);

    let (replacement_subject, replacement_body) = distinct_body(&fixture);
    let replacement = (round(&fixture.context, 1), replacement_subject);
    executor
        .reconcile_locked_body_for_recovery(consumer, replacement, &mut services)
        .expect("same-tag higher lock retires every active owner of the old subject");
    assert_eq!(executor.protected_lock, Some(replacement));
    assert!(executor.retained_locked_body.is_none());
    assert!(executor.ready_bodies.is_empty());
    assert!(executor.body_pipeline_owners.is_empty());
    assert!(executor.runtime.completions.is_empty());
    assert_eq!(executor.ready_body_bytes, 0);

    executor
        .retain_locked_body_for_recovery(
            consumer,
            replacement.0,
            replacement_subject,
            replacement_body,
            &mut services,
        )
        .expect("the replacement lock claims the released bounded cache");
    assert_eq!(executor.ready_bodies.len(), 1);
    assert_eq!(
        executor
            .retained_locked_body
            .as_ref()
            .map(|(subject, _)| *subject),
        Some(replacement_subject)
    );
    assert_executor_open(&executor, &services);
}

fn run_lock_retirement_matrix(case: LockRetirementCase) {
    let fixture = Fixture::new();
    let higher = matches!(case, LockRetirementCase::Higher);
    let consumer = EventTag::new(1, 3, Generation::new(if higher { 83 } else { 84 }));
    let (replacement_subject, _) = distinct_body(&fixture);
    let (staged, existing_lock, replacement_lock) = if higher {
        let first = (round(&fixture.context, 0), fixture.manifest.subject);
        (
            manifest_at_view(&fixture, first.0.view),
            Some(first),
            (round(&fixture.context, 1), replacement_subject),
        )
    } else {
        (
            manifest_at_view(&fixture, consumer.view()),
            None,
            (
                round(&fixture.context, consumer.view()),
                replacement_subject,
            ),
        )
    };

    for stage in [
        BodyPipelineStage::Fetch,
        BodyPipelineStage::Store,
        BodyPipelineStage::Validation,
    ] {
        let (mut executor, mut services) =
            fixture.executor_and_services(EffectQueueConfig::default());
        if let Some(existing_lock) = existing_lock {
            executor
                .reconcile_locked_body_for_recovery(consumer, existing_lock, &mut services)
                .expect(match stage {
                    BodyPipelineStage::Fetch => "publish fetch-stage lock",
                    BodyPipelineStage::Store => "publish store-stage lock",
                    BodyPipelineStage::Validation => "publish validation-stage lock",
                });
        }

        let work_id = match stage {
            BodyPipelineStage::Fetch => {
                consume_effect(
                    ordinary_fetch_effect(consumer, staged.clone()),
                    &mut executor,
                    &mut services,
                )
                .expect(if higher {
                    "start exact locked-origin fetch"
                } else {
                    "start unlocked candidate fetch"
                });
                services.fetch_tasks[0].id()
            }
            BodyPipelineStage::Store | BodyPipelineStage::Validation => {
                let store_id = if higher {
                    retain_fetch_and_start_store(
                        &fixture,
                        &mut executor,
                        &mut services,
                        consumer,
                        &staged,
                        "stage exact bytes",
                        "bind ready completion",
                        match stage {
                            BodyPipelineStage::Store => "start exact locked-origin store",
                            BodyPipelineStage::Validation => "start exact store",
                            BodyPipelineStage::Fetch => unreachable!(),
                        },
                    )
                } else {
                    executor
                        .admit_local_proposal(
                            consumer,
                            staged.clone(),
                            fixture.body.clone(),
                            &mut services,
                        )
                        .expect(match stage {
                            BodyPipelineStage::Store => "start unlocked local-proposal store",
                            BodyPipelineStage::Validation => {
                                "start unlocked local-proposal pipeline"
                            }
                            BodyPipelineStage::Fetch => unreachable!(),
                        });
                    services.store_tasks[0].id()
                };
                if matches!(stage, BodyPipelineStage::Store) {
                    if higher {
                        assert_ne!(executor.pending_store_bytes, 0);
                    }
                    store_id
                } else {
                    execute_store_completion(
                        &mut executor,
                        &mut services,
                        store_id,
                        if higher {
                            "complete exact store"
                        } else {
                            "advance unlocked candidate to validation"
                        },
                    );
                    if higher {
                        executor.runtime.completions.clear();
                        consume_effect(
                            validate_manifest_effect(consumer, &staged),
                            &mut executor,
                            &mut services,
                        )
                        .expect("start exact locked-origin validation");
                    }
                    services.validation_tasks[0].id()
                }
            }
        };
        executor
            .reconcile_locked_body_for_recovery(consumer, replacement_lock, &mut services)
            .expect(match (higher, stage) {
                (true, BodyPipelineStage::Fetch) => {
                    "higher lock retires superseded fetch ownership"
                }
                (true, BodyPipelineStage::Store) => {
                    "higher lock retires superseded store ownership"
                }
                (true, BodyPipelineStage::Validation) => {
                    "higher lock retires superseded validation ownership"
                }
                (false, BodyPipelineStage::Fetch) => {
                    "first different lock retires the unlocked fetch"
                }
                (false, BodyPipelineStage::Store) => {
                    "first different lock retires the unlocked store"
                }
                (false, BodyPipelineStage::Validation) => {
                    "first different lock retires the unlocked validation"
                }
            });
        assert!(executor.body_pipeline_owners.is_empty());
        match stage {
            BodyPipelineStage::Fetch => {
                assert!(executor.pending_fetches.is_empty());
                assert_eq!(services.cancelled_fetches, vec![work_id]);
                if !higher {
                    assert_eq!(services.retired_outbound_subjects, vec![staged.subject]);
                }
            }
            BodyPipelineStage::Store => {
                assert!(executor.pending_stores.is_empty());
                assert_eq!(executor.pending_store_bytes, 0);
                assert_eq!(services.cancelled_stores, vec![work_id]);
            }
            BodyPipelineStage::Validation => {
                assert!(executor.pending_validations.is_empty());
                assert_eq!(services.cancelled_validations, vec![work_id]);
            }
        }
    }
}

#[test]
fn same_tag_higher_lock_retires_fetch_store_and_validation_owners() {
    run_lock_retirement_matrix(LockRetirementCase::Higher);
}

#[test]
fn first_lock_retires_unlocked_fetch_store_and_validation_owners() {
    run_lock_retirement_matrix(LockRetirementCase::First);
}

#[test]
fn higher_lock_retires_queued_store_validation_and_local_proposal_completions() {
    let fixture = Fixture::new();
    let consumer = EventTag::new(1, 3, Generation::new(85));
    let staged = manifest_at_view(&fixture, consumer.view() - 1);
    let (replacement_subject, _) = distinct_body(&fixture);
    let first_lock = (
        round(&fixture.context, consumer.view()),
        replacement_subject,
    );

    {
        let (mut executor, mut services) =
            fixture.executor_and_services(EffectQueueConfig::default());
        executor
            .reconcile_locked_body_for_recovery(
                consumer,
                (staged.round, staged.subject),
                &mut services,
            )
            .expect("publish the earlier exact lock");
        let store_id = retain_fetch_and_start_store(
            &fixture,
            &mut executor,
            &mut services,
            consumer,
            &staged,
            "stage earlier exact-origin reducer bytes",
            "bind unlocked BodyAvailable completion",
            "start unlocked reducer store",
        );
        execute_store_completion(
            &mut executor,
            &mut services,
            store_id,
            "queue BodyStored before lock installation",
        );
        assert!(matches!(
            executor.runtime.completions.as_slice(),
            [RuntimeCompletion::BodyStored(tag, round, subject, _)]
                if *tag == consumer && *round == staged.round && *subject == staged.subject
        ));

        executor
            .reconcile_locked_body_for_recovery(consumer, first_lock, &mut services)
            .expect("first lock retires queued BodyStored");
        assert!(executor.runtime.completions.is_empty());
        assert!(executor.body_pipeline_owners.is_empty());
    }

    {
        let (mut executor, mut services) =
            fixture.executor_and_services(EffectQueueConfig::default());
        executor
            .admit_local_proposal(
                consumer,
                staged.clone(),
                fixture.body.clone(),
                &mut services,
            )
            .expect("start unlocked local proposal");
        let store_id = services.store_tasks[0].id();
        execute_store_completion(
            &mut executor,
            &mut services,
            store_id,
            "advance local proposal to validation",
        );
        let validation_id = services.validation_tasks[0].id();
        execute_validation_completion(
            &mut executor,
            &mut services,
            validation_id,
            "queue LocalProposalReady before lock installation",
        );
        assert!(matches!(
            executor.runtime.completions.as_slice(),
            [RuntimeCompletion::LocalProposal(tag, manifest, ..)]
                if *tag == consumer && manifest == &staged
        ));

        executor
            .reconcile_locked_body_for_recovery(consumer, first_lock, &mut services)
            .expect("first lock retires queued LocalProposalReady");
        assert!(executor.runtime.completions.is_empty());
        assert!(executor.body_pipeline_owners.is_empty());
    }

    {
        let (mut executor, mut services) =
            fixture.executor_and_services(EffectQueueConfig::default());
        executor
            .reconcile_locked_body_for_recovery(
                consumer,
                (staged.round, staged.subject),
                &mut services,
            )
            .expect("publish the earlier exact lock");
        let store_id = retain_fetch_and_start_store(
            &fixture,
            &mut executor,
            &mut services,
            consumer,
            &staged,
            "stage earlier exact-origin bytes for validation",
            "bind unlocked completion",
            "start reducer store",
        );
        execute_store_completion(
            &mut executor,
            &mut services,
            store_id,
            "record durable reducer body",
        );
        executor.runtime.completions.clear();
        consume_effect(
            validate_manifest_effect(consumer, &staged),
            &mut executor,
            &mut services,
        )
        .expect("start reducer validation");
        let validation_id = services.validation_tasks[0].id();
        execute_validation_completion(
            &mut executor,
            &mut services,
            validation_id,
            "queue ValidationSucceeded before lock installation",
        );
        assert_only_validation_succeeded(&executor, consumer, staged.round, staged.subject);

        executor
            .reconcile_locked_body_for_recovery(consumer, first_lock, &mut services)
            .expect("first lock retires queued ValidationSucceeded");
        assert!(executor.runtime.completions.is_empty());
        assert!(executor.body_pipeline_owners.is_empty());
    }
}

#[test]
fn lock_reconciliation_rejects_same_round_conflict_and_late_lower_lock() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let consumer = EventTag::new(1, 3, Generation::new(81));
    let first = (round(&fixture.context, 0), fixture.manifest.subject);
    let (replacement_subject, _) = distinct_body(&fixture);
    executor
        .reconcile_locked_body_for_recovery(consumer, first, &mut services)
        .expect("publish initial lock");

    assert!(matches!(
        executor.reconcile_locked_body_for_recovery(
            consumer,
            (first.0, replacement_subject),
            &mut services,
        ),
        Err(EffectExecutorError::Contract(reason))
            if reason.contains("strictly increase PrepareQC round")
    ));
    assert_eq!(executor.protected_lock, Some(first));
    assert!(!executor.output_guard.restart_required());
    assert!(services.closed.is_empty());

    let higher = (round(&fixture.context, 1), replacement_subject);
    executor
        .reconcile_locked_body_for_recovery(consumer, higher, &mut services)
        .expect("publish strictly higher lock");
    assert!(matches!(
        executor.reconcile_locked_body_for_recovery(consumer, first, &mut services),
        Err(EffectExecutorError::Contract(reason))
            if reason.contains("strictly increase PrepareQC round")
    ));
    assert_eq!(executor.protected_lock, Some(higher));
    assert!(!executor.output_guard.restart_required());
    assert!(services.closed.is_empty());
}

#[test]
fn higher_round_same_subject_retires_old_origin_pipeline_with_same_tag() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let consumer = EventTag::new(1, 3, Generation::new(82));
    let body_len = u64::try_from(fixture.body.len()).expect("body length");
    let first = (round(&fixture.context, 0), fixture.manifest.subject);
    executor
        .reconcile_locked_body_for_recovery(consumer, first, &mut services)
        .expect("publish initial same-subject lock");
    executor
        .retain_locked_body_for_recovery(
            consumer,
            first.0,
            fixture.manifest.subject,
            fixture.body.clone(),
            &mut services,
        )
        .expect("retain and stage initial bytes");
    let staged = manifest_at_view(&fixture, first.0.view);
    consume_effect(
        ordinary_fetch_effect(consumer, staged.clone()),
        &mut executor,
        &mut services,
    )
    .expect("queue the old round-bound completion");
    assert_eq!(executor.ready_body_bytes, body_len * 2);

    let higher = (round(&fixture.context, 1), fixture.manifest.subject);
    executor
        .reconcile_locked_body_for_recovery(consumer, higher, &mut services)
        .expect("higher same-subject lock retires old proposal-origin ownership");
    assert_eq!(executor.protected_lock, Some(higher));
    assert!(executor.ready_bodies.is_empty());
    assert!(executor.body_pipeline_owners.is_empty());
    assert!(executor.runtime.completions.is_empty());
    assert!(executor.retained_locked_body.is_some());
    assert_eq!(executor.ready_body_bytes, body_len);

    executor
        .retain_locked_body_for_recovery(
            consumer,
            higher.0,
            fixture.manifest.subject,
            fixture.body.clone(),
            &mut services,
        )
        .expect("stage the higher certified proposal origin");
    executor
        .reconcile_locked_body_for_recovery(consumer, higher, &mut services)
        .expect("exact lock reconciliation is idempotent");
    executor
        .retain_locked_body_for_recovery(
            consumer,
            higher.0,
            fixture.manifest.subject,
            fixture.body.clone(),
            &mut services,
        )
        .expect("exact cache restaging is idempotent");
    assert_eq!(executor.ready_bodies.len(), 1);
    assert_eq!(executor.ready_body_bytes, body_len * 2);
    assert!(!executor.status().fail_closed);

    // Exact lock repetition used to return before global byte accounting
    // was checked. Exercise the direct lock-recovery entrypoint with both
    // low and inflated counters: neither corruption may hide behind the
    // idempotent lock fast path or mutate an exact owner.
    for corruption in ["low", "high"] {
        let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
        let consumer = EventTag::new(1, 3, Generation::new(82));
        let exact_lock = (round(&fixture.context, 0), fixture.manifest.subject);
        executor
            .reconcile_locked_body_for_recovery(consumer, exact_lock, &mut services)
            .expect("publish the exact lock before staging bytes");
        executor
            .retain_locked_body_for_recovery(
                consumer,
                exact_lock.0,
                fixture.manifest.subject,
                fixture.body.clone(),
                &mut services,
            )
            .expect("stage one exact retained owner");
        executor.ready_body_bytes = match corruption {
            "low" => 0,
            "high" => executor
                .ready_body_bytes
                .checked_add(1)
                .expect("small test counter"),
            _ => unreachable!("the test enumerates low and high corruption"),
        };
        let before = executor.body_ownership_projection();

        assert!(matches!(
            executor.reconcile_locked_body_for_recovery(
                consumer,
                exact_lock,
                &mut services,
            ),
            Err(EffectExecutorError::Contract(reason))
                if reason.contains("body byte accounting")
        ));
        assert_eq!(executor.body_ownership_projection(), before);
        assert_eq!(executor.protected_lock, Some(exact_lock));
        assert!(services.cancelled_fetches.is_empty());
        assert!(services.cancelled_stores.is_empty());
        assert!(services.cancelled_validations.is_empty());
    }
}

#[test]
fn retained_locked_body_survives_same_lock_view_churn_before_fetch_adopts_it() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let protected = (fixture.manifest.round, fixture.manifest.subject);
    let body_len = u64::try_from(fixture.body.len()).expect("body length");

    let initial_tag = EventTag::new(1, 0, Generation::new(40));
    executor
        .reconcile_locked_body_for_recovery(initial_tag, protected, &mut services)
        .expect("publish the exact protected origin");
    executor
        .retain_locked_body_for_recovery(
            initial_tag,
            protected.0,
            fixture.manifest.subject,
            fixture.body.clone(),
            &mut services,
        )
        .expect("stage one view-independent locked-body cache");
    assert_eq!(executor.ready_body_bytes, body_len * 2);
    assert!(executor.body_pipeline_owners.is_empty());

    enter_view_ok(
        &mut executor,
        &mut services,
        EventTag::new(1, 1, Generation::new(41)),
        timeout_at_view(&fixture, 0),
        Some(protected),
        "an omitted TC high preserves the effective local lock cache",
    );
    assert_eq!(executor.ready_body_bytes, body_len * 2);
    assert!(executor.retained_locked_body.is_some());
    assert_eq!(executor.ready_bodies.len(), 1);

    consume_effect(
        ordinary_fetch_effect(
            EventTag::new(1, 1, Generation::new(41)),
            fixture.manifest.clone(),
        ),
        &mut executor,
        &mut services,
    )
    .expect("the new view adopts staged bytes without starting network work");
    assert!(services.fetch_tasks.is_empty());
    assert_only_body_available(
        &executor,
        EventTag::new(1, 1, Generation::new(41)),
        &fixture.manifest,
    );

    enter_view_ok(
        &mut executor,
        &mut services,
        EventTag::new(1, 2, Generation::new(42)),
        timeout_at_view(&fixture, 1),
        Some(protected),
        "the queued completion rebinds on repeated same-lock churn",
    );
    assert_only_body_available(
        &executor,
        EventTag::new(1, 2, Generation::new(42)),
        &fixture.manifest,
    );
    assert_eq!(executor.ready_body_bytes, body_len * 2);
    assert!(executor.retained_locked_body.is_some());
}

#[test]
fn higher_different_lock_releases_retained_cache_before_replacement_staging() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let original = (fixture.manifest.round, fixture.manifest.subject);
    let original_tag = EventTag::new(1, 0, Generation::new(50));
    executor
        .reconcile_locked_body_for_recovery(original_tag, original, &mut services)
        .expect("publish the original exact lock");
    executor
        .retain_locked_body_for_recovery(
            original_tag,
            original.0,
            fixture.manifest.subject,
            fixture.body.clone(),
            &mut services,
        )
        .expect("retain the original lock cache");

    let replacement_header = BlockHeader::new(
        NonZeroU64::new(1).expect("height"),
        None,
        None,
        None,
        2_000,
        0,
    );
    let replacement_signature = SignatureOf::try_from_hash(
        fixture.validator_keys[0].private_key(),
        replacement_header.hash(),
    )
    .expect("replacement block signature");
    let replacement_block = SignedBlock::presigned(
        BlockSignature::new(0, replacement_signature),
        replacement_header,
        Vec::new(),
    );
    let replacement_body = replacement_block
        .encode_wire()
        .expect("replacement canonical body");
    let replacement_subject = wire::BlockSubject {
        parent_block_hash: None,
        block_hash: replacement_block.hash(),
        payload_hash: Hash::new(&replacement_body),
    };
    let replacement_round = round(&fixture.context, 1);
    let mut replacement = fixture.qc(wire::GlobalPhase::Prepare);
    replacement.round = replacement_round;
    replacement.proposal_round = replacement_round;
    replacement.subject = replacement_subject;
    let timeout = timeout_with_high_prepare(&fixture, 1, replacement);
    enter_view_ok(
        &mut executor,
        &mut services,
        EventTag::new(1, 2, Generation::new(52)),
        timeout,
        Some((replacement_round, replacement_subject)),
        "the higher different lock retires the old subject cache",
    );
    assert!(executor.retained_locked_body.is_none());
    assert!(executor.ready_bodies.is_empty());
    assert_eq!(executor.ready_body_bytes, 0);

    executor
        .retain_locked_body_for_recovery(
            EventTag::new(1, 2, Generation::new(52)),
            replacement_round,
            replacement_subject,
            replacement_body.clone(),
            &mut services,
        )
        .expect("replacement lock can claim all released cache capacity");
    assert_eq!(
        executor
            .retained_locked_body
            .as_ref()
            .map(|(subject, _)| *subject),
        Some(replacement_subject)
    );
    assert_eq!(
        executor.ready_body_bytes,
        u64::try_from(replacement_body.len()).expect("replacement body length") * 2
    );
}

#[test]
fn synthetic_higher_round_same_subject_retires_origin_bound_stages_before_raw_cache_reuse() {
    let (fixture, mut executor, mut services) = fixture_parts(EffectQueueConfig::default());
    let body_len = u64::try_from(fixture.body.len()).expect("body length");
    let original_tag = EventTag::new(1, 0, Generation::new(70));

    let original = (fixture.manifest.round, fixture.manifest.subject);
    executor
        .reconcile_locked_body_for_recovery(original_tag, original, &mut services)
        .expect("publish the original exact lock");
    executor
        .retain_locked_body_for_recovery(
            original_tag,
            original.0,
            fixture.manifest.subject,
            fixture.body.clone(),
            &mut services,
        )
        .expect("retain and stage the exact-origin locked body");
    consume_effect(
        ordinary_fetch_effect(original_tag, fixture.manifest.clone()),
        &mut executor,
        &mut services,
    )
    .expect("queue the original-round BodyAvailable completion");
    assert_eq!(executor.ready_body_bytes, body_len * 2);
    assert_eq!(executor.runtime.completions.len(), 1);

    let replacement_manifest = manifest_at_view(&fixture, 1);
    let mut replacement = fixture.qc(wire::GlobalPhase::Prepare);
    replacement.round = replacement_manifest.round;
    replacement.proposal_round = replacement_manifest.round;
    replacement.subject = replacement_manifest.subject;
    let timeout = timeout_with_high_prepare(&fixture, 1, replacement.clone());
    let replacement_tag = EventTag::new(1, 2, Generation::new(72));
    enter_view_ok(
        &mut executor,
        &mut services,
        replacement_tag,
        timeout,
        Some((replacement.round, replacement.subject)),
        "the higher round retires only the old round-bound stage",
    );

    assert!(executor.ready_bodies.is_empty());
    assert!(executor.runtime.completions.is_empty());
    assert!(executor.body_pipeline_owners.is_empty());
    assert!(executor.retained_locked_body.is_some());
    assert_eq!(executor.ready_body_bytes, body_len);

    let sources = certified_sources(&fixture, &replacement);
    consume_effect(
        fetch_body_effect(
            replacement_tag,
            replacement.round,
            replacement.subject,
            Some(replacement_manifest.clone()),
            sources,
            Some(replacement),
        ),
        &mut executor,
        &mut services,
    )
    .expect("the new round remints its stage from the subject cache");
    assert_eq!(executor.ready_body_bytes, body_len * 2);
    assert_only_body_available(&executor, replacement_tag, &replacement_manifest);
    assert!(services.fetch_tasks.is_empty());
}
