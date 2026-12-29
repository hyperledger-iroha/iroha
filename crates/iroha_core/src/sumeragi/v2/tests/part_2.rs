#[test]
#[allow(clippy::too_many_lines)]
fn aggregate_carrier_and_priority_variants_coalesce_to_one_semantic_candidate() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let tag = adapter.current_tag();
    let round = wire::ConsensusRound {
        context_id: adapter.wire_context.id(),
        height: adapter.wire_context.height,
        view: 0,
    };
    let signer_subsets = [
        vec![0, 1, 2],
        vec![0, 1, 3],
        vec![0, 2, 3],
        vec![1, 2, 3],
        vec![0, 1, 2, 3],
    ];
    let marker_count = adapter.serviced_candidate_count_for_test();
    let mut qc_key = None;
    for (variant, signers) in signer_subsets.iter().enumerate() {
        let marker = u8::try_from(variant).expect("small carrier variant");
        let certificate = wire::QuorumCertificate {
            round,
            proposal_round: round,
            phase: wire::GlobalPhase::Prepare,
            subject: subject(0xC1),
            execution_commitment: execution_commitment(0xC1),
            signers: signers.clone(),
            aggregate_signature: vec![0xC0 | marker; 96],
        };
        let carrier = wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::QuorumCertificate(certificate.clone()),
        )
        .encode();
        let certificate = adapter
            .registry
            .qc_to_core(&certificate, &adapter.wire_context)
            .expect("convert valid same-reference QC carrier");
        let candidate = adapter
            .serviced_candidate(
                &reducer::Event::QuorumCertificateReceived { tag, certificate },
                if variant % 2 == 0 {
                    DeferredPriority::Normal
                } else {
                    DeferredPriority::Progress
                },
                None,
                Some(&carrier),
            )
            .expect("QC has a service identity");
        assert_eq!(
            candidate.0.class(),
            ROUTE_NEUTRAL_SERVICED_CANDIDATE_CLASS,
            "scheduler priority is excluded from the logical key"
        );
        match qc_key {
            Some(expected) => assert_eq!(
                candidate.0, expected,
                "valid quorum subset and aggregate replacement is not a new QC owner"
            ),
            None => qc_key = Some(candidate.0),
        }
        adapter
            .record_serviced_candidate(Some(candidate), false, false, None)
            .expect("coalesce QC carrier variant");
    }
    assert_eq!(
        adapter.serviced_candidate_count_for_test(),
        marker_count + 1,
        "all valid QC carrier variants share one transient identity"
    );

    let mut tc_key = None;
    for (variant, signers) in signer_subsets.iter().enumerate() {
        let marker = u8::try_from(variant).expect("small carrier variant");
        let certificate = wire::TimeoutCertificate {
            round,
            groups: vec![wire::TimeoutVoteGroup {
                highest_prepare_qc: None,
                signers: signers.clone(),
                aggregate_signature: vec![0xD0 | marker; 96],
            }],
        };
        let carrier = wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::TimeoutCertificate(certificate.clone()),
        )
        .encode();
        let certificate = adapter
            .registry
            .tc_to_core(&certificate, &adapter.wire_context)
            .expect("convert valid same-reference TC carrier");
        let candidate = adapter
            .serviced_candidate(
                &reducer::Event::TimeoutCertificateReceived { tag, certificate },
                if variant % 2 == 0 {
                    DeferredPriority::Normal
                } else {
                    DeferredPriority::Progress
                },
                None,
                Some(&carrier),
            )
            .expect("TC has a service identity");
        match tc_key {
            Some(expected) => assert_eq!(
                candidate.0, expected,
                "valid timeout quorum subset and aggregate replacement is not a new owner"
            ),
            None => tc_key = Some(candidate.0),
        }
        adapter
            .record_serviced_candidate(Some(candidate), false, false, None)
            .expect("coalesce TC carrier variant");
    }
    assert_ne!(qc_key, tc_key);
    assert_eq!(
        adapter.serviced_candidate_count_for_test(),
        marker_count + 2
    );

    let mut timeout_vote_key = None;
    for (variant, signers) in signer_subsets.iter().enumerate() {
        let marker = u8::try_from(variant).expect("small carrier variant");
        let highest_prepare = wire::QuorumCertificate {
            round,
            proposal_round: round,
            phase: wire::GlobalPhase::Prepare,
            subject: subject(0xC2),
            execution_commitment: execution_commitment(0xC2),
            signers: signers.clone(),
            aggregate_signature: vec![0xE0 | marker; 96],
        };
        let vote = wire::TimeoutVote {
            round,
            highest_prepare_qc: Some(highest_prepare),
            signer: 0,
            signature: vec![0x70 | marker; 96],
        };
        let carrier = wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::TimeoutVote(
            vote.clone(),
        ))
        .encode();
        let vote = adapter
            .registry
            .timeout_vote_to_core(&vote, &adapter.wire_context)
            .expect("convert TimeoutVote with alternate high-QC carrier");
        let candidate = adapter
            .serviced_candidate(
                &reducer::Event::TimeoutVoteReceived { tag, vote },
                if variant % 2 == 0 {
                    DeferredPriority::Normal
                } else {
                    DeferredPriority::Progress
                },
                None,
                Some(&carrier),
            )
            .expect("TimeoutVote has a service identity");
        match timeout_vote_key {
            Some(expected) => assert_eq!(
                candidate.0, expected,
                "nested high-QC signer and signature variants are one TimeoutVote owner"
            ),
            None => timeout_vote_key = Some(candidate.0),
        }
        adapter
            .record_serviced_candidate(Some(candidate), false, false, None)
            .expect("coalesce nested TimeoutVote carrier variant");
    }
    assert_eq!(
        adapter.serviced_candidate_count_for_test(),
        marker_count + 3
    );

    let proposal_round = wire::ConsensusRound { view: 1, ..round };
    let proposal_subject = subject(0xC3);
    let manifest = wire::PayloadManifest::derive(
        &adapter.wire_context,
        proposal_round,
        proposal_subject,
        5,
        &[b"chunk".to_vec()],
    )
    .expect("derive proposal manifest");
    let mut proposal_key = None;
    for (variant, signers) in signer_subsets.iter().enumerate() {
        let marker = u8::try_from(variant).expect("small carrier variant");
        let certificate = wire::TimeoutCertificate {
            round,
            groups: vec![wire::TimeoutVoteGroup {
                highest_prepare_qc: None,
                signers: signers.clone(),
                aggregate_signature: vec![0x50 | marker; 96],
            }],
        };
        let proposal = wire::Proposal {
            round: proposal_round,
            proposer: adapter.wire_context.leader(proposal_round.view),
            subject: proposal_subject,
            manifest: manifest.clone(),
            justification: wire::ProposalJustification::Timeout(wire::TimeoutJustification {
                timeout_certificate: certificate,
                highest_prepare_qc: None,
            }),
            signature: vec![0x60 | marker; 96],
        };
        let carrier = wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::Proposal(
            proposal.clone(),
        ))
        .encode();
        let proposal = adapter
            .registry
            .proposal_to_core(&proposal, &adapter.wire_context)
            .expect("convert proposal with alternate TC carrier");
        let candidate = adapter
            .serviced_candidate(
                &reducer::Event::ProposalReceived { tag, proposal },
                if variant % 2 == 0 {
                    DeferredPriority::Normal
                } else {
                    DeferredPriority::Progress
                },
                None,
                Some(&carrier),
            )
            .expect("proposal has a service identity");
        match proposal_key {
            Some(expected) => assert_eq!(
                candidate.0, expected,
                "nested TC and proposal-signature variants are one proposal owner"
            ),
            None => proposal_key = Some(candidate.0),
        }
        adapter
            .record_serviced_candidate(Some(candidate), false, false, None)
            .expect("coalesce nested proposal carrier variant");
    }
    assert_eq!(
        adapter.serviced_candidate_count_for_test(),
        marker_count + 4
    );

    let mut vote_key = None;
    for variant in 0_u8..5 {
        let vote = wire::Vote {
            round,
            proposal_round: round,
            phase: wire::GlobalPhase::Prepare,
            subject: subject(0xC4),
            execution_commitment: execution_commitment(0xC4),
            signer: 1,
            signature: vec![0x20 | variant; 96],
        };
        let carrier =
            wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::Vote(vote.clone()))
                .encode();
        let vote = adapter
            .registry
            .vote_to_core(&vote, &adapter.wire_context)
            .expect("convert alternate vote signature carrier");
        let candidate = adapter
            .serviced_candidate(
                &reducer::Event::VoteReceived { tag, vote },
                if variant % 2 == 0 {
                    DeferredPriority::Normal
                } else {
                    DeferredPriority::Progress
                },
                None,
                Some(&carrier),
            )
            .expect("vote has a service identity");
        match vote_key {
            Some(expected) => assert_eq!(
                candidate.0, expected,
                "authenticated signature replacements are one vote owner"
            ),
            None => vote_key = Some(candidate.0),
        }
        adapter
            .record_serviced_candidate(Some(candidate), false, false, None)
            .expect("coalesce vote carrier variant");
    }
    assert_eq!(
        adapter.serviced_candidate_count_for_test(),
        marker_count + 5
    );
}

