//! Pay the stakes of other accounts back at the cut.
//!
//! WORKING CHOICE for owner question 56 (ruling 52): what an account other than the validator
//! holds with a validator, bonded or waiting for its withdrawal, returns in full to that account
//! as an ordinary balance. A validator that registered after the genesis and never took office is
//! removed, and its own stake returns too. The validators of the genesis keep their own stakes.
//!
//! Only a real office counts (ruling 61). The height of an activation gives none, and neither
//! does the choice for a later committee: any account with a small stake can be chosen. Such a
//! preparation ends with the registration of the removed validator, because no member that is no
//! validator can become ready. The new release demands every certified preparation unchanged, so
//! its row stays in the table, and [`Settlement::archived`] names it.
//!
//! The new release accepts the stake of another account only on delegation terms that the
//! validator published. Nobody agreed to such terms on the old network, so these rows cannot be
//! carried. They cannot be refused either: any account can make them, and then any account could
//! stop the upgrade.
//!
//! The step changes the parsed old State before the first converter reads it, in the image after
//! block A and in the image before it. A State without such rows keeps its exact bytes.

use super::{
    super::{
        TAIRA_DISCRIMINANT, hash,
        open_rows::Archived,
        reconstruct::{Parts, parts},
    },
    OldAsset, OldShare, bare, currency, member,
};
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_data_model::{
    account::AccountController, asset::AssetBalanceScope, nexus::PublicLaneValidatorStatus,
    validation_fee::ValidationFeePolicyRegistryV1,
};
use iroha_model_base::{metadata::Metadata, peer::PeerId, topology::LaneId};
use iroha_primitives::numeric::Quantity;
use norito::{
    codec::Encode as _,
    json::{self, Map, Value},
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fmt,
};

const VALIDATORS: &str = "public_lane_validators";
const SHARES: &str = "public_lane_stake_shares";
const CUSTODY: &str = "public_lane_stake_custody";
const RESERVES: &str = "public_lane_stake_reserves";
const ELECTIONS: &str = "validator_committee_transitions";
/// The adverts of machines for hosted services. An active registration is enough to write one.
const HOSTS: &str = "soracloud_inrou_host_capabilities";
/// The eight registrations of the genesis are active since this height.
const GENESIS: u64 = 1;

/// Tables that the old release fills for validators in office. None of them may name a validator
/// that this step removes. An ordinary account cannot write free text into any of them.
const OFFICES_IN_STATE: [&str; 2] = ["commit_topology", "prev_commit_topology"];
const OFFICES_IN_WORLD: [&str; 14] = [
    "parameters",
    "consensus_schedule",
    "sumeragi_lanes",
    "consensus_evidence",
    "global_beacon_key_sessions",
    "global_beacon_dkg",
    "tle_key_sessions",
    "tle_key_session_rosters",
    "timed_ovn_evidence",
    "domain_committees",
    "soracloud_inrou_replica_runtime",
    "soracloud_inrou_service_placements",
    "soracloud_hf_shared_lease_members",
    "soracloud_hf_shared_lease_pools",
];

/// Why the stakes of a cut cannot be settled. The text names the rows and the numbers.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::migration) struct Unsettled(String);

impl Unsettled {
    /// The one code of all these refusals, for callers that can only return a number.
    pub(in crate::migration) const CODE: u32 = 1762;
}

impl fmt::Display for Unsettled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", Self::CODE, self.0)
    }
}

impl From<Unsettled> for u32 {
    fn from(_: Unsettled) -> Self {
        Unsettled::CODE
    }
}

type Done<T> = Result<T, Unsettled>;
/// The rows of a table with typed keys, by the exact bytes of the key.
type Rows<T> = BTreeMap<Vec<u8>, T>;

fn refuse(text: impl Into<String>) -> Unsettled {
    Unsettled(text.into())
}

fn add(left: &Quantity, right: &Quantity) -> Done<Quantity> {
    left.checked_add(right)
        .map_err(|_| refuse("a sum of stakes is out of range"))
}

/// The address of an account in the old State.
fn address(account: &AccountController) -> Done<String> {
    predecessor_id_bytes(account)
        .and_then(|id| retired_literal(&id, TAIRA_DISCRIMINANT))
        .map_err(|_| refuse("an account of a stake table has no old address"))
}

/// Every column of an old registration, because the settled rows are written back.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::staking::PublicLaneValidatorRecord")]
struct Registration {
    lane_id: LaneId,
    validator: AccountController,
    peer_id: PeerId,
    stake_account: AccountController,
    total_stake: Quantity,
    self_stake: Quantity,
    metadata: Metadata,
    status: PublicLaneValidatorStatus,
    activation_height: u64,
    election_exit_height: Option<u64>,
    deactivation_height: Option<u64>,
}

