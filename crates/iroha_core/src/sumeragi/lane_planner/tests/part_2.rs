#[test]
fn lane_payload_ownership_is_sorted_independent_of_subject_input_order() {
    let routing = routing_for_lane_dataspaces(&[(1, 11), (2, 22)]);
    let validators = standard_lane_validators();
    let domains = plan_lane_consensus_domains(
        &routing,
        &accepted_schedule(&[0, 1]),
        &[
            committee(1, 11, validators.clone(), None),
            committee(2, 22, validators, None),
        ],
        "permissioned",
    )
    .expect("lane consensus domains");
    let subjects =
        plan_lane_block_subjects(&domains, &tx_hashes(2), 3, 4).expect("lane block subjects");
    let mut reversed_subjects = subjects.clone();
    reversed_subjects.reverse();

    let ownerships = plan_lane_payload_ownership(&subjects).expect("lane payload ownership");
    let reversed_ownerships =
        plan_lane_payload_ownership(&reversed_subjects).expect("reversed ownership");

    assert_eq!(
        ownerships
            .iter()
            .map(|ownership| ownership.lane_id)
            .collect::<Vec<_>>(),
        vec![LaneId::new(1), LaneId::new(2)]
    );
    assert_eq!(
        ownerships
            .iter()
            .map(|ownership| {
                (
                    ownership.payload_ownership_hash,
                    ownership.rbc_instance_hash,
                )
            })
            .collect::<Vec<_>>(),
        reversed_ownerships
            .iter()
            .map(|ownership| {
                (
                    ownership.payload_ownership_hash,
                    ownership.rbc_instance_hash,
                )
            })
            .collect::<Vec<_>>()
    );
}

#[test]
fn lane_payload_ownership_rejects_malformed_subjects() {
    let domains = single_lane_consensus_domains("lane consensus domains");
    let subjects =
        plan_lane_block_subjects(&domains, &tx_hashes(1), 9, 2).expect("lane block subjects");
    let mut malformed = subjects[0].clone();

    malformed.qc_mode_tag = " ".to_string();
    assert_eq!(
        plan_lane_payload_ownership(&[malformed.clone()]),
        Err(LanePayloadOwnershipError::BlankQcModeTag {
            lane_id: LaneId::new(1),
        })
    );

    malformed = subjects[0].clone();
    malformed.accepted_candidate_indices.clear();
    assert_eq!(
        plan_lane_payload_ownership(&[malformed.clone()]),
        Err(LanePayloadOwnershipError::EmptyCandidateSet {
            lane_id: LaneId::new(1),
        })
    );

    malformed = subjects[0].clone();
    malformed.accepted_transaction_hashes.clear();
    assert_eq!(
        plan_lane_payload_ownership(&[malformed.clone()]),
        Err(LanePayloadOwnershipError::CandidateHashCountMismatch {
            lane_id: LaneId::new(1),
            candidate_indices: 1,
            candidate_hashes: 0,
        })
    );

    malformed = subjects[0].clone();
    malformed.accepted_candidate_indices.push(0);
    malformed.accepted_transaction_hashes.push(tx_hash(0xF0));
    assert_eq!(
        plan_lane_payload_ownership(&[malformed.clone()]),
        Err(LanePayloadOwnershipError::DuplicateCandidateIndex {
            lane_id: LaneId::new(1),
            index: 0,
        })
    );

    malformed = subjects[0].clone();
    malformed.subject_hash = Hash::new(b"tampered lane block subject");
    assert_eq!(
        plan_lane_payload_ownership(&[malformed.clone()]),
        Err(LanePayloadOwnershipError::SubjectHashMismatch {
            lane_id: LaneId::new(1),
            expected: subjects[0].subject_hash,
            actual: malformed.subject_hash,
        })
    );

    assert_eq!(
        plan_lane_payload_ownership(&[subjects[0].clone(), subjects[0].clone()]),
        Err(LanePayloadOwnershipError::DuplicateLaneSlot {
            lane_id: LaneId::new(1),
            dataspace_id: DataSpaceId::new(11),
            lane_block_height: 9,
            lane_block_view: 2,
        })
    );
}

