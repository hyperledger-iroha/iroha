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
            Cash::Refund(actor(11), 200)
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
            Cash::Refund(actor(11), 800),
            Cash::Refund(actor(7), 200),
            Cash::Refund(actor(11), 200)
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
            refund.push(Cash::Refund(actor(11), 800));
        }
        refund.extend([Cash::Refund(actor(7), 200), Cash::Refund(actor(11), 200)]);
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
    let refund = [Cash::Refund(actor(11), 800), Cash::Refund(actor(11), 200)];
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
    use guidance::SettlementChangeV1::{Cancel, Finalize};

    // Without upfront payment the same order may start before the FX pledges.
    let mut p = Pilot::new(sample_mandate());
    let mut c = dock_order().loan.c;
    let consent = c.schedule[0].settlement.unwrap().consent().unwrap();
    c.own = 0;
    c.deposits.clear();
    p.loan = Loan::open(c, &p.original, &actor(6), 10).unwrap();
    p.select();
    p.step(1, 20, Reserve).unwrap();
    let (next, amend) = change(&p.original, EconomicActionV1::Amend, 24);
    let mut empty = p.clone();
    empty.b.successor(&amend, &next).unwrap();
    assert_eq!(empty.step(7, 24, outside(40, consent)), Err(R::Closed));
    empty.step(8, 24, Expire).unwrap();
    assert_eq!(empty.b.totals, TotalsV1::default());

    p.step(7, 22, outside(40, consent)).unwrap();
    p.step(3, 22, outside(41, consent)).unwrap();
    p.step(26, 22, outside(46, consent)).unwrap();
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
    next.order = filed(&m, 97);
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

#[test]
fn i17_an_unanswered_objection_cannot_hold_unused_funds_or_hide_the_loss() {
    use ActionV1::*;
    let mut p = Pilot::new(sample_mandate());
    p.start();
    let [first, second] = [[10; 32], [11; 32]];
    p.prove(10, 30);
    p.step(1, 30, Release(first)).unwrap();
    p.step(
        6,
        40,
        Dispute {
            claim: second,
            objection: [44; 32],
        },
    )
    .unwrap();
    // The reviewer keeps the claim through its last release height.
    assert_eq!(p.step(55, 80, Expire), Err(R::Pending));
    let mut answered = p.clone();
    answered.step(4, 80, Resolve(proof(11, false))).unwrap();
    assert_eq!(
        p.step(55, 81, Expire).unwrap(),
        [Cash::Refund(actor(11), 300)]
    );
    // Silence costs exactly what a refusal costs.
    assert_eq!(
        answered.step(55, 81, Expire).unwrap(),
        [Cash::Refund(actor(11), 300)]
    );
    assert_eq!(p.b.totals, answered.b.totals);
    let status = p.loan.status(p.original.facility, 81).unwrap();
    assert_eq!(
        (status.stage, status.contested_claims),
        (StageV1::Current, 0)
    );
    assert_eq!(p.step(4, 82, Resolve(proof(11, true))), Err(R::Closed));
    assert_eq!(p.step(1, 82, Release(second)), Err(R::Closed));
    // The released 500 now reaches the ordinary loss procedure.
    p.step(1, 151, Workout([1; 32])).unwrap();
    p.step(
        3,
        152,
        WriteOff(RecoveryV1 {
            outstanding: 500,
            protected: 200,
            valuation: [2; 32],
        }),
    )
    .unwrap();
    let t = p.b.totals;
    assert_eq!((t.realized, t.at_risk, t.custody), (300, 0, 0));
}

#[test]
fn i17_the_first_closed_release_window_ends_the_chance_to_start() {
    use ActionV1::*;
    let m = sample_mandate();
    let mut p = Pilot::new(m.clone());
    let mut c = order(&m);
    // Rows follow their first release height, so a later row can close first.
    c.schedule[0].deadline = 80;
    c.schedule[1].deadline = 41;
    p.loan = Loan::open(c, &m, &actor(6), 10).unwrap();
    p.select();
    p.step(1, 20, Reserve).unwrap();
    p.step(6, 21, Deposit).unwrap();
    let mut on_time = p.clone();
    on_time.step(7, 41, Deposit).unwrap();
    assert_eq!(on_time.step(55, 41, Expire), Err(R::Pending));
    let mut funded = on_time.clone();
    on_time.step(1, 41, Start).unwrap();
    // The supplier would receive every deposit against only 500 of 800.
    for loan in [&mut p, &mut funded] {
        let before = loan.clone();
        assert_eq!(loan.step(1, 42, Start), Err(R::Expired));
        assert_eq!(*loan, before);
    }
    assert_eq!(p.step(7, 42, Deposit), Err(R::Expired));
    p.step(55, 42, Expire).unwrap();
    assert_eq!(
        funded.step(55, 42, Expire).unwrap(),
        [
            Cash::Refund(actor(11), 800),
            Cash::Refund(actor(6), 200),
            Cash::Refund(actor(7), 200),
            Cash::Refund(actor(11), 200)
        ]
    );
    for ended in [&p, &funded] {
        assert_eq!(ended.supplier, 0);
        assert_eq!(ended.loan.stage, StageV1::Closed);
        assert_eq!(ended.b.totals, TotalsV1::default());
    }
}

#[test]
fn an_order_identity_belongs_to_one_producer_and_facility() {
    let m = sample_mandate();
    let c = order(&m);
    c.validate(&m).unwrap();
    // Another account cannot file the identity first, nor can the producer
    // file it at a second facility whose mandate is still being voted on.
    let mut taken = c.clone();
    taken.producer = actor(17);
    assert_eq!(
        Loan::open(taken.clone(), &m, &actor(17), 10),
        Err(R::Evidence)
    );
    taken.order = order_id(m.facility, digest(&actor(17)).unwrap(), [101; 16]);
    assert_ne!(taken.order, c.order);
    Loan::open(taken, &m, &actor(17), 10).unwrap();
    let mut elsewhere = c.clone();
    elsewhere.order = order_id([98; 32], digest(&actor(6)).unwrap(), [101; 16]);
    assert_eq!(elsewhere.validate(&m), Err(R::Evidence));
    // A raw identifier, such as a proposed facility, cannot be claimed at all.
    elsewhere.order = [98; 32];
    assert_eq!(elsewhere.validate(&m), Err(R::Evidence));
}

#[test]
fn maturity_stays_within_the_voted_number_of_heights() {
    let m = sample_mandate();
    let mut c = order(&m);
    c.due = c.quote_until + m.limits.term_blocks;
    c.validate(&m).unwrap();
    c.due += 1;
    assert_eq!(c.validate(&m), Err(R::InvalidTerms));
    let mut open = m;
    open.limits.term_blocks = 0;
    assert_eq!(open.validate(), Err(R::InvalidTerms));
}
