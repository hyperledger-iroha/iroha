//! The voter roll of a constitutional economic motion: its bounds, the assemblies it can
//! seat, and the clocks of the motion.
//!
//! Core takes the roll once, at the first draw request of the first assembly. Admission,
//! draws, execution and restore all measure against the size of that roll, so they share
//! this module. Nothing here reads live state.

use crate::governance::anonymous_ballot::{
    FrozenBallotPolicyErrorV1, FrozenParliamentAttemptPolicyV1, MAX_SEALED_SEATS_V1,
    RequiredBodyPolicyV1,
};
use crate::governance::types::ParliamentBody;

/// The smallest jury that one absent person cannot stop. A decision needs
/// `max(3, ceil(2S/3))` ballots of `S` seats: all three of three, but three of four.
pub const ROBUST_JURY_SEATS_V1: u16 = 4;

/// The smallest roll. An assembly seats at most a third of it, and that third must hold a
/// Policy Jury and a separate Confirmation Jury of [`ROBUST_JURY_SEATS_V1`] each.
pub const SMALLEST_ROLL_V1: u16 = 3 * 2 * ROBUST_JURY_SEATS_V1;

/// From the opening of the first assembly that passed, the vote of the citizens must close
/// within this time. The next round of the same motion starts no earlier after the last
/// opening of its predecessor.
pub const MOTION_WINDOW_MS_V1: u64 = 90 * 24 * 60 * 60 * 1_000;

/// How long citizens may take their seat in the vote of all citizens.
pub const SEAT_WINDOW_MS_V1: u64 = 7 * 24 * 60 * 60 * 1_000;

/// How long an economic attempt waits for a draw request that anyone could make.
pub const REQUEST_WINDOW_MS_V1: u64 = 7 * 24 * 60 * 60 * 1_000;

/// Why the citizens present cannot carry a constitutional motion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RollErrorV1 {
    /// Fewer citizens than two robust juries need.
    #[error(
        "{citizens} citizens can vote on this motion and at least {SMALLEST_ROLL_V1} are needed: \
         an assembly seats at most a third of them, and that third must hold a jury of \
         {ROBUST_JURY_SEATS_V1} and a separate confirmation jury of {ROBUST_JURY_SEATS_V1}, \
         so that one absent person cannot stop either"
    )]
    TooFew {
        /// Eligible citizens.
        citizens: usize,
    },
    /// More citizens than one anonymous ballot can seat.
    #[error(
        "{citizens} citizens can vote on this motion, and one ballot seats at most \
         {MAX_SEALED_SEATS_V1}"
    )]
    TooMany {
        /// Eligible citizens.
        citizens: usize,
    },
    /// The committed seat target of a jury is below what one absent person cannot stop. The
    /// target is an upper bound, so fitting never raises it.
    #[error(
        "the committed target of {target} seats for {body:?} is below {ROBUST_JURY_SEATS_V1}, \
         so one absent person could stop that jury"
    )]
    JuryTarget {
        /// The jury.
        body: ParliamentBody,
        /// Its committed target.
        target: u16,
    },
    /// The committed limit of bodies per person leaves no room for every public body.
    #[error(
        "the committed limit of {limit} bodies per person cannot fill every public body from \
         {people} people"
    )]
    BodyLimit {
        /// The committed limit.
        limit: u32,
        /// People the bodies are drawn from.
        people: u16,
    },
    /// Too many people of the roll left or were seated already.
    #[error("{present} people of the roll are left for this draw and at least {needed} are needed")]
    TooFewLeft {
        /// People of the roll that this draw may invite.
        present: usize,
        /// The least number it needs.
        needed: u16,
    },
    /// The roll no longer stands for the citizens.
    #[error(
        "{present} of the {eligible} citizens who can vote now are on the roll of this motion, \
         and at least two thirds must be"
    )]
    Unrepresentative {
        /// People of the roll who are eligible now.
        present: usize,
        /// Everyone eligible now, with the same exclusions.
        eligible: usize,
    },
    /// The resulting body sizes are not a valid frozen policy.
    #[error(transparent)]
    Policy(#[from] FrozenBallotPolicyErrorV1),
}

/// The checked size of a voter roll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RollSizeV1(u16);