#[test]
fn serviced_candidate_capacity_exhaustion_never_evicts_an_old_owner() {
    let directory = TempDir::new().expect("temporary directory");
    let geometry = ServicedCandidateCapacityGeometry::new(7, 3);
    let (mut adapter, startup) = open_test_with_capacity_geometry(&directory, geometry)
        .expect("open adapter with non-default production geometry");
    assert!(startup.is_empty());
    let capacity =
        serviced_candidate_capacity_with_geometry(adapter.wire_context.roster.len(), geometry);
    assert_eq!(adapter.serviced_candidate_capacity, capacity);
    assert_ne!(
        capacity,
        serviced_candidate_capacity(adapter.wire_context.roster.len()),
        "the configured runtime/effect geometry must replace the fixture default"
    );
    adapter.serviced_candidates.clear();
    for index in 0..capacity {
        let mut evidence = [0_u8; 32];
        evidence[..8].copy_from_slice(
            &u64::try_from(index)
                .expect("bounded capacity index fits u64")
                .to_le_bytes(),
        );
        let source_view = u64::try_from(index).expect("bounded source view fits u64");
        assert_eq!(
            adapter.serviced_candidates.insert(
                ServicedCandidateKey::new(
                    adapter.wire_context.id(),
                    adapter.wire_context.height,
                    adapter.fingerprints.node.into(),
                    adapter.wire_context.leader(source_view),
                    source_view,
                    None,
                    0,
                    DeferredPriority::Normal.code(),
                    u8::MAX,
                    evidence,
                ),
                adapter.current_tag().view(),
            ),
            None
        );
    }
    let retained = adapter.serviced_candidates.clone();
    let reducer_before = adapter.reducer.clone();
    let overflow = unowned_body_event(&adapter, 0x42);
    assert!(matches!(
        adapter.step(overflow),
        Err(AdapterError::ServicedCandidateStore(reason))
            if reason.contains("capacity")
    ));
    assert!(adapter.fail_closed);
    assert_eq!(
        adapter.serviced_candidates, retained,
        "capacity exhaustion cannot evict a prior tombstone"
    );
    assert_eq!(
        adapter.reducer, reducer_before,
        "capacity must be reserved before the consuming reducer transition"
    );
}

#[test]
fn persistence_macro_step_budgets_have_exact_five_effect_maximum() {
    let expected = [
        (
            PersistenceMacroStepClass::ProposalIntent,
            PersistenceMacroStepBudget::new(1, 1),
        ),
        (
            PersistenceMacroStepClass::PrepareIntent,
            PersistenceMacroStepBudget::new(2, 1),
        ),
        (
            PersistenceMacroStepClass::ObservePrepare,
            PersistenceMacroStepBudget::new(4, 1),
        ),
        (
            PersistenceMacroStepClass::LockAndCommit,
            PersistenceMacroStepBudget::new(3, 1),
        ),
        (
            PersistenceMacroStepClass::TimeoutIntent,
            PersistenceMacroStepBudget::new(1, 1),
        ),
        (
            PersistenceMacroStepClass::InstallTimeout,
            PersistenceMacroStepBudget::new(2, 4),
        ),
        (
            PersistenceMacroStepClass::Decision,
            PersistenceMacroStepBudget::new(2, 2),
        ),
    ];
    assert_eq!(
        PersistenceMacroStepClass::ALL,
        expected.map(|(class, _)| class),
        "the exhaustive WAL class inventory must remain source ordered"
    );
    for (class, budget) in expected {
        assert_eq!(class.budget(), budget);
        assert!(budget.initial_effects >= 1);
        assert!(budget.continuation_effects <= reducer::MAX_EFFECTS_PER_STEP);
        assert!(budget.flattened_effects() <= MAX_ADAPTER_EFFECTS_PER_MACRO_STEP);
    }
    assert_eq!(
        PersistenceMacroStepClass::ALL
            .into_iter()
            .map(|class| class.budget().flattened_effects())
            .max(),
        Some(MAX_FLATTENED_PERSISTENCE_EFFECTS_PER_MACRO_STEP)
    );
    assert_eq!(
        PersistenceMacroStepClass::InstallTimeout
            .budget()
            .flattened_effects(),
        MAX_FLATTENED_PERSISTENCE_EFFECTS_PER_MACRO_STEP,
        "local TC formation is the unique five-effect persistence witness"
    );
}

#[test]
fn drive_effects_rejects_oversized_non_persisting_batch() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let tag = adapter.current_tag();
    let effect = reducer::Effect::FetchBody {
        tag,
        round: reducer::Round::new(tag.height(), tag.view()),
        subject: reducer::Subject::default(),
        manifest: None,
        certified_sources: Vec::new(),
        certificate: None,
    };
    let oversized = vec![effect; MAX_ADAPTER_EFFECTS_PER_MACRO_STEP + 1];

    assert!(matches!(
        adapter.drive_effects(oversized),
        Err(AdapterError::AdapterMacroStepBoundExceeded {
            initial_effects,
            maximum_initial_effects,
            persist_effects: 0,
            continuation_effects: 0,
            continuation_contains_persist: false,
            ..
        }) if initial_effects == MAX_ADAPTER_EFFECTS_PER_MACRO_STEP + 1
            && maximum_initial_effects == MAX_ADAPTER_EFFECTS_PER_MACRO_STEP
    ));
    assert!(adapter.fail_closed);
    assert!(adapter.wal.recovered_records().is_empty());
}

#[test]
fn drive_effects_rejects_record_specific_overbudget_before_wal_append() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let tag = adapter.current_tag();
    let timeout = adapter
        .reducer
        .step(reducer::Event::TimeoutElapsed { tag })
        .expect("stage the sole TimeoutIntent Persist")
        .into_effects();
    assert!(matches!(
        timeout.as_slice(),
        [reducer::Effect::Persist { .. }]
    ));
    let unrelated = reducer::Effect::FetchBody {
        tag,
        round: reducer::Round::new(tag.height(), tag.view()),
        subject: reducer::Subject::default(),
        manifest: None,
        certified_sources: Vec::new(),
        certificate: None,
    };
    let mut overbudget = vec![unrelated];
    overbudget.extend(timeout);

    assert!(matches!(
        adapter.drive_effects(overbudget),
        Err(AdapterError::AdapterMacroStepBoundExceeded {
            initial_effects: 2,
            maximum_initial_effects: 1,
            persist_effects: 1,
            continuation_effects: 0,
            maximum_continuation_effects: 1,
            maximum_flattened_effects: 1,
            continuation_contains_persist: false,
        })
    ));
    assert!(adapter.fail_closed);
    assert!(adapter.wal.recovered_records().is_empty());
}

#[test]
fn drive_effects_rejects_multiple_persist_owners_before_wal_append() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let tag = adapter.current_tag();
    let mut timeout = adapter
        .reducer
        .step(reducer::Event::TimeoutElapsed { tag })
        .expect("stage the sole TimeoutIntent Persist")
        .into_effects();
    let persist = timeout.pop().expect("one Persist effect");
    assert!(matches!(&persist, reducer::Effect::Persist { .. }));

    assert!(matches!(
        adapter.drive_effects(vec![persist.clone(), persist]),
        Err(AdapterError::AdapterMacroStepBoundExceeded {
            persist_effects: 2,
            continuation_effects: 0,
            continuation_contains_persist: false,
            ..
        })
    ));
    assert!(adapter.fail_closed);
    assert!(adapter.wal.recovered_records().is_empty());
}

#[test]
fn post_wal_oversized_continuation_fails_closed_and_replays_exact_record() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let wire_round = wire::ConsensusRound {
        context_id: adapter.wire_context.id(),
        height: adapter.wire_context.height,
        view: 0,
    };
    let _protected_subject = subject(0x6d);
    let prepare = marked_quorum_certificate(wire_round, wire::GlobalPhase::Prepare, 0x6d);
    let timeout = wire::TimeoutCertificate {
        round: wire_round,
        groups: vec![wire::TimeoutVoteGroup {
            highest_prepare_qc: Some(prepare),
            signers: vec![0, 1, 2],
            aggregate_signature: vec![0x6e; 96],
        }],
    };
    let wire_context = adapter.wire_context.clone();
    let timeout = adapter
        .registry
        .tc_to_core(&timeout, &wire_context)
        .expect("convert the lock-promoting timeout certificate");
    let timeout_tag = adapter.current_tag();
    let pending_timeout = adapter
        .reducer
        .step(reducer::Event::TimeoutCertificateReceived {
            tag: timeout_tag,
            certificate: timeout,
        })
        .expect("stage the real InstallTimeout persistence");
    let mut pending_effects = pending_timeout.into_effects();
    let reducer::Effect::Persist { tag, entry } = pending_effects
        .pop()
        .expect("InstallTimeout has one Persist effect")
    else {
        panic!("InstallTimeout must stage persistence");
    };
    assert!(pending_effects.is_empty());

    // Keep the reducer's real lock-promoting continuation, but classify
    // and encode this adversarial boundary call as the smaller
    // TimeoutIntent class. The substitute is itself a valid first WAL
    // record with the exact pending persistence ID, so the continuation
    // guard is reached only after the append succeeds.
    let timeout_round = reducer::Round::new(wire_round.height, wire_round.view);
    let local_validator = adapter
        .reducer
        .local_validator()
        .expect("test adapter is a validator");
    let forged_entry = reducer::WalEntry::new(
        entry.id(),
        reducer::WalRecord::TimeoutIntent(reducer::TimeoutVote::new(
            adapter.reducer.context().id(),
            timeout_round,
            local_validator,
            None,
        )),
    );
    assert!(matches!(
        adapter.drive_effects(vec![reducer::Effect::Persist {
            tag,
            entry: forged_entry,
        }]),
        Err(AdapterError::AdapterMacroStepBoundExceeded {
            initial_effects: 1,
            maximum_initial_effects: 1,
            persist_effects: 1,
            continuation_effects: 2,
            maximum_continuation_effects: 1,
            maximum_flattened_effects: 1,
            continuation_contains_persist: false,
        })
    ));
    assert!(adapter.fail_closed);
    assert_eq!(adapter.wal.recovered_records().len(), 1);
    assert_eq!(adapter.wal.recovered_records()[0].sequence, 0);
    drop(adapter);

    let (recovered, first_startup) =
        open_test(&directory).expect("replay the one valid timeout intent");
    assert!(recovered.ingress_ready());
    assert!(!recovered.fail_closed);
    assert_eq!(recovered.wal.recovered_records().len(), 1);
    assert_eq!(recovered.reducer.durable_state().last_id().get(), 1);
    assert!(
        recovered
            .reducer
            .durable_state()
            .timeout_intent(timeout_round)
            .is_some()
    );
    assert!(first_startup.len() <= MAX_ADAPTER_EFFECTS_PER_MACRO_STEP);
    assert!(matches!(
        first_startup.as_slice(),
        [AdapterEffect::Sign {
            request: SignRequest::TimeoutVote(vote),
            ..
        }] if vote.round == wire_round
            && vote.highest_prepare_qc.is_none()
            && vote.signer == 0
            && vote.signature.is_empty()
    ));
    drop(recovered);

    let (recovered_again, second_startup) =
        open_test(&directory).expect("repeat deterministic timeout-intent replay");
    assert_eq!(second_startup, first_startup);
    assert!(second_startup.len() <= MAX_ADAPTER_EFFECTS_PER_MACRO_STEP);
    assert_eq!(recovered_again.wal.recovered_records().len(), 1);
    assert!(recovered_again.ingress_ready());
    assert!(!recovered_again.fail_closed);
}

