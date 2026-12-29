//! Read the validators' stakes and their escrow from the source State itself.
//!
//! The one-time import supports only the eight genesis self-stakes, unchanged. [`settle()`] pays
//! the stakes of all other accounts back first. Every row that is then not one of the eight
//! refuses the cut here or in the library that builds the target rows.

use super::{
    asset_state,
    lane_custody::{OldAsset, OldValidator, bare, rows},
    reconstruct::{Parts, parts},
};
use iroha_adoption_import::{
    genesis_stakes::GenesisSelfStakeV1, predecessor::predecessor_id_bytes, retired_literal,
    transition_consensus::producer::StakeBindingsV1,
};
use iroha_crypto::Hash;
use iroha_data_model::{
    account::{AccountController, address::ChainDiscriminantGuard},
    asset::AssetDefinitionId,
    parameter::system::SumeragiNposParameters,
};
use iroha_model_base::{metadata::Metadata, topology::LaneId};
use iroha_primitives::numeric::Quantity;
use norito::json::{self, JsonDeserialize, Value};
use std::collections::{BTreeMap, BTreeSet};

#[path = "stakes/settle.rs"]
mod settle;
pub(super) use settle::{Settlement, settle};

type Checked<T> = Result<T, u32>;
type Addresses = BTreeMap<String, String>;

/// A stake share of the old release. It has no liability lots.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::staking::PublicLaneStakeShare")]
struct OldShare {
    lane_id: LaneId,
    validator: AccountController,
    staker: AccountController,
    bonded: Quantity,
    pending_unbonds: BTreeMap<Hash, OldWithdrawal>,
    metadata: Metadata,
}

/// A withdrawal of the old release that its owner has asked for and not yet received.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::staking::PublicLaneUnbonding")]
struct OldWithdrawal {
    request_id: Hash,
    amount: Quantity,
    release_at_ms: u64,
    slashable_through_height: u64,
    liability_release_height: u64,
}

fn member<'a>(table: &'a Parts<'_>, name: &str, code: u32) -> Checked<&'a str> {
    table.get(name).map(AsRef::as_ref).ok_or(code)
}

fn typed<T: JsonDeserialize>(value: &Value, name: &str) -> Checked<T> {
    let field = value
        .as_object()
        .and_then(|fields| fields.get(name))
        .ok_or(1721u32)?;
    json::from_value(field.clone()).map_err(|_| 1721)
}

/// The network currency that the committed NPoS parameters name.
fn currency(world: &Parts<'_>) -> Checked<AssetDefinitionId> {
    let cell = parts(member(world, "parameters", 1720)?)?;
    let current = parts(member(&cell, "blocks", 1720)?)?;
    let custom = parts(member(&current, "custom", 1720)?)?;
    let row = member(&custom, SumeragiNposParameters::PARAMETER_ID_STR, 1720)?;
    let row: Value = json::from_str(row).map_err(|_| 1720u32)?;
    let payload: Value = typed(&row, "payload")?;
    typed(&payload, "xor_asset_definition_id")
}

