//! Compare accounts, controllers, balances, definitions, aliases and the history of account IDs
//! of a converted State with its source.
//!
//! The conversion moves every table through one address map. This check does not reuse its
//! tables. It decodes each old account literal again, derives the new ID from the old
//! controller, rebuilds the expected rows and compares them with the finished target text, for
//! the current rows and for the undo rows. So no balance, holder, owner or alias can be lost,
//! added, merged or moved.
//!
//! Only a protocol account takes its new ID from the address map. It has no controller, so its
//! ID follows from the chain's own records and not from the old key. A usage policy can name such
//! an account that nobody registered. Its ID comes from the list of the second reader then.
//!
//! A recovery or a change of signers gives an account another ID. The old release then moves the
//! rows and keeps the former ID in the history of the alias. The former ID is no account any
//! more, but both releases know its controller. So a controller row belongs to every account
//! and to every former ID in that history, and to nothing else.

use super::{
    TAIRA_DISCRIMINANT,
    asset_state::Addresses,
    inventory::network_accounts,
    reconstruct::{Parts, parts},
};
use iroha_adoption_import::{decode_retired_literal, rekey_controller_id, retired_controller};
use iroha_data_model::account::{
    AccountClass, AccountController, AccountId, address::ChainDiscriminantGuard,
};
use norito::json::{self, Map, Value};
use std::collections::BTreeMap;

type Checked<T> = Result<T, u32>;

/// Rows that the check compared, for the operator.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Compared {
    pub(super) accounts: usize,
    pub(super) protocol_accounts: usize,
    /// Accounts with a multisig controller. A former ID is no account.
    pub(super) multisig_accounts: usize,
    /// Rows of the history of account IDs, one for each alias.
    pub(super) histories: usize,
    pub(super) balances: usize,
    pub(super) definitions: usize,
    pub(super) aliases: usize,
}

/// The new ID of one old literal, and its controller unless it is a protocol account.
fn renamed(old: &str, addresses: &Addresses) -> Checked<(String, Option<AccountController>)> {
    let retired = decode_retired_literal(old, TAIRA_DISCRIMINANT).map_err(|_| 1741u32)?;
    let mapped = addresses.get(old).ok_or(1741u32)?;
    let id = AccountId::parse_encoded(mapped).map_err(|_| 1741u32)?;
    if id.class() == AccountClass::Protocol {
        return Ok((mapped.clone(), None));
    }
    let controller = retired_controller(&retired).map_err(|_| 1741u32)?;
    let own = AccountId::from_id_bytes(rekey_controller_id(&retired).map_err(|_| 1741u32)?);
    if own != id || own.to_string() != *mapped || !own.is_bound_to(&controller) {
        return Err(1741);
    }
    Ok((mapped.clone(), Some(controller)))
}

/// Rename the accounts of the usage policy that the owner of a definition can put into its
/// metadata. Both releases read this one policy at every movement of the asset, with accounts as
/// the names of its bindings. All other metadata is free text and stays.
///
/// The policy can name an account that nobody registered. `None` from `bound` says that a name is
/// no account. Then no release can read the policy, and it stays as it is.
fn usage_policy(fields: &mut Map, bound: impl Fn(&str) -> Option<String>) -> Checked<()> {
    let policy = match fields.get_mut("metadata") {
        Some(Value::Object(metadata)) => metadata.get_mut("iroha:asset_issuer_usage_policy_v1"),
        _ => None,
    };
    let Some(Value::Object(policy)) = policy else {
        return Ok(());
    };
    let Some(Value::Object(bindings)) = policy.get_mut("subject_bindings") else {
        return Ok(());
    };
    let names: Option<Vec<_>> = bindings.keys().map(|old| bound(old)).collect();
    let Some(names) = names else { return Ok(()) };
    let renamed: Map = names.into_iter().zip(bindings.values().cloned()).collect();
    if renamed.len() != bindings.len() {
        // Two old accounts would become one.
        return Err(1742);
    }
    *bindings = renamed;
    Ok(())
}

/// One storage image of a table, `blocks` or `revert`.
fn image(world: &Parts<'_>, name: &str, image: &str) -> Checked<Map> {
    let table = parts(world.get(name).ok_or(1740u32)?).map_err(|_| 1740u32)?;
    if table.len() != 2 {
        return Err(1740);
    }
    let rows: Value = json::from_str(table.get(image).ok_or(1740u32)?).map_err(|_| 1740u32)?;
    match rows {
        Value::Object(rows) => Ok(rows),
        _ => Err(1740),
    }
}

