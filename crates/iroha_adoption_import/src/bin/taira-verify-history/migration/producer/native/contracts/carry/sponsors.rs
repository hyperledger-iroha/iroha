//! Fee sponsor rules that a supplied image leaves without effect.
//!
//! A sponsor approves a contract by its address and exact program hash. The rows are carried
//! unchanged, because only the sponsor can approve another program. Its rule therefore stops
//! matching once an image takes the place of that program.
use super::{Outcome, Outcomes, Refusable};
use iroha_crypto::Hash;
use iroha_data_model::smart_contract::{ContractAddress, ContractArtifactId};
use norito::json::{self, Value};
use std::collections::BTreeSet;

/// A rule that no longer matches calls of its contract.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::migration) struct StoppedSponsorship {
    /// Address that runs a supplied image.
    pub(in crate::migration) address: String,
    /// Account that pays the fees, in the form of the table that was read.
    pub(in crate::migration) sponsor: String,
    /// Name of the sponsor's program.
    pub(in crate::migration) program: String,
    /// Revision that is active, staged or scheduled.
    pub(in crate::migration) revision: u64,
    /// `allow` or `deny`. A denial also ends with the program that it names.
    pub(in crate::migration) effect: String,
}

fn at<'a>(value: &'a Value, path: &[&str]) -> Result<&'a Value, u32> {
    path.iter().try_fold(value, |value, name| {
        value.as_object().and_then(|row| row.get(*name)).ok_or(1645)
    })
}

fn text(value: &Value, path: &[&str]) -> Result<String, u32> {
    Ok(at(value, path)?.as_str().ok_or(1645u32)?.to_owned())
}

fn rows(raw: &str) -> Result<Vec<Value>, u32> {
    let table: Value = json::from_str(raw).map_err(|_| 1645u32)?;
    let rows = at(&table, &["blocks"])?.as_object().ok_or(1645u32)?;
    Ok(rows.values().cloned().collect())
}

/// Revisions that decide about calls now or can do so without another approval.
fn effective(programs: &str) -> Result<BTreeSet<(String, String, u64)>, u32> {
    let mut found = BTreeSet::new();
    for row in rows(programs)? {
        let owner = (
            text(&row, &["id", "sponsor"])?,
            text(&row, &["id", "name"])?,
        );
        let scheduled = match at(&row, &["scheduled_activation"]) {
            Ok(Value::Null) | Err(_) => None,
            Ok(activation) => Some(at(activation, &["revision"])?),
        };
        let direct = ["active_revision", "staged_revision"].map(|name| at(&row, &[name]).ok());
        for revision in direct.into_iter().chain([scheduled]).flatten() {
            if !matches!(revision, Value::Null) {
                let revision = revision.as_u64().ok_or(1645u32)?;
                found.insert((owner.0.clone(), owner.1.clone(), revision));
            }
        }
    }
    Ok(found)
}

/// List the sponsor rules that name a program which a supplied image replaces.
///
/// `programs` is `fee_sponsor_programs` and `revisions` is `fee_sponsor_program_revisions`,
/// both from the source or both from the successor. An unknown kind of rule is refused,
/// because it could name a program in a way that nobody has reviewed.
pub(in crate::migration) fn stopped_sponsorships(
    programs: &str,
    revisions: &str,
    outcomes: &Outcomes,
) -> Refusable<Vec<StoppedSponsorship>> {
    let mut missing = effective(programs)?;
    let effective = missing.clone();
    let mut stopped = BTreeSet::new();
    for row in rows(revisions)? {
        let key = (
            text(&row, &["program_id", "sponsor"])?,
            text(&row, &["program_id", "name"])?,
            at(&row, &["revision"])?.as_u64().ok_or(1645u32)?,
        );
        if !effective.contains(&key) {
            continue;
        }
        missing.remove(&key);
        for rule in at(&row, &["rules"])?.as_array().ok_or(1645u32)? {
            let effect = text(rule, &["effect", "effect"])?;
            for selector in at(rule, &["selectors"])?.as_array().ok_or(1645u32)? {
                match text(selector, &["kind"])?.as_str() {
                    "contract_call" | "enrolled_multisig_contract_call" => {}
                    // The last two name a program inside a transaction, never a stored one.
                    "native_instruction" | "multisig" | "ivm" | "ivm_proved" => continue,
                    _ => return Err(1646u32.into()),
                }
                let named = at(selector, &["value", "contract_address"])?.clone();
                let address: ContractAddress = json::from_value(named).map_err(|_| 1645u32)?;
                let hash = at(selector, &["value", "code_hash"])?.clone();
                let hash: Hash = json::from_value(hash).map_err(|_| 1645u32)?;
                let id = ContractArtifactId::for_address(&address, hash).map_err(|_| 1645u32)?;
                if matches!(outcomes.get(&id), Some(Outcome::AuthorSupplied(_))) {
                    stopped.insert(StoppedSponsorship {
                        address: address.to_string(),
                        sponsor: key.0.clone(),
                        program: key.1.clone(),
                        revision: key.2,
                        effect: effect.clone(),
                    });
                }
            }
        }
    }
    // A program that refers to an absent revision would hide its rules.
    if !missing.is_empty() {
        return Err(1645u32.into());
    }
    Ok(stopped.into_iter().collect())
}
