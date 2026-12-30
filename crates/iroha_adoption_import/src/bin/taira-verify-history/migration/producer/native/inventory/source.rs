//! What the converted State must hold, read from the old State. The stakes have their own reader,
//! `old_stakes`.
//!
//! The rows are decoded with the layouts of the old release. An account gets its new ID by the
//! published rule, or by [`network_accounts`] if nobody has a key for it. The converter knows the
//! account fields of every permission. This reader does not use that list: it renames every old
//! address that it finds in a payload.

use super::super::{super::Wallet, wallet::OriginalIssuance};
use super::{
    AUTHORITY, Authority, CITIZENS, Citizen, DOMAINS, Grant, IDENTITIES, LOAD, Loads, MEMBERS,
    OFFLINE, PERMISSIONS, Parts, ROLES, Refusal, Supply, TAIRA_DISCRIMINANT, Table,
    network_accounts, parts,
};
use iroha_adoption_import::{
    decode_retired_literal, predecessor::predecessor_id_bytes, rekey_controller_id, retired_literal,
};
use iroha_data_model::account::{AccountController, AccountId};
use iroha_primitives::numeric::Quantity;
use norito::json::{self, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Fields of a payload whose text the application chooses. Such a name may look like an address
/// and still name something else, and the conversion keeps it. No other field is excluded.
const CHOSEN: [&str; 12] = [
    "canonical_name",
    "deployment_id",
    "entrypoint",
    "label",
    "name",
    "nft",
    "permission",
    "policy_id",
    "reference",
    "referendum_id",
    "table",
    "trigger",
];

/// The new ID of an old address.
pub(super) struct Names<'a> {
    /// Every account of the old State with the ID that the conversion gave it.
    known: &'a BTreeMap<String, String>,
    /// The accounts of the network itself, derived again.
    network: BTreeMap<String, String>,
}

impl<'a> Names<'a> {
    /// Derive the ID of every account again. Refuses if `known`, the table of the conversion,
    /// has another one.
    pub(super) fn new(
        world: &Parts<'_>,
        known: &'a BTreeMap<String, String>,
    ) -> Result<Self, Refusal> {
        let network = network_accounts::derive(world, known)?;
        let names = Self { known, network };
        for (old, new) in known {
            if names.of(old).as_ref() != Some(new) {
                return Err(Refusal::new(IDENTITIES, "accounts"));
            }
        }
        Ok(names)
    }

    /// The new ID. `None`: the text is not an old address. The account may be unknown, because
    /// a row can name an account that does not exist.
    pub(super) fn of(&self, old: &str) -> Option<String> {
        if let Some(new) = self.network.get(old) {
            // It has no signing key, so its ID does not follow from the old address.
            return Some(new.clone());
        }
        let retired = decode_retired_literal(old, TAIRA_DISCRIMINANT).ok()?;
        let id = AccountId::from_id_bytes(rekey_controller_id(&retired).ok()?);
        Some(id.to_string())
    }

    /// The old address of every account that the old State registers.
    pub(super) fn registered(&self) -> impl Iterator<Item = &str> {
        self.known.keys().map(String::as_str)
    }

    /// The new ID of an account of the old State.
    pub(super) fn account(&self, old: &str) -> Option<String> {
        self.known.contains_key(old).then(|| self.of(old))?
    }

    pub(super) fn controller(&self, old: &AccountController) -> Option<AccountId> {
        AccountId::parse_encoded(&self.account(&literal(old)?)?).ok()
    }

    /// `text` with the new ID in the place of every old address, also between other text.
    pub(super) fn text(&self, text: &str) -> String {
        let outside = |c: char| !c.is_alphanumeric();
        let mut renamed = String::new();
        for piece in text.split_inclusive(outside) {
            let word = piece.trim_end_matches(outside);
            renamed.push_str(self.of(word).as_deref().unwrap_or(word));
            renamed.push_str(&piece[word.len()..]);
        }
        renamed
    }

