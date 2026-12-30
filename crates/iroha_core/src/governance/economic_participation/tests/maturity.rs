//! A later parliamentary duty must not renew an expired pool.

use super::*;

fn drawn_pool() -> CivicStateV1 {
    let mut s = CivicStateV1::new(rules()).unwrap();
    for actor in [10, 11, 20] {
        accredit(&mut s, authorization(actor));
    }
    for donor in [10, 11] {
        s.apply(&account(donor), 2, Act::Subscribe(5_000)).unwrap();
    }
    s.apply(&account(20), 3, Act::ApplyForBacking).unwrap();
    s.draw(&network(), 19, [4; 32], 19).unwrap();
    s.apply(&account(10), 19, Act::RecordDraw).unwrap();
    assert!(s.backed(&account(20)));
    restart(&s)
}

#[test]
fn later_duty_cannot_relock_the_second_donor_after_maturity() {
    let mut s = drawn_pool();
    s.refresh_holds(749, |_| false);
    let first = s
        .apply(&account(10), 749, Act::ReturnSubscription(account(10)))
        .unwrap();
    assert_eq!(
        first.transfer,
        Some(transfer(&account(7), &account(10), 5_000))
    );
    let mut s = restart(&s);
    // The member is no longer sponsored and did not substitute a personal
    // bond. A new, independently backed appointment starts after maturity.
    let member = account(20);
    assert!(!s.eligible_for_service(&member, 750));
    let mut replay = s.clone();
    let mut forged = CivicObservationV1 {
        holds: Some(s.hold_mask().unwrap()),
        ..Default::default()
    };
    forged.holds.as_mut().unwrap()[0] |= 1;
    assert_eq!(
        replay.replay_verified(&network(), 750, &forged),
        Err(Error::Evidence)
    );
    assert_eq!(replay, s);
    s.refresh_holds(750, |who| who == &member);
    let second = s
        .apply(&account(11), 750, Act::ReturnSubscription(account(11)))
        .unwrap();
    assert_eq!(
        second.transfer,
        Some(transfer(&account(7), &account(11), 5_000))
    );
    assert_eq!(restart(&s).escrow_balance(), Ok(0));
}

#[test]
fn later_personal_obligation_delays_only_the_personal_refund() {
    let member = account(20);
    let mut s = drawn_pool();
    s.refresh_holds(749, |_| false);
    s.apply(&member, 749, Act::SubstitutePersonalBond).unwrap();
    let mut replay = restart(&s);
    s.refresh_holds(751, |who| who == &member);
    let observation = CivicObservationV1 {
        holds: Some(s.hold_mask().unwrap()),
        ..Default::default()
    };
    replay
        .replay_verified(&network(), 751, &observation)
        .unwrap();
    assert_eq!(s, replay);
    refuse(
        &mut s,
        &account(90),
        751,
        Act::ReleasePersonalBond(member.clone()),
        Error::Pending,
    );
    s.apply(&account(90), 751, Act::ReturnSubscription(account(10)))
        .unwrap();
    let mut s = restart(&s);
    s.refresh_holds(752, |_| false);
    let release = s
        .apply(&account(90), 752, Act::ReleasePersonalBond(member.clone()))
        .unwrap();
    assert_eq!(
        release.transfer,
        Some(transfer(&account(7), &member, 10_000))
    );
    s.refresh_holds(753, |who| who == &member);
    s.apply(&account(90), 753, Act::ReturnSubscription(account(11)))
        .unwrap();
    assert_eq!(restart(&s).escrow_balance(), Ok(0));
}

fn header(now: u64) -> BlockHeader {
    BlockHeader::new(
        std::num::NonZeroU64::new(now).unwrap(),
        None,
        None,
        1_000,
        0,
    )
}

#[test]
fn missing_maturity_observation_preserves_ambiguous_holds_until_proven_released() {
    use crate::state::{CitizenshipRecord, ParliamentMemberReferenceCountsV1};
    use iroha_primitives::numeric::Quantity;

    let state = pulse_state();
    let mut block = state.block(header(755));
    let mut tx = block.transaction();
    let member = account(20);
    tx.world.parliament_member_reference_counts.insert(
        member.clone(),
        ParliamentMemberReferenceCountsV1 {
            reference_attempt_count: 1,
            bond_retaining_attempt_count: 1,
        },
    );
    let original = drawn_pool();
    for (height, amount, held) in [
        (748, 10_000_u64, true),
        (749, 10_000, true),
        (750, 0, true),
        (756, 10_000, true),
        (750, 10_000, false),
    ] {
        tx.world.citizens.insert(
            member.clone(),
            CitizenshipRecord::new(member.clone(), Quantity::from(amount), height),
        );
        let mut s = original.clone();
        let mut replay = original.clone();
        let observation = s.sync_pulse(&tx).unwrap();
        replay
            .replay_verified(&network(), 755, &observation)
            .unwrap();
        assert_eq!(s, replay);
        let action = Act::ReturnSubscription(account(10));
        if held {
            refuse(&mut s, &account(90), 755, action, Error::Pending);
        } else {
            s.apply(&account(90), 755, action).unwrap();
            assert_eq!(restart(&s).escrow_balance(), Ok(5_000));
        }
    }
}

#[test]
fn anonymous_hold_is_dated_by_its_candidate_snapshot_even_without_a_maturity_action() {
    use crate::governance::parliament_anonymous::AnonymousParliamentAttemptStateV1;

    let attempt: AnonymousParliamentAttemptStateV1 = norito::decode_from_bytes(include_bytes!(
        "../../../../../../fixtures/governance/anonymous_ballot_http_v1/attempt.nrt"
    ))
    .unwrap();
    let id = attempt.attempt().id;
    let (registered, member) = attempt
        .generations()
        .iter()
        .find_map(|g| {
            g.candidates()
                .iter()
                .find(|m| attempt.retains_citizenship_bond(m))
                .map(|member| (g.request_height(), member.clone()))
        })
        .unwrap();
    let now = registered + 1;
    let state = pulse_state();
    let mut block = state.block(header(now));
    let mut tx = block.transaction();
    crate::state::parliament_anonymous_tables::store_attempt(&mut tx.world, id, attempt);
    let other = account(51);
    for (cutoff, retained) in [
        (registered - 1, false),
        (registered, true),
        (u64::MAX, true),
    ] {
        let mut available = BTreeMap::from([(&member, cutoff), (&other, u64::MAX)]);
        backing::exclude_references(&tx.world, &mut available, now);
        assert_eq!(available.contains_key(&member), !retained);
        assert!(available.contains_key(&other));
    }
    tx.world.parliament_anonymous_attempts.remove(id);
    let mut available = BTreeMap::from([(&member, registered - 1), (&other, u64::MAX)]);
    backing::exclude_references(&tx.world, &mut available, now);
    assert!(available.is_empty());
}
