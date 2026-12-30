//! A clearing certificate limits a later reimbursement. It never makes a payment.
use super::*;
use guidance::{
    ClearingPolicyV1, CostPurposeV1, PaidApplicationV1, PaidBatchV1, PaidCostV1, PriorityV1,
};

fn batch(m: &mut MandateV1) -> (CommitmentV1, PaidBatchV1) {
    let policy = ClearingPolicyV1 {
        deadline: 10,
        expires_at: 30,
        backed: 800,
        own_bp: 2000,
        first_loss_bp: 2500,
        funded_bp: 8000,
        sector: [14; 32],
    };
    m.rules.priority = digest(&policy).unwrap();
    let mut c = order(m);
    c.own = 0;
    c.deposits.clear();
    let row = PaidApplicationV1 {
        order: c.order,
        receipt: c.title,
        producer: digest(&c.producer).unwrap(),
        sector: policy.sector,
        requested: 900,
        priority: PriorityV1::Running,
        cost: PaidCostV1 {
            paid: 1200,
            sponsored: 200,
            own: 200,
            funded: 0,
            first_loss: 200,
            purpose: CostPurposeV1::Production,
        },
    };
    (
        c,
        PaidBatchV1 {
            mandate: m.id().unwrap(),
            policy,
            applications: vec![row],
        },
    )
}

#[test]
fn g03_only_positive_productive_fills_need_a_current_close() {
    let mut m = productive();
    let (c, batch) = batch(&mut m);
    let mut b = Book::new(&m).unwrap();
    let admin = b.fund_administration(&m.manager).unwrap();
    account_cash(&mut b, &admin).unwrap();
    let before = b.clone();
    assert_eq!(b.seal_clearing(&m.auditor, &batch, 11), Err(R::Evidence));
    assert_eq!(before, b);

    let mut x = observation(&m);
    x.disputed = true;
    b.observe(x, 12).unwrap();
    let before = b.clone();
    assert_eq!(b.seal_clearing(&m.auditor, &batch, 12), Err(R::Conflict));
    assert_eq!(before, b);

    // An excluded request remains publishable without claiming capacity.
    let mut excluded = batch.clone();
    excluded.applications[0].cost.purpose = CostPurposeV1::ExistingAsset;
    let mut empty = b.clone();
    empty.seal_clearing(&m.auditor, &excluded, 12).unwrap();
    assert_eq!(empty.check_award(&c, 13, None), Err(R::Limit));
    assert_eq!(empty.totals, b.totals);

    x.version += 1;
    x.disputed = false;
    b.observe(x, 13).unwrap();
    b.seal_clearing(&m.auditor, &batch, 13).unwrap();
    assert_eq!(b.totals, before.totals);
    b.reserve(&m, &c, 200, 20).unwrap();
    assert_eq!((b.totals.undrawn, b.totals.reserved_issue), (800, 800));
}

#[test]
fn g03_only_the_certified_recipient_can_claim_the_capped_share() {
    let mut m = sample_mandate();
    let (c, batch) = batch(&mut m);
    let mut b = Book::new(&m).unwrap();
    assert_eq!(b.check_award(&c, 11, None), Err(R::Pending));
    assert_eq!(b.seal_clearing(&m.auditor, &batch, 11), Err(R::Closed));
    let funding = b.fund_administration(&m.manager).unwrap();
    account_cash(&mut b, &funding).unwrap();
    assert_eq!(
        b.seal_clearing(&m.manager, &batch, 11),
        Err(R::Unauthorized)
    );
    assert_eq!(b.seal_clearing(&m.auditor, &batch, 10), Err(R::Pending));
    b.seal_clearing(&m.auditor, &batch, 11).unwrap();
    let before = b.clone();
    assert_eq!(b.seal_clearing(&m.auditor, &batch, 12), Err(R::Duplicate));
    assert_eq!(b.check_award(&c, 30, None), Err(R::Expired));
    let mut changed = c.clone();
    changed.title = [18; 32];
    assert_eq!(b.check_award(&changed, 11, None), Err(R::Evidence));
    changed = c.clone();
    changed.producer = actor(17);
    assert_eq!(b.check_award(&changed, 11, None), Err(R::Evidence));
    changed = c.clone();
    changed.own = 200;
    assert_eq!(b.check_award(&changed, 11, None), Err(R::Evidence));
    changed = c.clone();
    changed.principal += 1;
    changed.schedule[0].amount += 1;
    assert_eq!(b.reserve(&m, &changed, 201, 19), Err(R::Limit));
    assert_eq!(b.reserve(&m, &c, 199, 19), Err(R::Limit));
    assert_eq!(before, b);
    b.reserve(&m, &c, 200, 19).unwrap();
    assert_eq!(b.totals.undrawn, 800);
    assert_eq!(b.totals.issued, 0);
}

