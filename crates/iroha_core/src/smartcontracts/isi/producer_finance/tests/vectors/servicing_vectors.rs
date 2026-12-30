//! Funded loss sharing, contractual fees and termination across a mandate change.
//! External warranty and pool payments use the independent cash ledger. Only
//! the signed subscription, servicing and refund legs enter facility accounting.

use super::*;
use settlement_vectors::denominated;

fn funded_yen(principal: u64, protection: u64, fee: u64) -> MandateV1 {
    let mut m = denominated("yen", 50);
    m.limits.lifetime = principal;
    m.limits.outstanding = principal;
    m.limits.cluster = principal;
    m.limits.loss = sub(principal, protection).unwrap();
    m.limits.fee = fee;
    m
}

#[test]
fn i02_warranty_and_independently_funded_pool_absorb_only_their_layers() {
    case("I02", |g| {
        let warranty = amount(g, "warranty_yen");
        let layer = amount(g, "shared_layer_yen");
        let share = guidance::mul_floor(amount(g, "pool_percent"), 100, 1).unwrap();
        let pool = guidance::mul_floor(layer, share, guidance::BASIS).unwrap();
        // The three acceptance milestones are the terms in §4, I02.
        let draws = [4_000_000, 12_000_000, 4_000_000];
        let principal = draws.into_iter().try_fold(0, add).unwrap();
        let m = funded_yen(principal, warranty, 0);
        let mut c = order(&m);
        c.own = 0;
        c.deposits.clear();
        c.principal = principal;
        c.schedule = draws
            .into_iter()
            .enumerate()
            .map(|(index, amount)| {
                let n = u8::try_from(index).unwrap();
                ClaimV1 {
                    id: [10 + n; 32],
                    condition: [110 + n; 32],
                    earliest: 30 + u64::from(n) * 10,
                    deadline: 80,
                    amount,
                    junior: 0,
                    settlement: None,
                }
            })
            .collect();
        let installation = |collections| {
            // The installer funds the warranty before receiving anything.
            // The separate pool never enlarges underwriting authority.
            let mut l = Ledger::new(
                &m,
                &[(11, principal), (8, warranty), (13, pool), (7, collections)],
            );
            l.transfer(8, 11, warranty);
            l.subscribe(&[(&c, warranty)]);
            l.step(c.order, 1, 20, ActionV1::Reserve).unwrap();
            assert_eq!(l.replay.book.totals.at_risk, m.limits.loss);
            l.step(c.order, 1, 21, ActionV1::Start).unwrap();
            l.release(&c, 0);
            l.release(&c, 1);
            assert_eq!(l.balances[&actor(8)], add(draws[0], draws[1]).unwrap());
            l
        };
        // A rejected final inspection cannot be replaced by a claim for an
        // unrelated warehouse. Only the undrawn last tranche is refundable.
        let mut failed = installation(0);
        assert_eq!(
            failed.step(c.order, 9, 50, ActionV1::Inspect(proof(99, true))),
            Err(R::Evidence)
        );
        failed
            .step(c.order, 9, 50, ActionV1::Inspect(proof(12, false)))
            .unwrap();
        failed
            .step(
                c.order,
                2,
                50,
                ActionV1::Reconcile {
                    claim: [12; 32],
                    status: FinalityV1::Covered,
                    evidence: [51; 32],
                },
            )
            .unwrap();
        assert_eq!(
            failed.step(c.order, 1, 50, ActionV1::Release([12; 32])),
            Err(R::Evidence)
        );
        failed.step(c.order, 17, 81, ActionV1::Expire).unwrap();
        assert_eq!(failed.balances[&actor(11)], draws[2]);
        assert_eq!(
            failed.step(c.order, 17, 82, ActionV1::Expire),
            Err(R::Closed)
        );

        let mut losses = Vec::new();
        for loss in amounts(g, "loss_yen") {
            let split = guidance::performance_loss(loss, warranty, layer, share).unwrap();
            let collections = sub(principal, loss).unwrap();
            let mut l = installation(collections);
            l.release(&c, 2);
            l.step(c.order, 7, 60, ActionV1::Repay(collections))
                .unwrap();
            // The independent pool must pay the producer in existing funds.
            // It cannot service this account by asserting the producer's role.
            assert_eq!(
                l.step(c.order, 13, 61, ActionV1::Repay(split.pool)),
                Err(R::Unauthorized)
            );
            l.transfer(13, 6, split.pool);
            l.step(c.order, 6, 61, ActionV1::Repay(split.pool)).unwrap();
            let returned = l.replay.book.totals.returned;
            l.loss(&c, split.installer);
            let t = l.replay.book.totals;
            let installer = sub(t.returned, returned).unwrap();
            let pooled = sub(pool, l.balances[&actor(13)]).unwrap();
            let lender = sub(principal, l.balances[&actor(11)]).unwrap();
            assert_eq!((t.realized, t.issued, t.retired), (lender, 0, 0));
            assert_eq!(add(add(installer, pooled).unwrap(), lender), Ok(loss));
            losses.push(vec![installer, pooled, lender]);
        }
        json!({"installer_pool_lender_yen":losses})
    });
}

