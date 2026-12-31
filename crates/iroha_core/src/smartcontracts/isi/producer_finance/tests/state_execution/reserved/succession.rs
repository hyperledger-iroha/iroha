//! Protected and recovered principal, and the outgoing administrator's own refund.
use super::*;

#[test]
fn blocked_write_off_and_recoveries_close_the_order_and_preserve_the_provider_credit() {
    let (state, m) = fixture(sample_mandate(), Mintable::Not);
    let mut pilot = Pilot::boats(m.clone());
    pilot.release_all();
    pilot.step(1, 151, ActionV1::Workout([1; 32])).unwrap();
    pilot
        .step(
            3,
            152,
            ActionV1::WriteOff(RecoveryV1 {
                outstanding: 800,
                protected: 200,
                valuation: [2; 32],
            }),
        )
        .unwrap();
    let (auditor, height, write_off) = replay_to_last(&state, &m, &pilot);
    let provider = actor(11);
    limit_holding(&state, height, &m, 11, Some(0));
    dispatch(&state, height, &auditor, &write_off).unwrap();

    // The protection is already in custody. Only recovery debits the buyer.
    let check = |op: &OperationV1, recovered, stage| {
        let view = state.view();
        let world = view.world();
        let outcome = receipt(world, op.operation).unwrap().unwrap();
        assert_eq!(outcome.stage, stage);
        let t = outcome.totals;
        assert_eq!(
            (t.outstanding, t.realized, t.recovered),
            (0, 600, recovered)
        );
        assert_eq!((t.returned, t.fees, t.retired), (200 + recovered, 0, 0));
        assert_eq!(
            (t.reserved_payouts, t.custody),
            (200 + recovered, 380 + recovered)
        );
        assert_eq!(claimable(world, m.facility, &provider), Ok(200 + recovered));
        assert_eq!(claimable(world, m.facility, &auditor), Ok(0));
        let origin = mandate_summary(world, op.mandate).unwrap().unwrap();
        assert_eq!(
            (origin.totals.custody, origin.totals.reserved_payouts),
            (0, 0)
        );
        check_balances(
            world,
            &m,
            &BTreeMap::from([(actor(7), 840 - recovered), (actor(8), 1_200)]),
            t,
        );
    };
    check(&write_off, 0, StageV1::Impaired);
    let after = m.expires + 1;
    let close = facility_op(&m, 204, 1, ActionV1::CloseAdministration);
    assert_eq!(
        dispatch(&state, after, &actor(12), &close),
        Err(refusal(R::Pending))
    );
    let recover = |id, prior| OperationV1 {
        operation: [id; 32],
        prior,
        action: ActionV1::Recover {
            loss: write_off.operation,
            amount: 300,
        },
        ..write_off.clone()
    };
    let first = recover(202, write_off.prior + 1);
    dispatch(&state, after, &actor(7), &first).unwrap();
    check(&first, 300, StageV1::Impaired);
    let last = recover(203, first.prior + 1);
    dispatch(&state, after + 1, &actor(7), &last).unwrap();
    check(&last, 600, StageV1::Closed);
    dispatch(&state, after + 2, &actor(12), &close).unwrap();
    check_replay(&state, &m);

    let claim = facility_op(&m, 205, 2, ActionV1::ClaimReserved(800));
    assert_eq!(
        dispatch(&state, after + 2, &auditor, &claim),
        Err(refusal(R::Limit))
    );
    assert!(dispatch(&state, after + 2, &provider, &claim).is_err());
    limit_holding(&state, after + 3, &m, 11, None);
    dispatch(&state, after + 3, &provider, &claim).unwrap();
    check_replay(&state, &m);
    let view = state.view();
    let world = view.world();
    let t = receipt(world, claim.operation).unwrap().unwrap().totals;
    assert_eq!((t.custody, t.reserved_payouts), (0, 0));
    assert_eq!((t.realized, t.recovered, t.returned), (600, 600, 800));
    assert_eq!(claimable(world, m.facility, &provider), Ok(0));
    check_balances(
        world,
        &m,
        &BTreeMap::from([
            (m.manager.clone(), 180),
            (actor(7), 240),
            (actor(8), 1_200),
            (provider, 800),
        ]),
        t,
    );
}