#[test]
fn lane_block_subjects_reject_malformed_domains() {
    let domains = single_lane_consensus_domains("lane consensus domains");
    let mut malformed = domains[0].clone();

    malformed.qc_mode_tag = " ".to_string();
    assert_eq!(
        plan_lane_block_subjects(&[malformed.clone()], &tx_hashes(1), 1, 0),
        Err(LaneBlockSubjectError::BlankQcModeTag {
            lane_id: LaneId::new(1),
        })
    );

    malformed = domains[0].clone();
    malformed.accepted_candidate_indices.clear();
    malformed.accepted_candidates = 0;
    assert_eq!(
        plan_lane_block_subjects(&[malformed.clone()], &tx_hashes(1), 1, 0),
        Err(LaneBlockSubjectError::EmptyCandidateSet {
            lane_id: LaneId::new(1),
        })
    );

    malformed = domains[0].clone();
    malformed.accepted_candidates = 2;
    assert_eq!(
        plan_lane_block_subjects(&[malformed.clone()], &tx_hashes(1), 1, 0),
        Err(LaneBlockSubjectError::CandidateCountMismatch {
            lane_id: LaneId::new(1),
            accepted_candidates: 2,
            candidate_indices: 1,
        })
    );

    malformed = domains[0].clone();
    malformed.accepted_candidate_indices.push(0);
    malformed.accepted_candidates = malformed.accepted_candidate_indices.len();
    assert_eq!(
        plan_lane_block_subjects(&[malformed.clone()], &tx_hashes(1), 1, 0),
        Err(LaneBlockSubjectError::DuplicateCandidateIndex {
            lane_id: LaneId::new(1),
            index: 0,
        })
    );

    assert_eq!(
        plan_lane_block_subjects(&[domains[0].clone()], &[], 1, 0),
        Err(LaneBlockSubjectError::CandidateHashIndexOutOfBounds {
            lane_id: LaneId::new(1),
            index: 0,
            candidate_hashes: 0,
        })
    );

    assert_eq!(
        plan_lane_block_subjects(
            &[domains[0].clone(), domains[0].clone()],
            &tx_hashes(1),
            1,
            0
        ),
        Err(LaneBlockSubjectError::DuplicateLaneDomain {
            lane_id: LaneId::new(1),
        })
    );
}

#[test]
fn lane_consensus_domains_use_explicit_quorum() {
    let routing = routing_for_lane_dataspaces(&[(7, 70)]);
    let validators = vec![test_peer(1), test_peer(2), test_peer(3), test_peer(4)];

    let domains = plan_lane_consensus_domains(
        &routing,
        &accepted_schedule(&[0]),
        &[committee(7, 70, validators, Some(3))],
        "npos",
    )
    .expect("lane consensus domains");

    assert_eq!(domains[0].quorum.validator_count, 4);
    assert_eq!(domains[0].quorum.min_quorum, 3);
    assert_eq!(
        domains[0].qc_mode_tag,
        "npos::lane-relay:v1:70:7".to_string()
    );
}

#[test]
fn lane_consensus_domains_reject_noncanonical_explicit_quorum() {
    let routing = routing_for_lane_dataspaces(&[(7, 70)]);
    let validators = vec![test_peer(1), test_peer(2), test_peer(3), test_peer(4)];

    for min_quorum in [1, 2, 4] {
        assert_eq!(
            plan_lane_consensus_domains(
                &routing,
                &accepted_schedule(&[0]),
                &[committee(7, 70, validators.clone(), Some(min_quorum))],
                "npos",
            ),
            Err(LaneConsensusDomainError::InvalidQuorum {
                lane_id: LaneId::new(7),
                validator_count: 4,
                min_quorum,
            }),
            "four-validator lane committees must use canonical 3-of-4 commit quorum"
        );
    }
}

#[test]
fn lane_consensus_domains_ignore_missing_committee_for_deferred_lane() {
    let routing = routing_for_lane_dataspaces(&[(1, 11), (2, 22)]);
    let schedule = mixed_schedule(vec![
        ProposalBatchAction::Accept {
            index: 0,
            exceeds_gas_limit: false,
        },
        ProposalBatchAction::Defer {
            index: 1,
            reason: ProposalDeferralReason::GasLimit,
        },
    ]);

    let domains = plan_lane_consensus_domains(
        &routing,
        &schedule,
        &[committee(1, 11, vec![test_peer(1)], None)],
        "permissioned",
    )
    .expect("lane consensus domains");

    assert_eq!(domains.len(), 1);
    assert_eq!(domains[0].lane_id, LaneId::new(1));
}

