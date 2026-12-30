//! Shared synthetic examples. Replay every cash movement and restart from
//! canonical receipts, or use the productive close directly for reported assets.

use std::sync::OnceLock;

use norito::{json, json::Value};

use super::*;

fn examples() -> &'static Value {
    static DATA: OnceLock<Value> = OnceLock::new();
    DATA.get_or_init(|| {
        norito::json::from_str(include_str!(
            "../../../../../../../../fixtures/governance/parliament_reserve_examples_v1.json"
        ))
        .expect("G05 and G06 numerical examples")
    })
}

fn amount(g: &Value, key: &str) -> u64 {
    g[key].as_u64().unwrap_or_else(|| panic!("invalid {key}"))
}

fn outcomes(case: &Value, project: impl FnOnce(&Value) -> Value) {
    assert_eq!(project(&case["given"]), case["expect"]);
}

fn collections(b: &PhoenixReplayV1) -> Value {
    let f = b.flows();
    json!({
        "collected_xor": (f.collected), "retired_xor": (f.retired),
        "reward_xor": (f.reward), "spent_xor": (f.purchased),
        "retired_phoenix": (f.certificates), "stake_lost_xor": (f.stake_lost),
        "uncovered_xor": (f.uncovered), "protection_xor": (b.capital().unwrap().protection)
    })
}

#[test]
fn g05_retirement_and_default() {
    outcomes(&examples()["G05"], |g| {
        let principal = amount(g, "principal_xor");
        let due = amount(g, "due");
        let borrow = |retirement| {
            let mut b = book(
                PhoenixTermsV1 {
                    retirement,
                    ..terms()
                },
                100,
            );
            assert_eq!(b.capital().unwrap().protection, amount(g, "protection_xor"));
            accepted(
                &mut b,
                7,
                Back {
                    principal,
                    stake: amount(g, "stake_xor"),
                    due,
                    fee: 8,
                },
            );
            b
        };
        let mut full = borrow(RetirementV1::Full);
        let mut split = borrow(RetirementV1::Split {
            reward_bp: amount(g, "reward_bp").try_into().unwrap(),
            purchase_bp: amount(g, "purchase_bp").try_into().unwrap(),
        });
        let mut unfilled = split.clone();
        let mut write_off = split.clone();
        let buy = Repay {
            loan: 7,
            amount: principal,
            fill: Some(PhoenixFillV1 {
                spent: amount(g, "fill_xor"),
                retired: amount(g, "fill_phoenix"),
            }),
        };
        let before = full.clone();
        let error = full.apply(entry(&full, 8, buy)).unwrap_err();
        assert_eq!(error, R::Unauthorized);
        assert_eq!(full, before);
        accepted(&mut full, 8, repayment(7, principal, 0));
        accepted(&mut split, 8, buy);
        accepted(&mut unfilled, 8, repayment(7, principal, 0));
        for q in 2..=due {
            accepted(&mut write_off, 10 + q, close(q));
        }
        refused(&mut write_off, 8, WriteOff { loan: 7 }, R::Pending);
        accepted(&mut write_off, 11 + due, close(due + 1));
        accepted(&mut write_off, 8, WriteOff { loan: 7 });
        json!({
            "fill_under_full": (format!("{error:?}")),
            "full": (collections(&full)), "split": (collections(&split)),
            "unfilled": (collections(&unfilled)), "write_off": (collections(&write_off))
        })
    });
}

#[test]
fn g06_aged_queue() {
    outcomes(&examples()["G06"]["queue"], |g| {
        let t = PhoenixTermsV1 {
            coupon_bp: amount(g, "coupon_bp").try_into().unwrap(),
            exit_age: amount(g, "exit_age"),
            ..terms()
        };
        let mut b = book(t, 100);
        assert_eq!(b.flows().senior, amount(g, "senior_xor"));
        assert_eq!(b.flows().junior, amount(g, "junior_xor"));
        let funded = amount(g, "funded_xor");
        accepted(
            &mut b,
            7,
            Fund {
                senior: 0,
                junior: funded,
                paid: funded,
                sponsored: 0,
                due: 12,
                fee: 5,
            },
        );
        let maturity = amount(g, "maturity");
        let requests = g["requests"].as_array().unwrap();
        let exit = |item: &Value| Exit {
            deposit: 1,
            amount: amount(item, "amount"),
        };
        refused(&mut b, 8, exit(&requests[0]), R::Pending);
        accepted(&mut b, 8, close(maturity));
        for request in requests {
            accepted(&mut b, amount(request, "id"), exit(request));
        }
        let repaid_at = amount(g, "repaid_at");
        let mut rows = Vec::new();
        for q in maturity + 1..=repaid_at {
            if q == repaid_at {
                refused(
                    &mut b,
                    99,
                    Back {
                        principal: 30,
                        stake: 20,
                        due: 12,
                        fee: 0,
                    },
                    R::Closed,
                );
                accepted(&mut b, 99, repayment(7, funded, 0));
            }
            let r = accepted(&mut b, 100 + q, close(q));
            let c = b.capital().unwrap();
            let settled: Vec<_> = b.exits().iter().map(|x| vec![x.id, x.settled]).collect();
            let age = b
                .exits()
                .iter()
                .filter(|x| x.amount > x.settled)
                .map(|x| q - x.requested_at)
                .max()
                .unwrap_or(0);
            rows.push(json!({
                "quarter": q, "settled_by_id": settled, "age": age, "cash": (c.cash),
                "arrears": (c.arrears), "queued": (c.queued),
                "projected_exits": (r.projected_exits), "equity": (i64::try_from(r.equity).unwrap()),
                "liquid": (r.liquid), "regime": (format!("{:?}", r.regime)), "credit_bp": (r.credit_bp)
            }));
        }
        Value::Array(rows)
    });
}

