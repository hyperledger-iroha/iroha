//! A blocked provider does not change the senior retirement or create a second mint.
use super::*;

fn draw_mixed_order() -> (State, MandateV1, CommitmentV1) {
    let (state, m) = fixture(super::super::super::productive(), Mintable::Infinitely);
    let mut pilot = Pilot::boats(m.clone());
    pilot.loan.c.schedule[0].junior = 50;
    pilot.loan.c.schedule[1].junior = 30;
    pilot.release_all();
    let c = pilot.loan.c;
    let fund = facility_op(&m, 200, 0, ActionV1::FundAdministration);
    dispatch(&state, 10, &m.manager, &fund).unwrap();
    let observe = facility_op(&m, 201, 1, ActionV1::Observe(observation(&m)));
    dispatch(&state, 10, &m.publisher, &observe).unwrap();
    let apply = OperationV1 {
        business: c.order,
        ..facility_op(&m, 202, 0, ActionV1::Apply(c.clone()))
    };
    dispatch(&state, 11, &c.producer, &apply).unwrap();
    for (signer, h, mut op, _) in pilot.history {
        op.prior += 1; // The State journal includes Apply.
        dispatch(&state, h, &signer, &op).unwrap();
    }
    (state, m, c)
}

#[test]
fn blocked_junior_and_protection_stay_funded_while_only_senior_is_retired() {
    let (state, m, c) = draw_mixed_order();
    let provider = actor(11);
    let prior = {
        let view = state.view();
        let world = view.world();
        let status = order_status(world, c.order, 40).unwrap().unwrap();
        let t = summary(world, m.facility).unwrap().unwrap().2;
        assert_eq!((t.issued, t.retired, t.junior_released), (720, 0, 80));
        assert_eq!(
            (status.outstanding, status.junior_open, status.protection),
            (800, 80, 200)
        );
        check_balances(
            world,
            &m,
            &BTreeMap::from([
                (c.buyer.clone(), 840),
                (c.supplier.clone(), 1_200),
                (provider.clone(), 720),
            ]),
            t,
        );
        status.revision
    };
    limit_holding(&state, 60, &m, 11, Some(720));
    // Cross the senior boundary in one payment. The 20 of junior money
    // cannot be retired, and the 200 protection stays locked until payoff.
    for (h, action, legs, outstanding, returned, fee, reserved, buyer) in [
        (
            60_u8,
            ActionV1::Repay(740),
            vec![
                Cash::Lock(740),
                Cash::Retire(720),
                Cash::Reserved(provider.clone(), 20),
            ],
            60,
            20,
            0,
            20,
            100,
        ),
        (
            61,
            ActionV1::Repay(60),
            vec![
                Cash::Lock(60),
                Cash::Reserved(provider.clone(), 60),
                Cash::Reserved(provider.clone(), 200),
            ],
            0,
            80,
            0,
            280,
            40,
        ),
        (
            62,
            ActionV1::PayFee,
            vec![Cash::Lock(40), Cash::Reserved(provider.clone(), 40)],
            0,
            80,
            40,
            320,
            0,
        ),
    ] {
        let op = OperationV1 {
            business: c.order,
            ..facility_op(&m, h, prior + u64::from(h - 60), action)
        };
        let height = u64::from(h);
        assert_eq!(
            dispatch(&state, height, &c.inspector, &op),
            Err(refusal(R::Unauthorized))
        );
        dispatch(&state, height, &c.buyer, &op).unwrap();
        let view = state.view();
        let world = view.world();
        let b = read::<Book>(world, "book", m.facility).unwrap().unwrap();
        let entry: Entry = decode(
            world
                .economic_records()
                .get(&entry_key(m.facility, b.entries))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(entry.cash, legs);
        let status = order_status(world, c.order, height).unwrap().unwrap();
        assert_eq!(status.stage == StageV1::Closed, h == 62);
        assert_eq!(
            (status.outstanding, status.junior_open),
            (outstanding, outstanding)
        );
        assert_eq!(status.protection, if h == 60 { 200 } else { 0 });
        let t = b.totals;
        assert_eq!(
            (t.issued, t.retired, t.returned, t.fees),
            (720, 720, returned, fee)
        );
        assert_eq!(t.custody, 180 + status.protection + reserved);
        assert_eq!(t.reserved_payouts, reserved);
        assert_eq!(claimable(world, m.facility, &provider), Ok(reserved));
        check_balances(
            world,
            &m,
            &BTreeMap::from([
                (c.buyer.clone(), buyer),
                (c.supplier.clone(), 1_200),
                (provider.clone(), 720),
            ]),
            t,
        );
    }
    let h = m.expires + 1;
    let close = facility_op(&m, 203, 2, ActionV1::CloseAdministration);
    dispatch(&state, h, &c.inspector, &close).unwrap();
    let claim = facility_op(&m, 204, 3, ActionV1::ClaimReserved(320));
    assert_eq!(
        dispatch(&state, h, &c.buyer, &claim),
        Err(refusal(R::Limit))
    );
    assert!(dispatch(&state, h, &provider, &claim).is_err());
    check_replay(&state, &m);
    limit_holding(&state, h + 1, &m, 11, None);
    dispatch(&state, h + 1, &provider, &claim).unwrap();
    check_replay(&state, &m);
    let view = state.view();
    let t = receipt(view.world(), claim.operation)
        .unwrap()
        .unwrap()
        .totals;
    assert_eq!(
        (t.issued, t.retired, t.returned, t.fees),
        (720, 720, 80, 40)
    );
    assert_eq!((t.custody, t.reserved_payouts), (0, 0));
    assert_eq!(claimable(view.world(), m.facility, &provider), Ok(0));
    check_balances(
        view.world(),
        &m,
        &BTreeMap::from([
            (m.manager.clone(), 180),
            (c.supplier, 1_200),
            (provider, 1_040),
        ]),
        t,
    );
}
