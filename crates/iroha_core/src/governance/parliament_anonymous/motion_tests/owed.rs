//! A payment that its recipient cannot receive stays reserved for that person alone. A restart
//! refuses a changed, missing or invented record of it.

use iroha_data_model::{
    asset::{AssetId, AssetTransferAvailability},
    block::BlockHeader,
    governance::economics::{ActionV1, OperationV1},
    isi::{
        Mint, SetAssetTransferAvailability, error::InstructionExecutionError,
        producer_finance::ExecuteEconomicOperationV1,
    },
};
use mv::storage::StorageReadOnly;

use super::{
    Stage,
    town::{Town, at, person},
};
use crate::{
    smartcontracts::{Execute, isi::producer_finance::claimable},
    state::{StateTransaction, WorldReadOnly},
};

/// Run `step`, which may move money, in the next block. A refused step changes nothing.
fn pay(
    town: &mut Town,
    step: impl FnOnce(&mut StateTransaction<'_, '_>) -> Result<(), InstructionExecutionError>,
) -> Result<(), String> {
    town.height += 1;
    town.now_ms += 1_000;
    let height = town.height.try_into().expect("a height");
    let mut block = town
        .state
        .block(BlockHeader::new(height, None, None, town.now_ms, 0));
    let mut tx = block.transaction_for_callback_testing();
    let result = step(&mut tx);
    assert!(!tx.is_execution_deferred(), "a node could not decide");
    result.map_err(|error| error.to_string())?;
    tx.apply();
    block
        .commit_world_overlay_for_testing()
        .expect("publish the block");
    Ok(())
}

/// Every record of a payment that somebody is owed.
fn owed(town: &Town) -> Vec<(String, Vec<u8>)> {
    town.state
        .view()
        .world()
        .economic_records()
        .iter()
        .filter(|(name, _)| name.starts_with("payout/"))
        .map(|(name, row)| (name.clone(), row.clone()))
        .collect()
}

/// Restore the network with `row` under `name`.
fn restored_with(town: &mut Town, name: &str, row: Option<Vec<u8>>) -> Result<(), String> {
    town.transact(|tx| {
        match row {
            Some(row) => tx.world.economic_records.insert(name.to_owned(), row),
            None => tx.world.economic_records.remove(name.to_owned()),
        };
        Ok(())
    })
    .expect("change the record");
    town.restore()
}

#[test]
fn a_restart_refuses_a_changed_or_missing_payment_that_somebody_is_owed() {
    let mut town = Town::new(30);
    let grant = town.grant();
    town.officers_accept(&grant);
    let second = town.carry_assemblies(&grant);
    town.carry(&at(&grant, Stage::CitizenAssent(second)), 0, 0);

    let terms = town.terms();
    let (manager, asset) = (terms.manager.clone(), terms.currency.asset.clone());
    let (issuer, stranger) = (person(0xf0), town.proposer.clone());
    let request = |operation: u8, prior, action| {
        ExecuteEconomicOperationV1::new(&OperationV1 {
            facility: terms.facility,
            business: terms.facility,
            mandate: terms.id().expect("the mandate"),
            operation: [operation; 32],
            prior,
            action,
        })
        .expect("a request")
    };
    let incoming = |revision, availability| {
        SetAssetTransferAvailability::new(
            manager.clone(),
            asset.clone(),
            revision,
            availability,
            AssetTransferAvailability::Enabled,
            None,
        )
    };
    // The manager pays for the administration and can then no longer receive this money.
    let paid = terms.limits.administration;
    pay(&mut town, |tx| {
        Mint::asset_quantity(paid, AssetId::new(asset.clone(), manager.clone()))
            .execute(&issuer, tx)
    })
    .expect("the manager has the money");
    pay(&mut town, |tx| {
        request(200, 0, ActionV1::FundAdministration).execute(&manager, tx)
    })
    .expect("fund the administration");
    pay(&mut town, |tx| {
        incoming(0, AssetTransferAvailability::Disabled).execute(&issuer, tx)
    })
    .expect("stop the manager's incoming transfers");

    // Anyone may close an expired administration. The refund stays in custody.
    town.height = terms.expires;
    pay(&mut town, |tx| {
        request(201, 1, ActionV1::CloseAdministration).execute(&stranger, tx)
    })
    .expect("close the administration");
    let due = |town: &Town| claimable(town.state.view().world(), terms.facility, &manager);
    assert_eq!(due(&town), Ok(paid));
    assert_eq!(town.restore(), Ok(()));

    town.restart();
    assert_eq!(due(&town), Ok(paid));
    let rows = owed(&town);
    let [(name, row)] = rows.as_slice() else {
        panic!("one person is owed one payment: {rows:?}")
    };
    let mut changed = row.clone();
    *changed.last_mut().expect("a record") ^= 1;
    for wrong in [None, Some(changed)] {
        assert!(restored_with(&mut town, name, wrong).is_err());
    }
    assert_eq!(restored_with(&mut town, name, Some(row.clone())), Ok(()));
    let nobody = format!("payout/{}", "ab".repeat(32));
    assert!(restored_with(&mut town, &nobody, Some(row.clone())).is_err());
    assert_eq!(restored_with(&mut town, &nobody, None), Ok(()));

    // Only the manager can claim, and only when the ordinary limits let the money in.
    let claim = || request(202, 2, ActionV1::ClaimReserved(paid));
    for signer in [&stranger, &manager] {
        assert!(pay(&mut town, |tx| claim().execute(signer, tx)).is_err());
    }
    assert_eq!(due(&town), Ok(paid));
    pay(&mut town, |tx| {
        incoming(1, AssetTransferAvailability::Enabled).execute(&issuer, tx)
    })
    .expect("allow the manager's incoming transfers");
    pay(&mut town, |tx| claim().execute(&manager, tx)).expect("the manager claims the refund");
    assert_eq!(due(&town), Ok(0));
    assert!(owed(&town).is_empty());
    town.restart();
    assert_eq!(due(&town), Ok(0));
    assert!(pay(&mut town, |tx| claim().execute(&manager, tx)).is_err());
}
