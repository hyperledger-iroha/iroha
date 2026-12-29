#[test]
fn prelock_current_commit_is_readmitted_with_priority_neutral_service_identity() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);

    let locked_subject = subject(0xBE);
    let locked_execution_commitment = execution_commitment(0xBE);
    let wire_round = wire::ConsensusRound {
        context_id: adapter.wire_context.id(),
        height: adapter.wire_context.height,
        view: 0,
    };
    let remote_commit =
        wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::Vote(wire::Vote {
            round: wire_round,
            proposal_round: wire_round,
            phase: wire::GlobalPhase::Commit,
            subject: locked_subject,
            execution_commitment: locked_execution_commitment,
            signer: 1,
            signature: vec![0xBE],
        }));
    let authenticated = AuthenticatedConsensusMessage::for_test(remote_commit.clone());
    assert!(!adapter.authenticated_ingress_is_progress(&authenticated));
    let generation = adapter.current_tag().generation();
    let serviced_before = adapter.serviced_candidate_count_for_test();

    let premature = adapter
        .receive_authenticated(authenticated)
        .expect("deliver the current Commit before its Prepare lock is durable");
    assert_eq!(
        premature.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::IrrelevantView)
    );
    let key = IngressSemanticKey::Vote {
        round: wire_round,
        phase: wire::GlobalPhase::Commit,
        signer: 1,
    };
    let delivered = adapter
        .ingress_deliveries
        .get(&key)
        .expect("the pre-lock reducer delivery is recorded");
    assert_eq!(delivered.generation, generation);
    assert!(!delivered.locked_commit_progress);
    assert_eq!(
        adapter.serviced_candidate_count_for_test(),
        serviced_before,
        "authenticated policy discards cannot allocate candidate markers"
    );
    assert!(adapter.durable_serviced_candidates.is_empty());
    let wire::ConsensusMessageV2Payload::Vote(normal_vote) = &remote_commit.payload else {
        unreachable!("fixture is a Commit vote")
    };
    let normal_vote = adapter
        .registry
        .vote_to_core(normal_vote, &adapter.wire_context)
        .expect("project the marker-free pre-lock occurrence");
    let normal_candidate = adapter
        .serviced_candidate(
            &reducer::Event::VoteReceived {
                tag: adapter.current_tag(),
                vote: normal_vote,
            },
            DeferredPriority::Normal,
            None,
            None,
        )
        .expect("pre-lock occurrence still has an exact rank identity")
        .0;
    adapter.ingress_deliveries.remove(&key);
    adapter.ingress_equivocations.remove(&key);
    let marker_count = adapter.serviced_candidate_count_for_test();
    assert_eq!(
        adapter
            .receive_authenticated(AuthenticatedConsensusMessage::for_test(
                remote_commit.clone(),
            ))
            .expect("marker-free policy discard remains reducer-idempotent")
            .disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::IrrelevantView)
    );
    assert_eq!(
        adapter.serviced_candidate_count_for_test(),
        marker_count,
        "same-class policy replay cannot consume a tombstone"
    );

    let prepare = wire::QuorumCertificate {
        round: wire_round,
        proposal_round: wire_round,
        phase: wire::GlobalPhase::Prepare,
        subject: locked_subject,
        execution_commitment: locked_execution_commitment,
        signers: vec![0, 1, 2],
        aggregate_signature: vec![0xAE; 96],
    };
    let observed = adapter
        .receive_authenticated(AuthenticatedConsensusMessage::for_test(
            wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::QuorumCertificate(
                prepare,
            )),
        ))
        .expect("observe the current PrepareQC");
    assert!(observed.effects().iter().any(|effect| matches!(
        effect,
        AdapterEffect::FetchBody {
            round,
            subject,
            certificate: Some(certificate),
            ..
        } if *round == wire_round
            && *subject == locked_subject
            && certificate.phase == wire::GlobalPhase::Prepare
    )));

    let manifest = wire::PayloadManifest::derive(
        &adapter.wire_context,
        wire_round,
        locked_subject,
        5,
        &[b"chunk".to_vec()],
    )
    .expect("derive the certified body manifest");
    let (durable, _) = validated_receipts_for_manifest(&adapter.wire_context, &manifest);
    let validated = ValidatedBodyReceipt::for_test_with_commitment(
        durable.clone(),
        locked_execution_commitment,
    );
    assert!(matches!(
        adapter
            .body_available(adapter.current_tag(), manifest.clone())
            .expect("make the certified body available")
            .effects(),
        [AdapterEffect::StoreBody { .. }]
    ));
    assert!(matches!(
        adapter
            .body_stored(adapter.current_tag(), wire_round, locked_subject, &durable,)
            .expect("acknowledge durable body storage")
            .effects(),
        [AdapterEffect::ValidateBody { .. }]
    ));
    let locked = adapter
        .validation_succeeded(
            adapter.current_tag(),
            wire_round,
            locked_subject,
            &validated,
        )
        .expect("persist the exact current LockAndCommit record");
    let commit_sign_tag = locked
        .effects()
        .iter()
        .find_map(|effect| match effect {
            AdapterEffect::Sign {
                tag,
                request: SignRequest::Vote(vote),
            } if vote.round == wire_round
                && vote.phase == wire::GlobalPhase::Commit
                && vote.subject == locked_subject =>
            {
                Some(*tag)
            }
            _ => None,
        })
        .expect("durable lock acknowledgement authorizes the local Commit signature");
    assert_eq!(adapter.current_tag().generation(), generation);
    assert!(
        adapter.authenticated_ingress_is_progress(&AuthenticatedConsensusMessage::for_test(
            remote_commit.clone(),
        ))
    );

    let readmitted = adapter
        .receive_authenticated(AuthenticatedConsensusMessage::for_test(
            remote_commit.clone(),
        ))
        .expect("re-admit the exact vote in the new lock consumer epoch");
    assert_eq!(
        readmitted.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    assert_eq!(adapter.deferred_progress_inputs.len(), 1);
    assert!(adapter.deferred_progress_inputs[0].protected_progress);
    let progress_input = &adapter.deferred_progress_inputs[0];
    let progress_candidate = adapter
        .serviced_candidate(
            &progress_input.event,
            progress_input.priority,
            progress_input.completion_evidence.as_ref(),
            progress_input.authenticated_wire_identity.as_deref(),
        )
        .expect("exact-lock Commit has a route-neutral service identity")
        .0;
    assert_eq!(
        progress_candidate.class(),
        ROUTE_NEUTRAL_SERVICED_CANDIDATE_CLASS
    );
    assert_eq!(
        normal_candidate, progress_candidate,
        "the same authenticated Commit occurrence must coalesce across Normal/Progress routing"
    );
    let delivered = adapter
        .ingress_deliveries
        .get(&key)
        .expect("the exact-lock consumer owns the re-admitted vote");
    assert_eq!(delivered.generation, generation);
    assert!(delivered.locked_commit_progress);
    assert_eq!(
        adapter
            .receive_authenticated(AuthenticatedConsensusMessage::for_test(
                remote_commit.clone(),
            ))
            .expect("coalesce behind exact deferred ownership")
            .disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Duplicate)
    );

    adapter
        .signature_completed(commit_sign_tag, vec![0xBF])
        .expect("self-admit the local Commit");
    assert_eq!(adapter.deferred_progress_inputs.len(), 1);
    adapter
        .drain_deferred()
        .expect("give the deferred remote owner its serialized runtime turn");
    assert!(adapter.deferred_progress_inputs.is_empty());
    assert!(
        adapter.serviced_candidates.contains_key(&normal_candidate),
        "the priority-neutral applied Commit remains coalesced for this process generation"
    );
    assert!(adapter.durable_serviced_candidates.is_empty());
    assert!(
        adapter
            .status()
            .expect("post-lock status")
            .liveness
            .commit_quorums
            .iter()
            .any(|quorum| quorum.round == wire_round
                && quorum.subject == locked_subject
                && quorum.execution_commitment == locked_execution_commitment
                && quorum.signer_count == 2)
    );
    adapter.ingress_deliveries.remove(&key);
    adapter.ingress_equivocations.remove(&key);
    let marker_count = adapter.serviced_candidate_count_for_test();
    assert_eq!(
        adapter
            .receive_authenticated(AuthenticatedConsensusMessage::for_test(remote_commit))
            .expect("monotone Commit-vote state suppresses replay after ingress reset")
            .disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Duplicate)
    );
    assert_eq!(adapter.serviced_candidate_count_for_test(), marker_count);
}

#[test]
fn deferred_zero_ordinal_is_exact_single_use_and_never_reminted() {
    let source = DeferredAdmissionOrdinalSource::new(0);
    let tag = reducer::EventTag::new(1, 0, reducer::Generation::new(1));
    let first =
        DeferredServiceEvidence::completion_for_test(&source, tag, 1, DeferredPriority::Completion);
    let second =
        DeferredServiceEvidence::completion_for_test(&source, tag, 1, DeferredPriority::Completion);

    assert_eq!(first.admission_ordinal, 0);
    assert_eq!(second.admission_ordinal, 1);
    assert!(first.validate_exact());
    assert!(first.belongs_to(&source));
    assert!(first.claim_adapter_service_for_test());
    assert!(!first.claim_adapter_service_for_test());
    assert!(first.claim_runtime_handoff_once());
    assert!(!first.claim_runtime_handoff_once());
    assert!(first.service_handoff_is_complete());
    assert!(second.claim_adapter_service_for_test());
    assert!(second.claim_runtime_handoff_once());
}

