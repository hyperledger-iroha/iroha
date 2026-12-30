//! Numerical boundaries and failure controls beyond the shared examples.

use super::super::{frame, read_frame};
use super::*;

fn roundtrip<T>(item: T)
where
    T: norito::NoritoSerialize + for<'a> norito::NoritoDeserialize<'a> + std::fmt::Debug + Eq,
{
    let bytes = frame(&item).unwrap();
    assert_eq!(read_frame::<T>(&bytes), Ok(item));
}

fn policy() -> PathPolicyV1 {
    PathPolicyV1 {
        publisher: [1; 32],
        units: [2; 32],
        target: 1150,
        coefficient_bp: 10_000,
        floor_bp: 100,
        cap_bp: 3000,
        living_ceiling_bp: 400,
        average_ceiling_bp: 200,
        loss_ceiling_bp: 1000,
        band_bp: 100,
        cut_bp: 5000,
        brake_start_bp: 200,
        pause_bp: 1000,
        coverage_target_bp: Some(10_000),
        minimum_depth: 1,
        reserves: ReserveTermsV1 {
            junior_floor: 100,
            junior_buffer: 100,
            cash_floor: 100,
            cash_buffer: 100,
            protection_floor: 100,
            recovery_closes: 1,
            yellow_bp: 5000,
        },
    }
}

fn report() -> ObservationV1 {
    ObservationV1 {
        publisher: [1; 32],
        units: [2; 32],
        evidence: [3; 32],
        quarter: 4,
        version: 1,
        available_at: 20,
        expires_at: 30,
        disputed: false,
        cash_basket: 100,
        trailing: 1000,
        living_bp: 400,
        average_bp: 200,
        loss_bp: 1000,
        gap_bp: -200,
        depth: 1,
        realizable: 100,
        required: 100,
        capital: CapitalV1 {
            cash: 1400,
            earmarks: 100,
            marked: 300,
            senior: 800,
            arrears: 10,
            coupon: 20,
            queued: 20,
            protection: 200,
            surplus: 0,
            import_gap: 0,
            healthy: true,
            resolution: false,
        },
        fresh_exits: 0,
    }
}

const CLEAR: BrakeStateV1 = BrakeStateV1 {
    inflation: false,
    loss: false,
};

#[test]
fn committed_guidance_roundtrips() {
    let path = include_bytes!("../../../../../../fixtures/governance/parliament_path_v1.nrt");
    let close = include_bytes!("../../../../../../fixtures/governance/parliament_close_v1.nrt");
    assert_eq!(frame(&policy()).unwrap().as_slice(), path);
    assert_eq!(frame(&report()).unwrap().as_slice(), close);
    assert_eq!(read_frame::<PathPolicyV1>(path), Ok(policy()));
    assert_eq!(read_frame::<ObservationV1>(close), Ok(report()));
    roundtrip(policy());
    roundtrip(PathPolicyV1 {
        coverage_target_bp: None,
        ..policy()
    });
    roundtrip(report());
    roundtrip(CLEAR);
    roundtrip(RegimeV1::Red);
    roundtrip(RetirementV1::Full);
    roundtrip(RetirementV1::Split {
        reward_bp: 1500,
        purchase_bp: 100,
    });
}

#[test]
fn checked_bounds_and_conservation() {
    assert_eq!(mul_floor(u64::MAX, u64::MAX, u64::MAX), Ok(u64::MAX));
    assert_eq!(mul_ceil(u64::MAX, u64::MAX, 1), Err(RefusalV1::Overflow));
    assert_eq!(mul_floor(9, 2, 7), Ok(2));
    assert_eq!(mul_ceil(9, 2, 7), Ok(3));
    assert_eq!(mul_floor(1, 1, 0), Err(RefusalV1::InvalidTerms));
    assert_eq!(mul_ceil(1, 1, 0), Err(RefusalV1::InvalidTerms));
    assert_eq!(service(u64::MAX, 1, 0, 0), Err(RefusalV1::Overflow));
    assert_eq!(wind_down(100, 50, 30, 20, 1), Err(RefusalV1::Limit));
    assert_eq!(
        performance_loss(10, 0, 10, 10_001),
        Err(RefusalV1::InvalidTerms)
    );
    assert_eq!(
        reserve_room(u64::MAX, u64::MAX, 0, 1),
        Err(RefusalV1::Limit)
    );
    for cash in 0..120 {
        let s = service(80, 20, 5, cash).unwrap();
        assert_eq!(s.retired + s.junior_repaid + s.fee_paid + s.producer, cash);
        assert_eq!(s.junior_loss + s.junior_repaid, 20);
        assert_eq!(s.retired + s.unretired, 80);
        if cash < 100 {
            assert_eq!(s.fee_paid, 0);
        }
    }
}

