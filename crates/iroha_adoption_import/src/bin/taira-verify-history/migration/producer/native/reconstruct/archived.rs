//! Every row of the old State that does not go on into the new one, from all modules.
//!
//! The State for the cut, `convert-state` and the page of operation 2 take their list from
//! [`collect`] and from nowhere else. A module that leaves a row in the archive has one function
//! of the form [`Module`] and one line in [`MODULES`]. It reads the old rows only, and it prints
//! nothing itself. So a list on the page and a list of the converter cannot differ.
//!
//! `inventory` finds the same rows without any of these functions, and the conversion refuses a
//! difference. That finds a module that has no line here.

use super::*;
use crate::migration::producer::native::{
    asset_state, contracts::carry, multisig_archive, open_rows, owners, parliament, stakes,
};
use open_rows::Archived;

/// The old State after `stakes::settle` and before every other step of the conversion.
pub(in crate::migration::producer::native) struct Old<'a> {
    /// The parts of the State beside its World.
    pub(in crate::migration::producer::native) state: &'a Parts<'a>,
    pub(in crate::migration::producer::native) world: &'a Parts<'a>,
    /// The new text of every account of this State, by its old text.
    pub(in crate::migration::producer::native) addresses: &'a BTreeMap<String, String>,
    /// The height of A.
    pub(in crate::migration::producer::native) height: u64,
    /// What the settlement of the stakes took out of the tables.
    pub(in crate::migration::producer::native) settled: &'a stakes::Settlement,
}

