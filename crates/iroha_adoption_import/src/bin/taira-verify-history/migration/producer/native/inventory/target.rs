//! What the converted State holds, read through the types of this release.
//!
//! Nothing here knows the old State or an old address.

use super::{
    super::super::Wallet, Authority, CITIZENS, CUSTODY, DOMAINS, Grant, LOAD, Loads, MEMBERS,
    OFFLINE, PERMISSIONS, Parts, RESERVES, ROLES, Refusal, Registrations, SHARES, STAKES, Supply,
    Table, VALIDATORS, parts,
};
use iroha_adoption_import::genesis_stakes::BondedPrincipalV1;
use iroha_core::{kagemusha_wallet_v1::Issuance, state::CitizenshipRecord};
use iroha_data_model::{
    Domain, Identifiable, Role,
    account::AccountId,
    asset::{AssetDefinition, AssetId},
    nexus::{PublicLaneStakeShare, PublicLaneValidatorRecord},
    permission::{Permission, Permissions},
    role::RoleIdWithOwner,
};
use iroha_model_base::topology::LaneId;
use iroha_primitives::numeric::Quantity;
use norito::{
    codec::{Decode, DecodeAll as _, Encode},
    derive::JsonDeserialize,
    json::{self, JsonKeyCodec as _},
};
use std::collections::{BTreeMap, BTreeSet};

/// Lane, validator and staker.
type ShareKey = (LaneId, AccountId, AccountId);

#[derive(JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Blob {
    encoded_hex: String,
}

#[derive(JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Entry {
    key: Blob,
    value: Blob,
}

/// A table whose keys have no JSON text.
#[derive(JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Stored {
    revert: Vec<Entry>,
    blocks: Vec<Entry>,
}

/// Read both images of a table of the World.
fn table<R, K, V>(
    world: &Parts<'_>,
    name: &'static str,
    key: impl Fn(&str) -> Option<K>,
    row: impl Fn(&K, R) -> Option<V>,
) -> Result<Table<K, V>, Refusal>
where
    R: json::JsonDeserialize,
    K: Ord,
{
    let form = || Refusal::form(name);
    let images = parts(world.get(name).ok_or_else(form)?).map_err(|_| form())?;
    let (2, Some(now), Some(before)) = (images.len(), images.get("blocks"), images.get("revert"))
    else {
        return Err(form());
    };
    let now: BTreeMap<String, R> = json::from_str(now).map_err(|_| form())?;
    let before: BTreeMap<String, Option<BTreeMap<String, R>>> =
        json::from_str(before).map_err(|_| form())?;

    let mut table = Table {
        now: BTreeMap::new(),
        before: BTreeMap::new(),
    };
    for (text, value) in now {
        let key = key(&text).ok_or_else(form)?;
        let value = row(&key, value).ok_or_else(form)?;
        if table.now.insert(key, value).is_some() {
            return Err(form());
        }
    }
    for (text, prior) in before {
        let key = key(&text).ok_or_else(form)?;
        let value = match prior {
            None => None,
            Some(mut prior) => {
                let value = prior.remove("value").ok_or_else(form)?;
                if !prior.is_empty() {
                    return Err(form());
                }
                Some(row(&key, value).ok_or_else(form)?)
            }
        };
        if table.before.insert(key, value).is_some() {
            return Err(form());
        }
    }
    Ok(table)
}

fn grants<'a>(permissions: impl Iterator<Item = &'a Permission>) -> BTreeSet<Grant> {
    permissions
        .map(|permission| {
            (
                permission.name().to_owned(),
                permission.payload().get().clone(),
            )
        })
        .collect()
}

/// Permissions, roles and members of roles.
pub(super) fn authority(world: &Parts<'_>) -> Result<Authority, Refusal> {
    let account = |text: &str| {
        let id = AccountId::parse_encoded(text).ok()?.to_string();
        (id == text).then_some(id)
    };
    Ok(Authority {
        permissions: table(world, PERMISSIONS, account, |_, rows: Permissions| {
            Some(grants(rows.iter()))
        })?,
        roles: table(
            world,
            ROLES,
            |name| Some(name.to_owned()),
            |name, role: Role| (role.id().to_string() == *name).then(|| grants(role.permissions())),
        )?,
        members: table(
            world,
            MEMBERS,
            |key| {
                let member = RoleIdWithOwner::decode_json_key(key).ok()?;
                Some((member.account.to_string(), member.id.to_string()))
            },
            |_, (): ()| Some(()),
        )?,
        domains: table(
            world,
            DOMAINS,
            |id| Some(id.to_owned()),
            |id, domain: Domain| {
                (domain.id().to_string() == *id).then(|| domain.owned_by().to_string())
            },
        )?,
        citizens: table(world, CITIZENS, account, |id, row: CitizenshipRecord| {
            let owner = row.owner.to_string();
            (owner == *id).then_some((owner, row.amount, row.bonded_height))
        })?,
    })
}