#[test]
fn i04_independent_foreign_trade() {
    let junior = performance_loss(3_000_000, 2_000_000, 0, 0).unwrap();
    assert_eq!((junior.installer, junior.lender), (2_000_000, 1_000_000));
    for (burn, refusal) in [
        (
            BurnV1 {
                spent: 0,
                retired: 1,
            },
            RefusalV1::Evidence,
        ),
        (
            BurnV1 {
                spent: 101,
                retired: 1,
            },
            RefusalV1::Limit,
        ),
        (
            BurnV1 {
                spent: 10,
                retired: 101,
            },
            RefusalV1::Limit,
        ),
    ] {
        assert_eq!(foreign_recovery(90, 100, 100, Some(burn)), Err(refusal));
    }
}

#[test]
fn i08_i11_held_quotes_and_existing_priority() {
    let sale = SaleV1 {
        existing: 2,
        cap: 3,
        minimum: 5,
        match_required: 10,
        matched: 10,
    };
    let first = BidV1 {
        id: 1,
        quantity: 3,
        price: 200,
        held: 6,
        expires_at: 4,
    };
    let second = BidV1 {
        id: 2,
        quantity: 2,
        price: 150,
        held: 3,
        expires_at: 4,
    };
    let cleared = sale.clear(3, &[second, first]).unwrap();
    assert_eq!(cleared, sale.clear(3, &[first, second]).unwrap());
    assert_eq!(
        (
            cleared.offered,
            cleared.issued,
            cleared.fills[&1].existing_paid
        ),
        (5, 3, 4)
    );
    let cancelled = SaleV1 { matched: 9, ..sale }
        .clear(3, &[first, second])
        .unwrap();
    assert_eq!(
        (
            cancelled.issued,
            cancelled.fills[&1].existing_paid,
            cancelled.fills[&1].refund
        ),
        (0, 4, 2)
    );
    let expired = sale.clear(4, &[first, second]).unwrap();
    assert_eq!(
        (expired.issued, expired.offered, expired.fills[&1].refund),
        (0, 0, 6)
    );
    assert_eq!(sale.clear(1, &[first, first]), Err(RefusalV1::Duplicate));
    assert_eq!(
        sale.clear(1, &[BidV1 { held: 5, ..first }]),
        Err(RefusalV1::Evidence)
    );
}

#[test]
fn i14_residual_units_and_duplicate_keys() {
    let a = RequestV1 {
        id: 1,
        priority: PriorityV1::Running,
        amount: 5,
    };
    let b = RequestV1 { id: 2, ..a };
    let c = RequestV1 {
        id: 3,
        amount: 9,
        ..a
    };
    let allocation = |amount| {
        allocate(amount, &[a, b, c])
            .unwrap()
            .into_values()
            .collect::<Vec<_>>()
    };
    assert_eq!(allocation(0), [0, 0, 0]);
    assert_eq!(allocation(1), [0, 0, 1]);
    assert_eq!(allocation(2), [1, 0, 1]);
    assert_eq!(allocate(2, &[a, b, c]), allocate(2, &[c, b, a]));
    assert_eq!(allocate(2, &[a, a]), Err(RefusalV1::Duplicate));
    assert_eq!(
        allocate(2, &[RequestV1 { amount: 0, ..a }]),
        Err(RefusalV1::InvalidTerms)
    );
    let large = RequestV1 {
        amount: u64::MAX,
        ..a
    };
    let grants = allocate(u64::MAX, &[large, RequestV1 { id: 2, ..large }]).unwrap();
    assert_eq!(grants[&1], 1 << 63);
    assert_eq!(grants[&1] + grants[&2], u64::MAX);
}

