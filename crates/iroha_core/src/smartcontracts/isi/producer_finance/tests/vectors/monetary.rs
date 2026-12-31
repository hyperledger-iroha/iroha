//! Monetary boundary tests. The separate Phoenix and reserve experiments
//! cannot substitute a payment for a loan's required senior retirement.
use super::*;
use guidance::{PhoenixFillV1, RetirementV1, retire_principal};

#[test]
fn i10_i18_only_one_order_can_use_the_last_dated_unit() {
    for (senior, junior, protection) in [(3240, 360, 0), (800, 0, 200)] {
        let principal = senior + junior;
        let mut m = mandate_for(senior, principal * 2, 0);
        m.limits.loss = principal * 2;
        for (first, second) in [(40, 50), (50, 40)] {
            let mut l = Ledger::new(&m, &[(11, 2 * (junior + protection)), (7, principal)]);
            let request = |id| {
                let mut c = one_draw(&m, id, principal);
                c.schedule[0].junior = junior;
                c
            };
            let winner = request(first);
            let loser = request(second);
            l.subscribe(&[(&winner, protection), (&loser, protection)]);
            l.step(winner.order, 1, 20, ActionV1::Reserve).unwrap();
            let before = l.replay.book.clone();
            assert_eq!(l.step(loser.order, 1, 20, ActionV1::Reserve), Err(R::Limit));
            assert_eq!(l.replay.book, before);
            l.step(winner.order, 1, 21, ActionV1::Start).unwrap();
            l.step(loser.order, 7, 30, ActionV1::Expire).unwrap();
            assert_eq!(l.balances[&actor(11)], junior + protection);
            l.release(&winner, 0);
            let t = l
                .step(winner.order, 7, 31, ActionV1::Repay(principal))
                .unwrap()
                .totals;
            assert_eq!(
                (t.reserved_issue, t.issued, t.retired, t.returned),
                (0, senior, senior, junior)
            );
            assert_eq!(l.balances[&actor(11)], 2 * (junior + protection));
            // Full retirement and a refund cannot replenish gross authority.
            let mut next = request(60);
            next.quote_until = 33;
            next.schedule[0].earliest = 35;
            assert_eq!(
                l.replay.book.reserve(&m, &next, protection, 34),
                Err(R::Limit)
            );
            l.check();
        }
    }
}

#[test]
fn g05_replay_refuses_a_balanced_split_with_or_without_a_projected_purchase() {
    let m = mandate_for(100, 100, 0);
    let c = one_draw(&m, 40, 100);
    let mut l = Ledger::new(&m, &[(7, 100)]);
    l.subscribe(&[(&c, 0)]);
    l.step(c.order, 1, 20, ActionV1::Reserve).unwrap();
    l.step(c.order, 1, 21, ActionV1::Start).unwrap();
    l.release(&c, 0);
    let before = l.replay.book.clone();
    let request = OperationV1 {
        mandate: m.id().unwrap(),
        facility: m.facility,
        business: c.order,
        prior: l.replay.loans[&c.order].revision,
        operation: [87; 32],
        action: ActionV1::Repay(100),
    };
    let applied = apply_entry(
        &mut before.clone(),
        &m,
        &c.buyer,
        &request,
        Some(l.replay.loans[&c.order].clone()),
        32,
        journal::CivicStep::default(),
    )
    .unwrap();
    assert_eq!(applied.cash, vec![Cash::Lock(100), Cash::Retire(100)]);
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed(m.root)),
    );
    let split = RetirementV1::Split {
        reward_bp: 1500,
        purchase_bp: 100,
    };
    let purchase = PhoenixFillV1 {
        spent: 1,
        retired: 3,
    };
    assert_eq!(
        retire_principal(100, RetirementV1::Full, Some(purchase)),
        Err(R::Unauthorized)
    );
    for fill in [None, Some(purchase)] {
        let projection = retire_principal(100, split, fill).unwrap();
        let mut cash = vec![
            Cash::Lock(100),
            Cash::Retire(projection.retired),
            Cash::Pay(actor(11), projection.reward),
        ];
        if let Some(trade) = fill {
            cash.push(Cash::Pay(actor(12), trade.spent));
        }
        let mut receipt = applied.receipt.clone();
        receipt.totals.retired = projection.retired;
        let entry = Entry {
            active: request.mandate,
            signer: c.buyer.clone(),
            request: request.clone(),
            cash,
            observation: None,
        };
        assert_eq!(
            l.replay
                .verify(&l.world.view(), &network, &m, &entry, &receipt),
            Err(R::Evidence)
        );
        assert_eq!(l.replay.book, before);
        l.check();
    }
    let paid = l.step(c.order, 7, 32, ActionV1::Repay(100)).unwrap();
    assert_eq!(
        (paid.totals.retired, paid.totals.returned, paid.totals.fees),
        (100, 0, 0)
    );
    assert!(!l.balances.contains_key(&actor(11)));
    assert!(!l.balances.contains_key(&actor(12)));
}

