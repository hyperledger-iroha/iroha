//! The rows that the converted State never has: the work of Parliament, and the programs without
//! a manifest. Read from the old State without the converter.
//!
//! Nobody goes on with an attempt in Parliament after the cut. The two decisions that took effect
//! are part of the agreement about the cut, and every other attempt is in the list of the archive,
//! with its ballots and its credentials.
//!
//! Any account could store a program for the fee alone. Without a manifest no address can use it,
//! and only the holder of one permission could remove it. So it is in the list too. Every other
//! program must be there with the same bytes, or its author gave another one for it.

use super::{
    ArchivedRow, OPEN, Parts, Refusal, Table, each_row, old_stakes::rows as texts, parts, same,
    trigger_rows::Programs,
};
use iroha_crypto::Hash;
use iroha_data_model::smart_contract::ContractArtifactId;
use norito::json::{self, Value};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const ATTEMPTS: &str = "parliament_anonymous_attempts";
const BALLOTS: &str = "parliament_anonymous_boards";
const CREDENTIALS: &str = "parliament_anonymous_registrations";
/// The index of the open attempts. It says nothing that the attempts do not say.
const DUE: &str = "parliament_anonymous_due";
const CODES: &str = "contract_code";
const MANIFESTS: &str = "contract_manifests";

type Archive = BTreeSet<ArchivedRow>;

/// Attempts, and the seats that somebody took in them. A credential has the ID of its seat.
#[derive(Default)]
struct Work {
    attempts: BTreeSet<String>,
    seats: BTreeSet<String>,
}

/// Whether an attempt took effect, and its seats.
fn attempt(text: &str) -> Option<(bool, Vec<String>)> {
    let row: Value = json::from_str(text).ok()?;
    let status = row.get("attempt")?.get("status")?.get("status")?.as_str()?;
    let effect = match row.get("execution")? {
        Value::Null => None,
        execution => Some(execution.get("outcome")?.get("outcome")?.as_str()?),
    };
    let mut seats = Vec::new();
    for generation in row.get("generations")?.as_array()? {
        for election in generation.get("elections")?.as_array()? {
            for seat in election.get("accepted")?.as_array()? {
                seats.push(seat.as_str()?.to_owned());
            }
        }
    }
    Some((status == "Enacted" || effect == Some("Enacted"), seats))
}

/// The attempt that a ballot belongs to.
fn cast(text: &str) -> Option<String> {
    let row: Value = json::from_str(text).ok()?;
    let body = row.get("context")?.get("body_context")?;
    Some(body.get("governance_attempt_id")?.as_str()?.to_owned())
}

/// Every attempt without an effect, with its ballots and its credentials. The undo rows of these
/// tables are not in the list.
fn parliament(old: &Parts<'_>, new: &Parts<'_>, archived: &mut Archive) -> Result<(), Refusal> {
    let read = |world: &Parts<'_>, table: &'static str| {
        let images = world.get(table).and_then(|table| texts(table));
        images.ok_or_else(|| Refusal::form(table))
    };
    for table in [ATTEMPTS, BALLOTS, CREDENTIALS, DUE] {
        if read(new, table)?.iter().any(|image| !image.is_empty()) {
            return Err(Refusal::new(OPEN, table));
        }
    }
    let [mut decided, mut further] = [Work::default(), Work::default()];
    let [attempts, _] = read(old, ATTEMPTS)?;
    for (id, text) in attempts {
        let (effect, seats) = attempt(&text).ok_or(Refusal::form(ATTEMPTS))?;
        let work = if effect {
            &mut decided
        } else {
            archived.insert(ArchivedRow::gone(ATTEMPTS, &id, false, &text));
            &mut further
        };
        work.seats.extend(seats);
        work.attempts.insert(id);
    }
    let [ballots, _] = read(old, BALLOTS)?;
    for (key, text) in ballots {
        let attempt = cast(&text).ok_or(Refusal::form(BALLOTS))?;
        if further.attempts.contains(&attempt) {
            archived.insert(ArchivedRow::gone(BALLOTS, &key, false, &text));
        } else if !decided.attempts.contains(&attempt) {
            return Err(Refusal::new(OPEN, BALLOTS));
        }
    }
    let [credentials, _] = read(old, CREDENTIALS)?;
    for (seat, text) in credentials {
        if further.seats.contains(&seat) {
            archived.insert(ArchivedRow::gone(CREDENTIALS, &seat, false, &text));
        } else if !decided.seats.contains(&seat) {
            return Err(Refusal::new(OPEN, CREDENTIALS));
        }
    }
    Ok(())
}