#[test]
fn i04_last_repurchase_cannot_spend_the_same_yen_twice() {
    // The first 84 units have settled. Exactly one of two bids can spend
    // the remaining ¥144,000. Losing the race does not reopen the yen loan.
    for bids in [[7, 8], [8, 7]] {
        let mut settled = BurnV1 {
            spent: 84 * 144_000,
            retired: 84,
        };
        let mut winners = Vec::new();
        for id in bids {
            let next = BurnV1 {
                spent: settled.spent + 144_000,
                retired: settled.retired + 1,
            };
            let recovery = foreign_recovery(12_000_000, 100, 12_240_000, Some(next));
            if winners.is_empty() {
                let r = recovery.unwrap();
                assert_eq!((r.retired, r.unspent, r.due), (85, 0, 0));
                winners.push(id);
                settled = next;
            } else {
                assert_eq!(recovery, Err(RefusalV1::Limit));
            }
        }
        assert_eq!(winners, [bids[0]]);
        assert_eq!(100 - settled.retired, 15);
    }
}

#[test]
fn i08_last_primary_unit_uses_certified_priority_and_final_matching_shell() {
    let sale = SaleV1 {
        existing: 0,
        cap: 11_000,
        minimum: 20_000,
        match_required: 80_000,
        matched: 80_000,
    };
    let bid = |id, quantity, price, held| BidV1 {
        id,
        quantity,
        price,
        held,
        expires_at: 5,
    };
    // Each settlement rounds down independently. One last unit is needed
    // after the 12,000 and 7,998 shells already offered.
    let last = bid(3, 1, 200, 2);
    let other = bid(4, 1, 200, 2);
    for [a, b] in [[last, other], [other, last]] {
        let bids = [bid(1, 6_000, 200, 12_000), bid(2, 4_999, 160, 7_999), a, b];
        let r = sale.clear(4, &bids).unwrap();
        assert_eq!((r.issued, r.offered), (11_000, 20_000));
        assert_eq!((r.fills[&3].issued, r.fills[&4].issued), (1, 0));
        assert_eq!((r.fills[&3].refund, r.fills[&4].refund), (0, 2));
        let short = SaleV1 {
            matched: 79_999,
            ..sale
        }
        .clear(4, &bids)
        .unwrap();
        assert_eq!(short.issued, 0);
        for bid in bids {
            assert_eq!(short.fills[&bid.id].refund, bid.held);
        }
    }
}

#[test]
fn i10_last_gross_unit_and_dated_slot_cannot_be_pledged_again() {
    // The gauge order competes with a second request for the final unit.
    // Committed order controls serial admission, not regenerated room after repayment.
    for requests in [[3_240, 1], [1, 3_240]] {
        let mut due = 0;
        for (index, proposed) in requests.into_iter().enumerate() {
            let schedule = project_schedule(
                0,
                3_240,
                &[DrawSlotV1 {
                    due,
                    proposed,
                    hard_cap: Some(3_240),
                }],
            );
            let remaining = reserve_room(3_240, 0, due, proposed);
            if index == 0 {
                assert_eq!(schedule, Ok(proposed));
                assert_eq!(remaining, Ok(3_240 - proposed));
                due += proposed;
            } else {
                assert_eq!(schedule, Err(RefusalV1::Limit));
                assert_eq!(remaining, Err(RefusalV1::Limit));
            }
        }
        assert_eq!(due, requests[0]);
        let paid = service(due, 360, 108, 5_000).unwrap();
        assert_eq!(paid.retired, due);
        assert_eq!(
            reserve_room(3_240, due, 0, requests[1]),
            Err(RefusalV1::Limit)
        );
    }
}

#[test]
fn i11_last_bid_unit_always_fills_the_existing_holder_first() {
    let sale = SaleV1 {
        existing: 1,
        cap: 1,
        minimum: 2,
        match_required: 0,
        matched: 0,
    };
    let a = BidV1 {
        id: 1,
        quantity: 1,
        price: 200,
        held: 2,
        expires_at: 5,
    };
    let b = BidV1 {
        id: 2,
        expires_at: 4,
        ..a
    };
    for bids in [[a, b], [b, a]] {
        let both = sale.clear(3, &bids).unwrap();
        assert_eq!((both.fills[&1].existing, both.fills[&2].issued), (1, 1));
        let last = sale.clear(4, &bids).unwrap();
        assert_eq!((last.fills[&1].existing_paid, last.issued), (2, 0));
        assert_eq!((last.fills[&1].refund, last.fills[&2].refund), (0, 2));
    }
}

