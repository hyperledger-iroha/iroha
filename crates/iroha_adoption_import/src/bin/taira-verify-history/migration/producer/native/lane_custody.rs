//! Convert the two account digests that a native lane keeps for each signer's stake.
//!
//! `world.sumeragi_lanes` holds no account ID, but every signer binding hashes the
//! validator account, and its tenure also hashes the stake asset, which contains the
//! escrow account. Unconverted, no account would match its own binding any more:
//! retained stake could be withdrawn and a lane slash would find nobody.
//!
//! Only these two fields may change, always together. The lane policy, every lane
//! record and every other custody field stay the source's bytes. A changed record or
//! policy could close a lane, and the lane instances depend on them.

use super::{asset_state, reconstruct::parts};
use iroha_crypto::Hash;
use iroha_data_model::{
    account::{AccountController, AccountId, address::ChainDiscriminantGuard},
    asset::{AssetBalanceScope, AssetDefinitionId, AssetId},
    nexus::{PublicLaneValidatorRecord, PublicLaneValidatorStatus},
    sumeragi_lanes::{SumeragiLanePolicy, SumeragiLaneStakeBinding},
};
use iroha_model_base::{metadata::Metadata, peer::PeerId, topology::LaneId};
use iroha_primitives::numeric::Quantity;
use norito::{
    derive::JsonDeserialize,
    json::{self, Value},
};
use std::collections::{BTreeMap, BTreeSet};

type Checked<T> = Result<T, u32>;
type Addresses = BTreeMap<String, String>;
const ACCOUNT_DOMAIN: &[u8] = b"iroha:sumeragi:lane:stake-account:v1\0";
const TENURE_DOMAIN: &[u8] = b"iroha:sumeragi:lane:stake-tenure:v1\0";
const CONVERTED: [&str; 2] = ["validator", "tenure"];

/// The source's two stake tables, with the original account IDs.
#[derive(Clone, Copy)]
pub(super) struct Stake<'a> {
    pub(super) validators: &'a str,
    pub(super) custody: &'a str,
}

#[derive(JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Bytes {
    encoded_hex: String,
}
#[derive(JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Row {
    key: Bytes,
    value: Bytes,
}

// The predecessor's AccountId forwarded its whole payload to AccountController.
// Only a root account frame adds the AccountId schema.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::account::model::AccountId")]
struct OldAccount<'a>(&'a AccountController);

impl norito::SerializePayload for OldAccount<'_> {
    fn serialize(
        &self,
        writer: &mut norito::core::Encoder<'_>,
    ) -> std::result::Result<(), norito::Error> {
        norito::SerializePayload::serialize(self.0, writer)
    }
}

#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::asset::id::model::AssetId")]
pub(super) struct OldAsset {
    pub(super) account: AccountController,
    pub(super) definition: AssetDefinitionId,
    pub(super) scope: AssetBalanceScope,
}

#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::staking::PublicLaneValidatorRecord")]
pub(super) struct OldValidator {
    pub(super) lane_id: LaneId,
    pub(super) validator: AccountController,
    pub(super) peer_id: PeerId,
    stake_account: AccountController,
    total_stake: Quantity,
    pub(super) self_stake: Quantity,
    metadata: Metadata,
    status: PublicLaneValidatorStatus,
    activation_height: u64,
    election_exit_height: Option<u64>,
    deactivation_height: Option<u64>,
}

impl OldValidator {
    /// The same registration under the new account IDs.
    pub(super) fn convert(self, addresses: &Addresses) -> Checked<PublicLaneValidatorRecord> {
        let account = |old: &AccountController| -> Checked<AccountId> {
            asset_state::owner(old, addresses).map(|(_, id)| id)
        };
        Ok(PublicLaneValidatorRecord {
            lane_id: self.lane_id,
            validator: account(&self.validator)?,
            peer_id: self.peer_id,
            stake_account: account(&self.stake_account)?,
            total_stake: self.total_stake,
            self_stake: self.self_stake,
            metadata: self.metadata,
            status: self.status,
            activation_height: self.activation_height,
            election_exit_height: self.election_exit_height,
            deactivation_height: self.deactivation_height,
        })
    }
}

impl OldAsset {
    /// The same balance under the new account ID. The stake escrow is a protocol account.
    pub(super) fn convert(&self, addresses: &Addresses) -> Checked<AssetId> {
        Ok(AssetId::with_scope(
            self.definition.clone(),
            asset_state::holder(&self.account, addresses)?,
            self.scope,
        ))
    }
}

/// One stake tenure, with the JSON text of both digests before and after conversion.
struct Tenure {
    owner_lane: u64,
    activation_height: u64,
    old: [String; 2],
    new: [String; 2],
}

/// The parts of a signer binding that identify its tenure.
#[derive(Clone, PartialEq, Eq)]
struct Bound {
    owner_lane: u64,
    activation_height: u64,
    digests: [String; 2],
}