/// Apply `change` to a row. An undo row wraps its value, or is null for an absent row.
fn row(kind: &str, value: &Value, change: impl Fn(&Value) -> Checked<Value>) -> Checked<Value> {
    if kind == "blocks" {
        return change(value);
    }
    match value {
        Value::Null => Ok(Value::Null),
        Value::Object(wrapper) if wrapper.len() == 1 => {
            let inner = change(wrapper.get("value").ok_or(1740u32)?)?;
            Ok(Value::Object(Map::from([("value".to_owned(), inner)])))
        }
        _ => Err(1740),
    }
}

/// Require that `target` holds exactly the rows of `source` under their new names.
fn compare(
    source: &Map,
    target: &Map,
    kind: &str,
    code: u32,
    name: impl Fn(&str) -> Checked<String>,
    change: impl Fn(&Value) -> Checked<Value>,
) -> Checked<usize> {
    let mut expected = Map::new();
    for (key, value) in source {
        if expected
            .insert(name(key)?, row(kind, value, &change)?)
            .is_some()
        {
            // Two old accounts would become one.
            return Err(1742);
        }
    }
    if &expected != target {
        return Err(code);
    }
    Ok(expected.len())
}

/// The rows of a source table after A, or as they were before A.
fn rows(source: &Parts<'_>, name: &str, before: bool) -> Checked<Map> {
    let mut rows = image(source, name, "blocks")?;
    if before {
        for (key, undo) in image(source, name, "revert")? {
            match undo {
                Value::Null => rows.remove(&key),
                Value::Object(mut wrapper) if wrapper.len() == 1 => {
                    rows.insert(key, wrapper.remove("value").ok_or(1740u32)?)
                }
                _ => return Err(1740),
            };
        }
    }
    Ok(rows)
}

/// The former IDs that a history row of the source names.
fn former(record: &Value) -> Checked<Vec<&str>> {
    let Some(Value::Array(ids)) = record.get("previous_account_ids") else {
        return Err(1740);
    };
    ids.iter()
        .map(|id| id.as_str().ok_or(1740u32))
        .collect::<Checked<_>>()
}

/// The controller that every new ID must have, from the old literals alone.
fn controllers(
    source: &Parts<'_>,
    addresses: &Addresses,
    before: bool,
) -> Checked<BTreeMap<String, AccountController>> {
    let mut expected = BTreeMap::new();
    let mut add = |old: &str| -> Checked<()> {
        if let (id, Some(controller)) = renamed(old, addresses)? {
            expected.insert(id, controller);
        }
        Ok(())
    };
    for old in rows(source, "accounts", before)?.keys() {
        add(old)?;
    }
    for record in rows(source, "account_rekey_records", before)?.values() {
        for old in former(record)? {
            add(old)?;
        }
    }
    Ok(expected)
}

/// Require exactly the expected controllers in both images. An ID never changes its controller,
/// so an undo row exists only for an ID that A added or removed.
fn verify_controllers(
    source: &Parts<'_>,
    target: &Parts<'_>,
    addresses: &Addresses,
) -> Checked<()> {
    let now = controllers(source, addresses, false)?;
    let before = controllers(source, addresses, true)?;
    let text = |controller: &AccountController| json::to_value(controller).map_err(|_| 1744u32);
    let mut current = Map::new();
    let mut undo = Map::new();
    for (id, controller) in &now {
        current.insert(id.clone(), text(controller)?);
        if !before.contains_key(id) {
            undo.insert(id.clone(), Value::Null);
        }
    }
    for (id, controller) in &before {
        if !now.contains_key(id) {
            let prior = Map::from([("value".to_owned(), text(controller)?)]);
            undo.insert(id.clone(), Value::Object(prior));
        }
    }
    let found = |kind| image(target, "account_controllers", kind);
    if found("blocks")? != current || found("revert")? != undo {
        return Err(1744);
    }
    Ok(())
}

