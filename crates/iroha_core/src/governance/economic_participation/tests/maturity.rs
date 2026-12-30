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
    let first = s.apply(&account(10), 749, Act::ReturnSubscription).unwrap();
    assert_eq!(
        first.transfer,
        Some(transfer(&account(7), &account(10), 5_000))
    );
    let mut s = restart(&s);
    // The member is no longer sponsored and did not substitute a personal
    // bond. A new, independently backed appointment starts after maturity.
    let member = account(20);
    assert!(!s.eligible_for_service(&member, 750));
    s.refresh_holds(750, |who| who == &member);
    let second = s.apply(&account(11), 750, Act::ReturnSubscription).unwrap();
    assert_eq!(
        second.transfer,
        Some(transfer(&account(7), &account(11), 5_000))
    );
    assert_eq!(restart(&s).escrow_balance(), Ok(0));
}
