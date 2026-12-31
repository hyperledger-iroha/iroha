//! Reconcile a committed attempt and casting board with the operator's decision.

use eyre::Result;
use iroha_core::governance::parliament_anonymous::{
    AnonymousLifecycleItemV1, AnonymousParliamentAttemptStateV1 as Attempt,
};
use iroha_data_model::{
    account::AccountId,
    governance::{
        anonymous_ballot::{
            AnonymousParliamentTransitionV1 as Intent, BodyDecisionModeV1,
            ParliamentBallotBoardRecordV1,
        },
        types::{
            BodyElectionAttemptId, GovernanceAttemptStatusV1, ParliamentBody,
            ParliamentSeatAssignmentV1 as Seat,
        },
    },
    isi::governance::{
        ParliamentEndorsePublicFindingV1, ParliamentInvitationDecisionV1,
        ParliamentRecordInvitationResponseV1,
    },
};
use rand::seq::SliceRandom as _;

use super::closing_time;

/// An invitation to a binding seat is accepted by registration alone. Casting actions
/// ask the wallet to check its local nullifier in the committed corpus before sending.
#[derive(Debug)]
pub(super) enum Action<'a> {
    Transition {
        account: Option<&'a AccountId>,
        intent: Intent,
    },
    Credential {
        election: BodyElectionAttemptId,
        seat: &'a Seat,
    },
    Ballot {
        body: ParliamentBody,
        seat: &'a Seat,
    },
}

impl<'a> Action<'a> {
    pub(super) fn account(&self) -> Option<&'a AccountId> {
        match self {
            Self::Transition { account, .. } => *account,
            Self::Credential { seat, .. } | Self::Ballot { seat, .. } => Some(&seat.member),
        }
    }
}

/// The only two permissionless sortition requests. A pending exhaustion item belongs
/// to the pass and cannot be replaced with a retry by either driver.
pub(crate) fn sortition_intent(state: &Attempt) -> Result<Option<Intent>> {
    if state.attempt().status != GovernanceAttemptStatusV1::Active
        || state.qualification().ended().is_none()
    {
        return Ok(None);
    }
    if state.generations().is_empty() {
        return Ok(Some(Intent::RegisterInitialSortition));
    }
    if !state.no_roster_bodies().is_empty()
        && !state
            .lifecycle_items()?
            .iter()
            .any(|due| matches!(due.item, AnonymousLifecycleItemV1::RejectExhausted { .. }))
    {
        return Ok(Some(Intent::RegisterSortitionRetry));
    }
    Ok(None)
}

