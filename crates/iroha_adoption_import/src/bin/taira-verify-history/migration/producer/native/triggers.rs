//! Rebind typed authority and event-selector identities. The executable,
//! event masks, metadata outside Core's grantee field and every rollback
//! wrapper must survive the native six-store decoder and writer unchanged.

use super::TAIRA_DISCRIMINANT;
use iroha_core::smartcontracts::isi::triggers::set::Set;
use iroha_data_model::{
    account::{AccountId, address::ChainDiscriminantGuard},
    events::{pipeline::PipelineEventFilterBox, time::TimeEventFilter},
};
use norito::json;
use std::{collections::BTreeMap, ops::Range};

type Checked<T> = Result<T, u32>;
type Fields = BTreeMap<String, Range<usize>>;
const LIMIT: usize = 64 << 20;
const ACTIONS: [&str; 4] = [
    "data_triggers",
    "pipeline_triggers",
    "time_triggers",
    "by_call_triggers",
];

// Keep absolute spans. A DOM round trip could change a signature's
// preimage, the ordering of an instruction or the spelling of a number.
pub(super) fn fields(source: &str, span: Range<usize>) -> Checked<Fields> {
    let raw = &source[span.clone()];
    let mut p = json::Parser::new(raw);
    let mut map = json::MapVisitor::new(&mut p).map_err(|_| 850u32)?;
    let mut result = Fields::new();
    while let Some(k) = map.next_key().map_err(|_| 851u32)? {
        let name = k.as_str().to_owned();
        let value = map
            .parse_value_with_parser(|parser| {
                parser.skip_ws();
                let start = parser.position();
                parser.skip_value_lexical()?;
                Ok(span.start + start..span.start + parser.position())
            })
            .map_err(|_| 852u32)?;
        if result.insert(name, value).is_some() {
            return Err(853);
        }
    }
    map.finish().map_err(|_| 854u32)?;
    p.skip_ws();
    if p.position() != raw.len() {
        return Err(855);
    }
    Ok(result)
}

pub(super) fn member(fields: &Fields, k: &str) -> Checked<Range<usize>> {
    fields.get(k).cloned().ok_or(856)
}

fn action(
    source: &str,
    store: &str,
    span: Range<usize>,
    addresses: &BTreeMap<String, String>,
    edits: &mut Vec<(Range<usize>, String)>,
) -> Checked<()> {
    let row = fields(source, span)?;
    if row.len() != 7 {
        return Err(857);
    }
    let authority = member(&row, "authority")?;
    let old = &source[authority.clone()];
    let literal: String = json::from_str(old).map_err(|_| 858u32)?;
    if json::to_json(&literal).map_err(|_| 859u32)? != old {
        return Err(859);
    }
    let mapped = addresses.get(&literal).ok_or(860u32)?;
    let account = AccountId::parse_encoded(mapped).map_err(|_| 861u32)?;
    if &account.to_string() != mapped {
        return Err(861);
    }
    let span = member(&row, "filter")?;
    let filter = &source[span.clone()];
    if let Some(replacement) = filters::action(store, filter, addresses)? {
        edits.push((span, replacement));
    }
    match store {
        "data_triggers" => {
            let meta = fields(source, member(&row, "metadata")?)?;
            if let Some(grantee) = meta.get("__data_scope_authorization_grantee_v1") {
                if &source[member(&meta, "__data_scope_authorization_v1")?] != "1" {
                    return Err(908);
                }
                let old: String = json::from_str(&source[grantee.clone()]).map_err(|_| 908u32)?;
                if json::to_json(&old).map_err(|_| 908u32)? != source[grantee.clone()] {
                    return Err(908);
                }
                let mapped = addresses.get(&old).ok_or(908u32)?;
                let id = AccountId::parse_encoded(mapped).map_err(|_| 908u32)?;
                if &id.to_string() != mapped {
                    return Err(908);
                }
                edits.push((grantee.clone(), json::to_json(&id).map_err(|_| 908u32)?));
            }
        }
        "pipeline_triggers" => {
            json::from_str::<PipelineEventFilterBox>(filter).map_err(|_| 863u32)?;
        }
        "time_triggers" => {
            json::from_str::<TimeEventFilter>(filter).map_err(|_| 864u32)?;
        }
        "by_call_triggers" => {}
        _ => return Err(866),
    }
    edits.push((authority, json::to_json(&account).map_err(|_| 867u32)?));
    Ok(())
}

/// Project each current and prior action under an authenticated account map.
/// Reject any set that Core cannot parse and reproduce byte-for-byte.
pub(super) fn convert(raw: &str, addresses: &BTreeMap<String, String>) -> Checked<String> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    if raw.len() > LIMIT {
        return Err(868);
    }
    let root = fields(raw, 0..raw.len())?;
    if root.len() != 6 || !root.contains_key("ids") || !root.contains_key("contracts") {
        return Err(869);
    }
    let mut edits = Vec::new();
    for name in ACTIONS {
        let table = fields(raw, member(&root, name)?)?;
        if table.len() != 2 {
            return Err(870);
        }
        for image in ["blocks", "revert"] {
            for (_, mut span) in fields(raw, member(&table, image)?)? {
                if image == "revert" {
                    if &raw[span.clone()] == "null" {
                        continue;
                    }
                    let undo = fields(raw, span)?;
                    if undo.len() != 1 {
                        return Err(871);
                    }
                    span = member(&undo, "value")?;
                }
                action(raw, name, span, addresses, &mut edits)?;
            }
        }
    }
    edits.sort_unstable_by_key(|(span, _)| span.start);
    let size = edits
        .iter()
        .try_fold(raw.len(), |n, (span, text)| {
            n.checked_sub(span.len())?.checked_add(text.len())
        })
        .filter(|len| *len <= LIMIT)
        .ok_or(872u32)?;
    let mut out = String::new();
    out.try_reserve_exact(size).map_err(|_| 873u32)?;
    let mut pos = 0;
    for (span, text) in edits {
        if span.start < pos {
            return Err(874);
        }
        out.push_str(&raw[pos..span.start]);
        out.push_str(&text);
        pos = span.end;
    }
    out.push_str(&raw[pos..]);
    let original: Set = json::from_str(&out).map_err(|_| 875u32)?;
    if json::to_json_bounded(&original, LIMIT).map_err(|_| 876u32)? != out {
        return Err(877);
    }
    Ok(out)
}

#[path = "triggers/filters.rs"]
pub(super) mod filters;
#[cfg(test)]
#[path = "triggers/tests.rs"]
mod tests;
