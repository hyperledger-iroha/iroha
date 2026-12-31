//! Settlement from an economic vault after mandatory UID enrollment is activated.
use super::*;
use iroha_data_model::{
    asset::uid_enrollment::AssetUidSystemAccountV1,
    isi::asset_uid_enrollment::{ActivateAssetUidEnrollmentV1, SetAssetUidSystemAccountV1},
};

fn system(
    tx: &mut StateTransaction<'_, '_>,
    m: &MandateV1,
    account_id: AccountId,
    revision: u64,
    enabled: bool,
) {
    SetAssetUidSystemAccountV1 {
        account: AssetUidSystemAccountV1 {
            asset_definition_id: m.currency.asset.clone(),
            account_id,
            revision,
            enabled,
        },
    }
    .execute(&actor(10), tx)
    .unwrap();
}

#[test]
fn enrolled_economic_vault_pays_active_provider_and_reserves_revoked_income() {
    let (state, m) = fixture(sample_mandate(), Mintable::Not);
    let mut pilot = Pilot::boats(m.clone());
    pilot.release_all();
    pilot.step(7, 60, ActionV1::Repay(300)).unwrap();
    let (buyer, h, partial) = replay_to_last(&state, &m, &pilot);
    let provider = actor(11);
    // The asset owner reconciles the entire live supply. Economic custody
    // is an enrolled system account, with no native conditional escrow row.
    {
        let mut block = at(&state, h);
        let mut tx = block.transaction_for_callback_testing();
        for account in [
            buyer.clone(),
            actor(8),
            m.custody(),
            provider.clone(),
            m.manager.clone(),
        ] {
            system(&mut tx, &m, account, 1, true);
        }
        ActivateAssetUidEnrollmentV1 {
            asset_definition_id: m.currency.asset.clone(),
        }
        .execute(&actor(10), &mut tx)
        .unwrap();
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
    }
    dispatch(&state, h, &buyer, &partial).unwrap();
    {
        let view = state.view();
        let world = view.world();
        let t = receipt(world, partial.operation).unwrap().unwrap().totals;
        assert_eq!(
            (t.outstanding, t.custody, t.reserved_payouts),
            (500, 380, 0)
        );
        check_balances(
            world,
            &m,
            &BTreeMap::from([
                (buyer.clone(), 540),
                (actor(8), 1_200),
                (provider.clone(), 300),
            ]),
            t,
        );
    }
    let update = |height, account: &AccountId, revision, enabled| {
        let mut block = at(&state, height);
        let mut tx = block.transaction_for_callback_testing();
        system(&mut tx, &m, account.clone(), revision, enabled);
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
    };
    let finish = OperationV1 {
        operation: [202; 32],
        prior: partial.prior + 1,
        action: ActionV1::Repay(500),
        ..partial
    };
    update(h + 1, &provider, 2, false);
    // An inactive recipient may accrue a credit. An inactive payer may not
    // discharge debt without a successful debit, even in the same operation.
    update(h + 1, &buyer, 2, false);
    assert!(dispatch(&state, h + 1, &buyer, &finish).is_err());
    assert!(
        receipt(state.view().world(), finish.operation)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        claimable(state.view().world(), m.facility, &provider),
        Ok(0)
    );
    update(h + 2, &buyer, 3, true);
    dispatch(&state, h + 2, &buyer, &finish).unwrap();
    let fee = OperationV1 {
        operation: [203; 32],
        prior: finish.prior + 1,
        action: ActionV1::PayFee,
        ..finish
    };
    dispatch(&state, h + 3, &buyer, &fee).unwrap();
    {
        let view = state.view();
        let receipt = receipt(view.world(), fee.operation).unwrap().unwrap();
        assert_eq!(receipt.stage, StageV1::Closed);
        let t = receipt.totals;
        assert_eq!((t.outstanding, t.returned, t.fees), (0, 800, 40));
        assert_eq!((t.custody, t.reserved_payouts), (920, 740));
        check_balances(
            view.world(),
            &m,
            &BTreeMap::from([(actor(8), 1_200), (provider.clone(), 300)]),
            t,
        );
    }
    let after = m.expires + 1;
    let close = facility_op(&m, 204, 1, ActionV1::CloseAdministration);
    dispatch(&state, after, &actor(12), &close).unwrap();
    let claim = facility_op(&m, 205, 2, ActionV1::ClaimReserved(740));
    assert!(dispatch(&state, after, &provider, &claim).is_err());
    assert!(
        receipt(state.view().world(), claim.operation)
            .unwrap()
            .is_none()
    );
    check_provider(&state, &m, after, 300, 2);
    check_replay(&state, &m);
    update(after + 1, &provider, 3, true);
    dispatch(&state, after + 1, &provider, &claim).unwrap();
    check_provider(&state, &m, after + 1, 1_040, 3);
    check_replay(&state, &m);
}