pub(super) fn next_actions<'a>(
    state: &'a Attempt,
    board: Option<&(ParliamentBody, ParliamentBallotBoardRecordV1)>,
    now: u64,
    finding_root: [u8; 32],
) -> Result<Vec<Action<'a>>> {
    let mut actions = Vec::new();
    if state.attempt().status != GovernanceAttemptStatusV1::Active
        || state.qualification().ended().is_none()
    {
        return Ok(actions);
    }
    // Seven days after its review an economic attempt takes no first request any more. The
    // block pass ends it.
    let lapsed = state.lifecycle_items()?.iter().any(|item| {
        item.due_ms <= now && matches!(item.item, AnonymousLifecycleItemV1::LapseRequest { .. })
    });
    let registration = sortition_intent(state)?.filter(|_| !lapsed);
    if state.generations().is_empty() {
        return Ok(registration
            .into_iter()
            .map(|intent| Action::Transition {
                account: None,
                intent,
            })
            .collect());
    }
    let id = state.attempt().id;
    for generation in state.generations() {
        for election in generation.elections() {
            if election.closed().is_some() {
                continue;
            }
            for seat in election.primaries().iter().chain(election.alternates()) {
                // This authoritative predicate also skips a declined invitation and stale
                // elections which were superseded by a retry.
                if state
                    .invitation(id, election.id(), election.body(), &seat.member, now)
                    .is_err()
                {
                    continue;
                }
                let action = match BodyDecisionModeV1::of(election.body()) {
                    BodyDecisionModeV1::AnonymousBallot => Action::Credential {
                        election: election.id(),
                        seat,
                    },
                    BodyDecisionModeV1::PublicFinding => Action::Transition {
                        account: Some(&seat.member),
                        intent: Intent::RecordInvitationResponse(
                            ParliamentRecordInvitationResponseV1 {
                                election_attempt_id: election.id(),
                                body: election.body(),
                                decision: ParliamentInvitationDecisionV1::Accept,
                            },
                        ),
                    },
                };
                actions.push(action);
            }
        }
    }
    if let Some(intent) = registration {
        actions.push(Action::Transition {
            account: None,
            intent,
        });
    }
    for required in &state.policy().required_bodies {
        let body = required.body;
        if state.result(body).is_some() {
            continue;
        }
        let Some(body_state) = state.body(body) else {
            continue;
        };
        if let Some(finding) = body_state.finding()
            && finding.decision().is_none()
            && state
                .finding_close_ms(body)
                .is_some_and(|deadline| now < deadline)
        {
            for seat in body_state.seats() {
                if !finding.endorsements().contains_key(&seat.assignment_id)
                    && !finding.excluded().contains(&seat.assignment_id)
                {
                    actions.push(Action::Transition {
                        account: Some(&seat.member),
                        intent: Intent::EndorsePublicFinding(ParliamentEndorsePublicFindingV1 {
                            body_instance_id: body_state.sealed_body().body_instance_id,
                            result_root: finding_root,
                        }),
                    });
                }
            }
        }
        if let Some((role, record)) = board
            && *role == body
            && record.closure.is_none()
            && closing_time(record).is_some_and(|end| now < end)
        {
            actions.extend(
                body_state
                    .seats()
                    .iter()
                    .map(|seat| Action::Ballot { body, seat }),
            );
        }
    }
    Ok(actions)
}

