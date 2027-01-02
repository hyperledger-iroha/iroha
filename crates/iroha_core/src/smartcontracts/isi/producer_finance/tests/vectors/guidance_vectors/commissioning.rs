//! G03 plant service through certified allocation, journal replay and cash settlement.
use super::*;

fn draw(plant: bool, split: bool) -> (Ledger, CommitmentV1) {
    draw_with(plant, split, |_, _| {})
}

fn draw_with(
    plant: bool,
    split: bool,
    configure: impl FnOnce(&MandateV1, &mut CommitmentV1),
) -> (Ledger, CommitmentV1) {
    let purpose = if plant { "plant" } else { "running" };
    let g = json!({"requests_xor": [50], "purposes": [purpose]});
    let (m, batch, mut orders) = applications(&g, 50);
    let mut c = orders.remove(0);
    if split {
        c.schedule[0].amount = 20;
        c.schedule.push(ClaimV1 {
            amount: 30,
            ..order(&m).schedule[1]
        });
    }
    configure(&m, &mut c);
    let mut l = Ledger::new(&m, &[(11, 5)]);
    l.step(m.facility, 3, 11, ActionV1::SealClearing(batch))
        .unwrap();
    l.subscribe(&[(&c, 5)]);
    l.step(c.order, 1, 20, ActionV1::Reserve).unwrap();
    l.step(c.order, 1, 21, ActionV1::Start).unwrap();
    l.step(
        c.order,
        2,
        30,
        ActionV1::Reconcile {
            claim: c.schedule[0].id,
            status: FinalityV1::Pending,
            evidence: [40; 32],
        },
    )
    .unwrap();
    l.release(&c, 0);
    (l, c)
}

#[test]
fn g03_commissioning_uses_the_title_of_the_certified_application() {
    let (ledger, mut order) = draw(true, false);
    let book = &ledger.replay.book;
    assert_eq!(book.requires_commissioning(&order), Ok(true));
    order.title[0] ^= 1;
    assert_eq!(book.requires_commissioning(&order), Err(R::Evidence));
}

#[test]
fn g03_commissioning_survives_restore_and_suspension_without_moving_cash() {
    let (mut l, c) = draw(true, false);
    let id = c.order;
    let m = l.replay.book.terms.clone();
    let before = l.replay.loans[&id].clone();
    let restored: Loan = decode(&encode(&before).unwrap()).unwrap();
    assert_eq!(before, restored);
    restored.validate(&m).unwrap();
    assert_eq!(
        restored.status(m.facility, c.due).unwrap().stage,
        StageV1::Commissioning
    );
    assert_eq!(restored.status(m.facility, c.due).unwrap().arrears, 0);
    l.replay.loans.insert(id, restored);
    l.replay.book = restore_book(&l.replay.book);
    let (paused, auth) = change(&m, EconomicActionV1::Suspend, 32);
    l.advance(&paused, &auth).unwrap();
    let totals = l.replay.book.totals;
    let balances = l.balances.clone();
    let cert = ActionV1::Commission([79; 32]);
    assert!(completion(&cert));
    assert_eq!(l.step(id, 6, 33, ActionV1::Repay(1)), Err(R::Pending));
    assert_eq!(l.step(id, 1, 33, cert.clone()), Err(R::Unauthorized));
    let row = c.schedule[0];
    let report = digest(&(id, row.id, row.condition)).unwrap();
    for stale in [
        [0; 32], [9; 32], c.title, report, [40; 32], [41; 32], [20; 32], [77; 32],
    ] {
        assert_eq!(
            l.step(id, 9, 33, ActionV1::Commission(stale)),
            Err(R::Evidence)
        );
    }
    assert_eq!(l.replay.loans[&id], before);
    l.step(id, 9, c.due, cert.clone()).unwrap();
    assert_eq!(l.step(id, 9, c.due, cert), Err(R::Closed));
    let service = l.replay.loans[&id].status(m.facility, c.due).unwrap();
    assert_eq!(
        (service.stage, service.due, service.revision),
        (StageV1::Current, c.due, before.revision + 1)
    );
    assert_eq!(l.replay.book.totals, totals);
    assert_eq!(l.balances, balances);
    l.step(id, 6, c.due, ActionV1::Repay(50)).unwrap();
    assert_eq!(l.replay.book.totals.retired, 50);
    assert_eq!(l.replay.loans[&id].pending_fee().unwrap(), m.limits.fee);
}

