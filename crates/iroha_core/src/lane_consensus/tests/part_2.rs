#[test]
fn lane_block_session_cache_rejects_conflicting_commit_vote_after_view_change() {
    let (keys, validator_set) = three_validator_set();
    let proposal_a = lane_block_proposal_at_height(&validator_set, 13);
    let proposal_b = conflicting_lane_block_proposal_next_view(proposal_a.clone(), 0x51);
    assert_eq!(
        proposal_a.descriptor.lane_block_height,
        proposal_b.descriptor.lane_block_height
    );
    assert_ne!(
        proposal_a.descriptor.lane_block_view,
        proposal_b.descriptor.lane_block_view
    );
    assert_ne!(proposal_a.proposal_hash, proposal_b.proposal_hash);

    let signer = &keys[0];
    let commit_a = signed_vote(&proposal_a.vote_body(CertPhase::Commit), signer);
    let commit_b_same_signer = signed_vote(&proposal_b.vote_body(CertPhase::Commit), signer);
    let commit_b_other_signer = signed_vote(&proposal_b.vote_body(CertPhase::Commit), &keys[1]);
    let prepare_a_same_signer = signed_vote(&proposal_a.vote_body(CertPhase::Prepare), signer);
    let prepare_a_other_signer = signed_vote(&proposal_a.vote_body(CertPhase::Prepare), &keys[1]);
    let prepare_b_same_signer = signed_vote(&proposal_b.vote_body(CertPhase::Prepare), signer);
    let prepare_b_other_signer = signed_vote(&proposal_b.vote_body(CertPhase::Prepare), &keys[1]);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(proposal_a));
    assert_session_inserted(cache.insert_proposal(proposal_b.clone()));
    assert_session_inserted(cache.insert_vote(
        prepare_a_same_signer.clone(),
        Some(&prepare_a_same_signer.signer),
    ));
    assert_session_inserted(cache.insert_vote(
        prepare_a_other_signer.clone(),
        Some(&prepare_a_other_signer.signer),
    ));
    assert_eq!(
        cache.insert_vote(prepare_b_same_signer, Some(&commit_b_same_signer.signer)),
        Ok(LaneBlockSessionInsertOutcome::Inserted),
        "prepare votes may move to a later lane view before any commit lock is taken"
    );
    assert_session_inserted(cache.insert_vote(
        prepare_b_other_signer.clone(),
        Some(&prepare_b_other_signer.signer),
    ));
    assert_session_inserted(cache.insert_vote(commit_a.clone(), Some(&commit_a.signer)));
    let duplicate_snapshot = cache.clone();
    assert_session_duplicate(cache.insert_vote(commit_a.clone(), Some(&commit_a.signer)));
    assert_eq!(
        cache, duplicate_snapshot,
        "duplicate commit votes must not mutate replay state or signer locks"
    );
    assert_eq!(
        cache.can_accept_vote(&commit_b_same_signer, Some(&commit_b_same_signer.signer)),
        Err(LaneBlockSessionError::ConflictingVote)
    );
    let rejected_snapshot = cache.clone();
    assert_eq!(
        cache.insert_vote(
            commit_b_same_signer.clone(),
            Some(&commit_b_same_signer.signer)
        ),
        Err(LaneBlockSessionError::ConflictingVote),
        "a signer must not commit-vote two payloads for the same lane height"
    );
    assert_eq!(
        cache, rejected_snapshot,
        "rejected commit votes must not mutate replay state or signer locks"
    );
    assert_eq!(
        cache.insert_vote(
            commit_b_other_signer.clone(),
            Some(&commit_b_other_signer.signer)
        ),
        Ok(LaneBlockSessionInsertOutcome::Inserted),
        "other validators remain free to commit the later view"
    );
}

#[test]
fn lane_block_session_cache_rejects_conflicting_commit_qc_with_overlapping_signer() {
    let keys = [
        checked_bls_keypair(1),
        checked_bls_keypair(2),
        checked_bls_keypair(3),
        checked_bls_keypair(4),
    ];
    let mut validator_set = keys.iter().map(peer).collect::<Vec<_>>();
    validator_set.sort();
    let proposal_a = lane_block_proposal_at_height(&validator_set, 13);
    let proposal_b = conflicting_lane_block_proposal_next_view(proposal_a.clone(), 0x61);
    let prepare_body_a = proposal_a.vote_body(CertPhase::Prepare);
    let prepare_votes_a = [
        signed_vote(&prepare_body_a, &keys[0]),
        signed_vote(&prepare_body_a, &keys[1]),
        signed_vote(&prepare_body_a, &keys[2]),
    ];
    let prepare_qc_a =
        aggregate_lane_block_votes_to_qc(prepare_body_a, validator_set.clone(), &prepare_votes_a)
            .expect("first prepare QC");
    let prepare_body_b = proposal_b.vote_body(CertPhase::Prepare);
    let prepare_votes_b = [
        signed_vote(&prepare_body_b, &keys[1]),
        signed_vote(&prepare_body_b, &keys[2]),
        signed_vote(&prepare_body_b, &keys[3]),
    ];
    let prepare_qc_b =
        aggregate_lane_block_votes_to_qc(prepare_body_b, validator_set.clone(), &prepare_votes_b)
            .expect("second prepare QC");
    let commit_body_a = proposal_a.vote_body(CertPhase::Commit);
    let commit_votes_a = [
        signed_vote(&commit_body_a, &keys[0]),
        signed_vote(&commit_body_a, &keys[1]),
        signed_vote(&commit_body_a, &keys[2]),
    ];
    let commit_qc_a =
        aggregate_lane_block_votes_to_qc(commit_body_a, validator_set.clone(), &commit_votes_a)
            .expect("first commit QC");
    let commit_body_b = proposal_b.vote_body(CertPhase::Commit);
    let commit_votes_b = [
        signed_vote(&commit_body_b, &keys[1]),
        signed_vote(&commit_body_b, &keys[2]),
        signed_vote(&commit_body_b, &keys[3]),
    ];
    let commit_qc_b =
        aggregate_lane_block_votes_to_qc(commit_body_b, validator_set, &commit_votes_b)
            .expect("conflicting commit QC with quorum intersection");
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(proposal_a));
    assert_session_inserted(cache.insert_proposal(proposal_b));
    assert_session_inserted(cache.insert_qc(prepare_qc_a));
    assert_session_inserted(cache.insert_qc(prepare_qc_b));
    assert_session_inserted(cache.insert_qc(commit_qc_a.clone()));
    let duplicate_snapshot = cache.clone();
    assert_session_duplicate(cache.insert_qc(commit_qc_a));
    assert_eq!(
        cache, duplicate_snapshot,
        "duplicate commit QCs must not mutate replay state or signer locks"
    );
    let rejected_snapshot = cache.clone();
    assert_eq!(
        cache.insert_qc(commit_qc_b),
        Err(LaneBlockSessionError::ConflictingVote),
        "overlapping commit-QC signers must not certify two lane payloads at one height"
    );
    assert_eq!(
        cache, rejected_snapshot,
        "rejected commit QCs must not mutate replay state or signer locks"
    );
}

#[test]
fn lane_block_session_cache_drains_committed_session_from_inbound_qcs() {
    let (keys, validator_set, proposal) = two_validator_proposal();
    let prepare_qc = two_validator_qc(&proposal, &validator_set, &keys, CertPhase::Prepare);
    let commit_qc = two_validator_qc(&proposal, &validator_set, &keys, CertPhase::Commit);
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(proposal.clone()));
    assert_session_inserted(cache.insert_qc_with_pops(prepare_qc.clone(), &pops));
    assert!(cache.drain_committed_sessions().is_empty());
    assert_session_inserted(cache.insert_qc_with_pops(commit_qc.clone(), &pops));
    assert!(
        cache.drain_newly_sealed_qcs().is_empty(),
        "inbound QCs must not become transport broadcast work"
    );

    let committed = cache.drain_committed_sessions();
    assert_eq!(committed.len(), 1);
    assert_eq!(committed[0].proposal, proposal);
    assert_eq!(committed[0].prepare_qc, prepare_qc);
    assert_eq!(committed[0].commit_qc, commit_qc);
    assert!(cache.drain_committed_sessions().is_empty());
}

#[test]
fn lane_block_session_cache_drains_commit_vote_request_once_after_prepare_qc() {
    let (keys, validator_set, proposal) = three_validator_proposal();
    let prepare_qc = three_validator_qc(&proposal, &validator_set, &keys, CertPhase::Prepare);
    let signer = peer(&keys[2]);
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_qc_with_pops(prepare_qc.clone(), &pops));
    assert!(
        cache.drain_commit_vote_requests_for(&signer).is_empty(),
        "prepare QC without proposal must not request a commit vote"
    );
    assert_session_inserted(cache.insert_proposal(proposal.clone()));

    let requests = cache.drain_commit_vote_requests_for(&signer);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].proposal, proposal);
    assert_eq!(requests[0].prepare_qc, prepare_qc);
    assert!(
        cache.drain_commit_vote_requests_for(&signer).is_empty(),
        "commit vote requests must drain once"
    );
}

#[test]
fn lane_block_session_cache_lists_prepare_vote_opportunities_until_vote_or_qc_arrives() {
    let (keys, _, proposal) = three_validator_proposal();
    let signer = peer(&keys[2]);
    let prepare_body = proposal.vote_body(CertPhase::Prepare);
    let prepare_vote = signed_vote(&prepare_body, &keys[2]);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(proposal.clone()));
    assert_eq!(
        cache.local_prepare_vote_proposals_for(&signer),
        vec![proposal.clone()],
        "first local prepare vote scan should expose the cached proposal"
    );
    assert!(
        cache.local_prepare_vote_needed_for(&proposal, &signer),
        "cached proposal without a local prepare vote should request local signing"
    );
    assert_eq!(
        cache.local_prepare_vote_proposals_for(&signer),
        vec![proposal.clone()],
        "prepare vote scans must be non-consuming so readiness retries can poll"
    );
    assert_session_inserted(cache.insert_vote(prepare_vote.clone(), Some(&prepare_vote.signer)));
    assert!(
        cache.local_prepare_vote_proposals_for(&signer).is_empty(),
        "an already cached local prepare vote must not be requested again"
    );
    assert!(
        !cache.local_prepare_vote_needed_for(&proposal, &signer),
        "cached local prepare vote should suppress duplicate inbound signing"
    );
}

