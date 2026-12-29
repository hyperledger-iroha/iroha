//! The two parts of the page of operation 2 about rows that no longer count after the cut.
//!
//! Most of them stay in the archive only, so the digest of the converted State says nothing about
//! them. The new State keeps a few of them too, and they stand under a heading of their own. The
//! choices sign the digest of the old State, and both lists follow from it alone. So this seat
//! makes them from its own old State, and no signed object names them again.
use super::{
    Result, damaged,
    lists::{Kept, List, Part, Row},
    parts,
};
use crate::migration::{convert, producer::native::inventory::ArchivedRow};
use iroha_adoption_import::taira_cut::readable_name;
use norito::json::{self, Value};
use std::collections::BTreeSet;

/// In the words of the part `conversion-proof`.
pub(super) const PROPOSALS: Part = Part {
    title: "Proposals of the Parliament that stay in the archive",
    rule: &[
        "  No decision about these proposals took effect: nobody decided, or Parliament rejected",
        "  them, or the decision could not be carried out. They hold no money. The new State does",
        "  not hold them; the archive does. Their authors can propose again.",
        "This seat looked for them in its own State at A:",
    ],
    none: "  None. The Parliament had no proposal beyond those that took effect.",
    some: "  THE NEW STATE DOES NOT HOLD THESE PROPOSALS:",
    name: "archived_proposals",
    file: "archived-proposals.txt",
};

/// The free names are a WORKING CHOICE for question 3 in the notes of the part `open-rows`.
pub(super) const ROWS: Part = Part {
    title: "Rows of ordinary accounts that stay in the archive",
    rule: &[
        "  Any account of the old network can leave such rows behind: an unfinished upload, a",
        "  program without a manifest, a trigger, an open proposal of a multisig account, an",
        "  attempt in Parliament, a game or a lease that ended, a call, a relay, a function or an",
        "  identifier that this release cannot take over. Only the archive holds them. They have",
        "  no money and no item. A name that only such a row held is free: the first account that",
        "  registers it gets it.",
        "  The new State keeps two kinds of rows as well. A row of the table",
        "  validator_committee_transitions is no row of an account. It names a committee that the",
        "  old network chose and that never took office. The new State keeps this row as history.",
        "  Rows of a contract that no rule can convert go on byte for byte, under the old account",
        "  names. The next program of the contract finds them.",
        "  image=before marks a row that the last old block ended or changed.",
        "This seat looked for them in its own State at A:",
    ],
    none: "  None. Every row of an ordinary account goes on.",
    some: "  THE NEW STATE DOES NOT HOLD THESE ROWS:",
    name: "archived_rows",
    file: "archived-rows.txt",
};

const DECISIONS: &str = "governance_proposals";

/// The rows of the list [`ROWS`], from the old State alone.
pub(super) struct Rows {
    pub(super) list: List,
    /// The same rows as the comparison of both States names them.
    places: BTreeSet<ArchivedRow>,
}

impl Rows {
    /// The present triggers that stay in the archive, as store, slash and ID.
    pub(super) fn triggers(&self) -> BTreeSet<String> {
        self.places
            .iter()
            .filter(|row| row.table == "triggers" && !row.undo && !row.kept)
            .map(|row| row.key.clone())
            .collect()
    }

    /// `found` are the rows that the comparison of both States found with its own rules. That is
    /// other code, so a row that the converter lost cannot be missing on the page in silence. It
    /// also tells by itself whether the new State has the row and to which contract it belongs.
    ///
    /// # Errors
    ///
    /// Names one row that only one of the two has, or that has another member there.
    pub(super) fn same_as(&self, found: &BTreeSet<ArchivedRow>) -> Result<()> {
        let Some(row) = self.places.symmetric_difference(found).next() else {
            return Ok(());
        };
        Err(format!(
            "this page has {} rows in the list of the archive, and the comparison of both States \
             found {}. One row that only one of them has in this form: table={} key=\"{}\" \
             image={} also_in_the_new_state={} contract=\"{}\"",
            self.places.len(),
            found.len(),
            row.table,
            row.key.escape_debug(),
            if row.undo { "before" } else { "present" },
            if row.kept { "yes" } else { "no" },
            row.contract.escape_debug()
        )
        .into())
    }
}

