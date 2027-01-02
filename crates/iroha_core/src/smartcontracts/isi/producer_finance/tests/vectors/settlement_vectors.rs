//! Exercise the Core loan, external claim and custody reducers from original inputs.
//! Sale, repurchase and rationing projections combine the market model with
//! isolated custody books. They confer no authority to mint, burn or operate
//! an exchange. Only authenticated settlement evidence can back a live claim.

use super::*;
use guidance::{
    BidV1, BurnV1, PriorityV1, RequestV1, SaleResultV1, SaleV1, SettlementChangeV1::*,
    SettlementEventV1, SettlementKindV1, SettlementSourceV1, SettlementTermsV1, SettlementV1,
    SettlementViewV1, allocate, foreign_recovery, mul_ceil, mul_floor,
};
use iroha_data_model::asset::AssetDefinitionId;
use iroha_model_base::domain::DomainId;

pub(super) fn denominated(unit: &str, id: u8) -> MandateV1 {
    let mut m = sample_mandate();
    m.facility = [id; 32];
    m.currency.asset = AssetDefinitionId::derive_from_components(
        DomainId::try_new("island", "universal").unwrap(),
        unit.parse().unwrap(),
    );
    m
}

// Run every proposed payment through the same ordered custody guard used at
// admission and replay. A separate book for each hold forbids cross-subsidy.
pub(super) fn held(unit: &str, id: u8, balance: u64) -> Book {
    let mut b = Book::new(&denominated(unit, id)).unwrap();
    if balance > 0 {
        account_cash(&mut b, &[Cash::Lock(balance)]).unwrap();
    }
    b
}

pub(super) fn pay(b: &mut Book, recipient: u8, n: u64) -> u64 {
    let before = b.totals.custody;
    if n > 0 {
        account_cash(b, &[Cash::Pay(actor(recipient), n)]).unwrap();
    }
    sub(before, b.totals.custody).unwrap()
}

pub(super) fn exhausted(b: &mut Book) {
    assert_eq!(b.totals.custody, 0);
    let before = b.clone();
    assert_eq!(account_cash(b, &[Cash::Pay(actor(12), 1)]), Err(R::Limit));
    assert_eq!(*b, before);
}

#[derive(Debug, PartialEq, Eq)]
struct Trade {
    sold: u64,
    proceeds: u64,
    returned: u64,
}

/// Clear only existing holdings. Prices are in hundredths of the outside unit.
fn repurchase(cash: &mut Book, price: u64, offers: &[(u8, u64)]) -> BTreeMap<u8, Trade> {
    let sellers: Vec<_> = offers
        .iter()
        .map(|&(id, amount)| RequestV1 {
            id: u64::from(id),
            priority: PriorityV1::Running,
            amount,
        })
        .collect();
    let capacity = mul_floor(cash.totals.custody, 100, price).unwrap();
    let fills = allocate(capacity, &sellers).unwrap();
    let mut trades = BTreeMap::new();
    for &(id, amount) in offers {
        let mut units = held("xor", id, amount);
        let sold = pay(&mut units, 8, fills[&u64::from(id)]);
        let proceeds = pay(cash, id, mul_floor(sold, price, 100).unwrap());
        let rest = units.totals.custody;
        let returned = pay(&mut units, id, rest);
        exhausted(&mut units);
        trades.insert(
            id,
            Trade {
                sold,
                proceeds,
                returned,
            },
        );
    }
    trades
}