impl RollSizeV1 {
    /// Accept a roll of [`SMALLEST_ROLL_V1`] to [`MAX_SEALED_SEATS_V1`] citizens.
    ///
    /// # Errors
    /// [`RollErrorV1::TooFew`] or [`RollErrorV1::TooMany`].
    pub fn new(citizens: usize) -> Result<Self, RollErrorV1> {
        let size = u16::try_from(citizens)
            .ok()
            .filter(|size| *size <= MAX_SEALED_SEATS_V1)
            .ok_or(RollErrorV1::TooMany { citizens })?;
        if size < SMALLEST_ROLL_V1 {
            return Err(RollErrorV1::TooFew { citizens });
        }
        Ok(Self(size))
    }

    /// Citizens on the roll.
    #[must_use]
    pub const fn citizens(self) -> u16 {
        self.0
    }

    /// `ceil(2n/3)`: the ballots the vote of the citizens needs, and the part of the roll
    /// that must be left to open it.
    #[must_use]
    pub const fn two_thirds(self) -> u16 {
        self.0 - self.0 / 3
    }

    /// `floor(n/3)`: the most people one assembly may seat, in all its bodies together.
    #[must_use]
    pub const fn assembly_people(self) -> u16 {
        self.0 / 3
    }

    /// Fit the frozen sizes of a first or second assembly to this roll.
    ///
    /// The Policy Jury and the Confirmation Jury together never exceed a third of the roll,
    /// and each keeps at least [`ROBUST_JURY_SEATS_V1`] seats. Every other body is drawn
    /// from the same people, up to the committed limit of bodies per person. Fitting twice
    /// changes nothing, which is what restore checks.
    ///
    /// # Errors
    /// [`RollErrorV1::JuryTarget`] for a committed target below [`ROBUST_JURY_SEATS_V1`],
    /// [`RollErrorV1::BodyLimit`] when the public bodies cannot be filled, or
    /// [`RollErrorV1::Policy`] for a snapshot without both juries.
    pub fn fit_assembly(
        self,
        policy: &mut FrozenParliamentAttemptPolicyV1,
    ) -> Result<(), RollErrorV1> {
        let most = self.assembly_people();
        let confirmation = robust_target(policy, ParliamentBody::ConfirmationJury)?
            .min(ROBUST_JURY_SEATS_V1.max(most / 3));
        let decision = robust_target(policy, ParliamentBody::PolicyJury)?.min(most - confirmation);
        let people = decision + confirmation;
        for (body, seats) in [
            (ParliamentBody::PolicyJury, decision),
            (ParliamentBody::ConfirmationJury, confirmation),
        ] {
            let entry = jury_mut(policy, body)?;
            entry.target_seats = seats;
            entry.alternate_cap = entry.alternate_cap.min(people - seats);
        }
        let places = usize::from(people).saturating_mul(places_per_person(policy));
        fit_bodies(policy, people, places, Some(decision))?;
        policy.validate()?;
        Ok(())
    }

    /// Fit the frozen policy of the vote of all citizens to this roll: every citizen of the
    /// roll has a seat, without alternates, and seven days to take it.
    ///
    /// # Errors
    /// As [`Self::fit_assembly`].
    pub fn fit_assent(
        self,
        policy: &mut FrozenParliamentAttemptPolicyV1,
    ) -> Result<(), RollErrorV1> {
        let vote = jury_mut(policy, ParliamentBody::PolicyJury)?;
        vote.target_seats = self.0;
        vote.alternate_cap = 0;
        policy.lifecycle_policy.invitation_window_ms = SEAT_WINDOW_MS_V1;
        // The vote already gives every invited person one place. Two thirds of the roll are
        // enough to open it, so the public bodies must fit the people of that smaller draw.
        let people = self.two_thirds();
        let places =
            usize::from(people).saturating_mul(places_per_person(policy).saturating_sub(1));
        fit_bodies(policy, people, places, None)?;
        policy.validate()?;
        Ok(())
    }

    /// The most people a fitted assembly seats: its Policy and its Confirmation Jury.
    ///
    /// # Errors
    /// [`RollErrorV1::Policy`] for a snapshot without both juries.
    pub fn seated_people(policy: &FrozenParliamentAttemptPolicyV1) -> Result<u16, RollErrorV1> {
        Ok(jury(policy, ParliamentBody::PolicyJury)?
            .target_seats
            .saturating_add(jury(policy, ParliamentBody::ConfirmationJury)?.target_seats))
    }

