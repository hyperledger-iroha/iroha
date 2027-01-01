//! Paid, permissionless admission of existing Taira assets to SCCP.
//!
//! A token registration identifies an asset, never an external contract. Only a
//! protocol profile can select a destination and the custody account it uses.

use super::{Error, escrow, risk, store};
use crate::{
    smartcontracts::isi::asset::isi::execute_user_numeric_asset_transfer,
    state::{StateTransaction, WorldReadOnly},
};
use iroha_data_model::{
    account::AccountId,
    asset::{AssetBalancePolicy, AssetDefinitionId, AssetId},
    bridge::SccpNetworkV1,
    isi::sccp::RegisterSccpTokenV1,
    sccp::{
        escrow::{sccp_taira_kusd_asset_definition_id, sccp_taira_xor_asset_definition_id},
        registry::SccpTokenRegistrationV1,
    },
};
use iroha_primitives::numeric::Quantity;
use mv::storage::StorageReadOnly as _;

/// Whole XOR charged to the signer in addition to ordinary execution fees.
/// Changing the debit requires a new instruction version.
pub const REGISTRATION_FEE_XOR: u64 = 10;

/// Read the paid registration of this asset definition in the given World.
#[must_use]
pub fn registration<'a>(
    world: &'a (impl WorldReadOnly + ?Sized),
    asset: &AssetDefinitionId,
) -> Option<&'a SccpTokenRegistrationV1> {
    world.sccp_tokens().get(asset)
}

fn refuse(message: &'static str) -> Error {
    Error::InvariantViolation(message.into())
}