#[test]
fn g03_partial_plant_expiry_cannot_start_service_or_defer_a_committed_draw() {
    for expire in [false, true] {
        let (mut l, c) = draw(true, true);
        let id = c.order;
        let cert = ActionV1::Commission([79; 32]);
        assert_eq!(l.step(id, 9, 31, cert.clone()), Err(R::Closed));
        assert_eq!(l.step(id, 6, 31, ActionV1::Repay(1)), Err(R::Pending));
        assert_eq!(l.replay.book.totals.reserved_issue, 30);
        if expire {
            l.step(id, 1, 81, ActionV1::Expire).unwrap();
        } else {
            l.release(&c, 1);
        }
        assert_eq!(l.replay.book.totals.reserved_issue, 0);
        assert_eq!(l.replay.loans[&id].stage, StageV1::Commissioning);
        assert_eq!(l.step(id, 6, 82, ActionV1::Repay(1)), Err(R::Pending));
        l.step(id, 9, 83, cert).unwrap();
        let delivered = if expire { 20 } else { 50 };
        l.step(id, 6, 84, ActionV1::Repay(delivered)).unwrap();
        assert_eq!(l.replay.book.totals.retired, delivered);
        assert_eq!(l.replay.loans[&id].stage == StageV1::Closed, expire);
    }
    let (mut running, c) = draw(false, true);
    running.step(c.order, 6, 31, ActionV1::Repay(1)).unwrap();
    running.release(&c, 1);
    assert_eq!(running.replay.loans[&c.order].stage, StageV1::Current);
    assert_eq!(
        running.step(c.order, 9, 42, ActionV1::Commission([79; 32])),
        Err(R::Closed)
    );
}

#[test]
fn g03_overdue_workout_retains_its_fee_lapse() {
    for cancelled in [false, true] {
        let (mut l, c) = draw(true, cancelled);
        let m = l.replay.book.terms.clone();
        let overdue = c.due + 1;
        if cancelled {
            l.step(c.order, 1, 81, ActionV1::Expire).unwrap();
        } else {
            assert!(l.replay.loans[&c.order].pending_fee().unwrap() > 0);
        }
        let mut unrecorded = l.replay.loans[&c.order].clone();
        unrecorded.stage = StageV1::Workout;
        assert_eq!(unrecorded.validate(&m), Err(R::Evidence));
        l.step(c.order, 1, overdue, ActionV1::Workout([72; 32]))
            .unwrap();
        let mut retained: Loan = decode(&encode(&l.replay.loans[&c.order]).unwrap()).unwrap();
        retained.validate_at(&m, overdue).unwrap();
        assert_eq!(retained.validate_at(&m, c.due), Err(R::Evidence));
        assert_eq!(retained.pending_fee(), Ok(0));
        if cancelled {
            // An earlier draw cancellation released the fee before workout.
            assert_eq!(retained.fee_lapsed_at, None);
        } else {
            assert_eq!(retained.fee_lapsed_at, Some(overdue));
            retained.fee_lapsed_at = None;
            assert_eq!(retained.validate(&m), Err(R::Evidence));
            retained.fee_lapsed_at = Some(c.due);
            assert_eq!(retained.validate(&m), Err(R::Evidence));
            retained.fee_lapsed_at = Some(overdue + 1);
            assert_eq!(retained.validate_at(&m, overdue), Err(R::Evidence));
        }
    }
}

#[test]
fn g03_construction_long_stop_permits_workout_without_earning_a_fee() {
    let (mut l, c) = draw(true, false);
    let id = c.order;
    let overdue = c.due + 1;
    let workout = ActionV1::Workout([72; 32]);
    assert_eq!(l.step(id, 1, c.due, workout.clone()), Err(R::Pending));
    assert_eq!(l.step(id, 6, c.due, ActionV1::Repay(1)), Err(R::Pending));
    assert_eq!(
        l.step(id, 9, overdue, ActionV1::Commission([79; 32])),
        Err(R::Expired)
    );
    assert_eq!(
        l.replay.loans[&id]
            .status(l.replay.book.terms.facility, overdue)
            .unwrap()
            .arrears,
        50
    );
    l.step(id, 1, overdue, workout).unwrap();
    assert_eq!(l.replay.book.pending_fees, 0);
    l.step(id, 6, overdue, ActionV1::Repay(50)).unwrap();
    assert_eq!(l.replay.loans[&id].stage, StageV1::Closed);
    assert_eq!(l.step(id, 6, overdue, ActionV1::PayFee), Err(R::Closed));
    assert_eq!(l.replay.book.totals.fees, 0);
    assert_eq!(l.replay.book.totals.retired, 50);
    let (mut failed, c) = draw(true, false);
    let loss = failed.loss(&c, 5);
    assert_eq!(failed.replay.loans[&c.order].stage, StageV1::Impaired);
    assert_eq!(failed.replay.book.totals.realized, 45);
    failed
        .step(
            c.order,
            6,
            c.due + 3,
            ActionV1::Recover { loss, amount: 45 },
        )
        .unwrap();
    assert_eq!(failed.replay.loans[&c.order].stage, StageV1::Closed);
    assert_eq!(failed.replay.book.totals.fees, 0);
}

