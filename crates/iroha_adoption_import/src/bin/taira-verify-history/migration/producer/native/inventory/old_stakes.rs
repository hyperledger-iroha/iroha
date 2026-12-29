//! The stakes of the old State, and what the cut pays back from them.
//!
//! The rule: a validator of the genesis keeps its own stake. What another account holds with a
//! validator, bonded or waiting for its withdrawal, returns in full to that account. A validator
//! that registered after the genesis is removed, and its own stake returns too.
//!
//! This reader computes the result from the old State alone, for the State after A and for the
//! one before A. It shares no code with the step of the conversion, `stakes/settle.rs`. That step
//! also refuses a validator that holds an office. Here such a State differs from the converted
//! one, because the walk through the archive names every seat that must keep its stake.
//!
//! A committee that the old network chose is no office before a block has decided about it. Its row
//! stays in the converted State, and [`OldStakes::ended`] lists it. The host advert of a removed
//! validator is in the same list and not in the converted State.

use super::{
    ArchivedRow, CUSTODY, Parts, RESERVES, Refusal, Registrations, SHARES, STAKES, VALIDATORS,
    each_row, parts,
    source::{Names, images, literal},
};
use iroha_adoption_import::{
    genesis_stakes::GenesisSelfStakeV1, predecessor::predecessor_id_bytes,
};
use iroha_crypto::Hash;
use iroha_data_model::{
    account::AccountController,
    asset::{AssetBalanceScope, AssetDefinitionId, AssetId},
    nexus::{PublicLaneValidatorRecord, PublicLaneValidatorStatus},
};
use iroha_model_base::{metadata::Metadata, peer::PeerId, topology::LaneId};
use iroha_primitives::numeric::Quantity;
use norito::json::{self, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const ASSETS: &str = "assets";
const PEERS: &str = "peers";
const KEYS: &str = "consensus_keys";
const KEY_INDEX: &str = "consensus_keys_by_pk";
/// The committees that the old network chose, by epoch.
pub(super) const ELECTIONS: &str = "validator_committee_transitions";
/// The adverts of validators that offer to run programs of others.
pub(super) const HOSTS: &str = "soracloud_inrou_host_capabilities";
/// The validators of the genesis are active since this height.
const GENESIS: u64 = 1;

/// Stake share of the old release. It has no liability lots.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::staking::PublicLaneStakeShare")]
pub(super) struct OldShare {
    pub(super) lane_id: LaneId,
    pub(super) validator: AccountController,
    pub(super) staker: AccountController,
    pub(super) bonded: Quantity,
    pub(super) pending_unbonds: BTreeMap<Hash, OldWithdrawal>,
    pub(super) metadata: Metadata,
}

/// A withdrawal that its owner has asked for and not yet received.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::staking::PublicLaneUnbonding")]
pub(super) struct OldWithdrawal {
    pub(super) request_id: Hash,
    pub(super) amount: Quantity,
    pub(super) release_at_ms: u64,
    pub(super) slashable_through_height: u64,
    pub(super) liability_release_height: u64,
}

/// Validator registration of the old release.
#[derive(Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::staking::PublicLaneValidatorRecord")]
pub(super) struct OldValidator {
    pub(super) lane_id: LaneId,
    pub(super) validator: AccountController,
    pub(super) peer_id: PeerId,
    pub(super) stake_account: AccountController,
    pub(super) total_stake: Quantity,
    pub(super) self_stake: Quantity,
    pub(super) metadata: Metadata,
    pub(super) status: PublicLaneValidatorStatus,
    pub(super) activation_height: u64,
    pub(super) election_exit_height: Option<u64>,
    pub(super) deactivation_height: Option<u64>,
}

/// Balance name of the old release.
#[derive(Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::asset::id::model::AssetId")]
pub(super) struct OldAsset {
    pub(super) account: AccountController,
    pub(super) definition: AssetDefinitionId,
    pub(super) scope: AssetBalanceScope,
}

/// Lane and validator.
type Seat = (LaneId, AccountController);
/// Lane, validator and staker.
type ShareKey = (LaneId, AccountController, AccountController);
/// The stored bytes of a table, by the bytes of the key.
type Stored = BTreeMap<Vec<u8>, Vec<u8>>;

fn differs(table: &'static str) -> Refusal {
    Refusal::new(STAKES, table)
}

fn add(sum: &mut Quantity, amount: &Quantity, table: &'static str) -> Result<(), Refusal> {
    *sum = sum.checked_add(amount).map_err(|_| differs(table))?;
    Ok(())
}

/// The key and the value of a stored row. An undo row without a value has `null`: the row did not
/// exist.
fn entry(row: &Value) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    let bytes = |blob: &Value| {
        let Value::Object(blob) = blob else {
            return None;
        };
        let (1, Some(Value::String(text))) = (blob.len(), blob.get("encoded_hex")) else {
            return None;
        };
        hex::decode(text).ok()
    };
    let Value::Object(row) = row else {
        return None;
    };
    let (2, Some(key), Some(value)) = (row.len(), row.get("key"), row.get("value")) else {
        return None;
    };
    let value = match value {
        Value::Null => None,
        value => Some(bytes(value)?),
    };
    Some((bytes(key)?, value))
}