#[test]
fn lane_block_session_cache_lists_commit_vote_opportunities_without_draining() {
    let (keys, validator_set, proposal) = three_validator_proposal();
    let prepare_qc = three_validator_qc(&proposal, &validator_set, &keys, CertPhase::Prepare);
    let signer = peer(&keys[2]);
    let commit_body = proposal.vote_body(CertPhase::Commit);
    let commit_vote = signed_vote(&commit_body, &keys[2]);
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(proposal.clone()));
    assert_session_inserted(cache.insert_qc_with_pops(prepare_qc.clone(), &pops));
    let requests = cache.local_commit_vote_requests_for(&signer);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].proposal, proposal);
    assert_eq!(requests[0].prepare_qc, prepare_qc);
    assert_eq!(
        cache.local_commit_vote_requests_for(&signer).len(),
        1,
        "commit vote scans must be non-consuming so readiness retries can poll"
    );
    assert_session_inserted(cache.insert_vote(commit_vote.clone(), Some(&commit_vote.signer)));
    assert!(
        cache.local_commit_vote_requests_for(&signer).is_empty(),
        "an already cached local commit vote must not be requested again"
    );
}

#[test]
fn lane_block_session_cache_lists_proposals_without_commit_qc_for_rebroadcast() {
    let (keys, validator_set, proposal) = two_validator_proposal();
    let prepare_qc = two_validator_qc(&proposal, &validator_set, &keys, CertPhase::Prepare);
    let commit_qc = two_validator_qc(&proposal, &validator_set, &keys, CertPhase::Commit);
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(proposal.clone()));
    assert_eq!(
        cache.proposals_without_commit_qc(),
        vec![proposal.clone()],
        "uncertified cached proposals should remain eligible for lane-committee fanout"
    );
    assert_session_inserted(cache.insert_qc_with_pops(prepare_qc, &pops));
    assert_eq!(
        cache.proposals_without_commit_qc(),
        vec![proposal],
        "prepared sessions still need proposal fanout until commit QC arrives"
    );
    assert_session_inserted(cache.insert_qc_with_pops(commit_qc, &pops));
    assert!(
        cache.proposals_without_commit_qc().is_empty(),
        "committed sessions should not keep rebroadcasting proposals"
    );
}

#[test]
fn lane_block_session_cache_lists_local_vote_rebroadcast_artifacts() {
    let (keys, validator_set, proposal) = three_validator_proposal();
    let signer = peer(&keys[0]);
    let prepare_body = proposal.vote_body(CertPhase::Prepare);
    let prepare_vote_a = signed_vote(&prepare_body, &keys[0]);
    let prepare_vote_b = signed_vote(&prepare_body, &keys[1]);
    let prepare_vote_c = signed_vote(&prepare_body, &keys[2]);
    let prepare_qc = aggregate_lane_block_votes_to_qc(
        prepare_body,
        validator_set.clone(),
        &[
            prepare_vote_a.clone(),
            prepare_vote_b.clone(),
            prepare_vote_c,
        ],
    )
    .expect("prepare QC");
    let commit_body = proposal.vote_body(CertPhase::Commit);
    let commit_vote_a = signed_vote(&commit_body, &keys[0]);
    let commit_vote_b = signed_vote(&commit_body, &keys[1]);
    let commit_vote_c = signed_vote(&commit_body, &keys[2]);
    let commit_qc = aggregate_lane_block_votes_to_qc(
        commit_body,
        validator_set.clone(),
        &[commit_vote_a.clone(), commit_vote_b.clone(), commit_vote_c],
    )
    .expect("commit QC");
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(proposal.clone()));
    assert_session_inserted(
        cache.insert_vote(prepare_vote_a.clone(), Some(&prepare_vote_a.signer)),
    );
    assert_eq!(
        cache.local_vote_rebroadcast_artifacts_for(&signer),
        vec![(proposal.clone(), prepare_vote_a.clone())],
        "local prepare vote should remain eligible for retry until prepare QC arrives"
    );

    assert_session_inserted(cache.insert_qc_with_pops(prepare_qc, &pops));
    assert_eq!(
        cache.local_vote_rebroadcast_artifacts_for(&signer),
        Vec::new(),
        "prepare vote retry should stop after prepare QC arrives"
    );
    assert_session_inserted(cache.insert_vote(commit_vote_a.clone(), Some(&commit_vote_a.signer)));
    assert_eq!(
        cache.local_vote_rebroadcast_artifacts_for(&signer),
        vec![(proposal, commit_vote_a)],
        "local commit vote should remain eligible for retry until commit QC arrives"
    );
    assert_session_inserted(cache.insert_qc_with_pops(commit_qc, &pops));
    assert!(
        cache
            .local_vote_rebroadcast_artifacts_for(&signer)
            .is_empty(),
        "committed sessions should not keep rebroadcasting local votes"
    );
}

#[test]
fn lane_block_session_cache_lists_qcs_for_incomplete_session_rebroadcast() {
    let (keys, validator_set, proposal) = three_validator_proposal();
    let prepare_qc = three_validator_qc(&proposal, &validator_set, &keys, CertPhase::Prepare);
    let commit_qc = three_validator_qc(&proposal, &validator_set, &keys, CertPhase::Commit);
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(proposal));
    assert!(
        cache.qcs_for_incomplete_sessions().is_empty(),
        "proposal-only sessions should not rebroadcast QCs"
    );
    assert_session_inserted(cache.insert_qc_with_pops(prepare_qc.clone(), &pops));
    assert_eq!(
        cache.qcs_for_incomplete_sessions(),
        vec![prepare_qc.clone()],
        "prepared sessions should rebroadcast prepare QC until commit QC arrives"
    );
    assert_session_inserted(cache.insert_qc_with_pops(commit_qc.clone(), &pops));
    assert_eq!(
        cache.qcs_for_incomplete_sessions(),
        vec![prepare_qc, commit_qc],
        "committed-but-undrained sessions should rebroadcast both QCs"
    );
    assert_eq!(cache.drain_committed_sessions().len(), 1);
    assert!(
        cache.qcs_for_incomplete_sessions().is_empty(),
        "drained committed sessions should stop rebroadcasting QCs"
    );
}

#[test]
fn lane_block_session_cache_skips_commit_vote_request_for_nonmember_or_existing_vote() {
    let keys = [
        checked_bls_keypair(1),
        checked_bls_keypair(2),
        checked_bls_keypair(3),
    ];
    let outsider = checked_bls_keypair(4);
    let mut validator_set = keys.iter().map(peer).collect::<Vec<_>>();
    validator_set.sort();
    let proposal = lane_block_proposal(&validator_set);
    let prepare_body = proposal.vote_body(CertPhase::Prepare);
    let prepare_vote_a = signed_vote(&prepare_body, &keys[0]);
    let prepare_vote_b = signed_vote(&prepare_body, &keys[1]);
    let prepare_vote_c = signed_vote(&prepare_body, &keys[2]);
    let prepare_qc = aggregate_lane_block_votes_to_qc(
        prepare_body,
        validator_set,
        &[prepare_vote_a, prepare_vote_b, prepare_vote_c],
    )
    .expect("prepare QC");
    let pops = signer_pops(&keys);
    let mut nonmember_cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(nonmember_cache.insert_proposal(proposal.clone()));
    assert_session_inserted(nonmember_cache.insert_qc_with_pops(prepare_qc.clone(), &pops));
    assert!(
        nonmember_cache
            .drain_commit_vote_requests_for(&peer(&outsider))
            .is_empty(),
        "non-committee signer must not receive a commit vote request"
    );
    assert!(
        nonmember_cache
            .drain_commit_vote_requests_for(&peer(&outsider))
            .is_empty(),
        "skipped non-member requests must not repeat"
    );

    let commit_body = proposal.vote_body(CertPhase::Commit);
    let existing_commit_vote = signed_vote(&commit_body, &keys[2]);
    let mut existing_vote_cache = LaneBlockSessionCache::new(4);
    assert_session_inserted(existing_vote_cache.insert_proposal(proposal));
    assert_session_inserted(existing_vote_cache.insert_qc_with_pops(prepare_qc, &pops));
    assert_session_inserted(existing_vote_cache.insert_vote(
        existing_commit_vote.clone(),
        Some(&existing_commit_vote.signer),
    ));
    assert!(
        existing_vote_cache
            .drain_commit_vote_requests_for(&existing_commit_vote.signer)
            .is_empty(),
        "an already cached local commit vote must not be requested again"
    );
}

#[test]
fn lane_block_session_cache_does_not_drain_until_proposal_and_both_qcs() {
    let (keys, validator_set, proposal) = two_validator_proposal();
    let prepare_qc = two_validator_qc(&proposal, &validator_set, &keys, CertPhase::Prepare);
    let commit_qc = two_validator_qc(&proposal, &validator_set, &keys, CertPhase::Commit);
    let pops = signer_pops(&keys);

    let mut proposal_first = LaneBlockSessionCache::new(4);
    assert_session_inserted(proposal_first.insert_proposal(proposal.clone()));
    assert_session_inserted(proposal_first.insert_qc_with_pops(prepare_qc.clone(), &pops));
    assert!(
        proposal_first.drain_committed_sessions().is_empty(),
        "one QC plus proposal is still incomplete"
    );

    let mut qcs_first = LaneBlockSessionCache::new(4);
    assert_session_inserted(qcs_first.insert_qc_with_pops(prepare_qc, &pops));
    assert_session_inserted(qcs_first.insert_qc_with_pops(commit_qc, &pops));
    assert!(
        qcs_first.drain_committed_sessions().is_empty(),
        "QCs without the proposal are not executable"
    );
    assert_session_inserted(qcs_first.insert_proposal(proposal));
    assert_eq!(qcs_first.drain_committed_sessions().len(), 1);
}