#[test]
fn g03_silent_inspector_and_manager_cannot_block_voluntary_arrears_payments() {
    let (mut l, c) = draw(true, false);
    let id = c.order;
    let day = c.due + 1;
    let m = l.replay.book.terms.clone();
    let (paused, auth) = change(&m, EconomicActionV1::Suspend, 31);
    l.advance(&paused, &auth).unwrap();
    assert_eq!(l.step(id, 6, c.due, ActionV1::Repay(50)), Err(R::Pending));
    assert_eq!(
        l.step(id, 1, day, ActionV1::Repay(50)),
        Err(R::Unauthorized)
    );
    assert_eq!(l.step(id, 6, day, ActionV1::Repay(51)), Err(R::Limit));
    l.step(id, 6, day, ActionV1::Repay(20)).unwrap();
    let remaining = l.replay.loans[&id].status(m.facility, day).unwrap();
    assert_eq!(
        (remaining.stage, remaining.arrears),
        (StageV1::Commissioning, 30)
    );
    assert_eq!(remaining.protection, 5);
    assert_eq!(l.replay.book.pending_fees, 0);
    let loss = ActionV1::WriteOff(RecoveryV1 {
        outstanding: 30,
        protected: 5,
        valuation: [73; 32],
    });
    assert_eq!(l.step(id, 3, day, loss), Err(R::Closed));
    assert_eq!(
        l.step(id, 9, day, ActionV1::Commission([79; 32])),
        Err(R::Expired)
    );
    l.step(id, 6, day + 1, ActionV1::Repay(30)).unwrap();
    assert_eq!(l.replay.loans[&id].stage, StageV1::Closed);
    assert_eq!(l.step(id, 6, day + 1, ActionV1::PayFee), Err(R::Closed));
    let totals = l.replay.book.totals;
    assert_eq!((totals.issued, totals.retired, totals.fees), (50, 50, 0));
    assert_eq!(l.balances[&actor(11)], 5);
}

#[test]
fn g03_pending_later_draw_does_not_block_return_of_overdue_principal() {
    for complete in [false, true] {
        let (mut l, c) = draw(true, true);
        let id = c.order;
        let claim = c.schedule[1].id;
        let pending = ActionV1::Reconcile {
            claim,
            status: FinalityV1::Pending,
            evidence: [43; 32],
        };
        l.step(id, 2, 40, pending).unwrap();
        assert_eq!(l.step(id, 6, c.due, ActionV1::Repay(20)), Err(R::Pending));
        let day = c.due + 1;
        // The first expiry frees only the unearned fee, not a pending claim.
        l.step(id, 6, day, ActionV1::Expire).unwrap();
        assert_eq!(l.replay.book.pending_fees, 0);
        assert_eq!(l.step(id, 6, day, ActionV1::Expire), Err(R::Pending));
        let payment = if complete { 20 } else { 10 };
        l.step(id, 6, day, ActionV1::Repay(payment)).unwrap();
        let status = l.replay.loans[&id]
            .status(l.replay.book.terms.facility, day)
            .unwrap();
        assert_eq!(
            (status.stage, status.pending_settlements),
            (StageV1::Working, 1)
        );
        assert_eq!(
            (status.arrears, status.undrawn, status.protection),
            (20 - payment, 30, 5)
        );
        let totals = l.replay.book.totals;
        assert_eq!(
            (totals.issued, totals.retired, totals.reserved_issue),
            (20, payment, 30)
        );
        assert_eq!(
            l.step(id, 1, day, ActionV1::Release(claim)),
            Err(R::Expired)
        );
        // A separate adjudicator can eventually reconcile. Only then can
        // anyone free the unused reservation and the provider's protection.
        let resolved = ActionV1::Reconcile {
            claim,
            status: FinalityV1::Compensated,
            evidence: [44; 32],
        };
        l.step(id, 4, day + 1, resolved).unwrap();
        l.step(id, 6, day + 1, ActionV1::Expire).unwrap();
        assert_eq!(l.replay.book.totals.reserved_issue, 0);
        if !complete {
            assert_eq!(l.replay.loans[&id].stage, StageV1::Commissioning);
            l.step(id, 6, day + 1, ActionV1::Repay(10)).unwrap();
        }
        assert_eq!(l.replay.loans[&id].stage, StageV1::Closed);
        assert_eq!(l.replay.book.totals.retired, 20);
        assert_eq!(l.replay.book.totals.fees, 0);
        assert_eq!(l.balances[&actor(11)], 5);
    }
}