#[test]
fn deferred_projection_distinguishes_authenticated_proposal_origins() {
    let context_id = reducer::ContextId::repeat(0xA1);
    let finality_round = reducer::Round::new(7, 4);
    let origin_a = reducer::Round::new(7, 1);
    let origin_b = reducer::Round::new(7, 2);
    let subject = reducer::Subject::repeat(0xA2);
    let signer = reducer::ValidatorId::repeat(0xA3);
    let tag = reducer::EventTag::new(7, 4, reducer::Generation::new(1));
    let signature = reducer::OpaqueSignature::new(vec![0xA4]);
    let project = |event: reducer::Event| {
        let mut projection = Vec::new();
        append_deferred_projection_event(&mut projection, &event);
        projection
    };

    let signed_vote = |proposal_round| {
        reducer::SignedVote::new(
            reducer::Vote::new_with_proposal_round(
                context_id,
                finality_round,
                proposal_round,
                reducer::Phase::Commit,
                subject,
                signer,
            ),
            signature.clone(),
        )
    };
    assert_ne!(
        project(reducer::Event::VoteReceived {
            tag,
            vote: signed_vote(origin_a),
        }),
        project(reducer::Event::VoteReceived {
            tag,
            vote: signed_vote(origin_b),
        })
    );

    let certificate = |proposal_round| {
        reducer::QuorumCertificate::new(
            reducer::CertificateRef::new_with_proposal_round(
                context_id,
                finality_round,
                proposal_round,
                reducer::Phase::Commit,
                subject,
            ),
            vec![reducer::SignatureShare::new(signer, signature.clone())],
        )
    };
    assert_ne!(
        project(reducer::Event::QuorumCertificateReceived {
            tag,
            certificate: certificate(origin_a),
        }),
        project(reducer::Event::QuorumCertificateReceived {
            tag,
            certificate: certificate(origin_b),
        })
    );

    let proposal = |proposal_round| {
        reducer::SignedProposal::new(
            reducer::Proposal::new(
                context_id,
                reducer::Round::new(7, 0),
                signer,
                reducer::PayloadManifest::new(
                    subject,
                    reducer::Digest::repeat(0xA5),
                    reducer::Digest::repeat(0xA6),
                    1,
                    1,
                ),
                reducer::ProposalJustification::ParentCommit(Some(
                    reducer::CertificateRef::new_with_proposal_round(
                        context_id,
                        finality_round,
                        proposal_round,
                        reducer::Phase::Commit,
                        subject,
                    ),
                )),
            ),
            signature.clone(),
        )
    };
    assert_ne!(
        project(reducer::Event::ProposalReceived {
            tag,
            proposal: proposal(origin_a),
        }),
        project(reducer::Event::ProposalReceived {
            tag,
            proposal: proposal(origin_b),
        })
    );
}

#[test]
fn deferred_ordinal_exhaustion_fails_adapter_closed_before_wrap() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    adapter.deferred_admission_ordinals = DeferredAdmissionOrdinalSource::new(u128::MAX - 1);
    let context = adapter.wire_context.clone();
    let proposer = context.leader(0);
    let first = proposal_payload(&context, proposer, subject(0xD1));
    let second = proposal_payload(&context, proposer, subject(0xD2));
    let tag = adapter.current_tag();

    adapter
        .defer_body_available_for_test(tag, &first.manifest)
        .expect("last safely advanceable ordinal is admitted");
    assert_eq!(
        adapter
            .deferred_completions
            .front()
            .expect("first owner remains queued")
            .admission_ordinal,
        u128::MAX - 1
    );
    assert!(matches!(
        adapter.defer_body_available_for_test(tag, &second.manifest),
        Err(AdapterError::DeferredAdmissionOrdinalExhausted)
    ));
    assert!(adapter.fail_closed);
    assert_eq!(adapter.deferred_completions.len(), 1);
    assert_eq!(
        adapter.deferred_admission_ordinals.next_for_test(),
        u128::MAX,
        "exhaustion cannot wrap the actor source to a stale ordinal"
    );
}

#[test]
fn deferred_actor_source_never_aliases_across_adapter_instances() {
    let first_directory = TempDir::new().expect("first temporary directory");
    let second_directory = TempDir::new().expect("second temporary directory");
    let source = DeferredAdmissionOrdinalSource::new(0);
    let open = |directory: &TempDir, source: DeferredAdmissionOrdinalSource| {
        SumeragiV2Adapter::open_with_aggregator(
            directory.path().join("shared-ordinal-safety.wal"),
            verified_genesis(context()),
            Some(0),
            reducer::Generation::new(1),
            [0xD3; 32],
            fingerprints(),
            Box::new(TestAggregator),
            source,
        )
    };
    let (mut first, first_startup) =
        open(&first_directory, source.clone()).expect("open first adapter instance");
    let (mut second, second_startup) =
        open(&second_directory, source.clone()).expect("open second adapter instance");
    assert!(first_startup.is_empty());
    assert!(second_startup.is_empty());
    let first_context = first.wire_context.clone();
    let second_context = second.wire_context.clone();
    let first_proposal = proposal_payload(&first_context, first_context.leader(0), subject(0xD4));
    let second_proposal =
        proposal_payload(&second_context, second_context.leader(0), subject(0xD5));
    let first_tag = first.current_tag();
    let second_tag = second.current_tag();
    first
        .defer_body_available_for_test(first_tag, &first_proposal.manifest)
        .expect("first adapter instance admits owner zero");
    second
        .defer_body_available_for_test(second_tag, &second_proposal.manifest)
        .expect("second adapter instance advances the same actor source");

    let first_owner = first
        .pop_deferred_next()
        .expect("first adapter instance rank remains valid")
        .expect("first adapter instance returns exact owner")
        .evidence;
    let second_owner = second
        .pop_deferred_next()
        .expect("second adapter instance rank remains valid")
        .expect("second adapter instance returns exact owner")
        .evidence;
    assert_eq!(first_owner.admission_ordinal, 0);
    assert_eq!(second_owner.admission_ordinal, 1);
    assert_ne!(
        first_owner.admission_ordinal,
        second_owner.admission_ordinal
    );
    assert!(first_owner.belongs_to(&source));
    assert!(second_owner.belongs_to(&source));
    assert!(first_owner.validate_exact());
    assert!(second_owner.validate_exact());
}

#[test]
fn deferred_occurrence_capability_binds_direct_authenticated_provenance() {
    let directory = TempDir::new().expect("temporary occurrence-capability directory");
    let mut adapter = open_test_adapter(&directory);
    let context = adapter.wire_context.clone();
    let proposal = proposal_payload(&context, context.leader(0), subject(0xD9));
    let tag = adapter.current_tag();
    adapter
        .defer_authenticated_proposal_for_test(tag, &proposal)
        .expect("stage one authenticated Busy occurrence");
    let ordinals = adapter
        .all_deferred_admission_ordinals()
        .into_iter()
        .collect::<Vec<_>>();
    let [ordinal] = ordinals.as_slice() else {
        panic!("one exact Busy occurrence is retained")
    };
    let evidence = adapter
        .deferred_occurrence_ownership(*ordinal)
        .expect("snapshot the unclaimed adapter capability");
    assert!(evidence.validate_exact());
    assert_eq!(evidence.admission_ordinal(), *ordinal);
    assert!(evidence.is_authenticated_ingress());

    let mut reclassified = evidence;
    reclassified.authenticated_ingress = false;
    reclassified.projection_hash = deferred_occurrence_ownership_projection_hash(&reclassified);
    assert!(
        !reclassified.validate_exact(),
        "rehashing cannot detach provenance from the private admission capability"
    );
}

#[test]
fn deferred_service_evidence_rejects_every_owner_and_rank_mutation() {
    let source = DeferredAdmissionOrdinalSource::new(0);
    let foreign = DeferredAdmissionOrdinalSource::new(0);
    let tag = reducer::EventTag::new(7, 2, reducer::Generation::new(3));
    let evidence =
        DeferredServiceEvidence::completion_for_test(&source, tag, 1, DeferredPriority::Normal);
    assert!(evidence.validate_exact());
    assert!(evidence.belongs_to(&source));
    assert!(!evidence.belongs_to(&foreign));

    let rejected = |mutated: DeferredServiceEvidence| {
        assert!(!mutated.validate_exact());
    };

    let mut mutated = evidence.clone();
    mutated.admission_ordinal = 1;
    rejected(mutated);

    let mut mutated = evidence.clone();
    mutated.priority = DeferredPriority::Progress;
    rejected(mutated);

    let mut mutated = evidence.clone();
    mutated.event_kind = DeferredEventKind::RetransmitElapsed;
    rejected(mutated);

    let mut mutated = evidence.clone();
    mutated.original_tag = reducer::EventTag::new(7, 3, reducer::Generation::new(3));
    rejected(mutated);

    let mut mutated = evidence.clone();
    mutated.original_event = reducer::Event::RetransmitElapsed { tag };
    rejected(mutated);

    let mut mutated = evidence.clone();
    mutated.protected_progress = true;
    mutated.projection_hash = deferred_service_projection_hash(&mutated);
    rejected(mutated);

    let mut mutated = evidence.clone();
    mutated.eligible_skips_after = 1;
    rejected(mutated);

    let mut mutated = evidence.clone();
    mutated.service_cursor_after = DeferredPriority::Normal;
    rejected(mutated);

    let mut mutated = evidence.clone();
    mutated.service_cursor_before = DeferredPriority::Completion;
    rejected(mutated);

    let mut mutated = evidence.clone();
    mutated.queue_lengths_after.completion = 1;
    rejected(mutated);

    let mut mutated = evidence.clone();
    mutated.total_len_before = 2;
    rejected(mutated);

    let mut mutated = evidence.clone();
    mutated.retag = DeferredRetagRelation::AuthenticatedIngress { from: tag, to: tag };
    rejected(mutated);

    let mut mutated = evidence;
    mutated.projection_hash = Hash::new(b"wrong deferred projection");
    rejected(mutated);
}

#[test]
fn deferred_authenticated_retry_retains_exact_original_and_effective_tags() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let context = adapter.wire_context.clone();
    let proposal = proposal_payload(&context, context.leader(0), subject(0xD6));
    let authenticated_wire_identity = Arc::<[u8]>::from(
        wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::Proposal(proposal.clone()))
            .encode(),
    );
    let proposal = adapter
        .registry
        .proposal_to_core(&proposal, &context)
        .expect("convert authenticated proposal");
    let effective_tag = adapter.current_tag();
    let original_tag = reducer::EventTag::new(
        effective_tag.height(),
        effective_tag.view().saturating_add(1),
        effective_tag.generation(),
    );
    let admission_capability = adapter
        .mint_deferred_admission_ordinal(true)
        .expect("mint exact deferred owner");
    adapter.deferred_inputs.push_back(DeferredInput {
        admission_ordinal: admission_capability.ordinal,
        admission_capability,
        event: reducer::Event::ProposalReceived {
            tag: original_tag,
            proposal,
        },
        completion_evidence: None,
        retag_authenticated_ingress: true,
        priority: DeferredPriority::Normal,
        protected_progress: false,
        admission: None,
        authenticated_wire_identity: Some(authenticated_wire_identity),
        admitted_at: Instant::now(),
        eligible_skips: 0,
    });
    adapter.next_deferred_priority = DeferredPriority::Normal;

    let selection = adapter
        .pop_deferred_next()
        .expect("authenticated retry rank remains valid")
        .expect("select exact authenticated retry");
    assert!(selection.evidence.validate_exact());
    assert_eq!(selection.evidence.original_tag, original_tag);
    assert_eq!(selection.evidence.effective_tag, effective_tag);
    assert_eq!(
        selection.evidence.retag,
        DeferredRetagRelation::AuthenticatedIngress {
            from: original_tag,
            to: effective_tag,
        }
    );
    assert!(
        selection
            .evidence
            .matches_effective_event(&selection.input.event)
    );
    assert!(adapter.deferred_authenticated_event_matches_wire(&selection.evidence));
}