#[test]
fn i14_tied_last_unit_is_independent_of_arrival_order() {
    let a = RequestV1 {
        id: 8,
        priority: PriorityV1::Running,
        amount: 80,
    };
    let b = RequestV1 { id: 9, ..a };
    for offers in [[a, b], [b, a]] {
        let fills = allocate(1, &offers).unwrap();
        assert_eq!((fills[&8], fills[&9]), (1, 0));
        assert_eq!(
            offers.iter().map(|r| r.amount - fills[&r.id]).sum::<u64>(),
            159
        );
        assert_eq!(allocate(0, &offers).unwrap().into_values().sum::<u64>(), 0);
    }
}

#[test]
fn i18_last_loss_authority_precedes_both_milestones() {
    let exposure = uncovered(500 + 300, 200);
    assert_eq!(exposure, 600);
    for requests in [[exposure, 1], [1, exposure]] {
        let mut reserved = 0;
        let mut draws = Vec::new();
        for request in requests {
            match reserve_room(600, 0, reserved, request) {
                Ok(left) => {
                    assert_eq!(left, 600 - request);
                    reserved += request;
                    if request == exposure {
                        draws.extend([500, 300]);
                    }
                }
                Err(e) => assert_eq!(e, RefusalV1::Limit),
            }
        }
        assert_eq!(reserved, requests[0]);
        if requests[0] == exposure {
            assert_eq!(draws, [500, 300]);
            let default = service(draws.iter().sum(), 0, 40, 200).unwrap();
            assert_eq!((default.unretired, default.fee_paid), (600, 0));
        } else {
            assert!(draws.is_empty());
            assert_eq!(reserve_room(600, 0, reserved, 0), Ok(599));
        }
    }
}

#[test]
fn g01_no_future_or_stale_evidence() {
    let x = report();
    assert_eq!(
        policy().quota(5, 20, CLEAR, None, None),
        Err(RefusalV1::Evidence)
    );
    for (bad, refusal) in [
        (
            ObservationV1 {
                publisher: [9; 32],
                ..x
            },
            RefusalV1::Unauthorized,
        ),
        (
            ObservationV1 {
                units: [3; 32],
                ..x
            },
            RefusalV1::Currency,
        ),
        (
            ObservationV1 {
                available_at: 21,
                ..x
            },
            RefusalV1::Pending,
        ),
        (
            ObservationV1 {
                available_at: 10,
                expires_at: 20,
                ..x
            },
            RefusalV1::Expired,
        ),
        (ObservationV1 { version: 0, ..x }, RefusalV1::Evidence),
        (
            ObservationV1 {
                disputed: true,
                ..x
            },
            RefusalV1::Conflict,
        ),
        (ObservationV1 { quarter: 5, ..x }, RefusalV1::Stale),
        (ObservationV1 { depth: 0, ..x }, RefusalV1::Capacity),
    ] {
        assert_eq!(policy().quota(5, 20, CLEAR, None, Some(&bad)), Err(refusal));
    }
    assert_eq!(trailing_output(100, 2, &[110, 120]), Ok(430));
    assert_eq!(
        trailing_output(100, 3, &[110, 120]),
        Err(RefusalV1::Evidence)
    );
    assert_eq!(coverage_factor(0, 10, None), Ok(BASIS));
    assert_eq!(coverage_factor(0, 10, Some(10_000)), Ok(0));
    assert_eq!(
        coverage_factor(100, 0, Some(0)),
        Err(RefusalV1::InvalidTerms)
    );
}