    /// Whether `present` people of the roll, among `eligible` citizens now, may open the
    /// vote of all citizens.
    ///
    /// # Errors
    /// [`RollErrorV1::TooFewLeft`] or [`RollErrorV1::Unrepresentative`].
    pub fn check_present(self, present: usize, eligible: usize) -> Result<(), RollErrorV1> {
        let needed = self.two_thirds();
        if present < usize::from(needed) {
            return Err(RollErrorV1::TooFewLeft { present, needed });
        }
        if present > eligible || present.saturating_mul(3) < eligible.saturating_mul(2) {
            return Err(RollErrorV1::Unrepresentative { present, eligible });
        }
        Ok(())
    }
}

fn jury(
    policy: &FrozenParliamentAttemptPolicyV1,
    body: ParliamentBody,
) -> Result<&RequiredBodyPolicyV1, RollErrorV1> {
    policy
        .required_body(body)
        .ok_or_else(|| FrozenBallotPolicyErrorV1::NotBindingBody { body }.into())
}

/// The committed target of a jury, which must leave a decision without any one person.
fn robust_target(
    policy: &FrozenParliamentAttemptPolicyV1,
    body: ParliamentBody,
) -> Result<u16, RollErrorV1> {
    let target = jury(policy, body)?.target_seats;
    if target < ROBUST_JURY_SEATS_V1 {
        return Err(RollErrorV1::JuryTarget { body, target });
    }
    Ok(target)
}

fn jury_mut(
    policy: &mut FrozenParliamentAttemptPolicyV1,
    body: ParliamentBody,
) -> Result<&mut RequiredBodyPolicyV1, RollErrorV1> {
    policy
        .required_bodies
        .iter_mut()
        .find(|entry| entry.body == body)
        .ok_or_else(|| FrozenBallotPolicyErrorV1::NotBindingBody { body }.into())
}

fn places_per_person(policy: &FrozenParliamentAttemptPolicyV1) -> usize {
    usize::try_from(policy.sortition_policy.max_cross_body_assignment_cap).unwrap_or(usize::MAX)
}

const fn is_jury(body: ParliamentBody) -> bool {
    matches!(
        body,
        ParliamentBody::PolicyJury | ParliamentBody::ConfirmationJury
    )
}

/// Give every public body the largest common ceiling, first of seats and then of alternates,
/// at which the invitations of one draw from `people` fit `places`. `decision` is the Policy
/// Jury of the same draw when it takes part in the count. The Confirmation Jury is always
/// drawn alone.
fn fit_bodies(
    policy: &mut FrozenParliamentAttemptPolicyV1,
    people: u16,
    places: usize,
    decision: Option<u16>,
) -> Result<(), RollErrorV1> {
    let limit = policy.sortition_policy.max_cross_body_assignment_cap;
    let decision = usize::from(decision.unwrap_or(0));
    let public = |policy: &FrozenParliamentAttemptPolicyV1| -> Vec<(u16, u16)> {
        policy
            .required_bodies
            .iter()
            .filter(|entry| !is_jury(entry.body))
            .map(|entry| (entry.target_seats, entry.alternate_cap))
            .collect()
    };
    let bodies = public(policy);
    // A public body of three seats needs two endorsements, so one absent person cannot stop
    // it. The committed target may still be smaller.
    let seats = (3..=people)
        .rev()
        .find(|ceiling| {
            let seated: usize = bodies
                .iter()
                .map(|(target, _)| usize::from((*target).min(*ceiling)))
                .sum();
            seated + decision <= places
        })
        .ok_or(RollErrorV1::BodyLimit { limit, people })?;
    let invited = |ceiling: u16| -> usize {
        policy
            .required_bodies
            .iter()
            .filter(|entry| entry.body != ParliamentBody::ConfirmationJury)
            .map(|entry| {
                let jury = is_jury(entry.body);
                if jury && decision == 0 {
                    return 0;
                }
                let target = if jury {
                    entry.target_seats
                } else {
                    entry.target_seats.min(seats)
                };
                usize::from(target)
                    + usize::from(entry.alternate_cap.min(ceiling).min(people - target))
            })
            .sum()
    };
    // Without alternates the invitations are the seats, which already fit.
    let alternates = (0..=people)
        .rev()
        .find(|ceiling| invited(*ceiling) <= places)
        .unwrap_or(0);
    for entry in &mut policy.required_bodies {
        if is_jury(entry.body) {
            if entry.body == ParliamentBody::PolicyJury && decision != 0 {
                entry.alternate_cap = entry.alternate_cap.min(alternates);
            }
            continue;
        }
        entry.target_seats = entry.target_seats.min(seats);
        entry.alternate_cap = entry
            .alternate_cap
            .min(alternates)
            .min(people - entry.target_seats);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