#[test]
fn i04_yen_repayment_does_not_itself_retire_xor() {
    case("I04", |g| {
        let principal = amount(g, "advanced_yen");
        let due = amount(g, "collected_yen");
        let mut m = denominated("yen", 20);
        m.limits.lifetime = principal;
        m.limits.outstanding = principal;
        m.limits.cluster = principal;
        m.limits.loss = principal;
        m.limits.fee = sub(due, principal).unwrap();
        let c = one_draw(&m, 41, principal);
        let advance = |payment, first_loss| {
            let stake = add(principal, first_loss).unwrap();
            let mut ledger = Ledger::new(&m, &[(11, stake), (7, payment)]);
            ledger.subscribe(&[(&c, first_loss)]);
            ledger.step(c.order, 1, 20, ActionV1::Reserve).unwrap();
            ledger.step(c.order, 1, 21, ActionV1::Start).unwrap();
            ledger.release(&c, 0);
            ledger
        };
        let mut ledger = advance(due, 0);
        assert_eq!(
            ledger.step(c.order, 7, 60, ActionV1::Repay(due)),
            Err(R::Limit)
        );
        ledger
            .step(c.order, 7, 60, ActionV1::Repay(principal))
            .unwrap();
        let receipt = ledger.step(c.order, 7, 61, ActionV1::PayFee).unwrap();
        let t = receipt.totals;
        assert_eq!(
            (receipt.stage, t.issued, t.retired),
            (StageV1::Closed, 0, 0)
        );
        let collected = ledger.balances[&actor(11)];
        assert_eq!(collected, add(t.returned, t.fees).unwrap());
        assert_eq!(collected, due);

        // I04 separately specifies a three-million yen shortfall. Apply
        // funded first-loss protection before the residual common loss.
        let partial = sub(principal, 3_000_000).unwrap();
        let mut impaired = advance(partial, 2_000_000);
        impaired
            .step(c.order, 7, 60, ActionV1::Repay(partial))
            .unwrap();
        impaired.loss(&c, 2_000_000);
        let bad = impaired.replay.book.totals;
        assert_eq!(sub(bad.returned, partial), Ok(2_000_000));
        assert_eq!((bad.realized, bad.fees, bad.retired), (1_000_000, 0, 0));

        // Normalize the original transaction to one yen per XOR. Only the
        // relative price change is specified. The burn is a separate receipt.
        let original = t.released;
        let price = add(100, amount(g, "price_rise_percent")).unwrap();
        let mut retired = Vec::new();
        let mut remaining = Vec::new();
        let mut unspent = Vec::new();
        for bid in g["bid_available"].as_array().unwrap() {
            let mut yen = held("yen", 21, collected);
            let burn = if bid.as_bool().unwrap() {
                let trade = repurchase(&mut yen, price, &[(11, original)])
                    .remove(&11)
                    .unwrap();
                // A completed repurchase still needs explicit retirement
                // evidence. The synthetic receipt below is a model input.
                let unconfirmed = foreign_recovery(principal, original, collected, None).unwrap();
                assert_eq!(unconfirmed.retired, 0);
                Some(BurnV1 {
                    spent: trade.proceeds,
                    retired: trade.sold,
                })
            } else {
                None
            };
            let r = foreign_recovery(principal, original, collected, burn).unwrap();
            assert_eq!((r.due, r.unspent), (t.outstanding, yen.totals.custody));
            let circulating = sub(original, r.retired).unwrap();
            retired.push(mul_floor(r.retired, 100, original).unwrap());
            remaining.push(mul_floor(circulating, 100, original).unwrap());
            unspent.push(yen.totals.custody);
        }
        json!({"yen_principal_due":(t.outstanding), "retired_percent":retired,
               "unretired_percent":remaining, "unspent_yen":unspent})
    });
}

pub(super) fn funded_bid(id: u64, quantity: u64, price: u64) -> BidV1 {
    BidV1 {
        id,
        quantity,
        price,
        held: mul_ceil(quantity, price, 100).unwrap(),
        expires_at: 40,
    }
}

fn settle_sale(sale: SaleV1, bids: &[BidV1], height: u64) -> SaleResultV1 {
    let result = sale.clear(height, bids).unwrap();
    let mut matching = held("shell", 30, sale.matched);
    for bid in bids {
        let mut cash = held("shell", u8::try_from(bid.id).unwrap(), bid.held);
        let fill = result.fills[&bid.id];
        pay(&mut cash, 6, fill.existing_paid);
        pay(&mut cash, 8, fill.paid);
        pay(&mut cash, 11, fill.refund);
        exhausted(&mut cash);
    }
    let committed = if result.issued == 0 {
        0
    } else {
        sale.match_required
    };
    pay(&mut matching, 8, committed);
    let refund = matching.totals.custody;
    pay(&mut matching, 12, refund);
    exhausted(&mut matching);
    assert_eq!(
        (matching.totals.outstanding, matching.totals.issued),
        (0, 0)
    );
    result
}

