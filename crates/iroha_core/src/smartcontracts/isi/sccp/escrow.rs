//! Route escrows and their custody guards (`specs/sccp.md` §4.15). Owner: ws32; ws20
//! implemented the escrow identity and recognition.
//!
//! One core-created escrow account per route, derived from the live `NetworkId` without the
//! revision and created at genesis. Core rejects every non-SCCP debit, credit, registration or
//! unregistration of it (the guards live in `asset.rs` and `domain.rs` and call
//! [`is_escrow`]), and `balance(escrow(route)) = Σ_r liability(r) + stranded(route)`.
//!
//! Only three movements touch an escrow: [`lock`] (credit by an outbound record or voluntary
//! reconciliation contribution), [`release`]
//! (debit by an inbound release, an outbound refund or a Parliament-enacted
//! `ReleaseStranded`) and [`strand`], which keeps the amount in the escrow and books it as
//! `stranded(route)`. Liability bookkeeping belongs to the callers. [`precheck_release`] runs
//! every guard of a release without mutating state, so settlement can hold a message whose
//! credit the movement would refuse.

use super::{Error, store};
use crate::{
    runtime::catalog::SccpRouteInventory,
    smartcontracts::{
        Execute,
        isi::{asset::isi as asset_isi, helpers::ensure_custody_account},
    },
    state::{StateReadOnly, StateTransaction, WorldReadOnly},
};
use iroha_data_model::{
    NetworkId,
    account::{Account, AccountId},
    asset::{AssetBalancePolicy, AssetDefinitionId, AssetId},
    bridge::SccpNetworkV1,
    isi::Register,
    sccp::{
        escrow::{sccp_network_escrow_account_id_v1, sccp_route_asset_definition_id},
        registry::{SCCP_ROUTE_NETWORKS_V1, SccpRouteV1},
    },
};
use iroha_primitives::numeric::{Numeric, Quantity};

pub(in crate::smartcontracts::isi) mod preflight;
pub(super) use preflight::PreparedReleases;

/// Decimal scale of every route's asset; every SCCP amount is in these Taira units (§0, §3.2).
pub const SCCP_ASSET_SCALE: u32 = 9;

/// Return the escrow account of `network`'s route under `network_id`, or `None` for the Taira
/// profile, which has no route.
#[must_use]
pub fn escrow_account(network_id: &NetworkId, network: SccpNetworkV1) -> Option<AccountId> {
    sccp_network_escrow_account_id_v1(network_id, network)
}

/// Convert `amount` Taira units into the canonical quantity of a route's asset.
///
/// # Errors
///
/// Fails when the amount does not form a canonical quantity.
pub fn unit_quantity(amount: u128) -> Result<Quantity, Error> {
    Numeric::try_new(amount, SCCP_ASSET_SCALE)
        .map_err(|error| error.to_string())
        .and_then(|numeric| Quantity::try_from_numeric(numeric).map_err(|error| error.to_string()))
        .map_err(|error| {
            Error::InvariantViolation(
                format!("SCCP: amount {amount} is not a quantity: {error}").into(),
            )
        })
}

/// The four escrow registrations in the installed baseline, in execution order.
/// The set of profiles known to a new binary must never extend this list.
pub(super) const BASELINE_ROUTES: [SccpNetworkV1; 4] = [
    SccpNetworkV1::EthereumMainnet,
    SccpNetworkV1::BscMainnet,
    SccpNetworkV1::TonMainnet,
    SccpNetworkV1::TonTestnet,
];

/// The published SCCP foundations also provision the separate TON testnet KUSD escrow. A
/// network that signed one creates these five at every replay of its genesis.
pub(super) const FOUNDATION_ROUTES: [SccpNetworkV1; 5] = [
    SccpNetworkV1::EthereumMainnet,
    SccpNetworkV1::BscMainnet,
    SccpNetworkV1::TonMainnet,
    SccpNetworkV1::TonTestnet,
    SccpNetworkV1::TonTestnetKusd,
];

/// The testnets foundations also provision the escrows of Solana testnet and Ethereum Sepolia.
/// They carry every route of this release. Extending the registry requires another recipe and
/// another list.
pub(super) const TESTNETS_FOUNDATION_ROUTES: [SccpNetworkV1; 7] = SCCP_ROUTE_NETWORKS_V1;

