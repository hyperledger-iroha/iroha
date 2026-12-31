//! Identity-wide limits apply across wallets, including earlier settlement legs.
use super::*;
use iroha_data_model::{
    asset::uid::{AssetUidDailyWindowV1, AssetUidPolicyV1},
    isi::{asset_uid::SetAssetUidPolicyV1, error::AssetTransferAdmissionError},
};

fn share_cap(state: &State, h: u64, m: &MandateV1, members: [AccountId; 2], cap: u64) {
    let mut block = at(state, h);
    let mut tx = block.transaction_for_callback_testing();
    SetAssetUidPolicyV1 {
        policy: AssetUidPolicyV1 {
            asset_definition_id: m.currency.asset.clone(),
            uid: [41; 32],
            revision: 1,
            accounts: members.into_iter().collect(),
            holding_limit: Some(units(cap, m.currency.scale)),
            daily_window: AssetUidDailyWindowV1::UtcDay,
            daily_spend_limit: None,
            daily_outgoing_limit: None,
        },
    }
    .execute(&actor(10), &mut tx)
    .unwrap();
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
}

#[test]
fn provider_with_full_uid_can_close_but_cannot_collect_until_room_exists() {
    let (state, m) = fixture(sample_mandate(), Mintable::Not);
    let mut pilot = Pilot::boats(m.clone());
    pilot.release_all();
    pilot.step(7, 60, ActionV1::Repay(800)).unwrap();
    let (buyer, h, repay) = replay_to_last(&state, &m, &pilot);
    let provider = actor(11);
    let sibling = actor(12);
    let transfer = |height, from: &AccountId, to: &AccountId| {
        let mut block = at(&state, height);
        let mut tx = block.transaction_for_callback_testing();
        let asset = AssetId::new(m.currency.asset.clone(), from.clone());
        Transfer::asset_quantity(asset, 1_040_u64, to.clone())
            .execute(from, &mut tx)
            .unwrap();
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
    };
    // The provider's own wallet is empty. Only the sibling occupies the cap.
    transfer(h, &actor(8), &sibling);
    share_cap(&state, h, &m, [provider.clone(), sibling.clone()], 1_040);
    dispatch(&state, h, &buyer, &repay).unwrap();
    assert_eq!(
        claimable(state.view().world(), m.facility, &provider),
        Ok(1_000)
    );
    let fee = OperationV1 {
        operation: [202; 32],
        prior: repay.prior + 1,
        action: ActionV1::PayFee,
        ..repay
    };
    dispatch(&state, h + 1, &buyer, &fee).unwrap();
    let claim = facility_op(&m, 203, 1, ActionV1::ClaimReserved(1_040));
    assert_eq!(
        dispatch(&state, h + 1, &sibling, &claim),
        Err(refusal(R::Limit))
    );
    assert!(matches!(
        dispatch(&state, h + 1, &provider, &claim),
        Err(Error::AssetTransferAdmission(
            AssetTransferAdmissionError::HoldingLimitExceeded(_)
        ))
    ));
    {
        let view = state.view();
        let world = view.world();
        let result = receipt(world, fee.operation).unwrap().unwrap();
        assert_eq!(result.stage, StageV1::Closed);
        assert_eq!(
            (result.totals.reserved_payouts, result.totals.custody),
            (1_040, 1_220)
        );
        assert_eq!(claimable(world, m.facility, &provider), Ok(1_040));
        assert_eq!(claimable(world, m.facility, &sibling), Ok(0));
        assert!(receipt(world, claim.operation).unwrap().is_none());
        check_balances(
            world,
            &m,
            &BTreeMap::from([(actor(8), 160), (sibling.clone(), 1_040)]),
            result.totals,
        );
    }
    // Free the exact amount without changing the shared limit or either membership.
    transfer(h + 2, &sibling, &actor(8));
    dispatch(&state, h + 2, &provider, &claim).unwrap();
    check_replay(&state, &m);
    let view = state.view();
    let t = receipt(view.world(), claim.operation)
        .unwrap()
        .unwrap()
        .totals;
    assert_eq!((t.reserved_payouts, t.custody), (0, 180));
    assert_eq!(claimable(view.world(), m.facility, &provider), Ok(0));
    check_balances(
        view.world(),
        &m,
        &BTreeMap::from([(actor(8), 1_200), (provider, 1_040)]),
        t,
    );
}

#[test]
fn first_refund_consumes_shared_uid_room_before_the_next_wallet() {
    let (state, m) = fixture(sample_mandate(), Mintable::Not);
    let mut pilot = Pilot::boats(m.clone());
    pilot.select();
    pilot.step(1, 20, ActionV1::Reserve).unwrap();
    for payer in [6, 13, 14, 15, 16] {
        pilot.step(payer, 21, ActionV1::Deposit).unwrap();
    }
    pilot.step(8, 51, ActionV1::Expire).unwrap();
    let (signer, h, expire) = replay_to_last(&state, &m, &pilot);
    // Both 50-unit refunds fit alone. The order's canonical depositor order
    // determines which wallet can still receive its refund in this operation.
    let first = &pilot.loan.c.deposits[0].0;
    let second = &pilot.loan.c.deposits[1].0;
    share_cap(&state, h, &m, [first.clone(), second.clone()], 50);
    dispatch(&state, h, &signer, &expire).unwrap();
    check_replay(&state, &m);
    let view = state.view();
    let world = view.world();
    let result = receipt(world, expire.operation).unwrap().unwrap();
    assert_eq!(result.stage, StageV1::Closed);
    assert_eq!(
        (result.totals.reserved_payouts, result.totals.custody),
        (50, 230)
    );
    assert_eq!(claimable(world, m.facility, first), Ok(0));
    assert_eq!(claimable(world, m.facility, second), Ok(50));
    let mut expected = opening();
    expected.remove(&m.manager);
    expected.remove(second);
    check_balances(world, &m, &expected, result.totals);
}
