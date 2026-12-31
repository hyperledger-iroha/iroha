//! Sizes and limits of constitutional rolls, checked at every admitted size.

use norito::{json, json::Value};

use super::*;
use crate::governance::{
    anonymous_ballot::{ParliamentBallotParametersV1, ParliamentLifecycleParametersV1},
    types::PARLIAMENT_BODIES_V1,
};

/// Public bodies of the economic pipeline.
const PUBLIC_BODIES: u16 = 8;
/// The smallest public body that one absent person cannot stop.
const SMALLEST_BODY: u16 = 3;

/// The committed defaults, with another limit of bodies per person.
fn general(bodies_per_person: u32) -> FrozenParliamentAttemptPolicyV1 {
    let mut parameters = ParliamentLifecycleParametersV1::default();
    parameters.sortition.max_cross_body_assignment_cap = bodies_per_person;
    FrozenParliamentAttemptPolicyV1::freeze_v1(
        &PARLIAMENT_BODIES_V1,
        &parameters,
        Some(&ParliamentBallotParametersV1::default()),
        1_000,
        3_600,
    )
    .unwrap()
}

fn seats(policy: &FrozenParliamentAttemptPolicyV1, body: ParliamentBody) -> u16 {
    policy.required_body(body).unwrap().target_seats
}

/// Invitations of one draw of `bodies` from `people`, or `None` when one body alone needs
/// more people than there are.
fn invitations(
    policy: &FrozenParliamentAttemptPolicyV1,
    people: u16,
    include: impl Fn(ParliamentBody) -> bool,
) -> Option<u32> {
    let mut total = 0;
    for entry in policy.required_bodies.iter().filter(|e| include(e.body)) {
        let invited = entry.target_seats + entry.alternate_cap;
        if invited > people {
            return None;
        }
        total += u32::from(invited);
    }
    Some(total)
}

/// One absent person leaves enough ballots for a decision.
fn survives_one_absence(jury: u16) -> bool {
    let needed = (2 * jury).div_ceil(3).max(3);
    needed < jury
}

#[test]
fn an_assembly_seats_a_third_and_one_absent_person_stops_neither_jury() {
    for limit in 1..=10 {
        for citizens in SMALLEST_ROLL_V1..=MAX_SEALED_SEATS_V1 {
            let roll = RollSizeV1::new(usize::from(citizens)).unwrap();
            let mut policy = general(limit);
            let smallest = |people: u16| {
                let confirmation = (people / 3).max(ROBUST_JURY_SEATS_V1);
                u32::from(PUBLIC_BODIES * SMALLEST_BODY + (people - confirmation))
            };
            let third = citizens / 3;
            if smallest(third) > limit * u32::from(third) {
                assert_eq!(
                    roll.fit_assembly(&mut policy),
                    Err(RollErrorV1::BodyLimit {
                        limit,
                        people: third
                    })
                );
                continue;
            }
            roll.fit_assembly(&mut policy).unwrap();
            let people = RollSizeV1::seated_people(&policy).unwrap();
            assert!(people <= citizens / 3, "{citizens}: {people}");
            for body in [ParliamentBody::PolicyJury, ParliamentBody::ConfirmationJury] {
                assert!(
                    survives_one_absence(seats(&policy, body)),
                    "{citizens} {body:?}"
                );
            }
            // The initial draw and a later confirmation both have an allocation.
            let initial = invitations(&policy, people, |body| {
                body != ParliamentBody::ConfirmationJury
            })
            .unwrap();
            assert!(
                initial <= limit * u32::from(people),
                "{citizens} limit {limit}"
            );
            invitations(&policy, people, |body| {
                body == ParliamentBody::ConfirmationJury
            })
            .unwrap();
            // The second assembly still finds enough people after the first one.
            assert!(citizens - people >= roll.two_thirds());
            let fitted = policy.clone();
            roll.fit_assembly(&mut policy).unwrap();
            assert_eq!(policy, fitted, "{citizens} limit {limit}");
        }
    }
}

#[test]
fn a_jury_of_three_would_stop_on_one_absence() {
    assert!(!survives_one_absence(3));
    assert!(survives_one_absence(ROBUST_JURY_SEATS_V1));
    assert_eq!(SMALLEST_ROLL_V1, 24);
    let error = RollSizeV1::new(23).unwrap_err();
    assert_eq!(error, RollErrorV1::TooFew { citizens: 23 });
    assert_eq!(
        error.to_string(),
        "23 citizens can vote on this motion and at least 24 are needed: an assembly seats at \
         most a third of them, and that third must hold a jury of 4 and a separate confirmation \
         jury of 4, so that one absent person cannot stop either"
    );
    assert_eq!(
        RollSizeV1::new(1_001),
        Err(RollErrorV1::TooMany { citizens: 1_001 })
    );
    assert_eq!(
        RollSizeV1::new(usize::MAX),
        Err(RollErrorV1::TooMany {
            citizens: usize::MAX
        })
    );
}

