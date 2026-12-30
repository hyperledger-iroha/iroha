//! Replay each accepted prefix from canonical frames and verify rejected steps are atomic.

use super::super::super::{frame, read_frame};
use super::{CapitalRankV1::*, PhoenixActionV1::*, *};

mod reserve_examples;

const SPLIT: RetirementV1 = RetirementV1::Split {
    reward_bp: 1_500,
    purchase_bp: 100,
};

fn terms() -> PhoenixTermsV1 {
    PhoenixTermsV1 {
        review: 24,
        cap: 300,
        float: 10,
        coupon_bp: 0,
        exit_age: 2,
        ordinary: 20,
        ceiling: 100,
        reserve: ReserveTermsV1 {
            junior_floor: 0,
            junior_buffer: 1,
            cash_floor: 0,
            cash_buffer: 1,
            protection_floor: 5,
            recovery_closes: 1,
            yellow_bp: 5_000,
        },
        retirement: RetirementV1::Full,
    }
}

fn entry(b: &PhoenixReplayV1, id: u64, action: PhoenixActionV1) -> PhoenixEntryV1 {
    PhoenixEntryV1 {
        position: b.history().len() as u64 + 1,
        id,
        action,
    }
}

fn accepted(b: &mut PhoenixReplayV1, id: u64, action: PhoenixActionV1) -> CapitalResultV1 {
    let event = entry(b, id, action);
    assert_eq!(
        read_frame::<PhoenixEntryV1>(&frame(&event).unwrap()),
        Ok(event)
    );
    let receipt = b.apply(event).unwrap();
    b.reconcile().unwrap();
    assert_eq!(receipt, b.assessment().unwrap());
    assert_eq!(PhoenixReplayV1::restore(b.terms, b.history()).unwrap(), *b);
    receipt
}

fn refused(b: &mut PhoenixReplayV1, id: u64, action: PhoenixActionV1, error: R) {
    let old = b.clone();
    assert_eq!(b.apply(entry(b, id, action)), Err(error));
    assert_eq!(*b, old);
}

fn close(quarter: u64) -> PhoenixActionV1 {
    Close {
        report: ImportCloseV1 {
            quarter,
            imports: 10,
            outward: 20,
            capacity: 100,
            missed: 0,
            diverted: false,
            draw: 0,
            owner_proceeds: 3,
        },
        outside: 1,
        xor: 1,
        expires: 100,
        healthy: true,
        resolution: false,
    }
}

fn book(t: PhoenixTermsV1, owner: u64) -> PhoenixReplayV1 {
    assert_eq!(read_frame::<PhoenixTermsV1>(&frame(&t).unwrap()), Ok(t));
    let mut b = PhoenixReplayV1::restore(t, &[]).unwrap();
    assert_eq!(b.assessment().unwrap().credit_bp, 0);
    for (id, rank, amount, maturity) in [
        (1, Senior, 100, 2),
        (2, Junior, 200, 0),
        (3, Protection, 80, 0),
        (4, Owner, owner, 0),
        (5, Operating, 100 - owner, 0),
    ] {
        if amount > 0 {
            accepted(
                &mut b,
                id,
                Deposit {
                    rank,
                    amount,
                    maturity,
                },
            );
        }
    }
    accepted(&mut b, 6, close(1));
    b
}

fn debt(principal: u64) -> PhoenixActionV1 {
    Back {
        principal,
        stake: 20,
        due: 2,
        fee: 8,
    }
}

fn repayment(loan: u64, amount: u64, spent: u64) -> PhoenixActionV1 {
    Repay {
        loan,
        amount,
        fill: (spent > 0).then_some(PhoenixFillV1 { spent, retired: 2 }),
    }
}

#[test]
fn g05_full_split_partial_and_unfilled_replay() {
    for (rule, amount, spent, retired, reward) in [
        (RetirementV1::Full, 100, 0, 100, 0),
        (SPLIT, 100, 1, 84, 15),
        (SPLIT, 100, 0, 85, 15),
        (SPLIT, 200, 1, 169, 30),
    ] {
        let mut b = book(
            PhoenixTermsV1 {
                retirement: rule,
                ..terms()
            },
            20,
        );
        accepted(&mut b, 7, debt(amount));
        assert_eq!(b.capital().unwrap().protection, 60);
        refused(&mut b, 8, Fee { loan: 7, amount: 1 }, R::Pending);
        if rule == RetirementV1::Full {
            refused(&mut b, 8, repayment(7, amount, 1), R::Unauthorized);
        }
        accepted(&mut b, 8, repayment(7, amount, spent));
        let f = b.flows();
        assert_eq!((f.retired, f.reward, f.purchased), (retired, reward, spent));
        assert_eq!(f.certificates, 2 * spent);
        assert_eq!(b.capital().unwrap().protection, 80);
        assert_eq!(b.assessment().unwrap().distributable, 0);
        accepted(&mut b, 9, Fee { loan: 7, amount: 8 });
        assert_eq!(b.assessment().unwrap().distributable, 8);
        refused(&mut b, 10, Fee { loan: 7, amount: 1 }, R::Limit);
    }
}