#[derive(norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Blob {
    encoded_hex: String,
}

/// A row, or an undo row. An undo row without a value means that the row did not exist.
#[derive(norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Stored {
    key: Blob,
    value: Option<Blob>,
}

/// One table after block A and before it.
struct Images<T> {
    after: Rows<T>,
    before: Rows<T>,
    /// Whether the table has undo rows, also if they equal the present rows.
    touched: bool,
}

impl<T> Images<T>
where
    T: Clone + norito::SerializePayload + for<'de> norito::DeserializePayload<'de>,
{
    fn read(state: &Parts<'_>, name: &str) -> Done<Self> {
        let form = || refuse(format!("the table {name} has an unknown form"));
        let stored = |text: &str| json::from_str::<Vec<Stored>>(text).map_err(|_| form());
        let bytes = |blob: &Blob| hex::decode(&blob.encoded_hex).map_err(|_| form());
        let typed = |blob: &Blob| bare::<T>(&bytes(blob)?, Unsettled::CODE).map_err(|_| form());

        let table = parts(state.get(name).ok_or_else(form)?).map_err(|_| form())?;
        let (2, Some(undo), Some(blocks)) = (table.len(), table.get("revert"), table.get("blocks"))
        else {
            return Err(form());
        };
        let mut after = Rows::new();
        for row in stored(blocks)? {
            let value = typed(row.value.as_ref().ok_or_else(form)?)?;
            if after.insert(bytes(&row.key)?, value).is_some() {
                return Err(form());
            }
        }
        let undo = if undo.as_ref() == "{}" {
            Vec::new()
        } else {
            stored(undo)?
        };
        let mut before = after.clone();
        for row in &undo {
            let key = bytes(&row.key)?;
            if let Some(value) = &row.value {
                before.insert(key, typed(value)?);
            } else {
                before.remove(&key);
            }
        }
        Ok(Self {
            after,
            before,
            touched: !undo.is_empty(),
        })
    }
}

/// The four stake tables of one image.
struct Image<'a> {
    validators: &'a Rows<Registration>,
    shares: &'a Rows<OldShare>,
    custody: &'a Rows<(OldAsset, Quantity)>,
    reserves: &'a Rows<Quantity>,
}

/// What one account gets back from one validator.
struct Returned {
    lane: u32,
    validator: String,
    owner: String,
    bonded: Quantity,
    waiting: Quantity,
    withdrawals: usize,
}

/// A registration that ends with the cut.
struct Removed {
    lane: u32,
    validator: String,
    peer: String,
}

/// The rows of the genesis validators, with nothing but their own stakes.
#[derive(Default)]
struct Kept {
    validators: Rows<Registration>,
    shares: Rows<OldShare>,
    custody: Rows<(OldAsset, Quantity)>,
    reserves: Rows<Quantity>,
}