#[test]
fn g03_sealed_costs_reimburse_the_producer_and_never_pay_the_vendor_twice() {
    for mut m in [sample_mandate(), productive()] {
        let (c, batch) = batch(&mut m);
        let mut b = Book::new(&m).unwrap();
        let mut loan: Option<Loan> = None;
        let world = crate::state::World::default();
        let view = world.view();
        let network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed(m.root)),
        );
        let mut history = Vec::new();
        let mut index = 0u8;
        let mut step = |who, height, action: ActionV1| {
            index += 1;
            let admin = matches!(
                action,
                ActionV1::FundAdministration | ActionV1::Observe(_) | ActionV1::SealClearing(_)
            );
            let op = OperationV1 {
                facility: m.facility,
                mandate: c.mandate,
                business: if admin { m.facility } else { c.order },
                operation: [index; 32],
                prior: if admin {
                    b.revision
                } else {
                    loan.as_ref().map_or(0, |l| l.revision)
                },
                action,
            };
            let op = read_frame(&frame(&op).unwrap()).unwrap();
            let p = apply_entry(
                &mut b,
                &m,
                &actor(who),
                &op,
                loan.take(),
                height,
                journal::CivicStep::default(),
            )
            .unwrap();
            if matches!(op.action, ActionV1::Subscribe) {
                // The seal expires at 30 even though reservation is otherwise
                // lawful through that height and both title and quote last longer.
                let mut expired = b.clone();
                let expiry = OperationV1 {
                    operation: [250; 32],
                    prior: op.prior + 1,
                    action: ActionV1::Expire,
                    ..op.clone()
                };
                let mut expire = |height| {
                    apply_entry(
                        &mut expired,
                        &m,
                        &actor(9),
                        &expiry,
                        p.order.clone(),
                        height,
                        journal::CivicStep::default(),
                    )
                };
                assert!(matches!(expire(29), Err(R::Pending)));
                let refund = expire(30).unwrap();
                let held = if m.path.is_some() { 200 } else { 1000 };
                assert_eq!(refund.cash, vec![Cash::Refund(actor(11), held)]);
                assert_eq!(refund.order.unwrap().stage, StageV1::Closed);
                assert_eq!(expired.live, 0);
                assert_eq!(expired.totals.custody, m.limits.administration);
            }
            let entry = Entry {
                active: c.mandate,
                observation: None,
                signer: actor(who),
                request: op,
                cash: p.cash.clone(),
            };
            history.push((frame(&entry).unwrap(), frame(&p.receipt).unwrap()));
            // Simulate loss of the in-memory cache after every committed prefix,
            // including the seal, partial release and fee collection.
            let mut replay = journal::Replay::new(&m, 9).unwrap();
            for (operation, result) in &history {
                replay
                    .verify(
                        &view,
                        &network,
                        &m,
                        &read_frame(operation).unwrap(),
                        &read_frame(result).unwrap(),
                    )
                    .unwrap();
            }
            assert_eq!(replay.book, b);
            assert_eq!(replay.loans.get(&c.order), p.order.as_ref());
            loan = p.order;
            (p.cash, loan.as_ref().and_then(|l| l.selection().ok()))
        };
        step(1, 10, ActionV1::FundAdministration);
        if m.path.is_some() {
            step(5, 10, ActionV1::Observe(observation(&m)));
        }
        assert!(step(3, 11, ActionV1::SealClearing(batch)).0.is_empty());
        step(6, 11, ActionV1::Apply(c.clone()));
        let quote = QuoteV1 {
            application: digest(&c).unwrap(),
            valid_until: 80,
            ..Pilot::new(m.clone()).quote()
        };
        step(11, 12, ActionV1::Quote(quote));
        step(12, 13, ActionV1::Refuse([89; 32]));
        let selection = step(6, 16, ActionV1::Choose(actor(11))).1.unwrap();
        for i in [7, 8, 9, 2, 3] {
            step(
                i,
                18,
                ActionV1::Approve {
                    selection,
                    evidence: [i; 32],
                },
            );
        }
        step(11, 19, ActionV1::Subscribe);
        step(1, 20, ActionV1::Reserve);
        assert!(step(1, 21, ActionV1::Start).0.is_empty());
        for (i, h, amount) in [(10, 30, 500), (11, 40, 300)] {
            step(9, h, ActionV1::Inspect(proof(i, true)));
            step(
                2,
                h,
                ActionV1::Reconcile {
                    claim: [i; 32],
                    status: FinalityV1::Covered,
                    evidence: [i + 2; 32],
                },
            );
            let payment = step(1, h, ActionV1::Release([i; 32])).0;
            assert_eq!(
                payment,
                vec![if m.path.is_some() {
                    Cash::Issue(actor(6), amount)
                } else {
                    Cash::Pay(actor(6), amount)
                }]
            );
        }
        step(6, 60, ActionV1::Repay(800));
        step(6, 61, ActionV1::PayFee);
        assert_eq!(b.live, 0);
        assert_eq!(b.totals.custody, 180);
        assert_eq!(b.totals.retired, b.totals.issued);
    }
}