pub(super) fn bare<T>(bytes: &[u8], code: u32) -> Checked<T>
where
    T: norito::SerializePayload + for<'de> norito::DeserializePayload<'de>,
{
    let row = norito::codec::decode_adaptive::<T>(bytes).map_err(|_| code)?;
    norito::codec::verify_exact_payload(&row, bytes).map_err(|_| code)?;
    Ok(row)
}

/// The current rows of a table with typed keys. Refuses a table with undo rows.
pub(super) fn rows<T>(table: &str) -> Checked<BTreeMap<Vec<u8>, T>>
where
    T: norito::SerializePayload + for<'de> norito::DeserializePayload<'de>,
{
    let table = parts(table)?;
    // An undo row would name a tenure that this conversion never looks at.
    if table.len() != 2
        || !table
            .get("revert")
            .is_some_and(|undo| matches!(undo.as_ref(), "{}" | "[]"))
    {
        return Err(1652);
    }
    let stored: Vec<Row> =
        json::from_str(table.get("blocks").ok_or(1652u32)?).map_err(|_| 1652u32)?;
    let mut found = BTreeMap::new();
    for row in stored {
        let key = hex::decode(row.key.encoded_hex).map_err(|_| 1652u32)?;
        let value = hex::decode(row.value.encoded_hex).map_err(|_| 1652u32)?;
        if found.insert(key, bare(&value, 1653)?).is_some() {
            return Err(1652);
        }
    }
    Ok(found)
}

fn text(digest: &Hash) -> Checked<String> {
    json::to_json(digest).map_err(|_| 1655)
}

fn old_digests(record: &OldValidator, asset: &OldAsset) -> Checked<[String; 2]> {
    let account = norito::encode_canonical(&OldAccount(&record.validator)).map_err(|_| 1654u32)?;
    let mut tenure = TENURE_DOMAIN.to_vec();
    tenure.extend(record.lane_id.as_u32().to_le_bytes());
    tenure.extend(record.activation_height.to_le_bytes());
    tenure.extend(&account);
    tenure.extend(norito::encode_canonical(&record.peer_id).map_err(|_| 1654u32)?);
    tenure.extend(norito::encode_canonical(asset).map_err(|_| 1654u32)?);
    Ok([
        text(&Hash::new([ACCOUNT_DOMAIN, &account].concat()))?,
        text(&Hash::new(tenure))?,
    ])
}

fn target(record: OldValidator, asset: &OldAsset, addresses: &Addresses) -> Checked<Tenure> {
    let old = old_digests(&record, asset)?;
    let converted = record.convert(addresses)?;
    let new = SumeragiLaneStakeBinding::from_record(&converted, &asset.convert(addresses)?)
        .map_err(|_| 1655u32)?;
    Ok(Tenure {
        owner_lane: converted.lane_id.as_u32().into(),
        activation_height: converted.activation_height,
        old,
        new: [text(&new.validator)?, text(&new.tenure)?],
    })
}

fn tenures(stake: Stake<'_>, addresses: &Addresses) -> Checked<Vec<Tenure>> {
    let custody = rows::<(OldAsset, Quantity)>(stake.custody)?;
    let mut found = Vec::new();
    for (key, record) in rows::<OldValidator>(stake.validators)? {
        let (lane, account): (LaneId, AccountController) = bare(&key, 1653)?;
        if record.lane_id != lane || record.validator != account {
            return Err(1653);
        }
        // Released stake has no asset row. A binding that still names it finds no tenure
        // below, and that refuses the cut.
        if let Some((asset, _)) = custody.get(&key) {
            found.push(target(record, asset, addresses)?);
        }
    }
    Ok(found)
}

fn field<'a>(value: &'a mut Value, name: &str) -> Checked<&'a mut Value> {
    match value {
        Value::Object(map) => map.get_mut(name).ok_or(1651),
        _ => Err(1651),
    }
}

fn list<'a>(value: &'a mut Value, name: &str) -> Checked<&'a mut Vec<Value>> {
    match field(value, name)? {
        Value::Array(rows) => Ok(rows),
        _ => Err(1651),
    }
}

/// Visit both images of the cell. The undo image restores the parent block's lanes, so
/// its bindings must name the converted accounts too.
fn images(cell: &mut Value, mut visit: impl FnMut(&mut Value, bool) -> Checked<()>) -> Checked<()> {
    if !matches!(cell, Value::Object(map) if map.len() == 2) {
        return Err(1651);
    }
    visit(field(cell, "blocks")?, true)?;
    match field(cell, "revert")? {
        Value::Null => Ok(()),
        undo @ Value::Object(_) => {
            if !matches!(undo, Value::Object(map) if map.len() == 1) {
                return Err(1651);
            }
            visit(field(undo, "value")?, false)
        }
        _ => Err(1651),
    }
}