#[test]
fn i08_conditional_sale_conserves_each_hold_on_success_refusal_and_expiry() {
    case("I08", |g| {
        let mut offers = Vec::new();
        let mut issues = Vec::new();
        let first = funded_bid(31, amount(g, "first_xor"), amount(g, "first_hundredths"));
        let matched = amounts(g, "matched_shells");
        let prices = amounts(g, "second_hundredths");
        assert_eq!(prices.len(), matched.len());
        for (price, matched) in prices.into_iter().zip(matched) {
            let second = funded_bid(32, amount(g, "second_xor"), price);
            let sale = SaleV1 {
                existing: 0,
                cap: amount(g, "issuance_cap_xor"),
                minimum: amount(g, "minimum_shells"),
                match_required: amount(g, "match_required_shells"),
                matched,
            };
            let mut underfunded = second;
            underfunded.held -= 1;
            assert_eq!(sale.clear(39, &[first, underfunded]), Err(R::Evidence));
            let fill = settle_sale(sale, &[second, first], 39);
            assert_eq!(fill, settle_sale(sale, &[first, second], 39));
            let expired = settle_sale(sale, &[first, second], 40);
            assert_eq!((expired.issued, expired.offered), (0, 0));
            offers.push(fill.offered);
            issues.push(fill.issued);
        }
        json!({"net_offered_shells":offers, "issue_xor":issues})
    });
}

#[test]
fn i11_an_existing_trade_survives_the_failed_primary_sale() {
    case("I11", |g| {
        let bid = funded_bid(31, amount(g, "bid_xor"), amount(g, "price_hundredths"));
        let sale = SaleV1 {
            existing: amount(g, "existing_first_xor"),
            cap: bid.quantity,
            minimum: amount(g, "required_shells"),
            match_required: 0,
            matched: 0,
        };
        let result = settle_sale(sale, &[bid], 39);
        let fill = result.fills[&bid.id];
        let mut seller = held("xor", 35, sale.existing);
        pay(&mut seller, 11, fill.existing);
        exhausted(&mut seller);
        // Split the same bid into independently held tranches. Certified
        // priority survives either arrival order, including the failed leg.
        let a = funded_bid(31, sale.existing, bid.price);
        let b = funded_bid(32, sub(bid.quantity, sale.existing).unwrap(), bid.price);
        let split = settle_sale(sale, &[b, a], 39);
        assert_eq!(split, settle_sale(sale, &[a, b], 39));
        assert_eq!(split.fills[&a.id].existing_paid, fill.existing_paid);
        assert_eq!(split.fills[&b.id].refund, fill.refund);
        let mut primary = held("shell", 36, fill.refund);
        assert_eq!(
            account_cash(&mut primary, &[Cash::Pay(actor(8), sale.minimum)]),
            Err(R::Limit)
        );
        let short = sub(sale.minimum, primary.totals.custody).unwrap();
        json!({"existing_paid_shells":(fill.existing_paid),
               "remaining_bid_shells":(primary.totals.custody),
               "primary_short_shells":short, "new_issue_xor":(result.issued)})
    });
}

#[test]
fn i04_i08_i11_certified_priority_and_the_last_unit_survive_reordering() {
    let a = funded_bid(31, 1, 100);
    let b = funded_bid(32, 1, 100);
    let primary = SaleV1 {
        existing: 0,
        cap: 1,
        minimum: 1,
        match_required: 1,
        matched: 1,
    };
    for bids in [[a, b], [b, a]] {
        let fill = settle_sale(primary, &bids, 39);
        assert_eq!((fill.fills[&31].issued, fill.fills[&32].refund), (1, 1));
        let prior = SaleV1 {
            existing: 1,
            minimum: 2,
            ..primary
        };
        let failed = settle_sale(prior, &bids, 39);
        assert_eq!(failed.issued, 0);
        assert_eq!(
            (failed.fills[&31].existing_paid, failed.fills[&32].refund),
            (1, 1)
        );
        let offers = bids.map(|bid| (u8::try_from(bid.id).unwrap(), bid.quantity));
        let mut yen = held("yen", 39, 1);
        let cleared = repurchase(&mut yen, 100, &offers);
        assert_eq!((cleared[&31].sold, cleared[&32].returned), (1, 1));
        exhausted(&mut yen);
    }
}