#[test]
fn authenticated_deferred_service_rejects_same_kind_envelope_swap_before_reducer() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let context = adapter.wire_context.clone();
    let first = proposal_payload(&context, context.leader(0), subject(0xD7));
    let other = proposal_payload(&context, context.leader(0), subject(0xD8));
    let first = adapter
        .registry
        .proposal_to_core(&first, &context)
        .expect("convert retained authenticated proposal");
    let event = reducer::Event::ProposalReceived {
        tag: adapter.current_tag(),
        proposal: first,
    };

    assert!(matches!(
        adapter.enqueue_deferred(
            event.clone(),
            true,
            DeferredPriority::Normal,
            None,
            None,
            None,
        ),
        Err(AdapterError::RuntimeIngressOwnershipViolation)
    ));
    assert!(adapter.deferred_inputs.is_empty());

    let admission_capability = adapter
        .mint_deferred_admission_ordinal(true)
        .expect("mint exact deferred owner");
    adapter.deferred_inputs.push_back(DeferredInput {
        admission_ordinal: admission_capability.ordinal,
        admission_capability,
        event,
        completion_evidence: None,
        retag_authenticated_ingress: true,
        priority: DeferredPriority::Normal,
        protected_progress: false,
        admission: None,
        authenticated_wire_identity: Some(authenticated_wire_identity(
            wire::ConsensusMessageV2Payload::Proposal(other),
        )),
        admitted_at: Instant::now(),
        eligible_skips: 0,
    });
    adapter.next_deferred_priority = DeferredPriority::Normal;
    let durable_before = adapter.reducer.durable_state().clone();

    assert!(matches!(
        adapter.drain_deferred_with_evidence(),
        Err(AdapterError::DeferredServiceOwnershipViolation)
    ));
    assert_eq!(adapter.reducer.durable_state(), &durable_before);
    assert!(adapter.fail_closed);
}

#[test]
fn deferred_adapter_rejects_foreign_and_replayed_capabilities_before_reducer_step() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let current = adapter.current_tag();
    let stale = reducer::EventTag::new(
        current.height().saturating_add(1),
        current.view(),
        current.generation(),
    );
    let capability = adapter
        .mint_deferred_admission_ordinal(false)
        .expect("mint exact adapter capability");
    let input = |tag| {
        deferred_timeout_input_with_capability(
            tag,
            capability.clone(),
            DeferredPriority::Completion,
            0,
        )
    };
    adapter.deferred_completions.push_back(input(stale));

    let (_, first) = adapter
        .drain_deferred_with_evidence()
        .expect("first exact capability crosses the adapter")
        .expect("first deferred owner is serviceable");
    assert!(first.adapter_service_is_claimed());
    assert!(!first.service_handoff_is_complete());
    assert_eq!(
        adapter
            .ignore_counts
            .get(&reducer::IgnoreReason::WrongHeight)
            .copied(),
        Some(1)
    );
    adapter
        .deferred_completions
        .push_back(input(reducer::EventTag::new(
            stale.height().saturating_add(1),
            stale.view(),
            stale.generation(),
        )));
    assert!(matches!(
        adapter.drain_deferred_with_evidence(),
        Err(AdapterError::DeferredServiceOwnershipViolation)
    ));
    assert_eq!(
        adapter
            .ignore_counts
            .get(&reducer::IgnoreReason::WrongHeight)
            .copied(),
        Some(1),
        "the replay is rejected before a second reducer transition"
    );

    let foreign_directory = TempDir::new().expect("foreign temporary directory");
    let mut foreign_adapter = open_test_adapter(&foreign_directory);
    let foreign_source = DeferredAdmissionOrdinalSource::new(0);
    let foreign_capability = foreign_source
        .mint(DeferredAdmissionOrigin::LocalOrCausal)
        .expect("mint foreign capability");
    let foreign_tag = reducer::EventTag::new(
        foreign_adapter.current_tag().height().saturating_add(1),
        foreign_adapter.current_tag().view(),
        foreign_adapter.current_tag().generation(),
    );
    foreign_adapter
        .deferred_completions
        .push_back(deferred_timeout_input_with_capability(
            foreign_tag,
            foreign_capability,
            DeferredPriority::Completion,
            0,
        ));
    assert!(matches!(
        foreign_adapter.drain_deferred_with_evidence(),
        Err(AdapterError::DeferredServiceOwnershipViolation)
    ));
    assert!(foreign_adapter.ignore_counts.is_empty());
}

#[test]
fn deferred_service_debt_counts_only_oldest_skipped_classes() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let tag = adapter.current_tag();
    let mut next_ordinal = 1_u128;
    let mut input = |priority: DeferredPriority| {
        let admission_ordinal = next_ordinal;
        next_ordinal = next_ordinal
            .checked_add(1)
            .expect("small deferred fixture ordinal remains representable");
        deferred_timeout_input(tag, admission_ordinal, priority, 0)
    };
    adapter
        .deferred_completions
        .push_back(input(DeferredPriority::Completion));
    adapter
        .deferred_completions
        .push_back(input(DeferredPriority::Completion));
    adapter
        .deferred_progress_inputs
        .push_back(input(DeferredPriority::Progress));
    adapter
        .deferred_progress_inputs
        .push_back(input(DeferredPriority::Progress));
    adapter
        .deferred_inputs
        .push_back(input(DeferredPriority::Normal));
    adapter
        .deferred_inputs
        .push_back(input(DeferredPriority::Normal));
    adapter.next_deferred_priority = DeferredPriority::Completion;

    let selected = adapter
        .pop_deferred_next()
        .expect("deferred service debt remains representable")
        .expect("completion receives its turn");
    assert_eq!(selected.evidence.priority, DeferredPriority::Completion);
    assert!(selected.evidence.validate_exact());
    assert_eq!(adapter.deferred_completions[0].eligible_skips, 0);
    assert_eq!(adapter.deferred_progress_inputs[0].eligible_skips, 1);
    assert_eq!(adapter.deferred_progress_inputs[1].eligible_skips, 0);
    assert_eq!(adapter.deferred_inputs[0].eligible_skips, 1);
    assert_eq!(adapter.deferred_inputs[1].eligible_skips, 0);
}

#[test]
fn deferred_selector_services_only_the_runtime_lifecycle_minimum_set() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let tag = adapter.current_tag();
    let input = |ordinal, priority| deferred_timeout_input(tag, ordinal, priority, 0);
    adapter
        .deferred_completions
        .push_back(input(10, DeferredPriority::Completion));
    adapter
        .deferred_inputs
        .push_back(input(11, DeferredPriority::Normal));
    adapter
        .deferred_inputs
        .push_back(input(1, DeferredPriority::Normal));
    adapter.next_deferred_priority = DeferredPriority::Completion;

    let selection = adapter
        .pop_deferred_next_eligible(&BTreeSet::from([1]))
        .expect("lifecycle-filtered deferred selection remains exact")
        .expect("the runtime-minimal deferred owner is present");
    assert_eq!(selection.evidence.admission_ordinal, 1);
    assert_eq!(selection.evidence.priority, DeferredPriority::Normal);
    assert_eq!(
        selection.evidence.queue_lengths_before,
        DeferredQueueLengths {
            completion: 1,
            progress: 0,
            normal: 2,
        }
    );
    assert_eq!(
        selection.evidence.queue_lengths_after,
        DeferredQueueLengths {
            completion: 1,
            progress: 0,
            normal: 1,
        }
    );
    assert_eq!(
        selection.evidence.eligible_queue_lengths_before,
        DeferredQueueLengths {
            completion: 0,
            progress: 0,
            normal: 1,
        }
    );
    assert!(selection.evidence.validate_exact());
    assert!(
        selection
            .evidence
            .matches_eligible_admission_ordinals(&BTreeSet::from([1]))
    );
    assert!(
        !selection
            .evidence
            .matches_eligible_admission_ordinals(&BTreeSet::from([1, 10])),
        "the adapter seal binds the runtime's complete target-relative set"
    );

    let rejected = |mut evidence: DeferredServiceEvidence| {
        evidence.projection_hash = deferred_service_projection_hash(&evidence);
        assert!(
            !evidence.validate_exact(),
            "coherently rehashed eligible-selector weakening must fail"
        );
    };
    let mut wrong_cursor_class = selection.evidence.clone();
    wrong_cursor_class.eligible_queue_lengths_before.completion = 1;
    rejected(wrong_cursor_class);
    let mut missing_selected_owner = selection.evidence.clone();
    missing_selected_owner.eligible_queue_lengths_before.normal = 0;
    rejected(missing_selected_owner);
    let mut exceeds_total_class = selection.evidence.clone();
    exceeds_total_class.eligible_queue_lengths_before.progress = 1;
    rejected(exceeds_total_class);

    assert_eq!(adapter.deferred_completions[0].admission_ordinal, 10);
    assert_eq!(adapter.deferred_inputs[0].admission_ordinal, 11);
    assert_eq!(adapter.deferred_completions[0].eligible_skips, 0);
    assert_eq!(adapter.deferred_inputs[0].eligible_skips, 0);
    assert!(selection.evidence.claim_adapter_service_for_test());
    assert!(
        !selection.evidence.claim_adapter_service_for_test(),
        "the exact queue-selection capability crosses the adapter seam once"
    );
}

#[test]
fn deferred_service_debt_overflow_is_typed_and_fail_closed() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let tag = adapter.current_tag();
    let input = |ordinal, priority, eligible_skips| {
        deferred_timeout_input(tag, ordinal, priority, eligible_skips)
    };
    adapter
        .deferred_completions
        .push_back(input(1, DeferredPriority::Completion, 0));
    adapter
        .deferred_progress_inputs
        .push_back(input(2, DeferredPriority::Progress, u64::MAX));
    adapter.next_deferred_priority = DeferredPriority::Completion;

    assert!(matches!(
        adapter.pop_deferred_next(),
        Err(AdapterError::DeferredServiceDebtOverflow)
    ));
    assert!(adapter.fail_closed);
}