pub(super) fn execute(
    instruction: RegisterSccpTokenV1,
    authority: &AccountId,
    state: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let world = &*state.world;
    let height = state.block_height();
    if !risk::executable(
        world.runtime_selection(),
        RegisterSccpTokenV1::WIRE_ID,
        height,
    ) {
        return Err(refuse(
            "SCCP token registration is not selected or is restricted",
        ));
    }
    if !store::parameters::get(world)
        .as_ref()
        .is_some_and(|params| params.enabled)
    {
        return Err(refuse("SCCP is disabled"));
    }
    let asset = instruction.asset_definition;
    if registration(world, &asset).is_some() {
        return Err(refuse("SCCP token already registered"));
    }
    if world.asset_definition(&asset)?.balance_scope_policy() != AssetBalancePolicy::Global {
        return Err(refuse("SCCP requires a token with global balances"));
    }

    // Baseline networks have no KUSD escrow. The protocol fixes this one profile's
    // asset and escrow. Leave all existing routes, revisions and liabilities alone.
    let kusd = SccpNetworkV1::TonTestnetKusd;
    let open_kusd =
        asset == sccp_taira_kusd_asset_definition_id() && !store::routes::contains(world, &kusd);
    if open_kusd {
        escrow::ensure_route_asset(world, kusd)?;
    }

    // Use the original block policy. Neither a supplied recipient nor an earlier
    // parameter update in the same transaction may redirect the charge.
    let sink = state
        .root_fee_policy()
        .map_err(refuse)?
        .fee_sink_account_id
        .clone();
    if &sink == authority {
        return Err(refuse("SCCP registration cannot be paid to the signer"));
    }
    execute_user_numeric_asset_transfer(
        state,
        authority,
        AssetId::of(sccp_taira_xor_asset_definition_id(), authority.clone()),
        sink,
        Quantity::from(REGISTRATION_FEE_XOR),
    )?;
    if open_kusd {
        escrow::open_empty_route(state, kusd)?;
    }
    state.world.sccp_tokens.insert(
        asset,
        SccpTokenRegistrationV1 {
            registered_by: authority.clone(),
            registered_at_height: height,
        },
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        smartcontracts::{
            Execute,
            isi::sccp::test_support::{authority, funded_xor_state, header, xor_balance},
        },
        state::{State, StateReadOnly},
    };
    use iroha_crypto::Hash;
    use iroha_data_model::{
        account::Account,
        asset::AssetDefinition,
        isi::{Register, error::MathError},
        parameter::Parameter,
        query::error::FindError,
        sccp::params::SccpParametersV1,
    };

    const XOR: u128 = 1_000_000_000;

    fn asset() -> AssetDefinitionId {
        AssetDefinitionId::from_uuid_bytes([
            0, 1, 2, 3, 4, 5, 0x46, 7, 0x88, 9, 10, 11, 12, 13, 14, 15,
        ])
        .unwrap()
    }

    fn setup(balance: u128, selected: bool) -> State {
        let payer = authority(1);
        let mut state = funded_xor_state(&payer, balance);
        if selected {
            crate::runtime::activate_additions_for_testing(&state.world, "iroha.sccp.tokens.v1")
                .unwrap();
        }
        let mut policy = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
        policy.fee_sink_account_id = authority(2);
        policy.fee_asset_id = sccp_taira_xor_asset_definition_id();
        state
            .world
            .set_parameter_for_testing(Parameter::Custom(policy.into_custom_parameter().unwrap()))
            .unwrap();
        let mut block = state.block(header(1));
        let mut tx = block.transaction();
        for account in [authority(2), authority(3)] {
            Register::account(Account::new(account))
                .execute(&payer, &mut tx)
                .unwrap();
        }
        for definition in [asset(), sccp_taira_kusd_asset_definition_id()] {
            Register::asset_definition(AssetDefinition::numeric(
                definition,
                "Token".to_owned(),
                AssetBalancePolicy::Global,
                None,
            ))
            .execute(&authority(3), &mut tx)
            .unwrap();
        }
        store::parameters::set(&mut tx, Some(SccpParametersV1::taira_default()));
        escrow::create_escrows_for(&mut tx, &escrow::BASELINE_ROUTES).unwrap();
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
        state
    }

    fn register(
        tx: &mut StateTransaction<'_, '_>,
        asset_definition: AssetDefinitionId,
    ) -> Result<(), Error> {
        RegisterSccpTokenV1 { asset_definition }.execute(&authority(1), tx)
    }

    #[test]
    fn unrelated_payer_pays_ten_xor_once_and_never_acquires_the_asset() {
        let state = setup(25 * XOR, true);
        let mut block = state.block(header(2));
        let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"register global asset"));
        let id = asset();
        let original = tx.world.asset_definition(&id).unwrap();
        register(&mut tx, id.clone()).unwrap();
        assert_eq!(original.owned_by(), &authority(3));
        assert_eq!(
            tx.world.asset_definition(&id).unwrap().owned_by(),
            original.owned_by()
        );
        assert_eq!(
            registration(tx.world(), &id),
            Some(&SccpTokenRegistrationV1 {
                registered_by: authority(1),
                registered_at_height: 2,
            })
        );
        assert!(
            register(&mut tx, id.clone())
                .unwrap_err()
                .to_string()
                .contains("already registered")
        );
        assert_eq!(xor_balance(tx.world(), &authority(1)), 15 * XOR);
        assert_eq!(xor_balance(tx.world(), &authority(2)), 10 * XOR);
        assert_eq!(store::routes::iter(tx.world()).count(), 4);
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
        let mut block = state.block(header(3));
        let mut tx = block.transaction();
        assert!(registration(tx.world(), &id).is_some());
        // An issuer can retire a token. Reusing its ID cannot inherit the listing.
        assert!(tx.world.remove_asset_definition_entry(&id).is_some());
        assert!(registration(tx.world(), &id).is_none());
    }

    #[test]
    fn kusd_opens_only_an_empty_canonical_route_and_rolls_back_atomically() {
        let state = setup(10 * XOR, true);
        let mut block = state.block(header(2));
        let network = SccpNetworkV1::TonTestnetKusd;
        let id = sccp_taira_kusd_asset_definition_id();
        {
            let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"reverted registration"));
            register(&mut tx, id.clone()).unwrap();
            let route = store::routes::get(tx.world(), &network).unwrap();
            assert!(route.revisions.is_empty());
            assert_eq!(
                route.escrow,
                escrow::escrow_account(tx.network_id(), network).unwrap()
            );
            assert_eq!(xor_balance(tx.world(), &authority(2)), 10 * XOR);
            // Simulate failure of a later instruction by dropping the transaction.
        }
        let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"committed registration"));
        assert!(registration(tx.world(), &id).is_none());
        assert!(!store::routes::contains(tx.world(), &network));
        assert_eq!(xor_balance(tx.world(), &authority(1)), 10 * XOR);
        assert_eq!(xor_balance(tx.world(), &authority(2)), 0);
        register(&mut tx, id).unwrap();
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
    }

    #[test]
    fn existing_kusd_route_is_preserved_and_fee_sink_cannot_pay_itself() {
        let state = setup(20 * XOR, true);
        let mut block = state.block(header(2));
        let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"existing route"));
        let network = SccpNetworkV1::TonTestnetKusd;
        escrow::open_empty_route(&mut tx, network).unwrap();
        let prior = store::routes::get(tx.world(), &network).unwrap().clone();
        register(&mut tx, sccp_taira_kusd_asset_definition_id()).unwrap();
        assert_eq!(store::routes::get(tx.world(), &network), Some(&prior));
        let instruction = RegisterSccpTokenV1 {
            asset_definition: asset(),
        };
        assert!(
            instruction
                .execute(&authority(2), &mut tx)
                .unwrap_err()
                .to_string()
                .contains("cannot be paid to the signer")
        );
        assert!(registration(tx.world(), &asset()).is_none());
        assert_eq!(xor_balance(tx.world(), &authority(2)), 10 * XOR);
    }

    #[test]
    fn refuses_missing_asset_inactive_runtime_disabled_protocol_and_short_payment() {
        for (balance, selected, enabled, missing, why) in [
            (10 * XOR, false, true, false, "not selected"),
            (10 * XOR, true, false, false, "disabled"),
            (10 * XOR, true, true, true, ""),
            (10 * XOR - 1, true, true, false, ""),
        ] {
            let state = setup(balance, selected);
            let mut block = state.block(header(2));
            let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"refused registration"));
            if !enabled {
                store::parameters::set(&mut tx, None);
            }
            let id = asset();
            if missing {
                tx.world.remove_asset_definition_entry(&id);
            }
            let err = register(&mut tx, id.clone()).unwrap_err();
            if missing {
                assert_eq!(err, Error::Find(FindError::AssetDefinition(id.clone())));
            } else if balance < 10 * XOR {
                assert_eq!(err, Error::Math(MathError::NotEnoughQuantity));
            } else {
                assert!(err.to_string().contains(why), "{err}");
            }
            assert!(registration(tx.world(), &id).is_none());
            assert_eq!(xor_balance(tx.world(), &authority(1)), balance);
            assert_eq!(xor_balance(tx.world(), &authority(2)), 0);
        }
    }
}
