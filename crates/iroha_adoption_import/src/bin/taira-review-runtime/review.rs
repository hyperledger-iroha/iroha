//! Draft the runtime of A+1 from the State at A.
//!
//! The rules of the draft are in `plan.rs`. This file reads their input from one
//! pinned State and writes the files that the release package needs. Nothing here signs,
//! publishes or authorizes a runtime.
//!
//! The draft contains the height A+1 in each of its restrictions, so it is final only when A is
//! fixed. A reviewer who has checked a trial for another height can compare both here.
use super::{
    files::{publish, read},
    plan::Draft,
};
use iroha_adoption_import::OLD_SNAPSHOT_LIMIT;
use iroha_data_model::runtime::definition::{RestrictionV1, RootSelectionV1};
use norito::json;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path, str};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Members<'a> = BTreeMap<&'a str, &'a str>;

const USAGE: &str =
    "usage: taira-review-runtime SNAPSHOT SNAPSHOT_SHA256 A NEW_DIR [TRIAL_SELECTION]";
const SELECTION_LIMIT: usize = 4 << 20;
const DEFINITIONS_LIMIT: usize = 64 << 20;
/// The release package takes the first two under these names.
const SELECTION: &str = "runtime-selection.norito";
const DEFINITIONS: &str = "runtime-definitions.norito";
/// It has no votes and no qualification.
const CHANGE: &str = "unqualified-change-set.norito";

/// The members of a JSON object with the exact text of each value.
fn members(input: &str) -> Result<Members<'_>> {
    let mut parser = json::Parser::new(input);
    let mut object = json::MapVisitor::new(&mut parser)?;
    let mut members = Members::new();
    while let Some(key) = object.next_key()? {
        let json::KeyRef::Borrowed(name) = key else {
            return Err("a member of the State has an escaped name".into());
        };
        let value = object.parse_value_with_parser(|p| {
            p.skip_ws();
            let start = p.position();
            p.skip_value_lexical()?;
            Ok(&input[start..p.position()])
        })?;
        if members.insert(name, value).is_some() {
            return Err(format!("the State has {name} twice").into());
        }
    }
    object.finish()?;
    parser.skip_ws();
    if parser.position() != input.len() {
        return Err("the State has other text after its end".into());
    }
    Ok(members)
}

fn member<'a>(of: &Members<'a>, name: &str) -> Result<&'a str> {
    of.get(name)
        .copied()
        .ok_or_else(|| format!("the State has no {name}").into())
}

/// The exact texts of both runtime tables after A.
#[derive(Debug, PartialEq, Eq)]
struct Runtime<'a> {
    selection: &'a str,
    definitions: &'a str,
}

impl<'a> Runtime<'a> {
    /// Require the State after block `last`, and that this block left the runtime as it was.
    /// The converter requires the same form of both tables.
    fn read(state: &'a str, last: u64) -> Result<Self> {
        let state = members(state)?;
        let tip = members(member(&state, "native_execution_tip")?)?;
        let tip = members(member(&tip, "blocks")?)?;
        let height: u64 = json::from_str(member(&tip, "height")?)?;
        if height != last {
            return Err(format!("the State stands at {height} and not at {last}").into());
        }
        let world = members(member(&state, "world")?)?;
        if world.contains_key("parliament_anonymous_runtime_enactments") {
            return Err("the State has a table of the new release already".into());
        }
        let table = |name: &str, undo: &str, limit: usize| -> Result<&'a str> {
            let images = members(member(&world, name)?)?;
            if images.len() != 2 || member(&images, "revert")? != undo {
                return Err(format!("block {last} changed {name}, or it has another form").into());
            }
            let current = member(&images, "blocks")?;
            if current.len() > limit {
                return Err(format!("{name} is too large").into());
            }
            Ok(current)
        };
        Ok(Self {
            selection: table("runtime_selection", "null", SELECTION_LIMIT)?,
            definitions: table("runtime_definitions", "{}", DEFINITIONS_LIMIT)?,
        })
    }
}

/// Give every restriction the same height, and return the height that all of them had.
fn set_height(selection: &mut RootSelectionV1, height: u64) -> Result<u64> {
    let mut had = None;
    for entry in &mut selection.restrictions {
        let (RestrictionV1::AdmissionClosed(at) | RestrictionV1::Disabled(at)) =
            &mut entry.restriction
        else {
            return Err("the trial selection has a restriction of another kind".into());
        };
        let old = std::mem::replace(at, height);
        if *had.get_or_insert(old) != old {
            return Err("the restrictions of the trial selection have different heights".into());
        }
    }
    had.ok_or_else(|| "the trial selection has no restriction".into())
}

/// The height of the trial, if the final selection differs from it in nothing else.
fn trial_height(mut trial: RootSelectionV1, last: &RootSelectionV1, first: u64) -> Result<u64> {
    let height = set_height(&mut trial, first)?;
    if trial != *last {
        return Err("the trial selection differs in more than the height".into());
    }
    Ok(height)
}

fn decode_selection(bytes: &[u8]) -> Result<RootSelectionV1> {
    let selection: RootSelectionV1 =
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))?;
    if norito::encode_canonical(&selection)? != bytes {
        return Err("the trial selection is not canonical".into());
    }
    Ok(selection)
}

/// Write the draft for A+1. Returns the lines for the reviewer.
pub(super) fn run(args: &[String]) -> Result<Vec<String>> {
    let [snapshot, pin, last, destination, trial @ ..] = args else {
        return Err(USAGE.into());
    };
    let trial = match trial {
        [] => None,
        [path] => Some(decode_selection(&read(
            Path::new(path),
            2 * SELECTION_LIMIT,
        )?)?),
        _ => return Err(USAGE.into()),
    };
    let last: u64 = last.parse()?;
    let first = last.checked_add(1).ok_or("expected a prospective height")?;
    let bytes = read(Path::new(snapshot), OLD_SNAPSHOT_LIMIT)?;
    if hex::encode(Sha256::digest(&bytes)) != *pin {
        return Err("the State snapshot differs from its independent pin".into());
    }
    let runtime = Runtime::read(str::from_utf8(&bytes)?, last)?;
    let (draft, published, change) = Draft::project(runtime.selection, runtime.definitions, first)
        .map_err(|code| format!("donor projection refused ({code})"))?;
    let trial = trial
        .map(|trial| trial_height(trial, &draft.selection, first))
        .transpose()?;

    let selection = norito::encode_canonical(&draft.selection)?;
    let definitions = norito::encode_canonical(&published)?;
    let change = norito::encode_canonical(&change)?;
    let files: [(&str, &[u8]); 3] = [
        (SELECTION, &selection),
        (DEFINITIONS, &definitions),
        (CHANGE, &change),
    ];
    publish(Path::new(destination), &files)?;

    let mut lines = vec![format!(
        "height={first} selection={} bindings={} installed={} active={} definitions={} publications={} services_changed={} extra_wire_disabled=true authorized=false",
        draft.selection.id()?,
        draft.selection.bindings.len(),
        draft.selection.installed_storage.len(),
        draft.selection.active.len(),
        published.len(),
        draft.additions.len(),
        draft.services_changed,
    )];
    if let Some(height) = trial {
        lines.push(format!("trial_height={height} differs_only_in_height=true"));
    }
    // In the form of `release-review.sha256`, which lists the first two.
    for (name, body) in files {
        lines.push(format!("{}  {name}", hex::encode(Sha256::digest(body))));
    }
    Ok(lines)
}

#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