/// Derive the eight original self-stakes and the rows that back them.
///
/// `tip` is the authenticated tip of the archive walk: height, consensus hash and result.
///
/// # Errors
///
/// 1720 and 1721: the currency or its registration cannot be read. 1722: a stake share is not
/// the unchanged self-stake of its registration. 1723: the reserve table has another form.
/// 1724: the escrow account does not hold the currency. The codes of `lane_custody` and
/// `asset_state` name a row that does not decode or an account without a new ID.
pub(super) fn derive(
    state: &Parts<'_>,
    world: &Parts<'_>,
    addresses: &Addresses,
    tip: (u64, [u8; 32], [u8; 32]),
) -> Checked<(Vec<GenesisSelfStakeV1>, StakeBindingsV1)> {
    // `asset_state` compares the printed ID of every account with the address map.
    let _network = ChainDiscriminantGuard::enter(super::TAIRA_DISCRIMINANT);
    let xor_definition = currency(world)?;
    let definitions = parts(member(world, "asset_definitions", 1720)?)?;
    // An owner of a domain registers any number of assets, so the rows have no limit here.
    let definitions: Value =
        json::from_str(member(&definitions, "blocks", 1720)?).map_err(|_| 1720u32)?;
    let registration = definitions
        .get(xor_definition.to_string().as_str())
        .ok_or(1720u32)?;

    let mut shares = BTreeMap::new();
    for (key, share) in rows::<OldShare>(member(state, "public_lane_stake_shares", 55)?)? {
        let (lane, validator, staker): (LaneId, AccountController, AccountController) =
            bare(&key, 1653)?;
        if share.lane_id != lane
            || share.validator != validator
            || share.staker != staker
            || validator != staker
            || !share.pending_unbonds.is_empty()
            || share.metadata != Metadata::default()
        {
            return Err(1722);
        }
        shares.insert((lane, validator), share.bonded);
    }

    let mut principals = Vec::new();
    let mut validators = BTreeMap::new();
    for (key, record) in rows::<OldValidator>(member(state, "public_lane_validators", 55)?)? {
        let owner: (LaneId, AccountController) = bare(&key, 1653)?;
        if owner != (record.lane_id, record.validator.clone())
            || shares.remove(&owner) != Some(record.self_stake.clone())
        {
            return Err(1722);
        }
        let lane = record.lane_id.as_u32();
        principals.push(GenesisSelfStakeV1 {
            lane,
            retired: predecessor_id_bytes(&record.validator).map_err(|_| 1097u32)?,
            peer: record.peer_id.public_key().clone(),
            principal: record.self_stake.clone(),
        });
        let record = record.convert(addresses)?;
        if validators
            .insert((lane, record.validator.clone()), record)
            .is_some()
        {
            return Err(1722);
        }
    }
    if !shares.is_empty() {
        return Err(1722);
    }

    let mut custody = BTreeMap::new();
    for (key, (asset, held)) in
        rows::<(OldAsset, Quantity)>(member(state, "public_lane_stake_custody", 55)?)?
    {
        let (lane, owner): (LaneId, AccountController) = bare(&key, 1653)?;
        let (_, owner) = asset_state::owner(&owner, addresses)?;
        let held = (asset.convert(addresses)?, held);
        if custody.insert((lane.as_u32(), owner), held).is_some() {
            return Err(1723);
        }
    }

    let balances = parts(member(world, "assets", 1720)?)?;
    let balances: Value =
        json::from_str(member(&balances, "blocks", 1720)?).map_err(|_| 1720u32)?;
    let mut reserves = BTreeMap::new();
    let mut holdings = BTreeMap::new();
    let mut escrows = BTreeSet::new();
    for (key, liable) in rows::<Quantity>(member(state, "public_lane_stake_reserves", 55)?)? {
        let old: OldAsset = bare(&key, 1653)?;
        let bytes = predecessor_id_bytes(&old.account).map_err(|_| 1097u32)?;
        let literal = retired_literal(&bytes, super::TAIRA_DISCRIMINANT).map_err(|_| 1097u32)?;
        // The complete balance in the asset table, not the liability of the reserve row.
        let balance: Quantity =
            typed(&balances, &format!("{}#{literal}", old.definition)).map_err(|_| 1724u32)?;
        let asset = old.convert(addresses)?;
        if !escrows.insert(asset.clone()) {
            return Err(1723);
        }
        reserves.insert(asset.clone(), liable);
        holdings.insert(asset, balance);
    }
    Ok((
        principals,
        StakeBindingsV1 {
            tip,
            xor_definition,
            xor_spec: typed(registration, "spec")?,
            xor_policy: typed(registration, "balance_scope_policy")?,
            validators,
            custody,
            reserves,
            holdings,
        },
    ))
}

#[cfg(test)]
#[path = "stakes/tests.rs"]
mod tests;