/// The rows of a stake table after A and before A.
pub(super) fn stored(state: &Parts<'_>, table: &'static str) -> Result<[Stored; 2], Refusal> {
    let read = || {
        let images = parts(state.get(table)?).ok()?;
        let (2, Some(undo), Some(rows)) =
            (images.len(), images.get("revert"), images.get("blocks"))
        else {
            return None;
        };
        let mut now = Stored::new();
        for row in json::from_str::<Vec<Value>>(rows).ok()? {
            let (key, Some(value)) = entry(&row)? else {
                return None;
            };
            if now.insert(key, value).is_some() {
                return None;
            }
        }
        let mut before = now.clone();
        if undo.as_ref() != "{}" {
            for row in json::from_str::<Vec<Value>>(undo).ok()? {
                let (key, value) = entry(&row)?;
                match value {
                    Some(value) => before.insert(key, value),
                    None => before.remove(&key),
                };
            }
        }
        Some([now, before])
    };
    read().ok_or_else(|| Refusal::form(table))
}

pub(super) fn decoded<T>(bytes: &[u8]) -> Option<T>
where
    T: norito::SerializePayload + for<'de> norito::DeserializePayload<'de>,
{
    let row = norito::codec::decode_adaptive::<T>(bytes).ok()?;
    norito::codec::verify_exact_payload(&row, bytes).ok()?;
    Some(row)
}