#[test]
fn g01_brake_boundaries_and_final_rounding() {
    for (gap, factor) in [
        (-199, 10000),
        (-200, 10000),
        (-201, 9987),
        (-999, 12),
        (-1000, 0),
        (-1001, 0),
    ] {
        assert_eq!(market_factor(gap, 200, 1000), Ok(factor));
    }
    assert!(!brake_active(false, 399, 400, 100));
    assert!(!brake_active(false, 400, 400, 100));
    assert!(brake_active(false, 401, 400, 100));
    assert!(brake_active(true, 301, 400, 100));
    assert!(!brake_active(true, 300, 400, 100));
    assert!(!brake_active(true, 299, 400, 100));
    let q = |p: PathPolicyV1, x| p.quota(5, 20, CLEAR, None, Some(&x)).unwrap();
    let base = q(policy(), report());
    assert_eq!((base.state, base.annual, base.budget), (CLEAR, 150, 37));
    assert_eq!(
        q(
            policy(),
            ObservationV1 {
                trailing: 0,
                ..report()
            }
        )
        .annual,
        0
    );
    let tripped = q(
        policy(),
        ObservationV1 {
            average_bp: 201,
            loss_bp: 1001,
            gap_bp: -600,
            realizable: 50,
            ..report()
        },
    );
    assert_eq!(tripped.budget, 2);
    assert!(tripped.state.inflation && tripped.state.loss);
    let special = PathPolicyV1 {
        target: 1015,
        coefficient_bp: 5000,
        floor_bp: 0,
        ..policy()
    };
    // 7.5 / 4 * 60% = 1.125, prematurely flooring 7.5 / 4 would give zero.
    assert_eq!(
        q(
            special,
            ObservationV1 {
                realizable: 60,
                ..report()
            }
        )
        .budget,
        1
    );
    let max = PathPolicyV1 {
        floor_bp: 10_000,
        cap_bp: 10_000,
        ..policy()
    };
    assert_eq!(
        q(
            max,
            ObservationV1 {
                trailing: u64::MAX,
                ..report()
            }
        )
        .budget,
        u64::MAX / 4
    );
}

#[test]
fn g02_future_schedules_never_assume_growth() {
    let slot = DrawSlotV1 {
        due: 50,
        proposed: 30,
        hard_cap: Some(80),
    };
    assert_eq!(project_schedule(0, 80, &[slot, slot]), Ok(60));
    assert_eq!(project_schedule(1, 80, &[slot]), Err(RefusalV1::Limit));
    assert_eq!(
        project_schedule(
            0,
            80,
            &[
                slot,
                DrawSlotV1 {
                    hard_cap: Some(79),
                    ..slot
                }
            ]
        ),
        Err(RefusalV1::Limit)
    );
    assert_eq!(project_schedule(0, 80, &[]), Err(RefusalV1::InvalidTerms));
    assert_eq!(quarter_close(u64::MAX, 1, 0), Err(RefusalV1::Overflow));
    assert_eq!(quarter_close(u64::MAX, 1, 1).unwrap().carry, u64::MAX);
}

#[test]
fn g02_delaying_the_first_issue_cannot_spend_unclosed_budgets() {
    let draw = |proposed| DrawSlotV1 {
        due: 0,
        proposed,
        hard_cap: Some(60),
    };
    // G02 third quarter. Even two intervening empty slots cannot clear the
    // actual 70 carried into a 50 budget at the time of approval.
    assert_eq!(
        project_schedule(70, 50, &[draw(0), draw(30)]),
        Err(RefusalV1::Limit)
    );
    assert_eq!(
        project_schedule(70, 50, &[draw(0), draw(0), draw(1)]),
        Err(RefusalV1::Limit)
    );
    // Fourth quarter. Exactly 40 fits the first positive slot. Later issues
    // retain the full budget, including after a second gap.
    assert_eq!(
        project_schedule(20, 60, &[draw(0), draw(41)]),
        Err(RefusalV1::Limit)
    );
    assert_eq!(
        project_schedule(20, 60, &[draw(0), draw(40), draw(60), draw(0), draw(60)]),
        Ok(160)
    );
}

#[test]
fn g02_prior_draws_can_increase_the_carry_before_a_delayed_start() {
    let slot = |due, proposed| DrawSlotV1 {
        due,
        proposed,
        hard_cap: None,
    };
    // 20 carried plus 75 already due against 60 leaves 35. With another
    // 5 due at the first issue, 20 fits. The original 20 is not added twice.
    assert_eq!(
        project_schedule(20, 60, &[slot(75, 0), slot(5, 20), slot(0, 60)]),
        Ok(80)
    );
    assert_eq!(
        project_schedule(20, 60, &[slot(75, 0), slot(5, 21)]),
        Err(RefusalV1::Limit)
    );
    let capped = DrawSlotV1 {
        hard_cap: Some(74),
        ..slot(75, 0)
    };
    assert_eq!(
        project_schedule(20, 60, &[capped, slot(5, 20)]),
        Err(RefusalV1::Limit)
    );
    assert_eq!(
        project_schedule(u64::MAX, 1, &[slot(2, 0), slot(0, 1)]),
        Err(RefusalV1::Overflow)
    );
}