/// The proposals without a decision that took effect, from the old State at `height`.
pub(super) fn proposals(source: &str, height: u64) -> Result<List> {
    let found = convert::archived_proposals(source, height)?;
    let state = parts(source).map_err(damaged)?;
    let world = parts(state.get("world").ok_or("the snapshot has no World")?).map_err(damaged)?;
    let decisions = world.get(DECISIONS).ok_or("the World has no proposals")?;
    proposal_list(&found, decisions)
}

/// The rows that no longer count, from the old State at `height`. A State with a row that stops
/// the conversion gives no list.
pub(super) fn rows(source: &str, height: u64) -> Result<Rows> {
    let (rows, numbers) = convert::archived_rows(source, height)?;
    row_list(rows, &numbers)
}

/// `found` has one line for each proposal and then their number, as `convert-state` prints them.
/// The other columns of a row come from the table `decisions`.
fn proposal_list(found: &[String], decisions: &str) -> Result<List> {
    let ids = match found.split_last() {
        Some((count, ids)) if *count == format!("archived_proposals={}", ids.len()) => ids,
        _ => return Err("the number of the archived proposals differs from their list".into()),
    };
    let table: Value = json::from_str(decisions)?;
    let table = table.get("blocks").ok_or("the proposals have no rows")?;
    let row = |line: &String| -> Result<Row> {
        let unknown = || format!("the old State does not have the proposal of the line {line}");
        let id = line
            .strip_prefix("archived_proposal=")
            .ok_or_else(unknown)?;
        // The State writes an ID in capital letters.
        let row = table.get(id.to_ascii_uppercase()).ok_or_else(unknown)?;
        let proposer = row.get("proposer").and_then(Value::as_str);
        let kind = row.get("kind").and_then(|kind| kind.get("kind"));
        let kind = kind.and_then(Value::as_str);
        let created = row.get("created_height").and_then(Value::as_u64);
        let (Some(proposer), Some(kind), Some(created)) = (proposer, kind, created) else {
            return Err(unknown().into());
        };
        Ok(Row {
            line: format!(
                "{line} proposer=\"{}\" kind={} created_height={created}",
                proposer.escape_debug(),
                readable_name(kind)
            ),
            table: DECISIONS,
            reason: "never took effect",
            owners: vec![proposer.to_owned()],
            sum: None,
            named_by_others: false,
            kept: None,
        })
    };
    List::new(&PROPOSALS, ids.iter().map(row).collect::<Result<_>>()?)
}

/// `numbers` is the line that `convert-state` prints after the rows. Both programs must make the
/// same bytes, so that a person can compare `values.json` with the page and with the file.
fn row_list(found: Vec<convert::ArchivedRow>, numbers: &str) -> Result<Rows> {
    // A person reads the line, and the comparison of both States checks the place. The page takes
    // its headings from the place.
    let one_answer = |row: &convert::ArchivedRow| {
        let contract = row.detail.strip_prefix("contract=").unwrap_or_default();
        (row.kept, contract) == (row.place.kept, row.place.contract.as_str())
    };
    if let Some(row) = found.iter().find(|row| !one_answer(row)) {
        return Err(format!("this line does not say what is compared: {}", row.line).into());
    }
    let places: BTreeSet<_> = found.iter().map(|row| row.place.clone()).collect();
    let rows: Vec<_> = found.into_iter().map(row).collect();
    let once = places.len() == rows.len();
    let list = List::new(&ROWS, rows)?;
    if !once || list.numbers() != numbers {
        return Err("the number or the digest of the archived rows differs from their list".into());
    }
    Ok(Rows { list, places })
}

fn row(row: convert::ArchivedRow) -> Row {
    let kept = row.place.kept.then(|| match row.place.contract.as_str() {
        "" => Kept::Row,
        address => Kept::Contract(readable_name(address)),
    });
    // A game can have several players. A row that the network itself wrote has no owner.
    let owners = row.owner.split(", ").filter(|owner| !owner.is_empty());
    Row {
        owners: owners.map(str::to_owned).collect(),
        // A row counts as named by somebody else until its module has read who writes it. So
        // nobody can push a checked row off the page.
        named_by_others: !row.signed,
        kept,
        line: row.line,
        table: row.table,
        reason: row.reason,
        sum: None,
    }
}

#[cfg(test)]
#[path = "archived/tests.rs"]
pub(super) mod tests;
