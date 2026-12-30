//! G06 reserve history, regime recovery and separation of liquidity from solvency.

use super::super::super::{frame, read_frame};
use super::{RegimeV1::*, *};

const TERMS: ReserveTermsV1 = ReserveTermsV1 {
    junior_floor: 100,
    junior_buffer: 40,
    cash_floor: 40,
    cash_buffer: 20,
    protection_floor: 25,
    recovery_closes: 2,
    yellow_bp: 5_000,
};

const HEALTHY: CapitalV1 = CapitalV1 {
    cash: 400,
    earmarks: 50,
    marked: 80,
    senior: 150,
    arrears: 10,
    coupon: 5,
    queued: 20,
    protection: 25,
    surplus: 200,
    import_gap: 0,
    healthy: true,
    resolution: false,
};

const BUFFER: CapitalV1 = CapitalV1 {
    senior: 280,
    ..HEALTHY
};
const DISTRESSED: CapitalV1 = CapitalV1 {
    import_gap: 1,
    ..HEALTHY
};

fn close(capital: CapitalV1, quarter: u64, previous: Option<&ReserveStateV1>) -> ReserveStateV1 {
    let state = capital.close(TERMS, quarter, 0, previous).unwrap();
    let restored: ReserveStateV1 = read_frame(&frame(&state).unwrap()).unwrap();
    assert_eq!(restored, state);
    restored.validate().unwrap();
    restored
}

#[test]
fn invalid_terms_fail_even_during_resolution() {
    for bad in [
        ReserveTermsV1 {
            recovery_closes: 0,
            ..TERMS
        },
        ReserveTermsV1 {
            yellow_bp: 10_000,
            ..TERMS
        },
        ReserveTermsV1 {
            yellow_bp: u16::MAX,
            ..TERMS
        },
    ] {
        assert_eq!(bad.validate(), Err(RefusalV1::InvalidTerms));
        assert_eq!(HEALTHY.close(bad, 0, 0, None), Err(RefusalV1::InvalidTerms));
    }
    for bad in [
        ReserveTermsV1 {
            junior_floor: u64::MAX,
            ..TERMS
        },
        ReserveTermsV1 {
            cash_buffer: u64::MAX,
            ..TERMS
        },
    ] {
        let resolution = CapitalV1 {
            resolution: true,
            ..HEALTHY
        };
        assert_eq!(bad.validate(), Err(RefusalV1::Overflow));
        assert_eq!(
            resolution.assess(bad, Black, 0, &[0]),
            Err(RefusalV1::Overflow)
        );
    }
    let restricted = ReserveTermsV1 {
        cash_buffer: 0,
        junior_buffer: 0,
        yellow_bp: 0,
        ..TERMS
    };
    let at_floor = CapitalV1 {
        senior: 320,
        ..HEALTHY
    };
    let r = at_floor.close(restricted, 0, 0, None).unwrap().result;
    assert_eq!((r.regime, r.credit_bp, r.headroom), (Yellow, 0, 0));
}

#[test]
fn fresh_exit_forecast_uses_only_the_last_four_consecutive_closes() {
    let mut previous = None;
    for (quarter, fresh, projected) in [
        (0, 2, 42),
        (1, 0, 31),
        (2, 5, 46),
        (3, 1, 42),
        (4, 7, 56),
        (6, 1, 31),
    ] {
        let next = HEALTHY
            .close(TERMS, quarter, fresh, previous.as_ref())
            .unwrap();
        next.validate().unwrap();
        assert_eq!(next.result.projected_exits, projected);
        previous = Some(next);
    }
    let prior = previous.unwrap();
    assert_eq!(prior.fresh, [1, 0, 0, 0]);
    assert_eq!(prior.result.regime, Red);
    assert_eq!(
        HEALTHY.close(TERMS, 7, u64::MAX, Some(&prior)),
        Err(RefusalV1::Overflow)
    );
    assert_eq!(close(HEALTHY, 7, Some(&prior)).result.regime, Green);
}

#[test]
fn a_correction_replaces_the_quarter_without_counting_it_twice() {
    let zero = close(DISTRESSED, 0, None);
    let original = HEALTHY.close(TERMS, 1, 11, Some(&zero)).unwrap();
    for stale in [0, 1] {
        assert_eq!(
            HEALTHY.close(TERMS, stale, 1, Some(&original)),
            Err(RefusalV1::Stale)
        );
    }
    let corrected = BUFFER.close(TERMS, 1, 2, Some(&zero)).unwrap();
    assert_eq!(corrected.result.projected_exits, 31);
    assert_eq!(
        (
            corrected.result.regime,
            corrected.qualified,
            corrected.green
        ),
        (Red, 1, 0)
    );
    assert_eq!(close(HEALTHY, 2, Some(&original)).result.regime, Green);
    let two = close(HEALTHY, 2, Some(&corrected));
    assert_eq!(
        (
            two.result.regime,
            two.result.headroom,
            two.result.distributable
        ),
        (Yellow, 68, 0)
    );
    assert_eq!(close(HEALTHY, 3, Some(&two)).result.regime, Green);
}