#[test]
fn g05_writeoff_consumes_only_dedicated_stake_without_payout() {
    let mut b = book(
        PhoenixTermsV1 {
            retirement: SPLIT,
            ..terms()
        },
        100,
    );
    accepted(&mut b, 7, debt(100));
    refused(&mut b, 8, WriteOff { loan: 7 }, R::Pending);
    refused(&mut b, 8, repayment(7, 100, 2), R::Limit);
    refused(
        &mut b,
        8,
        Repay {
            loan: 7,
            amount: 100,
            fill: Some(PhoenixFillV1 {
                spent: 1,
                retired: 11,
            }),
        },
        R::Limit,
    );
    accepted(&mut b, 8, close(2));
    assert_eq!(accepted(&mut b, 9, close(3)).credit_bp, 0);
    accepted(&mut b, 10, WriteOff { loan: 7 });
    let f = b.flows();
    assert_eq!((f.retired, f.stake_lost, f.uncovered), (20, 20, 80));
    assert_eq!(
        (f.purchased, f.certificates, f.reward, f.fees),
        (0, 0, 0, 0)
    );
    refused(&mut b, 11, Fee { loan: 7, amount: 1 }, R::Evidence);
    assert_eq!(b.capital().unwrap().protection, 60);
}

#[test]
fn g06_funded_principal_is_never_retired_or_distributed() {
    let mut b = book(terms(), 100);
    let loan = |sponsored| Fund {
        senior: 80,
        junior: 40,
        paid: 130,
        sponsored,
        due: 2,
        fee: 10,
    };
    refused(&mut b, 7, loan(11), R::Limit);
    accepted(&mut b, 7, loan(10));
    refused(&mut b, 8, repayment(7, 60, 1), R::Unauthorized);
    accepted(&mut b, 8, repayment(7, 60, 0));
    accepted(&mut b, 9, Mark { loan: 7, value: 10 });
    assert_eq!(b.assessment().unwrap().equity, 150);
    accepted(&mut b, 10, Mark { loan: 7, value: 60 });
    assert_eq!(b.assessment().unwrap().distributable, 0);
    refused(&mut b, 11, Mark { loan: 7, value: 61 }, R::InvalidTerms);
    accepted(&mut b, 11, close(2));
    accepted(&mut b, 12, close(3));
    accepted(&mut b, 13, WriteOff { loan: 7 });
    let f = b.flows();
    assert_eq!((f.senior_loss, f.junior_loss, f.retired), (20, 40, 0));
    assert_eq!(b.capital().unwrap().senior, 100);
    assert_eq!(b.assessment().unwrap().equity, 140);
}

#[test]
fn g06_aged_exit_coupons_arrears_and_recovery_keep_original_priority() {
    let mut b = book(
        PhoenixTermsV1 {
            coupon_bp: 1_000,
            ..terms()
        },
        100,
    );
    let first = Exit {
        deposit: 1,
        amount: 50,
    };
    refused(&mut b, 7, first, R::Pending);
    refused(
        &mut b,
        7,
        Exit {
            deposit: 2,
            amount: 1,
        },
        R::Unauthorized,
    );
    accepted(
        &mut b,
        7,
        Fund {
            senior: 0,
            junior: 180,
            paid: 180,
            sponsored: 0,
            due: 12,
            fee: 5,
        },
    );
    accepted(&mut b, 8, close(2));
    accepted(&mut b, 20, first);
    accepted(&mut b, 10, first);
    refused(
        &mut b,
        11,
        Exit {
            deposit: 1,
            amount: 1,
        },
        R::Limit,
    );
    accepted(&mut b, 11, close(3));
    assert_eq!((b.exits()[0].id, b.exits()[0].settled), (10, 50));
    assert_eq!((b.exits()[1].id, b.exits()[1].settled), (20, 30));
    for q in 4..=6 {
        let r = accepted(&mut b, 10 + q, close(q));
        assert_eq!(r.credit_bp, 0);
        assert_eq!(b.exits()[1].requested_at, 2);
    }
    assert_eq!(b.capital().unwrap().arrears, 2);
    refused(
        &mut b,
        17,
        Back {
            principal: 30,
            stake: 20,
            due: 12,
            fee: 0,
        },
        R::Closed,
    );
    accepted(&mut b, 18, repayment(7, 180, 0));
    accepted(&mut b, 19, close(7));
    let c = b.capital().unwrap();
    assert_eq!((c.arrears, c.queued, c.senior), (0, 0, 0));
    assert_eq!(b.flows().withdrawals, 100);
    assert_eq!(b.flows().accrued, b.flows().coupons);
}