/// Cast this round's ballots in an order drawn from `random`; every signed action stays
/// where it is.
///
/// One driver casts seat after seat and mines each stamp in between, so the public corpus
/// keeps the order it casts in. In the public seat order that corpus would name the voter
/// of every choice.
pub(super) fn draw_ballot_order(actions: &mut [Action<'_>], random: &mut impl rand::Rng) {
    let ballots = |a: &Action<'_>, b: &Action<'_>| {
        matches!((a, b), (Action::Ballot { .. }, Action::Ballot { .. }))
    };
    for run in actions.chunk_by_mut(ballots) {
        run.shuffle(random);
    }
}

#[cfg(test)]
mod tests {
    use rand::SeedableRng as _;

    use super::*;
    use iroha_core::governance::parliament_anonymous::{
        AnonymousAttemptOriginV1, AnonymousGenerationStatusV1, AnonymousSortitionPulseV1,
    };
    use iroha_data_model::governance::anonymous_ballot::{
        AnonymousGovernanceAttemptV1, BallotCastingClockV1,
    };

    // Public Torii vectors from a signed genesis and an actual reducer draw.
    fn opening() -> (Attempt, ParliamentBallotBoardRecordV1) {
        let state = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/governance/anonymous_ballot_http_v1/attempt.nrt"
        ));
        let board = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/governance/anonymous_ballot_http_v1/board.nrt"
        ));
        (
            norito::decode_from_bytes(state).unwrap(),
            norito::decode_from_bytes(board).unwrap(),
        )
    }

    fn replay_to_draw() -> (
        Attempt,
        iroha_data_model::NetworkId,
        iroha_data_model::governance::GovernanceAnchorV1,
    ) {
        let (fixture, board) = opening();
        let original = fixture.attempt();
        let network = board.context.body_context.network_id;
        let origin = AnonymousAttemptOriginV1 {
            created_at_ms: fixture.qualification().created_at_ms(),
            randomness_redraws_before_attempt: fixture.randomness_redraws_before_attempt(),
        };
        let mut state = Attempt::try_new(
            *fixture.purpose(),
            AnonymousGovernanceAttemptV1::new_v1(
                original.proposal_content_id,
                original.sequence,
                original.risk_tier,
            ),
            fixture.policy().clone(),
            fixture.proposal().clone(),
            fixture.expected_head(),
            origin,
        )
        .unwrap();
        let root = [1; 32];
        let start = fixture.qualification().started().unwrap();
        let end = fixture.qualification().ended().unwrap();
        state.start_qualification(start).unwrap();
        assert!(
            next_actions(&state, None, start.timestamp_ms, root)
                .unwrap()
                .is_empty()
        );
        state.end_qualification(end).unwrap();
        assert!(matches!(
            &next_actions(&state, None, end.timestamp_ms, root).unwrap()[..],
            [Action::Transition {
                intent: Intent::RegisterInitialSortition,
                ..
            }]
        ));

        let generation = &fixture.generations()[0];
        state
            .register_initial_sortition(
                original.id,
                &network,
                generation.request_height(),
                end.timestamp_ms,
                generation.candidates().to_vec(),
            )
            .unwrap();
        assert!(
            next_actions(&state, None, end.timestamp_ms, root)
                .unwrap()
                .is_empty()
        );
        let AnonymousGenerationStatusV1::Drawn(draw) = generation.status() else {
            panic!("fixture has a committed draw")
        };
        state
            .draw_generation(
                &network,
                AnonymousSortitionPulseV1 {
                    beacon_session_id: generation.elections()[0].request().beacon_session_id,
                    height: generation.slot(),
                    pulse_id: draw.pulse_id,
                    output: draw.pulse_output,
                },
                draw.at,
            )
            .unwrap();
        (state, network, draw.at)
    }

    #[test]
    fn resumes_from_qualification_and_an_individual_committed_response() {
        let (mut state, _, draw) = replay_to_draw();
        let id = state.attempt().id;
        let now = draw.timestamp_ms;
        let root = [1; 32];
        let actions = next_actions(&state, None, now, root).unwrap();
        assert!(
            actions
                .iter()
                .any(|action| matches!(action, Action::Credential { .. }))
        );
        let (member, response) = actions
            .iter()
            .find_map(|action| match action {
                Action::Transition {
                    account: Some(account),
                    intent: Intent::RecordInvitationResponse(response),
                } => Some(((*account).clone(), *response)),
                _ => None,
            })
            .unwrap();
        let count = actions.len();
        state
            .record_invitation_response(
                id,
                response.election_attempt_id,
                response.body,
                &member,
                true,
                now,
            )
            .unwrap();
        let resumed = next_actions(&state, None, now, root).unwrap();
        assert_eq!(resumed.len(), count - 1);
        assert!(!resumed.iter().any(|action| matches!(action, Action::Transition { account: Some(account), intent: Intent::RecordInvitationResponse(r) } if **account == member && *r == response)));
        assert!(
            next_actions(
                &state,
                None,
                now + state.policy().lifecycle_policy.invitation_window_ms,
                root
            )
            .unwrap()
            .is_empty()
        );
    }

    #[test]
    fn only_outstanding_seats_endorse_the_agreed_root_during_reflection() {
        use iroha_data_model::governance::types::DeliberationPhaseV1;
        let (mut state, network, mut at) = replay_to_draw();
        let id = state.attempt().id;
        let first = &state.generations()[0].elections()[0];
        let role = first.body();
        let election = first.id();
        let roster = first.primaries().to_vec();
        for seat in &roster {
            state
                .record_invitation_response(id, election, role, &seat.member, true, at.timestamp_ms)
                .unwrap();
        }
        let item = AnonymousLifecycleItemV1::CloseInvitations {
            body: role,
            election,
        };
        at.height += 1;
        at.timestamp_ms += state.policy().lifecycle_policy.invitation_window_ms;
        at.position = 0;
        state
            .apply_item_with_credentials(&network, item, at, |_, _| {
                panic!("public body needs no credentials")
            })
            .unwrap();

        let agreed = [0x37; 32];
        let endorsers = |state: &Attempt, time| {
            let instance = state.sealed_body(role).unwrap().body_instance_id;
            next_actions(state, None, time, agreed)
                .unwrap()
                .into_iter()
                .filter_map(|action| match action {
                    Action::Transition {
                        account: Some(member),
                        intent: Intent::EndorsePublicFinding(payload),
                    } => {
                        assert_eq!(payload.result_root, agreed);
                        assert_eq!(payload.body_instance_id, instance);
                        Some(member.clone())
                    }
                    _ => None,
                })
                .collect::<std::collections::BTreeSet<_>>()
        };
        // Follow the reducer's deadlines through all five phases before Reflection.
        for _ in 0..5 {
            assert!(endorsers(&state, at.timestamp_ms).is_empty());
            at.height += 1;
            at.timestamp_ms = state.lifecycle_items().unwrap().iter().find(|due| matches!(
                due.item, AnonymousLifecycleItemV1::AdvancePhase { body, .. } if body == role
            )).unwrap().due_ms;
            state.advance_phase(role, at).unwrap();
        }
        assert_eq!(
            state.body(role).unwrap().current_phase().unwrap().phase,
            DeliberationPhaseV1::Reflection
        );
        let mut expected = roster
            .iter()
            .map(|seat| seat.member.clone())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(endorsers(&state, at.timestamp_ms), expected);
        let instance = state.sealed_body(role).unwrap().body_instance_id;
        let member = &roster[0].member;
        state
            .endorse_public_finding(id, instance, agreed, member, at.timestamp_ms)
            .unwrap();
        expected.remove(member);
        assert_eq!(endorsers(&state, at.timestamp_ms), expected);
        assert!(endorsers(&state, state.finding_close_ms(role).unwrap()).is_empty());
    }

    #[test]
    fn ballots_require_the_successor_clock_and_stop_at_closing_time() {
        let (state, mut record) = opening();
        let role = record.context.body_context.body_role;
        let opening = record.opening.unwrap();
        assert!(
            next_actions(
                &state,
                Some(&(role, record.clone())),
                opening.timestamp_ms,
                [1; 32]
            )
            .unwrap()
            .is_empty()
        );
        let now = opening.timestamp_ms + 1000;
        record.casting_clock = Some(BallotCastingClockV1 {
            height: opening.height + 1,
            timestamp_ms: now,
        });
        let close = closing_time(&record).unwrap();
        let board = (role, record);
        let actions = next_actions(&state, Some(&board), now, [1; 32]).unwrap();
        assert_eq!(actions.len(), state.body(role).unwrap().seats().len());
        assert!(actions.iter().all(|a| matches!(a, Action::Ballot { body, seat } if *body == role && state.body(role).unwrap().seats().contains(seat))));
        assert!(
            next_actions(&state, Some(&board), close, [1; 32])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn the_cast_order_is_drawn_and_never_the_public_seat_order() {
        let (state, mut record) = opening();
        let role = record.context.body_context.body_role;
        let opening = record.opening.unwrap();
        let now = opening.timestamp_ms + 1000;
        record.casting_clock = Some(BallotCastingClockV1 {
            height: opening.height + 1,
            timestamp_ms: now,
        });
        let board = (role, record);
        let seats = state.body(role).unwrap().seats();
        let assignment = |action: &Action<'_>| match action {
            Action::Ballot { seat, .. } => Some(seat.assignment_id),
            _ => None,
        };
        let signed = || Action::Transition {
            account: None,
            intent: Intent::RegisterSortitionRetry,
        };
        let mut orders = std::collections::BTreeSet::new();
        for seed in 0..64 {
            // Signed actions before and after the ballots keep their places.
            let mut actions = vec![signed()];
            actions.extend(next_actions(&state, Some(&board), now, [1; 32]).unwrap());
            actions.push(signed());
            draw_ballot_order(&mut actions, &mut rand::rngs::StdRng::seed_from_u64(seed));
            assert!(assignment(&actions[0]).is_none());
            assert!(assignment(actions.last().unwrap()).is_none());
            let cast: Vec<_> = actions.iter().filter_map(assignment).collect();
            assert_eq!(cast.len(), actions.len() - 2);
            // Every seat still casts exactly once.
            assert_eq!(
                cast.iter().collect::<std::collections::BTreeSet<_>>(),
                seats
                    .iter()
                    .map(|seat| &seat.assignment_id)
                    .collect::<std::collections::BTreeSet<_>>()
            );
            assert_eq!(cast.len(), seats.len());
            orders.insert(cast);
        }
        // Three seats already have six orders; a fixed order would leave exactly one.
        assert!(orders.len() >= 6, "{} cast orders", orders.len());
    }
}