#[test]
fn i05_unearned_fee_does_not_enter_the_lenders_realized_loss() {
    case("I05", |g| {
        let cost = amount(g, "cost_yen");
        let own = amount(g, "merchant_yen");
        let collected = amount(g, "collections_yen");
        let fee = amount(g, "fee_yen");
        let principal = sub(cost, own).unwrap();
        let mut m = funded_yen(principal, 0, fee);
        m.limits.lifetime = cost;
        let mut c = one_draw(&m, 60, principal);
        c.own = own;
        c.schedule[0].earliest = 31;
        let mut l = Ledger::new(&m, &[(11, principal), (6, own), (7, collected)]);
        // The second invited provider signs an explicit refusal in subscribe.
        l.subscribe(&[(&c, 0)]);
        l.step(c.order, 1, 20, ActionV1::Reserve).unwrap();
        l.step(c.order, 6, 21, ActionV1::Deposit).unwrap();
        l.step(c.order, 1, 22, ActionV1::Start).unwrap();
        l.release(&c, 0);
        assert_eq!(l.balances[&actor(8)], cost);
        l.step(c.order, 7, 140, ActionV1::Repay(collected)).unwrap();
        assert_eq!(l.replay.book.pending_fees, fee);
        l.loss(&c, 0);
        let t = l.replay.book.totals;
        let unpaid = guidance::loan_shortfall(t.released, fee, l.balances[&actor(11)]).unwrap();
        assert_eq!(t.realized, unpaid.principal);
        assert_eq!(add(t.realized, fee), Ok(unpaid.contractual));
        assert_eq!(
            (t.returned, t.fees, l.replay.book.pending_fees),
            (collected, 0, 0)
        );
        assert_eq!(
            (t.custody, t.issued, t.retired, t.outstanding),
            (m.limits.administration, 0, 0, 0)
        );
        assert_eq!(l.replay.loans[&c.order].custody(&m), Ok(0));
        assert_eq!(l.step(c.order, 6, 153, ActionV1::PayFee), Err(R::Closed));
        json!({"principal_loss_yen":(t.realized), "contract_shortfall_yen":(unpaid.contractual)})
    });
}