#[test]
fn lane_block_session_cache_treats_same_body_alternate_quorum_qc_as_duplicate() {
    let keys = [
        checked_bls_keypair(1),
        checked_bls_keypair(2),
        checked_bls_keypair(3),
        checked_bls_keypair(4),
    ];
    let mut validator_set = keys.iter().map(peer).collect::<Vec<_>>();
    validator_set.sort();
    let proposal = lane_block_proposal(&validator_set);
    let key = LaneBlockSessionKey::from_proposal(&proposal);
    let prepare_body = proposal.vote_body(CertPhase::Prepare);
    let prepare_vote_a = signed_vote(&prepare_body, &keys[0]);
    let prepare_vote_b = signed_vote(&prepare_body, &keys[1]);
    let prepare_vote_c = signed_vote(&prepare_body, &keys[2]);
    let prepare_vote_d = signed_vote(&prepare_body, &keys[3]);
    let prepare_qc_ab = aggregate_lane_block_votes_to_qc(
        prepare_body.clone(),
        validator_set.clone(),
        &[
            prepare_vote_a,
            prepare_vote_b.clone(),
            prepare_vote_c.clone(),
        ],
    )
    .expect("prepare QC from first quorum");
    let prepare_qc_bc = aggregate_lane_block_votes_to_qc(
        prepare_body,
        validator_set,
        &[prepare_vote_b, prepare_vote_c, prepare_vote_d],
    )
    .expect("prepare QC from alternate quorum");
    assert_ne!(
        prepare_qc_ab, prepare_qc_bc,
        "alternate quorum fixtures must produce distinct QC bytes"
    );
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(proposal));
    assert_session_inserted(cache.insert_qc_with_pops(prepare_qc_ab.clone(), &pops));
    assert_eq!(
        cache.insert_qc_with_pops(prepare_qc_bc, &pops),
        Ok(LaneBlockSessionInsertOutcome::Duplicate),
        "a different valid aggregate over the same body is equivalent certificate evidence"
    );
    assert_eq!(
        cache
            .get(&key)
            .expect("session remains cached")
            .prepare_qc
            .as_ref(),
        Some(&prepare_qc_ab)
    );
}

#[test]
fn lane_block_session_cache_reconciles_orphan_qc_drift_before_commit_drain() {
    let (keys, validator_set, proposal) = two_validator_proposal();
    let key = LaneBlockSessionKey::from_proposal(&proposal);
    let prepare_qc = two_validator_qc(&proposal, &validator_set, &keys, CertPhase::Prepare);
    let mut drift_commit_body = proposal.vote_body(CertPhase::Commit);
    drift_commit_body.descriptor_hash = Hash::prehashed([0xD0; Hash::LENGTH]);
    let drift_commit_vote_a = signed_vote(&drift_commit_body, &keys[0]);
    let drift_commit_vote_b = signed_vote(&drift_commit_body, &keys[1]);
    let drift_commit_qc = aggregate_lane_block_votes_to_qc(
        drift_commit_body,
        validator_set.clone(),
        &[drift_commit_vote_a, drift_commit_vote_b],
    )
    .expect("drifted commit QC");
    let commit_qc = two_validator_qc(&proposal, &validator_set, &keys, CertPhase::Commit);
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_qc_with_pops(prepare_qc, &pops));
    assert_session_inserted(cache.insert_qc_with_pops(drift_commit_qc, &pops));
    assert_session_inserted(cache.insert_proposal(proposal));
    assert!(
        cache.drain_committed_sessions().is_empty(),
        "proposal reconciliation must drop body-drifted orphan commit QCs"
    );
    assert!(
        cache
            .get(&key)
            .expect("proposal session remains cached")
            .commit_qc
            .is_none()
    );
    assert_session_inserted(cache.insert_qc_with_pops(commit_qc, &pops));
    assert_eq!(cache.drain_committed_sessions().len(), 1);
}

#[test]
fn lane_block_session_cache_seals_reconciled_orphan_vote_quorum() {
    let (keys, _validator_set, proposal) = two_validator_proposal();
    let key = LaneBlockSessionKey::from_proposal(&proposal);
    let body = proposal.vote_body(CertPhase::Prepare);
    let vote_a = signed_vote(&body, &keys[0]);
    let vote_b = signed_vote(&body, &keys[1]);
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_vote(vote_a.clone(), Some(&vote_a.signer)));
    assert_session_inserted(cache.insert_vote(vote_b.clone(), Some(&vote_b.signer)));
    assert!(
        cache
            .get(&key)
            .expect("orphan session cached")
            .prepare_qc
            .is_none(),
        "orphan votes cannot seal before the proposal binds the validator set"
    );

    assert_session_inserted(cache.insert_proposal(proposal));
    let prepare_qc = cache
        .get(&key)
        .expect("proposal session cached")
        .prepare_qc
        .as_ref()
        .expect("reconciled orphan quorum seals prepare QC");
    validate_lane_block_qc_aggregate(prepare_qc, &pops)
        .expect("sealed orphan-vote QC aggregate verifies");
    let sealed = cache.drain_newly_sealed_qcs();
    assert_eq!(sealed.len(), 1);
    assert_eq!(sealed[0].body.phase, CertPhase::Prepare);
}

#[test]
fn lane_block_session_cache_preflight_rejects_conflicting_proposal_without_mutation() {
    let (_, _, proposal) = three_validator_proposal();
    let conflicting = retag_lane_block_proposal_payload(proposal.clone(), 0x88);
    assert_ne!(
        conflicting.proposal_hash, proposal.proposal_hash,
        "fixture must keep the lane slot while changing the proposal identity"
    );
    let key = LaneBlockSessionKey::from_proposal(&proposal);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_eq!(
        cache.can_accept_proposal(&proposal),
        Ok(()),
        "empty cache should preflight the canonical proposal"
    );
    assert_session_inserted(cache.insert_proposal(proposal.clone()));
    assert_eq!(
        cache.can_accept_proposal(&proposal),
        Ok(()),
        "duplicate proposal should remain admissible for replay/broadcast"
    );
    assert_eq!(
        cache.can_accept_proposal(&conflicting),
        Err(LaneBlockSessionError::ConflictingProposal),
        "same-slot conflicting proposal must fail preflight"
    );
    assert_eq!(cache.len(), 1);
    assert_eq!(
        cache
            .get(&key)
            .expect("original session remains cached")
            .proposal
            .as_ref(),
        Some(&proposal),
        "failed preflight must not mutate the cached proposal"
    );
}

#[test]
fn lane_block_session_cache_preflight_rejects_conflicting_vote_without_mutation() {
    let (keys, _, proposal) = three_validator_proposal();
    let key = LaneBlockSessionKey::from_proposal(&proposal);
    let body = proposal.vote_body(CertPhase::Prepare);
    let vote = signed_vote(&body, &keys[0]);
    let mut drift_body = body;
    drift_body.descriptor_hash = Hash::prehashed([0xE1; Hash::LENGTH]);
    let drift_vote = signed_vote(&drift_body, &keys[0]);
    assert_ne!(
        drift_vote, vote,
        "fixture must keep the same signer and session key while changing the vote body"
    );
    let mut cache = LaneBlockSessionCache::new(4);

    assert_eq!(
        cache.can_accept_vote(&drift_vote, Some(&drift_vote.signer)),
        Ok(()),
        "empty cache should preflight an orphan vote"
    );
    assert_session_inserted(cache.insert_vote(drift_vote.clone(), Some(&drift_vote.signer)));
    assert_eq!(
        cache.can_accept_vote(&vote, Some(&vote.signer)),
        Err(LaneBlockSessionError::ConflictingVote),
        "same-signer conflicting vote must fail preflight"
    );
    let session = cache.get(&key).expect("orphan vote session remains cached");
    assert_eq!(session.prepare_votes.len(), 1);
    assert_eq!(
        session.prepare_votes.get(&drift_vote.signer),
        Some(&drift_vote),
        "failed preflight must not overwrite the cached orphan vote"
    );
}

#[test]
fn lane_block_session_cache_tracks_exact_duplicate_artifacts() {
    let (keys, _, proposal) = three_validator_proposal();
    let body = proposal.vote_body(CertPhase::Prepare);
    let vote = signed_vote(&body, &keys[0]);
    let mut cache = LaneBlockSessionCache::new(4);

    assert!(!cache.contains_proposal(&proposal));
    assert!(!cache.contains_vote(&vote));
    assert_session_inserted(cache.insert_proposal(proposal.clone()));
    assert_session_inserted(cache.insert_vote(vote.clone(), Some(&vote.signer)));

    assert!(cache.contains_proposal(&proposal));
    assert!(cache.contains_vote(&vote));
    assert!(!cache.contains_proposal(&retag_lane_block_proposal_payload(proposal.clone(), 0x91)));
    let mut conflicting_body = body;
    conflicting_body.descriptor_hash = Hash::prehashed([0x92; Hash::LENGTH]);
    let conflicting_vote = signed_vote(&conflicting_body, &keys[0]);
    assert!(!cache.contains_vote(&conflicting_vote));
}