/// Give each stored program to `row`: its key, whether it is an undo row, and its text, or
/// nothing if it was not there before A. The table can be very large, so nothing is copied.
fn stored(
    world: &Parts<'_>,
    mut row: impl FnMut(&str, bool, Option<&str>) -> Option<()>,
) -> Option<()> {
    let images = parts(world.get(CODES)?).ok()?;
    if images.len() != 2 {
        return None;
    }
    each_row(images.get("blocks")?, |key, text| {
        row(key, false, Some(text))
    })?;
    each_row(images.get("revert")?, |key, text| {
        if text == "null" {
            return row(key, true, None);
        }
        let former = parts(text).ok()?;
        let (1, Some(text)) = (former.len(), former.get("value")) else {
            return None;
        };
        row(key, true, Some(text))
    })
}

type Digests = Table<String, [u8; 32]>;

fn insert(rows: &mut Digests, key: &str, undo: bool, text: Option<&str>) -> Option<()> {
    let digest = text.map(|text| <[u8; 32]>::from(Sha256::digest(text)));
    let twice = if undo {
        rows.before.insert(key.to_owned(), digest).is_some()
    } else {
        rows.now.insert(key.to_owned(), digest?).is_some()
    };
    (!twice).then_some(())
}

/// The present manifests decide for both images. Returns the number of the programs after A that
/// have one.
fn programs(
    old: &Parts<'_>,
    new: &Parts<'_>,
    replaced: &Programs,
    archived: &mut Archive,
) -> Result<usize, Refusal> {
    let published = || {
        let images = parts(old.get(MANIFESTS)?).ok()?;
        let mut keys = BTreeSet::new();
        each_row(images.get("blocks")?, |key, _| {
            keys.insert(key.to_owned()).then_some(())
        })?;
        Some(keys)
    };
    let published = published().ok_or(Refusal::form(MANIFESTS))?;
    let key = |space: u64, hash: &Hash| format!("{space}|{}", hex::encode(hash.as_ref()));
    let of = |program: &ContractArtifactId| program.dataspace_id.as_u64();
    let originals: BTreeSet<_> = replaced
        .keys()
        .map(|program| key(of(program), &program.code_hash))
        .collect();
    let images: BTreeSet<_> = replaced
        .iter()
        .map(|(program, new)| key(of(program), new))
        .collect();

    let empty = || Digests {
        now: BTreeMap::new(),
        before: BTreeMap::new(),
    };
    let (mut expected, mut found) = (empty(), empty());
    stored(old, |key, undo, text| {
        if !published.contains(key) {
            if let Some(text) = text {
                archived.insert(ArchivedRow::gone(CODES, key, undo, text));
            }
        } else if !originals.contains(key) {
            insert(&mut expected, key, undo, text)?;
        }
        Some(())
    })
    .ok_or(Refusal::form(CODES))?;
    let mut given = BTreeSet::new();
    stored(new, |key, undo, text| {
        if images.contains(key) {
            if !undo {
                given.insert(key.to_owned());
            }
            return Some(());
        }
        insert(&mut found, key, undo, text)
    })
    .ok_or(Refusal::form(CODES))?;
    if given != images {
        return Err(Refusal::new(OPEN, CODES));
    }
    same(&expected, &found, OPEN, CODES)?;
    Ok(published.len())
}

/// Require that none of these rows is in the converted State, and put them into the list.
/// Returns the number of the programs with a manifest.
///
/// # Errors
///
/// 1765: such a row is still there, a ballot or a credential belongs to no attempt, or another
/// program is missing, is new or has other bytes. 1761: a table is missing or has another form.
pub(super) fn compare(
    old: &Parts<'_>,
    new: &Parts<'_>,
    replaced: &Programs,
    archived: &mut Archive,
) -> Result<usize, Refusal> {
    parliament(old, new, archived)?;
    programs(old, new, replaced, archived)
}
