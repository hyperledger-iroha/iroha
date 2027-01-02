//! Subscribed plant through native dispatch and journal replay.
//! The component World has no ballot or startup authority.
use super::*;

#[test]
fn g03_subscribed_commissioning_keeps_blocked_repayments_and_recoveries_in_custody() {
    for recovery in [false, true] {
        let mut terms = sample_mandate();
        let _ = reimbursement::batch(&mut terms);
        let (state, mut m) = fixture(terms, Mintable::Not);
        let (c, mut batch) = reimbursement::batch(&mut m);
        batch.applications[0].priority = guidance::PriorityV1::Plant;
        let fund = facility_op(&m, 200, 0, ActionV1::FundAdministration);
        let seal = facility_op(&m, 201, 1, ActionV1::SealClearing(batch));
        dispatch(&state, 10, &m.manager, &fund).unwrap();
        dispatch(&state, 11, &m.auditor, &seal).unwrap();
        let send = |who, height, action| -> Execution<FacilityReceiptV1> {
            let prior = order_status(state.view().world(), c.order, height)
                .unwrap()
                .map_or(0, |s| s.revision);
            let op = OperationV1 {
                business: c.order,
                ..facility_op(&m, u8::try_from(prior + 1).unwrap(), prior, action)
            };
            dispatch(&state, height, &actor(who), &op)?;
            Ok(receipt(state.view().world(), op.operation)
                .unwrap()
                .unwrap())
        };
        send(6, 11, ActionV1::Apply(c.clone())).unwrap();
        let quote = QuoteV1 {
            application: digest(&c).unwrap(),
            valid_until: 80,
            ..Pilot::new(m.clone()).quote()
        };
        send(11, 12, ActionV1::Quote(quote)).unwrap();
        send(12, 13, ActionV1::Refuse([89; 32])).unwrap();
        send(6, 16, ActionV1::Choose(actor(11))).unwrap();
        let selection = read::<Loan>(state.view().world(), "order", c.order)
            .unwrap()
            .unwrap()
            .selection()
            .unwrap();
        for i in [7, 8, 9, 2, 3] {
            send(
                i,
                18,
                ActionV1::Approve {
                    selection,
                    evidence: [i; 32],
                },
            )
            .unwrap();
        }
        send(11, 19, ActionV1::Subscribe).unwrap();
        send(1, 20, ActionV1::Reserve).unwrap();
        send(1, 21, ActionV1::Start).unwrap();
        for (i, h) in [(10, 30), (11, 40)] {
            send(9, h, ActionV1::Inspect(proof(i, true))).unwrap();
            send(
                2,
                h,
                ActionV1::Reconcile {
                    claim: [i; 32],
                    status: FinalityV1::Covered,
                    evidence: [i + 2; 32],
                },
            )
            .unwrap();
            send(1, h, ActionV1::Release([i; 32])).unwrap();
        }
        let position = |height| {
            let stored = order_status(state.view().world(), c.order, height).unwrap();
            let observed =
                reads::OrderReadV1::project(*state.network_id_ref(), height, c.order, stored)
                    .unwrap();
            assert_eq!(observed.status, stored);
            observed.status.unwrap()
        };
        let waiting = position(40);
        assert_eq!(waiting.stage, StageV1::Commissioning);
        assert_eq!((waiting.revision, waiting.covered_settlements), (18, 2));
        assert!(!replay_prefix(&state, &m));
        let cert = ActionV1::Commission([79; 32]);
        assert_eq!(send(1, 41, cert.clone()), Err(refusal(R::Unauthorized)));
        assert_eq!(send(7, 41, ActionV1::Repay(800)), Err(refusal(R::Pending)));
        assert_eq!(position(41), waiting);
        let (signer, at) = if recovery {
            let review = c.review_at().unwrap();
            assert_eq!(send(4, review, cert.clone()), Err(refusal(R::Pending)));
            (4, review + 1)
        } else {
            (9, 42)
        };
        let commissioned = send(signer, at, cert).unwrap();
        assert_eq!(commissioned.stage, StageV1::Current);
        assert_eq!(position(at).stage, StageV1::Current);
        assert!(!replay_prefix(&state, &m));
        limit_holding(&state, at + 1, &m, 11, Some(0));
        let result = if recovery {
            send(1, 151, ActionV1::Workout([80; 32])).unwrap();
            let write = |valuation| {
                ActionV1::WriteOff(RecoveryV1 {
                    valuation,
                    outstanding: 800,
                    protected: 200,
                })
            };
            assert_eq!(send(3, 152, write([79; 32])), Err(refusal(R::Evidence)));
            let loss = send(3, 152, write([81; 32])).unwrap();
            assert_eq!(
                (loss.totals.realized, loss.totals.reserved_payouts),
                (600, 200)
            );
            check_replay(&state, &m);
            send(
                6,
                153,
                ActionV1::Recover {
                    loss: loss.operation,
                    amount: 600,
                },
            )
            .unwrap()
        } else {
            send(7, 60, ActionV1::Repay(800)).unwrap();
            check_replay(&state, &m);
            send(7, 61, ActionV1::PayFee).unwrap()
        };
        check_replay(&state, &m);
        assert_eq!(result.stage, StageV1::Closed);
        let t = result.totals;
        let (owed, fee, loss) = if recovery {
            (800, 0, 600)
        } else {
            (1040, 40, 0)
        };
        assert_eq!((t.issued, t.retired, t.outstanding), (0, 0, 0));
        assert_eq!((t.fees, t.realized, t.recovered), (fee, loss, loss));
        assert_eq!((t.custody, t.reserved_payouts), (180 + owed, owed));
        assert_eq!(
            claimable(state.view().world(), m.facility, &actor(11)),
            Ok(owed)
        );
        let mut balances = opening();
        balances.insert(actor(1), 0);
        balances.insert(actor(11), 0);
        balances.insert(actor(6), if recovery { 400 } else { 1000 });
        balances.insert(actor(7), if recovery { 840 } else { 0 });
        check_balances(state.view().world(), &m, &balances, t);
    }
}