#[test]
fn lane_block_session_cache_merges_payload_hint_for_duplicate_proposal() {
    let (_, _, proposal) = three_validator_proposal();
    let hinted = proposal
        .clone()
        .with_payload_block_hint(LaneBlockProposalPayloadHintV1 {
            proposal_height: 42,
            proposal_view: 7,
            proposal_block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed(
                [0x42; Hash::LENGTH],
            )),
        });
    let key = LaneBlockSessionKey::from_proposal(&proposal);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(proposal.clone()));
    assert!(!cache.contains_proposal(&hinted));
    assert!(
        cache.contains_proposal_identity(&hinted),
        "advisory payload hints must not change the cached consensus identity"
    );
    assert!(
        cache.can_accept_proposal(&hinted).is_ok(),
        "hint-only duplicate must pass preflight"
    );
    assert_eq!(
        cache.insert_proposal(hinted.clone()),
        Ok(LaneBlockSessionInsertOutcome::Inserted),
        "a newly learned hint should wake repair paths"
    );
    assert_eq!(
        cache
            .get(&key)
            .and_then(|session| session.proposal.as_ref())
            .and_then(|proposal| proposal.payload_block_hint.as_ref()),
        hinted.payload_block_hint.as_ref()
    );
    assert_session_duplicate(cache.insert_proposal(hinted));
}

#[test]
fn lane_block_session_cache_refreshes_commit_drain_after_payload_hint_merge() {
    let (keys, validator_set, proposal) = two_validator_proposal();
    let hinted = proposal
        .clone()
        .with_payload_block_hint(LaneBlockProposalPayloadHintV1 {
            proposal_height: 42,
            proposal_view: 7,
            proposal_block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed(
                [0x42; Hash::LENGTH],
            )),
        });
    let prepare_qc = two_validator_qc(&proposal, &validator_set, &keys, CertPhase::Prepare);
    let commit_qc = two_validator_qc(&proposal, &validator_set, &keys, CertPhase::Commit);
    let pops = signer_pops(&keys);
    let key = LaneBlockSessionKey::from_proposal(&proposal);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(proposal));
    assert_session_inserted(cache.insert_qc_with_pops(prepare_qc, &pops));
    assert_session_inserted(cache.insert_qc_with_pops(commit_qc, &pops));
    cache
        .sessions
        .get_mut(&key)
        .expect("session")
        .pending_committed_session_drain = false;

    assert_session_inserted(cache.insert_proposal(hinted.clone()));
    let committed = cache.drain_committed_sessions();
    assert_eq!(committed.len(), 1);
    assert_eq!(
        committed[0].proposal.payload_block_hint,
        hinted.payload_block_hint
    );
}

#[test]
fn lane_block_session_cache_does_not_drain_inbound_qc() {
    let (keys, validator_set, proposal) = two_validator_proposal();
    let qc = two_validator_qc(&proposal, &validator_set, &keys, CertPhase::Prepare);
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_qc_with_pops(qc, &pops));
    assert!(
        cache.drain_newly_sealed_qcs().is_empty(),
        "inbound QCs should not be treated as locally sealed transport work"
    );
}

#[test]
fn lane_block_session_cache_rejects_conflicts_and_duplicate_replays() {
    let keys = [
        checked_bls_keypair(1),
        checked_bls_keypair(2),
        checked_bls_keypair(3),
    ];
    let outsider = checked_bls_keypair(9);
    let mut validator_set = keys.iter().map(peer).collect::<Vec<_>>();
    validator_set.sort();
    let proposal = lane_block_proposal(&validator_set);
    let body = proposal.vote_body(CertPhase::Prepare);
    let vote = signed_vote(&body, &keys[0]);
    let outsider_vote = signed_vote(&body, &outsider);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(proposal.clone()));
    assert_session_duplicate(cache.insert_proposal(proposal.clone()));
    assert_session_inserted(cache.insert_vote(vote.clone(), Some(&vote.signer)));
    assert_session_duplicate(cache.insert_vote(vote.clone(), Some(&vote.signer)));
    assert_eq!(
        cache.insert_vote(outsider_vote, None),
        Err(LaneBlockSessionError::VoteSignerNotInValidatorSet)
    );

    let mut conflicting = proposal;
    conflicting.descriptor.subject_hash = Hash::prehashed([0xB0; Hash::LENGTH]);
    conflicting.descriptor.descriptor_hash = conflicting.descriptor.computed_descriptor_hash();
    conflicting.proposal_hash = conflicting.computed_proposal_hash();
    assert_eq!(
        cache.insert_proposal(conflicting.clone()),
        Err(LaneBlockSessionError::ConflictingProposal)
    );
}

#[test]
fn lane_block_session_cache_rejects_cross_session_entrypoint_replays() {
    let (_, validator_set, proposal) = three_validator_proposal();
    let mut later_height = lane_block_proposal_at_height(&validator_set, 14);
    later_height.descriptor.accepted_transaction_hashes =
        proposal.descriptor.accepted_transaction_hashes.clone();
    later_height.descriptor.descriptor_hash = later_height.descriptor.computed_descriptor_hash();
    later_height.proposal_hash = later_height.computed_proposal_hash();
    let different_route =
        rebind_lane_block_proposal_route(proposal.clone(), LaneId::new(8), DataSpaceId::new(12));
    let mut different_incarnation = proposal.clone();
    different_incarnation.descriptor.lane_incarnation =
        Hash::new(b"adversarial-recreated-lane-incarnation");
    different_incarnation.descriptor.descriptor_hash =
        different_incarnation.descriptor.computed_descriptor_hash();
    different_incarnation.proposal_hash = different_incarnation.computed_proposal_hash();

    let mut cache = LaneBlockSessionCache::new(8);
    assert_session_inserted(cache.insert_proposal(proposal.clone()));
    for replay in [&later_height, &different_route, &different_incarnation] {
        assert_eq!(
            cache.can_accept_proposal(replay),
            Err(LaneBlockSessionError::EntrypointAlreadyClaimed)
        );
        assert_eq!(
            cache.insert_proposal(replay.clone()),
            Err(LaneBlockSessionError::EntrypointAlreadyClaimed)
        );
    }

    let next_view =
        retarget_lane_block_proposal_view(&proposal, proposal.descriptor.lane_block_view + 1)
            .expect("exact NewView successor");
    assert_eq!(
        cache.insert_proposal(next_view),
        Ok(LaneBlockSessionInsertOutcome::Inserted),
        "an exact view transition must retain the immutable payload claim"
    );

    let mut reordered = LaneBlockSessionCache::new(8);
    assert_session_inserted(reordered.insert_proposal(later_height.clone()));
    assert_eq!(
        reordered.insert_proposal(proposal.clone()),
        Err(LaneBlockSessionError::EntrypointAlreadyClaimed),
        "arrival order must not permit the same entrypoint in two live heights"
    );

    let removed = reordered.retain_sessions_for_admissible_lanes(
        |_lane_id, _dataspace_id, _incarnation, lane_height, _proposal_height| {
            lane_height != later_height.descriptor.lane_block_height
        },
    );
    assert_eq!(removed, 1);
    assert_eq!(
        reordered.insert_proposal(proposal),
        Ok(LaneBlockSessionInsertOutcome::Inserted),
        "pruning the former live session must release its entrypoint claims"
    );
}

#[test]
fn lane_block_session_cache_recovered_proposal_replaces_uncertified_conflicting_slot() {
    let (keys, validator_set) = three_validator_set();
    let recovered = lane_block_proposal(&validator_set);
    let conflicting = retag_lane_block_proposal_payload(recovered.clone(), 0xB0);
    let recovered_key = LaneBlockSessionKey::from_proposal(&recovered);
    let conflicting_key = LaneBlockSessionKey::from_proposal(&conflicting);
    let recovered_vote_body = recovered.vote_body(CertPhase::Prepare);
    let recovered_vote = signed_vote(&recovered_vote_body, &keys[0]);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_ne!(recovered.proposal_hash, conflicting.proposal_hash);
    assert_session_inserted(
        cache.insert_vote(recovered_vote.clone(), Some(&recovered_vote.signer)),
    );
    assert_session_inserted(cache.insert_proposal(conflicting));
    assert_session_inserted(
        cache.insert_recovered_proposal_replacing_uncommitted_conflict(recovered.clone()),
    );

    assert!(cache.get(&conflicting_key).is_none());
    assert_eq!(
        cache
            .get(&recovered_key)
            .and_then(|session| session.proposal.as_ref()),
        Some(&recovered)
    );
    assert!(
        cache.contains_vote(&recovered_vote),
        "orphan artifacts for the recovered proposal should be reconciled after slot replacement"
    );
}

#[test]
fn trusted_replanning_normalizes_only_the_advisory_global_hint() {
    let (keys, validator_set) = three_validator_set();
    let base = lane_block_proposal(&validator_set);
    let first = base.clone().with_payload_block_hint(
        iroha_data_model::block::consensus::LaneBlockProposalPayloadHintV1 {
            proposal_height: base.descriptor.proposal_height,
            proposal_view: 0,
            proposal_block_hash: HashOf::from_untyped_unchecked(Hash::new(
                b"losing-global-proposal",
            )),
        },
    );
    let canonical = base.clone().with_payload_block_hint(
        iroha_data_model::block::consensus::LaneBlockProposalPayloadHintV1 {
            proposal_height: base.descriptor.proposal_height,
            proposal_view: 4,
            proposal_block_hash: HashOf::from_untyped_unchecked(Hash::new(
                b"locked-global-proposal",
            )),
        },
    );
    let vote = signed_vote(&first.vote_body(CertPhase::Prepare), &keys[0]);
    let key = LaneBlockSessionKey::from_proposal(&first);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(first));
    assert_session_inserted(cache.insert_vote(vote.clone(), Some(&vote.signer)));
    assert_session_inserted(
        cache.insert_replanned_proposal_replacing_uncommitted_conflict(canonical.clone()),
    );
    assert_eq!(
        cache
            .get(&key)
            .and_then(|session| session.proposal.as_ref()),
        Some(&canonical)
    );
    assert!(
        cache.contains_vote(&vote),
        "global hint normalization must preserve signatures over the unchanged lane subject",
    );
}

