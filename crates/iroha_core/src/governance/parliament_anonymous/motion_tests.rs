//! Whole constitutional motions: what one account can and cannot do to them, the sizes of
//! their juries, and the end of each.

use std::collections::BTreeSet;

use iroha_data_model::governance::{
    anonymous_ballot::BallotOutcomeV1,
    economics::{
        MandateV1,
        authority::{EconomicActionV1, EconomicStageV1 as Stage},
        roll::{MOTION_WINDOW_MS_V1, REQUEST_WINDOW_MS_V1, SEAT_WINDOW_MS_V1, SMALLEST_ROLL_V1},
        sample_mandate,
    },
    types::{GovernanceAttemptId, GovernanceAttemptStatusV1, ParliamentBody},
};
use mv::storage::StorageReadOnly;

use super::{
    AnonymousAttemptRejectionV1, AnonymousBallotDecisionV1 as Decision, AnonymousLifecycleItemV1,
    economic::AnonymousRequestLapseV1,
    test_driver::{Driver, citizens},
};
use crate::state::WorldReadOnly;

mod owed;
mod town;
use town::{DAY_MS, Town, at, person, seated};

const JURY: ParliamentBody = ParliamentBody::PolicyJury;
const CONFIRMATION: ParliamentBody = ParliamentBody::ConfirmationJury;

fn refusal<T: core::fmt::Debug>(result: Result<T, String>) -> String {
    result.expect_err("the step is refused")
}

/// Everyone who may ever be drawn for `id`, over all of its draws.
fn candidates(
    town: &Town,
    id: GovernanceAttemptId,
) -> BTreeSet<iroha_data_model::account::AccountId> {
    town.attempt(id)
        .generations()
        .iter()
        .flat_map(|generation| generation.candidates().iter().cloned())
        .collect()
}

/// The narrowest yes of `seats` ballots.
fn narrow(seats: u32) -> (u32, u32, u32) {
    let abstain = u32::from(seats % 2 == 0);
    let no = (seats - abstain) / 2;
    (seats - abstain - no, no, abstain)
}

#[test]
fn a_grant_and_a_termination_pass_while_citizens_join_leave_and_stay_away() {
    let mut town = Town::new(33);
    let everyone = citizens(33);
    let grant = town.grant();
    town.officers_accept(&grant);
    town.restart();

    // First assembly. A newcomer arrives during its review, and a citizen leaves.
    let first = town
        .open(&at(&grant, Stage::FirstAssembly), 0)
        .expect("open");
    // Opening and the start of review are separate blocks. Only a registration
    // below the actual review start height can join this roll.
    assert_eq!(
        town.drive(first, |driver| driver.block(1_000)),
        vec![super::AnonymousLifecycleItemV1::StartQualification]
    );
    let newcomer = person(0x90);
    town.join(&newcomer);
    town.leave(&everyone[0]).expect("nothing holds this bond");
    assert_eq!(
        town.drive(first, Driver::step),
        vec![super::AnonymousLifecycleItemV1::EndQualification]
    );
    town.request(first).expect("the first draw");
    town.restart();
    assert_eq!(
        candidates(&town, first),
        everyone[1..].iter().cloned().collect()
    );
    // One invited person ignores every invitation, and one juror casts no ballot.
    town.seat(first, 1);
    town.deliberate(first);
    let yes = town.seats(first, JURY) - 1;
    assert_eq!(town.count(first, JURY, (yes, 0, 0)), Decision::Certified);
    town.restart();
    town.enact(first).expect("the first assembly approves");
    town.restart();

    // Second assembly. Another citizen leaves and comes back between the stages.
    let sat_first = seated(&town.attempt(first));
    let returning = everyone[1..]
        .iter()
        .find(|account| !sat_first.contains(account))
        .expect("someone was not drawn")
        .clone();
    town.leave(&returning).expect("nothing holds this bond");
    let second = town
        .open(&at(&grant, Stage::SecondAssembly(first)), 0)
        .expect("open");
    town.join(&returning);
    town.prepare(second, 1);
    town.restart();
    let invited = candidates(&town, second);
    assert!(
        invited.is_disjoint(&sat_first),
        "nobody sits in both assemblies"
    );
    assert!(!invited.contains(&newcomer) && invited.contains(&returning));
    let yes = town.seats(second, JURY);
    assert_eq!(town.count(second, JURY, (yes, 0, 0)), Decision::Certified);
    town.enact(second).expect("the second assembly approves");
    town.restart();

    // The vote of all citizens. Five people on the roll stay away and three more cast no
    // ballot, so 24 of 32 vote. Two thirds of 32 are 22.
    let vote = town
        .open(&at(&grant, Stage::CitizenAssent(second)), 0)
        .expect("open");
    town.prepare(vote, 5);
    town.restart();
    assert_eq!(town.seats(vote, JURY), 27);
    assert_eq!(town.count(vote, JURY, (20, 3, 1)), Decision::Certified);
    let head = |town: &Town| {
        let view = town.state.view();
        crate::smartcontracts::isi::producer_finance::authorization(
            view.world(),
            town.terms().id().expect("the mandate"),
        )
        .expect("a readable record")
    };
    assert!(
        head(&town).is_none(),
        "nothing takes effect before the third vote"
    );
    town.enact(vote).expect("the citizens approve");
    assert_eq!(head(&town).expect("the grant").attempt, vote);
    // The authorization is valid at the enactment height but not one block earlier.
    assert!(
        crate::smartcontracts::isi::producer_finance::validate_restore(
            town.state.view().world(),
            &super::test_driver::network(),
            town.height - 1,
            Some(town.now_ms),
        )
        .is_err()
    );
    town.restart();

    // The termination names nobody new, so no officer can hold it up by not signing.
    let end = town.termination();
    let mut stage = Stage::FirstAssembly;
    let mut last = vote;
    let stages: [fn(GovernanceAttemptId) -> Stage; 3] =
        [Stage::SecondAssembly, Stage::CitizenAssent, |_| {
            Stage::Ordinary
        }];
    for next in stages {
        last = town.carry(&at(&end, stage), 1, 1);
        town.restart();
        stage = next(last);
    }
    let ended: MandateV1 = norito::decode_canonical(&end.mandate).expect("the mandate");
    let view = town.state.view();
    let record = crate::smartcontracts::isi::producer_finance::authorization(
        view.world(),
        ended.id().expect("the mandate"),
    )
    .expect("a readable record")
    .expect("the termination");
    assert_eq!(
        (record.action, record.attempt),
        (EconomicActionV1::Terminate, last)
    );
}