#[test]
fn g06_invoice_draws_consume_operating_cash_before_owner_earmarks() {
    let invoice = |amount, price| {
        let mut action = close(2);
        if let Close {
            ref mut report,
            ref mut xor,
            ..
        } = action
        {
            report.draw = amount;
            *xor = price;
        }
        action
    };
    // One outside unit costs the quoted number of XOR. Begin with 20
    // operating and 80 owner XOR. The ordinary reserve target is 20.
    for (amount, price, owner, operating) in [
        (10, 1, 80, 10),
        (10, 2, 80, 0),
        (7, 3, 79, 0),
        (10, 10, 0, 0),
    ] {
        let mut b = book(terms(), 80);
        accepted(&mut b, 7, invoice(amount, price));
        assert_eq!(b.import_balances(), (owner, operating));
        assert_eq!(b.flows().imports, amount * price);
        assert_eq!(b.capital().unwrap().import_gap, amount * price);
        for q in 3..=5 {
            accepted(&mut b, 5 + q, close(q));
            assert_eq!(b.flows().released, 0);
        }
        // Four new clean closes can return only the unused operating lot.
        accepted(&mut b, 11, close(6));
        assert_eq!(b.flows().released, operating);
        assert_eq!(b.import_balances(), (owner, 0));
    }
    let mut b = book(terms(), 80);
    refused(&mut b, 7, invoice(1, 101), R::Limit);
    assert_eq!(b.import_balances(), (80, 20));
}

#[test]
fn g06_owner_escrow_survives_stress_and_operating_releases_only_once() {
    let mut b = book(terms(), 20);
    for q in 2..=3 {
        accepted(&mut b, 5 + q, close(q));
        assert_eq!(b.import_balances(), (20, 80));
    }
    accepted(&mut b, 9, close(4));
    assert_eq!(b.import_balances(), (20, 0));
    assert_eq!(b.flows().released, 80);
    assert_eq!(b.assessment().unwrap().distributable, 0);
    let mut bad = close(5);
    if let Close {
        ref mut expires,
        ref mut report,
        ..
    } = bad
    {
        *expires = 5;
        report.draw = 2;
    }
    refused(&mut b, 10, bad, R::Expired);
    if let Close { ref mut report, .. } = bad {
        report.draw = 0;
    }
    assert_eq!(accepted(&mut b, 10, bad).credit_bp, 0);
    assert_eq!(b.capital().unwrap().import_gap, 80);
    refused(
        &mut b,
        11,
        Back {
            principal: 40,
            stake: 20,
            due: 12,
            fee: 0,
        },
        R::Closed,
    );
    let mut delayed = close(6);
    if let Close {
        ref mut healthy,
        ref mut report,
        ..
    } = delayed
    {
        *healthy = false;
        report.draw = 3;
        report.missed = 2;
    }
    accepted(&mut b, 11, delayed);
    assert_eq!(b.import_balances(), (17, 0));
    assert_eq!(b.flows().imports, 3);
    assert_eq!(b.flows().released, 80);
    assert_eq!(b.assessment().unwrap().credit_bp, 0);
}

#[test]
fn restart_rejects_duplicate_unordered_and_unfunded_evidence() {
    let mut b = book(terms(), 100);
    let t = b.terms;
    refused(&mut b, 1, debt(100), R::Duplicate);
    refused(&mut b, 0, debt(100), R::Evidence);
    refused(&mut b, 7, close(3), R::Stale);
    refused(
        &mut b,
        7,
        Deposit {
            rank: Junior,
            amount: 1,
            maturity: 0,
        },
        R::Limit,
    );
    refused(
        &mut b,
        7,
        Back {
            principal: 100,
            stake: 76,
            due: 3,
            fee: 0,
        },
        R::Limit,
    );
    accepted(&mut b, 7, debt(100));
    let mut history = b.history().to_vec();
    history.swap(0, 1);
    assert_eq!(PhoenixReplayV1::restore(t, &history), Err(R::Stale));
    history.swap(0, 1);
    history[2].id = 1;
    assert_eq!(PhoenixReplayV1::restore(t, &history), Err(R::Duplicate));
    history[2].id = 3;
    history[2].action = Deposit {
        rank: Protection,
        amount: 10,
        maturity: 0,
    };
    assert_eq!(PhoenixReplayV1::restore(t, &history), Err(R::Limit));
    b.cash += 1;
    assert_eq!(b.reconcile(), Err(R::Evidence));
}

