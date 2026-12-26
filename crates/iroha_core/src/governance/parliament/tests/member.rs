fn no_ballot_evidence(_: &BallotAttemptId) -> Option<&'static TimedOvnLifecycleStateV1> {
    None
}

/// The actions in `view` without their bodies.
fn action_kinds(view: &ParliamentMemberViewV1) -> Vec<ParliamentMemberActionKindV1> {
    view.actions.iter().map(|action| action.kind).collect()
}

#[test]
fn a_member_view_follows_an_invitation_a_seat_and_a_public_finding() {
    let mut state = state(vec![
        RequiredParliamentBodyV1 {
            body: ParliamentBody::InterestPanel,
            decision_mode: ParliamentDecisionModeV1::PublicFinding,
        },
        RequiredParliamentBodyV1 {
            body: ParliamentBody::PolicyJury,
            decision_mode: ParliamentDecisionModeV1::HiddenBindingBallot,
        },
    ]);
    let id = state.attempt.id;
    state
        .complete_qualification(id)
        .expect("enter first public body");
    let mut request_ids = Vec::new();
    let mut elections = Vec::new();
    for body in [ParliamentBody::InterestPanel, ParliamentBody::PolicyJury] {
        let (request, candidates) =
            sortition_request(id, 0, body, 12, 4, 3, 10, 20, beacon_session(90), None);
        elections.push(request.body_election_attempt_id);
        request_ids.push(request.id);
        state
            .register_sortition_request(id, 0, request, candidates)
            .expect("register body request");
    }
    let election_id = elections[0];
    request_ids.sort_unstable();
    consume_sortition(
        &mut state,
        id,
        request_ids,
        beacon_session(90),
        20,
        pulse_id(91),
    )
    .expect("draw both bodies");
    state
        .begin_invitation_acceptance(id, election_id, 20, 1)
        .expect("open interest invitations");
    let election = state.election(&election_id).expect("interest election");
    let members: Vec<_> = election
        .primary_assignments()
        .iter()
        .map(|assignment| assignment.member.clone())
        .collect();
    let member = members[0].clone();
    let view = |state: &ParliamentAttemptStateV1, account: &AccountId, height| {
        state.member_view(account, height, no_ballot_evidence)
    };
    let interest = |view: &ParliamentMemberViewV1| {
        view.invitations
            .iter()
            .find(|invitation| invitation.body == ParliamentBody::InterestPanel)
            .cloned()
            .expect("interest invitation")
    };

    // One block to answer, from height 20, so 20 is also the last height that accepts one.
    let invited = view(&state, &member, 20);
    assert_eq!(
        interest(&invited),
        ParliamentMemberInvitationV1 {
            body: ParliamentBody::InterestPanel,
            election_attempt_id: election_id,
            alternate: false,
            accepted: None,
            close_height: Some(20),
        }
    );
    assert_eq!(
        action_kinds(&invited),
        [ParliamentMemberActionKindV1::RecordInvitationResponse {
            election_attempt_id: election_id
        }]
    );
    assert_eq!(invited.actions[0].deadline_height, Some(20));
    state
        .check_invitation_response(id, election_id, &member, 20)
        .expect("the ledger accepts an answer at the last height");
    state
        .check_invitation_response(id, election_id, &member, 21)
        .expect_err("and none after it");
    assert!(invited.seats.is_empty());
    assert!(
        view(&state, &member, 21).actions.is_empty(),
        "an expired invitation offers nothing"
    );
    assert_eq!(
        view(&state, &account(99), 20),
        ParliamentMemberViewV1::default(),
        "an account that was not drawn learns nothing"
    );

    for member in &members {
        state
            .record_invitation_response(id, election_id, member, true, 20)
            .expect("primary accepts");
    }
    let accepted = view(&state, &member, 20);
    assert_eq!(interest(&accepted).accepted, Some(true));
    assert!(accepted.actions.is_empty());

    let body_id = state
        .seal_body_roster(id, election_id, 21)
        .expect("seal public body");
    let seat = AssignmentId::derive_v1(election_id, &member);
    let absence = ParliamentMemberActionKindV1::RecordAttemptAbsence {
        body_instance_id: body_id,
        assignment_id: seat,
    };
    let seated = view(&state, &member, 22);
    assert_eq!(
        seated.seats,
        [ParliamentMemberSeatV1 {
            body: ParliamentBody::InterestPanel,
            body_instance_id: body_id,
            assignment_id: seat,
            absent: false,
            endorsed_result_root: None,
        }]
    );
    assert_eq!(action_kinds(&seated), [absence]);
    assert_eq!(seated.actions[0].deadline_height, None);

    for phase in [
        DeliberationPhaseV1::Orientation,
        DeliberationPhaseV1::Evidence,
        DeliberationPhaseV1::Questions,
        DeliberationPhaseV1::Responses,
        DeliberationPhaseV1::Deliberation,
        DeliberationPhaseV1::Reflection,
    ] {
        state
            .advance_body_phase(id, body_id, phase, 22, 10)
            .expect("advance public deliberation");
    }
    let endorse = ParliamentMemberActionKindV1::EndorsePublicFinding {
        body_instance_id: body_id,
    };
    let reflecting = view(&state, &member, 32);
    assert_eq!(action_kinds(&reflecting), [endorse, absence]);
    assert!(
        reflecting
            .actions
            .iter()
            .all(|action| action.deadline_height == Some(32))
    );
    assert!(view(&state, &member, 33).actions.is_empty());

    // Each listed action executes at the height that the view was asked for, and is then gone.
    let mut absent = state.clone();
    absent
        .record_attempt_absence(id, body_id, seat, &member, 32)
        .expect("listed absence executes");
    let absent = view(&absent, &member, 32);
    assert!(absent.seats[0].absent);
    assert!(absent.actions.is_empty());
    state
        .endorse_public_finding(id, body_id, root(92), &member, 32)
        .expect("listed endorsement executes");
    let endorsed = view(&state, &member, 32);
    assert_eq!(endorsed.seats[0].endorsed_result_root, Some(root(92)));
    assert!(endorsed.actions.is_empty());
    let other = view(&state, &members[1], 32);
    assert_eq!(other.seats[0].endorsed_result_root, None);
    assert_eq!(action_kinds(&other), [endorse]);
    assert!(state.retains_bond_of(&member));
    assert!(!state.retains_bond_of(&account(99)));
}