#[test]
fn lane_block_session_cache_single_orphan_vote_cannot_displace_slot_proposal() {
    let (keys, _, proposal) = three_validator_proposal();
    let conflicting = retag_lane_block_proposal_payload(proposal.clone(), 0xB1);
    let conflicting_key = LaneBlockSessionKey::from_proposal(&conflicting);
    let proposal_vote_body = proposal.vote_body(CertPhase::Prepare);
    let proposal_vote = signed_vote(&proposal_vote_body, &keys[0]);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_ne!(proposal.proposal_hash, conflicting.proposal_hash);
    assert_session_inserted(cache.insert_vote(proposal_vote.clone(), Some(&proposal_vote.signer)));
    assert_session_inserted(cache.insert_proposal(conflicting.clone()));
    assert_eq!(
        cache.can_accept_proposal(&proposal),
        Err(LaneBlockSessionError::ConflictingProposal),
        "one committee member must not select a conflicting live proposal"
    );
    assert_eq!(
        cache.insert_proposal(proposal),
        Err(LaneBlockSessionError::ConflictingProposal)
    );

    assert_eq!(
        cache
            .get(&conflicting_key)
            .and_then(|session| session.proposal.as_ref()),
        Some(&conflicting)
    );
    assert!(
        cache.contains_vote(&proposal_vote),
        "rejected displacement must not erase the bounded orphan vote evidence"
    );
}

#[test]
fn lane_block_session_cache_recovered_proposal_replaces_prepare_voted_conflicting_slot() {
    let (keys, validator_set) = three_validator_set();
    let recovered = lane_block_proposal(&validator_set);
    let conflicting = retag_lane_block_proposal_payload(recovered.clone(), 0xB0);
    let recovered_key = LaneBlockSessionKey::from_proposal(&recovered);
    let conflicting_key = LaneBlockSessionKey::from_proposal(&conflicting);
    let prepare_body = conflicting.vote_body(CertPhase::Prepare);
    let prepare_vote = signed_vote(&prepare_body, &keys[0]);
    let signer = prepare_vote.signer.clone();
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(conflicting.clone()));
    assert_session_inserted(cache.insert_vote(prepare_vote, Some(&signer)));
    assert_session_inserted(
        cache.insert_recovered_proposal_replacing_uncommitted_conflict(recovered.clone()),
    );

    assert_eq!(
        cache
            .get(&recovered_key)
            .and_then(|session| session.proposal.as_ref()),
        Some(&recovered),
        "durable canonical recovery must replace a speculative same-slot prepare vote"
    );
    assert_eq!(
        cache.get(&conflicting_key),
        None,
        "prepare-only sibling state must not keep canonical recovery in a retry loop"
    );
}

#[test]
fn lane_block_session_cache_recovered_proposal_preserves_prepared_conflicting_slot() {
    let (keys, validator_set, recovered) = two_validator_proposal();
    let conflicting = retag_lane_block_proposal_payload(recovered.clone(), 0xB0);
    let recovered_key = LaneBlockSessionKey::from_proposal(&recovered);
    let conflicting_key = LaneBlockSessionKey::from_proposal(&conflicting);
    let prepare_qc = two_validator_qc(&conflicting, &validator_set, &keys, CertPhase::Prepare);
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(conflicting.clone()));
    assert_session_inserted(cache.insert_qc_with_pops(prepare_qc, &pops));
    assert_eq!(
        cache.insert_recovered_proposal_replacing_uncommitted_conflict(recovered),
        Err(LaneBlockSessionError::ConflictingProposal)
    );

    assert!(cache.get(&recovered_key).is_none());
    assert_eq!(
        cache
            .get(&conflicting_key)
            .and_then(|session| session.proposal.as_ref()),
        Some(&conflicting)
    );
}

#[test]
fn lane_block_session_cache_recovered_proposal_preserves_commit_voted_conflicting_slot() {
    let (keys, validator_set) = three_validator_set();
    let recovered = lane_block_proposal(&validator_set);
    let conflicting = retag_lane_block_proposal_payload(recovered.clone(), 0xB0);
    let recovered_key = LaneBlockSessionKey::from_proposal(&recovered);
    let conflicting_key = LaneBlockSessionKey::from_proposal(&conflicting);
    let prepare_body = conflicting.vote_body(CertPhase::Prepare);
    let prepare_vote_a = signed_vote(&prepare_body, &keys[0]);
    let prepare_vote_b = signed_vote(&prepare_body, &keys[1]);
    let commit_body = conflicting.vote_body(CertPhase::Commit);
    let commit_vote = signed_vote(&commit_body, &keys[0]);
    let signer = commit_vote.signer.clone();
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(conflicting.clone()));
    assert_session_inserted(
        cache.insert_vote(prepare_vote_a.clone(), Some(&prepare_vote_a.signer)),
    );
    assert_session_inserted(
        cache.insert_vote(prepare_vote_b.clone(), Some(&prepare_vote_b.signer)),
    );
    assert_session_inserted(cache.insert_vote(commit_vote, Some(&signer)));
    assert_eq!(
        cache.insert_recovered_proposal_replacing_uncommitted_conflict(recovered),
        Err(LaneBlockSessionError::ConflictingProposal),
        "canonical recovery must fail closed when the sibling carries a commit vote"
    );

    assert!(cache.get(&recovered_key).is_none());
    assert_eq!(
        cache
            .get(&conflicting_key)
            .and_then(|session| session.proposal.as_ref()),
        Some(&conflicting)
    );
}

#[test]
fn lane_block_session_cache_recovered_proposal_preserves_committed_conflicting_slot() {
    let (keys, validator_set, recovered) = two_validator_proposal();
    let conflicting = retag_lane_block_proposal_payload(recovered.clone(), 0xB0);
    let recovered_key = LaneBlockSessionKey::from_proposal(&recovered);
    let conflicting_key = LaneBlockSessionKey::from_proposal(&conflicting);
    let prepare_qc = two_validator_qc(&conflicting, &validator_set, &keys, CertPhase::Prepare);
    let commit_qc = two_validator_qc(&conflicting, &validator_set, &keys, CertPhase::Commit);
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(conflicting.clone()));
    assert_session_inserted(cache.insert_qc_with_pops(prepare_qc, &pops));
    assert_session_inserted(cache.insert_qc_with_pops(commit_qc, &pops));
    assert_eq!(
        cache.insert_recovered_proposal_replacing_uncommitted_conflict(recovered),
        Err(LaneBlockSessionError::ConflictingProposal)
    );

    assert!(cache.get(&recovered_key).is_none());
    assert_eq!(
        cache
            .get(&conflicting_key)
            .and_then(|session| session.proposal.as_ref()),
        Some(&conflicting)
    );
}

#[test]
fn lane_block_session_cache_rejects_forged_aggregate_qc() {
    let (keys, validator_set) = two_validator_set();
    let body = vote_body(&validator_set);
    let vote_a = signed_vote(&body, &keys[0]);
    let vote_b = signed_vote(&body, &keys[1]);
    let mut qc = aggregate_lane_block_votes_to_qc(body, validator_set, &[vote_a, vote_b])
        .expect("lane block QC");
    qc.bls_aggregate_signature[0] ^= 0x01;
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_eq!(
        cache.insert_qc_with_pops(qc, &pops),
        Err(LaneBlockSessionError::InvalidQc(
            LaneBlockQcIngressError::AggregateSignatureInvalid
        ))
    );
    assert!(
        cache.is_empty(),
        "forged aggregate QC must not populate the lane-block cache"
    );
}

#[test]
fn lane_block_session_cache_reconciles_orphan_vote_drift_on_proposal() {
    let (keys, _, proposal) = three_validator_proposal();
    let key = LaneBlockSessionKey::from_proposal(&proposal);
    let mut drift_body = proposal.vote_body(CertPhase::Prepare);
    drift_body.descriptor_hash = Hash::prehashed([0xC0; Hash::LENGTH]);
    let drift_vote = signed_vote(&drift_body, &keys[0]);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_vote(drift_vote.clone(), Some(&drift_vote.signer)));
    assert_eq!(
        cache
            .get(&key)
            .expect("orphan session exists")
            .prepare_votes
            .len(),
        1
    );
    assert_session_inserted(cache.insert_proposal(proposal));
    assert!(
        cache
            .get(&key)
            .expect("proposal session exists")
            .prepare_votes
            .is_empty(),
        "proposal reconciliation must drop orphan votes whose body drifted"
    );
}

#[test]
fn lane_block_session_cache_enforces_capacity() {
    let (_keys, validator_set) = two_validator_set();
    let proposal_a = lane_block_proposal_at_height(&validator_set, 13);
    let key_a = LaneBlockSessionKey::from_proposal(&proposal_a);
    let proposal_b = lane_block_proposal_at_height(&validator_set, 14);
    let key_b = LaneBlockSessionKey::from_proposal(&proposal_b);
    let mut cache = LaneBlockSessionCache::new(1);

    assert!(cache.is_empty());
    assert_session_inserted(cache.insert_proposal(proposal_a));
    assert_session_inserted(cache.insert_proposal(proposal_b));

    assert_eq!(cache.len(), 1);
    assert!(cache.get(&key_a).is_none());
    assert!(cache.get(&key_b).is_some());
}