#[test]
fn open_records_exactly_one_recovery_progress_transition() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);

    assert!(matches!(
        adapter.last_progress,
        Some((
            generation,
            round,
            wire::SumeragiV2ProgressTransition::RecoveryReplayed
        )) if generation == adapter.current_tag().generation()
            && round == reducer::Round::new(adapter.wire_context.height, 0)
    ));
    assert_eq!(
        adapter
            .ignore_counts
            .get(&reducer::IgnoreReason::Duplicate)
            .copied()
            .unwrap_or_default(),
        0,
        "opening must step ResumeAfterReplay once, not record a duplicate replay"
    );
    assert_eq!(
        adapter.serviced_candidate_count_for_test(),
        0,
        "the replay control trigger cannot consume candidate-tombstone capacity"
    );
    for attempt in 0..3 {
        adapter
            .retransmit_elapsed(adapter.current_tag())
            .unwrap_or_else(|error| panic!("retransmit control attempt {attempt}: {error}"));
    }
    assert_eq!(
        adapter.serviced_candidate_count_for_test(),
        0,
        "periodic retransmission triggers remain executable without becoming tombstones"
    );
    let status = adapter.status().expect("status after replay");
    assert!(matches!(
        status.liveness.last_progress,
        Some(wire::SumeragiV2ProgressTransitionStatus {
            transition: wire::SumeragiV2ProgressTransition::RecoveryReplayed,
            ..
        })
    ));
}

#[cfg(feature = "bls")]
#[test]
fn first_recovery_snapshot_tracks_the_durable_locked_body() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);

    let locked_subject = subject(0xCE);
    let wire_round = wire::ConsensusRound {
        context_id: adapter.wire_context.id(),
        height: adapter.wire_context.height,
        view: 0,
    };
    let (_, keys, _) = authenticated_context();
    let mut wire_prepare = wire::QuorumCertificate {
        round: wire_round,
        proposal_round: wire_round,
        phase: wire::GlobalPhase::Prepare,
        subject: locked_subject,
        execution_commitment: execution_commitment(0xCE),
        signers: vec![0, 1, 2],
        aggregate_signature: Vec::new(),
    };
    authenticate_qc(&mut wire_prepare, &keys);
    let prepare = adapter
        .registry
        .qc_to_core(&wire_prepare, &adapter.wire_context)
        .expect("register durable PrepareQC");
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
                adapter.reducer.context().id(),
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
        .expect("encode durable lock");
    assert_eq!(
        adapter.wal.append(&encoded).expect("append durable lock"),
        0
    );
    drop(adapter);

    let (mut recovered, startup) = open_test(&directory).expect("recover durable lock");
    assert!(matches!(
        startup.as_slice(),
        [AdapterEffect::Sign {
            request: SignRequest::Vote(vote),
            ..
        }] if vote.phase == wire::GlobalPhase::Commit
            && vote.subject == locked_subject
    ));
    assert_eq!(recovered.active_subject, Some((round, core_subject)));
    let status = recovered.status().expect("first locked recovery snapshot");
    assert_eq!(
        status.liveness.work.candidate,
        wire::SumeragiV2LocalWorkStage::Complete
    );
    assert_eq!(
        status.liveness.work.body_recovery,
        wire::SumeragiV2LocalWorkStage::Queued
    );
    assert!(matches!(
        status.liveness.last_progress,
        Some(wire::SumeragiV2ProgressTransitionStatus {
            transition: wire::SumeragiV2ProgressTransition::RecoveryReplayed,
            ..
        })
    ));
}

#[test]
fn persistence_is_fsynced_before_sign_is_exposed() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    assert!(adapter.ingress_ready());
    let proposer = adapter.status().expect("status").leader;
    let subject = subject(7);
    let proposal = proposal(&adapter.wire_context, proposer, subject);
    let (tag, manifest) = receive_proposal_fetch(&mut adapter, proposal);
    let round = manifest.round;
    let store = adapter
        .body_available(tag, manifest)
        .expect("body available")
        .into_effects();
    assert!(matches!(
        store.as_slice(),
        [AdapterEffect::StoreBody { .. }]
    ));
    let receipt = durable_body_receipt(&adapter, round, subject);
    let validate = adapter
        .body_stored(tag, round, subject, &receipt)
        .expect("body stored")
        .into_effects();
    assert!(matches!(
        validate.as_slice(),
        [AdapterEffect::ValidateBody { .. }]
    ));
    let validated = ValidatedBodyReceipt::for_test(receipt.clone());
    let sign = adapter
        .validation_succeeded(tag, round, subject, &validated)
        .expect("valid body")
        .into_effects();
    assert!(matches!(sign.as_slice(), [AdapterEffect::Sign { .. }]));
    assert_eq!(adapter.wal.recovered_records().len(), 1);
    assert_eq!(adapter.reducer.durable_state().last_id().get(), 1);
}

#[test]
fn tc_promoted_lock_requires_same_subject_reproposal_before_commit() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);
    let round = wire::ConsensusRound {
        context_id: adapter.wire_context.id(),
        height: adapter.wire_context.height,
        view: 0,
    };
    let subject = subject(0x97);
    let manifest = wire::PayloadManifest::derive(
        &adapter.wire_context,
        round,
        subject,
        5,
        &[b"chunk".to_vec()],
    )
    .expect("valid certified-body manifest");
    let (durable, validated) = validated_receipts_for_manifest(&adapter.wire_context, &manifest);
    let execution_commitment = validated.execution_commitment();
    let prepare = wire::QuorumCertificate {
        round,
        proposal_round: round,
        phase: wire::GlobalPhase::Prepare,
        subject,
        execution_commitment,
        signers: vec![1, 2, 3],
        aggregate_signature: vec![0x97; 96],
    };

    let timeout_tag = adapter.current_tag();
    let timeout_sign = adapter
        .timeout_elapsed(timeout_tag)
        .expect("persist a local timeout without the remote PrepareQC")
        .into_effects();
    assert!(matches!(
        timeout_sign.as_slice(),
        [AdapterEffect::Sign {
            tag,
            request: SignRequest::TimeoutVote(vote),
        }] if *tag == timeout_tag && vote.highest_prepare_qc.is_none()
    ));
    assert_eq!(adapter.wal.recovered_records().len(), 1);
    adapter
        .signature_completed(timeout_tag, vec![0xA7; 96])
        .expect("complete the timeout vote before installing the remote TC");

    let timeout = wire::TimeoutCertificate {
        round,
        groups: vec![wire::TimeoutVoteGroup {
            highest_prepare_qc: Some(prepare.clone()),
            signers: vec![1, 2, 3],
            aggregate_signature: vec![0xB7; 96],
        }],
    };
    let installed = adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::TimeoutCertificate(timeout),
        ))
        .expect("install the TC carrying a PrepareQC missed by this validator")
        .into_effects();
    assert_eq!(adapter.wal.recovered_records().len(), 2);
    assert!(
        installed
            .iter()
            .all(|effect| !matches!(effect, AdapterEffect::Sign { .. })),
        "the TC cannot expose Commit signing before local body validation"
    );
    let fetch_tag = match installed.as_slice() {
        [
            AdapterEffect::EnterView {
                tag: enter_tag,
                protected_body: Some((protected_round, protected_subject)),
                ..
            },
            AdapterEffect::FetchBody {
                tag,
                round: fetched_round,
                subject: fetched_subject,
                certificate: Some(certificate),
                ..
            },
        ] if enter_tag == tag
            && *protected_round == round
            && *protected_subject == subject
            && *fetched_round == round
            && *fetched_subject == subject
            && certificate.as_ref() == prepare.as_ref() =>
        {
            *tag
        }
        effects => panic!(
            "TC acknowledgement must expose EnterView before its exact body fetch: {effects:?}"
        ),
    };

    assert!(matches!(
        adapter
            .body_available(fetch_tag, manifest)
            .expect("recover the TC-protected body")
            .effects(),
        [AdapterEffect::StoreBody {
            tag,
            round: stored_round,
            subject: stored_subject,
        }] if *tag == fetch_tag
            && *stored_round == round
            && *stored_subject == subject
    ));
    assert!(matches!(
        adapter
            .body_stored(fetch_tag, round, subject, &durable)
            .expect("store the TC-protected body")
            .effects(),
        [AdapterEffect::ValidateBody {
            tag,
            round: validated_round,
            subject: validated_subject,
        }] if *tag == fetch_tag
            && *validated_round == round
            && *validated_subject == subject
    ));
    let validation = adapter
        .validation_succeeded(fetch_tag, round, subject, &validated)
        .expect("validate the TC-protected body without relabelling its origin")
        .into_effects();
    let current_round = wire::ConsensusRound {
        view: fetch_tag.view(),
        ..round
    };
    assert_eq!(
        current_round.view,
        round.view + 1,
        "the TC installs the successor proposal view"
    );
    assert!(
        validation.is_empty(),
        "validating an old-round lock cannot mint a split-round Commit vote: {validation:?}"
    );
    assert_eq!(
        adapter.wal.recovered_records().len(),
        2,
        "validation must not append LockAndCommit until the immutable body is re-proposed"
    );
    assert_eq!(adapter.reducer.durable_state().last_id().get(), 2);
    let core_current_round = reducer::Round::new(current_round.height, current_round.view);
    assert_eq!(
        adapter
            .reducer
            .durable_state()
            .commit_intent(core_current_round),
        None,
        "only a new same-round PrepareQC may authorize Commit in the successor view"
    );
    let status = adapter.status().expect("protected reproposal status");
    assert!(status.liveness.outbound_intents.iter().all(|intent| {
        !matches!(
            intent.kind,
            wire::SumeragiV2OutboundIntentKind::CommitVote
                | wire::SumeragiV2OutboundIntentKind::CommitQc
        )
    }));
}