#[test]
fn deferred_service_cursor_cycles_nonempty_classes() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let tag = adapter.current_tag();
    let mut next_ordinal = 1_u128;
    let mut input = |priority: DeferredPriority| {
        let admission_ordinal = next_ordinal;
        next_ordinal = next_ordinal
            .checked_add(1)
            .expect("small deferred fixture ordinal remains representable");
        deferred_timeout_input(tag, admission_ordinal, priority, 0)
    };
    for priority in [
        DeferredPriority::Completion,
        DeferredPriority::Progress,
        DeferredPriority::Normal,
    ] {
        let queue = match priority {
            DeferredPriority::Completion => &mut adapter.deferred_completions,
            DeferredPriority::Progress => &mut adapter.deferred_progress_inputs,
            DeferredPriority::Normal => &mut adapter.deferred_inputs,
        };
        queue.push_back(input(priority));
        queue.push_back(input(priority));
    }
    adapter.next_deferred_priority = DeferredPriority::Completion;

    let selected = (0..6)
        .map(|_| {
            let selection = adapter
                .pop_deferred_next()
                .expect("deferred service debt remains representable")
                .expect("every nonempty class receives both turns");
            assert!(selection.evidence.validate_exact());
            selection.evidence.priority
        })
        .collect::<Vec<_>>();
    assert_eq!(
        selected,
        vec![
            DeferredPriority::Completion,
            DeferredPriority::Progress,
            DeferredPriority::Normal,
            DeferredPriority::Completion,
            DeferredPriority::Progress,
            DeferredPriority::Normal,
        ]
    );
    assert!(
        adapter
            .pop_deferred_next()
            .expect("empty rank remains valid")
            .is_none()
    );
}

#[test]
fn deferred_dispatch_decreases_rank_by_exactly_one_macro_step_per_turn() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let current = adapter.current_tag();
    let stale = reducer::EventTag::new(
        current.height().saturating_add(1),
        current.view(),
        current.generation(),
    );
    let input = |priority: DeferredPriority| {
        deferred_timeout_input(stale, priority.code().into(), priority, 0)
    };
    adapter
        .deferred_completions
        .push_back(input(DeferredPriority::Completion));
    adapter
        .deferred_progress_inputs
        .push_back(input(DeferredPriority::Progress));
    adapter
        .deferred_inputs
        .push_back(input(DeferredPriority::Normal));
    adapter.next_deferred_priority = DeferredPriority::Completion;

    for (turn, expected_lengths) in [
        (DeferredPriority::Completion, [0, 1, 1]),
        (DeferredPriority::Progress, [0, 0, 1]),
        (DeferredPriority::Normal, [0, 0, 0]),
    ] {
        assert!(adapter.deferred_work_is_serviceable());
        let before = adapter.deferred_completions.len()
            + adapter.deferred_progress_inputs.len()
            + adapter.deferred_inputs.len();
        assert!(
            adapter
                .drain_deferred()
                .expect("service one stale deferred transition")
                .is_empty()
        );
        let after = adapter.deferred_completions.len()
            + adapter.deferred_progress_inputs.len()
            + adapter.deferred_inputs.len();
        assert_eq!(before - after, 1, "{turn:?} owns exactly one turn");
        assert_eq!(
            [
                adapter.deferred_completions.len(),
                adapter.deferred_progress_inputs.len(),
                adapter.deferred_inputs.len(),
            ],
            expected_lengths,
            "the round-robin cursor selected {turn:?}"
        );
    }
    assert!(!adapter.deferred_work_is_serviceable());
}

#[test]
fn deferred_service_contract_violation_is_terminal() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);

    assert!(matches!(
        adapter.fail_deferred_service_contract(),
        AdapterError::DeferredServiceContractViolation
    ));
    assert!(adapter.fail_closed);
    assert!(matches!(
        adapter.drain_deferred(),
        Err(AdapterError::FailClosed)
    ));
}

#[test]
#[allow(clippy::too_many_lines)]
fn unowned_busy_certificates_roll_back_staged_registry_and_active_subject() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let tag = adapter.current_tag();
    let timeout_sign = adapter
        .timeout_elapsed(tag)
        .expect("start a local timeout signature fence");
    assert!(matches!(
        timeout_sign.effects(),
        [AdapterEffect::Sign {
            request: SignRequest::TimeoutVote(_),
            ..
        }]
    ));

    let wire_round = wire::ConsensusRound {
        context_id: adapter.wire_context.id(),
        height: adapter.wire_context.height,
        view: 0,
    };
    let qc = |phase, marker| marked_quorum_certificate(wire_round, phase, marker);
    let deferred_qcs = [
        qc(wire::GlobalPhase::Prepare, 0xE0),
        qc(wire::GlobalPhase::Commit, 0xE1),
    ];
    for (ordinal, certificate) in deferred_qcs.into_iter().enumerate() {
        let certificate_wire_identity = authenticated_wire_identity(
            wire::ConsensusMessageV2Payload::QuorumCertificate(certificate.clone()),
        );
        let certificate = adapter
            .registry
            .qc_to_core(&certificate, &adapter.wire_context)
            .expect("convert certificate lane fixture");
        adapter.deferred_progress_inputs.push_back(DeferredInput {
            admission_ordinal: u128::try_from(ordinal)
                .expect("bounded fixture ordinal fits u128")
                .saturating_add(1),
            admission_capability: DeferredAdmissionCapability::for_authenticated_test(
                u128::try_from(ordinal)
                    .expect("bounded fixture ordinal fits u128")
                    .saturating_add(1),
            ),
            event: reducer::Event::QuorumCertificateReceived { tag, certificate },
            completion_evidence: None,
            retag_authenticated_ingress: true,
            priority: DeferredPriority::Progress,
            protected_progress: false,
            admission: None,
            authenticated_wire_identity: Some(certificate_wire_identity),
            admitted_at: Instant::now(),
            eligible_skips: 0,
        });
    }
    let deferred_timeout = wire::TimeoutCertificate {
        round: wire_round,
        groups: vec![wire::TimeoutVoteGroup {
            highest_prepare_qc: None,
            signers: vec![0, 1, 2],
            aggregate_signature: vec![0xE2; 96],
        }],
    };
    let deferred_timeout_wire_identity = authenticated_wire_identity(
        wire::ConsensusMessageV2Payload::TimeoutCertificate(deferred_timeout.clone()),
    );
    let deferred_timeout = adapter
        .registry
        .tc_to_core(&deferred_timeout, &adapter.wire_context)
        .expect("convert timeout-certificate lane fixture");
    adapter.deferred_progress_inputs.push_back(DeferredInput {
        admission_ordinal: 4,
        admission_capability: DeferredAdmissionCapability::for_authenticated_test(4),
        event: reducer::Event::TimeoutCertificateReceived {
            tag,
            certificate: deferred_timeout,
        },
        completion_evidence: None,
        retag_authenticated_ingress: true,
        priority: DeferredPriority::Progress,
        protected_progress: false,
        admission: None,
        authenticated_wire_identity: Some(deferred_timeout_wire_identity),
        admitted_at: Instant::now(),
        eligible_skips: 0,
    });

    let registry_before = adapter.registry.clone();
    let active_subject_before = adapter.active_subject;
    let deferred_before = adapter.deferred_progress_inputs.clone();
    for certificate in [
        qc(wire::GlobalPhase::Prepare, 0xE3),
        qc(wire::GlobalPhase::Commit, 0xE4),
    ] {
        let outcome = adapter
            .receive_verified(wire::ConsensusMessageV2::new(
                wire::ConsensusMessageV2Payload::QuorumCertificate(certificate),
            ))
            .expect("apply certificate-class backpressure");
        assert_eq!(
            outcome.disposition(),
            reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
        );
        assert_eq!(adapter.deferred_progress_inputs, deferred_before);
        assert_registry_eq(&adapter.registry, &registry_before);
        assert_eq!(adapter.active_subject, active_subject_before);
    }

    let timeout_with_new_high_qc = wire::TimeoutCertificate {
        round: wire_round,
        groups: vec![wire::TimeoutVoteGroup {
            highest_prepare_qc: Some(qc(wire::GlobalPhase::Prepare, 0xE5)),
            signers: vec![0, 1, 2],
            aggregate_signature: vec![0xE5; 96],
        }],
    };
    let outcome = adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::TimeoutCertificate(timeout_with_new_high_qc),
        ))
        .expect("apply timeout-certificate-class backpressure");
    assert_eq!(
        outcome.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    assert_eq!(adapter.deferred_progress_inputs, deferred_before);
    assert_registry_eq(&adapter.registry, &registry_before);
    assert_eq!(adapter.active_subject, active_subject_before);
}