#[test]
fn first_global_lock_retires_all_losing_speculation_but_keeps_commit_evidence() {
    let (keys, validator_set) = three_validator_set();
    let anchor = |label: &'static [u8]| LaneBlockProposalPayloadHintV1 {
        proposal_height: 13,
        proposal_view: 0,
        proposal_block_hash: HashOf::from_untyped_unchecked(Hash::new(label)),
    };
    let retained = lane_block_proposal_at_height(&validator_set, 13)
        .with_payload_block_hint(anchor(b"first-lock-retained-anchor"));
    let losing = lane_block_proposal_at_height(&validator_set, 14)
        .with_payload_block_hint(anchor(b"first-lock-losing-anchor"));
    let protected = lane_block_proposal_at_height(&validator_set, 15)
        .with_payload_block_hint(anchor(b"first-lock-protected-anchor"));
    let retained_key = LaneBlockSessionKey::from_proposal(&retained);
    let losing_key = LaneBlockSessionKey::from_proposal(&losing);
    let protected_key = LaneBlockSessionKey::from_proposal(&protected);
    let mut cache = LaneBlockSessionCache::new(8);
    cache
        .insert_proposal(retained.clone())
        .expect("insert retained speculative carrier");
    cache
        .insert_proposal(losing)
        .expect("insert losing speculative carrier");
    cache
        .insert_proposal(protected.clone())
        .expect("insert commit-protected losing carrier");
    for key in &keys {
        let prepare_vote = signed_vote(&protected.vote_body(CertPhase::Prepare), key);
        cache
            .insert_vote(prepare_vote.clone(), Some(&prepare_vote.signer))
            .expect("form the prerequisite PrepareQC");
    }
    let commit_vote = signed_vote(&protected.vote_body(CertPhase::Commit), &keys[0]);
    cache
        .insert_vote(commit_vote.clone(), Some(&commit_vote.signer))
        .expect("protect losing carrier with a Commit vote");

    assert_eq!(
        cache.retire_uncommitted_global_anchors_except(
            retained
                .payload_block_hint
                .as_ref()
                .expect("retained carrier hint")
                .proposal_block_hash,
        ),
        1
    );

    assert!(cache.get(&retained_key).is_some());
    assert!(cache.get(&losing_key).is_none());
    assert!(cache.get(&protected_key).is_some());
    assert!(cache.contains_vote(&commit_vote));
}

#[test]
fn lane_block_rollover_preserves_partial_votes_prepare_qc_and_commit_lock() {
    let (keys, validator_set) = three_validator_set();
    let partial = lane_block_proposal_at_height(&validator_set, 13);
    let canonical_partial =
        partial
            .clone()
            .with_payload_block_hint(LaneBlockProposalPayloadHintV1 {
                proposal_height: partial.descriptor.proposal_height,
                proposal_view: partial.descriptor.lane_block_view,
                proposal_block_hash: HashOf::from_untyped_unchecked(Hash::new(
                    b"rollover-partial-canonical-block",
                )),
            });
    let prepared = lane_block_proposal_at_height(&validator_set, 14);
    let partial_key = LaneBlockSessionKey::from_proposal(&partial);
    let prepared_key = LaneBlockSessionKey::from_proposal(&prepared);
    let remote_vote = signed_vote(&partial.vote_body(CertPhase::Prepare), &keys[0]);
    let mut cache = LaneBlockSessionCache::new(4);

    cache
        .insert_proposal(partial)
        .expect("insert partial canonical proposal identity");
    cache
        .insert_vote(remote_vote.clone(), Some(&remote_vote.signer))
        .expect("insert partial remote prepare vote");
    cache
        .insert_proposal(prepared.clone())
        .expect("insert prepared canonical proposal");
    for key in &keys {
        let vote = signed_vote(&prepared.vote_body(CertPhase::Prepare), key);
        cache
            .insert_vote(vote.clone(), Some(&vote.signer))
            .expect("seal canonical prepare QC");
    }
    let commit_vote = signed_vote(&prepared.vote_body(CertPhase::Commit), &keys[0]);
    cache
        .insert_vote(commit_vote.clone(), Some(&commit_vote.signer))
        .expect("retain signer commit lock");
    let lock_count = cache.commit_vote_lock_len();

    cache
        .retain_canonical_rollover_evidence(
            1,
            |_, lane_height| match lane_height {
                13 => Some(canonical_partial.clone()),
                14 => Some(prepared.clone()),
                _ => None,
            },
            |_, _, _, _| true,
            |_, _, _, _| true,
        )
        .expect("canonical rollover succeeds");

    assert!(cache.contains_vote(&remote_vote));
    assert_eq!(
        cache
            .get(&partial_key)
            .and_then(|session| session.proposal.as_ref()),
        Some(&canonical_partial),
        "rollover must normalize the advisory hint to the exact Kura anchor"
    );
    assert!(
        cache
            .get(&prepared_key)
            .is_some_and(|session| session.prepare_qc.is_some()),
        "a canonical PrepareQC must survive fast global-height rollover"
    );
    assert_eq!(cache.commit_vote_lock_len(), lock_count);
}

#[test]
fn lane_block_rollover_prunes_unanchored_finalized_and_inactive_evidence() {
    let (keys, validator_set) = three_validator_set();
    let active = lane_block_proposal_at_height(&validator_set, 13);
    let unanchored = lane_block_proposal_at_height(&validator_set, 14);
    let inactive = rebind_lane_block_proposal_route(
        lane_block_proposal_at_height(&validator_set, 15),
        LaneId::new(8),
        DataSpaceId::new(12),
    );
    let finalized = lane_block_proposal_at_height(&validator_set, 16);
    let active_key = LaneBlockSessionKey::from_proposal(&active);
    let mut cache = LaneBlockSessionCache::new(8);

    for proposal in [&active, &unanchored, &inactive, &finalized] {
        cache
            .insert_proposal(proposal.clone())
            .expect("insert rollover pruning fixture");
    }
    for proposal in [&inactive, &finalized] {
        for key in &keys {
            let vote = signed_vote(&proposal.vote_body(CertPhase::Prepare), key);
            cache
                .insert_vote(vote.clone(), Some(&vote.signer))
                .expect("seal pruning fixture PrepareQC");
        }
        let vote = signed_vote(&proposal.vote_body(CertPhase::Commit), &keys[0]);
        cache
            .insert_vote(vote.clone(), Some(&vote.signer))
            .expect("record pruning fixture commit lock");
    }
    assert_eq!(cache.commit_vote_lock_len(), 2);

    cache
        .retain_canonical_rollover_evidence(
            8,
            |lane_id, lane_height| {
                [active.clone(), inactive.clone(), finalized.clone()]
                    .into_iter()
                    .find(|proposal| {
                        proposal.descriptor.lane_id == lane_id
                            && proposal.descriptor.lane_block_height == lane_height
                    })
            },
            |lane_id, _, _, _| lane_id != inactive.descriptor.lane_id,
            |_, _, _, lane_height| lane_height != finalized.descriptor.lane_block_height,
        )
        .expect("prune non-rollover evidence");

    assert_eq!(cache.len(), 1);
    assert!(cache.get(&active_key).is_some());
    assert_eq!(cache.commit_vote_lock_len(), 0);
}

#[test]
fn lane_block_rollover_fails_atomically_on_certified_canonical_conflict() {
    let (keys, validator_set) = three_validator_set();
    let canonical = lane_block_proposal_at_height(&validator_set, 13);
    let conflicting = retag_lane_block_proposal_payload(canonical.clone(), 0xD4);
    let mut cache = LaneBlockSessionCache::new(4);
    cache
        .insert_proposal(conflicting.clone())
        .expect("insert conflicting proposal");
    for key in &keys {
        let vote = signed_vote(&conflicting.vote_body(CertPhase::Prepare), key);
        cache
            .insert_vote(vote.clone(), Some(&vote.signer))
            .expect("seal conflicting PrepareQC");
    }
    let before = cache.clone();

    assert_eq!(
        cache.retain_canonical_rollover_evidence(
            4,
            |_, lane_height| (lane_height == 13).then(|| canonical.clone()),
            |_, _, _, _| true,
            |_, _, _, _| true,
        ),
        Err(LaneBlockSessionError::ConflictingProposal)
    );
    assert_eq!(cache, before, "conflict preflight must be mutation-free");
}

#[test]
fn lane_block_rollover_fails_on_pruned_certified_commit_locks() {
    let (keys, validator_set) = three_validator_set();
    let canonical = lane_block_proposal_at_height(&validator_set, 13);
    let conflicting = retag_lane_block_proposal_payload(canonical.clone(), 0xD5);
    let mut cache = LaneBlockSessionCache::new(4);
    cache
        .insert_proposal(conflicting.clone())
        .expect("insert conflicting proposal");
    for phase in [CertPhase::Prepare, CertPhase::Commit] {
        for key in &keys {
            let vote = signed_vote(&conflicting.vote_body(phase), key);
            cache
                .insert_vote(vote.clone(), Some(&vote.signer))
                .expect("seal conflicting lane certificate");
        }
    }
    assert_eq!(cache.commit_vote_lock_len(), 3);
    assert_eq!(
        cache.retain_sessions_for_admissible_lanes(|_, _, _, _, _| false),
        1
    );
    assert!(cache.is_empty());
    let before = cache.clone();

    assert_eq!(
        cache.retain_canonical_rollover_evidence(
            4,
            |_, lane_height| (lane_height == 13).then(|| canonical.clone()),
            |_, _, _, _| true,
            |_, _, _, _| true,
        ),
        Err(LaneBlockSessionError::ConflictingProposal)
    );
    assert_eq!(
        cache, before,
        "surviving quorum commit locks must make conflict preflight mutation-free"
    );
}