/// Compare accounts, controllers, balances, definitions, aliases and the history of account IDs
/// in both images.
///
/// # Errors
///
/// 1740: a table has another form. 1741: an account ID does not follow from its old literal.
/// 1742: two rows get one name. 1743 to 1748: accounts, controllers, balances, definitions,
/// aliases or the history of account IDs differ.
pub(super) fn verify(
    source: &Parts<'_>,
    target: &Parts<'_>,
    addresses: &Addresses,
) -> Checked<Compared> {
    // Account IDs are printed and read below. Their text depends on the network of the thread.
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let same = |value: &Value| Ok(value.clone());
    let new_id = |old: &str| renamed(old, addresses).map(|(id, _)| id);
    let holder = |value: &Value| match value {
        Value::String(old) => new_id(old).map(Value::String),
        _ => Err(1740),
    };
    let fixed = network_accounts::fixed().ok_or(1741u32)?;
    let bound = |old: &str| {
        if addresses.contains_key(old) {
            return new_id(old).ok();
        }
        if let Some(id) = fixed.get(old) {
            return Some(id.clone());
        }
        let retired = decode_retired_literal(old, TAIRA_DISCRIMINANT).ok()?;
        let id = AccountId::from_id_bytes(rekey_controller_id(&retired).ok()?);
        Some(id.to_string())
    };
    let mut found = Compared::default();
    for kind in ["blocks", "revert"] {
        let read = |world, name| image(world, name, kind);
        let accounts = read(source, "accounts")?;
        let count = compare(
            &accounts,
            &read(target, "accounts")?,
            kind,
            1743,
            new_id,
            same,
        )?;
        let mut protocol = 0;
        let mut multisig = 0;
        for old in accounts.keys() {
            match renamed(old, addresses)?.1 {
                None => protocol += 1,
                Some(controller) => {
                    multisig += usize::from(controller.multisig_policy().is_some());
                }
            }
        }
        let balances = compare(
            &read(source, "assets")?,
            &read(target, "assets")?,
            kind,
            1745,
            |key| {
                let (definition, tail) = key.split_once('#').ok_or(1740u32)?;
                let (old, scope) = match tail.split_once('#') {
                    Some((old, scope)) => (old, format!("#{scope}")),
                    None => (tail, String::new()),
                };
                Ok(format!("{definition}#{}{scope}", new_id(old)?))
            },
            same,
        )?;
        // The registered supply is a field of the definition, so it stays equal as well.
        let definitions = compare(
            &read(source, "asset_definitions")?,
            &read(target, "asset_definitions")?,
            kind,
            1746,
            |key| Ok(key.to_owned()),
            |definition| {
                let Value::Object(mut fields) = definition.clone() else {
                    return Err(1740);
                };
                let owner = fields.get_mut("owned_by").ok_or(1740u32)?;
                *owner = holder(owner)?;
                usage_policy(&mut fields, &bound)?;
                Ok(Value::Object(fields))
            },
        )?;
        let aliases = compare(
            &read(source, "account_aliases")?,
            &read(target, "account_aliases")?,
            kind,
            1747,
            |key| Ok(key.to_owned()),
            holder,
        )?;
        // This release derives the signers of the history from its IDs, so two fields end here.
        // `identities::convert` compares them with the IDs before it drops them.
        let histories = compare(
            &read(source, "account_rekey_records")?,
            &read(target, "account_rekey_records")?,
            kind,
            1748,
            |key| Ok(key.to_owned()),
            |record| {
                let previous = former(record)?
                    .into_iter()
                    .map(|old| new_id(old).map(Value::String))
                    .collect::<Checked<_>>()?;
                let Value::Object(mut fields) = record.clone() else {
                    return Err(1740);
                };
                let active = fields.get_mut("active_account_id").ok_or(1740u32)?;
                *active = holder(active)?;
                fields.insert("previous_account_ids".to_owned(), Value::Array(previous));
                for signer in ["active_signatory", "previous_signatories"] {
                    fields.remove(signer).ok_or(1740u32)?;
                }
                Ok(Value::Object(fields))
            },
        )?;
        if kind == "blocks" {
            found = Compared {
                accounts: count,
                protocol_accounts: protocol,
                multisig_accounts: multisig,
                histories,
                balances,
                definitions,
                aliases,
            };
        }
    }
    verify_controllers(source, target, addresses)?;
    Ok(found)
}

#[cfg(test)]
#[path = "ledger/tests.rs"]
mod tests;
