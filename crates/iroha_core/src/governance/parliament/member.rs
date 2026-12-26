//! What one account holds and may do in a Parliament attempt.
//!
//! The view answers for exactly one account: a caller never learns who else was drawn or seated.
//! Every action it lists passed the same reducer check that executes the transition.

use super::*;
use crate::governance::timed_ovn::TimedOvnLifecycleStateV1;
use iroha_data_model::governance::types::parliament_ballot_participant_hash_v1;

/// A seat of the account in the current instance of one body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParliamentMemberSeatV1 {
    /// Body of the seat.
    pub body: ParliamentBody,
    /// Instance that sealed the roster.
    pub body_instance_id: BodyInstanceId,
    /// Seat of the account.
    pub assignment_id: AssignmentId,
    /// Whether the account recorded its absence.
    pub absent: bool,
    /// Public finding that the account endorsed.
    pub endorsed_result_root: Option<[u8; 32]>,
}

/// An invitation of the account in the latest draw of one body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParliamentMemberInvitationV1 {
    /// Body of the draw.
    pub body: ParliamentBody,
    /// Draw that named the account.
    pub election_attempt_id: BodyElectionAttemptId,
    /// Whether the account was drawn as a replacement for a primary seat.
    pub alternate: bool,
    /// Whether the account accepted, once it answered.
    pub accepted: Option<bool>,
    /// Last height for an answer.
    pub close_height: Option<u64>,
}

/// A transition that the reducer accepts from the account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParliamentMemberActionKindV1 {
    /// Accept or decline an invitation.
    RecordInvitationResponse {
        /// Draw that named the account.
        election_attempt_id: BodyElectionAttemptId,
    },
    /// Give up the seat for this attempt.
    RecordAttemptAbsence {
        /// Instance of the seat.
        body_instance_id: BodyInstanceId,
        /// Seat of the account.
        assignment_id: AssignmentId,
    },
    /// Endorse the body's public finding.
    EndorsePublicFinding {
        /// Instance of the seat.
        body_instance_id: BodyInstanceId,
    },
    /// Register a masking key for a hidden ballot.
    RegisterBallotParticipant {
        /// Ballot to register for.
        ballot_attempt_id: BallotAttemptId,
    },
    /// Leave a hidden ballot before it starts.
    RecordBallotDropout {
        /// Ballot to leave.
        ballot_attempt_id: BallotAttemptId,
    },
}

/// One accepted action, its body and its last height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParliamentMemberActionV1 {
    /// Body that the action concerns.
    pub body: ParliamentBody,
    /// What the account may do.
    pub kind: ParliamentMemberActionKindV1,
    /// Last height at which the action is accepted, when one is set.
    pub deadline_height: Option<u64>,
}

/// The seats, invitations and actions of one account in one attempt.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParliamentMemberViewV1 {
    /// Seats in the current body instances, in pipeline order.
    pub seats: Vec<ParliamentMemberSeatV1>,
    /// Invitations in the latest draws, in pipeline order.
    pub invitations: Vec<ParliamentMemberInvitationV1>,
    /// Accepted actions, in pipeline order.
    pub actions: Vec<ParliamentMemberActionV1>,
}

/// How far the account got in one hidden ballot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BallotStanding {
    /// Registration is open and holds no key of the account.
    Unregistered,
    /// Registration closed with a key of the account, which has not left.
    Registered,
    /// Nothing is left to do before the ballot.
    Settled,
}

/// Read the account's standing from the committed ballot evidence.
///
/// A registration record holds the 32-byte fingerprint of its participant, which binds the
/// account and this ballot, so no other record can contain it.
fn ballot_standing(evidence: &TimedOvnLifecycleStateV1, participant: &[u8; 32]) -> BallotStanding {
    let registered = evidence.registration_records().iter().any(|record| {
        record
            .windows(participant.len())
            .any(|bytes| bytes == participant)
    });
    match evidence {
        TimedOvnLifecycleStateV1::Registered(_) if !registered => BallotStanding::Unregistered,
        TimedOvnLifecycleStateV1::RegistrationClosed(closed)
            if registered && !closed.dropout_participant_hashes().contains(participant) =>
        {
            BallotStanding::Registered
        }
        _ => BallotStanding::Settled,
    }
}

impl ParliamentAttemptStateV1 {
    /// Return whether this attempt retains the citizenship bond of `member`.
    #[must_use]
    pub fn retains_bond_of(&self, member: &AccountId) -> bool {
        matches!(
            self.attempt.status,
            GovernanceAttemptStatusV1::Active | GovernanceAttemptStatusV1::Certified
        ) && self
            .parliament_member_reference_sets_v1()
            .1
            .contains(member)
    }