#[test]
fn g06_a_reserve_breach_stops_fresh_risk_and_preserves_servicing() {
    use guidance::RegimeV1::{Black, Green, Red, Yellow};
    let mut mandate = productive();
    mandate.path.as_mut().unwrap().reserves.recovery_closes = 2;
    let commitment = one_draw(&mandate, 40, 100);
    let mut ledger = Ledger::new(&mandate, &[(7, commitment.principal)]);
    let ready = |ledger: &Ledger| {
        let policy = ledger.replay.book.exposure().guidance.unwrap();
        let reserves = policy.reserves.unwrap();
        (
            reserves.assessment.regime,
            policy.budget,
            reserves.assessment.projected_exits,
        )
    };
    ledger.subscribe(&[(&commitment, 0)]);
    ledger
        .step(commitment.order, 1, 20, ActionV1::Reserve)
        .unwrap();
    ledger
        .step(commitment.order, 1, 21, ActionV1::Start)
        .unwrap();
    let mut report = observation(&mandate);
    let healthy = report.capital;
    // No amount of fresh equity can replace unavailable withdrawal cash.
    for (stage, regime) in [
        (0, Yellow),
        (1, Red),
        (2, Red),
        (3, Red),
        (4, Red),
        (5, Black),
    ] {
        report.version += 1;
        report.capital = healthy;
        match stage {
            0 => report.capital.senior = 1450,
            1 => {
                report.capital.senior = 1200;
                report.capital.queued = 1200;
            }
            2 => report.capital.protection = mandate.path.unwrap().reserves.protection_floor - 1,
            3 => report.capital.import_gap = 1,
            // Liquid and solvent on the published totals, but internally
            // inconsistent. The correction must supersede the healthy close.
            4 => report.capital.queued = report.capital.senior + 1,
            _ => report.capital.marked = 0,
        }
        if regime == Black {
            report.capital.senior = 1400;
        }
        ledger
            .step(mandate.facility, 5, 22, ActionV1::Observe(report))
            .unwrap();
        assert_eq!(
            ready(&ledger),
            (
                regime,
                if regime == Yellow { 500 } else { 0 },
                report.capital.queued
            )
        );
        let mut book = ledger.replay.book.clone();
        let mut next = one_draw(&mandate, 50, 401);
        next.quote_until = 23;
        assert_eq!(book.reserve(&mandate, &next, 0, 24), Err(R::Limit));
        assert_eq!(book, ledger.replay.book);
        next.principal -= 1;
        next.schedule[0].amount -= 1;
        assert_eq!(
            book.reserve(&mandate, &next, 0, 24).is_ok(),
            regime == Yellow
        );
    }
    let totals = ledger.release(&commitment, 0);
    assert_eq!((totals.issued, totals.outstanding), (100, 100));
    ledger
        .step(commitment.order, 7, 40, ActionV1::Repay(100))
        .unwrap();
    assert_eq!(ledger.replay.book.totals.retired, 100);

    report.quarter = 1;
    report.capital = healthy;
    report.version = 1;
    report.available_at = 110;
    report.expires_at = 200;
    report.fresh_exits = 8;
    ledger
        .step(mandate.facility, 5, 110, ActionV1::Observe(report))
        .unwrap();
    assert_eq!(ready(&ledger), (Black, 0, 64));
    report.version += 1;
    report.fresh_exits = 4;
    ledger
        .step(mandate.facility, 5, 111, ActionV1::Observe(report))
        .unwrap();
    // Replacing the first recovery close cannot supply the second one.
    assert_eq!(ready(&ledger), (Black, 0, 42));
    report.quarter += 1;
    report.version = 1;
    report.available_at = 210;
    report.expires_at = 300;
    report.fresh_exits = 2;
    ledger
        .step(mandate.facility, 5, 210, ActionV1::Observe(report))
        .unwrap();
    assert_eq!(ready(&ledger), (Green, 1000, 42));
    assert_eq!(ledger.replay.book.guidance_period(210), Ok(3));
    // An unassessable correction must displace the healthy vintage even
    // across journal replay. The old budget cannot authorize a reservation.
    let old = report;
    report.version += 1;
    report.capital.earmarks = report.capital.cash + 1;
    ledger
        .step(mandate.facility, 5, 211, ActionV1::Observe(report))
        .unwrap();
    let close = ledger.replay.book.exposure().guidance.unwrap();
    assert_eq!(
        (close.version, close.budget, close.reserves),
        (report.version, 0, None)
    );
    assert_eq!(
        ledger.replay.book.guidance_period(211),
        Err(R::InvalidTerms)
    );
    assert_eq!(
        ledger.step(mandate.facility, 5, 212, ActionV1::Observe(old)),
        Err(R::Stale)
    );
    report.version += 1;
    report.capital = healthy;
    ledger
        .step(mandate.facility, 5, 213, ActionV1::Observe(report))
        .unwrap();
    assert_eq!(ready(&ledger), (Green, 1000, 42));
    assert_eq!(ledger.replay.book.guidance_period(213), Ok(3));
}