#[test]
fn i14_rationed_sellers_keep_all_unsold_units() {
    case("I14", |g| {
        let owner = amount(g, "owner_offer_xor");
        let rest = sub(amount(g, "offered_xor"), owner).unwrap();
        let price = mul_floor(amount(g, "shells_per_xor"), 100, 1).unwrap();
        let mut reserve = held("shell", 37, amount(g, "available_shells"));
        let mut reversed = reserve.clone();
        let trades = repurchase(&mut reserve, price, &[(11, owner), (12, rest)]);
        assert_eq!(
            trades,
            repurchase(&mut reversed, price, &[(12, rest), (11, owner)])
        );
        exhausted(&mut reserve);
        let none = repurchase(&mut reserve, price, &[(11, owner)]);
        assert_eq!((none[&11].sold, none[&11].returned), (0, owner));
        let total = trades.values().map(|t| t.sold).try_fold(0, add).unwrap();
        let seller = &trades[&11];
        json!({"total_fill_xor":total, "owner_fill_xor":(seller.sold),
               "owner_paid_shells":(seller.proceeds), "owner_remaining_xor":(seller.returned)})
    });
    for offers in [[(11, 1), (12, 1)], [(12, 1), (11, 1)]] {
        let mut last = held("shell", 38, 2);
        let fills = repurchase(&mut last, 200, &offers);
        assert_eq!((fills[&11].sold, fills[&12].returned), (1, 1));
        exhausted(&mut last);
    }
}

// The outside invoice conditions the first milestone of a funded order.
// The domestic cash amounts are independent of the foreign invoice. Project
// the external balance from the accepted Core receipts alone.
struct Invoice {
    ledger: Ledger,
    order: CommitmentV1,
    outside: SettlementV1,
}

impl Invoice {
    fn new(kind: SettlementKindV1) -> Self {
        let m = sample_mandate();
        let mut c = order(&m);
        let terms = SettlementTermsV1 {
            mandate: c.mandate,
            order: c.order,
            claim: c.schedule[0].id,
            deadline: c.schedule[0].deadline,
            reviewer: digest(&m.appeal).unwrap(),
            review_at: c.review_at().unwrap(),
            currency: [60; 32],
            custodian: digest(&m.custodian).unwrap(),
            inspector: digest(&c.inspector).unwrap(),
            local: digest(&c.buyer).unwrap(),
            common: digest(&m.auditor).unwrap(),
            foreign: matches!(kind, SettlementKindV1::Import { .. })
                .then(|| digest(&actor(26)).unwrap()),
            residual_risk: guidance::SettlementRiskV1::Local,
            kind,
        };
        c.schedule[0].settlement = Some(terms);
        let mut ledger = Ledger::new(&m, &[(11, 1000), (6, 200), (7, 200)]);
        ledger.subscribe(&[(&c, 200)]);
        ledger.step(c.order, 1, 20, ActionV1::Reserve).unwrap();
        ledger.step(c.order, 6, 21, ActionV1::Deposit).unwrap();
        ledger.step(c.order, 7, 22, ActionV1::Deposit).unwrap();
        assert_eq!(
            ledger.step(c.order, 1, 23, ActionV1::Start),
            Err(R::Pending)
        );
        Self {
            ledger,
            order: c,
            outside: SettlementV1::new(terms).unwrap(),
        }
    }

    fn record(&mut self, signer: u8, change: guidance::SettlementChangeV1) -> Result<()> {
        let id = self.order.order;
        let number = u8::try_from(self.ledger.replay.loans[&id].revision).unwrap();
        let request = outside(number, change);
        let ActionV1::Settlement { action, .. } = &request else {
            unreachable!()
        };
        let action = *action;
        let before = self.ledger.replay.book.totals;
        let receipt = self.ledger.step(id, signer, 23, request)?;
        assert_eq!(receipt.totals, before);
        self.outside.apply(SettlementEventV1 {
            operation: receipt.operation,
            actor: digest(&actor(signer))?,
            height: receipt.height,
            action,
        })
    }

