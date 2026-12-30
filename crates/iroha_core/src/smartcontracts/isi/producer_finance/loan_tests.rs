//! Loan boundary cases using the same signed requests and cash accounting as the pilot.

use super::*;

#[test]
fn i18_funded_order_keeps_the_disputed_claim_separate_and_returns_capital_once() {
    use ActionV1::*;
    let mut p = Pilot::new(sample_mandate());
    p.start();
    let [first, second] = [[10; 32], [11; 32]];
    assert_eq!(p.step(1, 29, Release(first)), Err(R::Pending));
    p.step(
        7,
        30,
        Dispute {
            claim: first,
            objection: [44; 32],
        },
    )
    .unwrap();
    // A favorable appeal cannot substitute for independent inspection.
    assert_eq!(p.step(4, 30, Resolve(proof(10, true))), Err(R::Evidence));
    p.prove(10, 30);
    assert_eq!(p.step(1, 31, Release(first)), Err(R::Conflict));
    p.step(9, 40, Inspect(proof(11, true))).unwrap();
    let reconcile = |status, id| Reconcile {
        claim: second,
        status,
        evidence: [id; 32],
    };
    p.step(2, 40, reconcile(FinalityV1::Pending, 52)).unwrap();
    assert_eq!(p.step(1, 40, Release(second)), Err(R::Evidence));
    p.step(2, 41, reconcile(FinalityV1::Covered, 53)).unwrap();
    assert_eq!(
        p.step(1, 41, Release(second)).unwrap(),
        [Cash::Pay(actor(8), 300)]
    );
    assert_eq!(p.step(1, 42, Release(second)), Err(R::Duplicate));
    p.step(4, 42, Resolve(proof(10, true))).unwrap();
    assert_eq!(
        p.step(1, 43, Release(first)).unwrap(),
        [Cash::Pay(actor(8), 500)]
    );
    assert_eq!(p.step(6, 50, PayFee), Err(R::Closed));
    assert_eq!(
        p.step(7, 60, Repay(800)).unwrap(),
        [
            Cash::Lock(800),
            Cash::Pay(actor(11), 800),
            Cash::Pay(actor(11), 200)
        ]
    );
    assert_eq!(
        p.step(6, 61, PayFee).unwrap(),
        [Cash::Lock(40), Cash::Pay(actor(11), 40)]
    );
    assert_eq!(p.step(6, 62, PayFee), Err(R::Closed));
    let t = p.b.totals;
    assert_eq!(
        (
            t.returned, t.fees, t.issued, t.retired, t.at_risk, t.custody
        ),
        (800, 40, 0, 0, 0, 0)
    );
    assert_eq!(p.loan.stage, StageV1::Closed);
    p.b.totals.returned -= 1;
    assert_eq!(account_cash(&mut p.b, &[]), Err(R::Evidence));
}

#[test]
fn i17_missed_start_returns_partial_deposits_and_all_unused_funds_once() {
    use ActionV1::*;
    let mut p = Pilot::new(sample_mandate());
    p.select();
    p.step(1, 20, Reserve).unwrap();
    p.step(7, 21, Deposit).unwrap();
    assert_eq!(p.step(1, 50, Expire), Err(R::Pending));
    assert_eq!(
        p.step(1, 51, Expire).unwrap(),
        [
            Cash::Pay(actor(11), 800),
            Cash::Pay(actor(7), 200),
            Cash::Pay(actor(11), 200)
        ]
    );
    assert_eq!(p.step(1, 52, Expire), Err(R::Closed));
    assert_eq!(p.loan.stage, StageV1::Closed);
    assert_eq!(p.b.totals, TotalsV1::default());
}

#[test]
fn disputed_guidance_blocks_new_reservations_and_expiry_frees_the_unused_slot() {
    let m = productive();
    let mut p = Pilot::new(m.clone());
    let mut vintage = observation(&m);
    assert_eq!(p.b.observe(vintage, 10), Err(R::Stale));
    vintage.version += 1;
    vintage.disputed = true;
    p.b.observe(vintage, 10).unwrap();
    let before = p.b.clone();
    assert_eq!(p.b.reserve(&m, &p.loan.c, 200, 10), Err(R::Conflict));
    assert_eq!(p.b, before);
    vintage.version += 1;
    vintage.disputed = false;
    p.b.observe(vintage, 10).unwrap();
    p.select();
    p.step(1, 20, ActionV1::Reserve).unwrap();
    p.step(1, 51, ActionV1::Expire).unwrap();
    assert_eq!(p.b.totals.reserved_issue, 0);
    let mut next = order(&m);
    next.order = [97; 32];
    next.quote_until = 55;
    for claim in &mut next.schedule {
        claim.earliest = 60;
        claim.deadline = 80;
    }
    p.b.reserve(&m, &next, 200, 56).unwrap();
}

#[test]
fn handoff_checks_the_certificate_and_never_changes_the_manager_by_amendment() {
    let m = sample_mandate();
    let mut replay = journal::Replay::new(&m, 9).unwrap();
    let (next, mut auth) = change(&m, EconomicActionV1::Transfer, 90);
    auth.action = EconomicActionV1::Amend;
    auth.certificate = [0; 32];
    assert_eq!(replay.advance(&next, &auth), Err(R::Unauthorized));
    auth.certificate = [66; 32];
    assert_eq!(replay.advance(&next, &auth), Err(R::Conflict));
    auth.action = EconomicActionV1::Transfer;
    assert_eq!(replay.advance(&next, &auth), Err(R::Unauthorized));
    assert_eq!(replay.book.terms, m);
    let (stopped, stop) = change(&m, EconomicActionV1::Terminate, 90);
    replay.advance(&stopped, &stop).unwrap();
    assert!(!replay.book.admits(91));
}

#[test]
fn nonloan_powers_cannot_fund_an_order() {
    for funding in [FundingV1::Purchase, FundingV1::Stabilization] {
        let mut m = sample_mandate();
        m.funding = funding;
        let c = order(&m);
        assert_eq!(Book::new(&m), Err(R::Unauthorized));
        assert_eq!(
            Loan::open(c.clone(), &m, &c.producer, 10),
            Err(R::Unauthorized)
        );
    }
}