impl Kept {
    /// The four tables as the old release writes them, without undo rows.
    fn tables(&self) -> [(&'static str, String); 4] {
        [
            (VALIDATORS, written(&self.validators)),
            (SHARES, written(&self.shares)),
            (CUSTODY, written(&self.custody)),
            (RESERVES, written(&self.reserves)),
        ]
    }
}

fn written<T: norito::codec::Encode>(rows: &Rows<T>) -> String {
    let rows: Vec<_> = rows
        .iter()
        .map(|(key, value)| {
            format!(
                r#"{{"key":{{"encoded_hex":"{}"}},"value":{{"encoded_hex":"{}"}}}}"#,
                hex::encode(key),
                hex::encode(value.encode())
            )
        })
        .collect();
    format!(r#"{{"revert":[],"blocks":[{}]}}"#, rows.join(","))
}

/// One image, divided into what stays and what goes back.
struct Split {
    kept: Kept,
    returned: Vec<Returned>,
    removed: Vec<Removed>,
    /// Key of the reserve row: the balance that holds every stake.
    escrow: Vec<u8>,
    /// The liability of that row before the payment.
    reserved: Quantity,
}

impl Split {
    fn owed(&self) -> Done<BTreeMap<String, Quantity>> {
        let mut owed = BTreeMap::new();
        for row in &self.returned {
            let sum: &mut Quantity = owed.entry(row.owner.clone()).or_default();
            *sum = add(&add(sum, &row.bonded)?, &row.waiting)?;
        }
        Ok(owed)
    }
}

/// The sum of the open withdrawals of a share, if each has the form that the old release writes.
fn waiting(share: &OldShare) -> Option<Quantity> {
    let mut sum = Quantity::zero();
    for (id, request) in &share.pending_unbonds {
        if *id != request.request_id
            || request.amount.is_zero()
            || request.slashable_through_height == 0
            || request.liability_release_height < request.slashable_through_height
        {
            return None;
        }
        sum = sum.checked_add(&request.amount).ok()?;
    }
    Some(sum)
}

/// Divide one image. Only the genesis can write a registration that is active since block 1. The
/// height and the status of every other one say that it may be chosen, not that it was.
fn split(image: &Image<'_>) -> Done<Split> {
    let mut reserves = image.reserves.iter();
    let (Some((escrow, reserved)), None) = (reserves.next(), reserves.next()) else {
        return Err(refuse("the stakes need exactly one reserve row"));
    };
    let mut shares: Rows<Vec<(&Vec<u8>, &OldShare)>> = Rows::new();
    for (key, share) in image.shares {
        let seat = (share.lane_id, share.validator.clone());
        if *key != (seat.0, seat.1.clone(), share.staker.clone()).encode() {
            return Err(refuse("a stake share has the key of another share"));
        }
        shares.entry(seat.encode()).or_default().push((key, share));
    }
    let mut custody = image.custody.clone();

    let mut kept = Kept::default();
    let mut returned = Vec::new();
    let mut removed = Vec::new();
    let mut own_stakes = Quantity::zero();
    let mut paid = Quantity::zero();
    for (key, record) in image.validators {
        let lane = record.lane_id.as_u32();
        let validator = address(&record.validator)?;
        let refuse_it =
            |text: String| refuse(format!("the validator {validator} on lane {lane} {text}"));
        if *key != (record.lane_id, record.validator.clone()).encode()
            || record.stake_account != record.validator
        {
            return Err(refuse_it("has a registration of an unknown form".into()));
        }
        let original = record.activation_height == GENESIS;
        if original
            && (record.status != PublicLaneValidatorStatus::Active
                || record.election_exit_height.is_some()
                || record.deactivation_height.is_some())
        {
            return Err(refuse_it("is of the genesis and gave up its seat".into()));
        }

        let mut bonded = Quantity::zero();
        let mut own = Quantity::zero();
        let mut held = Quantity::zero();
        for (share_key, share) in shares.remove(key).unwrap_or_default() {
            let waiting = waiting(share)
                .ok_or_else(|| refuse_it("has a withdrawal of an unknown form".into()))?;
            let whole = add(&share.bonded, &waiting)?;
            bonded = add(&bonded, &share.bonded)?;
            held = add(&held, &whole)?;
            let mine = share.staker == record.validator;
            if mine {
                own = share.bonded.clone();
            }
            if mine && original {
                if !share.pending_unbonds.is_empty() {
                    return Err(refuse_it(format!(
                        "is of the genesis and withdraws {waiting} of its own stake"
                    )));
                }
                kept.shares.insert(share_key.clone(), share.clone());
            } else {
                paid = add(&paid, &whole)?;
                returned.push(Returned {
                    lane,
                    validator: validator.clone(),
                    owner: address(&share.staker)?,
                    bonded: share.bonded.clone(),
                    waiting,
                    withdrawals: share.pending_unbonds.len(),
                });
            }
        }
        for (name, stored, sum) in [
            ("total stake", &record.total_stake, &bonded),
            ("own stake", &record.self_stake, &own),
        ] {
            if stored != sum {
                return Err(refuse_it(format!(
                    "has the {name} {stored}, but its shares add up to {sum}"
                )));
            }
        }
        let asset = match custody.remove(key) {
            None if held.is_zero() => None,
            Some((asset, amount)) if amount == held && asset.encode() == *escrow => Some(asset),
            found => {
                let found = found.map_or_else(Quantity::zero, |(_, amount)| amount);
                return Err(refuse_it(format!(
                    "has {found} in custody, but its shares hold {held}, or another account \
                     holds them"
                )));
            }
        };
        if original {
            let Some(asset) = asset.filter(|_| !own.is_zero()) else {
                return Err(refuse_it("is of the genesis and has no own stake".into()));
            };
            own_stakes = add(&own_stakes, &own)?;
            kept.custody.insert(key.clone(), (asset, own.clone()));
            let mut record = record.clone();
            record.total_stake = own;
            kept.validators.insert(key.clone(), record);
        } else {
            removed.push(Removed {
                lane,
                validator,
                peer: record.peer_id.to_string(),
            });
        }
    }
    if !shares.is_empty() || !custody.is_empty() {
        return Err(refuse(
            "a stake share or a custody row names a validator that is not registered",
        ));
    }
    same_own_stakes(&kept)?;
    // More money may lie on the account, but the reserve row must be explained to the last unit.
    if reserved.checked_sub(&paid).ok().as_ref() != Some(&own_stakes) {
        return Err(refuse(format!(
            "the reserve row holds {reserved}, but the genesis validators own {own_stakes} and \
             the other accounts {paid}"
        )));
    }
    kept.reserves.insert(escrow.clone(), own_stakes);
    Ok(Split {
        kept,
        returned,
        removed,
        escrow: escrow.clone(),
        reserved: reserved.clone(),
    })
}

/// The genesis gave each registration the same stake, and no table repeats that number. So a
/// stake that differs from the others was changed. The new release takes the genesis as the first
/// liable height of these stakes, and that is wrong for an amount that came later.
fn same_own_stakes(kept: &Kept) -> Done<()> {
    let mut rows = kept.validators.values();
    let Some(first) = rows.next() else {
        return Err(refuse("the State has no validator of the genesis"));
    };
    if let Some(other) = rows.find(|row| row.self_stake != first.self_stake) {
        return Err(refuse(format!(
            "the genesis validators started with equal stakes, but {} on lane {} has {} and {} on \
             lane {} has {}",
            address(&first.validator)?,
            first.lane_id.as_u32(),
            first.self_stake,
            address(&other.validator)?,
            other.lane_id.as_u32(),
            other.self_stake,
        )));
    }
    Ok(())
}

/// The rows of a table with text keys: its undo rows and its present rows.
fn images(table: &Parts<'_>, name: &str) -> Done<[Map; 2]> {
    let form = || refuse(format!("the table {name} has an unknown form"));
    let text = member(table, name, Unsettled::CODE).map_err(|_| form())?;
    let Ok(Value::Object(mut images)) = json::from_str(text) else {
        return Err(form());
    };
    match (images.remove("revert"), images.remove("blocks")) {
        (Some(Value::Object(undo)), Some(Value::Object(blocks))) if images.is_empty() => {
            Ok([undo, blocks])
        }
        _ => Err(form()),
    }
}

/// The members of a JSON object as exact text, in their order.
fn ordered(object: &str) -> Option<Vec<(&str, &str)>> {
    let mut parser = json::Parser::new(object);
    let mut map = json::MapVisitor::new(&mut parser).ok()?;
    let mut members = Vec::new();
    while let Some(key) = map.next_key().ok()? {
        let json::KeyRef::Borrowed(name) = key else {
            return None;
        };
        let text = map
            .parse_value_with_parser(|parser| {
                parser.skip_ws();
                let start = parser.position();
                parser.skip_value_lexical()?;
                Ok(&object[start..parser.position()])
            })
            .ok()?;
        members.push((name, text));
    }
    map.finish().ok()?;
    Some(members)
}

/// The balances after A, and the undo rows that restore those before it.
struct Balances {
    undo: Map,
    blocks: Map,
}

impl Balances {
    /// One balance after A and before it.
    fn get(&self, key: &str) -> Done<[Option<Quantity>; 2]> {
        let form = || refuse(format!("the balance {key} has an unknown form"));
        let read = |value: &Value| json::from_value(value.clone()).map_err(|_| form());
        let after: Option<Quantity> = self.blocks.get(key).map(read).transpose()?;
        let before = match self.undo.get(key) {
            None => after.clone(),
            Some(Value::Null) => None,
            Some(row) => Some(read(row.get("value").ok_or_else(form)?)?),
        };
        Ok([after, before])
    }

    /// Keep an undo row that is there, and add one if the two balances differ.
    fn set(&mut self, key: String, [after, before]: [Option<Quantity>; 2]) -> Done<()> {
        let value = |amount: &Quantity| {
            json::to_value(amount).map_err(|_| refuse("a balance cannot be written"))
        };
        if self.undo.contains_key(&key) || after != before {
            let row = match &before {
                None => Value::Null,
                Some(amount) => Value::Object(Map::from([("value".to_owned(), value(amount)?)])),
            };
            self.undo.insert(key.clone(), row);
        }
        match &after {
            None => self.blocks.remove(&key),
            Some(amount) => self.blocks.insert(key, value(amount)?),
        };
        Ok(())
    }
}

/// Every owner must be an account in the same image.
///
/// The old release removes no account that a stake table names, so this always holds. The new
/// release does not open a State that has a balance of an unknown account.
fn registered(world: &Parts<'_>, owed: &[BTreeMap<String, Quantity>; 2]) -> Done<()> {
    let [undo, blocks] = images(world, "accounts")?;
    let [after, before] = owed;
    let missing = after
        .keys()
        .find(|owner| !blocks.contains_key(*owner))
        .or_else(|| {
            before.keys().find(|owner| match undo.get(*owner) {
                None => !blocks.contains_key(*owner),
                Some(row) => *row == Value::Null,
            })
        });
    missing.map_or(Ok(()), |owner| {
        Err(refuse(format!(
            "{owner} gets a stake back, but is not an account"
        )))
    })
}

/// Move the returned stakes from the escrow balance to their owners. `None` if there are none.
///
/// The escrow account also collects fees. So its balance may be higher than the reserve row, and
/// the difference stays where it is.
fn pay(world: &Parts<'_>, splits: [&Split; 2]) -> Done<Option<Cow<'static, str>>> {
    let escrow: OldAsset = bare(&splits[0].escrow, Unsettled::CODE)
        .map_err(|_| refuse("the reserve row names no balance"))?;
    let row = |owner: &str| format!("{}#{owner}", escrow.definition);
    let bank = row(&address(&escrow.account)?);
    let [undo, blocks] = images(world, "assets")?;
    let mut balances = Balances { undo, blocks };
    let mut held = balances.get(&bank)?;
    for (balance, split) in held.iter().zip(splits) {
        let found = balance.clone().unwrap_or_default();
        if found < split.reserved {
            return Err(refuse(format!(
                "the escrow account holds {found}, but the reserve row needs {}",
                split.reserved
            )));
        }
    }
    let owed = [splits[0].owed()?, splits[1].owed()?];
    if owed.iter().all(BTreeMap::is_empty) {
        return Ok(None);
    }
    let network = currency(world).map_err(|_| refuse("the currency of the network is unknown"))?;
    if escrow.definition != network || escrow.scope != AssetBalanceScope::Global {
        return Err(refuse("the stakes are not in the currency of the network"));
    }
    registered(world, &owed)?;

    for (balance, owed) in held.iter_mut().zip(&owed) {
        let mut left = balance.take().unwrap_or_default();
        for amount in owed.values() {
            left = left
                .checked_sub(amount)
                .map_err(|_| refuse("the escrow account holds less than it owes"))?;
        }
        *balance = Some(left);
    }
    balances.set(bank, held)?;
    let owners: BTreeSet<&String> = owed.iter().flat_map(BTreeMap::keys).collect();
    for owner in owners {
        let name = row(owner);
        let mut credited = balances.get(&name)?;
        for (balance, owed) in credited.iter_mut().zip(&owed) {
            if let Some(amount) = owed.get(owner) {
                *balance = Some(add(&balance.take().unwrap_or_default(), amount)?);
            }
        }
        balances.set(name, credited)?;
    }
    let text = |rows: Map| {
        json::to_json(&Value::Object(rows)).map_err(|_| refuse("the balances cannot be written"))
    };
    Ok(Some(Cow::Owned(format!(
        r#"{{"revert":{},"blocks":{}}}"#,
        text(balances.undo)?,
        text(balances.blocks)?
    ))))
}

/// Refuse to remove a validator that holds an office.
fn refuse_office(state: &Parts<'_>, world: &Parts<'_>, peers: &BTreeSet<String>) -> Done<()> {
    let unnamed = |tables: &Parts<'_>, name: &str| -> Done<()> {
        let text = tables
            .get(name)
            .ok_or_else(|| refuse(format!("the State has no table {name}")))?;
        peers
            .iter()
            .find(|peer| text.contains(peer.as_str()))
            .map_or(Ok(()), |peer| {
                Err(refuse(format!(
                    "the table {name} names the validator key {peer}, which registered after the \
                     genesis"
                )))
            })
    };
    for name in OFFICES_IN_STATE {
        unnamed(state, name)?;
    }
    for name in OFFICES_IN_WORLD {
        unnamed(world, name)?;
    }
    Ok(())
}

/// The prepared committees that name a removed validator and that no block has decided about.
///
/// A cancelled one is history: the former committee stayed. One that took office refuses the cut.
/// The last block of an epoch decides about the committee of the next one, so in the image after
/// A an undecided committee begins after A + 1, and in the image before A after A.
fn ended_committees(
    world: &Parts<'_>,
    peers: &BTreeSet<String>,
    height: u64,
) -> Done<Vec<Archived>> {
    const WHY: &str = "a committee that was chosen and never took office; it names a validator \
                       whose registration ends, and the row stays as history";
    let mut ended = Vec::new();
    for (epoch, raw, undo) in stored(&texts(world, ELECTIONS)?, ELECTIONS)? {
        let Some(peer) = peers.iter().find(|peer| raw.contains(peer.as_str())) else {
            continue;
        };
        let form = || {
            refuse(format!(
                "the prepared committee of epoch {epoch} has an unknown form"
            ))
        };
        let row: Value = json::from_str(raw).map_err(|_| form())?;
        let outcome = row.get("outcome").ok_or_else(form)?;
        let decision = outcome.get("decision").and_then(|made| made.get("kind"));
        match decision.and_then(Value::as_str) {
            Some("retain_and_cancel") => continue,
            Some("activate") => {
                return Err(refuse(format!(
                    "the committee of epoch {epoch} took office with the validator key {peer}, \
                     which registered after the genesis"
                )));
            }
            None if *outcome == Value::Null => {}
            _ => return Err(form()),
        }
        let first = row
            .get("preparation")
            .and_then(|preparation| preparation.get("first_height"))
            .and_then(Value::as_u64)
            .ok_or_else(form)?;
        let next = if undo {
            height
        } else {
            height.saturating_add(1)
        };
        if first <= next {
            return Err(refuse(format!(
                "the committee of epoch {epoch} begins with block {first}, and no block decided \
                 about it"
            )));
        }
        ended.push(Archived {
            table: ELECTIONS,
            key: epoch.to_owned(),
            // The network itself writes this row. It belongs to no account.
            owner: String::new(),
            why: WHY,
            signed: false,
            undo,
            sha256: Archived::digest(raw),
            // Every committee row goes on as history.
            kept: true,
            detail: String::new(),
        });
    }
    Ok(ended)
}

/// The host adverts of removed validators, and the table without them.
///
/// The advert must name the key of the registration (`require_inrou_host_peer_binding` of the old
/// release), and that key cannot change once the registration is active.
fn ended_adverts(
    world: &Parts<'_>,
    peers: &BTreeSet<String>,
) -> Done<(Vec<Archived>, Cow<'static, str>)> {
    const WHY: &str = "the host advert of a validator whose registration ends";
    let table = texts(world, HOSTS)?;
    let mut ended = Vec::new();
    let mut gone = BTreeSet::new();
    for (owner, raw, undo) in stored(&table, HOSTS)? {
        let row: Value = json::from_str(raw).map_err(|_| refuse("a host advert cannot be read"))?;
        let peer = row.get("peer_id").and_then(Value::as_str);
        if peer.is_some_and(|peer| peers.contains(peer)) {
            gone.insert(owner);
            ended.push(Archived {
                table: HOSTS,
                key: owner.to_owned(),
                owner: owner.to_owned(),
                why: WHY,
                signed: true,
                undo,
                sha256: Archived::digest(raw),
                kept: false,
                detail: String::new(),
            });
        }
    }
    let kept = filtered(&table, |owner| gone.contains(owner));
    Ok((ended, kept))
}

/// The undo rows and the present rows of a table as exact text, in their order.
fn texts<'a>(world: &'a Parts<'_>, name: &str) -> Done<[Vec<(&'a str, &'a str)>; 2]> {
    let read = || {
        let images = <[_; 2]>::try_from(ordered(world.get(name)?)?).ok()?;
        let [("revert", undo), ("blocks", blocks)] = images else {
            return None;
        };
        Some([ordered(undo)?, ordered(blocks)?])
    };
    read().ok_or_else(|| refuse(format!("the table {name} has an unknown form")))
}

/// Every present row and every former row that an undo row holds, with `true` for the former ones.
fn stored<'a>(
    [undo, blocks]: &[Vec<(&'a str, &'a str)>; 2],
    name: &str,
) -> Done<Vec<(&'a str, &'a str, bool)>> {
    let mut rows: Vec<_> = blocks
        .iter()
        .map(|(key, row)| (*key, *row, false))
        .collect();
    // `null` says that the key did not exist.
    for (key, row) in undo.iter().filter(|(_, row)| *row != "null") {
        let former = ordered(row);
        let Some([("value", row)]) = former.as_deref() else {
            return Err(refuse(format!("the table {name} has an unknown form")));
        };
        rows.push((*key, *row, true));
    }
    Ok(rows)
}