/// Take the two digests out of every binding and leave `null` in their place.
fn take(cell: &mut Value) -> Checked<Vec<Bound>> {
    let mut found = Vec::new();
    images(cell, |state, _| {
        for row in list(state, "custody")? {
            for signer in list(row, "signers")? {
                let binding = field(signer, "binding")?;
                let number = |value: &Value| value.as_u64().ok_or(1651u32);
                let owner_lane = number(field(binding, "owner_lane")?)?;
                let activation_height = number(field(binding, "activation_height")?)?;
                let mut digests = [String::new(), String::new()];
                for (name, digest) in CONVERTED.iter().zip(&mut digests) {
                    let slot = field(binding, name)?;
                    if !matches!(slot, Value::String(_)) {
                        return Err(1651);
                    }
                    *digest = json::to_json(&*slot).map_err(|_| 1651u32)?;
                    *slot = Value::Null;
                }
                found.push(Bound {
                    owner_lane,
                    activation_height,
                    digests,
                });
            }
        }
        Ok(())
    })?;
    Ok(found)
}

fn cell(raw: &str) -> Checked<Value> {
    json::from_str(raw).map_err(|_| 1651)
}

/// Refuse any difference other than the two digests of a binding.
fn unchanged(before: &str, after: &str) -> Checked<()> {
    let (mut before, mut after) = (cell(before)?, cell(after)?);
    take(&mut before)?;
    take(&mut after)?;
    if before != after {
        return Err(1658);
    }
    Ok(())
}

/// A closing lane drains and retires within a few blocks. The approved lane table could
/// not describe it, so the cut has to wait.
fn open(raw: &str) -> Checked<()> {
    images(&mut cell(raw)?, |state, current| {
        for lane in list(state, "lanes")? {
            if current && !matches!(field(lane, "closing")?, Value::Null) {
                return Err(1660);
            }
        }
        Ok(())
    })
}

/// Give every signer binding the digests of the converted accounts.
///
/// # Errors
///
/// 1651 to 1653: a table has an unexpected form. 1654 and 1655: a digest cannot be
/// computed. 1656: not exactly one stake tenure of the source explains a binding.
/// 1657: the result does not hold the expected digests. 1658: something else changed.
/// 1660: a lane is closing. Codes of `asset_state::owner`: an account has no new ID.
pub(super) fn convert(lanes: &str, stake: Stake<'_>, addresses: &Addresses) -> Checked<String> {
    // `asset_state` compares the printed ID of every account with the address map.
    let _network = ChainDiscriminantGuard::enter(super::TAIRA_DISCRIMINANT);
    open(lanes)?;
    let known = tenures(stake, addresses)?;
    let mut expected = Vec::new();
    let mut swaps = BTreeSet::new();
    for bound in take(&mut cell(lanes)?)? {
        let mut matching = known.iter().filter(|tenure| {
            tenure.owner_lane == bound.owner_lane
                && tenure.activation_height == bound.activation_height
                && tenure.old == bound.digests
        });
        let (Some(tenure), None) = (matching.next(), matching.next()) else {
            return Err(1656);
        };
        swaps.extend(tenure.old.iter().zip(&tenure.new));
        expected.push(Bound {
            digests: tenure.new.clone(),
            ..bound
        });
    }
    // Replacing the text keeps every other byte, including number and field order.
    let mut converted = lanes.to_owned();
    for (old, new) in swaps {
        converted = converted.replace(old, new);
    }
    if take(&mut cell(&converted)?)? != expected {
        return Err(1657);
    }
    unchanged(lanes, &converted)?;
    Ok(converted)
}

/// Check a finished target against the source.
///
/// # Errors
///
/// 1658 if a lane record or any custody field other than the two digests differs, 1659
/// if a digest is not the converted one, and the codes of [`convert`].
pub(super) fn verify(
    source: &str,
    target: &str,
    stake: Stake<'_>,
    addresses: &Addresses,
) -> Checked<()> {
    unchanged(source, target)?;
    if convert(source, stake, addresses)? != target {
        return Err(1659);
    }
    Ok(())
}

fn policies(parameters: &str) -> Checked<[Option<String>; 2]> {
    let policy = |image: &str| -> Checked<Option<String>> {
        let image = parts(image)?;
        let custom = parts(image.get("custom").ok_or(1661u32)?)?;
        Ok(custom
            .get(SumeragiLanePolicy::PARAMETER_ID_STR)
            .map(|raw| raw.to_string()))
    };
    let cell = parts(parameters)?;
    let undo = match cell.get("revert").ok_or(1661u32)?.as_ref() {
        "null" => None,
        raw => policy(parts(raw)?.get("value").ok_or(1661u32)?)?,
    };
    Ok([policy(cell.get("blocks").ok_or(1661u32)?)?, undo])
}

/// Refuse a target whose lane policy differs from the source in any byte. Each lane
/// record must equal the policy that lists it, or the next block closes the lane.
///
/// # Errors
///
/// 1661 if a parameter table has an unexpected form, 1662 if a policy differs or is absent.
pub(super) fn same_policy(source: &str, target: &str) -> Checked<()> {
    let source = policies(source)?;
    if source[0].is_none() || policies(target)? != source {
        return Err(1662);
    }
    Ok(())
}

#[cfg(test)]
#[path = "lane_custody/tests.rs"]
pub(super) mod tests;