#[test]
fn leader_without_owned_candidate_work_reports_missing_proposal_state() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_leader_test_adapter(&directory);
    let status = adapter.status().expect("fresh leader status");
    let local = adapter
        .registry
        .validator_index(
            adapter
                .reducer
                .local_validator()
                .expect("fixture has a local validator"),
        )
        .expect("map local validator");
    assert_eq!(status.leader, local, "fixture local validator is leader");
    assert_eq!(
        status.liveness.work.candidate,
        wire::SumeragiV2LocalWorkStage::Idle,
        "leadership alone is not ownership of candidate construction"
    );
    assert_eq!(status.phase, wire::SumeragiV2StatusPhase::AwaitingProposal);
}

#[test]
fn one_round_and_subject_cannot_change_its_registered_manifest() {
    let directory = TempDir::new().expect("temporary directory");
    let (mut adapter, _) = open_test(&directory).expect("open adapter");
    let proposer = adapter.status().expect("status").leader;
    let subject = subject(0x3D);
    let message = proposal(&adapter.wire_context, proposer, subject);
    let (tag, manifest) = receive_proposal_fetch(&mut adapter, message);
    adapter
        .body_available(tag, manifest.clone())
        .expect("register exact manifest");
    let conflicting = wire::PayloadManifest::derive(
        &adapter.wire_context,
        manifest.round,
        manifest.subject,
        5,
        &[b"other".to_vec()],
    )
    .expect("structurally valid conflicting manifest");

    assert!(matches!(
        adapter.body_available(tag, conflicting),
        Err(AdapterError::ConflictingManifest)
    ));
}

#[test]
fn authenticated_proposal_cannot_conflict_with_registered_canonical_manifest() {
    let directory = TempDir::new().expect("temporary directory");
    let (mut adapter, _) = open_test(&directory).expect("open adapter");
    let context = adapter.wire_context.clone();
    let proposer = adapter.status().expect("status").leader;
    let subject = subject(0x3E);
    let canonical = proposal(&context, proposer, subject);
    let wire::ConsensusMessageV2Payload::Proposal(canonical_proposal) = &canonical.payload else {
        panic!("fixture is a proposal")
    };
    adapter
        .registry
        .manifest_to_core(&canonical_proposal.manifest, &context)
        .expect("register canonical body manifest before proposal arrival");

    let canonical = AuthenticatedConsensusMessage::for_test(canonical);
    adapter
        .ensure_authenticated_manifest_compatible(&canonical)
        .expect("the exact registered manifest remains admissible");

    let mut conflicting = proposal(&context, proposer, subject);
    let wire::ConsensusMessageV2Payload::Proposal(conflicting_proposal) = &mut conflicting.payload
    else {
        panic!("fixture is a proposal")
    };
    conflicting_proposal.manifest = wire::PayloadManifest::derive(
        &context,
        conflicting_proposal.round,
        conflicting_proposal.subject,
        5,
        &[b"other".to_vec()],
    )
    .expect("structurally valid alternate manifest");
    let conflicting = AuthenticatedConsensusMessage::for_test(conflicting);
    assert!(matches!(
        adapter.ensure_authenticated_manifest_compatible(&conflicting),
        Err(AdapterError::ConflictingManifest)
    ));
    assert!(!adapter.fail_closed);
}

#[test]
fn proposal_registry_preserves_the_first_exact_semantic_envelope() {
    let context = context();
    let mut registry = WireRegistry::new(&context).expect("registry");
    let wire::ConsensusMessageV2Payload::Proposal(first) =
        proposal(&context, context.leader(0), subject(0x40)).payload
    else {
        unreachable!("proposal fixture")
    };
    let mut later = first.clone();
    later.signature = vec![0x40; 96];

    registry
        .proposal_to_core(&first, &context)
        .expect("register first exact proposal envelope");
    registry
        .proposal_to_core(&later, &context)
        .expect("the same semantic proposal remains convertible");

    let key = (
        reducer::Round::new(first.round.height, first.round.view),
        reducer::Subject::new(Hash::new(first.subject.encode()).into()),
    );
    assert_eq!(
        registry.proposals.get(&key),
        Some(&first),
        "a later exact-envelope alias cannot retarget durable re-signing"
    );
}

#[test]
fn canonical_body_rolls_back_exact_busy_deferred_conflicting_proposal() {
    let directory = TempDir::new().expect("temporary directory");
    let (mut adapter, _) = open_test(&directory).expect("open adapter");
    let context = adapter.wire_context.clone();
    let proposer = adapter.status().expect("status").leader;
    let subject = subject(0x3F);
    let canonical = proposal(&context, proposer, subject);
    let wire::ConsensusMessageV2Payload::Proposal(canonical_proposal) = &canonical.payload else {
        panic!("fixture is a proposal")
    };
    let canonical_manifest = canonical_proposal.manifest.clone();
    let round = canonical_manifest.round;

    let mut conflicting = proposal(&context, proposer, subject);
    let conflicting_proposal = {
        let wire::ConsensusMessageV2Payload::Proposal(conflicting_proposal) =
            &mut conflicting.payload
        else {
            panic!("fixture is a proposal")
        };
        conflicting_proposal.manifest = wire::PayloadManifest::derive(
            &context,
            conflicting_proposal.round,
            conflicting_proposal.subject,
            5,
            &[b"other".to_vec()],
        )
        .expect("structurally valid alternate manifest");
        conflicting_proposal.clone()
    };
    let conflicting_wire_identity = Arc::<[u8]>::from(conflicting.encode());
    let deferred = adapter
        .registry
        .proposal_to_core(&conflicting_proposal, &context)
        .expect("convert authenticated proposal before reducer reports Busy");
    let deferred_tag = adapter.current_tag();
    adapter.deferred_inputs.push_back(DeferredInput {
        admission_ordinal: 1,
        admission_capability: DeferredAdmissionCapability::for_authenticated_test(1),
        event: reducer::Event::ProposalReceived {
            tag: deferred_tag,
            proposal: deferred,
        },
        completion_evidence: None,
        retag_authenticated_ingress: true,
        priority: DeferredPriority::Normal,
        protected_progress: false,
        admission: None,
        authenticated_wire_identity: Some(conflicting_wire_identity),
        admitted_at: Instant::now(),
        eligible_skips: 0,
    });
    let admission_key = IngressSemanticKey::Proposal { round, proposer };
    adapter.ingress_equivocations.insert(
        admission_key,
        IngressEquivocationRecord {
            fingerprint: IngressFingerprint::Proposal(Hash::new(
                conflicting_proposal.signature_preimage(),
            )),
            equivocation_reported: true,
            capacity_bypass: false,
            admitted_at: Instant::now(),
        },
    );
    adapter.ingress_deliveries.insert(
        admission_key,
        IngressDeliveryRecord {
            fingerprint: IngressFingerprint::Proposal(Hash::new(
                conflicting_proposal.signature_preimage(),
            )),
            generation: deferred_tag.generation(),
            locked_commit_progress: false,
        },
    );

    let retained_qc = wire::QuorumCertificate {
        round,
        proposal_round: round,
        phase: wire::GlobalPhase::Prepare,
        subject,
        execution_commitment: execution_commitment(0x3F),
        signers: vec![0, 1, 2],
        aggregate_signature: vec![0x3F; 96],
    };
    adapter
        .registry
        .qc_to_core(&retained_qc, &context)
        .expect("register independently authenticated QC material");
    let retained_certificates = adapter.registry.certificates.clone();
    let retained_execution_commitments = adapter.registry.execution_commitments.clone();
    assert!(adapter.registry.manifest_conflicts(&canonical_manifest));

    let outcome = adapter
        .body_available(deferred_tag, canonical_manifest.clone())
        .expect("canonical body supersedes only its Busy-deferred proposal authority");
    assert_eq!(
        outcome.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::NoMatchingWork)
    );
    assert!(adapter.deferred_inputs.is_empty());
    assert!(!adapter.ingress_equivocations.contains_key(&admission_key));
    assert!(!adapter.ingress_deliveries.contains_key(&admission_key));
    assert!(adapter.registry.proposals.is_empty());
    assert_eq!(
        adapter.registry.manifests.values().next(),
        Some(&canonical_manifest)
    );
    assert_eq!(adapter.registry.certificates, retained_certificates);
    assert_eq!(
        adapter.registry.execution_commitments,
        retained_execution_commitments
    );
    assert!(!adapter.fail_closed);
}

