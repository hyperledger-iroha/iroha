//! Independent Rust projections of the island and guidance vectors. The expected
//! object is never visible to the calculation. Compare complete Norito JSON values
//! to catch extra fields, missing nulls and numeric substitutions for booleans.
use std::sync::OnceLock;

use norito::{json, json::Value};

use super::{RefusalV1, guidance::*};

fn cases() -> &'static Value {
    static VECTORS: OnceLock<Value> = OnceLock::new();
    VECTORS.get_or_init(|| {
        norito::json::from_str(include_str!(
            "../../../../../fixtures/governance/parliament_economics_v1.json"
        ))
        .expect("P12 numerical examples")
    })
}

struct Given<'a>(&'a Value);

impl Given<'_> {
    fn n(&self, key: &str) -> u64 {
        self.0[key]
            .as_u64()
            .unwrap_or_else(|| panic!("invalid {key}"))
    }

    fn list(&self, key: &str) -> Vec<u64> {
        norito::json::from_value(self.0[key].clone()).expect("array of amounts")
    }

    fn flags(&self, key: &str) -> Vec<bool> {
        norito::json::from_value(self.0[key].clone()).expect("array of flags")
    }

    fn pairs(&self, key: &str) -> Vec<[bool; 2]> {
        norito::json::from_value::<Vec<Vec<bool>>>(self.0[key].clone())
            .expect("pairs of flags")
            .into_iter()
            .map(|pair| pair.try_into().expect("two flags"))
            .collect()
    }
}