#[test]
fn g03_paid_costs_and_protection() {
    let paid = PaidCostV1 {
        paid: 125,
        sponsored: 25,
        own: 20,
        funded: 0,
        first_loss: 8,
        purpose: CostPurposeV1::Production,
    };
    let cap = |cost: PaidCostV1| cost.capacity(2000, 1000, 8000);
    assert_eq!(cap(paid), Ok(80));
    assert_eq!(cap(PaidCostV1 { funded: 20, ..paid }), Ok(60));
    assert_eq!(
        cap(PaidCostV1 {
            first_loss: 7,
            ..paid
        }),
        Ok(70)
    );
    assert_eq!(cap(PaidCostV1 { own: 19, ..paid }), Ok(0));
    assert_eq!(
        cap(PaidCostV1 {
            sponsored: 125,
            own: 0,
            ..paid
        }),
        Ok(0)
    );
    for purpose in [
        CostPurposeV1::ExistingAsset,
        CostPurposeV1::Consumption,
        CostPurposeV1::Refinancing,
    ] {
        assert_eq!(cap(PaidCostV1 { purpose, ..paid }), Ok(0));
    }
}

#[test]
fn g05_full_and_separately_authorized_split() {
    let split = RetirementV1::Split {
        reward_bp: 1500,
        purchase_bp: 100,
    };
    let purchase = Some(PhoenixFillV1 {
        spent: 1,
        retired: 3,
    });
    assert_eq!(
        retire_principal(100, RetirementV1::Full, None)
            .unwrap()
            .retired,
        100
    );
    assert_eq!(
        retire_principal(100, RetirementV1::Full, purchase),
        Err(RefusalV1::Unauthorized)
    );
    assert_eq!(
        retire_principal(100, split, purchase),
        Ok(RetirementReceiptV1 {
            retired: 84,
            reward: 15,
            purchase
        })
    );
    assert_eq!(retire_principal(100, split, None).unwrap().retired, 85);
    assert_eq!(retire_principal(0, split, None).unwrap().reward, 0);
    assert_eq!(retire_principal(99, split, purchase), Err(RefusalV1::Limit));
}

#[test]
fn g06_operating_cash_only_after_four_clean_closes() {
    let reserve = ImportReserveV1 {
        operating: 30,
        owner: 120,
        ordinary: 100,
        ceiling: 150,
        outside: 1,
        xor: 1,
        expires_at: 8,
    };
    let mut closes: Vec<_> = (1..=5)
        .map(|quarter| ImportCloseV1 {
            quarter,
            imports: 100,
            outward: 100,
            capacity: 140,
            missed: 0,
            diverted: false,
            draw: 0,
            owner_proceeds: 5,
        })
        .collect();
    assert_eq!(reserve.release(3, &closes[..3]).unwrap().released, 0);
    let release = reserve.release(4, &closes[..4]).unwrap();
    assert_eq!((release.released, release.target), (30, 100));
    closes[4].draw = 1;
    let after = ImportReserveV1 {
        operating: 0,
        ..reserve
    }
    .release(5, &closes)
    .unwrap();
    assert_eq!(
        after,
        ImportReleaseV1 {
            target: 150,
            released: 0,
            gap: 30
        }
    );
    closes[4].draw = 0;
    closes[4].capacity = 119;
    assert_eq!(reserve.release(5, &closes).unwrap().released, 0);
    assert_eq!(reserve.release(8, &closes), Err(RefusalV1::Expired));
    assert_eq!(reserve.release(5, &closes[1..]), Err(RefusalV1::Stale));
}