#[test]
#[allow(clippy::too_many_lines)]
fn unowned_busy_exact_locked_vote_rolls_back_and_remains_retryable() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);

    let locked_subject = subject(0xE6);
    let locked_execution_commitment = execution_commitment(0xE6);
    let wire_round = wire::ConsensusRound {
        context_id: adapter.wire_context.id(),
        height: adapter.wire_context.height,
        view: 0,
    };
    let wire_prepare = wire::QuorumCertificate {
        round: wire_round,
        proposal_round: wire_round,
        phase: wire::GlobalPhase::Prepare,
        subject: locked_subject,
        execution_commitment: locked_execution_commitment,
        signers: vec![0, 1, 2],
        aggregate_signature: vec![0xE6; 96],
    };
    let core_context = adapter.reducer.context().clone();
    let prepare = adapter
        .registry
        .qc_to_core(&wire_prepare, &adapter.wire_context)
        .expect("register the durable PrepareQC");
    let round = prepare.round();
    let core_subject = prepare.subject();
    let local_validator = adapter
        .registry
        .validator_id(0)
        .expect("local fixture validator");
    let lock_entry = reducer::WalEntry::new(
        reducer::PersistenceId::new(1),
        reducer::WalRecord::LockAndCommit {
            prepare,
            vote: reducer::Vote::new(
                core_context.id(),
                round,
                reducer::Phase::Commit,
                core_subject,
                local_validator,
            ),
        },
    );
    let encoded = adapter
        .registry
        .encode_wal_entry(&lock_entry, &TestAggregator)
        .expect("encode the durable lock");
    assert_eq!(
        adapter
            .wal
            .append(&encoded)
            .expect("append the durable lock"),
        0
    );
    adapter.reducer = reducer::Reducer::recover(
        core_context,
        Some(local_validator),
        reducer::Generation::new(1),
        [lock_entry],
    )
    .expect("recover the durable locked Commit intent");
    let replay_tag = adapter.reducer.current_tag();
    let replay = adapter
        .reducer
        .step(reducer::Event::ResumeAfterReplay { tag: replay_tag })
        .expect("resume the durable Commit intent");
    assert!(matches!(
        replay.effects(),
        [reducer::Effect::Sign {
            message: reducer::SignableMessage::Vote(vote),
            ..
        }] if vote.phase() == reducer::Phase::Commit
    ));

    let roster_len = adapter.wire_context.roster.len();
    let mut fillers = VecDeque::with_capacity(roster_len);
    for signer in 0..roster_len {
        let signer = u32::try_from(signer).expect("fixture signer fits u32");
        let wire_filler_vote = wire::Vote {
            round: wire_round,
            proposal_round: wire_round,
            phase: wire::GlobalPhase::Commit,
            subject: locked_subject,
            execution_commitment: locked_execution_commitment,
            signer,
            signature: vec![0xE7 ^ u8::try_from(signer).expect("fixture signer fits u8")],
        };
        let filler_wire_identity = authenticated_wire_identity(
            wire::ConsensusMessageV2Payload::Vote(wire_filler_vote.clone()),
        );
        let filler_vote = adapter
            .registry
            .vote_to_core(&wire_filler_vote, &adapter.wire_context)
            .expect("convert locked-vote capacity fixture");
        fillers.push_back(DeferredInput {
            admission_ordinal: u128::from(signer).saturating_add(1),
            admission_capability: DeferredAdmissionCapability::for_authenticated_test(
                u128::from(signer).saturating_add(1),
            ),
            event: reducer::Event::VoteReceived {
                tag: replay_tag,
                vote: filler_vote,
            },
            completion_evidence: None,
            retag_authenticated_ingress: true,
            priority: DeferredPriority::Progress,
            protected_progress: true,
            admission: None,
            authenticated_wire_identity: Some(filler_wire_identity),
            admitted_at: Instant::now(),
            eligible_skips: 0,
        });
    }
    adapter.deferred_progress_inputs = fillers;
    let retried_signer = u32::try_from(
        roster_len
            .checked_sub(1)
            .expect("fixture roster is non-empty"),
    )
    .expect("fixture signer fits u32");

    let locked_vote =
        wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::Vote(wire::Vote {
            round: wire_round,
            proposal_round: wire_round,
            phase: wire::GlobalPhase::Commit,
            subject: locked_subject,
            execution_commitment: locked_execution_commitment,
            signer: retried_signer,
            signature: vec![0xE8],
        }));
    let key = IngressSemanticKey::Vote {
        round: wire_round,
        phase: wire::GlobalPhase::Commit,
        signer: retried_signer,
    };
    let registry_before = adapter.registry.clone();
    let active_subject_before = adapter.active_subject;
    let deferred_before = adapter.deferred_progress_inputs.clone();
    let backpressured = adapter
        .receive_authenticated(AuthenticatedConsensusMessage::for_test(locked_vote.clone()))
        .expect("apply locked-vote-class backpressure");
    assert_eq!(
        backpressured.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    assert!(
        backpressured.requires_runtime_retry(),
        "a full lane retains no adapter owner and must re-expose the exact runtime command"
    );
    assert_eq!(adapter.deferred_progress_inputs, deferred_before);
    assert_registry_eq(&adapter.registry, &registry_before);
    assert_eq!(adapter.active_subject, active_subject_before);
    assert!(adapter.ingress_equivocations.contains_key(&key));
    assert!(
        !adapter.ingress_deliveries.contains_key(&key),
        "admission without locked-vote queue ownership must remain retryable"
    );

    adapter.deferred_progress_inputs.pop_back();
    let retried = adapter
        .receive_authenticated(AuthenticatedConsensusMessage::for_test(locked_vote))
        .expect("retry after locked-vote ownership becomes available");
    assert_eq!(
        retried.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    assert!(!retried.requires_runtime_retry());
    assert_eq!(
        adapter.deferred_progress_inputs.len(),
        adapter.wire_context.roster.len()
    );
    assert!(adapter.ingress_deliveries.contains_key(&key));
    assert!(matches!(
        adapter.deferred_progress_inputs.back(),
        Some(DeferredInput {
            event: reducer::Event::VoteReceived { .. },
            admission: Some(_),
            protected_progress: true,
            ..
        })
    ));
}

#[test]
fn deferred_progress_capacity_matches_partition_geometry() {
    assert_eq!(deferred_progress_capacity(0), 3);
    assert_eq!(deferred_progress_capacity(1), 5);
    assert_eq!(deferred_progress_capacity(4), 11);
    assert_eq!(
        deferred_progress_capacity(wire::MAX_VALIDATORS_PER_HEIGHT),
        MAX_DEFERRED_PROGRESS_INPUTS
    );
    assert_eq!(
        deferred_progress_capacity(wire::MAX_VALIDATORS_PER_HEIGHT.saturating_add(1)),
        MAX_DEFERRED_PROGRESS_INPUTS,
        "invalid oversized rosters cannot expand the static adapter bound"
    );
    assert_eq!(semantic_ingress_capacity(0), MAX_INGRESS_SEMANTIC_KEYS);
    assert_eq!(semantic_ingress_capacity(4), MAX_INGRESS_SEMANTIC_KEYS + 12);
    assert_eq!(SERVICED_CANDIDATE_STAGES_PER_LIFECYCLE, 11);
    assert_eq!(
        BTreeSet::from(ServicedCandidateStage::ALL.map(|stage| stage as u8)).len(),
        SERVICED_CANDIDATE_STAGES_PER_LIFECYCLE,
        "the closed adapter-event projection has eleven distinct classes"
    );
    assert_eq!(
        serviced_candidate_capacity(4),
        (MAX_INGRESS_SEMANTIC_KEYS
            + 12
            + MAX_DEFERRED_INPUTS * 2
            + 11
            + MAX_DEFERRED_INPUTS * 4
            + MAX_DEFERRED_INPUTS
            + CANDIDATE_LIFECYCLE_DURABLE_REPLAY_CAPACITY
            + 1)
            * SERVICED_CANDIDATE_STAGES_PER_LIFECYCLE,
        "serviced identities cover active causal/effect/clock owners as well as service queues"
    );
    for roster_len in [0, 1, 4, wire::MAX_VALIDATORS_PER_HEIGHT] {
        assert_eq!(
            serviced_candidate_capacity(roster_len),
            candidate_lifecycle_capacity(roster_len, DEFAULT_SERVICED_CANDIDATE_CAPACITY_GEOMETRY,)
                .saturating_mul(SERVICED_CANDIDATE_STAGES_PER_LIFECYCLE),
            "the bound is the complete reviewed lifecycle geometry times the exact stage \
                 carrier for roster size {roster_len}"
        );
    }
    let configured = ServicedCandidateCapacityGeometry::new(4_096, 777);
    assert_eq!(
        candidate_lifecycle_capacity(4, configured),
        semantic_ingress_capacity(4)
            + MAX_DEFERRED_INPUTS * 2
            + deferred_progress_capacity(4)
            + 4_096 * 4
            + 777
            + CANDIDATE_LIFECYCLE_DURABLE_REPLAY_CAPACITY
            + 1,
        "runtime and effect ownership are derived from the supplied production configuration"
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn deferred_progress_partition_owns_every_vote_and_certificate_class() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let roster_len = adapter.wire_context.roster.len();
    let tag = adapter.current_tag();
    let wire_round = wire::ConsensusRound {
        context_id: adapter.wire_context.id(),
        height: adapter.wire_context.height,
        view: 0,
    };

    for signer in 0..roster_len {
        let signer = u32::try_from(signer).expect("fixture signer fits u32");
        let marker = u8::try_from(signer).expect("fixture signer fits u8") | 0xA0;
        let locked_subject = subject(marker);
        let locked_commitment = execution_commitment(marker);
        let wire_vote = wire::Vote {
            round: wire_round,
            proposal_round: wire_round,
            phase: wire::GlobalPhase::Commit,
            subject: locked_subject,
            execution_commitment: locked_commitment,
            signer,
            signature: vec![marker],
        };
        let vote_wire_identity =
            authenticated_wire_identity(wire::ConsensusMessageV2Payload::Vote(wire_vote.clone()));
        let vote = adapter
            .registry
            .vote_to_core(&wire_vote, &adapter.wire_context)
            .expect("convert locked Commit capacity fixture");
        let admission = IngressAdmission {
            key: IngressSemanticKey::Vote {
                round: wire_round,
                phase: wire::GlobalPhase::Commit,
                signer,
            },
            fingerprint: IngressFingerprint::Vote(wire_round, locked_subject, locked_commitment),
            generation: tag.generation(),
            inserted_equivocation: false,
            locked_commit_progress: true,
        };
        assert!(
            adapter
                .enqueue_deferred(
                    reducer::Event::VoteReceived { tag, vote },
                    true,
                    DeferredPriority::Progress,
                    Some(admission),
                    None,
                    Some(vote_wire_identity),
                )
                .expect("admit one locked Commit owner per frozen validator")
                .is_some()
        );

        let wire_timeout = wire::TimeoutVote {
            round: wire_round,
            highest_prepare_qc: None,
            signer,
            signature: vec![marker ^ 0x0F],
        };
        let timeout_wire_identity = authenticated_wire_identity(
            wire::ConsensusMessageV2Payload::TimeoutVote(wire_timeout.clone()),
        );
        let timeout = adapter
            .registry
            .timeout_vote_to_core(&wire_timeout, &adapter.wire_context)
            .expect("convert TimeoutVote capacity fixture");
        assert!(
            adapter
                .enqueue_deferred(
                    reducer::Event::TimeoutVoteReceived { tag, vote: timeout },
                    true,
                    DeferredPriority::Progress,
                    None,
                    None,
                    Some(timeout_wire_identity),
                )
                .expect("admit one TimeoutVote owner per frozen validator")
                .is_some()
        );
        if signer == 0 {
            let retained = adapter.deferred_progress_inputs.clone();
            let wire_distinct_same_signer = wire::TimeoutVote {
                round: wire::ConsensusRound {
                    view: wire_round.view + 1,
                    ..wire_round
                },
                highest_prepare_qc: None,
                signer,
                signature: vec![marker ^ 0xF0],
            };
            let distinct_wire_identity = authenticated_wire_identity(
                wire::ConsensusMessageV2Payload::TimeoutVote(wire_distinct_same_signer.clone()),
            );
            let distinct_same_signer = adapter
                .registry
                .timeout_vote_to_core(&wire_distinct_same_signer, &adapter.wire_context)
                .expect("convert distinct same-signer TimeoutVote fixture");
            let distinct_same_signer = reducer::Event::TimeoutVoteReceived {
                tag,
                vote: distinct_same_signer,
            };
            assert!(
                adapter
                    .enqueue_deferred(
                        distinct_same_signer.clone(),
                        true,
                        DeferredPriority::Progress,
                        None,
                        None,
                        Some(Arc::clone(&distinct_wire_identity)),
                    )
                    .expect("same signer cannot consume a second TimeoutVote slot")
                    .is_none(),
                "TimeoutVote ownership must be signer-injective before the class is full"
            );
            assert_eq!(
                adapter.deferred_progress_inputs, retained,
                "later same-signer traffic must not displace admitted progress"
            );
            let core_signer = adapter
                .registry
                .validator_id(signer)
                .expect("fixture signer belongs to the frozen roster");
            let owned_index = adapter
                .deferred_progress_inputs
                .iter()
                .position(|queued| {
                    deferred_progress_owner(queued)
                        == Some(DeferredProgressOwner::TimeoutVote(core_signer))
                })
                .expect("original same-signer TimeoutVote owns one slot");
            adapter.deferred_progress_inputs.remove(owned_index);
            assert!(
                adapter
                    .enqueue_deferred(
                        distinct_same_signer,
                        true,
                        DeferredPriority::Progress,
                        None,
                        None,
                        Some(distinct_wire_identity),
                    )
                    .expect("same signer retries after its prior owner is serviced")
                    .is_some()
            );
        }
    }

    for (phase, marker) in [
        (wire::GlobalPhase::Prepare, 0xB0),
        (wire::GlobalPhase::Commit, 0xB1),
    ] {
        let certificate = marked_quorum_certificate(wire_round, phase, marker);
        let certificate_wire_identity = authenticated_wire_identity(
            wire::ConsensusMessageV2Payload::QuorumCertificate(certificate.clone()),
        );
        let certificate = adapter
            .registry
            .qc_to_core(&certificate, &adapter.wire_context)
            .expect("convert QC capacity fixture");
        assert!(
            adapter
                .enqueue_deferred(
                    reducer::Event::QuorumCertificateReceived { tag, certificate },
                    true,
                    DeferredPriority::Progress,
                    None,
                    None,
                    Some(certificate_wire_identity),
                )
                .expect("admit the independent QC class owner")
                .is_some()
        );
    }
    let timeout_certificate = wire::TimeoutCertificate {
        round: wire_round,
        groups: vec![wire::TimeoutVoteGroup {
            highest_prepare_qc: None,
            signers: vec![0, 1, 2],
            aggregate_signature: vec![0xB2; 96],
        }],
    };
    let timeout_certificate_wire_identity = authenticated_wire_identity(
        wire::ConsensusMessageV2Payload::TimeoutCertificate(timeout_certificate.clone()),
    );
    let timeout_certificate = adapter
        .registry
        .tc_to_core(&timeout_certificate, &adapter.wire_context)
        .expect("convert TC capacity fixture");
    assert!(
        adapter
            .enqueue_deferred(
                reducer::Event::TimeoutCertificateReceived {
                    tag,
                    certificate: timeout_certificate,
                },
                true,
                DeferredPriority::Progress,
                None,
                None,
                Some(timeout_certificate_wire_identity),
            )
            .expect("admit the independent TC class owner")
            .is_some()
    );

    assert_eq!(
        adapter.deferred_progress_inputs.len(),
        deferred_progress_capacity(roster_len)
    );
    for (class, expected) in [
        (DeferredProgressClass::LockedCommitVote, roster_len),
        (DeferredProgressClass::TimeoutVote, roster_len),
        (DeferredProgressClass::PrepareCertificate, 1),
        (DeferredProgressClass::CommitCertificate, 1),
        (DeferredProgressClass::TimeoutCertificate, 1),
    ] {
        assert_eq!(
            adapter
                .deferred_progress_inputs
                .iter()
                .filter(|input| deferred_progress_class(input) == Some(class))
                .count(),
            expected,
            "each protected Progress class owns its exact partition"
        );
    }

    let retained = adapter.deferred_progress_inputs.clone();
    let later_round = wire::ConsensusRound {
        view: 1,
        ..wire_round
    };
    let overflow = wire::TimeoutVote {
        round: later_round,
        highest_prepare_qc: None,
        signer: 0,
        signature: vec![0xBF],
    };
    let overflow_wire_identity = authenticated_wire_identity(
        wire::ConsensusMessageV2Payload::TimeoutVote(overflow.clone()),
    );
    let overflow = adapter
        .registry
        .timeout_vote_to_core(&overflow, &adapter.wire_context)
        .expect("convert distinct TimeoutVote overflow fixture");
    assert!(
        adapter
            .enqueue_deferred(
                reducer::Event::TimeoutVoteReceived {
                    tag,
                    vote: overflow,
                },
                true,
                DeferredPriority::Progress,
                None,
                None,
                Some(overflow_wire_identity),
            )
            .expect("a full TimeoutVote partition rejects without displacement")
            .is_none()
    );
    assert_eq!(adapter.deferred_progress_inputs, retained);
}

#[test]
fn protected_locked_vote_uses_reserved_capacity_without_evicting_certificate_ownership() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let wire_round = wire::ConsensusRound {
        context_id: adapter.wire_context.id(),
        height: adapter.wire_context.height,
        view: 0,
    };
    let wire_timeout = wire::TimeoutCertificate {
        round: wire_round,
        groups: vec![wire::TimeoutVoteGroup {
            highest_prepare_qc: None,
            signers: vec![0, 1, 2],
            aggregate_signature: vec![0xCA; 96],
        }],
    };
    let timeout_wire_identity = authenticated_wire_identity(
        wire::ConsensusMessageV2Payload::TimeoutCertificate(wire_timeout.clone()),
    );
    let timeout = adapter
        .registry
        .tc_to_core(&wire_timeout, &adapter.wire_context)
        .expect("convert certificate lane fixture");
    let tag = adapter.current_tag();
    let certificate_input = DeferredInput {
        admission_ordinal: 1,
        admission_capability: DeferredAdmissionCapability::for_authenticated_test(1),
        event: reducer::Event::TimeoutCertificateReceived {
            tag,
            certificate: timeout,
        },
        completion_evidence: None,
        retag_authenticated_ingress: true,
        priority: DeferredPriority::Progress,
        protected_progress: false,
        admission: None,
        authenticated_wire_identity: Some(timeout_wire_identity),
        admitted_at: Instant::now(),
        eligible_skips: 0,
    };
    adapter
        .deferred_progress_inputs
        .push_back(certificate_input.clone());
    assert!(
        adapter
            .deferred_progress_inputs
            .iter()
            .all(|input| progress_rank(&input.event) > 0)
    );
    let admitted_before = adapter.deferred_progress_inputs.clone();
    let wire_overflow_certificate = wire::TimeoutCertificate {
        round: wire::ConsensusRound {
            view: wire_round.view + 1,
            ..wire_round
        },
        groups: vec![wire::TimeoutVoteGroup {
            highest_prepare_qc: None,
            signers: vec![0, 1, 2],
            aggregate_signature: vec![0xCB; 96],
        }],
    };
    let overflow_certificate_wire_identity = authenticated_wire_identity(
        wire::ConsensusMessageV2Payload::TimeoutCertificate(wire_overflow_certificate.clone()),
    );
    let overflow_certificate = adapter
        .registry
        .tc_to_core(&wire_overflow_certificate, &adapter.wire_context)
        .expect("convert distinct certificate overflow fixture");
    assert!(
        adapter
            .enqueue_deferred(
                reducer::Event::TimeoutCertificateReceived {
                    tag,
                    certificate: overflow_certificate,
                },
                true,
                DeferredPriority::Progress,
                None,
                None,
                Some(overflow_certificate_wire_identity),
            )
            .expect("ordinary certificate overflow is rejected before admission")
            .is_none()
    );
    assert_eq!(
        adapter.deferred_progress_inputs, admitted_before,
        "equal-rank traffic must never replace already admitted certificate ownership"
    );

    let locked_subject = subject(0xDA);
    let locked_execution_commitment = execution_commitment(0xDA);
    let wire_vote = wire::Vote {
        round: wire_round,
        proposal_round: wire_round,
        phase: wire::GlobalPhase::Commit,
        subject: locked_subject,
        execution_commitment: locked_execution_commitment,
        signer: 1,
        signature: vec![0xDA],
    };
    let vote_wire_identity =
        authenticated_wire_identity(wire::ConsensusMessageV2Payload::Vote(wire_vote.clone()));
    let vote = adapter
        .registry
        .vote_to_core(&wire_vote, &adapter.wire_context)
        .expect("convert protected locked vote fixture");
    let admission = IngressAdmission {
        key: IngressSemanticKey::Vote {
            round: wire_round,
            phase: wire::GlobalPhase::Commit,
            signer: 1,
        },
        fingerprint: IngressFingerprint::Vote(
            wire_round,
            locked_subject,
            locked_execution_commitment,
        ),
        generation: tag.generation(),
        inserted_equivocation: false,
        locked_commit_progress: true,
    };
    let protected_event = reducer::Event::VoteReceived { tag, vote };
    assert_eq!(progress_rank(&protected_event), 0);

    assert!(
        adapter
            .enqueue_deferred(
                protected_event,
                true,
                DeferredPriority::Progress,
                Some(admission),
                None,
                Some(vote_wire_identity),
            )
            .expect("protected ownership uses its reserved locked-vote capacity")
            .is_some()
    );
    assert_eq!(adapter.deferred_progress_inputs.len(), 2);
    assert_eq!(
        adapter
            .deferred_progress_inputs
            .iter()
            .filter(|input| input.protected_progress)
            .count(),
        1
    );
    assert!(matches!(
        adapter.deferred_progress_inputs.back(),
        Some(DeferredInput {
            event: reducer::Event::VoteReceived { .. },
            admission: Some(_),
            protected_progress: true,
            ..
        })
    ));
}

fn saturate_ordinary_semantic_history(
    adapter: &mut SumeragiV2Adapter,
    round: wire::ConsensusRound,
) {
    for index in 0..MAX_INGRESS_SEMANTIC_KEYS {
        if adapter.ingress_equivocations.len() >= MAX_INGRESS_SEMANTIC_KEYS {
            break;
        }
        let proposer = u32::MAX
            .checked_sub(u32::try_from(index).expect("semantic index fits u32"))
            .expect("fixture proposer remains in range");
        adapter.ingress_equivocations.insert(
            IngressSemanticKey::Proposal { round, proposer },
            IngressEquivocationRecord {
                fingerprint: IngressFingerprint::Proposal(Hash::new(index.to_le_bytes())),
                equivocation_reported: false,
                capacity_bypass: false,
                admitted_at: Instant::now(),
            },
        );
    }
    assert_eq!(
        adapter.ingress_equivocations.len(),
        MAX_INGRESS_SEMANTIC_KEYS
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn adjacent_future_timeout_vote_remains_retryable_until_current_view_advances() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let current_tag = adapter.current_tag();
    let current_round = wire::ConsensusRound {
        context_id: adapter.wire_context.id(),
        height: adapter.wire_context.height,
        view: current_tag.view(),
    };

    let local_timeout = adapter
        .timeout_elapsed(current_tag)
        .expect("start the local TimeoutVote signature fence");
    let sign_tag = match local_timeout.effects() {
        [
            AdapterEffect::Sign {
                tag,
                request: SignRequest::TimeoutVote(_),
            },
        ] => *tag,
        effects => panic!("unexpected timeout effects: {effects:?}"),
    };

    let timeout_certificate = wire::TimeoutCertificate {
        round: current_round,
        groups: vec![wire::TimeoutVoteGroup {
            highest_prepare_qc: None,
            signers: vec![0, 1, 2],
            aggregate_signature: vec![0xC1; 96],
        }],
    };
    let deferred_tc = adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::TimeoutCertificate(timeout_certificate),
        ))
        .expect("defer the current-view TC behind the signature fence");
    assert_eq!(
        deferred_tc.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );

    let current_vote = wire::TimeoutVote {
        round: current_round,
        highest_prepare_qc: None,
        signer: 1,
        signature: vec![0xC2],
    };
    let current_key = IngressSemanticKey::TimeoutVote {
        round: current_round,
        signer: 1,
    };
    let deferred_current = adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::TimeoutVote(current_vote),
        ))
        .expect("defer one current-view owner for the signer");
    assert_eq!(
        deferred_current.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    assert!(adapter.ingress_deliveries.contains_key(&current_key));
    assert_eq!(adapter.deferred_progress_inputs.len(), 2);

    let adjacent_round = wire::ConsensusRound {
        view: current_round
            .view
            .saturating_add(reducer::FUTURE_TIMEOUT_VOTE_LOOKAHEAD),
        ..current_round
    };
    let adjacent_vote = wire::TimeoutVote {
        round: adjacent_round,
        highest_prepare_qc: None,
        signer: 1,
        signature: vec![0xC3],
    };
    let adjacent_key = IngressSemanticKey::TimeoutVote {
        round: adjacent_round,
        signer: 1,
    };
    for attempt in 0..2 {
        let busy = adapter
            .receive_verified(wire::ConsensusMessageV2::new(
                wire::ConsensusMessageV2Payload::TimeoutVote(adjacent_vote.clone()),
            ))
            .expect("adjacent TimeoutVote remains retryable behind its current owner");
        assert_eq!(
            busy.disposition(),
            reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy),
            "pre-advance attempt {attempt} must remain retryable"
        );
        assert_eq!(
            adapter.deferred_progress_inputs.len(),
            2,
            "one signer cannot consume both retained timeout-round partitions"
        );
        assert!(adapter.ingress_equivocations.contains_key(&adjacent_key));
        assert!(
            !adapter.ingress_deliveries.contains_key(&adjacent_key),
            "unowned adjacent traffic must not be poisoned as delivered"
        );
    }

    adapter
        .signature_completed(sign_tag, vec![0xC4; 96])
        .expect("complete the local TimeoutVote signature");
    let enter_view = adapter
        .drain_deferred()
        .expect("install the deferred TC in its own macro-step");
    assert!(enter_view.iter().any(|effect| matches!(
        effect,
        AdapterEffect::EnterView { tag, .. } if tag.view() == adjacent_round.view
    )));
    assert_eq!(adapter.current_tag().view(), adjacent_round.view);

    let applied = adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::TimeoutVote(adjacent_vote.clone()),
        ))
        .expect("apply the adjacent vote after its view becomes current");
    assert_eq!(applied.disposition(), reducer::StepDisposition::Applied);
    assert!(adapter.ingress_deliveries.contains_key(&adjacent_key));

    let duplicate = adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::TimeoutVote(adjacent_vote),
        ))
        .expect("coalesce the delivered adjacent TimeoutVote");
    assert_eq!(
        duplicate.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Duplicate)
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn busy_deferred_source_identity_coalesces_across_consumer_view_change() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let first_tag = adapter.current_tag();
    let first_round = wire::ConsensusRound {
        context_id: adapter.wire_context.id(),
        height: adapter.wire_context.height,
        view: first_tag.view(),
    };
    saturate_ordinary_semantic_history(&mut adapter, first_round);

    let first_timeout = adapter
        .timeout_elapsed(first_tag)
        .expect("start the first local TimeoutVote signature fence");
    let first_sign_tag = match first_timeout.effects() {
        [
            AdapterEffect::Sign {
                tag,
                request: SignRequest::TimeoutVote(_),
            },
        ] => *tag,
        effects => panic!("unexpected first timeout effects: {effects:?}"),
    };

    let timeout_certificate = wire::TimeoutCertificate {
        round: first_round,
        groups: vec![wire::TimeoutVoteGroup {
            highest_prepare_qc: None,
            signers: vec![0, 1, 2],
            aggregate_signature: vec![0xD7; 96],
        }],
    };
    let deferred_tc = adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::TimeoutCertificate(timeout_certificate),
        ))
        .expect("defer the TC behind the first signature fence");
    assert_eq!(
        deferred_tc.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );

    let old_timeout = wire::TimeoutVote {
        round: first_round,
        highest_prepare_qc: None,
        signer: 1,
        signature: vec![0xD8],
    };
    let old_key = IngressSemanticKey::TimeoutVote {
        round: first_round,
        signer: 1,
    };
    let deferred_old = adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::TimeoutVote(old_timeout.clone()),
        ))
        .expect("defer the old-view TimeoutVote behind the TC");
    assert_eq!(
        deferred_old.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    assert!(
        adapter
            .ingress_equivocations
            .get(&old_key)
            .is_some_and(|record| record.capacity_bypass)
    );
    assert!(adapter.ingress_deliveries.contains_key(&old_key));
    assert_eq!(adapter.deferred_progress_inputs.len(), 2);
    let old_input = adapter
        .deferred_progress_inputs
        .back()
        .expect("the old-view TimeoutVote owns the later Busy slot");
    let original_candidate = adapter
        .serviced_candidate(
            &old_input.event,
            old_input.priority,
            old_input.completion_evidence.as_ref(),
            old_input.authenticated_wire_identity.as_deref(),
        )
        .expect("authenticated TimeoutVote has a service identity");
    assert_eq!(original_candidate.1, first_round.view);
    assert_eq!(original_candidate.0.source_view(), first_round.view);
    assert_eq!(
        original_candidate.0.leader(),
        adapter.wire_context.leader(first_round.view)
    );

    let duplicate_old = adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::TimeoutVote(old_timeout),
        ))
        .expect("coalesce the exact deferred TimeoutVote");
    assert_eq!(
        duplicate_old.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Duplicate)
    );
    assert_eq!(adapter.deferred_progress_inputs.len(), 2);

    let signed = adapter
        .signature_completed(first_sign_tag, vec![0xD9; 96])
        .expect("complete the first signature before installing the deferred TC")
        .into_effects();
    assert!(
        signed
            .iter()
            .all(|effect| !matches!(effect, AdapterEffect::EnterView { .. }))
    );
    let enter_view = adapter
        .drain_deferred()
        .expect("install the deferred TC as a separate macro-step");
    assert!(enter_view.iter().any(|effect| matches!(
        effect,
        AdapterEffect::EnterView { tag, .. } if tag.view() == 1
    )));
    assert_eq!(adapter.current_tag().view(), 1);
    assert_eq!(
        adapter.deferred_progress_inputs.len(),
        1,
        "EnterView must leave the later old-view TimeoutVote owned until service"
    );
    let old_owner = adapter
        .registry
        .validator_id(1)
        .expect("fixture TimeoutVote signer belongs to the frozen roster");
    assert!(matches!(
        adapter.deferred_progress_inputs.front(),
        Some(DeferredInput {
            event: reducer::Event::TimeoutVoteReceived { vote, .. },
            ..
        }) if vote.vote().round().view() == 0
            && vote.vote().signer() == old_owner
    ));
    let old_input = adapter
        .deferred_progress_inputs
        .front()
        .expect("the old-view TimeoutVote remains owned");
    let retagged_event = old_input
        .event
        .clone()
        .retag_authenticated_ingress(adapter.current_tag());
    let retagged_candidate = adapter
        .serviced_candidate(
            &retagged_event,
            old_input.priority,
            old_input.completion_evidence.as_ref(),
            old_input.authenticated_wire_identity.as_deref(),
        )
        .expect("retagged TimeoutVote retains a service identity");
    assert_eq!(retagged_candidate.0, original_candidate.0);
    assert_eq!(retagged_candidate.0.source_view(), first_round.view);
    assert_eq!(retagged_candidate.1, adapter.current_tag().view());
    assert_ne!(
        retagged_candidate.0.leader(),
        adapter.wire_context.leader(retagged_candidate.1),
        "logical leader ownership derives from source view, not the consumer episode"
    );
    assert_ne!(
        original_candidate.1, retagged_candidate.1,
        "the consumer episode advanced while semantic source identity stayed fixed"
    );
    assert!(
        !adapter.ingress_equivocations.contains_key(&old_key)
            && !adapter.ingress_deliveries.contains_key(&old_key),
        "a capacity-bypass TimeoutVote record must retire when its view is no longer current"
    );

    let second_tag = adapter.current_tag();
    let second_timeout = adapter
        .timeout_elapsed(second_tag)
        .expect("start the current-view TimeoutVote signature fence");
    let second_sign_tag = match second_timeout.effects() {
        [
            AdapterEffect::Sign {
                tag,
                request: SignRequest::TimeoutVote(_),
            },
        ] => *tag,
        effects => panic!("unexpected second timeout effects: {effects:?}"),
    };
    let second_round = wire::ConsensusRound {
        view: second_tag.view(),
        ..first_round
    };
    let current_timeout = wire::TimeoutVote {
        round: second_round,
        highest_prepare_qc: None,
        signer: 1,
        signature: vec![0xDA],
    };
    let current_key = IngressSemanticKey::TimeoutVote {
        round: second_round,
        signer: 1,
    };
    let registry_before = adapter.registry.clone();
    let active_subject_before = adapter.active_subject;
    let deferred_before = adapter.deferred_progress_inputs.clone();
    for attempt in 0..2 {
        let blocked = adapter
            .receive_verified(wire::ConsensusMessageV2::new(
                wire::ConsensusMessageV2Payload::TimeoutVote(current_timeout.clone()),
            ))
            .expect("same-owner TimeoutVote remains retryable before service");
        assert_eq!(
            blocked.disposition(),
            reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy),
            "pre-service attempt {attempt} must not be poisoned as a duplicate"
        );
        assert_eq!(adapter.deferred_progress_inputs, deferred_before);
        assert_registry_eq(&adapter.registry, &registry_before);
        assert_eq!(adapter.active_subject, active_subject_before);
        assert!(
            adapter
                .ingress_equivocations
                .get(&current_key)
                .is_some_and(|record| record.capacity_bypass)
        );
        assert!(!adapter.ingress_deliveries.contains_key(&current_key));
    }

    adapter
        .signature_completed(second_sign_tag, vec![0xDB; 96])
        .expect("complete the current-view signature");
    assert!(
        adapter
            .drain_deferred()
            .expect("service the old owner in its own macro-step")
            .is_empty()
    );
    assert!(adapter.deferred_progress_inputs.is_empty());
    assert_eq!(
        adapter.serviced_candidates.get(&original_candidate.0),
        None,
        "retagged authenticated policy discard remains marker-free"
    );
    let retained_count = adapter.serviced_candidate_count_for_test();
    adapter
        .record_serviced_candidate(Some(retagged_candidate), false, false, None)
        .expect("an exact same-episode source occurrence coalesces");
    assert_eq!(
        adapter.serviced_candidate_count_for_test(),
        retained_count + 1,
        "a transient same-source projection remains owned until strict episode exit"
    );

    let applied = adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::TimeoutVote(current_timeout.clone()),
        ))
        .expect("retry the current-view TimeoutVote after service");
    assert_eq!(applied.disposition(), reducer::StepDisposition::Applied);
    assert!(adapter.ingress_deliveries.contains_key(&current_key));
    let duplicate = adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::TimeoutVote(current_timeout),
        ))
        .expect("coalesce the delivered current-view TimeoutVote");
    assert_eq!(
        duplicate.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Duplicate)
    );
}