/// What the signed genesis of this network founds.
///
/// The original signed foundation is installed before the first transaction. Neither a copied
/// custom parameter nor the operator account selects a recipe.
///
/// # Errors
///
/// Fails when this release cannot compile its foundations.
pub(super) fn founding_inventory(
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<SccpRouteInventory, Error> {
    crate::runtime::release_catalog()
        .and_then(|catalog| {
            catalog.sccp_route_inventory(state_transaction.world.runtime_selection())
        })
        .map_err(|error| Error::InvariantViolation(format!("SCCP foundation: {error}").into()))
}

/// Create the route escrow accounts and empty routes (genesis, §4.1).
///
/// Each escrow is registered as its own authority with the effects and events of an ordinary
/// `Register<Account>`, before its route exists, so the escrow guards cannot refuse it; once
/// the route is stored, no ordinary registration or unregistration of it succeeds.
///
/// # Errors
///
/// Fails when a route or escrow account already exists.
pub fn create_route_escrows(state_transaction: &mut StateTransaction<'_, '_>) -> Result<(), Error> {
    let routes: &[SccpNetworkV1] = match founding_inventory(state_transaction)? {
        SccpRouteInventory::Baseline => &BASELINE_ROUTES,
        SccpRouteInventory::TonTestnetKusd => &FOUNDATION_ROUTES,
        SccpRouteInventory::Testnets => &TESTNETS_FOUNDATION_ROUTES,
    };
    create_escrows_for(state_transaction, routes)
}

/// Register each escrow and its empty revision history in the selected order.
pub(super) fn create_escrows_for(
    state_transaction: &mut StateTransaction<'_, '_>,
    routes: &[SccpNetworkV1],
) -> Result<(), Error> {
    let network_id = *state_transaction.network_id();
    for &network in routes {
        if store::routes::contains(&*state_transaction.world, &network) {
            return Err(Error::InvariantViolation(
                format!("SCCP: route {} already exists", network.profile_key()).into(),
            ));
        }
        let escrow = escrow_account(&network_id, network).ok_or_else(|| {
            Error::InvariantViolation(
                format!("SCCP: {} has no route", network.profile_key()).into(),
            )
        })?;
        Register::account(Account::new(escrow.clone())).execute(&escrow, state_transaction)?;
        let route = SccpRouteV1::empty(network, escrow).ok_or_else(|| {
            Error::InvariantViolation(
                format!("SCCP: {} has no route", network.profile_key()).into(),
            )
        })?;
        store::routes::insert(state_transaction, network, route)?;
    }
    Ok(())
}

/// Create protocol custody and the empty revision history for a verified profile.
/// Only a matching paid token registration calls this, on a network founded without the route.
pub(super) fn open_empty_route(
    state_transaction: &mut StateTransaction<'_, '_>,
    network: SccpNetworkV1,
) -> Result<(), Error> {
    let refuse = |reason: &str| {
        Error::InvariantViolation(format!("SCCP: {} {reason}", network.profile_key()).into())
    };
    if store::routes::contains(&*state_transaction.world, &network) {
        return Err(refuse("already has its route"));
    }
    let escrow = escrow_account(state_transaction.network_id(), network)
        .ok_or_else(|| refuse("has no route"))?;
    let route =
        SccpRouteV1::empty(network, escrow.clone()).ok_or_else(|| refuse("has no route"))?;
    if !ensure_custody_account(&escrow, state_transaction)? {
        return Err(refuse("already has an escrow account"));
    }
    store::routes::insert(state_transaction, network, route)?;
    Ok(())
}

/// Return the definition of the asset `network`'s route carries (§2.3).
///
/// # Errors
///
/// Fails for the Taira profile, which has no route.
pub(super) fn route_asset(network: SccpNetworkV1) -> Result<AssetDefinitionId, Error> {
    sccp_route_asset_definition_id(network).ok_or_else(|| {
        Error::InvariantViolation(format!("SCCP: {} has no route", network.profile_key()).into())
    })
}

/// Check that the network defines the asset of `network`'s route as every escrow movement needs it
/// (§4.14.3 P6). `RegisterRoute` runs this for each revision; the definition then stays
/// ([`ensure_asset_definitions_not_retained_by_routes`]).
///
/// Core cannot tell who defined the asset: whoever proposes the route checks its owner.
///
/// # Errors
///
/// Fails when the asset is not defined, does not keep global balances, which are the ones the
/// escrow and every release name, or keeps fewer decimals than SCCP amounts have.
pub(super) fn ensure_route_asset(
    world: &(impl WorldReadOnly + ?Sized),
    network: SccpNetworkV1,
) -> Result<(), Error> {
    let definition = world.asset_definition(&route_asset(network)?)?;
    let refuse = |reason: &str| {
        Error::InvariantViolation(
            format!(
                "SCCP: the asset of route {} {reason}",
                network.profile_key()
            )
            .into(),
        )
    };
    if definition.balance_scope_policy() != AssetBalancePolicy::Global {
        return Err(refuse("does not keep global balances"));
    }
    if definition
        .spec()
        .scale()
        .is_some_and(|scale| scale < SCCP_ASSET_SCALE)
    {
        return Err(refuse(&format!(
            "keeps fewer than {SCCP_ASSET_SCALE} decimals"
        )));
    }
    Ok(())
}

/// Return the balance id of `network`'s registered route escrow in the route's asset.
fn escrow_asset(
    world: &(impl WorldReadOnly + ?Sized),
    network: SccpNetworkV1,
) -> Result<AssetId, Error> {
    let route = store::routes::get(world, &network).ok_or_else(|| {
        Error::InvariantViolation(
            format!("SCCP: route {} is not registered", network.profile_key()).into(),
        )
    })?;
    Ok(AssetId::of(route_asset(network)?, route.escrow.clone()))
}

/// Lock `amount` Taira units of the route's asset from `from` into `network`'s route escrow for an
/// outbound message or a domain-separated reconciliation contribution.
///
/// `from` must be the transaction authority: only its own balance can be locked.
///
/// # Errors
///
/// Fails when the route is not registered or the transfer is refused (balance, policy).
pub fn lock(
    state_transaction: &mut StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    from: &AccountId,
    amount: u128,
    binding: [u8; 32],
) -> Result<(), Error> {
    let escrow = escrow_asset(&*state_transaction.world, network)?;
    let source = AssetId::of(escrow.definition().clone(), from.clone());
    asset_isi::execute_sccp_escrow_lock(
        state_transaction,
        from,
        source,
        escrow,
        unit_quantity(amount)?,
        binding,
    )
}

/// Release `amount` Taira units of the route's asset from `network`'s route escrow to the existing
/// account `to`, bound to the record `record_id`.
///
/// # Errors
///
/// Fails when the route is not registered, `to` does not exist or transfer control refuses
/// the credit.
pub fn release(
    state_transaction: &mut StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    to: &AccountId,
    amount: u128,
    record_id: [u8; 32],
) -> Result<(), Error> {
    let escrow = escrow_asset(&*state_transaction.world, network)?;
    let destination = AssetId::of(escrow.definition().clone(), to.clone());
    asset_isi::execute_sccp_escrow_release(
        state_transaction,
        escrow,
        destination,
        unit_quantity(amount)?,
        record_id,
    )
}

/// Check, without mutating state, that [`release`] of `amount` Taira units from `network`'s
/// route escrow to the existing account `to` passes every guard of the release movement
/// (§4.12.3 step 6, §4.16).
///
/// # Errors
///
/// Returns the refusal the release would report: the route is not registered, `to` does not
/// exist, or the movement's transfer control, holding limit, custody, usage or privacy policy
/// refuses the credit.
pub fn precheck_release(
    state_transaction: &StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    to: &AccountId,
    amount: u128,
) -> Result<(), Error> {
    precheck_releases(state_transaction, network, &[Some((to, amount)), None])
        .map_err(|(_, error)| error)
}

/// Check the ordered nonzero credits of one settlement before either moves money.
/// Inbound settlement supplies at most two credits after coalescing a self fee sink;
/// refunds use one. The fixed slots borrow accounts and cannot contain more than two
/// credits. A refusal retains its occupied-credit index for the caller's pending reason.
pub(super) fn precheck_releases(
    state_transaction: &StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    credits: &[Option<(&AccountId, u128)>; 2],
) -> Result<(), (usize, Error)> {
    PreparedReleases::new(state_transaction, network, credits)?
        .map_or(Ok(()), |prepared| prepared.check(state_transaction))
}

/// Book `amount` Taira units that stay in `network`'s escrow as `stranded(route)` (§4.16).
///
/// # Errors
///
/// Fails when the route is not registered or `stranded` would overflow.
pub fn strand(
    state_transaction: &mut StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    amount: u128,
) -> Result<(), Error> {
    let mut route = store::routes::get(&*state_transaction.world, &network)
        .cloned()
        .ok_or_else(|| {
            Error::InvariantViolation(
                format!("SCCP: route {} is not registered", network.profile_key()).into(),
            )
        })?;
    route.stranded = route
        .stranded
        .checked_add(amount)
        .ok_or_else(|| Error::InvariantViolation("SCCP: stranded amount overflows".into()))?;
    store::routes::insert(state_transaction, network, route)?;
    Ok(())
}

/// Refuse to `context` while a route with a registered revision carries one of `definitions`.
///
/// Retiring a definition deletes every balance of it, and the escrow balance backs what the route
/// owes (§4.15). A revision that was ever active stays registered, so its asset does too.
///
/// # Errors
///
/// Names the first route that carries one of `definitions`.
pub(crate) fn ensure_asset_definitions_not_retained_by_routes(
    world: &(impl WorldReadOnly + ?Sized),
    definitions: &std::collections::BTreeSet<AssetDefinitionId>,
    context: &str,
) -> Result<(), Error> {
    for (network, route) in store::routes::iter(world) {
        let asset = route_asset(*network)?;
        if !route.revisions.is_empty() && definitions.contains(&asset) {
            return Err(Error::InvariantViolation(
                format!(
                    "cannot {context}: asset definition {asset} backs the escrow of SCCP route {}",
                    network.profile_key()
                )
                .into(),
            ));
        }
    }
    Ok(())
}

/// Return whether `account` is the escrow of a registered route.
#[must_use]
pub fn is_escrow(world: &(impl WorldReadOnly + ?Sized), account: &AccountId) -> bool {
    !store::routes::is_empty(world)
        && store::routes::iter(world).any(|(_, route)| route.escrow == *account)
}

/// Return whether `account` is the escrow id of one of `network_id`'s routes. Escrow ids
/// derive from the `NetworkId` alone, so this holds before `InitializeSccpV1` creates them.
///
/// Parameters naming accounts that protocol custody credits or debits without the escrow
/// guards (the staking slash sink and stake escrow, the moderation challenge custody) refuse
/// these ids when they are set, so no penalty can move value in or out of an escrow (§4.15).
#[must_use]
pub fn is_route_escrow_id(network_id: &NetworkId, account: &AccountId) -> bool {
    SCCP_ROUTE_NETWORKS_V1
        .into_iter()
        .any(|network| escrow_account(network_id, network).as_ref() == Some(account))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        kura::Kura,
        query::store::LiveQueryStore,
        smartcontracts::isi::sccp::test_support::{
            authority, blank_state, create_empty_routes, header, install_value_route, route_balance,
        },
        state::{State, World},
    };
    use iroha_data_model::{
        Registrable,
        asset::AssetDefinition,
        isi::{Burn, Mint, Transfer, Unregister},
        sccp::escrow::sccp_taira_xor_asset_definition_id,
    };
    use mv::storage::StorageReadOnly;

    /// State with the Taira XOR definition and `holder` funded with `balance` Taira units.
    fn funded_state(holder: &AccountId, balance: u128) -> State {
        state_of(funded_world(holder, balance))
    }

    fn funded_world(holder: &AccountId, balance: u128) -> World {
        let xor = sccp_taira_xor_asset_definition_id();
        let definition = AssetDefinition::numeric(
            xor.clone(),
            "XOR".to_owned(),
            AssetBalancePolicy::Global,
            None,
        )
        .build(holder);
        World::with_assets(
            [],
            [Account::new(holder.clone()).build(holder)],
            [definition],
            [iroha_data_model::asset::Asset::new(
                AssetId::of(xor, holder.clone()),
                unit_quantity(balance).expect("quantity"),
            )],
            [],
        )
    }

    fn state_of(world: World) -> State {
        // Component registrations use an explicit policy authored before the block snapshot.
        let mut parameters = crate::state::parameter_cell_block_for_testing(&world)
            .expect("funded component parameter fixture");
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            crate::sumeragi::test_chain::crypto_fixture_policy()
                .into_parameter()
                .expect("canonical fixture crypto policy"),
            world.sccp_committee_generations.allocation_budget(),
        )
        .expect("install fixture crypto policy");
        parameters.commit();
        State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        )
    }

    fn balance(stx: &StateTransaction<'_, '_>, account: &AccountId) -> Quantity {
        stx.world
            .assets
            .get(&AssetId::of(
                sccp_taira_xor_asset_definition_id(),
                account.clone(),
            ))
            .map_or_else(Quantity::zero, |value| value.as_ref().clone())
    }

    #[test]
    fn escrows_are_per_route_and_bound_to_the_network_id() {
        let state = blank_state();
        let network_id = state.network_id;
        let eth = escrow_account(&network_id, SccpNetworkV1::EthereumMainnet).expect("route");
        let ton = escrow_account(&network_id, SccpNetworkV1::TonMainnet).expect("route");
        assert_ne!(eth, ton);
        assert_eq!(escrow_account(&network_id, SccpNetworkV1::SoraTaira), None);
    }

    #[test]
    fn taira_units_are_scale_nine_quantities() {
        assert_eq!(
            unit_quantity(1_000_000_000).expect("one XOR"),
            Quantity::try_from_numeric(Numeric::new(1_u32, 0)).expect("one")
        );
        assert_eq!(unit_quantity(1).expect("nano").scale(), 9);
        assert!(unit_quantity(0).expect("zero").is_zero());
    }

    /// The custody of a pool admits its own withdrawals only, and nothing ends it. A pool backed
    /// by an escrow would stop the payouts of that route for good, and one backed by the stake
    /// escrow would stop every block with a slash.
    #[test]
    fn only_an_unused_account_backs_a_private_payment_pool() {
        use crate::smartcontracts::isi::{
            asset::isi::backs_privacy_pool,
            domain::monetary_test_support,
            sccp::recipients::{SccpRecipientClassV1, classify_account},
        };
        use iroha_data_model::{
            asset::AssetBalanceScope,
            block::consensus::SumeragiRootScope,
            isi::privacy::BootstrapPrivacyIronwoodPoolV1,
            parameter::Parameter,
            privacy::{PrivacyIronwoodPoolBootstrapV1, PrivacyPoolIdV1},
            sccp::events::SccpBounceReasonV1,
            smart_contract::ContractAddress,
        };
        use iroha_model_base::topology::DataSpaceId;
        use iroha_test_samples::ALICE_ID;

        let holder = authority(1);
        let reserve = authority(2);
        let mut world = funded_world(&holder, 5_000_000_000);
        crate::runtime::ironwood::install_private_payments_foundation_for_test(&mut world);
        // Names ALICE as the account of fees and staking.
        monetary_test_support::install(&mut world);
        let state = state_of(world);
        let mut block = state.block(header(1));
        let mut stx = block.transaction();
        create_escrows_for(&mut stx, &TESTNETS_FOUNDATION_ROUTES).expect("escrows");
        let network_id = *stx.network_id();
        let contract = ContractAddress::derive(&network_id, &holder, 7, DataSpaceId::UNIVERSAL)
            .expect("contract address");
        stx.world
            .bind_inactive_contract_subject_for_testing(contract.clone(), holder.clone());
        for account in [ALICE_ID.clone(), reserve.clone()] {
            if stx.world.accounts.get(&account).is_none() {
                Register::account(Account::new(account))
                    .execute(&holder, &mut stx)
                    .expect("register");
            }
        }
        let open = |reserve: AccountId| {
            BootstrapPrivacyIronwoodPoolV1::new(
                PrivacyIronwoodPoolBootstrapV1::new(
                    PrivacyPoolIdV1::new([0xD2; 32]),
                    sccp_taira_xor_asset_definition_id(),
                    AssetBalanceScope::Global,
                    reserve,
                )
                .expect("pool"),
            )
        };
        let mut refused: Vec<_> = SCCP_ROUTE_NETWORKS_V1
            .into_iter()
            .map(|network| {
                let escrow = escrow_account(&network_id, network).expect("route");
                (escrow, "SCCP route escrow")
            })
            .collect();
        refused.extend([
            (ALICE_ID.clone(), "account of a committed policy"),
            (contract.subject_id(), "account of a contract"),
            (holder.clone(), "already holds the asset"),
        ]);
        for (account, reason) in refused {
            let error = open(account)
                .execute(&holder, &mut stx)
                .expect_err("an account in use became the reserve of a pool");
            assert!(error.to_string().contains(reason), "{reason}: {error}");
        }
        assert_eq!(stx.world.privacy_commitments.iter().count(), 0);

        open(reserve.clone())
            .execute(&holder, &mut stx)
            .expect("an unused account");
        // No policy may name the reserve afterwards, and the bridge sends its arrivals back.
        assert!(backs_privacy_pool(&stx, &reserve).unwrap());
        assert!(!backs_privacy_pool(&stx, &holder).unwrap());
        for role in 0..2 {
            let mut staking = monetary_test_support::staking();
            *[
                &mut staking.stake_escrow_account_id,
                &mut staking.slash_sink_account_id,
            ][role] = reserve.clone();
            let mut fees = monetary_test_support::fees();
            *[
                &mut fees.fee_sink_account_id,
                &mut fees.sponsor_vault_custody_account_id,
            ][role] = reserve.clone();
            for policy in [
                staking.into_custom_parameter().expect("staking policy"),
                fees.into_custom_parameter().expect("fee policy"),
            ] {
                let error = stx
                    .prepare_parameter_change(
                        &Parameter::Custom(policy),
                        None,
                        Some(SumeragiRootScope::Global),
                    )
                    .err()
                    .expect("a reserve became an account of a policy");
                assert!(error.to_string().contains("private pool"), "{error}");
            }
        }
        assert_eq!(
            classify_account(&stx, reserve.clone()).expect("classified"),
            SccpRecipientClassV1::Uncreditable {
                account: reserve,
                reason: SccpBounceReasonV1::EscrowRecipient
            }
        );
    }

    #[test]
    fn genesis_creates_one_registered_escrow_per_route_once() {
        let state = blank_state();
        let mut block = state.block(header(1));
        let mut stx = block.transaction();
        let future = escrow_account(stx.network_id(), SCCP_ROUTE_NETWORKS_V1[0]).expect("route");
        assert!(!is_escrow(&*stx.world, &future));
        create_escrows_for(&mut stx, &TESTNETS_FOUNDATION_ROUTES).expect("escrows");
        assert!(is_escrow(&*stx.world, &future));
        assert_eq!(
            store::routes::iter(&*stx.world)
                .map(|(network, _)| *network)
                .collect::<Vec<_>>(),
            [
                SccpNetworkV1::EthereumMainnet,
                SccpNetworkV1::BscMainnet,
                SccpNetworkV1::TonMainnet,
                SccpNetworkV1::TonTestnet,
                SccpNetworkV1::TonTestnetKusd,
                SccpNetworkV1::SolanaTestnet,
                SccpNetworkV1::EthereumSepolia
            ],
            "one escrow per route network"
        );
        let network_id = *stx.network_id();
        for network in SCCP_ROUTE_NETWORKS_V1 {
            let escrow = escrow_account(&network_id, network).expect("route");
            assert!(
                stx.world.account(&escrow).is_ok(),
                "{network:?} escrow registered"
            );
            assert!(stx.world.account_controller(&escrow).is_none());
            assert!(is_escrow(&*stx.world, &escrow));
            let route = store::routes::get(&*stx.world, &network).expect("route");
            assert_eq!(route.escrow, escrow);
            assert!(route.revisions.is_empty());
            assert_eq!(route.stranded, 0);
        }
        assert!(!is_escrow(&*stx.world, &authority(1)));
        let error = create_route_escrows(&mut stx).expect_err("second creation");
        assert!(error.to_string().contains("already exists"), "{error}");
    }

    #[test]
    fn missing_route_accounts_cannot_be_created_after_genesis() {
        use iroha_data_model::isi::error::AccountAdmissionError;

        let state = blank_state();
        let mut block = state.block(header(2));
        let mut stx = block.transaction();
        assert!(matches!(
            create_route_escrows(&mut stx),
            Err(Error::AccountAdmission(
                AccountAdmissionError::ProtocolAccountRegistration
            ))
        ));
        for network in SCCP_ROUTE_NETWORKS_V1 {
            let escrow = escrow_account(stx.network_id(), network).expect("route");
            assert!(matches!(
                Register::account(Account::new(escrow.clone())).execute(&authority(1), &mut stx),
                Err(Error::AccountAdmission(
                    AccountAdmissionError::ProtocolAccountRegistration
                ))
            ));
            assert!(stx.world.account(&escrow).is_err());
            assert!(stx.world.account_controller(&escrow).is_none());
            assert!(!store::routes::contains(&*stx.world, &network));
        }
    }

    const KUSD: SccpNetworkV1 = SccpNetworkV1::TonTestnetKusd;

    #[test]
    fn a_route_asset_must_exist_with_global_balances_and_nine_decimals() {
        use iroha_data_model::domain::Domain;
        use iroha_model_base::domain::DomainId;
        use iroha_primitives::numeric::NumericSpec;

        let holder = authority(1);
        let state = funded_state(&holder, 5);
        let domain = DomainId::try_new("kusd", "universal").expect("domain id");
        let asset = route_asset(SccpNetworkV1::TonTestnetKusd).expect("asset");
        let mut block = state.block(header(1));
        let mut checked = |definition: Option<(NumericSpec, AssetBalancePolicy)>| {
            let mut stx = block.transaction();
            if let Some((spec, policy)) = definition {
                // Restricted balances need a definition that a domain owns.
                Register::domain(Domain::new(domain.clone()))
                    .execute(&holder, &mut stx)
                    .expect("the domain of the asset");
                Register::asset_definition(AssetDefinition::new(
                    asset.clone(),
                    "KUSD".to_owned(),
                    spec,
                    policy,
                    Some(domain.clone()),
                ))
                .execute(&holder, &mut stx)
                .expect("asset definition");
            }
            ensure_route_asset(&*stx.world, SccpNetworkV1::TonTestnet)
                .expect("the XOR route of the same chain is judged by XOR");
            ensure_route_asset(&*stx.world, SccpNetworkV1::TonTestnetKusd)
                .map_err(|error| error.to_string())
        };
        let nine = NumericSpec::fractional(SCCP_ASSET_SCALE);
        for spec in [
            nine,
            NumericSpec::fractional(18),
            NumericSpec::unconstrained(),
        ] {
            assert_eq!(checked(Some((spec, AssetBalancePolicy::Global))), Ok(()));
        }
        checked(None).expect_err("the asset is not defined");
        for (definition, reason) in [
            (
                (NumericSpec::fractional(8), AssetBalancePolicy::Global),
                "SCCP: the asset of route ton-testnet-kusd keeps fewer than 9 decimals",
            ),
            (
                (nine, AssetBalancePolicy::DataspaceRestricted),
                "SCCP: the asset of route ton-testnet-kusd does not keep global balances",
            ),
        ] {
            let error = checked(Some(definition)).expect_err("the escrow cannot use it");
            assert!(error.contains(reason), "{error}");
        }
    }

    #[test]
    fn escrow_accounts_cannot_be_registered_or_unregistered_ordinarily() {
        let state = blank_state();
        let mut block = state.block(header(1));
        let mut stx = block.transaction();
        create_escrows_for(&mut stx, &TESTNETS_FOUNDATION_ROUTES).expect("escrows");
        for network in SCCP_ROUTE_NETWORKS_V1 {
            let escrow = escrow_account(stx.network_id(), network).expect("route");
            assert!(
                Register::account(Account::new(escrow.clone()))
                    .execute(&authority(1), &mut stx)
                    .is_err(),
                "{network:?} escrow is already registered"
            );
            let error = Unregister::account(escrow.clone())
                .execute(&authority(1), &mut stx)
                .expect_err("unregister escrow");
            assert!(error.to_string().contains("SCCP route escrow"), "{error}");
            assert!(stx.world.account(&escrow).is_ok());
        }
    }

    #[test]
    fn lock_and_release_move_xor_through_the_escrow_only() {
        let holder = authority(1);
        let state = funded_state(&holder, 5_000_000_000);
        let mut block = state.block(header(1));
        // This direct component fixture retains a bounded invocation; it does
        // not authenticate a network transaction or grant publication authority.
        let mut stx = block.transaction_for_fastpq_testing(iroha_crypto::Hash::new(
            b"sccp-escrow-lock-release-component",
        ));
        create_route_escrows(&mut stx).expect("escrows");
        let network = SccpNetworkV1::EthereumMainnet;
        let escrow = escrow_account(stx.network_id(), network).expect("route");

        lock(&mut stx, network, &holder, 2_000_000_000, [1; 32]).expect("lock");
        assert_eq!(
            balance(&stx, &escrow),
            unit_quantity(2_000_000_000).unwrap()
        );
        assert_eq!(
            balance(&stx, &holder),
            unit_quantity(3_000_000_000).unwrap()
        );

        let error = lock(&mut stx, network, &holder, 9_000_000_000, [2; 32]).expect_err("overdraw");
        assert!(!error.to_string().is_empty());

        release(&mut stx, network, &holder, 500_000_000, [3; 32]).expect("release");
        assert_eq!(
            balance(&stx, &escrow),
            unit_quantity(1_500_000_000).unwrap()
        );
        assert_eq!(
            balance(&stx, &holder),
            unit_quantity(3_500_000_000).unwrap()
        );

        let unknown = authority(9);
        precheck_release(&stx, network, &unknown, 1).expect_err("absent recipient");
        release(&mut stx, network, &unknown, 1, [4; 32]).expect_err("absent recipient");
        precheck_release(&stx, network, &holder, 1_500_000_000).expect("the whole escrow");
        precheck_release(&stx, network, &holder, 1_500_000_001).expect_err("beyond the escrow");
        precheck_release(&stx, network, &holder, 0).expect_err("a zero release");
        precheck_release(&stx, network, &escrow, 1).expect_err("an escrow destination");
        precheck_release(&stx, SccpNetworkV1::BscMainnet, &holder, 1)
            .expect_err("another route's escrow is empty");
        release(&mut stx, SccpNetworkV1::BscMainnet, &holder, 1, [5; 32])
            .expect_err("another route's escrow is empty");
    }

    #[test]
    fn bounded_precheck_preserves_empty_and_ordered_refusals() {
        let holder = authority(1);
        let state = funded_state(&holder, 5_000_000_000);
        let mut block = state.block(header(1));
        let mut stx = block.transaction_for_fastpq_testing(iroha_crypto::Hash::new(
            b"sccp-bounded-release-precheck-component",
        ));
        let network = SccpNetworkV1::EthereumMainnet;
        // Empty input succeeds before route lookup, including before escrow creation.
        precheck_releases(&stx, network, &[None, None]).expect("empty release");
        create_route_escrows(&mut stx).expect("escrows");
        lock(&mut stx, network, &holder, 2_000_000_000, [1; 32]).expect("lock");
        let escrow = escrow_account(stx.network_id(), network).expect("route");
        let first_unknown = authority(9);
        let second_unknown = authority(10);
        let first_error = precheck_release(&stx, network, &first_unknown, 1)
            .expect_err("first absent recipient")
            .to_string();
        let second_error = precheck_release(&stx, network, &second_unknown, 1)
            .expect_err("second absent recipient")
            .to_string();
        for (credits, expected_index, expected_error) in [
            (
                [Some((&first_unknown, 1)), Some((&second_unknown, 1))],
                0,
                first_error.as_str(),
            ),
            (
                [Some((&holder, 1)), Some((&second_unknown, 1))],
                1,
                second_error.as_str(),
            ),
            ([None, Some((&first_unknown, 1))], 0, first_error.as_str()),
        ] {
            let (index, error) =
                precheck_releases(&stx, network, &credits).expect_err("ordered refusal");
            assert_eq!(index, expected_index);
            assert_eq!(error.to_string(), expected_error);
        }
        precheck_releases(&stx, network, &[None, Some((&holder, 1))])
            .expect("one occupied credit after an empty slot");
        assert_eq!(
            balance(&stx, &escrow),
            unit_quantity(2_000_000_000).unwrap()
        );
        assert_eq!(
            balance(&stx, &holder),
            unit_quantity(3_000_000_000).unwrap()
        );
    }

    #[test]
    fn ordinary_instructions_cannot_touch_an_escrow() {
        let holder = authority(1);
        let state = funded_state(&holder, 5_000_000_000);
        let mut block = state.block(header(1));
        let mut stx = block.transaction_for_fastpq_testing(iroha_crypto::Hash::new(
            b"sccp-escrow-ordinary-instructions-component",
        ));
        create_route_escrows(&mut stx).expect("escrows");
        let network = SccpNetworkV1::TonMainnet;
        let escrow = escrow_account(stx.network_id(), network).expect("route");
        lock(&mut stx, network, &holder, 1_000_000_000, [1; 32]).expect("lock");
        let xor = sccp_taira_xor_asset_definition_id();
        let escrow_asset = AssetId::of(xor.clone(), escrow.clone());
        let one = unit_quantity(1).expect("quantity");

        let credit = Transfer::asset_quantity(
            AssetId::of(xor.clone(), holder.clone()),
            one.clone(),
            escrow.clone(),
        )
        .execute(&holder, &mut stx)
        .expect_err("ordinary credit of an escrow");
        assert!(credit.to_string().contains("SCCP route escrow"), "{credit}");
        let debit = Transfer::asset_quantity(escrow_asset.clone(), one.clone(), holder.clone())
            .execute(&holder, &mut stx)
            .expect_err("ordinary debit of an escrow");
        assert!(!debit.to_string().is_empty());
        let burn = Burn::asset_quantity(one.clone(), escrow_asset.clone())
            .execute(&holder, &mut stx)
            .expect_err("definition-owner burn of an escrow");
        assert!(burn.to_string().contains("SCCP route escrow"), "{burn}");
        let mint = Mint::asset_quantity(one, escrow_asset)
            .execute(&holder, &mut stx)
            .expect_err("mint into an escrow");
        assert!(mint.to_string().contains("SCCP route escrow"), "{mint}");
        assert_eq!(
            balance(&stx, &escrow),
            unit_quantity(1_000_000_000).unwrap()
        );
    }

    #[test]
    fn stranding_books_the_amount_on_the_route() {
        let state = blank_state();
        let mut block = state.block(header(1));
        let mut stx = block.transaction();
        strand(&mut stx, SccpNetworkV1::TonMainnet, 1).expect_err("no route yet");
        create_route_escrows(&mut stx).expect("escrows");
        strand(&mut stx, SccpNetworkV1::TonMainnet, 7).expect("strand");
        strand(&mut stx, SccpNetworkV1::TonMainnet, 3).expect("strand");
        let route = store::routes::get(&*stx.world, &SccpNetworkV1::TonMainnet).expect("route");
        assert_eq!(route.stranded, 10);
        strand(&mut stx, SccpNetworkV1::TonMainnet, u128::MAX).expect_err("overflow");
    }

    #[test]
    fn a_registered_route_retains_its_asset_definition_and_domain() {
        use iroha_data_model::{
            IntoKeyValue as _,
            asset::Asset,
            domain::Domain,
            parameter::{Parameter, system::SumeragiNposParameters},
            sccp::registry::SccpRouteActivationV1,
        };
        use iroha_model_base::domain::DomainId;

        let holder = authority(1);
        let mut state = funded_state(&holder, 5);
        // A retirement reads the staking policy that was committed before its block.
        let policy = crate::sumeragi::test_chain::staking_fixture_policy(
            SumeragiNposParameters::default().xor_asset_definition_id,
        );
        state
            .world
            .set_parameter_for_testing(Parameter::Custom(
                policy.into_custom_parameter().expect("staking policy"),
            ))
            .expect("commit the staking policy");
        let domain = DomainId::try_new("kusd", "universal").expect("domain id");
        let asset = route_asset(KUSD).expect("asset");
        let mut block = state.block(header(1));
        for (registered, by_domain) in [(false, false), (false, true), (true, false), (true, true)]
        {
            let mut stx = block.transaction();
            Register::domain(Domain::new(domain.clone()))
                .execute(&holder, &mut stx)
                .expect("the domain of the asset");
            Register::asset_definition(AssetDefinition::numeric(
                asset.clone(),
                "KUSD".to_owned(),
                AssetBalancePolicy::Global,
                Some(domain.clone()),
            ))
            .execute(&holder, &mut stx)
            .expect("the asset");
            // Genesis creates the empty route whether or not the network ever uses it.
            create_empty_routes(&mut stx);
            let escrow = escrow_account(stx.network_id(), KUSD).expect("route");
            if registered {
                install_value_route(&mut stx, KUSD, 1, SccpRouteActivationV1::InboundOnly, 100);
                let (id, value) = Asset::new(
                    AssetId::of(asset.clone(), escrow.clone()),
                    unit_quantity(7).expect("quantity"),
                )
                .into_key_value();
                stx.world.assets.insert(id, value);
            }
            let retired = if by_domain {
                Unregister::domain(domain.clone()).execute(&holder, &mut stx)
            } else {
                Unregister::asset_definition(asset.clone()).execute(&holder, &mut stx)
            };
            if registered {
                let error = retired
                    .expect_err("the definition backs the escrow")
                    .to_string();
                assert!(
                    error.contains("backs the escrow of SCCP route ton-testnet-kusd"),
                    "{error}"
                );
                assert!(stx.world.asset_definition(&asset).is_ok());
                assert!(stx.world.domain(&domain).is_ok());
                assert_eq!(route_balance(&*stx.world, KUSD, &escrow), 7);
            } else {
                retired.expect("no revision carries the asset");
                assert!(stx.world.asset_definition(&asset).is_err());
            }
        }
    }
}