#[test]
fn lane_block_session_cache_prunes_inadmissible_lane_sessions_and_slot_claims() {
    let (_, validator_set) = three_validator_set();
    let active_lane = LaneId::new(7);
    let active_dataspace = DataSpaceId::new(11);
    let inactive_lane = LaneId::new(8);
    let inactive_dataspace = DataSpaceId::new(12);
    let active_proposal = lane_block_proposal_at_height(&validator_set, 13);
    let active_key = LaneBlockSessionKey::from_proposal(&active_proposal);
    let inactive_proposal = retag_lane_block_proposal_payload(
        rebind_lane_block_proposal_route(
            lane_block_proposal_at_height(&validator_set, 13),
            inactive_lane,
            inactive_dataspace,
        ),
        0xD0,
    );
    let inactive_key = LaneBlockSessionKey::from_proposal(&inactive_proposal);
    let conflicting_inactive_proposal =
        retag_lane_block_proposal_payload(inactive_proposal.clone(), 0xE0);
    assert_eq!(inactive_key.lane_id, inactive_lane);
    assert_eq!(inactive_key.dataspace_id, inactive_dataspace);
    assert_eq!(
        inactive_key.lane_block_height,
        LaneBlockSessionKey::from_proposal(&conflicting_inactive_proposal).lane_block_height
    );
    assert_ne!(
        inactive_proposal.proposal_hash,
        conflicting_inactive_proposal.proposal_hash
    );
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(active_proposal.clone()));
    assert_session_inserted(cache.insert_proposal(inactive_proposal.clone()));
    assert_eq!(cache.len(), 2);

    assert_eq!(
        cache.retain_sessions_for_admissible_lanes(
            |lane_id, dataspace_id, lane_incarnation, lane_block_height, _proposal_height| {
                lane_id == active_lane
                    && dataspace_id == active_dataspace
                    && lane_incarnation == active_proposal.descriptor.lane_incarnation
                    && lane_block_height > 12
            },
        ),
        1
    );

    assert_eq!(cache.len(), 1);
    assert!(cache.get(&active_key).is_some());
    assert!(cache.get(&inactive_key).is_none());
    assert_eq!(
        cache.insert_proposal(conflicting_inactive_proposal),
        Ok(LaneBlockSessionInsertOutcome::Inserted),
        "pruning an inactive session must also release its slot claim"
    );
}

#[test]
fn lane_block_session_cache_prunes_noncanonical_prepared_siblings_but_preserves_commit_evidence() {
    let (keys, validator_set) = three_validator_set();
    let loser = lane_block_proposal_at_height(&validator_set, 13);
    let winner = conflicting_lane_block_proposal_next_view(loser.clone(), 0xD1);
    let protected = conflicting_lane_block_proposal_next_view(winner.clone(), 0xE1);
    let loser_key = LaneBlockSessionKey::from_proposal(&loser);
    let winner_key = LaneBlockSessionKey::from_proposal(&winner);
    let protected_key = LaneBlockSessionKey::from_proposal(&protected);
    let mut cache = LaneBlockSessionCache::new(8);

    for proposal in [&loser, &winner] {
        assert_session_inserted(cache.insert_proposal(proposal.clone()));
        for signer in &keys {
            let vote = signed_vote(&proposal.vote_body(CertPhase::Prepare), signer);
            assert_session_inserted(cache.insert_vote(vote.clone(), Some(&vote.signer)));
        }
    }
    assert!(cache.get(&loser_key).is_some_and(|session| {
        session.prepare_qc.is_some()
            && session.commit_votes.is_empty()
            && session.commit_qc.is_none()
    }));

    assert_eq!(
        cache.prune_uncommitted_sessions_conflicting_with_canonical_proposal(&winner),
        1
    );
    assert!(cache.get(&loser_key).is_none());
    assert!(cache.get(&winner_key).is_some());
    assert!(
        cache
            .proposals_without_commit_qc()
            .iter()
            .all(|proposal| proposal.proposal_hash == winner.proposal_hash)
    );
    assert!(
        cache
            .qcs_for_incomplete_sessions()
            .iter()
            .all(|qc| qc.body.proposal_hash == winner.proposal_hash)
    );
    assert!(
        cache
            .local_vote_rebroadcast_artifacts_for(&peer(&keys[0]))
            .iter()
            .all(|(proposal, _)| proposal.proposal_hash == winner.proposal_hash)
    );
    assert_eq!(
        cache.insert_proposal(loser.clone()),
        Ok(LaneBlockSessionInsertOutcome::Inserted),
        "pruning must release the losing view's proposal slot"
    );
    assert_eq!(
        cache.prune_uncommitted_sessions_conflicting_with_canonical_proposal(&winner),
        1
    );

    assert_session_inserted(cache.insert_proposal(protected.clone()));
    for signer in &keys {
        let prepare_vote = signed_vote(&protected.vote_body(CertPhase::Prepare), signer);
        assert_session_inserted(
            cache.insert_vote(prepare_vote.clone(), Some(&prepare_vote.signer)),
        );
    }
    let commit_vote = signed_vote(&protected.vote_body(CertPhase::Commit), &keys[2]);
    assert_session_inserted(cache.insert_vote(commit_vote.clone(), Some(&commit_vote.signer)));
    assert_eq!(
        cache.prune_uncommitted_sessions_conflicting_with_canonical_proposal(&winner),
        0,
        "conflicting commit evidence must be retained for safety and diagnostics"
    );
    assert!(cache.get(&protected_key).is_some());
}