#[test]
fn full_normal_deferred_lane_cannot_drop_absolute_timeout() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);

    // Leave the reducer waiting for a Prepare signature, then model a
    // saturated untrusted deferred lane. The absolute timeout is delivered
    // while that signature fence is active, exactly where it used to be
    // classified as normal traffic and silently discarded.
    let proposer = adapter.status().expect("status").leader;
    let proposed_subject = subject(0xD2);
    let message = proposal(&adapter.wire_context, proposer, proposed_subject);
    let (tag, manifest) = receive_proposal_fetch(&mut adapter, message);
    let round = manifest.round;
    adapter
        .body_available(tag, manifest)
        .expect("body available");
    let receipt = durable_body_receipt(&adapter, round, proposed_subject);
    adapter
        .body_stored(tag, round, proposed_subject, &receipt)
        .expect("body stored");
    let validated = ValidatedBodyReceipt::for_test(receipt);
    let sign = adapter
        .validation_succeeded(tag, round, proposed_subject, &validated)
        .expect("body valid")
        .into_effects();
    let sign_tag = match sign.as_slice() {
        [AdapterEffect::Sign { tag, .. }] => *tag,
        effects => panic!("unexpected validation effects: {effects:?}"),
    };

    let normal_vote = wire::Vote {
        round,
        proposal_round: round,
        phase: wire::GlobalPhase::Prepare,
        subject: subject(0xD3),
        execution_commitment: execution_commitment(0xD3),
        signer: 1,
        signature: vec![0xD3],
    };
    let deferred_vote = adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::Vote(normal_vote.clone()),
        ))
        .expect("defer normal authenticated vote");
    assert_eq!(
        deferred_vote.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    saturate_normal_deferred_inputs(&mut adapter);

    let mut backpressured_vote = normal_vote;
    backpressured_vote.signer = 2;
    backpressured_vote.signature = vec![0xD4];
    let backpressured_key = IngressSemanticKey::Vote {
        round,
        phase: wire::GlobalPhase::Prepare,
        signer: 2,
    };
    let backpressured = adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::Vote(backpressured_vote.clone()),
        ))
        .expect("apply normal-lane backpressure");
    assert_eq!(
        backpressured.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    assert!(
        adapter
            .ingress_equivocations
            .contains_key(&backpressured_key)
    );
    assert!(
        !adapter.ingress_deliveries.contains_key(&backpressured_key),
        "admission without queue ownership must remain retryable"
    );

    adapter.deferred_inputs.pop_back();
    let retried = adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::Vote(backpressured_vote),
        ))
        .expect("retry after reserved ownership becomes available");
    assert_eq!(
        retried.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    assert!(adapter.ingress_deliveries.contains_key(&backpressured_key));
    assert_eq!(adapter.deferred_inputs.len(), MAX_DEFERRED_INPUTS);

    // Saturate the ordinary semantic table as well. TimeoutVote owns an
    // independent signer-bounded semantic slot, so it must still reach the
    // protected Busy-deferred partition instead of being rejected before
    // the reducer boundary.
    saturate_ordinary_semantic_history(&mut adapter, round);

    let timeout_vote = wire::TimeoutVote {
        round,
        highest_prepare_qc: None,
        signer: 1,
        signature: vec![0xD5],
    };
    let timeout_key = IngressSemanticKey::TimeoutVote { round, signer: 1 };
    let deferred_timeout_vote = adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::TimeoutVote(timeout_vote),
        ))
        .expect("defer TimeoutVote through its protected class");
    assert_eq!(
        deferred_timeout_vote.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    assert_eq!(adapter.deferred_inputs.len(), MAX_DEFERRED_INPUTS);
    assert!(
        adapter
            .ingress_equivocations
            .get(&timeout_key)
            .is_some_and(|record| record.capacity_bypass),
        "current-view TimeoutVote must bypass saturated ordinary semantic capacity"
    );
    assert!(adapter.ingress_deliveries.contains_key(&timeout_key));
    assert!(matches!(
        adapter.deferred_progress_inputs.back(),
        Some(DeferredInput {
            event: reducer::Event::TimeoutVoteReceived { .. },
            priority: DeferredPriority::Progress,
            protected_progress: false,
            ..
        })
    ));
    assert_eq!(
        deferred_progress_class(
            adapter
                .deferred_progress_inputs
                .back()
                .expect("deferred TimeoutVote owns the progress lane")
        ),
        Some(DeferredProgressClass::TimeoutVote)
    );

    let timeout = adapter
        .timeout_elapsed(sign_tag)
        .expect("defer trusted absolute timeout");
    assert_eq!(
        timeout.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    assert_eq!(adapter.deferred_inputs.len(), MAX_DEFERRED_INPUTS);
    assert!(matches!(
        adapter.deferred_completions.front(),
        Some(DeferredInput {
            event: reducer::Event::TimeoutElapsed { .. },
            priority: DeferredPriority::Completion,
            ..
        })
    ));

    let completed = adapter
        .signature_completed(sign_tag, vec![0xD2; 96])
        .expect("complete outstanding Prepare signature")
        .into_effects();
    assert!(completed.iter().all(|effect| !matches!(
        effect,
        AdapterEffect::Sign {
            request: SignRequest::TimeoutVote(_),
            ..
        }
    )));
    let timeout_effects = adapter
        .drain_deferred()
        .expect("service the absolute timeout as one deferred macro-step");
    let timeout_sign_tag = timeout_effects
        .iter()
        .find_map(|effect| match effect {
            AdapterEffect::Sign {
                tag,
                request: SignRequest::TimeoutVote(_),
            } => Some(*tag),
            _ => None,
        })
        .expect("absolute timeout starts the durable local TimeoutVote signature");
    assert!(adapter.deferred_completions.is_empty());
    assert_eq!(
        adapter.deferred_progress_inputs.len(),
        1,
        "the remote TimeoutVote remains owned while the local TimeoutVote signature fences the reducer"
    );

    adapter
        .signature_completed(timeout_sign_tag, vec![0xD6; 96])
        .expect("complete the local TimeoutVote signature");
    adapter
        .drain_deferred()
        .expect("service protected progress in its own macro-step");
    assert!(adapter.deferred_progress_inputs.is_empty());
}

#[test]
fn failed_ingress_conversion_rolls_back_registry_and_admission() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let proposer = adapter.status().expect("status").leader;
    let proposed_subject = subject(0xE0);
    let valid = proposal(&adapter.wire_context, proposer, proposed_subject);
    let mut malformed = valid.clone();
    let wire::ConsensusMessageV2Payload::Proposal(proposal) = &mut malformed.payload else {
        unreachable!("proposal helper returns a proposal")
    };
    proposal.justification = wire::ProposalJustification::Timeout(wire::TimeoutJustification {
        timeout_certificate: wire::TimeoutCertificate {
            round: proposal.round,
            groups: Vec::new(),
        },
        highest_prepare_qc: None,
    });

    let subject_count = adapter.registry.subjects.len();
    let manifest_count = adapter.registry.manifests.len();
    assert!(adapter.receive_verified(malformed).is_err());
    assert_eq!(adapter.registry.subjects.len(), subject_count);
    assert_eq!(adapter.registry.manifests.len(), manifest_count);
    assert!(adapter.ingress_equivocations.is_empty());
    assert!(adapter.ingress_deliveries.is_empty());
    assert!(adapter.active_subject.is_none());

    // The failed conversion did not poison the semantic key; the valid
    // proposal for the same leader and round is still admitted.
    assert!(matches!(
        adapter
            .receive_verified(valid)
            .expect("valid retry")
            .effects(),
        [AdapterEffect::FetchBody { .. }]
    ));
}