    /// Return what `member` holds, and what the reducer accepts from it at `height`.
    ///
    /// `ballot_evidence` returns the committed evidence of a hidden ballot.
    pub fn member_view<'evidence>(
        &self,
        member: &AccountId,
        height: u64,
        ballot_evidence: impl Fn(&BallotAttemptId) -> Option<&'evidence TimedOvnLifecycleStateV1>,
    ) -> ParliamentMemberViewV1 {
        let mut view = ParliamentMemberViewV1::default();
        for requirement in &self.required_bodies {
            let body = requirement.body;
            if let Some(election_attempt_id) = self.active_elections.get(&body).copied()
                && let Some(election) = self.elections.get(&election_attempt_id)
            {
                self.push_invitation(
                    &mut view,
                    body,
                    election_attempt_id,
                    election,
                    member,
                    height,
                );
            }
            if let Some(state) = self.sealed_body_for_role(body) {
                self.push_seat(&mut view, state, member, height, &ballot_evidence);
            }
        }
        view
    }

    fn push_invitation(
        &self,
        view: &mut ParliamentMemberViewV1,
        body: ParliamentBody,
        election_attempt_id: BodyElectionAttemptId,
        election: &ParliamentElectionStateV1,
        member: &AccountId,
        height: u64,
    ) {
        let drawn = |assignments: &[ParliamentSeatAssignmentV1]| {
            assignments
                .iter()
                .find(|assignment| &assignment.member == member)
                .map(|assignment| assignment.assignment_id)
        };
        let (assignment_id, alternate) = match (
            drawn(&election.primary_assignments),
            drawn(&election.alternate_assignments),
        ) {
            (Some(id), _) => (id, false),
            (None, Some(id)) => (id, true),
            (None, None) => return,
        };
        let accepted = if election.accepted_assignments.contains(&assignment_id) {
            Some(true)
        } else {
            election
                .declined_assignments
                .contains(&assignment_id)
                .then_some(false)
        };
        view.invitations.push(ParliamentMemberInvitationV1 {
            body,
            election_attempt_id,
            alternate,
            accepted,
            close_height: election.invitation_close_height,
        });
        if self
            .check_invitation_response(self.attempt.id, election_attempt_id, member, height)
            .is_ok()
        {
            view.actions.push(ParliamentMemberActionV1 {
                body,
                kind: ParliamentMemberActionKindV1::RecordInvitationResponse {
                    election_attempt_id,
                },
                deadline_height: election.invitation_close_height,
            });
        }
    }

    fn push_seat<'evidence>(
        &self,
        view: &mut ParliamentMemberViewV1,
        state: &ParliamentBodyStateV1,
        member: &AccountId,
        height: u64,
        ballot_evidence: &impl Fn(&BallotAttemptId) -> Option<&'evidence TimedOvnLifecycleStateV1>,
    ) {
        let Some(assignment_id) = state
            .assignments
            .iter()
            .find(|assignment| &assignment.member == member)
            .map(|assignment| assignment.assignment_id)
        else {
            return;
        };
        let attempt_id = self.attempt.id;
        let body = state.instance.body;
        let body_instance_id = state.instance.id;
        view.seats.push(ParliamentMemberSeatV1 {
            body,
            body_instance_id,
            assignment_id,
            absent: state.excluded_assignments.contains(&assignment_id),
            endorsed_result_root: state
                .public_finding_endorsements
                .get(&assignment_id)
                .copied(),
        });
        let mut push = |kind, deadline_height| {
            view.actions.push(ParliamentMemberActionV1 {
                body,
                kind,
                deadline_height,
            });
        };
        if self
            .check_public_finding_endorsement(attempt_id, body_instance_id, member, height)
            .is_ok()
        {
            push(
                ParliamentMemberActionKindV1::EndorsePublicFinding { body_instance_id },
                state.public_finding_deadline_height,
            );
        }
        if self
            .check_attempt_absence(attempt_id, body_instance_id, assignment_id, member, height)
            .is_ok()
        {
            push(
                ParliamentMemberActionKindV1::RecordAttemptAbsence {
                    body_instance_id,
                    assignment_id,
                },
                state.public_finding_deadline_height,
            );
        }
        let Some(ballot_attempt_id) = self.active_ballots.get(&body_instance_id).copied() else {
            return;
        };
        let (Some(ballot), Some(evidence)) = (
            self.ballots.get(&ballot_attempt_id),
            ballot_evidence(&ballot_attempt_id),
        ) else {
            return;
        };
        let participant = parliament_ballot_participant_hash_v1(ballot_attempt_id, member);
        let standing = ballot_standing(evidence, &participant);
        if standing == BallotStanding::Unregistered
            && self
                .validate_ballot_registration_member(attempt_id, ballot_attempt_id, member, height)
                .is_ok()
        {
            push(
                ParliamentMemberActionKindV1::RegisterBallotParticipant { ballot_attempt_id },
                ballot.registration_close_height.checked_sub(1),
            );
        }
        if standing == BallotStanding::Registered
            && self
                .validate_ballot_dropout_member(attempt_id, ballot_attempt_id, member, height)
                .is_ok()
        {
            push(
                ParliamentMemberActionKindV1::RecordBallotDropout { ballot_attempt_id },
                ballot.survivor_freeze_height.checked_sub(1),
            );
        }
    }
}