    fn approved(kind: SettlementKindV1) -> Self {
        let mut invoice = Self::new(kind);
        let consent = invoice.outside.terms().consent().unwrap();
        invoice.record(7, consent).unwrap();
        invoice.record(3, consent).unwrap();
        if invoice.outside.terms().foreign.is_some() {
            invoice.record(26, consent).unwrap();
        }
        invoice
    }

    fn view(&self) -> SettlementViewV1 {
        self.outside.view().unwrap()
    }

    fn complete(&mut self) {
        assert_eq!(
            self.ledger.step(self.order.order, 1, 23, ActionV1::Start),
            Err(R::Pending)
        );
        self.record(2, Finalize).unwrap();
        assert!(self.view().finalized);
        self.ledger
            .step(self.order.order, 1, 24, ActionV1::Start)
            .unwrap();
        let totals = self.ledger.release(&self.order, 0);
        assert_eq!(totals.issued, 0);
    }
}

#[test]
fn i06_design_requires_every_pledge_and_verified_rights() {
    case("I06", |g| {
        let target = amount(g, "required_yen");
        let public_cap = amount(g, "public_cap_yen");
        let files = [220; 32];
        let rights = [221; 32];
        let mut invoice = Invoice::approved(SettlementKindV1::Design {
            target,
            public_cap,
            files,
            rights,
        });
        for yard in 0..amount(g, "yards") {
            let title = u8::try_from(128 + yard).unwrap();
            invoice
                .record(2, pledge(title, 60, amount(g, "per_yard_yen")))
                .unwrap();
        }
        let private = invoice.view();
        assert_eq!(private.buyers as u64, amount(g, "yards"));
        assert_eq!(invoice.record(2, Finalize), Err(R::Pending));
        let public = |amount| Pledge {
            title: [230; 32],
            owner: [231; 32],
            currency: [60; 32],
            amount,
            source: SettlementSourceV1::Public,
        };
        assert_eq!(invoice.record(2, public(public_cap + 1)), Err(R::Limit));
        invoice.record(2, public(private.gap)).unwrap();
        assert_eq!(invoice.record(2, Finalize), Err(R::Evidence));
        assert_eq!(
            invoice.record(
                9,
                Reproduce {
                    files,
                    rights: [0; 32]
                }
            ),
            Err(R::Evidence)
        );
        invoice.record(9, Reproduce { files, rights }).unwrap();
        invoice.complete();
        let funded = invoice.view();
        let cost = i64::try_from(amount(g, "project_cost_yen")).unwrap();
        let outcomes: Vec<_> = amounts(g, "success_percent")
            .into_iter()
            .map(|chance| {
                let proceeds = mul_floor(funded.due, chance, 100).unwrap();
                i64::try_from(proceeds).unwrap().checked_sub(cost).unwrap()
            })
            .collect();
        json!({"private_yen":(sub(funded.due, funded.public).unwrap()),
               "public_needed_yen":(private.gap), "expected_net_yen":outcomes})
    });
}

#[test]
fn i07_an_unsettled_receivable_cannot_fund_delivery() {
    case("I07", |g| {
        let mut invoice = Invoice::approved(SettlementKindV1::Import {
            invoice: amount(g, "invoice_yen"),
            substitution: 0,
            local_due: 0,
            local_currency: [61; 32],
        });
        let claim = |amount, source| Pledge {
            title: [65; 32],
            owner: [66; 32],
            currency: [60; 32],
            amount,
            source,
        };
        assert_eq!(
            invoice.record(2, claim(invoice.view().due, SettlementSourceV1::Unsettled)),
            Err(R::Evidence)
        );
        invoice
            .record(2, pledge(70, 60, amount(g, "advance_yen")))
            .unwrap();
        let short = invoice.view().gap;
        assert_eq!(invoice.record(2, Finalize), Err(R::Pending));
        let shells = mul_ceil(short, 1, amount(g, "yen_per_shell")).unwrap();
        assert_eq!(invoice.record(2, pledge(71, 61, shells)), Err(R::Limit));
        invoice
            .record(2, claim(short, SettlementSourceV1::Guarantee))
            .unwrap();
        invoice.complete();
        json!({"short_yen":short, "short_shells":shells})
    });
}

