//! What the operators read about the table: the rows that stay in the archive or go on without a
//! use, and the rows that stop the conversion.
use super::{Addresses, Checked, convert_rows};
use crate::migration::producer::native::{
    open_rows::{Archived, Refusal},
    reconstruct::{Parts, archived::Old},
    state_rows::contract,
};
use iroha_crypto::Hash;
use iroha_model_base::state_path::StatePath;
use norito::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

const TABLE: &str = "smart_contract_state";
/// A table of the World by image, as far as this module reads it.
type Rows = BTreeMap<String, BTreeMap<String, json::Value>>;

/// What the conversion of the table reads from other tables of the original World.
#[derive(Debug, Default)]
pub(in crate::migration::producer::native) struct Sources {
    /// The accounts that pinned something, in their old text. The digest of one is the key of its
    /// counter, also after the account is gone.
    pub(super) pinned: BTreeSet<String>,
}

impl Sources {
    /// Read the original World. A converted one has other names in it.
    ///
    /// # Errors
    ///
    /// 1621: the table of the pins is absent or cannot be read.
    pub(in crate::migration::producer::native) fn read(world: &Parts<'_>) -> Checked<Self> {
        let raw = world.get("pin_manifests").ok_or(1621u32)?;
        let rows: Rows = json::from_str(raw).map_err(|_| 1621u32)?;
        // An undo row is `null` or holds its value one step deeper.
        let pinned = rows
            .values()
            .flat_map(BTreeMap::values)
            .filter_map(|row| {
                row.get("value")
                    .unwrap_or(row)
                    .get("submitted_by")?
                    .as_str()
            })
            .map(ToOwned::to_owned)
            .collect();
        Ok(Self { pinned })
    }
}

/// Why the table cannot be converted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Failed {
    /// The whole table, or a table beside it.
    Table(u32),
    /// Rows by their original path, sorted.
    Rows(Vec<(StatePath, u32)>),
}

impl From<u32> for Failed {
    fn from(code: u32) -> Self {
        Self::Table(code)
    }
}

impl Failed {
    /// The first cause, for a caller that has room for one number.
    pub(super) fn code(&self) -> u32 {
        match self {
            Self::Table(code) => *code,
            Self::Rows(rows) => rows.first().map_or(1129, |(_, code)| *code),
        }
    }

    fn lines(&self) -> Vec<String> {
        // One cause is often in many rows. An operator needs the first ones and the number.
        const SHOWN: usize = 50;
        let rows = match self {
            Self::Table(code) => return vec![format!("{code} in {TABLE}: {}", Cause(*code))],
            Self::Rows(rows) => rows,
        };
        let mut lines: Vec<String> = rows
            .iter()
            .take(SHOWN)
            .map(|(path, code)| {
                Refusal {
                    code: *code,
                    table: TABLE,
                    key: path.to_string(),
                    about: Cause(*code).to_string(),
                }
                .to_string()
            })
            .collect();
        if rows.len() > SHOWN {
            lines.push(format!(
                "{} more rows of {TABLE} stop the conversion",
                rows.len() - SHOWN
            ));
        }
        lines
    }
}

/// The meaning of a number in words.
struct Cause(u32);

impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            1093 | 1094 => "the table is not the exact text of the original release",
            1095 => "the row before the last block has another account than the row now",
            1097 | 1098 => "an account of the row has no new ID in the address table",
            1099 => "the path does not fit the content of the row",
            1103 => "the table of the contract accounts cannot be read",
            1127 => "the UID rule, the binding and the usage of a wallet do not fit together",
            1128 => "an account has two offices, or the institution that a row names is missing",
            1129 => "two rows get the same path",
            1600 | 1601 => "an account ID in the row does not belong to its key",
            1612 => "an original account is still in the converted row",
            1619 => "nobody decided about this kind of row, so the conversion needs a rule for it",
            1620 => {
                "no account could make a row of this kind when the conversion was written, so it \
                 needs a rule first"
            }
            1621 => {
                "the end of the path is the digest of an account that no table names, or the \
                 table of the pins cannot be read"
            }
            _ => "the row is not in the form of the original release",
        })
    }
}

/// Name the rows that stop the conversion, in words for the operators. Call this after a refusal
/// of `custody`, with the same arguments. The list is empty if the cause is in another place.
pub(in crate::migration::producer::native) fn blocked(
    raw: &str,
    addresses: &Addresses,
    sources: &Sources,
) -> Vec<String> {
    convert_rows(raw, addresses, sources)
        .err()
        .map(|failed| failed.lines())
        .unwrap_or_default()
}

/// The address and the owner of every contract, by the digest in the paths of its storage.
fn contracts(world: &Parts<'_>) -> Checked<BTreeMap<String, (String, String)>> {
    let raw = world.get("contract_subject_bindings").ok_or(1103u32)?;
    let rows: Rows = json::from_str(raw).map_err(|_| 1103u32)?;
    let mut found = BTreeMap::new();
    // The present row comes last and wins.
    for image in ["revert", "blocks"] {
        for (address, row) in rows.get(image).into_iter().flatten() {
            let row = row.get("value").unwrap_or(row);
            let owner = || row.get("lifecycle")?.get("owner")?.get("value")?.as_str();
            found.insert(
                hex::encode(Hash::new(address).as_ref()),
                (address.clone(), owner().unwrap_or_default().to_owned()),
            );
        }
    }
    Ok(found)
}

/// Every row of the table that does not go on, and every contract row that goes on without a rule.
///
/// Anybody can store a text or bytes of his choice in most contracts. If they hold an original
/// account, no rule can convert the row. It goes on byte for byte, no part of this release reads
/// it, and the next program of the contract finds it. The owner of the contract stands beside it.
///
/// # Errors
///
/// One line for each row that stops the conversion.
pub(in crate::migration::producer::native) fn archived(
    old: &Old<'_>,
) -> Result<Vec<Archived>, Vec<String>> {
    const UNREAD: &str = "no rule can convert this row of a contract, so it goes on unchanged";
    let lines = |failed: Failed| failed.lines();
    let table = |code: u32| Failed::Table(code).lines();
    let raw = old.world.get(TABLE).ok_or_else(|| table(1093))?;
    let sources = Sources::read(old.world).map_err(table)?;
    let contracts = contracts(old.world).map_err(table)?;
    let converted = convert_rows(raw, old.addresses, &sources).map_err(lines)?;
    let left = converted.left.into_iter().map(|row| {
        let kept = row.stay.is_none();
        let (owner, why, signed, detail) = match row.stay {
            Some(stay) => (stay.owner, stay.why, stay.signed, stay.detail),
            None => {
                let known = contract(&row.path).and_then(|digest| contracts.get(digest));
                let (address, owner) = known.cloned().unwrap_or_default();
                let address = if address.is_empty() {
                    "unknown"
                } else {
                    address.as_str()
                };
                // Whoever wrote the row, the owner of the contract signed nothing for it.
                (owner, UNREAD, false, format!("contract={address}"))
            }
        };
        Archived {
            table: TABLE,
            key: row.path.to_string(),
            owner,
            why,
            signed,
            undo: row.undo,
            sha256: row.sha256,
            kept,
            detail,
        }
    });
    Ok(left.collect())
}

#[cfg(test)]
#[path = "listing/tests.rs"]
mod tests;