#[test]
fn lane_consensus_domains_reject_blank_base_mode_tag() {
    assert_eq!(
        plan_lane_consensus_domains(
            &routing_for_lane_dataspaces(&[(1, 11)]),
            &accepted_schedule(&[0]),
            &[committee(1, 11, vec![test_peer(1)], None)],
            "  ",
        ),
        Err(LaneConsensusDomainError::BlankBaseModeTag)
    );
}

#[test]
fn lane_consensus_domains_reject_action_index_out_of_bounds() {
    assert_eq!(
        plan_lane_consensus_domains(
            &routing_for_lane_dataspaces(&[(1, 11)]),
            &accepted_schedule(&[1]),
            &[committee(1, 11, vec![test_peer(1)], None)],
            "permissioned",
        ),
        Err(LaneConsensusDomainError::ActionIndexOutOfBounds {
            index: 1,
            routing_decisions: 1
        })
    );
}

#[test]
fn lane_consensus_domains_reject_inconsistent_accepted_lane_dataspace() {
    assert_eq!(
        plan_lane_consensus_domains(
            &routing_for_lane_dataspaces(&[(1, 11), (1, 12)]),
            &accepted_schedule(&[0, 1]),
            &[committee(1, 11, vec![test_peer(1)], None)],
            "permissioned",
        ),
        Err(LaneConsensusDomainError::AcceptedLaneDataspaceMismatch {
            lane_id: LaneId::new(1),
            expected: DataSpaceId::new(11),
            actual: DataSpaceId::new(12),
        })
    );
}

#[test]
fn lane_consensus_domains_reject_duplicate_committee() {
    assert_eq!(
        plan_lane_consensus_domains(
            &routing_for_lane_dataspaces(&[(1, 11)]),
            &accepted_schedule(&[0]),
            &[
                committee(1, 11, vec![test_peer(1)], None),
                committee(1, 11, vec![test_peer(2)], None),
            ],
            "permissioned",
        ),
        Err(LaneConsensusDomainError::DuplicateLaneCommittee {
            lane_id: LaneId::new(1)
        })
    );
}

#[test]
fn lane_consensus_domains_reject_missing_committee_for_accepted_lane() {
    assert_eq!(
        plan_lane_consensus_domains(
            &routing_for_lane_dataspaces(&[(1, 11)]),
            &accepted_schedule(&[0]),
            &[],
            "permissioned",
        ),
        Err(LaneConsensusDomainError::MissingLaneCommittee {
            lane_id: LaneId::new(1)
        })
    );
}

#[test]
fn lane_consensus_domains_reject_committee_dataspace_mismatch() {
    assert_eq!(
        plan_lane_consensus_domains(
            &routing_for_lane_dataspaces(&[(1, 11)]),
            &accepted_schedule(&[0]),
            &[committee(1, 12, vec![test_peer(1)], None)],
            "permissioned",
        ),
        Err(LaneConsensusDomainError::CommitteeDataspaceMismatch {
            lane_id: LaneId::new(1),
            expected: DataSpaceId::new(11),
            actual: DataSpaceId::new(12),
        })
    );
}

#[test]
fn lane_consensus_domains_reject_empty_duplicate_and_invalid_quorum_committees() {
    let routing = routing_for_lane_dataspaces(&[(1, 11)]);
    assert_eq!(
        plan_lane_consensus_domains(
            &routing,
            &accepted_schedule(&[0]),
            &[committee(1, 11, Vec::new(), None)],
            "permissioned",
        ),
        Err(LaneConsensusDomainError::EmptyValidatorSet {
            lane_id: LaneId::new(1)
        })
    );

    let duplicate = test_peer(1);
    assert_eq!(
        plan_lane_consensus_domains(
            &routing,
            &accepted_schedule(&[0]),
            &[committee(1, 11, vec![duplicate.clone(), duplicate], None)],
            "permissioned",
        ),
        Err(LaneConsensusDomainError::DuplicateValidator {
            lane_id: LaneId::new(1)
        })
    );

    assert_eq!(
        plan_lane_consensus_domains(
            &routing,
            &accepted_schedule(&[0]),
            &[committee(1, 11, vec![test_peer(1), test_peer(2)], Some(3))],
            "permissioned",
        ),
        Err(LaneConsensusDomainError::InvalidQuorum {
            lane_id: LaneId::new(1),
            validator_count: 2,
            min_quorum: 3,
        })
    );
}