#[test]
fn g03_commissioning_workout_and_loss_need_distinct_findings() {
    let (mut l, c) = draw(true, false);
    let id = c.order;
    let day = c.due + 1;
    let certificate = [79; 32];
    let default = [80; 32];
    let valuation = [81; 32];
    l.step(id, 9, c.due, ActionV1::Commission(certificate))
        .unwrap();
    let before = l.replay.book.totals;
    let balances = l.balances.clone();
    assert_eq!(
        l.step(id, 1, day, ActionV1::Workout(certificate)),
        Err(R::Evidence)
    );
    l.step(id, 1, day, ActionV1::Workout(default)).unwrap();
    let assess = |valuation| {
        ActionV1::WriteOff(RecoveryV1 {
            outstanding: 50,
            protected: 5,
            valuation,
        })
    };
    for invalid in [certificate, default] {
        assert_eq!(l.step(id, 3, day, assess(invalid)), Err(R::Evidence));
    }
    assert_eq!(before, l.replay.book.totals);
    assert_eq!(balances, l.balances);
    l.step(id, 3, day, assess(valuation)).unwrap();
    let restored: Loan = decode(&encode(&l.replay.loans[&id]).unwrap()).unwrap();
    restored.validate(&l.replay.book.terms).unwrap();
    assert_eq!((restored.lost, restored.protection), (45, 0));
    assert_eq!(l.replay.book.totals.realized, 45);
}

#[test]
fn g03_plant_retains_a_committed_position_before_the_inclusive_deadline() {
    let g = json!({"requests_xor":[50],"purposes":["plant"]});
    let (m, batch, mut orders) = applications(&g, 50);
    let mut c = orders.remove(0);
    let mut l = Ledger::new(&m, &[]);
    l.step(m.facility, 3, 11, ActionV1::SealClearing(batch))
        .unwrap();
    let end = c.schedule[0].deadline;
    for due in [end, end + 1] {
        c.due = due;
        c.validate(&m).unwrap();
        assert_eq!(
            l.step(c.order, 6, 11, ActionV1::Apply(c.clone())),
            Err(R::InvalidTerms)
        );
    }
    c.due = end + 2;
    l.step(c.order, 6, 11, ActionV1::Apply(c)).unwrap();
    for expire in [false, true] {
        let (mut l, c) = draw_with(true, true, |_, c| {
            c.schedule[1].earliest = c.schedule[1].deadline;
            c.due = c.schedule[1].deadline + 2;
        });
        if expire {
            assert_eq!(
                l.step(c.order, 1, c.due - 2, ActionV1::Expire),
                Err(R::Pending)
            );
            l.step(c.order, 1, c.due - 1, ActionV1::Expire).unwrap();
        } else {
            l.release(&c, 1);
        }
        assert_eq!(l.replay.loans[&c.order].stage, StageV1::Commissioning);
        l.step(c.order, 9, c.due, ActionV1::Commission([79; 32]))
            .unwrap();
    }
}

#[test]
fn g03_impossible_fee_expires_once_and_reopens_the_last_unit() {
    let g = json!({"requests_xor":[50,50],"purposes":["plant","running"]});
    let (mut m, mut batch, mut orders) = applications(&g, 100);
    m.limits.fee = u64::MAX;
    batch.policy.expires_at = 60;
    m.rules.priority = digest(&batch.policy).unwrap();
    batch.mandate = m.id().unwrap();
    let mut first = orders.remove(0);
    first.mandate = batch.mandate;
    first.due = 32;
    first.schedule[0].deadline = 30;
    let mut second = orders.remove(0);
    second.mandate = batch.mandate;
    second.schedule[0].earliest = 40;
    let mut l = Ledger::new(&m, &[(11, 10)]);
    l.step(m.facility, 3, 11, ActionV1::SealClearing(batch))
        .unwrap();
    for (order, fee) in [(&first, u64::MAX), (&second, 1)] {
        l.step(order.order, 6, 11, ActionV1::Apply(order.clone()))
            .unwrap();
        let quote = QuoteV1 {
            application: digest(order).unwrap(),
            group: [37; 32],
            dealer: order.dealer,
            protection: 5,
            fee,
            valid_until: 40,
            rights: order.rights,
            evidence: [77; 32],
            fx: None,
        };
        l.step(order.order, 11, 11, ActionV1::Quote(quote)).unwrap();
        l.step(order.order, 12, 11, ActionV1::Refuse([20; 32]))
            .unwrap();
    }
    for order in [&first, &second] {
        l.step(order.order, 6, 18, ActionV1::Choose(actor(11)))
            .unwrap();
        let selection = l.replay.loans[&order.order].selection().unwrap();
        for i in [7, 8, 9, 2, 3] {
            l.step(
                order.order,
                i,
                18,
                ActionV1::Approve {
                    selection,
                    evidence: [i; 32],
                },
            )
            .unwrap();
        }
    }
    let id = first.order;
    l.step(id, 11, 18, ActionV1::Subscribe).unwrap();
    l.step(id, 1, 20, ActionV1::Reserve).unwrap();
    l.step(id, 1, 21, ActionV1::Start).unwrap();
    l.release(&first, 0);
    assert_eq!(l.replay.book.pending_fees, u64::MAX);
    assert_eq!(l.step(id, 18, 32, ActionV1::Expire), Err(R::Closed));
    assert_eq!(
        l.step(second.order, 11, 33, ActionV1::Subscribe),
        Err(R::Overflow)
    );
    let balances = l.balances.clone();
    let totals = l.replay.book.totals;
    l.step(id, 18, 33, ActionV1::Expire).unwrap();
    assert_eq!(l.balances, balances);
    assert_eq!(l.replay.book.totals, totals);
    assert_eq!(l.replay.book.pending_fees, 0);
    assert_eq!(l.step(id, 18, 33, ActionV1::Expire), Err(R::Closed));
    l.step(second.order, 11, 33, ActionV1::Subscribe).unwrap();
    l.step(id, 6, 33, ActionV1::Repay(1)).unwrap();
    assert_eq!(
        (l.replay.book.pending_fees, l.replay.book.totals.fees),
        (1, 0)
    );
    assert_eq!(l.replay.loans[&id].outstanding, 49);
}