#[test]
fn g06_exit_age_cash_equity_and_hysteresis() {
    let earlier = ExitV1 {
        id: 2,
        requested_at: 1,
        amount: 50,
        settled: 0,
    };
    let later = ExitV1 {
        id: 1,
        requested_at: 2,
        ..earlier
    };
    let book = settle_exits(10, 60, &[later, earlier]).unwrap();
    assert_eq!(
        (book[0].settled, book[1].settled, book[1].requested_at),
        (50, 10, 2)
    );
    assert_eq!(settle_exits(10, 0, &book).unwrap(), book);
    assert_eq!(
        settle_exits(10, 5, &[earlier, earlier]),
        Err(RefusalV1::Duplicate)
    );
    let terms = ReserveTermsV1 {
        junior_floor: 100,
        junior_buffer: 10,
        cash_floor: 30,
        cash_buffer: 10,
        protection_floor: 5,
        recovery_closes: 2,
        yellow_bp: 5000,
    };
    let pool = CapitalV1 {
        cash: 300,
        earmarks: 50,
        marked: 50,
        senior: 100,
        arrears: 10,
        coupon: 9,
        queued: 40,
        protection: 5,
        surplus: 90,
        import_gap: 0,
        healthy: true,
        resolution: false,
    };
    let assess = |x: CapitalV1| x.assess(terms, RegimeV1::Green, 0, &[0, 0, 4, 0]).unwrap();
    let r = assess(pool);
    assert_eq!((r.equity, r.liquid, r.projected_exits), (190, 191, 51));
    assert_eq!((r.headroom, r.distributable), (30, 30));
    assert_eq!(assess(CapitalV1 { marked: 35, ..pool }).headroom, 15);
    assert_eq!(assess(CapitalV1 { marked: 20, ..pool }).headroom, 0);
    assert_eq!(assess(CapitalV1 { surplus: 0, ..pool }).distributable, 0);
    for blocked in [
        CapitalV1 {
            import_gap: 1,
            ..pool
        },
        CapitalV1 {
            protection: 4,
            ..pool
        },
        CapitalV1 {
            healthy: false,
            ..pool
        },
        CapitalV1 {
            senior: 500,
            ..pool
        },
        CapitalV1 {
            queued: 250,
            ..pool
        },
    ] {
        let r = assess(blocked);
        assert_eq!((r.credit_bp, r.headroom, r.distributable), (0, 0, 0));
    }
    assert_eq!(
        pool.assess(terms, RegimeV1::Red, 1, &[1]).unwrap().regime,
        RegimeV1::Red
    );
    assert_eq!(
        pool.assess(terms, RegimeV1::Red, 2, &[1]).unwrap().regime,
        RegimeV1::Green
    );
}

#[test]
fn g01_malformed_policy_is_rejected_before_any_observation() {
    assert_eq!(policy().validate(), Ok(()));
    for bad in [
        PathPolicyV1 {
            units: [0; 32],
            ..policy()
        },
        PathPolicyV1 {
            publisher: [0; 32],
            ..policy()
        },
        PathPolicyV1 {
            floor_bp: 3001,
            ..policy()
        },
        PathPolicyV1 {
            cut_bp: 10001,
            ..policy()
        },
        PathPolicyV1 {
            pause_bp: 200,
            ..policy()
        },
        PathPolicyV1 {
            coverage_target_bp: Some(0),
            ..policy()
        },
    ] {
        assert_eq!(bad.validate(), Err(RefusalV1::InvalidTerms));
        assert_eq!(
            bad.quota(5, 20, CLEAR, None, None),
            Err(RefusalV1::InvalidTerms)
        );
    }
}

#[test]
fn g06_capital_is_a_fifth_factor_before_rounding() {
    let mut p = policy();
    let mut x = report();
    // A quota of 1.875 times 60% exposes any premature minor-unit rounding.
    p.floor_bp = 0;
    p.target = 1015;
    p.coefficient_bp = 5000;
    p.reserves.yellow_bp = 6000;
    x.capital.senior = 1450;
    let q = p.quota(5, 20, CLEAR, None, Some(&x)).unwrap();
    assert_eq!((q.reserves.result.regime, q.budget), (RegimeV1::Yellow, 1));
    roundtrip(q.reserves);
    // An FX-target exemption does not waive junior solvency or domestic liquidity.
    p.coverage_target_bp = None;
    x.capital.import_gap = 1;
    let q = p.quota(5, 20, CLEAR, None, Some(&x)).unwrap();
    assert_eq!((q.reserves.result.regime, q.budget), (RegimeV1::Red, 0));
    x.capital.import_gap = 0;
    x.capital.senior = u64::MAX;
    let q = p.quota(5, 20, CLEAR, None, Some(&x)).unwrap();
    assert_eq!((q.reserves.result.regime, q.budget), (RegimeV1::Black, 0));
    assert!(q.reserves.result.equity < 0);
    p.reserves.recovery_closes = 0;
    assert_eq!(p.validate(), Err(RefusalV1::InvalidTerms));
}