fn typed<K, V>(rows: &Stored, table: &'static str) -> Result<Vec<(K, V)>, Refusal>
where
    K: norito::SerializePayload + for<'de> norito::DeserializePayload<'de>,
    V: norito::SerializePayload + for<'de> norito::DeserializePayload<'de>,
{
    rows.iter()
        .map(|(key, value)| Some((decoded(key)?, decoded(value)?)))
        .collect::<Option<_>>()
        .ok_or_else(|| Refusal::form(table))
}

/// What stays: the validators of the genesis with their own stakes.
#[derive(PartialEq, Eq)]
struct Kept {
    /// The total stake of each is its own stake.
    validators: BTreeMap<Seat, OldValidator>,
    custody: BTreeMap<Seat, (OldAsset, Quantity)>,
    /// The balance that holds every stake.
    escrow: OldAsset,
}

/// The stakes after A or before A.
struct Image {
    kept: Kept,
    /// What each account gets back, by its old address.
    paid: BTreeMap<String, Quantity>,
    /// The keys of the validators that registered after the genesis.
    removed: BTreeSet<String>,
    shares: usize,
    withdrawals: usize,
    /// Registrations that end. One key can stand for several lanes.
    late: usize,
}

impl Image {
    fn read([validators, shares, custody, reserves]: [&Stored; 4]) -> Result<Self, Refusal> {
        let mut stakes = BTreeMap::<Seat, Vec<OldShare>>::new();
        for (key, share) in typed::<ShareKey, OldShare>(shares, SHARES)? {
            let seat = (share.lane_id, share.validator.clone());
            if key != (seat.0, seat.1.clone(), share.staker.clone()) {
                return Err(differs(SHARES));
            }
            stakes.entry(seat).or_default().push(share);
        }
        let mut custody: BTreeMap<Seat, (OldAsset, Quantity)> =
            typed(custody, CUSTODY)?.into_iter().collect();
        let Ok([(escrow, reserve)]) =
            <[(OldAsset, Quantity); 1]>::try_from(typed::<OldAsset, Quantity>(reserves, RESERVES)?)
        else {
            return Err(differs(RESERVES));
        };

        let mut image = Self {
            kept: Kept {
                validators: BTreeMap::new(),
                custody: BTreeMap::new(),
                escrow,
            },
            paid: BTreeMap::new(),
            removed: BTreeSet::new(),
            shares: 0,
            withdrawals: 0,
            late: 0,
        };
        let mut total = Quantity::zero();
        for (seat, mut record) in typed::<Seat, OldValidator>(validators, VALIDATORS)? {
            let genesis = record.activation_height == GENESIS;
            let [mut bonded, mut held, mut own] = [0u32; 3].map(Quantity::from);
            for share in stakes.remove(&seat).unwrap_or_default() {
                let mut whole = share.bonded.clone();
                for withdrawal in share.pending_unbonds.values() {
                    add(&mut whole, &withdrawal.amount, SHARES)?;
                }
                add(&mut bonded, &share.bonded, SHARES)?;
                add(&mut held, &whole, SHARES)?;
                let mine = share.staker == seat.1;
                if mine {
                    own = share.bonded.clone();
                }
                if !(mine && genesis) {
                    let owner = literal(&share.staker).ok_or_else(|| differs(SHARES))?;
                    add(image.paid.entry(owner).or_default(), &whole, SHARES)?;
                    image.shares += 1;
                    image.withdrawals += share.pending_unbonds.len();
                } else if !share.pending_unbonds.is_empty() || share.metadata != Metadata::default()
                {
                    // Only an unchanged stake is liable since the genesis.
                    return Err(differs(SHARES));
                }
            }
            if seat != (record.lane_id, record.validator.clone())
                || record.total_stake != bonded
                || record.self_stake != own
            {
                return Err(differs(VALIDATORS));
            }
            let stored = custody.remove(&seat);
            if stored
                .as_ref()
                .map_or_else(|| !held.is_zero(), |(_, amount)| *amount != held)
            {
                return Err(differs(CUSTODY));
            }
            add(&mut total, &held, RESERVES)?;
            if genesis {
                let (asset, _) = stored.ok_or_else(|| differs(CUSTODY))?;
                record.total_stake = own.clone();
                image.kept.custody.insert(seat.clone(), (asset, own));
                image.kept.validators.insert(seat, record);
            } else {
                image
                    .removed
                    .insert(record.peer_id.public_key().to_string());
                image.late += 1;
            }
        }
        if !stakes.is_empty() {
            return Err(differs(SHARES));
        }
        if !custody.is_empty() {
            return Err(differs(CUSTODY));
        }
        if reserve != total {
            return Err(differs(RESERVES));
        }
        Ok(image)
    }

    /// Move what each account gets back from the escrow balance to its own. A missing balance is
    /// zero.
    fn pay(&self, balances: &mut Map) -> Result<(), Refusal> {
        let escrow = &self.kept.escrow;
        if escrow.scope != AssetBalanceScope::Global {
            return Err(differs(ASSETS));
        }
        let key = |owner: &str| format!("{}#{owner}", escrow.definition);
        let bank = key(&literal(&escrow.account).ok_or_else(|| differs(ASSETS))?);
        let mut change = |key: &str, new: &dyn Fn(Quantity) -> Option<Quantity>| {
            let balance = match balances.get(key) {
                Some(balance) => json::from_value(balance.clone()).ok()?,
                None => Quantity::zero(),
            };
            let balance = json::to_value(&new(balance)?).ok()?;
            balances.insert(key.to_owned(), balance);
            Some(())
        };
        for (owner, amount) in &self.paid {
            change(&bank, &|balance: Quantity| balance.checked_sub(amount).ok())
                .and_then(|()| {
                    change(&key(owner), &|balance: Quantity| {
                        balance.checked_add(amount).ok()
                    })
                })
                .ok_or_else(|| differs(ASSETS))?;
        }
        Ok(())
    }
}

/// The stakes of the old State after A and before A.
pub(super) struct OldStakes([Image; 2]);

impl OldStakes {
    /// Read the four stake tables. The converted State has no undo rows for them, so A must not
    /// have changed what stays.
    pub(super) fn read(state: &Parts<'_>) -> Result<Self, Refusal> {
        let tables = [VALIDATORS, SHARES, CUSTODY, RESERVES].map(|table| stored(state, table));
        let [validators, shares, custody, reserves] = tables;
        let tables = [validators?, shares?, custody?, reserves?];
        let image = |at: usize| Image::read(tables.each_ref().map(|images| &images[at]));
        let (now, before) = (image(0)?, image(1)?);
        if now.kept != before.kept {
            return Err(differs(VALIDATORS));
        }
        let stakes = Self([now, before]);
        let mut left = stakes.0[0].kept.validators.values();
        let removed = stakes.removed();
        if left.any(|record| removed.contains(&record.peer_id.public_key().to_string())) {
            return Err(differs(VALIDATORS));
        }
        Ok(stakes)
    }

    /// The keys of the removed validators in one of the images.
    fn removed(&self) -> BTreeSet<String> {
        let [now, before] = &self.0;
        now.removed.union(&before.removed).cloned().collect()
    }

    /// The table of balances after the payments, still with the old addresses. `None` if nothing
    /// is paid.
    ///
    /// A balance has an undo row if it had one, or if it now differs from the one before A.
    pub(super) fn balances(&self, world: &Parts<'_>) -> Result<Option<String>, Refusal> {
        if self.0.iter().all(|image| image.paid.is_empty()) {
            return Ok(None);
        }
        let form = || Refusal::form(ASSETS);
        let [mut now, undo] = images(world, ASSETS)?;
        let mut before = now.clone();
        for (key, row) in &undo {
            if *row == Value::Null {
                before.remove(key);
            } else {
                let value = row.get("value").ok_or_else(form)?;
                before.insert(key.clone(), value.clone());
            }
        }
        self.0[0].pay(&mut now)?;
        self.0[1].pay(&mut before)?;

        let mut revert = Map::new();
        for key in now.keys().chain(before.keys()).chain(undo.keys()) {
            if undo.contains_key(key) || now.get(key) != before.get(key) {
                let row = before.get(key).map_or(Value::Null, |balance| {
                    Value::Object(Map::from([("value".to_owned(), balance.clone())]))
                });
                revert.insert(key.clone(), row);
            }
        }
        let text = |rows: Map| json::to_json(&Value::Object(rows)).map_err(|_| form());
        let (revert, blocks) = (text(revert)?, text(now)?);
        Ok(Some(format!(r#"{{"revert":{revert},"blocks":{blocks}}}"#)))
    }

    /// Require that the three registries of peers lost the removed validators and nothing else.
    /// The new release compares the rows of the keys byte by byte, so each must keep its text
    /// and its place.
    pub(super) fn peers(&self, old: &Parts<'_>, new: &Parts<'_>) -> Result<(), Refusal> {
        let removed = self.removed();
        for name in [PEERS, KEYS, KEY_INDEX] {
            let form = || Refusal::form(name);
            let old = old.get(name).ok_or_else(form)?;
            let new = new.get(name).ok_or_else(form)?;
            let same = if removed.is_empty() {
                old == new
            } else if name == PEERS {
                let mut expected = lists(old).ok_or_else(form)?;
                for list in &mut expected {
                    list.retain(|peer| !removed.contains(peer));
                }
                lists(new).ok_or_else(form)? == expected
            } else {
                let mut expected = rows(old).ok_or_else(form)?;
                let mut gone = BTreeSet::new();
                for (key, row) in expected.iter().flatten() {
                    if name == KEY_INDEX {
                        gone.extend(removed.get(key).cloned());
                    } else if removed.contains(&public_key(row).ok_or_else(form)?) {
                        gone.insert(key.clone());
                    }
                }
                for image in &mut expected {
                    image.retain(|(key, _)| !gone.contains(key));
                }
                rows(new).ok_or_else(form)? == expected
            };
            if !same {
                return Err(differs(name));
            }
        }
        Ok(())
    }

    /// Compare the chosen committees and the host adverts. Returns the rows that ended with the
    /// registration of a removed validator.
    ///
    /// The converted State holds every committee with its members, its heights and its decision,
    /// and with an empty list for the statements of this release. It loses the adverts of the
    /// removed validators and no other.
    pub(super) fn ended(
        &self,
        old: &Parts<'_>,
        new: &Parts<'_>,
    ) -> Result<BTreeSet<ArchivedRow>, Refusal> {
        let removed = self.removed();
        let mut ended = BTreeSet::new();
        let mut list = |table: &'static str, key: &str, undo: bool, row: &str| {
            ended.insert(ArchivedRow {
                // The committee never took office. The converted State keeps it as history.
                kept: table == ELECTIONS,
                ..ArchivedRow::gone(table, key, undo, row)
            });
        };

        let [now, before] = former(old, ELECTIONS)?;
        let committees = former(new, ELECTIONS)?;
        for ((undo, old), new) in [(false, now), (true, before)].into_iter().zip(committees) {
            if old.len() != new.len() {
                return Err(differs(ELECTIONS));
            }
            for ((epoch, row), (new_epoch, found)) in old.iter().zip(&new) {
                let expected = if let Some(row) = row {
                    let (kept, over) =
                        committee(row, &removed).ok_or_else(|| differs(ELECTIONS))?;
                    if over {
                        list(ELECTIONS, epoch, undo, row);
                    }
                    Some(kept)
                } else {
                    None
                };
                let found = found.as_deref().map(json::from_str::<Value>).transpose();
                let found = found.map_err(|_| Refusal::form(ELECTIONS))?;
                if epoch != new_epoch || expected != found {
                    return Err(differs(ELECTIONS));
                }
            }
        }

        let mut adverts = former(old, HOSTS)?;
        let mut gone = BTreeSet::new();
        for (undo, image) in [false, true].into_iter().zip(&adverts) {
            for (account, row) in image {
                let Some(row) = row else { continue };
                let advert: Value = json::from_str(row).map_err(|_| Refusal::form(HOSTS))?;
                let peer = advert.get("peer_id").and_then(Value::as_str);
                if removed.contains(peer.ok_or(Refusal::form(HOSTS))?) {
                    list(HOSTS, account, undo, row);
                    gone.insert(account.clone());
                }
            }
        }
        for image in &mut adverts {
            image.retain(|(account, _)| !gone.contains(account));
        }
        if former(new, HOSTS)? != adverts {
            return Err(differs(HOSTS));
        }
        Ok(ended)
    }

    /// The stakes that stay, under the new IDs.
    pub(super) fn kept(
        &self,
        names: &Names<'_>,
    ) -> Result<(Vec<GenesisSelfStakeV1>, Registrations), Refusal> {
        let kept = &self.0[0].kept;
        let asset = |old: &OldAsset, table| {
            let account = names
                .controller(&old.account)
                .ok_or_else(|| differs(table))?;
            Ok::<_, Refusal>(AssetId::with_scope(
                old.definition.clone(),
                account,
                old.scope,
            ))
        };
        let mut principals = Vec::new();
        let mut validators = BTreeMap::new();
        for ((lane, validator), record) in &kept.validators {
            let id = |old| names.controller(old).ok_or_else(|| differs(VALIDATORS));
            let retired = predecessor_id_bytes(validator).map_err(|_| differs(VALIDATORS))?;
            principals.push(GenesisSelfStakeV1 {
                lane: lane.as_u32(),
                retired,
                peer: record.peer_id.public_key().clone(),
                principal: record.self_stake.clone(),
            });
            let new = PublicLaneValidatorRecord {
                lane_id: *lane,
                validator: id(validator)?,
                peer_id: record.peer_id.clone(),
                stake_account: id(&record.stake_account)?,
                total_stake: record.total_stake.clone(),
                self_stake: record.self_stake.clone(),
                metadata: record.metadata.clone(),
                status: record.status,
                activation_height: record.activation_height,
                election_exit_height: record.election_exit_height,
                deactivation_height: record.deactivation_height,
            };
            let key = (*lane, new.validator.clone());
            if validators.insert(key, new).is_some() {
                return Err(differs(VALIDATORS));
            }
        }
        let mut custody = BTreeMap::new();
        let mut total = Quantity::zero();
        for ((lane, owner), (held, amount)) in &kept.custody {
            let owner = names.controller(owner).ok_or_else(|| differs(CUSTODY))?;
            custody.insert((*lane, owner), (asset(held, CUSTODY)?, amount.clone()));
            add(&mut total, amount, RESERVES)?;
        }
        Ok((
            principals,
            Registrations {
                validators,
                custody,
                reserves: BTreeMap::from([(asset(&kept.escrow, RESERVES)?, total)]),
            },
        ))
    }

    /// The numbers of what is paid back, as the last line of the conversion's list begins.
    pub(super) fn summary(&self) -> Result<String, Refusal> {
        let [now, _] = &self.0;
        let mut sum = Quantity::zero();
        for amount in now.paid.values() {
            add(&mut sum, amount, SHARES)?;
        }
        Ok(format!(
            "returned_stakes={} withdrawals={} removed_validators={} returned_sum={sum}",
            now.shares, now.withdrawals, now.late,
        ))
    }
}

/// The list of peers after A and before it.
fn lists(cell: &str) -> Option<[Vec<String>; 2]> {
    let cell: Value = json::from_str(cell).ok()?;
    let list = |value: &Value| json::from_value::<Vec<String>>(value.clone()).ok();
    let now = list(cell.get("blocks")?)?;
    let before = match cell.get("revert")? {
        Value::Null => now.clone(),
        undo => list(undo.get("value")?)?,
    };
    Some([now, before])
}

/// The rows and the undo rows of a table as exact text, in their stored order.
pub(super) fn rows(table: &str) -> Option<[Vec<(String, String)>; 2]> {
    let images = parts(table).ok()?;
    if images.len() != 2 {
        return None;
    }
    let read = |image: &str| {
        let mut rows = Vec::new();
        each_row(images.get(image)?, |key, row| {
            rows.push((key.to_owned(), row.to_owned()));
            Some(())
        })?;
        Some(rows)
    };
    Some([read("blocks")?, read("revert")?])
}

/// Both images of a table. An undo row has the exact text of the former row, or nothing if the
/// row is new.
type Former = [Vec<(String, Option<String>)>; 2];

pub(super) fn former(world: &Parts<'_>, table: &'static str) -> Result<Former, Refusal> {
    let row = |(key, row): (String, String)| {
        if row == "null" {
            return Some((key, None));
        }
        let row = parts(&row).ok()?;
        let (1, Some(value)) = (row.len(), row.get("value")) else {
            return None;
        };
        Some((key, Some(value.to_string())))
    };
    let read = || {
        let [now, undo] = rows(world.get(table)?)?;
        let now = now.into_iter().map(|(key, row)| (key, Some(row))).collect();
        Some([now, undo.into_iter().map(row).collect::<Option<_>>()?])
    };
    read().ok_or_else(|| Refusal::form(table))
}

/// The row of a chosen committee as the converted State must hold it, and whether the committee
/// ends with the registration of a removed validator. `None`: a removed validator took office.
fn committee(row: &str, removed: &BTreeSet<String>) -> Option<(Value, bool)> {
    let mut row: Value = json::from_str(row).ok()?;
    let Some(Value::Array(members)) = row.get("preparation")?.get("committee") else {
        return None;
    };
    let mut over = false;
    for member in members {
        over |= removed.contains(member.get("validator")?.as_str()?);
    }
    let outcome = row.get("outcome")?;
    if over && *outcome != Value::Null {
        // A block has decided. Only the former committee may have stayed.
        if outcome.get("decision")?.get("kind")?.as_str()? != "retain_and_cancel" {
            return None;
        }
        over = false;
    }
    let Value::Object(members) = &mut row else {
        return None;
    };
    let nothing = Value::Array(Vec::new());
    let twice = members.insert("pq_readiness".to_owned(), nothing);
    twice.is_none().then_some((row, over))
}

/// The key that a row or an undo row of `consensus_keys` registers. An undo row of a new key
/// names none.
fn public_key(row: &str) -> Option<String> {
    let row: Value = json::from_str(row).ok()?;
    if row == Value::Null {
        return Some(String::new());
    }
    let row = row.get("value").unwrap_or(&row);
    Some(row.get("public_key")?.as_str()?.to_owned())
}