#[test]
fn g03_expiry_distinguishes_consents_from_an_external_pledge() {
    use guidance::{SettlementActionV1, SettlementChangeV1};
    for pledged in [false, true] {
        let (mut l, c) = draw_with(true, true, |m, c| {
            c.schedule[1].settlement = Some(import_terms(m, c, 1));
        });
        let id = c.order;
        let claim = c.schedule[1].id;
        let consent = c.schedule[1].settlement.unwrap().consent().unwrap();
        let outside = |proof, at, change| ActionV1::Settlement {
            claim,
            action: SettlementActionV1 {
                evidence: [proof; 32],
                available_at: at,
                expires_at: 250,
                change,
            },
        };
        for signer in [7, 3, 26] {
            l.step(id, signer, 40, outside(80 + signer, 40, consent))
                .unwrap();
        }
        if pledged {
            l.step(id, 2, 40, outside(111, 40, pledge(70, 60, 400)))
                .unwrap();
        }
        let report = |status, evidence| ActionV1::Reconcile {
            claim,
            status,
            evidence: [evidence; 32],
        };
        l.step(id, 2, 41, report(FinalityV1::Pending, 112)).unwrap();
        assert_eq!(l.step(id, 6, 80, ActionV1::Expire), Err(R::Pending));
        assert_eq!(l.step(id, 6, 81, ActionV1::Expire), Err(R::Pending));
        let day = c.due + 1;
        l.step(id, 4, day, report(FinalityV1::Compensated, 113))
            .unwrap();
        l.step(id, 6, day, ActionV1::Repay(20)).unwrap();
        if pledged {
            // The finality finding and repayment do not discharge a separate title.
            assert_eq!(l.step(id, 6, day, ActionV1::Expire), Err(R::Pending));
            assert_eq!(l.replay.book.totals.reserved_issue, 30);
            assert_eq!(l.replay.loans[&id].protection, 5);
            l.step(id, 2, day, outside(114, day, SettlementChangeV1::Cancel))
                .unwrap();
        }
        l.step(id, 6, day, ActionV1::Expire).unwrap();
        let order = &l.replay.loans[&id];
        assert_eq!(order.stage, StageV1::Closed);
        assert_eq!(order.outside_titles().count(), usize::from(pledged));
        assert_eq!(
            order
                .status(l.replay.book.terms.facility, day)
                .unwrap()
                .unresolved_external_claims,
            0
        );
        assert_eq!(l.replay.book.totals.reserved_issue, 0);
        assert_eq!(l.balances[&actor(11)], 5);
    }
}

// The original appointment survives a change to the facility's reviewer.
fn replace_reviewer(l: &mut Ledger, height: u64) {
    let (mut next, mut auth) = change(&l.replay.book.terms, EconomicActionV1::Amend, height);
    next.appeal = actor(34);
    auth.mandate = next.id().unwrap();
    l.advance(&next, &auth).unwrap();
}