#[test]
fn i17_termination_preserves_old_claims_without_a_successor() {
    case("I17", |g| {
        let balance = amount(g, "balance_xor");
        let custody = amount(g, "custody_xor");
        let contracts = amount(g, "contracts_xor");
        let administration = amount(g, "wind_down_xor");
        let assent = g["assent_to_transfer"].as_bool().unwrap();
        // Two orders have contributions awaiting refund. A third has a
        // challenged claim and no money released.
        let principal = add(contracts, 1).unwrap();
        let mut m = mandate_for(principal, principal, 0);
        m.currency = denominated("xor", 51).currency;
        m.limits.administration = administration;
        let mut refund = one_draw(&m, 70, 1);
        refund.own = 16;
        let mut absent = one_draw(&m, 75, sub(contracts, 1).unwrap());
        absent.own = sub(custody, refund.own).unwrap();
        let disputed = one_draw(&m, 80, 1);
        let owner = sub(sub(balance, contracts).unwrap(), administration).unwrap();
        let mut l = Ledger::new(&m, &[(6, owner), (11, contracts)]);
        l.subscribe(&[(&refund, 0), (&absent, absent.principal), (&disputed, 1)]);
        for c in [&refund, &absent, &disputed] {
            l.step(c.order, 1, 20, ActionV1::Reserve).unwrap();
        }
        for c in [&refund, &absent] {
            l.step(c.order, 6, 21, ActionV1::Deposit).unwrap();
        }
        l.step(disputed.order, 1, 22, ActionV1::Start).unwrap();
        let claim = disputed.schedule[0];
        l.step(
            disputed.order,
            7,
            30,
            ActionV1::Dispute {
                claim: claim.id,
                objection: [23; 32],
            },
        )
        .unwrap();

        let locked = l
            .replay
            .loans
            .values()
            .map(|v| v.protection)
            .try_fold(0, add)
            .unwrap();
        let deposits = sub(sub(l.held, administration).unwrap(), locked).unwrap();
        assert_eq!((l.initial, deposits, locked), (balance, custody, contracts));
        let free = l.balances.values().copied().try_fold(0, add).unwrap();
        let terms = guidance::wind_down(
            l.initial,
            deposits,
            locked,
            administration,
            if assent { free } else { 0 },
        )
        .unwrap();
        assert_eq!(terms.free, free);
        assert_eq!(
            guidance::wind_down(balance, deposits, locked, administration, free + 1),
            Err(R::Limit)
        );
        let (transfer, premature) = change(&m, EconomicActionV1::Transfer, 31);
        assert_eq!(l.advance(&transfer, &premature), Err(R::Unauthorized));
        let (stopped, stop) = change(&m, EconomicActionV1::Terminate, 31);
        l.advance(&stopped, &stop).unwrap();
        assert_eq!(l.step(refund.order, 1, 32, ActionV1::Start), Err(R::Closed));
        assert_eq!(
            l.step(disputed.order, 1, 32, ActionV1::Release(claim.id)),
            Err(R::Closed)
        );
        assert_eq!(
            l.step(disputed.order, 55, 32, ActionV1::Expire),
            Err(R::Pending)
        );
        let receipt = l.step(refund.order, 55, 32, ActionV1::Expire).unwrap();
        assert_eq!(receipt.mandate, m.id().unwrap());
        assert_eq!(l.balances[&actor(6)], free + refund.own);
        assert_eq!(
            l.step(refund.order, 56, 33, ActionV1::Expire),
            Err(R::Closed)
        );
        l.step(absent.order, 56, 33, ActionV1::Expire).unwrap();
        assert_eq!(
            l.step(m.facility, 56, 33, ActionV1::CloseAdministration),
            Err(R::Pending)
        );
        l.step(
            disputed.order,
            4,
            34,
            ActionV1::Resolve(ReleaseV1 {
                claim: claim.id,
                condition: claim.condition,
                inspection: [27; 32],
                accepted: false,
            }),
        )
        .unwrap();
        l.step(disputed.order, 55, 34, ActionV1::Expire).unwrap();
        let close = l
            .step(m.facility, 56, 35, ActionV1::CloseAdministration)
            .unwrap();
        assert_eq!(close.mandate, stopped.id().unwrap());
        assert_eq!((close.totals.issued, l.held, l.replay.book.live), (0, 0, 0));
        assert_eq!(l.balances[&m.manager], administration);
        assert_eq!(l.balances[&actor(6)], owner);
        assert_eq!(l.balances[&actor(11)], contracts);
        let transferred = l.balances.get(&transfer.manager).copied().unwrap_or(0);
        assert_eq!(transferred, terms.transferable);
        json!({"unencumbered_xor":free, "transferable_xor":transferred})
    });
}