#[test]
fn forged_body_receipt_cannot_cross_the_prepare_durability_boundary() {
    let directory = TempDir::new().expect("temporary directory");
    let (mut adapter, _) = open_test(&directory).expect("open adapter");
    let proposer = adapter.status().expect("status").leader;
    let proposed_subject = subject(31);
    let message = proposal(&adapter.wire_context, proposer, proposed_subject);
    let (tag, manifest) = receive_proposal_fetch(&mut adapter, message);
    let round = manifest.round;
    adapter
        .body_available(tag, manifest)
        .expect("body available");
    let correct = durable_body_receipt(&adapter, round, proposed_subject);
    let forged = DurableBodyReceipt::for_test(
        adapter.wire_context.id(),
        round,
        subject(32),
        correct.manifest_hash(),
    );
    assert!(matches!(
        adapter.body_stored(tag, round, proposed_subject, &forged),
        Err(AdapterError::DurableBodyMismatch)
    ));
    assert!(matches!(
        adapter
            .body_stored(tag, round, proposed_subject, &correct)
            .expect("the real durable receipt remains usable")
            .effects(),
        [AdapterEffect::ValidateBody { .. }]
    ));
}

#[test]
fn local_proposal_and_prepare_are_each_persisted_before_signing() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_leader_test_adapter(&directory);
    let subject = subject(8);
    let leader = adapter.wire_context.leader(0);
    let proposal = proposal_payload(&adapter.wire_context, leader, subject);
    let (durable, validated) =
        validated_receipts_for_manifest(&adapter.wire_context, &proposal.manifest);
    let proposal_tag = adapter.current_tag();
    let sign = adapter
        .local_proposal_ready(proposal_tag, proposal.manifest, &durable, &validated)
        .expect("submit local proposal")
        .into_effects();
    let tag = match sign.as_slice() {
        [
            AdapterEffect::Sign {
                tag,
                request: SignRequest::Proposal(proposal),
            },
        ] => {
            assert!(proposal.signature.is_empty());
            *tag
        }
        effects => panic!("unexpected local proposal effects: {effects:?}"),
    };
    assert_eq!(adapter.wal.recovered_records().len(), 1);

    let effects = adapter
        .signature_completed(tag, vec![0xD1; 96])
        .expect("sign local proposal")
        .into_effects();
    assert!(matches!(
        effects.as_slice(),
        [
            AdapterEffect::Broadcast(wire::ConsensusMessageV2 {
                payload: wire::ConsensusMessageV2Payload::Proposal(_),
                ..
            }),
            AdapterEffect::Sign {
                request: SignRequest::Vote(_),
                ..
            }
        ]
    ));
    assert_eq!(adapter.wal.recovered_records().len(), 2);
    assert_eq!(adapter.reducer.durable_state().last_id().get(), 2);
}

#[test]
fn local_proposal_commitment_conflict_is_transactional() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_leader_test_adapter(&directory);
    let proposed_subject = subject(0x7b);
    let leader = adapter.wire_context.leader(0);
    let proposal = proposal_payload(&adapter.wire_context, leader, proposed_subject);
    let manifest = proposal.manifest;
    let (durable, validated) = validated_receipts_for_manifest(&adapter.wire_context, &manifest);
    let round = reducer::Round::new(manifest.round.height, manifest.round.view);
    let core_subject = reducer::Subject::new(Hash::new(manifest.subject.encode()).into());
    let conflicting = execution_commitment(0x7c);
    assert_ne!(conflicting, validated.execution_commitment());
    adapter
        .registry
        .register_execution_commitment(round, core_subject, conflicting)
        .expect("pre-bind a conflicting authenticated commitment");

    let subjects_before = adapter.registry.subjects.clone();
    let manifests_before = adapter.registry.manifests.clone();
    let commitments_before = adapter.registry.execution_commitments.clone();
    let active_before = adapter.active_subject;
    let reducer_before = adapter.reducer.clone();
    let wal_len_before = adapter.wal.recovered_records().len();

    assert!(matches!(
        adapter.local_proposal_ready(adapter.current_tag(), manifest, &durable, &validated,),
        Err(AdapterError::ConflictingExecutionCommitment)
    ));
    assert_eq!(adapter.registry.subjects, subjects_before);
    assert_eq!(adapter.registry.manifests, manifests_before);
    assert_eq!(adapter.registry.execution_commitments, commitments_before);
    assert_eq!(adapter.active_subject, active_before);
    assert_eq!(adapter.reducer, reducer_before);
    assert_eq!(adapter.wal.recovered_records().len(), wal_len_before);
}

#[test]
fn post_decision_selected_lifecycles_cannot_reopen_the_reclaimed_owner_epoch() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_leader_test_adapter(&directory);

    let decided_subject = subject(0x7c);
    let (manifest, durable, validated, decision) =
        decision_fixture(&adapter, decided_subject, 0x7c);
    install_decision(&mut adapter, &decision);
    assert!(adapter.serviced_candidates.is_empty());
    assert!(adapter.durable_serviced_candidates.is_empty());
    assert!(adapter.producer_continuations.is_empty());
    assert!(adapter.durable_producer_continuations.is_empty());
    let reclaimed_snapshot = std::fs::read(adapter.serviced_candidate_store_path_for_test())
        .expect("read reclaimed owner snapshot");

    adapter
        .bind_selected_producer_lifecycle(Hash::new(b"post-Decision validated body"), 1)
        .expect("bind post-Decision validation lifecycle");
    let applied = adapter
        .local_proposal_ready(adapter.current_tag(), manifest, &durable, &validated)
        .expect("service selected post-Decision validation without a producer owner");
    adapter.clear_selected_producer_lifecycle();
    let apply_tag = exact_decision_apply_tag(&applied, decided_subject, &decision);
    assert!(applied.producer_handoff().is_none());

    adapter
        .bind_selected_producer_lifecycle(Hash::new(b"post-Decision application"), 2)
        .expect("bind post-Decision application lifecycle");
    let completed = adapter
        .application_completed(apply_tag, decided_subject)
        .expect("service selected post-Decision application completion");
    adapter.clear_selected_producer_lifecycle();
    assert_eq!(completed.disposition(), reducer::StepDisposition::Applied);
    assert!(completed.effects().is_empty());
    assert!(completed.producer_handoff().is_none());

    assert!(adapter.serviced_candidates_decision_reclaimed);
    assert!(adapter.serviced_candidates.is_empty());
    assert!(adapter.durable_serviced_candidates.is_empty());
    assert!(adapter.producer_continuations.is_empty());
    assert!(adapter.durable_producer_continuations.is_empty());
    assert!(adapter.restored_dormant_producer_continuations.is_empty());
    assert!(adapter.deferred_producer_continuations.is_empty());
    assert!(adapter.pending_producer_handoffs.is_empty());
    assert_eq!(
        std::fs::read(adapter.serviced_candidate_store_path_for_test())
            .expect("reread reclaimed owner snapshot"),
        reclaimed_snapshot,
        "post-Decision service cannot republish or mutate the reclaimed owner epoch"
    );
}

#[test]
fn exact_local_completion_after_decision_reports_body_validated_progress() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_leader_test_adapter(&directory);
    let predecision_a = unowned_body_event(&adapter, 0x79);
    adapter
        .step(predecision_a)
        .expect("service pre-Decision candidate A");
    let predecision_b = unowned_body_event(&adapter, 0x7A);
    adapter
        .step(predecision_b)
        .expect("service pre-Decision candidate B");
    assert_eq!(adapter.serviced_candidate_count_for_test(), 2);
    assert_eq!(adapter.durable_serviced_candidates.len(), 2);
    let decided_subject = subject(0x7d);
    let (manifest, durable, validated, decision) =
        decision_fixture(&adapter, decided_subject, 0x7d);
    install_decision(&mut adapter, &decision);
    assert_eq!(
        adapter.serviced_candidate_count_for_test(),
        0,
        "durable Decision reclaims the complete candidate-service epoch, including its triggering occurrence"
    );

    let applied = adapter
        .local_proposal_ready(adapter.current_tag(), manifest, &durable, &validated)
        .expect("transfer trusted local validation to the Decision");
    let apply_tag = exact_decision_apply_tag(&applied, decided_subject, &decision);
    assert!(matches!(
        adapter.status().expect("liveness snapshot").liveness.last_progress,
        Some(wire::SumeragiV2ProgressTransitionStatus {
            round,
            transition: wire::SumeragiV2ProgressTransition::BodyValidated,
            ..
        }) if round == decision.round
    ));
    assert_eq!(
        adapter.serviced_candidate_count_for_test(),
        0,
        "post-Decision application progress cannot resurrect candidate tombstones"
    );
    let completed = adapter
        .application_completed(apply_tag, decided_subject)
        .expect("retire the exact Decision application lifecycle");
    assert_eq!(completed.disposition(), reducer::StepDisposition::Applied);
    assert!(completed.effects().is_empty());
    for attempt in 0..3 {
        let retransmit = adapter
            .retransmit_elapsed(adapter.current_tag())
            .unwrap_or_else(|error| panic!("post-drain retransmission {attempt}: {error}"));
        assert!(
            retransmit.effects().is_empty(),
            "a drained exact Decision lifecycle cannot recreate physical Fetch/Store/Validate/Apply work: {:?}",
            retransmit.effects()
        );
    }
    assert!(adapter.deferred_completions.is_empty());
    assert!(adapter.durable_serviced_candidates.is_empty());
    assert_eq!(
        adapter.serviced_candidate_count_for_test(),
        0,
        "monotone applied state, not a recycled dormant ordinal or tombstone, suppresses resurrection"
    );
}