fn import_stress(g: &Value, incident: &Value) -> Value {
    let t = PhoenixTermsV1 {
        ordinary: amount(g, "ordinary_xor"),
        ceiling: amount(g, "ceiling_xor"),
        ..terms()
    };
    let mut b = book(t, amount(incident, "owner_xor"));
    let quarter = amount(incident, "quarter");
    let missed = amount(incident, "unpaid");
    let draw = amount(incident, "draw");
    let expired = incident["expired"].as_bool().unwrap();
    let report = |q, draw| Close {
        report: ImportCloseV1 {
            quarter: q,
            imports: amount(g, "invoice"),
            outward: amount(g, "outward"),
            capacity: amount(g, "capacity"),
            // No cure is reported. Each new observation still names unpaid bills.
            missed: if q >= quarter { missed } else { 0 },
            diverted: false,
            draw,
            owner_proceeds: amount(g, "owner_proceeds"),
        },
        outside: 1,
        xor: amount(incident, "xor_per_unit"),
        expires: if q == quarter && expired { q } else { 100 },
        healthy: true,
        resolution: false,
    };
    for q in 2..quarter {
        accepted(&mut b, 10 + q, report(q, 0));
    }
    let refused_draw = expired && draw > 0;
    if refused_draw {
        refused(&mut b, 10 + quarter, report(quarter, draw), R::Expired);
    }
    let r = accepted(
        &mut b,
        10 + quarter,
        report(quarter, if refused_draw { 0 } else { draw }),
    );
    let (owner, operating) = b.import_balances();
    let gap = b.capital().unwrap().import_gap;
    let flows = b.flows();
    for q in quarter + 1..=quarter + 4 {
        accepted(&mut b, 10 + q, report(q, 0));
    }
    let final_close = b.assessment().unwrap();
    assert_eq!(b.import_balances().0, owner);
    json!({
        "expired_refusal": refused_draw, "spent_xor": (flows.imports),
        "owner_xor": owner, "operating_xor": operating, "gap_xor": gap,
        "released_xor": (flows.released), "credit_bp": (r.credit_bp),
        "four_closes_later": {
            "operating_xor": (b.import_balances().1), "released_xor": (b.flows().released),
            "gap_xor": (b.capital().unwrap().import_gap), "credit_bp": (final_close.credit_bp),
            "distributable": (final_close.distributable)
        }
    })
}

#[test]
fn g06_imports() {
    outcomes(&examples()["G06"]["imports"], |g| {
        Value::Array(
            g["cases"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| import_stress(g, row))
                .collect(),
        )
    });
}

#[test]
fn g06_regimes() {
    outcomes(&examples()["G06"]["regimes"], |g| {
        let t = &g["terms"];
        let policy = ReserveTermsV1 {
            junior_floor: amount(t, "junior_floor"),
            junior_buffer: amount(t, "junior_buffer"),
            cash_floor: amount(t, "cash_floor"),
            cash_buffer: amount(t, "cash_buffer"),
            protection_floor: amount(t, "protection_floor"),
            recovery_closes: amount(t, "recovery_closes").try_into().unwrap(),
            yellow_bp: amount(t, "yellow_bp").try_into().unwrap(),
        };
        let mut previous = None;
        let mut rows = Vec::new();
        for (q, change) in g["closes"].as_array().unwrap().iter().enumerate() {
            let field = |key: &str| change.get(key).unwrap_or_else(|| &g["base"][key]);
            let n = |key: &str| field(key).as_u64().unwrap();
            let capital = CapitalV1 {
                cash: n("cash"),
                earmarks: n("earmarks"),
                marked: n("marked"),
                senior: n("senior"),
                arrears: n("arrears"),
                coupon: n("coupon"),
                queued: n("queued"),
                protection: n("protection"),
                surplus: n("surplus"),
                import_gap: n("import_gap"),
                healthy: field("healthy").as_bool().unwrap(),
                resolution: field("resolution").as_bool().unwrap(),
            };
            let state = capital
                .close(policy, q as u64, amount(change, "fresh"), previous.as_ref())
                .unwrap();
            state.validate().unwrap();
            let r = state.result;
            rows.push(json!({
                "equity": (i64::try_from(r.equity).unwrap()), "liquid": (r.liquid),
                "projected_exits": (r.projected_exits), "regime": (format!("{:?}", r.regime)),
                "credit_bp": (r.credit_bp), "headroom": (r.headroom),
                "distributable": (r.distributable)
            }));
            previous = Some(state);
        }
        Value::Array(rows)
    });
}