#[test]
fn blocked_handover_refund_remains_the_original_administrators_after_closure() {
    // Succession is a reducer and replay test. No authorization is installed
    // in the component World while binding ballots remain unqualified.
    let world = World::default();
    let view = world.view();
    let m = sample_mandate();
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(Hash::prehashed(m.root)),
    );
    let (ended, stop) = change(&m, EconomicActionV1::Terminate, 11);
    let (next, transfer) = change(&ended, EconomicActionV1::Transfer, 12);
    let mut replay = journal::Replay::new(&m, 9).unwrap();
    let run = |replay: &mut journal::Replay,
               signer: &AccountId,
               height,
               request: OperationV1|
     -> Result<Vec<Cash>> {
        let mut book = replay.book.clone();
        // Resolve the request's own terms, as prepare() does for stale claims.
        let terms = if request.mandate == m.id()? {
            &m
        } else {
            &next
        };
        let mut changes = payout::Changes::default();
        let applied = journal::apply_with_payouts(
            &mut book,
            terms,
            signer,
            &request,
            None,
            (height, journal::CivicStep::default()),
            |b, cash| {
                changes.settle(
                    b,
                    &request,
                    signer,
                    cash,
                    |owner| Ok(replay.payouts.get(owner).copied().unwrap_or_default()),
                    |_, owner, _| Ok(owner == &m.manager && height <= next.expires),
                )
            },
        )?;
        let entry = Entry {
            active: replay.book.terms.id()?,
            signer: signer.clone(),
            request,
            cash: applied.cash,
            observation: None,
        };
        let mut expected = replay.payouts.clone();
        changes.commit(&mut expected);
        if matches!(entry.cash.last(), Some(Cash::Reserved(..))) {
            let mut redirected = entry.clone();
            *redirected.cash.last_mut().unwrap() = Cash::Reserved(next.manager.clone(), 180);
            assert!(
                replay
                    .verify(&view, &network, terms, &redirected, &applied.receipt)
                    .is_err()
            );
        }
        replay.verify(&view, &network, terms, &entry, &applied.receipt)?;
        assert_eq!(replay.payouts, expected);
        assert_eq!(replay.book, book);
        Ok(entry.cash)
    };
    assert_eq!(
        run(
            &mut replay,
            &m.manager,
            10,
            facility_op(&m, 200, 0, ActionV1::FundAdministration)
        )
        .unwrap(),
        [Cash::Lock(180)]
    );
    replay.advance(&ended, &stop).unwrap();
    replay.advance(&next, &transfer).unwrap();
    assert_eq!(
        run(
            &mut replay,
            &next.manager,
            13,
            facility_op(&next, 201, 1, ActionV1::FundAdministration)
        )
        .unwrap(),
        [Cash::Lock(180), Cash::Reserved(m.manager.clone(), 180)]
    );
    assert_eq!(replay.book.administrator.as_ref(), Some(&next.manager));
    let t = replay.book.totals;
    assert_eq!(
        (t.custody, t.administration, t.reserved_payouts),
        (360, 180, 180)
    );
    assert_eq!(replay.payouts[&m.manager].financial, 180);
    assert!(!replay.payouts.contains_key(&next.manager));
    let after = next.expires + 1;
    assert_eq!(
        run(
            &mut replay,
            &actor(12),
            after,
            facility_op(&next, 202, 2, ActionV1::CloseAdministration)
        )
        .unwrap(),
        [Cash::Refund(next.manager.clone(), 180)]
    );
    let t = replay.book.totals;
    assert_eq!(
        (t.custody, t.administration, t.reserved_payouts),
        (180, 0, 180)
    );
    assert!(is_live(&replay.book));
    let claim = facility_op(&next, 203, 3, ActionV1::ClaimReserved(180));
    assert_eq!(
        run(&mut replay, &next.manager, after, claim.clone()),
        Err(R::Limit)
    );
    let stale = facility_op(&m, 203, 3, ActionV1::ClaimReserved(180));
    assert_eq!(run(&mut replay, &m.manager, after, stale), Err(R::Stale));
    assert_eq!(
        run(&mut replay, &m.manager, after, claim).unwrap(),
        [Cash::Pay(m.manager.clone(), 180)]
    );
    assert!(replay.payouts.is_empty());
    assert_eq!(replay.book.totals, TotalsV1::default());
    assert!(!is_live(&replay.book));
}