/// Who paid for each load of offline money, and who gets its charge.
pub(super) fn loads(ledger: &Wallet) -> Result<Loads, Refusal> {
    let mut loads = Loads::new();
    for (key, row) in ledger {
        if key.components().0 != LOAD {
            continue;
        }
        let load: Issuance =
            norito::decode_canonical_with_limits(row, norito::canonical_decode_limits(row.len()))
                .map_err(|_| Refusal::form(OFFLINE))?;
        let charge = load.command.charge.as_ref();
        let beneficiary = charge.map(|charge| charge.beneficiary.to_string());
        loads.insert(*key, (load.payer.to_string(), beneficiary));
    }
    Ok(loads)
}

/// The supply and the balances after A.
pub(super) fn supply(world: &Parts<'_>) -> Result<Supply, Refusal> {
    let mut supply = Supply::default();
    let definitions = table(
        world,
        "asset_definitions",
        |id| Some(id.to_owned()),
        |id, definition: AssetDefinition| {
            (definition.id().to_string() == *id).then(|| definition.total_quantity().clone())
        },
    )?;
    supply.registered = definitions.now;
    let balances = table(
        world,
        "assets",
        |key| {
            let asset: AssetId = key.parse().ok()?;
            (asset.to_string() == key).then_some(asset)
        },
        |_, balance: Quantity| Some(balance),
    )?;
    for (asset, balance) in &balances.now {
        supply.hold(&asset.definition().to_string(), balance)?;
    }
    Ok(supply)
}

/// The stored bytes of a stake table after A. The converted State has no undo rows for it.
pub(super) fn stored(
    state: &Parts<'_>,
    name: &'static str,
) -> Result<Vec<(Vec<u8>, Vec<u8>)>, Refusal> {
    let form = || Refusal::form(name);
    let table: Stored = json::from_str(state.get(name).ok_or_else(form)?).map_err(|_| form())?;
    if !table.revert.is_empty() {
        return Err(form());
    }
    table
        .blocks
        .into_iter()
        .map(|row| {
            let bytes = |blob: Blob| hex::decode(blob.encoded_hex).map_err(|_| form());
            Ok((bytes(row.key)?, bytes(row.value)?))
        })
        .collect()
}

fn decoded<T: Decode + Encode>(bytes: &[u8]) -> Option<T> {
    let row = T::decode_all(&mut &*bytes).ok()?;
    (row.encode() == bytes).then_some(row)
}

fn rows<K, V>(state: &Parts<'_>, name: &'static str) -> Result<BTreeMap<K, V>, Refusal>
where
    K: Decode + Encode + Ord,
    V: Decode + Encode,
{
    let form = || Refusal::form(name);
    let mut rows = BTreeMap::new();
    for (key, value) in stored(state, name)? {
        let key = decoded(&key).ok_or_else(form)?;
        let value = decoded(&value).ok_or_else(form)?;
        if rows.insert(key, value).is_some() {
            return Err(form());
        }
    }
    Ok(rows)
}

/// The stake shares with the peer that votes with them, and the other stake tables.
pub(super) fn stakes(
    state: &Parts<'_>,
) -> Result<(Vec<BondedPrincipalV1>, Registrations), Refusal> {
    let validators = rows::<(LaneId, AccountId), PublicLaneValidatorRecord>(state, VALIDATORS)?;
    if validators
        .iter()
        .any(|((lane, account), record)| (lane, account) != (&record.lane_id, &record.validator))
    {
        return Err(Refusal::new(STAKES, VALIDATORS));
    }
    let shares = rows::<ShareKey, PublicLaneStakeShare>(state, SHARES)?
        .into_iter()
        .map(|((lane, validator, staker), share)| {
            let own = (share.lane_id, &share.validator, &share.staker);
            if own != (lane, &validator, &staker) {
                return Err(Refusal::new(STAKES, SHARES));
            }
            let registration = validators
                .get(&(lane, validator))
                .ok_or(Refusal::new(STAKES, SHARES))?;
            Ok(BondedPrincipalV1 {
                peer: registration.peer_id.public_key().clone(),
                share,
            })
        })
        .collect::<Result<_, _>>()?;
    Ok((
        shares,
        Registrations {
            validators,
            custody: rows(state, CUSTODY)?,
            reserves: rows(state, RESERVES)?,
        },
    ))
}