#[test]
fn g06_recovery_requires_consecutive_clean_closes() {
    let mut t = terms();
    t.reserve.recovery_closes = 2;
    let mut b = book(t, 100);
    assert_eq!(b.assessment().unwrap().regime, RegimeV1::Red);
    assert_eq!(accepted(&mut b, 7, close(2)).regime, RegimeV1::Green);
    let mut interrupted = close(3);
    if let Close {
        ref mut healthy, ..
    } = interrupted
    {
        *healthy = false;
    }
    assert_eq!(accepted(&mut b, 8, interrupted).credit_bp, 0);
    assert_eq!(accepted(&mut b, 9, close(4)).credit_bp, 0);
    assert_eq!(accepted(&mut b, 10, close(5)).credit_bp, BASIS);
    let mut resolution = close(6);
    if let Close {
        ref mut resolution, ..
    } = resolution
    {
        *resolution = true;
    }
    assert_eq!(accepted(&mut b, 11, resolution).regime, RegimeV1::Black);
}

#[test]
fn g06_a_yellow_close_cannot_qualify_for_green_lending() {
    let mut t = terms();
    t.cap = 301;
    t.reserve.junior_buffer = 200;
    t.reserve.recovery_closes = 2;
    let mut b = book(t, 100);
    // The first close has minimum coverage but exactly meets the buffer.
    let first = b.capital().unwrap().close(t.reserve, 1, 0, None).unwrap();
    assert_eq!(first.result, b.assessment().unwrap());
    assert_eq!(
        (first.result.regime, first.result.equity),
        (RegimeV1::Red, 200)
    );
    let deposit = Deposit {
        rank: Junior,
        amount: 1,
        maturity: 0,
    };
    assert_eq!(accepted(&mut b, 7, deposit).regime, RegimeV1::Red);
    let yellow = accepted(&mut b, 8, close(2));
    let second = b
        .capital()
        .unwrap()
        .close(t.reserve, 2, 0, Some(&first))
        .unwrap();
    assert_eq!(yellow, second.result);
    assert_eq!((yellow.regime, yellow.headroom), (RegimeV1::Yellow, 100));
    let fund = Fund {
        senior: 0,
        junior: 101,
        paid: 101,
        sponsored: 0,
        due: 12,
        fee: 0,
    };
    refused(&mut b, 9, fund, R::Limit);
    let green = accepted(&mut b, 9, close(3));
    let third = b
        .capital()
        .unwrap()
        .close(t.reserve, 3, 0, Some(&second))
        .unwrap();
    assert_eq!(green, third.result);
    assert_eq!((green.regime, green.headroom), (RegimeV1::Green, 201));
    accepted(&mut b, 10, fund);
    // A mid-quarter impairment downgrades immediately. Reversing the mark
    // cannot recover the prior streak or turn a revaluation into cash.
    for (id, value) in [(11, 100), (12, 101)] {
        let r = accepted(&mut b, id, Mark { loan: 10, value });
        assert_eq!((r.regime, r.distributable), (RegimeV1::Yellow, 0));
    }
    assert_eq!(accepted(&mut b, 13, close(4)).regime, RegimeV1::Yellow);
    assert_eq!(accepted(&mut b, 14, close(5)).regime, RegimeV1::Green);
}

#[test]
fn g05_partial_collection_preserves_stake_and_residual_debt() {
    let mut b = book(
        PhoenixTermsV1 {
            retirement: SPLIT,
            ..terms()
        },
        100,
    );
    accepted(&mut b, 7, debt(200));
    accepted(&mut b, 8, repayment(7, 100, 1));
    assert_eq!(b.capital().unwrap().protection, 60);
    refused(&mut b, 9, repayment(7, 101, 0), R::Limit);
    accepted(&mut b, 9, close(2));
    accepted(&mut b, 10, close(3));
    accepted(&mut b, 11, WriteOff { loan: 7 });
    let f = b.flows();
    assert_eq!((f.retired, f.reward, f.purchased), (104, 15, 1));
    assert_eq!((f.stake_lost, f.uncovered), (20, 80));
}