#[test]
fn g03_original_reviewer_can_commission_and_earn_the_fee() {
    // The last case has exactly one reviewer height. Odd gaps round up.
    for (due, review, when) in [(150, 100, 101), (149, 100, 149), (52, 51, 52)] {
        let g = json!({"requests_xor": [50], "purposes": ["plant"]});
        let (m, batch, mut orders) = applications(&g, 50);
        let mut c = orders.remove(0);
        c.due = due;
        assert_eq!(c.review_at(), Ok(review));
        let id = c.order;
        let fee = m.limits.fee;
        let mut l = Ledger::new(&m, &[(11, 5), (7, fee)]);
        l.step(m.facility, 3, 11, ActionV1::SealClearing(batch))
            .unwrap();
        l.subscribe(&[(&c, 5)]);
        l.step(id, 1, 20, ActionV1::Reserve).unwrap();
        l.step(id, 1, 21, ActionV1::Start).unwrap();
        l.release(&c, 0);
        replace_reviewer(&mut l, 31);
        l.restart(None).unwrap();
        let before = l.replay.loans[&id].revision;
        let totals = l.replay.book.totals;
        let balances = l.balances.clone();
        let cert = ActionV1::Commission([79; 32]);
        let approved = l.step(id, 4, when, cert.clone()).unwrap();
        assert_eq!(
            (approved.stage, approved.revision),
            (StageV1::Current, before + 1)
        );
        assert_eq!(approved.mandate, c.mandate);
        assert_eq!(l.replay.loans[&id].c.due, due);
        assert_eq!(l.balances, balances);
        assert_eq!(l.replay.book.totals, totals);
        assert_eq!(l.restart(Some(34)), Err(R::Unauthorized));
        l.restart(None).unwrap();
        assert_eq!(l.step(id, 9, when, cert), Err(R::Closed));
        assert_eq!(l.balances[&actor(6)], 50);
        l.step(id, 6, due, ActionV1::Repay(50)).unwrap();
        assert_eq!(l.replay.book.pending_fees, fee);
        l.step(id, 7, due, ActionV1::PayFee).unwrap();
        assert_eq!(l.replay.loans[&id].stage, StageV1::Closed);
        assert_eq!(l.replay.book.totals.fees, fee);
        assert_eq!(l.balances[&actor(11)], fee + 5);
        assert_eq!(l.replay.book.live, 0);
        l.restart(None).unwrap();
    }
}

#[test]
fn g03_reviewer_waits_and_cannot_be_replaced_at_handover() {
    let (mut l, c) = draw(true, false);
    let id = c.order;
    let review = c.review_at().unwrap();
    replace_reviewer(&mut l, 31);
    let before = l.replay.loans[&id].clone();
    let cert = ActionV1::Commission([79; 32]);
    assert_eq!(l.step(id, 4, review, cert.clone()), Err(R::Pending));
    let day = review + 1;
    for who in [34, 1, 3, 5, 2, 6, 7] {
        assert_eq!(l.step(id, who, day, cert.clone()), Err(R::Unauthorized));
    }
    for proof in [c.title, [77; 32], [20; 32], [9; 32], [40; 32], [41; 32]] {
        assert_eq!(
            l.step(id, 4, day, ActionV1::Commission(proof)),
            Err(R::Evidence)
        );
    }
    for who in [4, 9] {
        assert_eq!(l.step(id, who, c.due + 1, cert.clone()), Err(R::Expired));
    }
    assert_eq!(l.replay.loans[&id], before);
    l.restart(None).unwrap();
    // The reviewer window does not displace the original inspector.
    let (mut l, c) = draw(true, false);
    l.step(c.order, 9, c.due, cert).unwrap();
    l.restart(None).unwrap();
}

#[test]
fn i13_apply_binds_the_reviewer_and_the_whole_order_calendar() {
    let m = sample_mandate();
    let mut c = order(&m);
    let id = c.order;
    let terms = import_terms(&m, &c, 0);
    assert_eq!((terms.deadline, terms.review_at), (50, 115));
    c.schedule[0].settlement = Some(terms);
    let mut l = Ledger::new(&m, &[]);
    let before = l.replay.book.clone();
    let mut role = c.clone();
    role.schedule[0].settlement.as_mut().unwrap().reviewer = digest(&actor(34)).unwrap();
    assert_eq!(l.step(id, 6, 11, ActionV1::Apply(role)), Err(R::Evidence));
    let mut date = c.clone();
    // A plausible midpoint computed against only the first draw is still wrong.
    date.schedule[0].settlement.as_mut().unwrap().review_at = 100;
    assert_eq!(l.step(id, 6, 11, ActionV1::Apply(date)), Err(R::Evidence));
    assert_eq!(l.replay.book, before);
    assert!(l.replay.loans.is_empty());
    l.step(id, 6, 11, ActionV1::Apply(c.clone())).unwrap();
    l.restart(None).unwrap();
    assert_eq!(l.replay.loans[&id].c, c);
}

fn external_finding(claim: Id, available_at: u64, evidence: Id) -> ActionV1 {
    ActionV1::Settlement {
        claim,
        action: guidance::SettlementActionV1 {
            evidence,
            available_at,
            expires_at: 250,
            change: guidance::SettlementChangeV1::Cancel,
        },
    }
}