#[test]
fn a_member_view_follows_registration_and_dropout_of_a_hidden_ballot() {
    let BodyFixture {
        mut state, body_id, ..
    } = sealed_policy_body(3);
    advance_to_vote(&mut state, body_id);
    let id = state.attempt.id;
    let ballot_attempt_id = BallotAttemptId::derive_v1(body_id, 0);
    let network_binding = *network_id().as_bytes();
    let tle_key = casting_tle_key(network_binding, 0xA0);
    let tle_key_session_id = tle_key.public_state().key_session_id;
    let release_beacon = beacon_session(0xA4);
    state
        .register_ballot_attempt(
            id,
            body_id,
            ballot_attempt_id,
            0,
            TleSessionId::derive_v1(ballot_attempt_id, tle_key_session_id, release_beacon, 40),
            tle_key_session_id,
            release_beacon,
            27,
            timed_ovn_policy(),
            40,
        )
        .expect("register ballot");
    let session = TimedOvnSessionPublicV1 {
        network_id: network_binding,
        proposal_content_id: *state.proposal_content_id().as_bytes(),
        governance_attempt_id: *id.as_bytes(),
        body_instance_id: *body_id.as_bytes(),
        ballot_attempt_id: *ballot_attempt_id.as_bytes(),
        parameter_hash: timed_ovn_parameter_hash_v1(),
        tle_key_session_id,
        tle_key_transcript_hash: tle_key.public_state().transcript_hash,
        tle_master_public_key: *tle_key.master_public_key().as_bytes(),
    };
    let mut evidence = TimedOvnLifecycleStateV1::open_registration(session, 27, 40, &tle_key)
        .expect("open registration");
    let members: Vec<_> = state
        .body(&body_id)
        .expect("fixture body")
        .assignments()
        .iter()
        .map(|assignment| assignment.member.clone())
        .collect();
    let close = state.ballots[&ballot_attempt_id].registration_close_height;
    let freeze = state.ballots[&ballot_attempt_id].survivor_freeze_height;
    let register = ParliamentMemberActionKindV1::RegisterBallotParticipant { ballot_attempt_id };
    let leave = ParliamentMemberActionKindV1::RecordBallotDropout { ballot_attempt_id };
    let actions = |state: &ParliamentAttemptStateV1,
                   evidence: &TimedOvnLifecycleStateV1,
                   member: &AccountId,
                   height| {
        let view = state.member_view(member, height, |ballot| {
            (*ballot == ballot_attempt_id).then_some(evidence)
        });
        (
            action_kinds(&view),
            view.actions
                .first()
                .and_then(|action| action.deadline_height),
        )
    };

    let mut rng = StdRng::from_seed([0xA5; 32]);
    for member in &members {
        assert_eq!(
            actions(&state, &evidence, member, 28),
            (vec![register], Some(close - 1))
        );
        assert!(actions(&state, &evidence, member, close).0.is_empty());
        let participant = parliament_ballot_participant_hash_v1(ballot_attempt_id, member);
        let (_, registration) = TimedOvnRegistrationSecretV1::generate_with_rng(
            &session.rebuild(&tle_key).expect("timed session"),
            participant,
            &mut rng,
        )
        .expect("registration");
        evidence = evidence
            .register_participant(participant, registration.to_bytes(), &tle_key)
            .expect("authenticated registration");
        assert!(
            actions(&state, &evidence, member, 28).0.is_empty(),
            "a registered member cannot register twice"
        );
    }
    assert!(actions(&state, &evidence, &account(99), 28).0.is_empty());

    let evidence = evidence
        .close_registration(&tle_key)
        .expect("close registration evidence");
    let TimedOvnLifecycleStateV1::RegistrationClosed(closed) = &evidence else {
        panic!("expected closed registration");
    };
    let (_, roster) = closed.validate(&tle_key).expect("closed roster");
    state
        .close_ballot_registration(id, ballot_attempt_id, *roster.roster_root(), 3, close)
        .expect("close registration");
    for member in &members {
        assert_eq!(
            actions(&state, &evidence, member, close),
            (vec![leave], Some(freeze - 1))
        );
    }
    let left = evidence
        .clone()
        .record_dropout(
            parliament_ballot_participant_hash_v1(ballot_attempt_id, &members[0]),
            &tle_key,
        )
        .expect("listed dropout executes");
    assert!(actions(&state, &left, &members[0], close).0.is_empty());
    assert_eq!(actions(&state, &left, &members[1], close).0, [leave]);
}