#[test]
fn the_vote_of_all_citizens_seats_the_whole_roll_for_seven_days() {
    for limit in 1..=10 {
        for citizens in SMALLEST_ROLL_V1..=MAX_SEALED_SEATS_V1 {
            let roll = RollSizeV1::new(usize::from(citizens)).unwrap();
            let mut policy = general(limit);
            let people = roll.two_thirds();
            if u32::from(PUBLIC_BODIES * SMALLEST_BODY) > (limit - 1) * u32::from(people) {
                assert_eq!(
                    roll.fit_assent(&mut policy),
                    Err(RollErrorV1::BodyLimit { limit, people })
                );
                continue;
            }
            roll.fit_assent(&mut policy).unwrap();
            let vote = policy.required_body(ParliamentBody::PolicyJury).unwrap();
            assert_eq!((vote.target_seats, vote.alternate_cap), (citizens, 0));
            assert_eq!(policy.lifecycle_policy.invitation_window_ms, 604_800_000);
            // Two thirds of the roll can open the vote, and the draw still has room.
            for people in [roll.two_thirds(), citizens] {
                let public = invitations(&policy, people, |body| !is_jury(body)).unwrap();
                assert!(public + u32::from(people) <= limit * u32::from(people));
            }
            let fitted = policy.clone();
            roll.fit_assent(&mut policy).unwrap();
            assert_eq!(policy, fitted, "{citizens} limit {limit}");
        }
    }
}

#[test]
fn small_general_targets_stay_and_a_jury_of_three_is_refused() {
    let mut policy = general(10);
    for entry in &mut policy.required_bodies {
        entry.target_seats = if is_jury(entry.body) { 4 } else { 3 };
        entry.alternate_cap = 0;
    }
    let small = policy.clone();
    let roll = RollSizeV1::new(1_000).unwrap();
    roll.fit_assembly(&mut policy).unwrap();
    assert_eq!(policy, small);
    // The committed target is an upper bound. Fitting does not raise it to four.
    for body in [ParliamentBody::ConfirmationJury, ParliamentBody::PolicyJury] {
        let mut policy = small.clone();
        jury_mut(&mut policy, body).unwrap().target_seats = 3;
        let error = roll.fit_assembly(&mut policy).unwrap_err();
        assert_eq!(error, RollErrorV1::JuryTarget { body, target: 3 });
        assert!(
            error
                .to_string()
                .contains("one absent person could stop that jury")
        );
    }
    policy
        .required_bodies
        .retain(|entry| entry.body != ParliamentBody::ConfirmationJury);
    assert!(matches!(
        RollSizeV1::new(1_000).unwrap().fit_assembly(&mut policy),
        Err(RollErrorV1::Policy(_))
    ));
}

#[test]
fn c5_shared_roll_examples() {
    let cases: Value = json::from_str(include_str!(
        "../../../../../../fixtures/governance/parliament_decision_examples_v1.json"
    ))
    .unwrap();
    let count = |row: &Value, key: &str| usize::try_from(row[key].as_u64().unwrap()).unwrap();
    let rolls = cases["C5"]["rolls"].as_array().unwrap();
    assert_eq!(rolls.len(), 9);
    for row in rolls {
        let citizens = count(row, "citizens");
        let actual = match RollSizeV1::new(citizens) {
            Err(RollErrorV1::TooFew { .. }) => json!({"roll": "TooFew"}),
            Err(RollErrorV1::TooMany { .. }) => json!({"roll": "TooMany"}),
            Err(error) => panic!("{error}"),
            Ok(roll) => {
                let mut policy = general(10);
                roll.fit_assembly(&mut policy).unwrap();
                json!({
                    "roll": "Ok",
                    "people": (roll.assembly_people()),
                    "policy": (seats(&policy, ParliamentBody::PolicyJury)),
                    "confirmation": (seats(&policy, ParliamentBody::ConfirmationJury)),
                    "vote_quorum": (roll.two_thirds()),
                })
            }
        };
        assert_eq!(actual, row["expect"], "{citizens}");
    }
    let present = cases["C5"]["present"].as_array().unwrap();
    assert_eq!(present.len(), 6);
    for row in present {
        let result = RollSizeV1::new(count(row, "citizens"))
            .unwrap()
            .check_present(count(row, "present"), count(row, "eligible"));
        let actual = match result {
            Ok(()) => "Ok",
            Err(RollErrorV1::TooFewLeft { .. }) => "TooFewLeft",
            Err(RollErrorV1::Unrepresentative { .. }) => "Unrepresentative",
            Err(error) => panic!("{error}"),
        };
        assert_eq!(Some(actual), row["expect"].as_str(), "{row:?}");
    }
}