fn reserved_import() -> (Ledger, CommitmentV1) {
    let m = sample_mandate();
    let mut c = order(&m);
    let id = c.order;
    let terms = import_terms(&m, &c, 0);
    c.schedule[0].settlement = Some(terms);
    let mut l = Ledger::new(&m, &[(11, 1000), (6, 200), (7, 200)]);
    l.subscribe(&[(&c, 200)]);
    l.step(id, 1, 20, ActionV1::Reserve).unwrap();
    for payer in [6, 7] {
        l.step(id, payer, 21, ActionV1::Deposit).unwrap();
    }
    for who in [7, 3, 26] {
        l.step(id, who, 23, outside(80 + who, terms.consent().unwrap()))
            .unwrap();
    }
    l.step(id, 2, 23, outside(111, pledge(70, 60, 400)))
        .unwrap();
    assert_eq!(l.step(id, 1, 24, ActionV1::Start), Err(R::Pending));
    (l, c)
}

#[test]
fn i13_reviewer_unblocks_reserved_refunds_without_freeing_title() {
    let (mut l, c) = reserved_import();
    let id = c.order;
    let claim = c.schedule[0].id;
    let day = c.review_at().unwrap() + 1;
    assert_eq!(l.step(id, 1, 51, ActionV1::Expire), Err(R::Pending));
    replace_reviewer(&mut l, 52);
    l.restart(None).unwrap();
    let totals = l.replay.book.totals;
    let balances = l.balances.clone();
    let cancel = external_finding(claim, day, [113; 32]);
    assert!(completion(&cancel));
    l.step(id, 4, day, cancel).unwrap();
    assert_eq!(l.replay.loans[&id].stage, StageV1::Reserved);
    assert_eq!(l.replay.book.totals, totals);
    assert_eq!(l.balances, balances);
    assert_eq!(l.restart(Some(34)), Err(R::Unauthorized));
    l.restart(None).unwrap();
    assert_eq!(
        l.step(id, 2, day, external_finding(claim, day, [114; 32])),
        Err(R::Closed)
    );
    let facility = l.replay.book.terms.facility;
    assert_eq!(
        l.step(facility, 1, day, ActionV1::CloseAdministration),
        Err(R::Pending)
    );
    l.step(id, 6, day, ActionV1::Expire).unwrap();
    l.restart(None).unwrap();
    let loan = &l.replay.loans[&id];
    assert_eq!(loan.stage, StageV1::Closed);
    assert_eq!((loan.protection, loan.undrawn), (0, 0));
    assert_eq!(loan.outside_titles().collect::<Vec<_>>(), [[70; 32]]);
    assert_eq!(l.replay.book.live, 0);
    assert_eq!(l.replay.book.pending_fees, 0);
    for (who, refund) in [(6, 200), (7, 200), (11, 1000)] {
        assert_eq!(l.balances[&actor(who)], refund);
    }
    l.step(facility, 1, day, ActionV1::CloseAdministration)
        .unwrap();
    assert_eq!(l.held, 0);
    assert_eq!(l.replay.book.totals, TotalsV1::default());
    l.restart(None).unwrap();
}

#[test]
fn i13_reviewer_needs_a_late_finding_and_the_original_appointment() {
    let (mut l, c) = reserved_import();
    let id = c.order;
    let claim = c.schedule[0].id;
    let review = c.review_at().unwrap();
    let day = review + 1;
    replace_reviewer(&mut l, 24);
    let before = l.replay.loans[&id].clone();
    let dated = external_finding(claim, review, [113; 32]);
    assert_eq!(l.step(id, 4, review, dated.clone()), Err(R::Pending));
    assert_eq!(l.step(id, 4, day, dated), Err(R::Pending));
    let cancel = external_finding(claim, day, [114; 32]);
    for who in [34, 1, 3, 5, 9, 26] {
        assert_eq!(l.step(id, who, day, cancel.clone()), Err(R::Unauthorized));
    }
    assert_eq!(l.replay.loans[&id], before);
    // Once eligible, either original officer may finish first.
    l.step(id, 2, day, cancel).unwrap();
    l.restart(None).unwrap();
    assert_eq!(
        l.step(id, 4, day, external_finding(claim, day, [115; 32])),
        Err(R::Closed)
    );
}

