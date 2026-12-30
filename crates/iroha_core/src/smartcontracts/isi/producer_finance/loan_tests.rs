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
fn i17_review_cutoff_refunds_unstarted_orders_before_the_first_draw_deadline() {
    use ActionV1::*;
    for mut m in [sample_mandate(), productive()] {
        m.review = 24;
        let mut p = Pilot::new(m);
        p.select();
        p.step(1, 20, Reserve).unwrap();
        p.step(7, 21, Deposit).unwrap();
        assert_eq!(p.step(8, 24, Expire), Err(R::Pending));
        let mut on_time = p.clone();
        on_time.step(6, 24, Deposit).unwrap();
        on_time.step(1, 24, Start).unwrap();
        assert_eq!(on_time.step(8, 25, Expire), Err(R::Pending));

        let before = p.clone();
        assert_eq!(p.step(6, 25, Deposit), Err(R::Closed));
        assert_eq!(p.step(1, 25, Start), Err(R::Closed));
        assert_eq!(p, before);
        let mut refund = Vec::new();
        if p.original.funding == FundingV1::Subscribed {
            refund.push(Cash::Pay(actor(11), 800));
        }
        refund.extend([Cash::Pay(actor(7), 200), Cash::Pay(actor(11), 200)]);
        assert_eq!(p.step(8, 25, Expire).unwrap(), refund);
        assert_eq!(p.b.totals, TotalsV1::default());
        assert_eq!(p.b.pending_fees, 0);
        assert_eq!(p.step(8, 26, Expire), Err(R::Closed));
    }
}

#[test]
fn i17_resume_cannot_reopen_the_original_start_window() {
    use ActionV1::*;
    let mut p = Pilot::new(sample_mandate());
    p.select();
    p.step(1, 20, Reserve).unwrap();
    let (paused, pause) = change(&p.original, EconomicActionV1::Suspend, 21);
    p.b.successor(&pause, &paused).unwrap();
    let mut stopped = p.clone();
    let refund = [Cash::Pay(actor(11), 800), Cash::Pay(actor(11), 200)];
    assert_eq!(stopped.step(8, 21, Expire).unwrap(), refund);
    let (resumed, resume) = change(&paused, EconomicActionV1::Resume, 22);
    p.b.successor(&resume, &resumed).unwrap();
    assert!(p.b.admits(22));
    assert_eq!(p.step(1, 22, Start), Err(R::Closed));
    assert_eq!(p.step(8, 22, Expire).unwrap(), refund);
    assert_eq!(p.b.totals, TotalsV1::default());
}

#[test]
fn i13_amendment_stops_new_pledges_only_on_unstarted_orders() {
    use ActionV1::*;
    use guidance::SettlementChangeV1::{Cancel, Consent, Finalize};

    // Without upfront payment the same order may start before the FX pledges.
    let mut p = Pilot::new(sample_mandate());
    let mut c = dock_order().loan.c;
    c.own = 0;
    c.deposits.clear();
    p.loan = Loan::open(c, &p.original, &actor(6), 10).unwrap();
    p.select();
    p.step(1, 20, Reserve).unwrap();
    let (next, amend) = change(&p.original, EconomicActionV1::Amend, 24);
    let mut empty = p.clone();
    empty.b.successor(&amend, &next).unwrap();
    assert_eq!(empty.step(7, 24, outside(40, Consent)), Err(R::Closed));
    empty.step(8, 24, Expire).unwrap();
    assert_eq!(empty.b.totals, TotalsV1::default());

    p.step(7, 22, outside(40, Consent)).unwrap();
    p.step(3, 22, outside(41, Consent)).unwrap();
    p.step(2, 22, outside(42, pledge(70, 60, 6400))).unwrap();
    let mut working = p.clone();
    working.step(1, 23, Start).unwrap();
    let extra = outside(43, pledge(72, 60, 600));
    p.b.successor(&amend, &next).unwrap();
    let before = p.clone();
    assert_eq!(p.step(2, 24, extra.clone()), Err(R::Closed));
    assert_eq!(p.step(8, 24, Expire), Err(R::Pending));
    assert_eq!(p, before);
    p.step(2, 51, outside(44, Cancel)).unwrap();
    p.step(8, 51, Expire).unwrap();
    assert_eq!(p.loan.outside_titles().collect::<Vec<_>>(), vec![[70; 32]]);
    assert_eq!(p.b.totals, TotalsV1::default());

    working.b.successor(&amend, &next).unwrap();
    working.step(2, 24, extra).unwrap();
    working
        .step(2, 24, outside(44, pledge(74, 61, 12000)))
        .unwrap();
    working.step(2, 24, outside(45, Finalize)).unwrap();
    working.prove(10, 30);
    assert_eq!(
        working.step(1, 30, Release([10; 32])).unwrap(),
        [Cash::Pay(actor(8), 500)]
    );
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