#[test]
fn lane_block_session_cache_bounds_speculative_siblings_by_historical_context() {
    let keys = [
        checked_bls_keypair(1),
        checked_bls_keypair(2),
        checked_bls_keypair(3),
        checked_bls_keypair(4),
    ];
    let mut validator_set = keys.iter().map(peer).collect::<Vec<_>>();
    validator_set.sort();
    let base = lane_block_proposal_at_height(&validator_set, 13);
    let mut siblings = Vec::new();
    let mut cache = LaneBlockSessionCache::new(256);
    for view in 0_u64..100 {
        let proposal = lane_block_proposal_at_view(
            &base,
            view,
            u8::try_from(view).expect("fixture view fits u8"),
        );
        assert_session_inserted(cache.insert_proposal(proposal.clone()));
        siblings.push(proposal);
    }

    for proposal in [&siblings[0], &siblings[1]] {
        for signer in &keys[..3] {
            let prepare_vote = signed_vote(&proposal.vote_body(CertPhase::Prepare), signer);
            assert_session_inserted(
                cache.insert_vote(prepare_vote.clone(), Some(&prepare_vote.signer)),
            );
        }
    }
    let commit_vote = signed_vote(&siblings[0].vote_body(CertPhase::Commit), &keys[0]);
    assert_session_inserted(cache.insert_vote(commit_vote.clone(), Some(&commit_vote.signer)));
    let commit_body = siblings[1].vote_body(CertPhase::Commit);
    let commit_votes = [
        signed_vote(&commit_body, &keys[1]),
        signed_vote(&commit_body, &keys[2]),
        signed_vote(&commit_body, &keys[3]),
    ];
    let commit_qc =
        aggregate_lane_block_votes_to_qc(commit_body, validator_set.clone(), &commit_votes)
            .expect("disjoint-signer commit QC");
    assert_session_inserted(cache.insert_qc(commit_qc));

    let canonical_key = LaneBlockSessionKey::from_proposal(&siblings[2]);
    let canonical = BTreeSet::from([canonical_key]);
    let mut other_height_base = base.clone();
    other_height_base.descriptor.proposal_height = other_height_base
        .descriptor
        .proposal_height
        .saturating_add(1);
    other_height_base.descriptor.descriptor_hash =
        other_height_base.descriptor.computed_descriptor_hash();
    other_height_base.proposal_hash = other_height_base.computed_proposal_hash();
    for view in 100_u64..103 {
        let proposal = lane_block_proposal_at_view(
            &other_height_base,
            view,
            u8::try_from(view).expect("fixture view fits u8"),
        );
        assert_session_inserted(cache.insert_proposal(proposal));
    }

    assert_eq!(
        cache.prune_excess_speculative_siblings(2, &canonical),
        96,
        "only two ordinary siblings per proposal-height route context may remain"
    );
    let first_height_views = cache
        .sessions
        .iter()
        .filter_map(|(key, session)| {
            (session_proposal_height(session) == Some(base.descriptor.proposal_height))
                .then_some(key.lane_block_view)
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(first_height_views, BTreeSet::from([0, 1, 2, 98, 99]));
    let second_height_views = cache
        .sessions
        .iter()
        .filter_map(|(key, session)| {
            (session_proposal_height(session) == Some(other_height_base.descriptor.proposal_height))
                .then_some(key.lane_block_view)
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(second_height_views, BTreeSet::from([101, 102]));

    assert_eq!(
        cache.prune_uncommitted_sessions_below_proposal_view(
            base.descriptor.proposal_height,
            99,
            &canonical,
        ),
        1
    );
    let first_height_views = cache
        .sessions
        .iter()
        .filter_map(|(key, session)| {
            (session_proposal_height(session) == Some(base.descriptor.proposal_height))
                .then_some(key.lane_block_view)
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(
        first_height_views,
        BTreeSet::from([0, 1, 2, 99]),
        "view pruning must preserve canonical and commit-evidence siblings"
    );
}

#[test]
fn lane_block_session_capacity_and_pruning_preserve_commit_locks() {
    let (keys, validator_set) = three_validator_set();
    let base = lane_block_proposal_at_height(&validator_set, 13);
    let protected = lane_block_proposal_at_view(&base, 0, 0x40);
    let protected_key = LaneBlockSessionKey::from_proposal(&protected);
    let commit_vote = signed_vote(&protected.vote_body(CertPhase::Commit), &keys[0]);
    let mut cache = LaneBlockSessionCache::new(1);
    assert_session_inserted(cache.insert_proposal(protected.clone()));
    for signer in &keys {
        let prepare_vote = signed_vote(&protected.vote_body(CertPhase::Prepare), signer);
        assert_session_inserted(
            cache.insert_vote(prepare_vote.clone(), Some(&prepare_vote.signer)),
        );
    }
    assert_session_inserted(cache.insert_vote(commit_vote.clone(), Some(&commit_vote.signer)));
    for view in 1_u64..32 {
        assert_session_inserted(cache.insert_proposal(lane_block_proposal_at_view(
            &base,
            view,
            u8::try_from(view).expect("fixture view fits u8"),
        )));
    }
    assert!(
        cache.get(&protected_key).is_some(),
        "ordinary capacity eviction must never discard commit evidence"
    );
    assert!(
        cache.len() <= 2,
        "only one ordinary replay session may remain"
    );

    assert!(
        cache.retain_sessions_for_admissible_lanes(|_, _, _, _, _| false) > 0,
        "inactive-route pruning should remove replay state"
    );
    assert!(cache.is_empty());
    let conflicting = lane_block_proposal_at_view(&base, 40, 0xE0);
    assert_session_inserted(cache.insert_proposal(conflicting.clone()));
    for signer in &keys {
        let prepare_vote = signed_vote(&conflicting.vote_body(CertPhase::Prepare), signer);
        assert_session_inserted(
            cache.insert_vote(prepare_vote.clone(), Some(&prepare_vote.signer)),
        );
    }
    let conflicting_vote = signed_vote(&conflicting.vote_body(CertPhase::Commit), &keys[0]);
    assert_eq!(
        cache.insert_vote(conflicting_vote, None),
        Err(LaneBlockSessionError::ConflictingVote),
        "the signer commit lock must outlive pruned session state"
    );
}

#[test]
fn drained_committed_sessions_retire_under_capacity_but_keep_signer_lock() {
    let (keys, validator_set) = two_validator_set();
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(1);
    let first = lane_block_proposal_at_height(&validator_set, 13);
    let first_key = LaneBlockSessionKey::from_proposal(&first);

    for lane_height in 13_u64..45 {
        let proposal = lane_block_proposal_at_height(&validator_set, lane_height);
        assert_session_inserted(cache.insert_proposal(proposal.clone()));
        for phase in [CertPhase::Prepare, CertPhase::Commit] {
            let body = proposal.vote_body(phase);
            let votes = [signed_vote(&body, &keys[0]), signed_vote(&body, &keys[1])];
            let qc = aggregate_lane_block_votes_to_qc(body, validator_set.clone(), &votes)
                .expect("lane block QC");
            assert_session_inserted(cache.insert_qc_with_pops(qc, &pops));
        }
        assert_eq!(
            cache.drain_committed_sessions_up_to(1).len(),
            1,
            "each certified lane session should hand off once"
        );
        assert!(
            cache.len() <= 1,
            "drained commit evidence must return under the ordinary cache bound"
        );
    }
    assert!(
        cache.get(&first_key).is_none(),
        "the oldest drained session should be retired under sustained progress"
    );

    let conflicting = lane_block_proposal_at_view(&first, 99, 0xF0);
    assert_session_inserted(cache.insert_proposal(conflicting.clone()));
    for signer in &keys[..2] {
        let prepare_vote = signed_vote(&conflicting.vote_body(CertPhase::Prepare), signer);
        assert_session_inserted(
            cache.insert_vote(prepare_vote.clone(), Some(&prepare_vote.signer)),
        );
    }
    let conflicting_vote = signed_vote(&conflicting.vote_body(CertPhase::Commit), &keys[0]);
    assert_eq!(
        cache.insert_vote(conflicting_vote, None),
        Err(LaneBlockSessionError::ConflictingVote),
        "retiring drained replay state must not retire the signer commit lock"
    );
    assert!(cache.commit_vote_lock_len() > 0);
    assert!(
        cache.prune_sessions_and_commit_vote_locks_for_finalized_slots(
            |lane_id, dataspace_id, _lane_incarnation, lane_block_height| {
                lane_id == first.descriptor.lane_id
                    && dataspace_id == first.descriptor.dataspace_id
                    && lane_block_height <= 44
            },
        ) > 0
    );
    assert!(cache.is_empty());
    assert_eq!(
        cache.commit_vote_lock_len(),
        0,
        "only an explicit durable boundary should retire historical signer locks"
    );
}

#[test]
fn durable_slot_retirement_covers_only_finalized_lane_heights() {
    let (keys, validator_set) = three_validator_set();
    let mut cache = LaneBlockSessionCache::new(8);
    for lane_height in 13_u64..=15 {
        let proposal = lane_block_proposal_at_height(&validator_set, lane_height);
        assert_session_inserted(cache.insert_proposal(proposal.clone()));
        for signer in &keys {
            let prepare_vote = signed_vote(&proposal.vote_body(CertPhase::Prepare), signer);
            assert_session_inserted(
                cache.insert_vote(prepare_vote.clone(), Some(&prepare_vote.signer)),
            );
        }
        let vote = signed_vote(&proposal.vote_body(CertPhase::Commit), &keys[0]);
        assert_session_inserted(cache.insert_vote(vote.clone(), Some(&vote.signer)));
    }
    assert_eq!(cache.commit_vote_lock_slots().len(), 3);

    assert_eq!(
        cache.prune_sessions_and_commit_vote_locks_for_finalized_slots(
            |lane_id, dataspace_id, _lane_incarnation, lane_block_height| {
                lane_id == LaneId::new(7)
                    && dataspace_id == DataSpaceId::new(11)
                    && lane_block_height <= 14
            },
        ),
        4,
        "two sessions and their two signer locks should retire atomically"
    );
    assert_eq!(cache.len(), 1);
    assert_eq!(
        cache.commit_vote_lock_slots(),
        BTreeSet::from([(
            LaneId::new(7),
            DataSpaceId::new(11),
            lane_block_proposal_at_height(&validator_set, 15)
                .descriptor
                .lane_incarnation,
            15,
        )]),
        "the higher unfinalized slot must remain protected"
    );
}

#[test]
fn lane_block_session_cache_reports_undrained_committed_admissible_lanes() {
    let (keys, validator_set) = two_validator_set();
    let pending_lane = LaneId::new(7);
    let pending_dataspace = DataSpaceId::new(11);
    let drained_lane = LaneId::new(8);
    let drained_dataspace = DataSpaceId::new(12);
    let inactive_lane = LaneId::new(9);
    let inactive_dataspace = DataSpaceId::new(13);
    let pending_proposal = rebind_lane_block_proposal_route(
        lane_block_proposal_at_height(&validator_set, 13),
        pending_lane,
        pending_dataspace,
    );
    let drained_proposal = retag_lane_block_proposal_payload(
        rebind_lane_block_proposal_route(
            lane_block_proposal_at_height(&validator_set, 14),
            drained_lane,
            drained_dataspace,
        ),
        0x80,
    );
    let inactive_proposal = retag_lane_block_proposal_payload(
        rebind_lane_block_proposal_route(
            lane_block_proposal_at_height(&validator_set, 15),
            inactive_lane,
            inactive_dataspace,
        ),
        0xC0,
    );
    let prepare_body = drained_proposal.vote_body(CertPhase::Prepare);
    let prepare_vote_a = signed_vote(&prepare_body, &keys[0]);
    let prepare_vote_b = signed_vote(&prepare_body, &keys[1]);
    let prepare_qc = aggregate_lane_block_votes_to_qc(
        prepare_body,
        drained_proposal.descriptor.validator_set.clone(),
        &[prepare_vote_a, prepare_vote_b],
    )
    .expect("prepare QC");
    let commit_body = drained_proposal.vote_body(CertPhase::Commit);
    let commit_vote_a = signed_vote(&commit_body, &keys[0]);
    let commit_vote_b = signed_vote(&commit_body, &keys[1]);
    let commit_qc = aggregate_lane_block_votes_to_qc(
        commit_body,
        drained_proposal.descriptor.validator_set.clone(),
        &[commit_vote_a, commit_vote_b],
    )
    .expect("commit QC");
    let pops = signer_pops(&keys);
    let mut cache = LaneBlockSessionCache::new(4);

    assert_session_inserted(cache.insert_proposal(pending_proposal.clone()));
    assert_session_inserted(cache.insert_proposal(drained_proposal.clone()));
    assert_session_inserted(cache.insert_qc_with_pops(prepare_qc, &pops));
    assert_session_inserted(cache.insert_qc_with_pops(commit_qc, &pops));
    assert_session_inserted(cache.insert_proposal(inactive_proposal.clone()));

    let before_drain = [&pending_proposal, &drained_proposal];
    let admissible_pending = cache.pending_lane_ids_for_admissible_lanes(
        |lane_id, dataspace_id, lane_incarnation, lane_block_height, _proposal_height| {
            any_lane_slot(
                &before_drain,
                lane_id,
                dataspace_id,
                lane_incarnation,
                lane_block_height,
            )
        },
    );
    assert_eq!(
        admissible_pending,
        BTreeSet::from([drained_lane]),
        "only commit-certified sessions should block their lanes before drain"
    );

    let admissible_inflight_before_drain = cache.inflight_lane_ids_for_admissible_lanes(
        |lane_id,
         dataspace_id,
         lane_incarnation,
         lane_block_height,
         _proposal_height,
         _has_consensus_evidence| {
            any_lane_slot(
                &before_drain,
                lane_id,
                dataspace_id,
                lane_incarnation,
                lane_block_height,
            )
        },
    );
    assert_eq!(
        admissible_inflight_before_drain,
        BTreeSet::from([pending_lane, drained_lane]),
        "in-flight proposal planning should block both uncertified and commit-certified sessions before drain"
    );

    assert_eq!(cache.drain_committed_sessions().len(), 1);
    let after_drain = [&pending_proposal, &drained_proposal, &inactive_proposal];
    let admissible_after_drain = cache.pending_lane_ids_for_admissible_lanes(
        |lane_id, dataspace_id, lane_incarnation, lane_block_height, _proposal_height| {
            any_lane_slot(
                &after_drain,
                lane_id,
                dataspace_id,
                lane_incarnation,
                lane_block_height,
            )
        },
    );
    assert_eq!(
        admissible_after_drain,
        BTreeSet::new(),
        "drained committed and uncertified sessions should not block proposal retries"
    );

    let admissible_inflight_after_drain = cache.inflight_lane_ids_for_admissible_lanes(
        |lane_id,
         dataspace_id,
         lane_incarnation,
         lane_block_height,
         _proposal_height,
         _has_consensus_evidence| {
            any_lane_slot(
                &after_drain,
                lane_id,
                dataspace_id,
                lane_incarnation,
                lane_block_height,
            )
        },
    );
    assert_eq!(
        admissible_inflight_after_drain,
        BTreeSet::from([pending_lane, inactive_lane]),
        "drained committed sessions should leave the in-flight set after drain"
    );
}

// Backpressure and adversarial vote-set tests retain their stable libtest paths.