#[test]
fn busy_local_completion_during_decision_wal_reaches_apply_once() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_leader_test_adapter(&directory);
    let decided_subject = subject(0x7e);
    let (manifest, durable, validated, decision) =
        decision_fixture(&adapter, decided_subject, 0x7e);
    let (decision_tag, pending_decision) = stage_decision_persistence(&mut adapter, &decision);

    let busy = adapter
        .local_proposal_ready(decision_tag, manifest, &durable, &validated)
        .expect("Busy boundary retains the trusted local completion");
    assert_eq!(
        busy.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    assert!(busy.effects().is_empty());
    assert_eq!(adapter.deferred_completions.len(), 1);

    let decision_effects = adapter
        .drive_effects(pending_decision.into_effects())
        .expect("fsync and acknowledge the Decision WAL record");
    assert!(matches!(
        decision_effects.as_slice(),
        [AdapterEffect::FetchBody {
            subject,
            certificate: Some(certificate),
            ..
        }] if *subject == decided_subject && certificate == &decision
    ));
    let completion_effects = adapter
        .drain_deferred()
        .expect("fairly service the Busy-deferred completion");
    assert!(matches!(
        completion_effects.as_slice(),
        [AdapterEffect::Apply {
            subject,
            certificate,
            ..
        }] if *subject == decided_subject && certificate == &decision
    ));
    assert!(adapter.deferred_completions.is_empty());
    assert!(
        adapter
            .drain_deferred()
            .expect("completion cannot be applied twice")
            .is_empty()
    );
}

#[test]
fn busy_deferred_input_blocks_terminal_readiness_until_serviced() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_leader_test_adapter(&directory);
    let decided_subject = subject(0x7f);
    let (manifest, durable, validated, decision) =
        decision_fixture(&adapter, decided_subject, 0x7f);
    let (decision_tag, pending_decision) = stage_decision_persistence(&mut adapter, &decision);

    let busy_completion = adapter
        .local_proposal_ready(decision_tag, manifest.clone(), &durable, &validated)
        .expect("retain the trusted completion across the Busy fence");
    assert_eq!(
        busy_completion.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    let terminal_vote = wire::Vote {
        round: manifest.round,
        proposal_round: manifest.round,
        phase: wire::GlobalPhase::Prepare,
        subject: decided_subject,
        execution_commitment: validated.execution_commitment(),
        signer: 3,
        signature: vec![0x80; 96],
    };
    let busy_vote = adapter
        .receive_authenticated(AuthenticatedConsensusMessage::for_test(
            wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::Vote(terminal_vote)),
        ))
        .expect("retain authenticated ingress across the Busy fence");
    assert_eq!(
        busy_vote.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    assert_eq!(adapter.deferred_completions.len(), 1);
    assert_eq!(adapter.deferred_inputs.len(), 1);

    let decision_effects = adapter
        .drive_effects(pending_decision.into_effects())
        .expect("fsync and acknowledge the Decision WAL record");
    assert!(matches!(
        decision_effects.as_slice(),
        [AdapterEffect::FetchBody { subject, .. }] if *subject == decided_subject
    ));
    let completion_effects = adapter
        .drain_deferred()
        .expect("service the retained completion first");
    assert!(matches!(
        completion_effects.as_slice(),
        [AdapterEffect::Apply { subject, .. }] if *subject == decided_subject
    ));
    assert!(adapter.deferred_completions.is_empty());
    assert_eq!(adapter.deferred_inputs.len(), 1);

    let applied = adapter
        .application_completed(decision_tag, decided_subject)
        .expect("acknowledge exact decision application");
    assert_eq!(applied.disposition(), reducer::StepDisposition::Applied);
    assert!(applied.effects().is_empty());
    assert!(adapter.reducer.ready_to_finish());
    assert!(adapter.deferred_work_is_serviceable());
    assert!(
        !adapter.ready_to_finish(),
        "adapter-owned Busy debt must block terminal height rollover"
    );

    assert!(
        adapter
            .drain_deferred()
            .expect("retire the authenticated terminal vote")
            .is_empty()
    );
    assert!(adapter.deferred_inputs.is_empty());
    assert!(adapter.ready_to_finish());
}

#[test]
fn saturated_normal_lane_retains_exact_local_proposal_completion() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_leader_test_adapter(&directory);

    let proposed_subject = subject(0x81);
    let leader = adapter.wire_context.leader(0);
    let proposal = proposal_payload(&adapter.wire_context, leader, proposed_subject);
    let manifest = proposal.manifest;
    let (durable, validated) = validated_receipts_for_manifest(&adapter.wire_context, &manifest);
    let evidence = BodyPipelineCompletionEvidence::LocalProposalReady {
        manifest: manifest.clone(),
        durable_receipt: durable.clone(),
        validated_receipt: validated.clone(),
    };
    let proposal_tag = adapter.current_tag();
    let sign = adapter
        .local_proposal_ready(proposal_tag, manifest.clone(), &durable, &validated)
        .expect("persist the local proposal before signing")
        .into_effects();
    let sign_tag = match sign.as_slice() {
        [
            AdapterEffect::Sign {
                tag,
                request: SignRequest::Proposal(_),
            },
        ] => *tag,
        effects => panic!("unexpected local proposal effects: {effects:?}"),
    };

    let deferred_vote = wire::Vote {
        round: manifest.round,
        proposal_round: manifest.round,
        phase: wire::GlobalPhase::Prepare,
        subject: subject(0x82),
        execution_commitment: execution_commitment(0x82),
        signer: 0,
        signature: vec![0x82; 96],
    };
    let busy = adapter
        .receive_verified(wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::Vote(deferred_vote),
        ))
        .expect("defer normal ingress behind the proposal signature");
    assert_eq!(
        busy.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    saturate_normal_deferred_inputs(&mut adapter);

    let first_retry = adapter
        .local_proposal_ready(proposal_tag, manifest.clone(), &durable, &validated)
        .expect("trusted local completion bypasses saturated normal ingress");
    assert_eq!(
        first_retry.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    assert_eq!(adapter.deferred_inputs.len(), MAX_DEFERRED_INPUTS);
    assert_eq!(
        adapter.deferred_body_pipeline_completion_ownership(proposal_tag, &evidence),
        (1, 1),
        "the full manifest and both receipts have exactly one completion owner"
    );
    assert!(matches!(
        adapter.deferred_completions.front(),
        Some(DeferredInput {
            event: reducer::Event::LocalProposalReady { .. },
            priority: DeferredPriority::Completion,
            ..
        })
    ));
    let first_completion_ordinal = adapter
        .deferred_completions
        .front()
        .expect("first completion retains an exact owner")
        .admission_ordinal;
    let next_ordinal_before_duplicate = adapter.deferred_admission_ordinals.next_for_test();

    let exact_retry = adapter
        .local_proposal_ready(proposal_tag, manifest, &durable, &validated)
        .expect("an exact retry coalesces with its existing owner");
    assert_eq!(
        exact_retry.disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
    );
    assert_eq!(adapter.deferred_inputs.len(), MAX_DEFERRED_INPUTS);
    assert_eq!(
        adapter.deferred_body_pipeline_completion_ownership(proposal_tag, &evidence),
        (1, 1),
        "an exact retry cannot duplicate completion ownership"
    );
    assert_eq!(
        adapter
            .deferred_completions
            .front()
            .expect("duplicate retains the original owner")
            .admission_ordinal,
        first_completion_ordinal,
        "an exact duplicate must not mint or reset its admission ordinal"
    );
    assert_eq!(
        adapter.deferred_admission_ordinals.next_for_test(),
        next_ordinal_before_duplicate,
        "duplicate coalescing must not consume an actor ordinal"
    );

    let completed = adapter
        .signature_completed(sign_tag, vec![0x81; 96])
        .expect("signature completion drains the retained proposal retry")
        .into_effects();
    assert!(completed.iter().any(|effect| matches!(
        effect,
        AdapterEffect::Broadcast(wire::ConsensusMessageV2 {
            payload: wire::ConsensusMessageV2Payload::Proposal(_),
            ..
        })
    )));
    let prepare_sign_tag = completed
        .iter()
        .find_map(|effect| match effect {
            AdapterEffect::Sign {
                tag,
                request: SignRequest::Vote(vote),
            } if vote.phase == wire::GlobalPhase::Prepare && vote.subject == proposed_subject => {
                Some(*tag)
            }
            _ => None,
        })
        .expect("proposal completion opens its serialized Prepare signature");
    assert_eq!(
        adapter.deferred_body_pipeline_completion_ownership(proposal_tag, &evidence),
        (1, 1),
        "the retry remains owned while the causally next signature is outstanding"
    );
    assert_eq!(adapter.deferred_inputs.len(), MAX_DEFERRED_INPUTS);

    let prepare_completed = adapter
        .signature_completed(prepare_sign_tag, vec![0x82; 96])
        .expect("Prepare signature releases all deferred reducer work")
        .into_effects();
    assert!(prepare_completed.iter().any(|effect| matches!(
        effect,
        AdapterEffect::Broadcast(wire::ConsensusMessageV2 {
            payload: wire::ConsensusMessageV2Payload::Vote(vote),
            ..
        }) if vote.phase == wire::GlobalPhase::Prepare
            && vote.subject == proposed_subject
    )));
    assert_eq!(
        adapter.deferred_body_pipeline_completion_ownership(proposal_tag, &evidence),
        (1, 1),
        "signature completion cannot concatenate a second reducer macro-step"
    );
    assert!(adapter.deferred_work_is_serviceable());
    assert!(
        adapter
            .drain_deferred()
            .expect("service the retained local completion in its own turn")
            .is_empty()
    );
    assert_eq!(
        adapter.deferred_body_pipeline_completion_ownership(proposal_tag, &evidence),
        (0, 0),
        "one explicit deferred turn retires the sole completion owner"
    );
    assert!(adapter.deferred_inputs.len() <= MAX_DEFERRED_INPUTS);
    assert!(adapter.ingress_ready());
    assert!(!adapter.fail_closed);
}

#[test]
fn replay_resigns_a_durable_proposal_before_prepare() {
    let directory = TempDir::new().expect("temporary directory");
    {
        let mut adapter = open_leader_test_adapter(&directory);
        persist_proposal_intent(&mut adapter, subject(10));
    }

    let (adapter, startup) = open_test_as_leader(&directory).expect("replay leader");
    assert!(adapter.ingress_ready());
    assert!(matches!(
        startup.as_slice(),
        [AdapterEffect::Sign {
            request: SignRequest::Proposal(_),
            ..
        }]
    ));
    assert_eq!(adapter.reducer.durable_state().last_id().get(), 1);
}

#[test]
fn proposal_signed_callback_is_restart_scoped_before_control_delivery() {
    let directory = TempDir::new().expect("temporary directory");
    let proposal_signature = vec![0xD1; 96];
    {
        let mut adapter = open_leader_test_adapter(&directory);
        let proposed_subject = subject(0xA8);
        let proposal = proposal(
            &adapter.wire_context,
            adapter.wire_context.leader(0),
            proposed_subject,
        );
        let wire::ConsensusMessageV2Payload::Proposal(proposal) = proposal.payload else {
            unreachable!("proposal fixture")
        };
        let (durable, validated) =
            validated_receipts_for_manifest(&adapter.wire_context, &proposal.manifest);
        let sign = adapter
            .local_proposal_ready(
                adapter.current_tag(),
                proposal.manifest,
                &durable,
                &validated,
            )
            .expect("persist proposal intent before signing");
        let sign_tag = match sign.effects() {
            [
                AdapterEffect::Sign {
                    tag,
                    request: SignRequest::Proposal(_),
                },
            ] => *tag,
            effects => panic!("unexpected proposal sign effects: {effects:?}"),
        };
        let retained = adapter.serviced_candidate_count_for_test();
        let signed = adapter
            .signature_completed(sign_tag, proposal_signature.clone())
            .expect("complete proposal signature before simulated control loss");
        assert!(signed.effects().iter().any(|effect| matches!(
            effect,
            AdapterEffect::Broadcast(wire::ConsensusMessageV2 {
                payload: wire::ConsensusMessageV2Payload::Proposal(_),
                ..
            })
        )));
        assert!(signed.effects().iter().any(|effect| matches!(
            effect,
            AdapterEffect::Sign {
                request: SignRequest::Vote(vote),
                ..
            } if vote.phase == wire::GlobalPhase::Prepare
        )));
        assert_eq!(
            adapter.serviced_candidate_count_for_test(),
            retained,
            "a Signed callback is not a durable candidate tombstone"
        );
        // Drop both returned controls: the WAL contains ProposalIntent and
        // PrepareIntent, while neither broadcast reached transport.
    }

    let (mut recovered, startup) = reopen_leader_test(&directory).expect("recover leader adapter");
    let proposal_tag = match startup.as_slice() {
        [
            AdapterEffect::Sign {
                tag,
                request: SignRequest::Proposal(_),
            },
        ] => *tag,
        effects => panic!("unexpected recovered proposal frontier: {effects:?}"),
    };
    let retained = recovered.serviced_candidate_count_for_test();
    let replayed = recovered
        .signature_completed(proposal_tag, proposal_signature)
        .expect("new generation accepts the replay-issued proposal callback");
    assert!(replayed.effects().iter().any(|effect| matches!(
        effect,
        AdapterEffect::Broadcast(wire::ConsensusMessageV2 {
            payload: wire::ConsensusMessageV2Payload::Proposal(_),
            ..
        })
    )));
    let prepare_tag = replayed
        .effects()
        .iter()
        .find_map(|effect| match effect {
            AdapterEffect::Sign {
                tag,
                request: SignRequest::Vote(vote),
            } if vote.phase == wire::GlobalPhase::Prepare => Some(*tag),
            _ => None,
        })
        .expect("recovered proposal releases its durable Prepare signature");
    assert_eq!(recovered.serviced_candidate_count_for_test(), retained);
    let prepare_signature = vec![0xD2; 96];
    let prepared = recovered
        .signature_completed(prepare_tag, prepare_signature.clone())
        .expect("complete replayed Prepare signature");
    assert!(prepared.effects().iter().any(|effect| matches!(
        effect,
        AdapterEffect::Broadcast(wire::ConsensusMessageV2 {
            payload: wire::ConsensusMessageV2Payload::Vote(vote),
            ..
        }) if vote.phase == wire::GlobalPhase::Prepare
    )));
    assert_eq!(
        recovered
            .signature_completed(prepare_tag, prepare_signature)
            .expect("same-episode duplicate is reducer-idempotent")
            .disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::NoMatchingWork)
    );
}