/// One table without the rows that `gone` names. Everything else keeps its exact text and order:
/// the new release compares the key registry byte by byte with what it writes itself.
fn filtered(images: &[Vec<(&str, &str)>; 2], gone: impl Fn(&str) -> bool) -> Cow<'static, str> {
    let rows = images.each_ref().map(|rows| {
        let kept: Vec<_> = rows
            .iter()
            .filter(|(key, _)| !gone(key))
            .map(|(key, row)| format!(r#""{key}":{row}"#))
            .collect();
        kept.join(",")
    });
    Cow::Owned(format!(
        r#"{{"revert":{{{}}},"blocks":{{{}}}}}"#,
        rows[0], rows[1]
    ))
}

/// The three registries of peers without the removed validators, in both images.
fn without(
    world: &Parts<'_>,
    peers: &BTreeSet<String>,
) -> Done<[(&'static str, Cow<'static, str>); 3]> {
    let keys = texts(world, "consensus_keys")?;
    let mut gone = BTreeSet::new();
    for (id, row) in keys.iter().flatten() {
        let row: Value =
            json::from_str(row).map_err(|_| refuse("a validator key cannot be read"))?;
        // An undo row holds the former row in this field, or it is `null`.
        let row = row.get("value").unwrap_or(&row);
        let key = row.get("public_key").and_then(Value::as_str);
        if key.is_some_and(|key| peers.contains(key)) {
            gone.insert(*id);
        }
    }
    let index = texts(world, "consensus_keys_by_pk")?;
    Ok([
        ("peers", Cow::Owned(remaining(world, peers)?)),
        ("consensus_keys", filtered(&keys, |id| gone.contains(id))),
        (
            "consensus_keys_by_pk",
            filtered(&index, |key| peers.contains(key)),
        ),
    ])
}

/// The list of peers without the removed validators, after A and before it.
fn remaining(world: &Parts<'_>, peers: &BTreeSet<String>) -> Done<String> {
    let form = || refuse("the list of peers has an unknown form");
    let list = |value: Option<&Value>| -> Done<Value> {
        let mut list = value.and_then(Value::as_array).ok_or_else(form)?.clone();
        list.retain(|peer| peer.as_str().is_none_or(|peer| !peers.contains(peer)));
        Ok(Value::Array(list))
    };
    let text = |value: &Value| json::to_json(value).map_err(|_| form());

    let cell = member(world, "peers", Unsettled::CODE).map_err(|_| form())?;
    let cell: Value = json::from_str(cell).map_err(|_| form())?;
    let after = list(cell.get("blocks"))?;
    let undo = match cell.get("revert").ok_or_else(form)? {
        Value::Null => None,
        undo => Some(list(undo.get("value"))?).filter(|before| *before != after),
    };
    let undo = match undo {
        None => "null".to_owned(),
        Some(before) => format!(r#"{{"value":{}}}"#, text(&before)?),
    };
    Ok(format!(r#"{{"revert":{undo},"blocks":{}}}"#, text(&after)?))
}

/// The network pays rewards only under a registry of fee policies, and a claim is no row of the
/// State. With such a registry, somebody could have a reward that this step does not know.
fn refuse_rewards(world: &Parts<'_>) -> Done<()> {
    let name = ValidationFeePolicyRegistryV1::PARAMETER_ID_STR;
    let text = member(world, "parameters", Unsettled::CODE)
        .map_err(|_| refuse("the World has no parameters"))?;
    if text.contains(name) {
        return Err(refuse(format!(
            "the parameter {name} exists, so a stake could have a reward, and no rule pays it"
        )));
    }
    Ok(())
}

/// What the cut pays back and removes. The default says that there was nothing.
#[derive(Default)]
pub(in crate::migration) struct Settlement {
    rows: Vec<String>,
    stakes: usize,
    withdrawals: usize,
    removed: usize,
    sum: Quantity,
    archived: Vec<Archived>,
}

impl Settlement {
    fn of(split: &Split, archived: Vec<Archived>) -> Done<Self> {
        let mut rows: Vec<_> = split
            .returned
            .iter()
            .map(|row| {
                format!(
                    "returned_stake lane={} validator={} owner={} bonded={} withdrawals={} \
                     waiting={}",
                    row.lane, row.validator, row.owner, row.bonded, row.withdrawals, row.waiting
                )
            })
            .chain(split.removed.iter().map(|row| {
                format!(
                    "removed_validator lane={} validator={} peer={}",
                    row.lane, row.validator, row.peer
                )
            }))
            .collect();
        rows.sort_unstable();
        let mut sum = Quantity::zero();
        for amount in split.owed()?.values() {
            sum = add(&sum, amount)?;
        }
        Ok(Self {
            rows,
            stakes: split.returned.len(),
            withdrawals: split.returned.iter().map(|row| row.withdrawals).sum(),
            removed: split.removed.len(),
            sum,
            archived,
        })
    }

    /// The rows that end with the registration of a removed validator, for the one collection of
    /// archived rows. [`Self::lines`] does not print them.
    ///
    /// The new State does not hold the host adverts. It does hold a prepared committee, unchanged:
    /// the new release compares these rows with the certified history of the old network.
    pub(in super::super) fn archived(&self) -> &[Archived] {
        &self.archived
    }

    /// One line for each returned stake and each removed validator, then the numbers, the sum
    /// and the SHA-256 of the lines before. Each line ends with a line feed in that digest.
    pub(in crate::migration) fn lines(&self) -> Vec<String> {
        let mut lines = self.rows.clone();
        let mut text = String::new();
        for line in &lines {
            text.push_str(line);
            text.push('\n');
        }
        lines.push(format!(
            "returned_stakes={} withdrawals={} removed_validators={} returned_sum={} \
             returned_stakes_sha256={}",
            self.stakes,
            self.withdrawals,
            self.removed,
            self.sum,
            hex::encode(hash(text.as_bytes()))
        ));
        lines
    }
}

/// Pay the stakes of other accounts back and remove the validators without an office.
///
/// `height` is the height of A. `state` and `world` are the parsed old State. Their digest must
/// have been taken from the original text before. A State without such stakes, without such
/// validators and without undo rows in the four stake tables stays as it is.
///
/// Undo rows of a stake table that restore the present rows are dropped. The old release writes
/// them for every validator when any account changes its key.
///
/// # Errors
///
/// Refuses each of these by name, with both numbers where there are two: a changed stake or
/// registration of a genesis validator; a validator that registered later and holds an office;
/// sums of the four tables that do not agree; an escrow account that holds less than the reserve
/// row; an owner that is not an account; a State that could have rewards; any row of an unknown
/// form. Nothing is changed then.
pub(in crate::migration) fn settle(
    state: &mut Parts<'_>,
    world: &mut Parts<'_>,
    height: u64,
) -> Done<Settlement> {
    let validators = Images::<Registration>::read(state, VALIDATORS)?;
    let shares = Images::<OldShare>::read(state, SHARES)?;
    let custody = Images::<(OldAsset, Quantity)>::read(state, CUSTODY)?;
    let reserves = Images::<Quantity>::read(state, RESERVES)?;
    let after = split(&Image {
        validators: &validators.after,
        shares: &shares.after,
        custody: &custody.after,
        reserves: &reserves.after,
    })?;
    let before = split(&Image {
        validators: &validators.before,
        shares: &shares.before,
        custody: &custody.before,
        reserves: &reserves.before,
    })?;
    let kept = after.kept.tables();
    if kept != before.kept.tables() {
        return Err(refuse(
            "the last block changed a registration or an own stake of a genesis validator",
        ));
    }
    let removed = after.removed.iter().chain(&before.removed);
    let peers: BTreeSet<String> = removed.map(|row| row.peer.clone()).collect();
    for record in after.kept.validators.values() {
        let peer = record.peer_id.to_string();
        if peers.contains(&peer) {
            return Err(refuse(format!(
                "a validator that registered after the genesis uses the key {peer} of a genesis \
                 validator"
            )));
        }
    }

    let balances = pay(world, [&after, &before])?;
    let touched = validators.touched || shares.touched || custody.touched || reserves.touched;
    if balances.is_none() && peers.is_empty() && !touched {
        return Ok(Settlement::default());
    }
    if balances.is_some() || !peers.is_empty() {
        refuse_rewards(world)?;
    }
    let mut tables = Vec::new();
    let mut archived = Vec::new();
    if !peers.is_empty() {
        refuse_office(state, world, &peers)?;
        archived = ended_committees(world, &peers, height)?;
        let (adverts, hosts) = ended_adverts(world, &peers)?;
        if !adverts.is_empty() {
            archived.extend(adverts);
            tables.push((HOSTS, hosts));
        }
        tables.extend(without(world, &peers)?);
    }
    let settlement = Settlement::of(&after, archived)?;

    for (name, text) in kept {
        state.insert(name, Cow::Owned(text));
    }
    if let Some(text) = balances {
        world.insert("assets", text);
    }
    for (name, text) in tables {
        world.insert(name, text);
    }
    Ok(settlement)
}

#[cfg(test)]
#[path = "settle/tests.rs"]
mod tests;