fn flags(g: &Value, key: &str) -> Vec<Vec<bool>> {
    norito::json::from_value(g[key].clone()).unwrap()
}

#[test]
fn i13_local_and_common_consent_cannot_reuse_shipping_receipts() {
    case("I13", |g| {
        let mut admitted = Vec::new();
        let mut uncovered = None;
        for pair in flags(g, "separate_authorities") {
            let mut invoice = Invoice::new(SettlementKindV1::Import {
                invoice: amount(g, "invoice_crowns"),
                substitution: amount(g, "substituted_crowns"),
                local_due: amount(g, "local_shells"),
                local_currency: [61; 32],
            });
            assert_eq!(pair.len(), 2);
            let consent = invoice.outside.terms().consent().unwrap();
            invoice.record(26, consent).unwrap();
            if pair[0] {
                invoice.record(7, consent).unwrap();
            }
            if pair[1] {
                invoice.record(3, consent).unwrap();
            }
            let shipping = invoice.record(2, pledge(70, 60, amount(g, "shipping_crowns")));
            admitted.push(shipping.is_ok());
            if shipping == Err(R::Pending) {
                assert_eq!(invoice.view().gap, invoice.view().due);
                continue;
            }
            shipping.unwrap();
            let v = invoice.view();
            assert_eq!(invoice.record(2, pledge(70, 60, 400)), Err(R::Duplicate));
            assert_eq!(invoice.record(2, Finalize), Err(R::Pending));
            assert_eq!(invoice.view(), v);
            uncovered = Some(v);
            invoice.record(2, pledge(71, 60, v.gap)).unwrap();
            assert_eq!(invoice.record(2, Finalize), Err(R::Pending));
            invoice.record(2, pledge(72, 61, v.local_gap)).unwrap();
            invoice.complete();
        }
        let open = uncovered.unwrap();
        json!({"outside_gap_crowns":(open.gap), "still_due_shells":(open.local_gap),
               "authority_complete":admitted})
    });
}

#[test]
fn i15_accepted_unassigned_parts_discharge_exactly_once() {
    case("I15", |g| {
        let mut balances = Vec::new();
        let mut issued = 0;
        for pair in flags(g, "accepted_unassigned") {
            assert_eq!(pair.len(), 2);
            let allowance = amount(g, "time_adjustment_xor");
            let mut invoice = Invoice::approved(SettlementKindV1::Offset {
                invoice: amount(g, "invoice_xor"),
                allowance_cap: allowance,
            });
            let title = [65; 32];
            invoice
                .record(
                    2,
                    RegisterParts {
                        title,
                        assigned: false,
                    },
                )
                .unwrap();
            if !pair[1] {
                invoice.record(2, Assign { title }).unwrap();
            }
            invoice
                .record(
                    9,
                    InspectParts {
                        title,
                        value: amount(g, "parts_xor"),
                        allowance,
                        passed: pair[0],
                    },
                )
                .unwrap();
            let accepted = invoice.record(7, AcceptParts { title });
            if !pair[1] {
                assert_eq!(accepted, Err(R::Conflict));
            } else if !pair[0] {
                assert_eq!(accepted, Err(R::Evidence));
            } else {
                accepted.unwrap();
                assert_eq!(invoice.record(7, AcceptParts { title }), Err(R::Duplicate));
                let residual = invoice.view().gap;
                invoice.record(2, pledge(70, 60, residual)).unwrap();
                invoice.complete();
            }
            balances.push(invoice.view().due);
            issued = add(issued, invoice.ledger.replay.book.totals.issued).unwrap();
        }
        json!({"remaining_invoice_xor":balances, "new_issue_xor":issued})
    });
}