#[test]
fn vote_signed_callback_is_restart_scoped_before_control_delivery() {
    let directory = TempDir::new().expect("temporary directory");
    let vote_signature = vec![0xE1; 96];
    let prepared_subject = subject(0xA9);
    {
        let mut adapter = open_test_adapter(&directory);
        let proposer = adapter.status().expect("status").leader;
        let message = proposal(&adapter.wire_context, proposer, prepared_subject);
        let (tag, manifest) = receive_proposal_fetch(&mut adapter, message);
        let round = manifest.round;
        adapter
            .body_available(tag, manifest)
            .expect("make remote body available");
        let receipt = durable_body_receipt(&adapter, round, prepared_subject);
        adapter
            .body_stored(tag, round, prepared_subject, &receipt)
            .expect("acknowledge durable body");
        let validated = ValidatedBodyReceipt::for_test(receipt);
        let sign = adapter
            .validation_succeeded(tag, round, prepared_subject, &validated)
            .expect("persist Prepare intent");
        let sign_tag = match sign.effects() {
            [
                AdapterEffect::Sign {
                    tag,
                    request: SignRequest::Vote(vote),
                },
            ] if vote.phase == wire::GlobalPhase::Prepare => *tag,
            effects => panic!("unexpected Prepare sign effects: {effects:?}"),
        };
        let retained = adapter.serviced_candidate_count_for_test();
        let signed = adapter
            .signature_completed(sign_tag, vote_signature.clone())
            .expect("complete Prepare signature before simulated transport loss");
        assert!(signed.effects().iter().any(|effect| matches!(
            effect,
            AdapterEffect::Broadcast(wire::ConsensusMessageV2 {
                payload: wire::ConsensusMessageV2Payload::Vote(vote),
                ..
            }) if vote.phase == wire::GlobalPhase::Prepare
        )));
        assert_eq!(adapter.serviced_candidate_count_for_test(), retained);
    }

    let (mut recovered, startup) = reopen_test(&directory).expect("recover adapter");
    let sign_tag = match startup.as_slice() {
        [
            AdapterEffect::Sign {
                tag,
                request: SignRequest::Vote(vote),
            },
        ] if vote.phase == wire::GlobalPhase::Prepare && vote.subject == prepared_subject => *tag,
        effects => panic!("unexpected recovered Prepare frontier: {effects:?}"),
    };
    let signed = recovered
        .signature_completed(sign_tag, vote_signature.clone())
        .expect("new generation accepts the replay-issued Prepare callback");
    assert!(signed.effects().iter().any(|effect| matches!(
        effect,
        AdapterEffect::Broadcast(wire::ConsensusMessageV2 {
            payload: wire::ConsensusMessageV2Payload::Vote(vote),
            ..
        }) if vote.phase == wire::GlobalPhase::Prepare
            && vote.subject == prepared_subject
    )));
    assert_eq!(
        recovered
            .signature_completed(sign_tag, vote_signature)
            .expect("same-episode duplicate is reducer-idempotent")
            .disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::NoMatchingWork)
    );
}

#[test]
fn timeout_signed_callback_is_restart_scoped_before_control_delivery() {
    let directory = TempDir::new().expect("temporary directory");
    let timeout_signature = vec![0xF1; 96];
    {
        let mut adapter = open_test_adapter(&directory);
        let sign = adapter
            .timeout_elapsed(adapter.current_tag())
            .expect("persist Timeout intent");
        let sign_tag = match sign.effects() {
            [
                AdapterEffect::Sign {
                    tag,
                    request: SignRequest::TimeoutVote(_),
                },
            ] => *tag,
            effects => panic!("unexpected Timeout sign effects: {effects:?}"),
        };
        let retained = adapter.serviced_candidate_count_for_test();
        let signed = adapter
            .signature_completed(sign_tag, timeout_signature.clone())
            .expect("complete Timeout signature before simulated transport loss");
        assert!(signed.effects().iter().any(|effect| matches!(
            effect,
            AdapterEffect::Broadcast(wire::ConsensusMessageV2 {
                payload: wire::ConsensusMessageV2Payload::TimeoutVote(_),
                ..
            })
        )));
        assert_eq!(adapter.serviced_candidate_count_for_test(), retained);
    }

    let (mut recovered, startup) = reopen_test(&directory).expect("recover adapter");
    let sign_tag = match startup.as_slice() {
        [
            AdapterEffect::Sign {
                tag,
                request: SignRequest::TimeoutVote(_),
            },
        ] => *tag,
        effects => panic!("unexpected recovered Timeout frontier: {effects:?}"),
    };
    let signed = recovered
        .signature_completed(sign_tag, timeout_signature.clone())
        .expect("new generation accepts the replay-issued Timeout callback");
    assert!(signed.effects().iter().any(|effect| matches!(
        effect,
        AdapterEffect::Broadcast(wire::ConsensusMessageV2 {
            payload: wire::ConsensusMessageV2Payload::TimeoutVote(_),
            ..
        })
    )));
    assert_eq!(
        recovered
            .signature_completed(sign_tag, timeout_signature)
            .expect("same-episode duplicate is reducer-idempotent")
            .disposition(),
        reducer::StepDisposition::Ignored(reducer::IgnoreReason::NoMatchingWork)
    );
}