/// The archived rows of one module.
///
/// An error has one line for each cause, in words for the operators: the code first, then the
/// table and the row.
type Module = fn(&Old<'_>) -> Result<Vec<Archived>, Vec<String>>;

/// Every module that can leave a row in the archive.
const MODULES: [Module; 7] = [
    open,
    ended,
    asset_state::archived,
    triggers,
    programs,
    multisig_archive::archived,
    parliament::archived,
];

/// The rows of all modules, in no fixed order.
///
/// # Errors
///
/// The causes of all modules together. A State with one of them cannot be converted.
pub(in crate::migration::producer::native) fn collect(
    old: &Old<'_>,
) -> Result<Vec<Archived>, Vec<String>> {
    joined(old, &MODULES)
}

fn joined(old: &Old<'_>, modules: &[Module]) -> Result<Vec<Archived>, Vec<String>> {
    let _network = super::super::ChainDiscriminantGuard::enter(super::super::TAIRA_DISCRIMINANT);
    let (mut rows, mut refused) = (Vec::new(), Vec::new());
    for module in modules {
        match module(old) {
            Ok(found) => rows.extend(found),
            Err(causes) => refused.extend(causes),
        }
    }
    if refused.is_empty() {
        Ok(rows)
    } else {
        Err(refused)
    }
}

/// The open tables. Their converter reads `domains` with its new owners, and every other table
/// as the old State has it.
fn open(old: &Old<'_>) -> Result<Vec<Archived>, Vec<String>> {
    const DOMAINS: &str = "domains";
    let code = |code: u32| vec![code.to_string()];
    let mut world = old.world.clone();
    let domains = world.get(DOMAINS).ok_or_else(|| code(47))?;
    let domains = owners::convert(DOMAINS, domains, old.addresses).map_err(code)?;
    world.insert(DOMAINS, Cow::Owned(domains));
    let open = open_rows::convert(&world, old.addresses).map_err(code)?;
    if open.refused.is_empty() {
        Ok(open.archived)
    } else {
        Err(open.refused.iter().map(ToString::to_string).collect())
    }
}

/// What ended with the registration of a removed validator: its host advert, and a committee that
/// was chosen with it and never took office. The new State keeps the row of such a committee.
fn ended(old: &Old<'_>) -> Result<Vec<Archived>, Vec<String>> {
    Ok(old.settled.archived().to_vec())
}

/// The two tables with permissions.
const GRANTS: [&str; 2] = ["account_permissions", "roles"];

fn table<'a>(old: &'a Old<'_>, name: &str) -> Checked<&'a str> {
    old.world.get(name).map(AsRef::as_ref).ok_or(1103)
}

/// The names that no trigger has any more. The new State has none of these triggers, and the
/// list has at least one row of each.
///
/// If only the former row of a trigger stays behind, a present trigger can still have the name.
fn gone(old: &Old<'_>, left: &[Archived]) -> Checked<BTreeSet<String>> {
    let id = |row: &Archived| row.key.split_once('/').map(|(_, id)| id.to_owned());
    let behind: Option<BTreeSet<String>> = left.iter().filter(|row| !row.undo).map(id).collect();
    let mut gone = behind.ok_or(1103u32)?;
    let stores = parts(table(old, "triggers")?)?;
    let index = value(stores.get("ids").ok_or(1103u32)?)?;
    let present = blocks(&index)?;
    for row in left.iter().filter(|row| row.undo) {
        let id = id(row).ok_or(1103u32)?;
        if !present.contains_key(&id) {
            gone.insert(id);
        }
    }
    Ok(gone)
}

/// The two tables with permissions, without those on triggers that stay in the archive. Empty if
/// there is no such trigger.
///
/// # Errors
///
/// The causes of `triggers::archived`, or the code of a damaged table.
pub(super) fn permissions(old: &Old<'_>) -> Result<BTreeMap<&'static str, String>, Vec<String>> {
    let left = super::super::triggers::archived(old)?;
    let read = || -> Checked<_> {
        let gone = gone(old, &left)?;
        let mut tables = BTreeMap::new();
        for name in GRANTS.into_iter().filter(|_| !gone.is_empty()) {
            let (text, _) = owners::without_triggers(name, table(old, name)?, &gone)?;
            tables.insert(name, text);
        }
        Ok(tables)
    };
    read().map_err(|code| vec![code.to_string()])
}

/// The triggers, each with the permissions that end with it.
fn triggers(old: &Old<'_>) -> Result<Vec<Archived>, Vec<String>> {
    let mut left = super::super::triggers::archived(old)?;
    let ended = || -> Checked<_> {
        let gone = gone(old, &left)?;
        let mut ended = owners::Ended::new();
        for name in GRANTS.into_iter().filter(|_| !gone.is_empty()) {
            let (_, found) = owners::without_triggers(name, table(old, name)?, &gone)?;
            for (trigger, permissions) in found {
                ended.entry(trigger).or_default().extend(permissions);
            }
        }
        Ok(ended)
    };
    let mut ended = ended().map_err(|code| vec![code.to_string()])?;
    for row in &mut left {
        // The present row comes first. A former row of the same name does not repeat them.
        let id = row.key.split_once('/').map_or("", |(_, id)| id);
        if let Some(permissions) = ended.remove(id) {
            let words: Vec<_> = permissions.into_iter().collect();
            row.detail = format!("ended_permissions={}", words.join(", "));
        }
    }
    Ok(left)
}

/// The programs without a manifest. No address can use one, and only the holder of one
/// permission could remove it.
fn programs(old: &Old<'_>) -> Result<Vec<Archived>, Vec<String>> {
    const CODES: &str = "contract_code";
    let code = |code: u32| vec![code.to_string()];
    let left = carry::without_manifest(
        table(old, CODES).map_err(code)?,
        table(old, "contract_manifests").map_err(code)?,
    )
    .map_err(|refusal| vec![refusal.to_string()])?;
    let rows = left.into_iter().map(|program| Archived {
        table: CODES,
        sha256: Archived::digest(&program.row),
        key: program.key,
        // The old State does not say who stored it.
        owner: String::new(),
        why: "a program without a manifest: no address can use it",
        signed: false,
        undo: program.undo,
        kept: false,
        detail: String::new(),
    });
    Ok(rows.collect())
}

#[cfg(test)]
#[path = "archived/tests.rs"]
mod tests;
