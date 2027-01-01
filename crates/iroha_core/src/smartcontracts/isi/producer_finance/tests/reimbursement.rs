//! A clearing certificate limits a later reimbursement. It never makes a payment.
use super::*;
use guidance::{
    ClearingPolicyV1, CostPurposeV1, PaidApplicationV1, PaidBatchV1, PaidCostV1, PriorityV1,
};

mod availability;

pub(super) fn batch(m: &mut MandateV1) -> (CommitmentV1, PaidBatchV1) {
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
fn g03_filing_must_leave_time_for_selection_before_award_expiry() {
    let mut m = sample_mandate();
    let (mut c, batch) = batch(&mut m);
    let mut b = Book::new(&m).unwrap();
    let admin = b.fund_administration(&m.manager).unwrap();
    account_cash(&mut b, &admin).unwrap();
    let before = b.clone();
    assert_eq!(b.seal_clearing(&m.auditor, &batch, 28), Err(R::Expired));
    assert_eq!(b, before);
    b.seal_clearing(&m.auditor, &batch, 27).unwrap();
    for cutoff in [29, 28] {
        c.quote_until = cutoff;
        c.validate(&m).unwrap();
        let op = OperationV1 {
            mandate: c.mandate,
            facility: m.facility,
            business: c.order,
            prior: 0,
            operation: [90; 32],
            action: ActionV1::Apply(c.clone()),
        };
        let filed = apply_entry(
            &mut b,
            &m,
            &c.producer,
            &op,
            None,
            27,
            journal::CivicStep::default(),
        );
        if cutoff == 29 {
            assert!(matches!(filed, Err(R::Expired)));
            assert_eq!(b.live, 0);
        } else {
            assert_eq!(filed.unwrap().receipt.stage, StageV1::Quoting);
            assert_eq!(b.live, 1);
        }
    }
}

#[test]
fn g03_successor_seals_refuse_existing_orders_and_spent_titles() {
    use state_execution::{at, dispatch, fixture, replay_to_last};

    for paid in [true, false] {
        let (state, previous) = fixture(sample_mandate(), Mintable::Not);
        let mut pilot = Pilot::boats(previous.clone());
        if paid {
            pilot.release_all();
            pilot.step(7, 60, ActionV1::Repay(800)).unwrap();
            pilot.step(7, 61, ActionV1::PayFee).unwrap();
        } else {
            pilot.select();
            pilot.step(8, 30, ActionV1::Expire).unwrap();
        }
        let (signer, height, op) = replay_to_last(&state, &previous, &pilot);
        dispatch(&state, height, &signer, &op).unwrap();
        assert_eq!(pilot.loan.stage, StageV1::Closed);
        let mut replay = journal::Replay::new(&previous, 9).unwrap();
        {
            let view = state.view();
            let world = view.world();
            let b = read::<Book>(world, "book", previous.facility)
                .unwrap()
                .unwrap();
            for n in 1..=b.entries {
                let key = entry_key(previous.facility, n);
                let entry: Entry = decode(world.economic_records().get(&key).unwrap()).unwrap();
                let outcome = receipt(world, entry.request.operation).unwrap().unwrap();
                replay
                    .verify(world, state.network_id_ref(), &previous, &entry, &outcome)
                    .unwrap();
            }
            assert_eq!(replay.book, b);
        }

        // Install only the successor's pre-chain component rows, as in
        // fixture(). This exercise cannot supply a Parliament authorization.
        let (mut m, mut auth) = change(&previous, EconomicActionV1::Amend, 62);
        let (_, mut awards) = batch(&mut m);
        awards.policy.deadline = 63;
        awards.policy.expires_at = 100;
        m.rules.priority = digest(&awards.policy).unwrap();
        awards.mandate = m.id().unwrap();
        auth.mandate = awards.mandate;
        replay.advance(&m, &auth).unwrap();
        {
            let mut block = at(&state, 62);
            let mut tx = block.transaction();
            tx.world
                .economic_records
                .insert(key("book", m.facility), encode(&replay.book).unwrap());
            tx.world
                .economic_records
                .insert(key("terms", awards.mandate), encode(&m).unwrap());
            tx.world.economic_records.insert(
                key("origin", awards.mandate),
                encode(&replay.origins[&awards.mandate]).unwrap(),
            );
            tx.apply();
            block.commit_world_overlay_for_testing().unwrap();
        }
        // Reuse the operation identity after each refusal. Both dispatch
        // and replay must admit the corrected batch, with no consumed seal.
        let mut check = |signer: &AccountId, h, action, expected: Result<()>| {
            let request = OperationV1 {
                facility: m.facility,
                business: m.facility,
                mandate: auth.mandate,
                operation: [u8::try_from(h).unwrap(); 32],
                prior: replay.book.revision,
                action,
            };
            assert_eq!(
                dispatch(&state, h, signer, &request),
                expected.map_err(refusal)
            );
            let applied = apply_entry(
                &mut replay.book.clone(),
                &m,
                signer,
                &request,
                None,
                h,
                journal::CivicStep::default(),
            )
            .unwrap();
            let entry = Entry {
                active: auth.mandate,
                observation: None,
                signer: signer.clone(),
                request,
                cash: applied.cash,
            };
            let view = state.view();
            assert_eq!(
                replay.verify(
                    view.world(),
                    state.network_id_ref(),
                    &m,
                    &entry,
                    &applied.receipt
                ),
                expected,
            );
            assert_eq!(
                read::<Book>(view.world(), "book", m.facility)
                    .unwrap()
                    .unwrap(),
                replay.book
            );
            if expected.is_err() {
                assert!(
                    view.world()
                        .economic_records()
                        .get(&clearing_key(&m))
                        .is_none()
                );
                assert!(
                    receipt(view.world(), entry.request.operation)
                        .unwrap()
                        .is_none()
                );
            }
        };
        check(&m.manager, 62, ActionV1::FundAdministration, Ok(()));
        check(
            &m.auditor,
            64,
            ActionV1::SealClearing(awards.clone()),
            Err(R::Duplicate),
        );
        awards.applications[0].order = filed(&m, 124);
        if paid {
            for title in [pilot.loan.c.title, pilot.loan.c.schedule[0].id] {
                awards.applications[0].receipt = title;
                check(
                    &m.auditor,
                    64,
                    ActionV1::SealClearing(awards.clone()),
                    Err(R::Conflict),
                );
            }
            awards.applications[0].receipt = [125; 32];
        }
        // An expired subscription without any payment freed its title.
        check(&m.auditor, 64, ActionV1::SealClearing(awards), Ok(()));
    }
}

#[test]
fn g01_changed_path_needs_a_fresh_close_even_when_the_budget_would_match() {
    use EconomicActionV1::{Amend, Terminate, Transfer};
    for action in [Amend, Transfer] {
        let mut m = productive();
        let (_, mut awards) = batch(&mut m);
        let mut b = Book::new(&m).unwrap();
        let original = observation(&m);
        b.observe(original, 10).unwrap();
        let prior = b.exposure().guidance.unwrap();
        assert_eq!(prior.budget, 1_000);
        if action == Transfer {
            let (stopped, auth) = change(&m, Terminate, 11);
            b.successor(&auth, &stopped).unwrap();
        }
        let (mut next, mut auth) = change(&b.terms, action, 12);
        // The old close clears both depth thresholds and all other factors.
        next.path.as_mut().unwrap().minimum_depth += 1;
        auth.mandate = next.id().unwrap();
        awards.mandate = auth.mandate;
        b.successor(&auth, &next).unwrap();
        let admin = b.fund_administration(&next.manager).unwrap();
        account_cash(&mut b, &admin).unwrap();
        let mut restored: Book = decode(&encode(&b).unwrap()).unwrap();
        assert_eq!(restored.exposure().guidance, None);
        assert_eq!(restored.guidance_period(12), Err(R::Stale));
        assert_eq!(restored.observe(original, 12), Err(R::Stale));
        assert_eq!(
            restored.seal_clearing(&next.auditor, &awards, 12),
            Err(R::Stale)
        );
        assert_eq!(restored, b);

        // Reinstating a former policy also requires a new determination.
        let (mut reverted, mut auth) = change(&next, Amend, 13);
        reverted.path = m.path;
        auth.mandate = reverted.id().unwrap();
        b.successor(&auth, &reverted).unwrap();
        assert_eq!(b.exposure().guidance, None);
        assert_eq!(b.guidance_period(13), Err(R::Stale));

        let correction = guidance::ObservationV1 {
            version: 2,
            ..original
        };
        restored.observe(correction, 13).unwrap();
        let close = restored.exposure().guidance.unwrap();
        assert_eq!((close.version, close.budget), (2, prior.budget));
        restored.seal_clearing(&next.auditor, &awards, 13).unwrap();
    }
}

#[test]
fn g02_path_amendment_keeps_the_predecessor_budget_and_actual_draws_for_carry() {
    let m = productive();
    let mut pilot = Pilot::new(m.clone());
    pilot.release_all();
    let mut b = pilot.b;
    let mut correction = observation(&m);
    correction.version = 2;
    correction.trailing = 7_600;
    b.observe(correction, 45).unwrap();
    assert_eq!(b.exposure().guidance.unwrap().budget, 100);
    let (mut next, mut auth) = change(&m, EconomicActionV1::Amend, 46);
    next.path.as_mut().unwrap().target += 400;
    auth.mandate = next.id().unwrap();
    b.successor(&auth, &next).unwrap();
    assert_eq!(b.exposure().guidance, None);
    let mut x = observation(&next);
    x.quarter = 1;
    x.available_at = 110;
    x.expires_at = 190;
    b.observe(x, 110).unwrap();
    let close = b.exposure().guidance.unwrap();
    assert_eq!(close.carry, 800 - 100);
    assert_eq!(b.guidance_period(110), Ok(2));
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