#[test]
fn deferred_adapter_replay_with_startup_effects_publishes_no_status() {
    let _guard = crate::sumeragi::status::rbc_status_test_guard();
    crate::sumeragi::status::clear_v2_status();
    let directory = TempDir::new().expect("temporary directory");
    {
        let mut adapter = open_leader_test_adapter(&directory);
        persist_proposal_intent(&mut adapter, subject(10));
    }

    crate::sumeragi::status::clear_v2_status();
    let context = context();
    let leader = context.leader(0);
    let (mut adapter, startup) = SumeragiV2Adapter::open_deferred_status(
        directory.path().join("leader-safety.wal"),
        verified_genesis(context),
        Some(leader),
        reducer::Generation::new(1),
        [0x22; 32],
        fingerprints(),
        deferred_admission_ordinals(),
    )
    .expect("replay leader without publishing status");
    assert!(matches!(
        startup.as_slice(),
        [AdapterEffect::Sign {
            request: SignRequest::Proposal(_),
            ..
        }]
    ));
    assert!(
        crate::sumeragi::status::v2_status().is_none(),
        "nonempty startup work must not publish the prepared successor"
    );
    let prepared = adapter
        .successor_activation_status()
        .expect("prepare reducer-owned activation snapshot");
    assert_eq!(prepared.height, 1);
    assert!(matches!(
        prepared.liveness.last_progress,
        Some(wire::SumeragiV2ProgressTransitionStatus {
            transition: wire::SumeragiV2ProgressTransition::SuccessorHeightActivated,
            ..
        })
    ));
    assert!(
        crate::sumeragi::status::v2_status().is_none(),
        "snapshot construction must remain separate from publication"
    );
    crate::sumeragi::status::clear_v2_status();
}

#[test]
#[allow(clippy::too_many_lines)]
fn capacity_bypass_records_follow_current_lock_and_timeout_view() {
    let directory = TempDir::new().expect("temporary directory");
    let mut adapter = open_test_adapter(&directory);

    let install_lock = |adapter: &mut SumeragiV2Adapter, marker: u8| {
        let locked_subject = subject(marker);
        let locked_execution_commitment = execution_commitment(marker);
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
            aggregate_signature: vec![marker; 96],
        };
        let core_context = adapter.reducer.context().clone();
        let prepare = adapter
            .registry
            .qc_to_core(&wire_prepare, &adapter.wire_context)
            .expect("register lock certificate");
        let local_validator = adapter
            .registry
            .validator_id(0)
            .expect("local fixture validator");
        let vote = reducer::Vote::new(
            core_context.id(),
            prepare.round(),
            reducer::Phase::Commit,
            prepare.subject(),
            local_validator,
        );
        adapter.reducer = reducer::Reducer::recover(
            core_context,
            Some(local_validator),
            reducer::Generation::new(u64::from(marker)),
            [reducer::WalEntry::new(
                reducer::PersistenceId::new(1),
                reducer::WalRecord::LockAndCommit { prepare, vote },
            )],
        )
        .expect("recover durable lock fixture");
        (wire_round, locked_subject, locked_execution_commitment)
    };
    let admit_locked_roster =
        |adapter: &mut SumeragiV2Adapter,
         wire_round: wire::ConsensusRound,
         locked_subject: wire::BlockSubject,
         locked_execution_commitment: wire::ExecutionCommitment| {
            let roster_len = adapter.wire_context.roster.len();
            for signer in 0..roster_len {
                let signer = u32::try_from(signer).expect("fixture signer index fits u32");
                let payload = wire::ConsensusMessageV2Payload::Vote(wire::Vote {
                    round: wire_round,
                    proposal_round: wire_round,
                    phase: wire::GlobalPhase::Commit,
                    subject: locked_subject,
                    execution_commitment: locked_execution_commitment,
                    signer,
                    signature: vec![u8::try_from(signer).expect("small fixture signer")],
                });
                let (outcome, admission) = adapter
                    .admit_authenticated_payload(&payload)
                    .expect("exact lock bypasses ordinary capacity");
                assert!(outcome.is_none());
                let admission = admission.expect("lock vote owns a capacity-bypass record");
                assert!(
                    adapter
                        .ingress_equivocations
                        .get(&admission.key)
                        .expect("inserted lock admission")
                        .capacity_bypass
                );
                adapter.record_ingress_delivery(admission);
            }
        };
    let admit_timeout_roster = |adapter: &mut SumeragiV2Adapter,
                                wire_round: wire::ConsensusRound| {
        let roster_len = adapter.wire_context.roster.len();
        for signer in 0..roster_len {
            let signer = u32::try_from(signer).expect("fixture signer index fits u32");
            let payload = wire::ConsensusMessageV2Payload::TimeoutVote(wire::TimeoutVote {
                round: wire_round,
                highest_prepare_qc: None,
                signer,
                signature: vec![0xE0 ^ u8::try_from(signer).expect("small fixture signer")],
            });
            let (outcome, admission) = adapter
                .admit_authenticated_payload(&payload)
                .expect("retained TimeoutVote bypasses ordinary capacity");
            assert!(outcome.is_none());
            let admission = admission.expect("TimeoutVote owns a capacity-bypass record");
            assert!(
                adapter
                    .ingress_equivocations
                    .get(&admission.key)
                    .expect("inserted TimeoutVote admission")
                    .capacity_bypass
            );
            adapter.record_ingress_delivery(admission);
        }
    };

    let first_lock = install_lock(&mut adapter, 0xDB);
    let ordinary_round = first_lock.0;
    for index in 0..MAX_INGRESS_SEMANTIC_KEYS {
        let proposer = u32::try_from(index).expect("semantic table bound fits u32");
        adapter.ingress_equivocations.insert(
            IngressSemanticKey::Proposal {
                round: ordinary_round,
                proposer,
            },
            IngressEquivocationRecord {
                fingerprint: IngressFingerprint::Proposal(Hash::new(index.to_le_bytes())),
                equivocation_reported: false,
                capacity_bypass: false,
                admitted_at: Instant::now(),
            },
        );
    }
    admit_locked_roster(&mut adapter, first_lock.0, first_lock.1, first_lock.2);
    let roster_len = adapter.wire_context.roster.len();
    admit_timeout_roster(&mut adapter, first_lock.0);
    let adjacent_timeout_round = wire::ConsensusRound {
        view: first_lock.0.view + reducer::FUTURE_TIMEOUT_VOTE_LOOKAHEAD,
        ..first_lock.0
    };
    admit_timeout_roster(&mut adapter, adjacent_timeout_round);
    assert_eq!(
        adapter.ingress_equivocations.len(),
        semantic_ingress_capacity(roster_len),
        "ordinary, exact-lock, and bounded TimeoutVote owners realize the complete live semantic bound"
    );
    let ingress = adapter
        .adapter_queue_statuses()
        .into_iter()
        .find(|queue| queue.queue == wire::SumeragiV2QueueKind::Ingress)
        .expect("ingress queue status");
    assert_eq!(
        usize::try_from(ingress.depth).unwrap(),
        semantic_ingress_capacity(roster_len)
    );
    assert_eq!(
        usize::try_from(ingress.capacity).unwrap(),
        semantic_ingress_capacity(roster_len)
    );
    assert_eq!(
        adapter
            .ingress_equivocations
            .values()
            .filter(|record| record.capacity_bypass)
            .count(),
        roster_len * 3
    );
    let same_view_equivocations = adapter.ingress_equivocations.clone();
    let same_view_deliveries = adapter.ingress_deliveries.clone();
    adapter.prune_ingress_records();
    assert_eq!(adapter.ingress_equivocations, same_view_equivocations);
    assert_eq!(adapter.ingress_deliveries, same_view_deliveries);

    // The following lock-replacement half isolates durable-lock retention;
    // view-advance retirement for these TimeoutVote owners is exercised by
    // `full_normal_deferred_lane_cannot_drop_absolute_timeout`.
    adapter
        .ingress_equivocations
        .retain(|key, _| !matches!(key, IngressSemanticKey::TimeoutVote { .. }));
    adapter
        .ingress_deliveries
        .retain(|key, _| !matches!(key, IngressSemanticKey::TimeoutVote { .. }));
    assert_eq!(
        adapter.ingress_equivocations.len(),
        MAX_INGRESS_SEMANTIC_KEYS + roster_len
    );

    let second_lock = install_lock(&mut adapter, 0xDC);
    adapter.prune_ingress_records();
    assert_eq!(
        adapter.ingress_equivocations.len(),
        MAX_INGRESS_SEMANTIC_KEYS
    );
    assert!(
        adapter
            .ingress_equivocations
            .values()
            .all(|record| !record.capacity_bypass)
    );
    assert!(adapter.ingress_deliveries.is_empty());

    admit_locked_roster(&mut adapter, second_lock.0, second_lock.1, second_lock.2);
    assert_eq!(
        adapter.ingress_equivocations.len(),
        MAX_INGRESS_SEMANTIC_KEYS + roster_len,
        "capacity-bypass records from successive locks cannot accumulate"
    );
    assert_eq!(
        adapter
            .ingress_equivocations
            .values()
            .filter(|record| record.capacity_bypass)
            .count(),
        roster_len
    );
    let ingress = adapter
        .adapter_queue_statuses()
        .into_iter()
        .find(|queue| queue.queue == wire::SumeragiV2QueueKind::Ingress)
        .expect("ingress queue status after lock advance");
    assert!(ingress.depth <= ingress.capacity);
}