#[test]
fn g06_exit_queue_is_part_of_senior_debt_and_cannot_exceed_it() {
    let all = CapitalV1 {
        queued: HEALTHY.senior,
        ..HEALTHY
    };
    let zero = close(all, 0, None);
    assert_eq!((zero.result.regime, zero.result.equity), (Green, 270));
    assert!(zero.result.distributable > 0);
    let extra = CapitalV1 {
        queued: all.queued + 1,
        ..all
    };
    let one = close(extra, 1, Some(&zero));
    let r = one.result;
    assert_eq!((r.regime, r.equity, r.liquid), (Red, 269, 184));
    assert_eq!((r.credit_bp, r.headroom, r.distributable), (0, 0, 0));
    let two = close(all, 2, Some(&one));
    assert_eq!(two.result.regime, Red);
    assert_eq!(close(all, 3, Some(&two)).result.regime, Green);
    let insolvent = CapitalV1 { queued: 421, ..all };
    let bad = close(insolvent, 1, Some(&zero)).result;
    assert_eq!((bad.regime, bad.equity), (Black, -1));
}

#[test]
fn downgrades_are_immediate_and_black_cannot_be_reset_by_a_gap() {
    let zero = close(HEALTHY, 0, None);
    assert_eq!(zero.result.regime, Green);
    let one = close(BUFFER, 1, Some(&zero));
    assert_eq!((one.result.regime, one.result.equity), (Yellow, 140));
    for bad in [
        DISTRESSED,
        CapitalV1 {
            protection: 24,
            ..HEALTHY
        },
        CapitalV1 {
            healthy: false,
            ..HEALTHY
        },
        CapitalV1 {
            senior: 321,
            ..HEALTHY
        },
        CapitalV1 {
            cash: 124,
            marked: 500,
            ..HEALTHY
        },
    ] {
        let r = close(bad, 2, Some(&one)).result;
        assert_eq!(
            (r.regime, r.headroom, r.distributable, r.credit_bp),
            (Red, 0, 0, 0)
        );
    }
    for bad in [
        CapitalV1 {
            senior: 421,
            ..HEALTHY
        },
        CapitalV1 {
            resolution: true,
            ..HEALTHY
        },
    ] {
        let black = close(bad, 2, Some(&one));
        assert_eq!(black.result.regime, Black);
        assert_eq!(read_frame::<CapitalV1>(&frame(&bad).unwrap()), Ok(bad));
        assert_eq!(
            read_frame::<CapitalResultV1>(&frame(&black.result).unwrap()),
            Ok(black.result)
        );
        let gap = close(HEALTHY, 5, Some(&black));
        assert_eq!((gap.result.regime, gap.result.credit_bp), (Black, 0));
        let red = close(DISTRESSED, 6, Some(&gap));
        assert_eq!((red.result.regime, red.qualified), (Black, 0));
        let improving = close(HEALTHY, 7, Some(&red));
        let partial = close(BUFFER, 8, Some(&improving));
        assert_eq!((partial.result.regime, partial.green), (Yellow, 0));
        assert_eq!(close(HEALTHY, 9, Some(&partial)).result.regime, Yellow);
    }
}

#[test]
fn late_start_and_policy_changes_requalify_under_the_adopted_dwell() {
    let late = HEALTHY.close(TERMS, 8, 4, None).unwrap();
    assert_eq!((late.result.regime, late.qualified), (Red, 1));
    let revised = ReserveTermsV1 {
        cash_floor: 41,
        ..TERMS
    };
    let nine = HEALTHY.close(revised, 9, 0, Some(&late)).unwrap();
    assert_eq!((nine.result.regime, nine.result.projected_exits), (Red, 42));
    assert_eq!(
        HEALTHY
            .close(revised, 10, 0, Some(&nine))
            .unwrap()
            .result
            .regime,
        Green
    );
    let immediate = ReserveTermsV1 {
        recovery_closes: 1,
        ..TERMS
    };
    assert_eq!(
        HEALTHY
            .close(immediate, 11, 0, Some(&nine))
            .unwrap()
            .result
            .regime,
        Green
    );
}

#[test]
fn payout_and_credit_share_one_margin_after_coupons_and_exits() {
    let r = HEALTHY.close(TERMS, 0, 4, None).unwrap().result;
    // Equity 270 less junior floor 100, coupon 5 and withdrawals 20 + 44.
    assert_eq!((r.liquid, r.projected_exits, r.headroom), (315, 64, 101));
    assert_eq!(r.distributable, r.headroom);
    let cash_bound = CapitalV1 {
        cash: 180,
        marked: 500,
        ..HEALTHY
    };
    let r = cash_bound.close(TERMS, 0, 4, None).unwrap().result;
    // Cash 180 less earmarks 50, arrears 10, coupon 5, withdrawals 64 and floor 40.
    assert_eq!((r.regime, r.headroom, r.distributable), (Green, 11, 11));
    let exhausted = CapitalV1 {
        cash: 169,
        ..cash_bound
    };
    let r = exhausted.close(TERMS, 0, 4, None).unwrap().result;
    assert_eq!((r.headroom, r.distributable), (0, 0));
}

#[test]
fn malformed_prior_state_cannot_manufacture_a_recovery() {
    let prior = close(HEALTHY, 0, None);
    for edit in 0..10 {
        let mut bad = prior;
        match edit {
            0 => bad.length = 0,
            1 => bad.length = 5,
            2 => bad.length = 2,
            3 => bad.fresh[3] = 1,
            4 => bad.green = 2,
            5 => bad.qualified = 3,
            6 => bad.result.credit_bp = 0,
            7 => bad.result.headroom += 1,
            8 => bad.capital.healthy = false,
            _ => bad.baseline = Black,
        }
        assert_eq!(bad.validate(), Err(RefusalV1::Evidence));
        assert_eq!(
            HEALTHY.close(TERMS, 1, 0, Some(&bad)),
            Err(RefusalV1::Evidence)
        );
    }
}
