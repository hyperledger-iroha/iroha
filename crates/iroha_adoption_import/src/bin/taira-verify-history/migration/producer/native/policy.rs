//! Read historical policy cells from an authenticated donor. Retain the original
//! version and both cuts. Ordinary conversion changes only exact release-defined
//! labels and accounts. Custody review can separately recover the staking terms
//! authenticated by genesis. Core must still restore the complete candidate.

use super::TAIRA_DISCRIMINANT;
use iroha_data_model::account::address::ChainDiscriminantGuard;
use norito::json;
use std::{collections::BTreeMap, ops::Range};

#[path = "policy/nexus.rs"]
mod nexus;
#[path = "policy/parameters.rs"]
mod parameters;
#[path = "policy/staking.rs"]
mod staking;
pub(super) use staking::recover as recover_staking;

type Checked<T> = Result<T, u32>;
type Addresses = BTreeMap<String, String>;
type Fields<'a> = BTreeMap<&'a str, Range<usize>>;
const LIMIT: usize = 8 << 20;

fn write<T: json::JsonSerialize>(value: &T) -> Checked<String> {
    json::to_json_bounded(value, LIMIT).map_err(|_| 1000)
}

// Keep original slices for every untouched field. In particular, a parameter
// payload is opaque unless its exact typed owner is handled below.
fn fields(raw: &str) -> Checked<Fields<'_>> {
    let mut p = json::Parser::new(raw);
    let mut map = json::MapVisitor::new(&mut p).map_err(|_| 1001u32)?;
    if map.total_entries() > 4096 {
        return Err(1002);
    }
    let mut out = Fields::new();
    while let Some(key) = map.next_key().map_err(|_| 1003u32)? {
        let json::KeyRef::Borrowed(name) = key else {
            return Err(1004);
        };
        let span = map
            .parse_value_with_parser(|p| {
                p.skip_ws();
                let start = p.position();
                p.skip_value_lexical()?;
                Ok(start..p.position())
            })
            .map_err(|_| 1005u32)?;
        if out.insert(name, span).is_some() {
            return Err(1006);
        }
    }
    map.finish().map_err(|_| 1007u32)?;
    if p.position() != raw.len() {
        return Err(1008);
    }
    Ok(out)
}

fn member<'a>(raw: &'a str, fields: &Fields<'_>, name: &str) -> Checked<&'a str> {
    Ok(&raw[fields.get(name).ok_or(1009u32)?.clone()])
}

fn replace(raw: &str, mut edits: Vec<(Range<usize>, String)>) -> Checked<String> {
    edits.sort_unstable_by_key(|edit| edit.0.start);
    let size = edits
        .iter()
        .try_fold(raw.len(), |n, (span, value)| {
            n.checked_sub(span.len())
                .and_then(|n| n.checked_add(value.len()))
        })
        .filter(|n| *n <= LIMIT)
        .ok_or(1010u32)?;
    let mut result = String::new();
    result.try_reserve_exact(size).map_err(|_| 1011u32)?;
    let mut start = 0;
    for (range, value) in edits {
        result.push_str(raw.get(start..range.start).ok_or(1012u32)?);
        result.push_str(&value);
        start = range.end;
    }
    result.push_str(raw.get(start..).ok_or(1012u32)?);
    Ok(result)
}

fn cell(raw: &str, project: impl Fn(&str) -> Checked<String>) -> Checked<String> {
    let root = fields(raw)?;
    let current = member(raw, &root, "blocks")?;
    let previous = member(raw, &root, "revert")?;
    if raw != format!(r#"{{"revert":{previous},"blocks":{current}}}"#) {
        return Err(1013);
    }
    let current = project(current)?;
    let previous = if previous == "null" {
        "null".to_owned()
    } else {
        let undo = fields(previous)?;
        let source = member(previous, &undo, "value")?;
        if previous != format!(r#"{{"value":{source}}}"#) {
            return Err(1014);
        }
        format!(r#"{{"value":{}}}"#, project(source)?)
    };
    let result = format!(r#"{{"revert":{previous},"blocks":{current}}}"#);
    if result.len() > LIMIT {
        return Err(1015);
    }
    Ok(result)
}

/// Convert one current/explicit-undo policy cell under the same authenticated
/// account mapping as the monetary and identity stores. Errors are non-identifying.
pub(super) fn convert(name: &str, raw: &str, addresses: &Addresses) -> Checked<String> {
    if raw.is_empty() || raw.len() > LIMIT {
        return Err(1016);
    }
    json::Parser::new(raw)
        .preflight_document()
        .map_err(|_| 1017u32)?;
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    match name {
        "nexus_runtime" => cell(raw, nexus::project),
        "parameters" => cell(raw, |source| parameters::project(source, addresses)),
        _ => Err(1018),
    }
}

/// Exercise the original staking rule on both versions of an already
/// converted parameter cell. The input is retained and no policy is published.
pub(super) fn review_staking(
    raw: &str,
    escrow: &super::AssetId,
    original: &staking::Original,
) -> Checked<String> {
    if raw.is_empty() || raw.len() > LIMIT {
        return Err(1302);
    }
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    cell(raw, |source| {
        parameters::review_staking(source, escrow, original)
    })
}

/// Commissioning cannot infer the original monetary rule from a cold read.
/// Check the two full parameter cells against genesis independently of the
/// recovery path. An explicit undo image must pass the same check.
pub(super) fn verify_staking_transition(
    source: &str,
    target: &str,
    original: &staking::Original,
) -> Checked<()> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    for (raw, native) in [(source, false), (target, true)] {
        if raw.is_empty() || raw.len() > LIMIT {
            return Err(1302);
        }
        let checked = cell(raw, |text| {
            parameters::verify_staking_image(text, original, native)?;
            Ok(text.to_owned())
        })?;
        if checked != raw {
            return Err(1319);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "policy/tests.rs"]
mod tests;