#[test]
fn i13_compensation_and_cancellation_need_distinct_findings_in_either_order() {
    for cancel_first in [false, true] {
        let (mut l, c) = draw_with(true, true, |m, c| {
            c.schedule[1].settlement = Some(import_terms(m, c, 1));
        });
        let id = c.order;
        let claim = c.schedule[1].id;
        let consent = c.schedule[1].settlement.unwrap().consent().unwrap();
        let external = |proof, change| ActionV1::Settlement {
            claim,
            action: guidance::SettlementActionV1 {
                evidence: [proof; 32],
                available_at: 40,
                expires_at: 250,
                change,
            },
        };
        for who in [7, 3, 26] {
            l.step(id, who, 40, external(80 + who, consent)).unwrap();
        }
        l.step(id, 2, 40, external(111, pledge(70, 60, 400)))
            .unwrap();
        let report = |status, evidence| ActionV1::Reconcile {
            claim,
            status,
            evidence,
        };
        l.step(id, 2, 41, report(FinalityV1::Pending, [112; 32]))
            .unwrap();
        // An unanswered objection still prohibits release. It must not
        // prevent an independent finding or a refund after the deadline.
        l.step(
            id,
            7,
            42,
            ActionV1::Dispute {
                claim,
                objection: [117; 32],
            },
        )
        .unwrap();
        replace_reviewer(&mut l, 43);
        let day = c.review_at().unwrap() + 1;
        let finding = |cancel, proof| {
            if cancel {
                external_finding(claim, day, proof)
            } else {
                report(FinalityV1::Compensated, proof)
            }
        };
        let totals = l.replay.book.totals;
        let balances = l.balances.clone();
        let first = [113; 32];
        l.step(id, 4, day, finding(cancel_first, first)).unwrap();
        assert_eq!(l.restart(Some(34)), Err(R::Unauthorized));
        l.restart(None).unwrap();
        // One issue remains open. Neither the pledge nor the pending finding
        // may be dropped just because its companion has been resolved.
        assert_eq!(l.step(id, 6, day, ActionV1::Expire), Err(R::Pending));
        let before = l.replay.loans[&id].clone();
        // Keep separate refusal sites so each direction is checked independently.
        if cancel_first {
            let compensation = report(FinalityV1::Compensated, first);
            assert_eq!(l.step(id, 4, day, compensation), Err(R::Evidence));
        } else {
            let cancel = external_finding(claim, day, first);
            assert_eq!(l.step(id, 4, day, cancel), Err(R::Evidence));
        }
        let second = |proof| finding(!cancel_first, proof);
        // Other claims, the signed quote, refusals, and approvals are also
        // part of the same order. None is a fresh independent finding.
        for stale in [
            c.title, [40; 32], [41; 32], [77; 32], [20; 32], [9; 32], [111; 32], [112; 32],
            [117; 32],
        ] {
            assert_eq!(l.step(id, 4, day, second(stale)), Err(R::Evidence));
        }
        assert_eq!(l.replay.loans[&id], before);
        l.step(id, 4, day, second([114; 32])).unwrap();
        assert_eq!(l.restart(Some(34)), Err(R::Unauthorized));
        l.restart(None).unwrap();
        assert_eq!(l.replay.book.totals, totals);
        assert_eq!(l.balances, balances);
        assert_eq!(l.replay.loans[&id].stage, StageV1::Working);
        l.step(id, 6, day, ActionV1::Expire).unwrap();
        l.restart(None).unwrap();
        let waiting = &l.replay.loans[&id];
        assert_eq!(waiting.stage, StageV1::Commissioning);
        assert_eq!(
            (waiting.outstanding, waiting.undrawn, waiting.protection),
            (20, 0, 5)
        );
        assert_eq!(waiting.outside_titles().collect::<Vec<_>>(), [[70; 32]]);
        let observed = waiting.status(l.replay.book.terms.facility, day).unwrap();
        assert_eq!(
            (
                observed.contested_claims,
                observed.unresolved_external_claims
            ),
            (0, 0)
        );
        assert_eq!(l.replay.book.totals.reserved_issue, 0);
        // The date on the order has passed already. The reviewer may
        // certify the delivered portion immediately, but needs a third proof.
        for proof in [first, [114; 32]] {
            assert_eq!(
                l.step(id, 4, day, ActionV1::Commission(proof)),
                Err(R::Evidence)
            );
        }
        l.step(id, 4, day, ActionV1::Commission([115; 32])).unwrap();
        l.restart(None).unwrap();
        assert_eq!(l.balances[&actor(6)], 20);
        l.step(id, 6, day, ActionV1::Repay(20)).unwrap();
        assert_eq!(l.replay.loans[&id].stage, StageV1::Closed);
        assert_eq!(l.balances[&actor(11)], 5);
        assert_eq!(l.replay.book.totals.retired, 20);
        assert_eq!(l.replay.book.totals.fees, 0);
        assert_eq!(l.replay.book.live, 0);
        let facility = l.replay.book.terms.facility;
        l.step(facility, 1, day, ActionV1::CloseAdministration)
            .unwrap();
        assert_eq!(l.held, 0);
        l.restart(None).unwrap();
    }
}