fn check(id: &str, project: fn(&Given<'_>) -> Value) {
    let case = &cases()[id];
    let result = project(&Given(&case["given"]));
    assert_eq!(result, case["expect"], "{id}");
}

#[test]
fn numerical_fixture_coverage() {
    let keys: std::collections::BTreeSet<_> = (1..=18)
        .map(|n| format!("I{n:02}"))
        .chain((1..=3).map(|n| format!("G{n:02}")))
        .collect();
    assert_eq!(keys, cases().as_object().unwrap().keys().cloned().collect());
}

#[test]
fn g04_recompute_every_purchasing_pair_without_netting_away_withdrawals() {
    use iroha_primitives::numeric::{Numeric, Quantity};

    // The prior policy has a reported flag only. For the revised policy
    // recompute every predicate before comparing its recorded flag.
    let mut rows =
        include_str!("../../../../../fixtures/governance/parliament_purchase_study_v1.tsv").lines();
    assert_eq!(
        rows.next().unwrap(),
        concat!(
            "sample\tseed\tprevious_passed\tgdp_change_pct\tpower_change_pct\tfx_change_pp\t",
            "earnings_change_usd\tunpaid_imports_usd\tmin_equity_xor\tdelayed_exits_xor\t",
            "open_exits_xor\toldest_open_quarters\tunrestricted_min_equity_xor\tpassed"
        )
    );
    let mut paired = [[[0; 2]; 2]; 2];
    let mut open = [0; 2];
    let mut new_exits = [0; 2];
    let mut owed = [Quantity::zero(), Quantity::zero()];
    let mut cleared = Vec::new();
    let mut wiped = 0;
    let mut exceptions = Vec::new();
    for i in 0..1280 {
        let record: [&str; 14] = rows
            .next()
            .unwrap()
            .split('\t')
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        let [
            sample,
            seed,
            previous,
            gdp,
            power,
            fx,
            earnings,
            unpaid,
            equity,
            delayed,
            pending,
            age,
            unrestricted,
            flag,
        ] = record;
        let seed = seed.parse::<u32>().unwrap();
        assert_eq!(seed, 178001 + (i / 256) * 1000 + i % 256);
        let unseen = seed >= 182001;
        let group = usize::from(unseen);
        assert_eq!(sample, if unseen { "unseen" } else { "earlier" });
        let positive = |s: &str| s.parse::<Numeric>().unwrap() > Numeric::zero();
        let conditions = [
            positive(gdp),
            positive(power),
            positive(fx),
            positive(earnings),
            unpaid.parse::<Quantity>().unwrap().is_zero(),
            positive(equity),
        ];
        let passed = conditions.iter().all(|&ok| ok);
        assert_eq!(passed, flag.parse::<bool>().unwrap(), "seed {seed}");
        paired[group][usize::from(previous.parse::<bool>().unwrap())][usize::from(passed)] += 1;
        if unseen && !passed {
            for (key, ok) in ["GDP", "power", "FX", "earnings", "imports", "equity"]
                .into_iter()
                .zip(conditions)
            {
                if !ok {
                    exceptions.push((seed, key));
                }
            }
        }
        let pending = pending.parse::<Quantity>().unwrap();
        let delayed = delayed.parse::<Quantity>().unwrap();
        assert!(pending <= delayed, "seed {seed}");
        let age = age.parse::<u32>().unwrap();
        assert!(age == 0 || !pending.is_zero());
        if !pending.is_zero() {
            open[group] += 1;
            // Requests placed on the last close already count as liabilities.
            if age == 0 {
                new_exits[group] += 1;
            }
            owed[group] = owed[group].checked_add(&pending).unwrap();
        } else if !delayed.is_zero() {
            cleared.push(seed);
        }
        if !positive(unrestricted) {
            wiped += 1;
        }
    }
    assert!(rows.next().is_none());
    assert_eq!(paired, [[[8, 10], [3, 1003]], [[2, 0], [2, 252]]]);
    assert_eq!(
        exceptions,
        [
            (182003, "power"),
            (182017, "power"),
            (182154, "power"),
            (182226, "FX")
        ]
    );
    assert_eq!(open, [46, 14]);
    assert_eq!(new_exits, [5, 4]);
    assert_eq!(
        owed,
        ["10367292.2182", "1431815.1631"].map(|s| s.parse::<Quantity>().unwrap())
    );
    assert_eq!(cleared, [178051]);
    assert_eq!(wiped, 15);
}

#[test]
fn i01_repricing() {
    check("I01", |x| {
        let monthly = x.n("monthly_boxes") * x.n("new_yen");
        let annual = 12 * x.n("monthly_boxes") * (x.n("old_yen") - x.n("new_yen"));
        json!({"new_monthly_yen":monthly, "annual_savings_yen":annual, "new_builds":(x.n("new_builds"))})
    });
}

#[test]
fn i02_performance_loss() {
    check("I02", |x| {
        let rows = x
            .list("loss_yen")
            .into_iter()
            .map(|loss| {
                let r = performance_loss(
                    loss,
                    x.n("warranty_yen"),
                    x.n("shared_layer_yen"),
                    x.n("pool_percent") * 100,
                )
                .unwrap();
                vec![r.installer, r.pool, r.lender]
            })
            .collect::<Vec<_>>();
        json!({"installer_pool_lender_yen":rows})
    });
}

#[test]
fn i03_marginal_crossings() {
    check("I03", |x| {
        let paid = x.n("paid_yen");
        let count = x.n("boardings");
        let additional: Vec<_> = x
            .list("would_travel")
            .into_iter()
            .map(|n| count - n)
            .collect();
        let costs: Vec<_> = additional.iter().map(|&n| paid.checked_div(n)).collect();
        json!({"additional":additional, "per_boarding_yen":(paid / count), "per_additional_yen":costs})
    });
}

#[test]
fn i04_foreign_collections() {
    check("I04", |x| {
        let principal = x.n("advanced_yen");
        let collected = x.n("collected_yen");
        let cost_per_hundred = mul_ceil(principal, 100 + x.n("price_rise_percent"), 100).unwrap();
        let retired = mul_floor(collected, 100, cost_per_hundred).unwrap();
        let mut burns = Vec::new();
        let mut remaining = Vec::new();
        let mut unspent = Vec::new();
        let due = loan_shortfall(principal, 0, collected).unwrap().principal;
        for bid in x.flags("bid_available") {
            // The example explicitly assumes settlement of the entire repurchase.
            let burn = bid.then_some(BurnV1 {
                spent: collected,
                retired,
            });
            let r = foreign_recovery(principal, 100, collected, burn).unwrap();
            assert_eq!(r.due, due);
            burns.push(r.retired);
            remaining.push(100 - r.retired);
            unspent.push(r.unspent);
        }
        json!({"yen_principal_due":due, "retired_percent":burns, "unretired_percent":remaining, "unspent_yen":unspent})
    });
}

#[test]
fn i05_egg_order() {
    check("I05", |x| {
        let loss = loan_shortfall(
            x.n("cost_yen") - x.n("merchant_yen"),
            x.n("fee_yen"),
            x.n("collections_yen"),
        )
        .unwrap();
        json!({"principal_loss_yen":(loss.principal), "contract_shortfall_yen":(loss.contractual)})
    });
}

#[test]
fn i06_shipyard() {
    check("I06", |x| {
        let private = x.n("yards") * x.n("per_yard_yen");
        let public = uncovered(x.n("required_yen"), private);
        assert!(public <= x.n("public_cap_yen"));
        let expected: Vec<_> = x
            .list("success_percent")
            .into_iter()
            .map(|p| {
                i64::try_from(mul_floor(private + public, p, 100).unwrap()).unwrap()
                    - i64::try_from(x.n("project_cost_yen")).unwrap()
            })
            .collect();
        json!({"private_yen":private,"public_needed_yen":public,"expected_net_yen":expected})
    });
}

#[test]
fn i07_discounted_receivable() {
    check("I07", |x| {
        let gap = uncovered(x.n("invoice_yen"), x.n("advance_yen"));
        let shells = mul_ceil(gap, 1, x.n("yen_per_shell")).unwrap();
        json!({"short_yen":gap, "short_shells":shells})
    });
}

fn bid(id: u64, quantity: u64, price: u64) -> BidV1 {
    BidV1 {
        id,
        quantity,
        price,
        held: mul_ceil(quantity, price, 100).unwrap(),
        expires_at: 10,
    }
}

#[test]
fn i08_primary_sale() {
    check("I08", |x| {
        let mut offers = Vec::new();
        let mut issues = Vec::new();
        let prices = x.list("second_hundredths");
        let matches = x.list("matched_shells");
        assert_eq!(prices.len(), matches.len());
        for (price, matched) in prices.into_iter().zip(matches) {
            let sale = SaleV1 {
                existing: 0,
                cap: x.n("issuance_cap_xor"),
                minimum: x.n("minimum_shells"),
                match_required: x.n("match_required_shells"),
                matched,
            };
            let a = bid(1, x.n("first_xor"), x.n("first_hundredths"));
            let b = bid(2, x.n("second_xor"), price);
            let r = sale.clear(1, &[a, b]).unwrap();
            assert_eq!(r, sale.clear(1, &[b, a]).unwrap());
            for b in [a, b] {
                let f = r.fills[&b.id];
                assert_eq!(f.paid + f.refund, b.held);
            }
            offers.push(r.offered);
            issues.push(r.issued);
        }
        json!({"net_offered_shells":offers,"issue_xor":issues})
    });
}

#[test]
fn i09_public_purchase() {
    check("I09", |x| {
        let gap = uncovered(x.n("quote_yen"), x.n("orders_yen") + x.n("fund_yen"));
        let required: Vec<_> = x
            .flags("buyback_required")
            .into_iter()
            .map(|b| if b { gap } else { 0 })
            .collect();
        let no_burn = foreign_recovery(0, x.n("accepted_xor"), 0, None).unwrap();
        json!({"gap_yen":gap,"additional_yen_needed":required,"automatic_retirement_xor":(no_burn.retired)})
    });
}

#[test]
fn i10_gauges() {
    check("I10", |x| {
        let junior = x.n("junior_xor");
        let issued = x.n("advance_xor") - junior;
        let terms: Vec<_> = x
            .list("terms_days")
            .into_iter()
            .map(|t| (1..=x.n("term_cap_days")).contains(&t))
            .collect();
        let paid = service(issued, junior, x.n("fee_xor"), x.n("order_xor")).unwrap();
        let bad = service(issued, junior, x.n("fee_xor"), x.n("recovery_xor")).unwrap();
        assert_eq!(bad.fee_paid, 0);
        let success = vec![
            paid.retired,
            paid.junior_repaid + paid.fee_paid,
            paid.producer,
        ];
        let failure = vec![bad.retired, bad.junior_loss, bad.unretired];
        json!({"term_allowed":terms, "success_burn_junior_producer_xor":success, "failure_burn_junior_loss_residual_xor":failure})
    });
}

#[test]
fn i11_existing_holders_first() {
    check("I11", |x| {
        let b = bid(1, x.n("bid_xor"), x.n("price_hundredths"));
        let sale = SaleV1 {
            existing: x.n("existing_first_xor"),
            cap: b.quantity,
            minimum: x.n("required_shells"),
            match_required: 0,
            matched: 0,
        };
        let r = sale.clear(1, &[b]).unwrap();
        let paid = r.fills[&b.id].existing_paid;
        assert_eq!(paid + r.fills[&b.id].refund, b.held);
        let gap = uncovered(sale.minimum, r.offered);
        json!({"existing_paid_shells":paid,"remaining_bid_shells":(r.offered),"primary_short_shells":gap,"new_issue_xor":(r.issued)})
    });
}

#[test]
fn i12_selection_bias() {
    check("I12", |x| {
        let bank = x.n("bank_available");
        let expectation = |n| {
            let fraction = x.n("seats") * bank;
            assert_eq!(fraction % n, 0);
            fraction / n
        };
        let full = expectation(x.n("citizens"));
        let available = expectation(bank + x.n("others_available"));
        let sponsored = x.n("subscriptions_xor") / x.n("illustrative_bond_xor");
        json!({"expected_bank_full":full,"expected_bank_available":available,"sponsored_places":sponsored})
    });
}

#[test]
fn i13_local_and_common_consent() {
    check("I13", |x| {
        let gap = uncovered(
            x.n("invoice_crowns"),
            x.n("substituted_crowns") + x.n("shipping_crowns"),
        );
        let both: Vec<_> = x
            .pairs("separate_authorities")
            .into_iter()
            .map(|[local, common]| local && common)
            .collect();
        json!({"outside_gap_crowns":gap, "still_due_shells":(x.n("local_shells")), "authority_complete":both})
    });
}

#[test]
fn i14_proportional_rationing() {
    check("I14", |x| {
        let price = x.n("shells_per_xor");
        let owner = x.n("owner_offer_xor");
        let book = [
            RequestV1 {
                id: 0,
                priority: PriorityV1::Running,
                amount: owner,
            },
            RequestV1 {
                id: 1,
                priority: PriorityV1::Running,
                amount: x.n("offered_xor") - owner,
            },
        ];
        let grants = allocate(x.n("available_shells") / price, &book).unwrap();
        let total: u64 = grants.values().sum();
        let sold = grants[&0];
        json!({"total_fill_xor":total, "owner_fill_xor":sold, "owner_paid_shells":(sold * price), "owner_remaining_xor":(owner - sold)})
    });
}

#[test]
fn i15_no_double_offset() {
    check("I15", |x| {
        let invoice = x.n("invoice_xor");
        let due: Vec<_> = x
            .pairs("accepted_unassigned")
            .into_iter()
            .map(|[accepted, unassigned]| {
                let claim = OffsetV1 {
                    id: 1,
                    value: x.n("parts_xor"),
                    allowance: x.n("time_adjustment_xor"),
                    accepted,
                    unassigned,
                };
                assert_eq!(
                    net_invoice(invoice, &[claim, claim]),
                    Err(RefusalV1::Duplicate)
                );
                net_invoice(invoice, &[claim]).unwrap()
            })
            .collect();
        let issue = due.iter().map(|v| v.saturating_sub(invoice)).sum::<u64>();
        json!({"remaining_invoice_xor":due, "new_issue_xor":issue})
    });
}

#[test]
fn i16_loss_exchange() {
    check("I16", |x| {
        let retired = x
            .list("retirements_xor")
            .into_iter()
            .map(|p| {
                retire_principal(p, RetirementV1::Full, None)
                    .unwrap()
                    .retired
            })
            .sum::<u64>();
        let loss = x.n("issued_xor").checked_sub(retired).unwrap();
        let limit = x.n("loss_limit_xor");
        let prior = x.n("prior_xor");
        let reserved = x.n("reserved_xor");
        let before = reserve_room(limit, prior, reserved, 0).unwrap();
        assert!(loss <= reserved);
        let after = reserve_room(limit, prior + loss, 0, 0).unwrap();
        let allowed: Vec<_> = x
            .list("next_exposures_xor")
            .into_iter()
            .map(|n| reserve_room(after, 0, 0, n).is_ok())
            .collect();
        let mut used = 0;
        let mut ordered = Vec::new();
        for n in x.list("ordered_requests_xor") {
            match reserve_room(after, 0, used, n) {
                Ok(_) => {
                    used += n;
                    ordered.push(n);
                }
                Err(RefusalV1::Limit) => ordered.push(0),
                Err(e) => panic!("wrong reservation refusal {e:?}"),
            }
        }
        json!({"unretired_xor":loss,"before_close_xor":before,"after_close_xor":after,"individually_allowed":allowed,"ordered_reservations_xor":ordered,"unreserved_xor":(after - used)})
    });
}

#[test]
fn i17_wind_down() {
    check("I17", |x| {
        let close = |amount| {
            wind_down(
                x.n("balance_xor"),
                x.n("custody_xor"),
                x.n("contracts_xor"),
                x.n("wind_down_xor"),
                amount,
            )
            .unwrap()
        };
        let free = close(0).free;
        let consent = x.0["assent_to_transfer"].as_bool().unwrap();
        let transferable = close(if consent { free } else { 0 }).transferable;
        json!({"unencumbered_xor":free, "transferable_xor":transferable})
    });
}

#[test]
fn i18_six_samples() {
    check("I18", |x| {
        let deposits = x.n("boats") * x.n("per_boat_xor");
        let own = x.n("owner_xor");
        let draws = vec![x.n("samples_xor") - own - deposits, x.n("test_xor")];
        let amount: u64 = draws.iter().sum();
        let lock = x.n("locked_first_loss_xor");
        let exposure = uncovered(amount, lock);
        let granted: Vec<_> = x
            .list("loss_room_xor")
            .into_iter()
            .map(|room| {
                if reserve_room(room, 0, 0, exposure).is_ok() {
                    amount
                } else {
                    0
                }
            })
            .collect();
        let paid = x.n("order_xor") - deposits - x.n("additional_cost_xor");
        let success = service(amount, 0, x.n("fee_xor"), paid).unwrap();
        let failure = service(amount, 0, x.n("fee_xor"), lock).unwrap();
        let dealer = x.n("samples_xor") - x.n("supplier_keeps_xor");
        let net = i64::try_from(i128::from(success.producer) - i128::from(own)).unwrap();
        json!({"maximum_uncovered_xor":exposure,"approved_issuance_xor":granted,"approved_draws_xor":draws,"firm_dealer_bid_xor":dealer,"success_residual_xor":(success.producer),"owner_net_xor":net,"failure_remaining_supply_xor":(failure.unretired)})
    });
}

#[test]
fn g01_economic_brakes() {
    check("G01", |x| {
        let path = mul_floor(
            x.n("target") - x.n("trailing"),
            x.n("coefficient_percent"),
            100,
        )
        .unwrap();
        let mut on = false;
        let mut states = Vec::new();
        let get = |key| u32::try_from(x.n(key)).unwrap();
        for v in x.list("inflation_bp") {
            on = brake_active(
                on,
                i64::try_from(v).unwrap(),
                get("ceiling_bp").into(),
                get("band_bp"),
            );
            states.push(on);
        }
        let gaps: Vec<i32> = norito::json::from_value(x.0["gap_bp"].clone()).unwrap();
        let factors: Vec<_> = gaps
            .into_iter()
            .map(|g| market_factor(g, get("brake_start_bp"), get("pause_bp")).unwrap())
            .collect();
        let coverage = coverage_factor(x.n("reserve"), x.n("required"), Some(10_000)).unwrap();
        json!({"path_before_clamp":path,"brake_active":states,"xor_factor_bp":factors,"coverage_factor_bp":coverage})
    });
}

#[test]
fn g02_precommitted_draws() {
    check("G02", |x| {
        let budgets = x.list("budgets_xor");
        let draws = x.list("committed_due_xor");
        assert_eq!(budgets.len(), draws.len());
        let mut debt = 0;
        let mut overshoots = Vec::new();
        let mut rooms = Vec::new();
        for (budget, due) in budgets.into_iter().zip(draws) {
            let close = quarter_close(debt, due, budget).unwrap();
            debt = close.carry;
            overshoots.push(debt);
            rooms.push(close.available);
        }
        json!({"overshoot_xor":overshoots,"room_before_new_approvals_xor":rooms})
    });
}

#[test]
fn g03_working_capital_first() {
    check("G03", |x| {
        let purposes: Vec<String> = norito::json::from_value(x.0["purposes"].clone()).unwrap();
        let amounts = x.list("requests_xor");
        assert_eq!(purposes.len(), amounts.len());
        let requests: Vec<_> = amounts
            .into_iter()
            .zip(purposes)
            .enumerate()
            .map(|(i, (amount, purpose))| {
                let priority = match purpose.as_str() {
                    "running" => PriorityV1::Running,
                    "plant" => PriorityV1::Plant,
                    _ => panic!("unknown purpose"),
                };
                RequestV1 {
                    id: i as u64,
                    priority,
                    amount,
                }
            })
            .collect();
        let grants: Vec<_> = x
            .list("backed_capacity_xor")
            .into_iter()
            .map(|limit| {
                let allocation = allocate(limit, &requests).unwrap();
                allocation.into_values().collect::<Vec<_>>()
            })
            .collect();
        json!({"grants_xor":grants})
    });
}