    fn payload(&self, payload: &Value) -> Value {
        match payload {
            Value::String(text) => Value::String(self.text(text)),
            Value::Array(items) => {
                Value::Array(items.iter().map(|item| self.payload(item)).collect())
            }
            Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(name, value)| {
                        if CHOSEN.contains(&name.as_str()) {
                            (name.clone(), value.clone())
                        } else {
                            (self.text(name), self.payload(value))
                        }
                    })
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    /// A citizen and its bond. The row names the account of its key once more.
    fn citizen(&self, account: &str, row: &Value) -> Option<Citizen> {
        let Value::Object(row) = row else {
            return None;
        };
        let (3, true) = (row.len(), row.get("owner")?.as_str()? == account) else {
            return None;
        };
        let bond = json::from_value(row.get("amount")?.clone()).ok()?;
        let since = json::from_value(row.get("bonded_height")?.clone()).ok()?;
        Some((self.account(account)?, bond, since))
    }

    fn grants(&self, rows: &Value) -> Option<BTreeSet<Grant>> {
        let Value::Array(rows) = rows else {
            return None;
        };
        let mut grants = BTreeSet::new();
        for row in rows {
            let Value::Object(row) = row else {
                return None;
            };
            let (2, Some(Value::String(name)), Some(payload)) =
                (row.len(), row.get("name"), row.get("payload"))
            else {
                return None;
            };
            let payload = json::to_json(&self.payload(payload)).ok()?;
            if !grants.insert((name.clone(), payload)) {
                return None;
            }
        }
        Some(grants)
    }
}

/// The address of an account in the old State.
pub(super) fn literal(old: &AccountController) -> Option<String> {
    let retired = predecessor_id_bytes(old).ok()?;
    retired_literal(&retired, TAIRA_DISCRIMINANT).ok()
}

/// Both images of a table of the World.
pub(super) fn images(world: &Parts<'_>, table: &'static str) -> Result<[Map; 2], Refusal> {
    let form = || Refusal::form(table);
    let images = parts(world.get(table).ok_or_else(form)?).map_err(|_| form())?;
    if images.len() != 2 {
        return Err(form());
    }
    let rows = |image: &str| match json::from_str(images.get(image).ok_or_else(form)?) {
        Ok(Value::Object(rows)) => Ok(rows),
        _ => Err(form()),
    };
    Ok([rows("blocks")?, rows("revert")?])
}

/// Read a table. `row` returns the new key and the new value of an old row, or `None` if the
/// row cannot belong to the old State. It gets no value for a row that did not exist before A.
fn table<K: Ord, V>(
    world: &Parts<'_>,
    name: &'static str,
    row: impl Fn(&str, Option<&Value>) -> Option<(K, Option<V>)>,
) -> Result<Table<K, V>, Refusal> {
    read(&images(world, name)?, name, row)
}

/// [`table`] for these images.
fn read<K: Ord, V>(
    [current, undo]: &[Map; 2],
    name: &'static str,
    row: impl Fn(&str, Option<&Value>) -> Option<(K, Option<V>)>,
) -> Result<Table<K, V>, Refusal> {
    let differs = || Refusal::new(AUTHORITY, name);
    let mut table = Table {
        now: BTreeMap::new(),
        before: BTreeMap::new(),
    };
    for (key, value) in current {
        let (key, Some(value)) = row(key, Some(value)).ok_or_else(differs)? else {
            return Err(differs());
        };
        // Two old rows must not become one.
        if table.now.insert(key, value).is_some() {
            return Err(differs());
        }
    }
    for (key, prior) in undo {
        let prior = match prior {
            Value::Null => None,
            Value::Object(prior) if prior.len() == 1 => {
                Some(prior.get("value").ok_or_else(|| Refusal::form(name))?)
            }
            _ => return Err(Refusal::form(name)),
        };
        let (key, value) = row(key, prior).ok_or_else(differs)?;
        if table.before.insert(key, value).is_some() {
            return Err(differs());
        }
    }
    Ok(table)
}

/// The permissions that end with the trigger that they name. The old release removes them when
/// somebody unregisters the trigger.
const OF_A_TRIGGER: [&str; 4] = [
    "CanExecuteTrigger",
    "CanModifyTrigger",
    "CanModifyTriggerMetadata",
    "CanUnregisterTrigger",
];

/// Take the permissions on the `ended` triggers out of a list. Returns whether there was one.
fn end(permissions: &mut Value, ended: &BTreeSet<String>) -> Option<bool> {
    let Value::Array(permissions) = permissions else {
        return None;
    };
    let before = permissions.len();
    permissions.retain(|permission| {
        let name = permission.get("name").and_then(Value::as_str);
        let trigger = permission.get("payload").and_then(|own| own.get("trigger"));
        let trigger = trigger.and_then(Value::as_str);
        !(name.is_some_and(|name| OF_A_TRIGGER.contains(&name))
            && trigger.is_some_and(|trigger| ended.contains(trigger)))
    });
    Some(permissions.len() < before)
}

/// The permissions of the accounts, or those of the roles, without the ones on triggers that no
/// longer exist. An account whose last permission ended has no row any more. A role stays.
fn left(
    world: &Parts<'_>,
    table: &'static str,
    ended: &BTreeSet<String>,
) -> Result<[Map; 2], Refusal> {
    let form = || Refusal::form(table);
    let [mut now, mut before] = images(world, table)?;
    let over = |row: &mut Value| {
        if table == ROLES {
            end(row.as_object_mut()?.get_mut("permissions")?, ended)?;
            return Some(false);
        }
        Some(end(row, ended)? && row.as_array().is_some_and(Vec::is_empty))
    };
    let mut gone = BTreeSet::new();
    for (key, row) in now.iter_mut() {
        if over(row).ok_or_else(form)? {
            gone.insert(key.clone());
        }
    }
    now.retain(|key, _| !gone.contains(key));
    for row in before.values_mut() {
        if let Value::Object(former) = row {
            let former = former.get_mut("value").ok_or_else(form)?;
            if over(former).ok_or_else(form)? {
                *row = Value::Null;
            }
        }
    }
    if !ended.is_empty() {
        // Neither there before A nor there now: no change.
        before.retain(|key, row| *row != Value::Null || now.contains_key(key));
    }
    Ok([now, before])
}

/// Permissions, roles and members of roles under the new IDs. `ended` has the names of the
/// triggers that stay in the archive.
pub(super) fn authority(
    world: &Parts<'_>,
    names: &Names<'_>,
    ended: &BTreeSet<String>,
) -> Result<Authority, Refusal> {
    let permissions = left(world, PERMISSIONS, ended)?;
    let roles = left(world, ROLES, ended)?;
    Ok(Authority {
        permissions: read(&permissions, PERMISSIONS, |account, rows| {
            let grants = match rows {
                Some(rows) => Some(names.grants(rows)?),
                None => None,
            };
            Some((names.account(account)?, grants))
        })?,
        // The name of a role stays, also if it contains an old address.
        roles: read(&roles, ROLES, |id, role| {
            let grants = match role {
                Some(Value::Object(role)) => {
                    let (2, Some(Value::String(own))) = (role.len(), role.get("id")) else {
                        return None;
                    };
                    if own != id {
                        return None;
                    }
                    Some(names.grants(role.get("permissions")?)?)
                }
                Some(_) => return None,
                None => None,
            };
            Some((id.to_owned(), grants))
        })?,
        members: table(world, MEMBERS, |key, member| {
            let (account, role) = key.split_once('|')?;
            if member.is_some_and(|value| !matches!(value, Value::Null)) {
                return None;
            }
            let key = (names.account(account)?, role.to_owned());
            Some((key, member.map(|_| ())))
        })?,
        domains: table(world, DOMAINS, |id, domain| {
            let owner = match domain {
                Some(domain) => Some(names.account(domain.get("owned_by")?.as_str()?)?),
                None => None,
            };
            Some((id.to_owned(), owner))
        })?,
        citizens: table(world, CITIZENS, |account, citizen| {
            let citizen = match citizen {
                Some(citizen) => Some(names.citizen(account, citizen)?),
                None => None,
            };
            Some((names.account(account)?, citizen))
        })?,
    })
}

/// Who paid for each load of offline money, and who gets its charge. The accounts may be gone.
pub(super) fn loads(ledger: &Wallet, names: &Names<'_>) -> Result<Loads, Refusal> {
    let form = || Refusal::form(OFFLINE);
    let new = |old: &AccountController| {
        let old = literal(old).ok_or_else(form)?;
        names.of(&old).ok_or_else(form)
    };
    let mut loads = Loads::new();
    for (key, row) in ledger {
        if key.components().0 != LOAD {
            continue;
        }
        let limits = norito::canonical_decode_limits(row.len());
        let load: OriginalIssuance =
            norito::decode_canonical_with_limits(row, limits).map_err(|_| form())?;
        let charge = load.command.charge.as_ref();
        let beneficiary = charge.map(|charge| new(&charge.beneficiary)).transpose()?;
        loads.insert(*key, (new(&load.payer)?, beneficiary));
    }
    Ok(loads)
}

/// The supply and the balances after A.
pub(super) fn supply(world: &Parts<'_>) -> Result<Supply, Refusal> {
    let quantity = |value: &Value| json::from_value::<Quantity>(value.clone()).ok();
    let mut supply = Supply::default();
    let [definitions, _] = images(world, "asset_definitions")?;
    for (id, definition) in definitions {
        let registered = definition
            .get("total_quantity")
            .and_then(quantity)
            .ok_or(Refusal::form("asset_definitions"))?;
        supply.registered.insert(id, registered);
    }
    let [balances, _] = images(world, "assets")?;
    for (key, balance) in &balances {
        let (Some((definition, _)), Some(balance)) = (key.split_once('#'), quantity(balance))
        else {
            return Err(Refusal::form("assets"));
        };
        supply.hold(definition, &balance)?;
    }
    Ok(supply)
}