/// Method 1 and 3: registering or leaving before or between the stages.
#[test]
fn one_account_that_registers_or_leaves_between_stages_blocks_nothing() {
    let mut town = Town::new(30);
    let everyone = citizens(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    // The register changes after everybody signed the motion.
    town.join(&person(0x91));
    town.leave(&everyone[3]).expect("leave");
    let first = town.carry(&at(&grant, Stage::FirstAssembly), 0, 0);
    let roll = candidates(&town, first);
    assert_eq!(roll.len(), 30, "one left and one joined in time");
    assert!(roll.contains(&person(0x91)) && !roll.contains(&everyone[3]));
    // It changes again before each later stage, and the roll does not.
    town.join(&person(0x92));
    let second = town.carry(&at(&grant, Stage::SecondAssembly(first)), 0, 0);
    town.join(&person(0x93));
    town.leave(&person(0x91)).expect("leave");
    let vote = town.carry(&at(&grant, Stage::CitizenAssent(second)), 0, 0);
    for id in [second, vote] {
        assert!(candidates(&town, id).is_subset(&roll));
        assert!(!candidates(&town, id).contains(&person(0x92)));
    }
    assert_eq!(town.seats(vote, JURY), 29);
    town.restart();
}

/// Method 2: registering or leaving while an assembly sits. A narrow result still finds a
/// Confirmation Jury, and a new draw still finds people.
#[test]
fn one_account_that_registers_or_leaves_during_an_assembly_blocks_nothing() {
    let mut town = Town::new(100);
    let grant = town.grant();
    town.officers_accept(&grant);
    let first = town
        .open(&at(&grant, Stage::FirstAssembly), 0)
        .expect("open");
    town.prepare(first, 0);
    town.join(&person(0x94));
    let sitting = seated(&town.attempt(first));
    let bystander = citizens(100)
        .into_iter()
        .find(|account| !sitting.contains(account))
        .expect("someone was not drawn");
    town.leave(&bystander).expect("nothing holds this bond");
    let juror = sitting.first().expect("a seated person").clone();
    assert!(refusal(town.leave(&juror)).contains("holds this bond"));
    let ballots = narrow(town.seats(first, JURY));
    assert_eq!(
        town.count(first, JURY, ballots),
        Decision::ConfirmationRequired
    );
    let confirmation = town
        .attempt(first)
        .generations()
        .last()
        .expect("a draw")
        .candidates()
        .to_vec();
    assert!(!confirmation.contains(&person(0x94)) && !confirmation.contains(&bystander));
    town.restart();
    town.confirm(first);
    let yes = town.seats(first, CONFIRMATION) - 1;
    assert_eq!(
        town.count(first, CONFIRMATION, (yes, 0, 0)),
        Decision::Certified
    );
    town.enact(first).expect("the first assembly approves");
    town.restart();
}

/// Method 4: ignoring a seat in the vote of all citizens. The vote needs two thirds of the
/// roll, and not more.
#[test]
fn the_vote_of_all_citizens_needs_two_thirds_of_the_roll_and_not_everyone() {
    let mut town = Town::new(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let second = town.carry_assemblies(&grant);
    let assent = at(&grant, Stage::CitizenAssent(second));

    // Ten of the 30 stay away. With 19 ballots the vote passes and has no effect.
    let vote = town.open(&assent, 0).expect("open");
    town.prepare(vote, 10);
    assert_eq!(town.seats(vote, JURY), 20);
    assert_eq!(town.count(vote, JURY, (19, 0, 0)), Decision::Certified);
    let reason = refusal(town.enact(vote));
    assert!(
        reason.contains("19 citizens voted, and two thirds of the roll are 20"),
        "{reason}"
    );
    town.restart();
    // Too few ballots are no answer, so the vote may be repeated.
    let vote = town.open(&assent, 1).expect("a repeated vote");
    town.prepare(vote, 10);
    assert_eq!(town.count(vote, JURY, (11, 9, 0)), Decision::Certified);
    town.enact(vote)
        .expect("20 of 30 voted and most of them agreed");
    town.restart();
}

/// Method 5: the voter number 1,001. After the review began it changes nothing.
#[test]
fn the_voter_number_1001_cannot_stop_a_motion_that_is_under_way() {
    let mut town = Town::new(1_000);
    let grant = town.grant();
    town.officers_accept(&grant);
    let first = town
        .open(&at(&grant, Stage::FirstAssembly), 0)
        .expect("open");
    town.drive(first, Driver::qualify);
    town.join(&person(0x95));
    town.request(first).expect("the first draw");
    assert_eq!(candidates(&town, first).len(), 1_000);
    town.restart();
    // A new motion has too many voters for one ballot. This limit is stated, not solved.
    let mut other = town.grant();
    other.proposer = person(0x96);
    town.join(&other.proposer.clone());
    let terms = town.terms();
    let other = Town::motion(&other.proposer, EconomicActionV1::Grant, &terms, None);
    town.officers_accept(&other);
    let reason = refusal(town.open(&at(&other, Stage::FirstAssembly), 0));
    assert!(
        reason.contains("1002 citizens can vote on this motion, and one ballot seats at most 1000"),
        "{reason}"
    );
}

/// Method 6: junk motions. Only a citizen opens one, one at a time, and the last slot is for
/// the later stages.
#[test]
fn junk_motions_cannot_take_the_slot_of_a_motion_that_is_under_way() {
    let mut town = Town::with_slots(30, 3);
    let grant = town.grant();
    town.officers_accept(&grant);
    let first = town.carry(&at(&grant, Stage::FirstAssembly), 0, 0);

    let terms = town.terms();
    let mut junk = Vec::new();
    for tag in [0xa0_u8, 0xa1, 0xa2, 0xa3] {
        let motion = Town::motion(&person(tag), EconomicActionV1::Grant, &terms, None);
        town.officers_accept(&motion);
        junk.push(at(&motion, Stage::FirstAssembly));
    }
    let reason = refusal(town.open(&junk[0], 0));
    assert!(
        reason.contains("only a citizen with the required bond"),
        "{reason}"
    );
    for tag in [0xa0_u8, 0xa1, 0xa2] {
        town.join(&person(tag));
    }
    let idle = town.open(&junk[0], 0).expect("a first junk motion");
    // The same person cannot open a second one, whatever it says.
    let mut again = junk[0].clone();
    again.motion.findings.rules = [0x77; 32];
    town.officers_accept(&again.motion);
    let reason = refusal(town.open(&again, 0));
    assert!(
        reason.contains("already has an open economic motion"),
        "{reason}"
    );
    town.open(&junk[1], 0).expect("a second junk motion");
    let reason = refusal(town.open(&junk[2], 0));
    assert!(
        reason.contains("the last slot is kept for the later stages"),
        "{reason}"
    );

    // The motion under way takes the last slot and completes.
    let second = town.carry(&at(&grant, Stage::SecondAssembly(first)), 0, 0);
    town.restart();

    // The junk ends by itself, seven days after nobody asked for its draw.
    town.drive(idle, |driver| {
        driver.qualify();
        let reviewed = driver.now_ms;
        assert_eq!(
            driver.step(),
            vec![AnonymousLifecycleItemV1::LapseRequest {
                body: ParliamentBody::RulesCommittee
            }]
        );
        assert_eq!(driver.now_ms, reviewed + REQUEST_WINDOW_MS_V1);
    });
    assert!(matches!(
        town.attempt(idle).rejection(),
        Some(AnonymousAttemptRejectionV1::RequestLapsed(_))
    ));
    town.restart();
    town.open(&junk[2], 0).expect("the slot is free again");
    town.carry(&at(&grant, Stage::CitizenAssent(second)), 0, 0);
    town.restart();
}

#[test]
fn a_draw_request_after_seven_days_comes_too_late() {
    let mut town = Town::new(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let first = town
        .open(&at(&grant, Stage::FirstAssembly), 0)
        .expect("open");
    town.drive(first, Driver::qualify);
    let reviewed = town
        .attempt(first)
        .qualification()
        .ended()
        .expect("reviewed")
        .timestamp_ms;
    town.wait(reviewed + REQUEST_WINDOW_MS_V1 - town.now_ms - 2_000);
    // One second before the deadline the request counts.
    assert!(town.may_request(first));
    assert_eq!(town.now_ms, reviewed + REQUEST_WINDOW_MS_V1 - 1_000);
    // The block that ends the attempt is late, and the request is refused all the same.
    let reason = refusal(town.request(first));
    assert!(reason.contains("the time to request the draw"), "{reason}");
    assert!(town.attempt(first).generations().is_empty());
    town.drive(first, |driver| {
        driver.block(1_000);
    });
    assert_eq!(
        town.attempt(first).attempt().status,
        GovernanceAttemptStatusV1::Rejected
    );
    town.restart();
    // A restart refuses an earlier end, and one for a draw that the attempt did not wait for.
    let changes: [fn(&mut AnonymousRequestLapseV1); 2] = [
        |lapse| lapse.at.timestamp_ms -= 1_001,
        |lapse| lapse.body = JURY,
    ];
    for change in changes {
        assert!(
            town.restart_with(first, |attempt| attempt.lapse_for_test(change))
                .is_err()
        );
    }
    // Nobody decided anything, so the same motion may be tried again.
    town.open(&at(&grant, Stage::FirstAssembly), 1)
        .expect("a repeated assembly");
    town.restart();
}

/// The table of the accepted rule: both assemblies with a Confirmation Jury each, and then
/// the vote of all citizens, at every size.
fn carries_at(citizens_on_roll: u32, jury: u32, confirmation: u32) {
    let mut town = Town::new(citizens_on_roll);
    let grant = town.grant();
    town.officers_accept(&grant);
    let opened = town.now_ms;
    let mut stage = Stage::FirstAssembly;
    let mut sat = BTreeSet::new();
    let stages: [fn(GovernanceAttemptId) -> Stage; 2] =
        [Stage::SecondAssembly, Stage::CitizenAssent];
    for next in stages {
        let id = town.open(&at(&grant, stage), 0).expect("open");
        town.prepare(id, 1);
        assert_eq!(town.seats(id, JURY), jury);
        let policy = town.attempt(id).policy().clone();
        assert_eq!(
            policy
                .required_body(CONFIRMATION)
                .map(|body| u32::from(body.target_seats)),
            Some(confirmation)
        );
        // Below 21 ballots no result is narrow.
        if jury > 21 {
            assert_eq!(
                town.count(id, JURY, narrow(jury)),
                Decision::ConfirmationRequired
            );
            town.confirm(id);
            assert_eq!(town.seats(id, CONFIRMATION), confirmation);
            assert_eq!(
                town.count(id, CONFIRMATION, (confirmation - 1, 0, 0)),
                Decision::Certified
            );
        } else {
            assert_eq!(town.count(id, JURY, (jury - 1, 0, 0)), Decision::Certified);
        }
        town.enact(id).expect("the assembly approves");
        let people = seated(&town.attempt(id));
        assert!(people.len() <= usize::try_from(citizens_on_roll / 3).expect("small"));
        assert!(sat.is_disjoint(&people), "nobody sits in both assemblies");
        sat.extend(people);
        stage = next(id);
    }
    let third = usize::try_from(citizens_on_roll / 3).expect("small");
    let vote = town.carry(&at(&grant, stage), third, 0);
    assert_eq!(
        town.seats(vote, JURY),
        citizens_on_roll - citizens_on_roll / 3
    );
    assert!(town.now_ms - opened < MOTION_WINDOW_MS_V1);
    town.restart();
}

#[test]
fn juries_fit_24_citizens() {
    carries_at(24, 4, 4);
}

#[test]
fn juries_fit_30_citizens() {
    carries_at(30, 6, 4);
}

#[test]
fn juries_fit_100_citizens() {
    carries_at(100, 22, 11);
}

#[test]
fn juries_fit_300_citizens() {
    carries_at(300, 67, 33);
}

#[test]
fn juries_fit_500_citizens() {
    carries_at(500, 111, 55);
}

#[test]
fn juries_fit_1000_citizens() {
    carries_at(1_000, 222, 111);
}

#[test]
fn a_roll_on_which_one_absent_person_decides_is_refused_with_the_reason() {
    let mut town = Town::new(u32::from(SMALLEST_ROLL_V1) - 1);
    let grant = town.grant();
    town.officers_accept(&grant);
    let first = at(&grant, Stage::FirstAssembly);
    let reason = refusal(town.open(&first, 0));
    assert!(
        reason.contains("23 citizens can vote on this motion and at least 24 are needed"),
        "{reason}"
    );
    // With one more citizen it opens. If somebody leaves during the review, the draw is
    // refused for the same reason.
    town.join(&person(0x97));
    let id = town.open(&first, 0).expect("open");
    town.leave(&person(0x97)).expect("leave");
    town.drive(id, Driver::qualify);
    let reason = refusal(town.request(id));
    assert!(
        reason.contains("23 citizens can vote on this motion"),
        "{reason}"
    );
    assert!(town.attempt(id).generations().is_empty());
    town.restart();
}

#[test]
fn a_no_ends_the_motion_and_the_next_round_waits_90_days() {
    let mut town = Town::new(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let first = at(&grant, Stage::FirstAssembly);
    let id = town.open(&first, 0).expect("open");
    let opened = town.attempt(id).qualification().created_at_ms();
    town.prepare(id, 0);
    assert_eq!(
        town.count(id, JURY, (2, 4, 0)),
        Decision::Rejected(BallotOutcomeV1::Rejected)
    );
    let reason = refusal(town.open(&first, 1));
    assert!(reason.contains("this vote was decided"), "{reason}");
    town.restart();

    // The same text returns as the next round, with new acceptances, after 90 days.
    let mut round = grant.clone();
    round.constitution.as_mut().expect("three votes").round = 1;
    town.officers_accept(&round);
    let next = at(&round, Stage::FirstAssembly);
    assert!(refusal(town.open(&next, 0)).contains("Pending"));
    town.wait(opened + MOTION_WINDOW_MS_V1 - town.now_ms - 2_000);
    assert!(refusal(town.open(&next, 0)).contains("Pending"));
    town.open(&next, 0).expect("90 days after the opening");
    town.restart();
    // A round cannot be skipped.
    let mut skipped = grant.clone();
    skipped.constitution.as_mut().expect("three votes").round = 3;
    town.officers_accept(&skipped);
    assert!(refusal(town.open(&at(&skipped, Stage::FirstAssembly), 0)).contains("Evidence"));
}

#[test]
fn the_next_round_counts_from_the_last_vote_that_opened() {
    let mut town = Town::new(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let second = town.carry_assemblies(&grant);
    town.wait(40 * DAY_MS);
    let assent = at(&grant, Stage::CitizenAssent(second));
    let vote = town.open(&assent, 0).expect("open");
    let opened = town.attempt(vote).qualification().created_at_ms();
    town.prepare(vote, 0);
    assert_eq!(
        town.count(vote, JURY, (12, 18, 0)),
        Decision::Rejected(BallotOutcomeV1::Rejected)
    );
    let mut round = grant.clone();
    round.constitution.as_mut().expect("three votes").round = 1;
    town.officers_accept(&round);
    let next = at(&round, Stage::FirstAssembly);
    town.wait(opened + MOTION_WINDOW_MS_V1 - town.now_ms - 2_000);
    assert!(refusal(town.open(&next, 0)).contains("Pending"));
    town.open(&next, 0)
        .expect("90 days after the last vote opened");
    town.restart();
}

#[test]
fn an_assembly_without_enough_ballots_may_be_repeated_until_the_next_round_begins() {
    let mut town = Town::new(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let first = at(&grant, Stage::FirstAssembly);
    let id = town.open(&first, 0).expect("open");
    town.prepare(id, 0);
    assert_eq!(
        town.count(id, JURY, (3, 0, 0)),
        Decision::Rejected(BallotOutcomeV1::NoQuorum)
    );
    town.restart();
    let id = town.open(&first, 1).expect("repeat");
    let opened = town.attempt(id).qualification().created_at_ms();
    town.prepare(id, 0);
    assert_eq!(
        town.count(id, JURY, (3, 0, 0)),
        Decision::Rejected(BallotOutcomeV1::NoQuorum)
    );
    town.wait(opened + MOTION_WINDOW_MS_V1 - town.now_ms);
    // Both the repeated vote and the next round could be open otherwise.
    assert!(refusal(town.open(&first, 2)).contains("Expired"));
    let mut round = grant.clone();
    round.constitution.as_mut().expect("three votes").round = 1;
    town.officers_accept(&round);
    town.open(&at(&round, Stage::FirstAssembly), 0)
        .expect("the next round");
    town.restart();
}

/// The roll belongs to the motion. A repeated assembly does not take another one.
#[test]
fn a_repeated_assembly_keeps_the_roll_of_the_first_draw() {
    let mut town = Town::new(30);
    let everyone = citizens(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let first = at(&grant, Stage::FirstAssembly);
    // Nobody asked for the draw of the first attempt, so it leaves no roll behind.
    let id = town.open(&first, 0).expect("open");
    town.drive(id, |driver| {
        driver.qualify();
        driver.step();
    });
    assert!(town.attempt(id).generations().is_empty());
    town.join(&person(0x9a));
    let id = town.open(&first, 1).expect("repeat");
    town.prepare(id, 0);
    let roll = candidates(&town, id);
    assert_eq!(roll.len(), 31);
    assert_eq!(
        town.count(id, JURY, (3, 0, 0)),
        Decision::Rejected(BallotOutcomeV1::NoQuorum)
    );

    // One citizen registers and one leaves before the next attempt opens.
    town.join(&person(0x9b));
    town.leave(&everyone[0]).expect("nothing holds this bond");
    let id = town.open(&first, 2).expect("repeat");
    town.restart();
    town.prepare(id, 0);
    let invited = candidates(&town, id);
    assert!(invited.is_subset(&roll));
    assert_eq!(invited.len(), 30);
    town.restart();
    let yes = town.seats(id, JURY);
    assert_eq!(town.count(id, JURY, (yes, 0, 0)), Decision::Certified);
    town.enact(id).expect("the first assembly approves");

    // The later stages use the same roll. Its size is 31, so 21 citizens must vote.
    let second = town.carry(&at(&grant, Stage::SecondAssembly(id)), 0, 0);
    assert!(candidates(&town, second).is_subset(&roll));
    let vote = town
        .open(&at(&grant, Stage::CitizenAssent(second)), 0)
        .expect("open");
    town.prepare(vote, 0);
    assert_eq!(candidates(&town, vote), invited);
    assert_eq!(town.count(vote, JURY, (20, 0, 0)), Decision::Certified);
    let reason = refusal(town.enact(vote));
    assert!(
        reason.contains("20 citizens voted, and two thirds of the roll are 21"),
        "{reason}"
    );
    town.restart();
}

#[test]
fn a_no_and_a_narrow_yes_of_all_citizens_are_final() {
    for ballots in [(12, 18, 0), narrow(30)] {
        let mut town = Town::new(30);
        let grant = town.grant();
        town.officers_accept(&grant);
        let second = town.carry_assemblies(&grant);
        let assent = at(&grant, Stage::CitizenAssent(second));
        let vote = town.open(&assent, 0).expect("open");
        town.prepare(vote, 0);
        // All citizens were asked. Check the pool itself, since excluding the
        // seated voters later could hide a second, unauthorized invitation.
        let confirmation = crate::governance::economic_authority::confirmation_voters(
            town.state.view().world(),
            &vote,
            citizens(30),
        )
        .expect("the vote is still open");
        assert!(confirmation.is_empty());
        let decision = town.count(vote, JURY, ballots);
        assert!(
            matches!(
                decision,
                Decision::Rejected(BallotOutcomeV1::Rejected)
                    | Decision::ConfirmationCapacityUnavailable
            ),
            "{decision:?}"
        );
        town.restart();
        let reason = refusal(town.open(&assent, 1));
        assert!(reason.contains("this vote was decided"), "{reason}");
    }
}

#[test]
fn the_vote_of_all_citizens_closes_within_90_days() {
    let mut town = Town::new(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let first = town.carry(&at(&grant, Stage::FirstAssembly), 0, 0);
    let end = town.attempt(first).qualification().created_at_ms() + MOTION_WINDOW_MS_V1;
    let second = town.carry(&at(&grant, Stage::SecondAssembly(first)), 0, 0);
    let assent = at(&grant, Stage::CitizenAssent(second));

    // Opened on the last day, it cannot close in time.
    town.wait(end - town.now_ms - DAY_MS);
    let vote = town.open(&assent, 0).expect("open");
    town.prepare(vote, 0);
    assert_eq!(town.count(vote, JURY, (30, 0, 0)), Decision::Certified);
    assert!(town.now_ms > end);
    assert!(refusal(town.enact(vote)).contains("Expired"));
    town.restart();
    assert!(refusal(town.open(&assent, 1)).contains("Expired"));
}

#[test]
fn citizens_have_seven_days_to_take_their_seat_in_the_vote() {
    let mut town = Town::new(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let second = town.carry_assemblies(&grant);
    let vote = town
        .open(&at(&grant, Stage::CitizenAssent(second)), 0)
        .expect("open");
    assert_eq!(
        town.attempt(vote)
            .policy()
            .lifecycle_policy
            .invitation_window_ms,
        SEAT_WINDOW_MS_V1
    );
    town.drive(vote, Driver::qualify);
    town.request(vote).expect("the draw");
    town.drive(vote, |driver| {
        driver.advance_to_slot();
        let drawn = driver.now_ms;
        let closes = driver.state.lifecycle_items().expect("items")[0].due_ms;
        assert_eq!(closes, drawn + SEAT_WINDOW_MS_V1);
    });
}

#[test]
fn a_roll_that_no_longer_stands_for_the_citizens_cannot_open_their_vote() {
    let mut town = Town::new(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let second = town.carry_assemblies(&grant);
    let vote = town
        .open(&at(&grant, Stage::CitizenAssent(second)), 0)
        .expect("open");
    town.drive(vote, Driver::qualify);
    // 30 of 46 are less than two thirds. 30 of 45 are enough.
    for tag in 0x40..0x50_u8 {
        town.join(&person(tag));
    }
    let reason = refusal(town.request(vote));
    assert!(
        reason.contains("30 of the 46 citizens who can vote now are on the roll"),
        "{reason}"
    );
    town.leave(&person(0x40)).expect("leave");
    town.request(vote).expect("two thirds are on the roll");
    town.restart();
    assert_eq!(candidates(&town, vote).len(), 30);
    // The count is kept with the draw, and a restart repeats the check on it.
    let reason = refusal(town.restart_with(vote, |attempt| attempt.count_for_test(Some(46))));
    assert!(reason.contains("30 of the 46 citizens"), "{reason}");
    assert!(
        town.restart_with(vote, |attempt| attempt.count_for_test(None))
            .is_err()
    );
}

#[test]
fn fewer_than_two_thirds_of_the_roll_cannot_open_the_vote() {
    let mut town = Town::new(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let second = town.carry_assemblies(&grant);
    let vote = town
        .open(&at(&grant, Stage::CitizenAssent(second)), 0)
        .expect("open");
    town.drive(vote, Driver::qualify);
    for account in &citizens(30)[..11] {
        town.leave(account).expect("nothing holds these bonds");
    }
    let reason = refusal(town.request(vote));
    assert!(
        reason.contains("19 people of the roll are left for this draw and at least 20 are needed"),
        "{reason}"
    );
    town.restart();
}

#[test]
fn nobody_becomes_an_officer_without_signing_for_this_exact_motion() {
    let mut town = Town::new(30);
    let grant = town.grant();
    let first = at(&grant, Stage::FirstAssembly);
    let officers: Vec<_> = sample_mandate().roles().into_iter().cloned().collect();

    let reason = refusal(town.open(&first, 0));
    for officer in &officers {
        assert!(reason.contains(&officer.to_string()), "{reason}");
    }
    for officer in &officers[1..] {
        town.accept(&grant, officer).expect("accept");
    }
    let reason = refusal(town.open(&first, 0));
    assert!(reason.contains(&officers[0].to_string()), "{reason}");
    assert!(!reason.contains(&officers[1].to_string()), "{reason}");
    // Only a named person can sign, once, and only for this text.
    assert!(refusal(town.accept(&grant, &citizens(30)[0])).contains("Unauthorized"));
    assert!(refusal(town.accept(&grant, &town.proposer.clone())).contains("Unauthorized"));
    assert!(refusal(town.accept(&grant, &officers[1])).contains("Duplicate"));
    let mut other = grant.clone();
    other.findings.rules = [0x78; 32];
    town.accept(&other, &officers[0])
        .expect("accept another motion");
    assert!(refusal(town.open(&first, 0)).contains(&officers[0].to_string()));
    town.accept(&grant, &officers[0]).expect("accept");
    town.restart();
    town.open(&first, 0).expect("everyone signed");
    town.restart();
}

#[test]
fn a_restart_refuses_records_that_the_live_rules_refuse() {
    let mut town = Town::new(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let first = town.carry(&at(&grant, Stage::FirstAssembly), 0, 0);
    let second = town
        .open(&at(&grant, Stage::SecondAssembly(first)), 0)
        .expect("open");
    town.drive(second, Driver::qualify);
    let qualified = town.attempt(second);
    town.request(second).expect("the draw");
    let requested = (town.height, town.now_ms);
    let pool = candidates(&town, second);
    assert_eq!(town.restore(), Ok(()));

    // An acceptance disappears, or was signed only after the motion opened.
    let name = {
        let view = town.state.view();
        view.world()
            .economic_records()
            .iter()
            .map(|(name, _)| name.clone())
            .find(|name| name.starts_with("accept/"))
            .expect("an acceptance")
    };
    let kept = {
        let view = town.state.view();
        view.world()
            .economic_records()
            .get(&name)
            .cloned()
            .expect("the record")
    };
    town.transact(|tx| {
        tx.world.economic_records.remove(name.clone());
        Ok(())
    })
    .expect("remove");
    assert!(refusal(town.restore()).contains("have not signed their acceptance"));
    let mut late: crate::smartcontracts::isi::producer_finance::office::OfficeAcceptanceV1 =
        norito::decode_canonical(&kept).expect("the record");
    late.timestamp_ms = town.now_ms;
    town.transact(|tx| {
        let row = norito::encode_canonical(&late).expect("encode");
        tx.world.economic_records.insert(name.clone(), row);
        Ok(())
    })
    .expect("replace");
    assert!(refusal(town.restore()).contains("have not signed their acceptance"));
    town.transact(|tx| {
        tx.world.economic_records.insert(name, kept);
        Ok(())
    })
    .expect("put back");
    assert_eq!(town.restore(), Ok(()));

    // The first assembly never passed.
    let passed = town.attempt(first);
    let open = passed.unsettled_for_test();
    town.transact(|tx| {
        tx.world
            .parliament_anonymous_attempts
            .insert(first, open.clone());
        Ok(())
    })
    .expect("replace");
    assert!(town.restore().is_err());
    // Somebody outside the roll was invited, or somebody from the first assembly.
    for stranger in [
        person(0x98),
        seated(&passed).first().expect("seated").clone(),
    ] {
        // Rebuild the request, including the count, candidate root and request
        // ID. A stale root would fail generic sortition validation before the
        // economic restore check could examine who is on this second roll.
        let mut invited = pool.clone();
        assert!(invited.insert(stranger));
        let mut changed = qualified.clone();
        let network = super::test_driver::network();
        changed
            .register_initial_sortition(
                second,
                &network,
                requested.0,
                requested.1,
                invited.into_iter().collect(),
            )
            .expect("well-formed request");
        changed
            .validate(&network)
            .expect("coherent draw commitments");
        town.transact(|tx| {
            tx.world
                .parliament_anonymous_attempts
                .insert(first, passed.clone());
            tx.world
                .parliament_anonymous_attempts
                .insert(second, changed);
            Ok(())
        })
        .expect("replace");
        let reason = refusal(town.restore());
        assert!(reason.contains("Conflict"), "{reason}");
    }
}

/// An account that no longer exists cannot take an office. One person who signed could
/// otherwise cancel three votes by deleting their account before the effect.
#[test]
fn a_nominee_who_signed_keeps_their_account_until_the_motion_is_over() {
    let mut town = Town::new(30);
    let grant = town.grant();
    let first = at(&grant, Stage::FirstAssembly);
    let auditor = sample_mandate().auditor;
    town.officers_accept(&grant);
    town.leave(&auditor).expect("nothing holds this bond");

    // Before the motion opens a signature holds nothing, and the motion cannot open without
    // the account.
    town.delete(&auditor).expect("no motion is open");
    let reason = refusal(town.open(&first, 0));
    assert!(
        reason.contains("names accounts that do not exist"),
        "{reason}"
    );
    assert!(reason.contains(&auditor.to_string()), "{reason}");
    town.create(&auditor).expect("register again");

    let id = town.open(&first, 0).expect("open");
    let refused = |town: &mut Town| {
        let reason = refusal(town.delete(&auditor));
        assert!(reason.contains("economic obligation"), "{reason}");
    };
    refused(&mut town);
    town.prepare(id, 0);
    let yes = town.seats(id, JURY);
    assert_eq!(town.count(id, JURY, (yes, 0, 0)), Decision::Certified);
    refused(&mut town);
    town.enact(id).expect("the first assembly approves");
    // No attempt is open between two votes.
    refused(&mut town);
    town.restart();
    refused(&mut town);

    // The second assembly never opens. The account is free 90 days after the last opening.
    let end = town.attempt(id).qualification().created_at_ms() + MOTION_WINDOW_MS_V1;
    town.wait(end - town.now_ms - 2_000);
    refused(&mut town);
    town.delete(&auditor).expect("the motion is over");
    town.restart();
}

/// Under a new account ID an excluded person could vote on the motion.
#[test]
fn everyone_a_motion_excludes_keeps_their_account_while_a_vote_is_open() {
    let mut town = Town::new(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let second = town.carry_assemblies(&grant);
    town.carry(&at(&grant, Stage::CitizenAssent(second)), 0, 0);
    town.wait(MOTION_WINDOW_MS_V1);
    let manager = sample_mandate().manager;
    town.leave(&manager).expect("nothing holds this bond");

    // An officer signs nothing for the end of the mandate, and is excluded all the same.
    let end = at(&town.termination(), Stage::FirstAssembly);
    let id = town.open(&end, 0).expect("open");
    let reason = refusal(town.delete(&manager));
    assert!(reason.contains("economic obligation"), "{reason}");
    town.drive(id, |driver| {
        driver.qualify();
        driver.step();
    });
    assert!(town.attempt(id).is_terminal());
    town.delete(&manager).expect("no vote is open");
    town.restart();
}

#[test]
fn a_restart_refuses_a_changed_hold_on_the_account_of_a_nominee() {
    let mut town = Town::new(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let first = town
        .open(&at(&grant, Stage::FirstAssembly), 0)
        .expect("open");
    let until = town.attempt(first).qualification().created_at_ms() + MOTION_WINDOW_MS_V1;
    let kept: Vec<_> = {
        let view = town.state.view();
        view.world()
            .economic_records()
            .iter()
            .filter(|(name, _)| name.starts_with("nominee/"))
            .map(|(name, row)| (name.clone(), row.clone()))
            .collect()
    };
    assert_eq!(kept.len(), sample_mandate().roles().len());
    let (name, row) = kept[0].clone();
    assert_eq!(
        norito::decode_canonical::<u64>(&row).expect("a time"),
        until
    );
    let mut write = |name: String, row: Option<Vec<u8>>| {
        town.transact(|tx| {
            match row {
                Some(row) => tx.world.economic_records.insert(name, row),
                None => tx.world.economic_records.remove(name),
            };
            Ok(())
        })
        .expect("change the record");
        town.restore()
    };
    let time = |at: u64| Some(norito::encode_canonical(&at).expect("encode"));
    for changed in [None, time(until - 1), time(until + 1)] {
        assert!(write(name.clone(), changed).is_err());
    }
    assert_eq!(write(name, Some(row)), Ok(()));
    let nobody = format!("nominee/{}", "ab".repeat(32));
    assert!(write(nobody.clone(), time(until)).is_err());
    assert_eq!(write(nobody, None), Ok(()));
}

/// With three jurors one absent person stops the count, so an assembly draws its jury again.
/// The new draw stays within the third of the roll that the assembly may seat.
#[test]
fn an_assembly_does_not_vote_with_three_jurors_and_draws_its_jury_again() {
    let mut town = Town::new(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let first = town
        .open(&at(&grant, Stage::FirstAssembly), 0)
        .expect("open");
    town.drive(first, Driver::qualify);
    town.request(first).expect("the first draw");
    let roll = candidates(&town, first);
    town.seat_only(first, 3);
    assert!(
        town.attempt(first).body(JURY).is_none(),
        "three jurors are too few"
    );
    town.restart();
    town.conclude(first);
    let before = seated(&town.attempt(first));

    // A newcomer is not on the roll of this draw either.
    town.join(&person(0x9c));
    town.request_again(first).expect("another draw");
    town.restart();
    let mut late = town.attempt(first);
    assert_eq!(late.validate_restored_assembly_order(), Ok(()));
    late.close_late_for_test();
    assert!(late.validate_restored_assembly_order().is_err());
    town.seat_again(first);
    let people = seated(&town.attempt(first));
    assert!(
        before.is_subset(&people) && people.len() <= 10,
        "{}",
        people.len()
    );
    assert!(candidates(&town, first).is_subset(&roll));
    let jury = town.seats(first, JURY);
    assert!(jury >= 4);
    town.drive(first, |driver| driver.deliberate(JURY));
    // One of them stays away.
    assert_eq!(
        town.count(first, JURY, (jury - 1, 0, 0)),
        Decision::Certified
    );
    town.enact(first).expect("the first assembly approves");
    town.restart();
}

#[test]
fn a_network_with_one_slot_can_still_decide_a_motion() {
    let mut town = Town::with_slots(24, 1);
    let grant = town.grant();
    town.officers_accept(&grant);
    let second = town.carry_assemblies(&grant);
    town.carry(&at(&grant, Stage::CitizenAssent(second)), 0, 0);
    town.restart();
}

#[test]
fn a_restart_refuses_two_open_motions_of_one_proposer() {
    let mut town = Town::new(30);
    let grant = town.grant();
    let mut other = grant.clone();
    other.findings.rules = [0x79; 32];
    town.officers_accept(&grant);
    town.officers_accept(&other);
    let first = town
        .open(&at(&grant, Stage::FirstAssembly), 0)
        .expect("open");
    let hidden = town.forget(first);
    town.open(&at(&other, Stage::FirstAssembly), 0)
        .expect("the first one is hidden");
    assert_eq!(town.restore(), Ok(()));
    town.recall(hidden);
    let reason = refusal(town.restore());
    assert!(
        reason.contains("its proposer has another open motion"),
        "{reason}"
    );
}

/// Who still counts against the third of the roll is known only when every body has closed.
#[test]
fn an_assembly_draws_again_only_when_all_invitations_are_closed() {
    let mut town = Town::new(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let first = town
        .open(&at(&grant, Stage::FirstAssembly), 0)
        .expect("open");
    town.drive(first, Driver::qualify);
    town.request(first).expect("the first draw");
    town.close_the_jury_alone(first);
    let reason = refusal(town.request_again(first));
    assert!(
        reason.contains("an election of this assembly is still open"),
        "{reason}"
    );
    town.drive(first, |driver| {
        driver.block(1_000);
    });
    town.request_again(first).expect("every election closed");
    town.restart();
}

#[test]
fn a_second_assembly_needs_as_many_people_of_the_roll_as_it_seats() {
    let mut town = Town::new(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let first = town.carry(&at(&grant, Stage::FirstAssembly), 0, 0);
    let sat = seated(&town.attempt(first));
    let second = town
        .open(&at(&grant, Stage::SecondAssembly(first)), 0)
        .expect("open");
    town.drive(second, Driver::qualify);
    let left: Vec<_> = citizens(30)
        .into_iter()
        .filter(|account| !sat.contains(account))
        .collect();
    for account in &left[9..] {
        town.leave(account).expect("nothing holds these bonds");
    }
    let reason = refusal(town.request(second));
    assert!(
        reason.contains("9 people of the roll are left for this draw and at least 10 are needed"),
        "{reason}"
    );
    town.restart();
}
