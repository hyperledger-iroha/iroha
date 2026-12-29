//! Rebind typed authority and event-selector identities, and the accounts
//! that a stored instruction names. The order of the executable, event masks,
//! metadata outside Core's grantee field and every rollback wrapper must
//! survive the native six-store decoder and writer unchanged.
//! No trigger is ever added or disabled here.
//!
//! The old network is public: any account can store a trigger about itself or
//! about something that it owns. So a trigger that this release cannot take
//! over does not stop the cut. It stays in the archive, and the list of
//! [`Archived`] rows names it with its owner and the reason. It holds no
//! money: a row has its work, its owner, its selector, its counters and free
//! metadata, and to register one moves no balance.
//!
//! A trigger of the network itself must go on, so one of those still refuses.
//! Whether a trigger is one is decided by who made it, never by its name:
//!
//! - The genesis block registered it. The node writes the height of the
//!   registration into the metadata, under a name that no transaction can
//!   set. See [`of_the_network`].
//! - An enacted decision about a payout of fees registered it. Such a decision
//!   already refuses the cut (`parliament`, 1184).
//!
//! The original network has neither, and no new one can appear in genesis.
//! Nobody gains anything by the name of his trigger: no name is looked at.

use super::{TAIRA_DISCRIMINANT, open_rows::Archived, reconstruct::archived::Old};
use iroha_core::smartcontracts::isi::triggers::set::Set;
use iroha_data_model::{
    account::{AccountId, address::ChainDiscriminantGuard},
    events::{pipeline::PipelineEventFilterBox, time::TimeEventFilter},
    transaction::executable::ContractInvocation,
};
use norito::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    ops::Range,
};

type Checked<T> = Result<T, u32>;
type Fields = BTreeMap<String, Range<usize>>;
/// As for every other table. An old transaction could hold 16 MB, so a few long triggers were
/// enough to pass a lower limit.
const LIMIT: usize = iroha_adoption_import::OLD_SNAPSHOT_LIMIT;
const EMPTY: &str = r#"{"revert":{},"blocks":{}}"#;
const ACTIONS: [&str; 4] = [
    "data_triggers",
    "pipeline_triggers",
    "time_triggers",
    "by_call_triggers",
];

/// Why the triggers cannot be carried.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Refusal {
    pub(super) code: u32,
    /// The trigger and its owner, in the words of the old State. Empty if the table as a whole
    /// is refused.
    pub(super) trigger: Option<String>,
}

impl From<u32> for Refusal {
    fn from(code: u32) -> Self {
        Self {
            code,
            trigger: None,
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code)?;
        if let Some(trigger) = &self.trigger {
            write!(f, " {trigger}")?;
        }
        Ok(())
    }
}

impl From<Refusal> for super::contracts::carry::Refusal {
    fn from(refusal: Refusal) -> Self {
        Self {
            code: refusal.code,
            program: None,
            trigger: refusal.trigger,
        }
    }
}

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

/// The elements of a JSON array, each as its position in `source`.
fn elements(source: &str, span: Range<usize>) -> Checked<Vec<Range<usize>>> {
    let raw = &source[span.clone()];
    let mut p = json::Parser::new(raw);
    let mut list = json::SeqVisitor::new(&mut p).map_err(|_| 887u32)?;
    let mut result = Vec::new();
    while let Some(element) = list
        .next_element_with_parser_typed(|parser| -> Result<_, json::Error> {
            parser.skip_ws();
            let start = parser.position();
            parser.skip_value_lexical()?;
            Ok(span.start + start..span.start + parser.position())
        })
        .map_err(|_| 887u32)?
    {
        result.push(element);
    }
    list.finish().map_err(|_| 887u32)?;
    p.skip_ws();
    if p.position() != raw.len() {
        return Err(887);
    }
    Ok(result)
}

/// One piece of work in a stored executable, with its position.
enum Work {
    Instruction(Range<usize>),
    ContractCall(Range<usize>),
}

/// Take a stored executable apart without reading an instruction. An instruction of the old
/// release can hold accounts that this release cannot read.
///
/// The flag says whether the work is a batch.
fn work(source: &str, executable: Range<usize>) -> Checked<(Vec<Work>, bool)> {
    let single = |span: Range<usize>| -> Checked<(String, Range<usize>)> {
        let mut only = fields(source, span)?.into_iter();
        match (only.next(), only.next()) {
            (Some(entry), None) => Ok(entry),
            _ => Err(887),
        }
    };
    let (kind, body) = single(executable)?;
    match kind.as_str() {
        "ContractCall" => Ok((vec![Work::ContractCall(body)], false)),
        "Instructions" => {
            let list = elements(source, body)?;
            Ok((list.into_iter().map(Work::Instruction).collect(), false))
        }
        "Batch" => {
            let items = elements(source, body)?.into_iter().map(|item| {
                let (kind, body) = single(item)?;
                match kind.as_str() {
                    "Instruction" => Ok(Work::Instruction(body)),
                    "ContractCall" => Ok(Work::ContractCall(body)),
                    _ => Err(887),
                }
            });
            Ok((items.collect::<Checked<_>>()?, true))
        }
        // A trigger with a program of its own. No decision of the validators covers that
        // program, and nobody has read which accounts it names.
        "Ivm" => Err(884),
        _ => Err(887),
    }
}

fn invocation(source: &str, span: Range<usize>) -> Checked<ContractInvocation> {
    json::from_str(&source[span]).map_err(|_| 878)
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
    for item in work(source, member(&row, "executable")?)?.0 {
        match item {
            Work::Instruction(span) => {
                if let Some(text) = instructions::instruction(&source[span.clone()], addresses)? {
                    edits.push((span, text));
                }
            }
            Work::ContractCall(span) => instructions::call(&invocation(source, span)?)?,
        }
    }
    edits.push((authority, json::to_json(&account).map_err(|_| 867u32)?));
    Ok(())
}

/// The account that a trigger acts for, in its old form.
fn owner(raw: &str, action: Range<usize>) -> String {
    fields(raw, action)
        .and_then(|row| member(&row, "authority"))
        .ok()
        .and_then(|span| json::from_str::<String>(&raw[span]).ok())
        .unwrap_or_else(|| "unknown".to_owned())
}

/// Name a trigger and its owner for the operator. The text comes from the State, so a control
/// character in it is printed as its escape.
fn named(raw: &str, store: &str, id: &str, action: Range<usize>) -> String {
    format!(
        "trigger={} store={store} owner={}",
        id.escape_debug(),
        owner(raw, action).escape_debug()
    )
}

/// The former row of an undo row, or `None` if the trigger did not exist before the last block.
fn former(raw: &str, span: Range<usize>) -> Checked<Option<Range<usize>>> {
    if &raw[span.clone()] == "null" {
        return Ok(None);
    }
    let undo = fields(raw, span)?;
    if undo.len() != 1 {
        return Err(871);
    }
    member(&undo, "value").map(Some)
}

/// Visit every action of both images with its store, trigger and position. A refusal of an
/// action names its trigger.
fn rows(
    raw: &str,
    mut visit: impl FnMut(&'static str, bool, &str, Range<usize>) -> Checked<()>,
) -> Result<(), Refusal> {
    if raw.len() > LIMIT {
        return Err(868.into());
    }
    let root = fields(raw, 0..raw.len())?;
    if root.len() != 6 || !root.contains_key("ids") || !root.contains_key("contracts") {
        return Err(869.into());
    }
    for name in ACTIONS {
        let table = fields(raw, member(&root, name)?)?;
        if table.len() != 2 {
            return Err(870.into());
        }
        for image in ["blocks", "revert"] {
            for (id, mut span) in fields(raw, member(&table, image)?)? {
                if image == "revert" {
                    let Some(before) = former(raw, span)? else {
                        continue;
                    };
                    span = before;
                }
                visit(name, image == "blocks", &id, span.clone()).map_err(|code| Refusal {
                    code,
                    trigger: Some(named(raw, name, &id, span)),
                })?;
            }
        }
    }
    Ok(())
}

/// Replace exactly these positions. Every other byte stays the source's.
pub(super) fn splice(raw: &str, mut edits: Vec<(Range<usize>, String)>) -> Checked<String> {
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
    Ok(out)
}

/// Require that Core reads the six stores and writes back the same bytes.
pub(super) fn readable(raw: &str) -> Checked<()> {
    let set: Set = json::from_str(raw).map_err(|_| 875u32)?;
    if json::to_json_bounded(&set, LIMIT).map_err(|_| 876u32)? != raw {
        return Err(877);
    }
    Ok(())
}

/// One contract call of a trigger.
pub(super) struct Call {
    /// Trigger identifier, as stored.
    pub(super) id: String,
    /// Store that holds the trigger. It says what fires the trigger.
    pub(super) store: &'static str,
    /// False for a row that only restores the state before the newest block.
    pub(super) current: bool,
    /// The complete call.
    pub(super) invocation: ContractInvocation,
    /// Position of the call's program hash. A call inside a batch has none.
    pub(super) expected: Option<Range<usize>>,
    /// Position of the program hash that registration copied into the metadata.
    pub(super) recorded: Option<Range<usize>>,
}

/// List the contract calls of every trigger in both images.
///
/// `raw` may be the table of the source or of the new State. In the source a trigger can have
/// work or a call in a form that this release does not know. It stays in the archive, and it is
/// left out here. The new State has none of these.
pub(super) fn calls(raw: &str) -> Result<Vec<Call>, Refusal> {
    let mut found = Vec::new();
    rows(raw, |store, current, id, span| {
        let row = fields(raw, span)?;
        let (work, batch) = match work(raw, member(&row, "executable")?) {
            Err(884 | 887) => return Ok(()),
            known => known?,
        };
        let recorded = fields(raw, member(&row, "metadata")?)?
            .get("contract_code_hash")
            .cloned();
        for item in work {
            let Work::ContractCall(span) = item else {
                continue;
            };
            let inner = fields(raw, span.clone())?;
            let expected = member(&inner, "expected_code_hash")?;
            let Ok(invocation) = invocation(raw, span) else {
                continue;
            };
            found.push(Call {
                id: id.to_owned(),
                store,
                current,
                invocation,
                expected: (!batch).then_some(expected),
                recorded: recorded.clone(),
            });
        }
        Ok(())
    })?;
    Ok(found)
}

/// Why a trigger stays in the archive, by the code of its refusal. `None` for every fault that
/// no account can cause: a damaged table, or an account table that cannot be right.
///
/// Each text is fixed and holds nothing from the row.
const fn reason(code: u32) -> Option<&'static str> {
    Some(match code {
        860 => "a trigger whose owner is not an account (860)",
        862..=865 | 904 | 905 => "a trigger with a selector in another form (862 to 865, 904, 905)",
        875..=877 => "a trigger that this release cannot read and write back (875 to 877)",
        878 | 887 => "a trigger with a call or with work in another form (878, 887)",
        880 | 882 | 883 => "a trigger with an instruction in another form (880, 882, 883)",
        881 => "a trigger with an instruction that the conversion does not know (881)",
        884 => "a trigger with a program of its own (884)",
        885 => "a trigger whose call can name an account of the old network (885)",
        886 => "a trigger with a text that can hold an address of the old network (886)",
        900 | 901 => "a trigger that names an account without a new ID (900, 901)",
        903 => "a trigger with a selector or an instruction of more than 1 MiB (903)",
        908 => "a trigger whose data scope names no account (908)",
        _ => return None,
    })
}

/// Whether the genesis block registered this trigger.
///
/// The old node writes the height of the registration into the metadata, and refuses every
/// transaction that brings or changes a value of this name
/// (`ensure_metadata_key_is_not_reserved` in `smartcontracts/isi/triggers/mod.rs`).
fn of_the_network(row: &str) -> Checked<bool> {
    let metadata = fields(row, member(&fields(row, 0..row.len())?, "metadata")?)?;
    Ok(metadata
        .get("__registered_block_height")
        .is_some_and(|height| {
            json::from_str(&row[height.clone()]).is_ok_and(|height: u64| height == 1)
        }))
}

/// What becomes of one action.
enum Answer {
    /// It goes on, with this text.
    Carried(String),
    /// It stays in the archive, for this reason.
    Left(&'static str),
}

/// Convert one action, and let Core read it alone. So a trigger that only Core refuses is known
/// by its name, and it does not stop the others.
fn answer(
    store: &'static str,
    key: &str,
    row: &str,
    addresses: &BTreeMap<String, String>,
) -> Checked<Answer> {
    let convert = || -> Checked<String> {
        let mut edits = Vec::new();
        action(row, store, 0..row.len(), addresses, &mut edits)?;
        let row = splice(row, edits)?;
        let tables = ACTIONS.map(|name| {
            if name == store {
                format!(r#""{name}":{{"revert":{{}},"blocks":{{{key}{row}}}}}"#)
            } else {
                format!(r#""{name}":{EMPTY}"#)
            }
        });
        readable(&format!(
            r#"{{{},"ids":{EMPTY},"contracts":{EMPTY}}}"#,
            tables.join(",")
        ))?;
        Ok(row)
    };
    match convert() {
        Ok(row) => Ok(Answer::Carried(row)),
        Err(code) => match reason(code) {
            Some(why) if !of_the_network(row)? => Ok(Answer::Left(why)),
            _ => Err(code),
        },
    }
}

/// One row of an image: its key in words, its key as the source writes it with the colon, and
/// the position of its value.
type Entry<'a> = (String, &'a str, Range<usize>);

/// The rows of an image in the order of the source.
fn entries(raw: &str, image: Range<usize>) -> Checked<Vec<Entry<'_>>> {
    let mut rows: Vec<_> = fields(raw, image.clone())?.into_iter().collect();
    rows.sort_unstable_by_key(|(_, value)| value.start);
    let mut start = image.start + 1;
    rows.into_iter()
        .map(|(id, value)| {
            let key = &raw[start..value.start];
            start = value.end + 1;
            // The old node writes nothing between two rows. A space there is a fault of the
            // table and not of one trigger.
            if !key.starts_with('"') || !key.ends_with("\":") {
                return Err(877);
            }
            Ok((id, key, value))
        })
        .collect()
}

/// Both images of a store, the undo image first.
fn images<'a>(raw: &'a str, root: &Fields, store: &str) -> Checked<[Vec<Entry<'a>>; 2]> {
    let table = fields(raw, member(root, store)?)?;
    if table.len() != 2 {
        return Err(870);
    }
    Ok([
        entries(raw, member(&table, "revert")?)?,
        entries(raw, member(&table, "blocks")?)?,
    ])
}

fn written(store: &str, undo: &[String], now: &[String]) -> String {
    format!(
        r#""{store}":{{"revert":{{{}}},"blocks":{{{}}}}}"#,
        undo.join(","),
        now.join(",")
    )
}

/// The table with the answer for every action, and the rows that do not go on.
///
/// An undo row follows its key in the present image. If the trigger stays behind, its undo row
/// goes with it and is not named. If only the former row stays behind, the new State says that
/// the trigger did not exist before the last block, and the former row is named.
fn project(
    raw: &str,
    mut answer: impl FnMut(&'static str, &str, &str) -> Checked<Answer>,
) -> Result<(String, Vec<Archived>), Refusal> {
    // The form of the table, and the limit of its size.
    rows(raw, |_, _, _, _| Ok(()))?;
    let root = fields(raw, 0..raw.len())?;
    let mut left = Vec::new();
    // Triggers of which a row stays behind, and those that the new State has in each image.
    let mut touched = BTreeSet::new();
    let [mut now, mut before] = [BTreeSet::new(), BTreeSet::new()];
    let mut stores = Vec::new();
    for store in ACTIONS {
        let mut ask = |id: &str, key: &str, span: Range<usize>, undo: bool| {
            let row = &raw[span.clone()];
            let answer = answer(store, key, row).map_err(|code| Refusal {
                code,
                trigger: Some(named(raw, store, id, span.clone())),
            })?;
            Ok::<_, Refusal>(match answer {
                Answer::Carried(row) => Some(row),
                Answer::Left(why) => {
                    touched.insert(id.to_owned());
                    left.push(Archived {
                        table: "triggers",
                        key: format!("{store}/{id}"),
                        owner: owner(raw, span),
                        why,
                        // Whoever has a grant of the owner can register a trigger for him, and
                        // the account of a contract signs nothing.
                        signed: false,
                        undo,
                        sha256: Archived::digest(row),
                        kept: false,
                        detail: String::new(),
                    });
                    None
                }
            })
        };
        let [undo, current] = images(raw, &root, store)?;
        let mut goes = BTreeMap::new();
        let [mut rows_before, mut rows_now] = [Vec::new(), Vec::new()];
        for (id, key, span) in current {
            let row = ask(&id, key, span, false)?;
            if let Some(row) = &row {
                rows_now.push(format!("{key}{row}"));
                now.insert(id.clone());
            }
            goes.insert(id, row.is_some());
        }
        let mut undone = BTreeSet::new();
        for (id, key, span) in undo {
            undone.insert(id.clone());
            let present = goes.get(&id).copied();
            if present == Some(false) {
                continue;
            }
            let row = match former(raw, span)? {
                None => None,
                Some(span) => {
                    let row = ask(&id, key, span, true)?;
                    if row.is_none() && present.is_none() {
                        continue;
                    }
                    row
                }
            };
            rows_before.push(row.as_ref().map_or_else(
                || format!("{key}null"),
                |row| format!(r#"{key}{{"value":{row}}}"#),
            ));
            if row.is_some() {
                before.insert(id);
            }
        }
        // A trigger without an undo row was the same before the last block.
        before.extend(
            goes.into_iter()
                .filter(|(id, goes)| *goes && !undone.contains(id))
                .map(|(id, _)| id),
        );
        stores.push(written(store, &rows_before, &rows_now));
    }

    // The kind of each trigger, under its ID.
    let [undo, current] = images(raw, &root, "ids")?;
    let mut kinds_now = Vec::new();
    let mut kinds_before = BTreeMap::new();
    let mut created = BTreeMap::new();
    for (id, key, span) in current {
        if touched.contains(&id) {
            if !now.contains(&id) {
                continue;
            }
            if !before.contains(&id) {
                created.insert(id, format!("{key}null"));
            }
        }
        kinds_now.push(format!("{key}{}", &raw[span]));
    }
    for (id, key, span) in undo {
        if !touched.contains(&id) || before.contains(&id) {
            kinds_before.insert(id, format!("{key}{}", &raw[span]));
        }
    }
    kinds_before.extend(created);
    let kinds_before: Vec<_> = kinds_before.into_values().collect();
    stores.push(written("ids", &kinds_before, &kinds_now));

    // The programs that triggers brought along. Each of those triggers stays behind (884).
    let programs = if touched.is_empty() {
        &raw[member(&root, "contracts")?]
    } else {
        EMPTY
    };
    stores.push(format!(r#""contracts":{programs}"#));
    Ok((format!("{{{}}}", stores.join(",")), left))
}

/// The new table and the rows that stay in the archive.
fn converted(
    raw: &str,
    addresses: &BTreeMap<String, String>,
) -> Result<(String, Vec<Archived>), Refusal> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    // Without any change the parts must give the source again. So no byte of it is lost, and
    // none is read in two ways.
    let (same, _) = project(raw, |_, _, row| Ok(Answer::Carried(row.to_owned())))?;
    if same != raw {
        return Err(877.into());
    }
    let (table, left) = project(raw, |store, key, row| answer(store, key, row, addresses))?;
    readable(&table)?;
    Ok((table, left))
}

/// Project each current and prior action under an authenticated account map.
/// Reject any set that Core cannot parse and reproduce byte-for-byte.
///
/// A trigger that cannot be converted and that is not one of the network itself is left out in
/// both images. [`archived`] names it.
///
/// # Errors
///
/// The code of the first refusal, with the trigger and its owner if it is about one. 850 to 859,
/// 861, 866 to 877 and 902: a table or an action in another form, or an account table that cannot
/// be right. Every code of [`reason`] with a trigger: that one is of the network itself.
pub(super) fn convert(raw: &str, addresses: &BTreeMap<String, String>) -> Result<String, Refusal> {
    converted(raw, addresses).map(|(table, _)| table)
}

/// The triggers that stay in the archive, for the collection of all such rows.
///
/// The key is the store, a slash and the ID. The digest is over the action alone, in both
/// images. The entry of `ids` and the program of a trigger are not named again.
///
/// # Errors
///
/// The refusal of [`convert`].
pub(super) fn archived(old: &Old<'_>) -> Result<Vec<Archived>, Vec<String>> {
    old.world
        .get("triggers")
        .ok_or_else(|| Refusal::from(1103))
        .and_then(|raw| converted(raw, old.addresses))
        .map(|(_, left)| left)
        .map_err(|refusal| vec![refusal.to_string()])
}

#[path = "triggers/filters.rs"]
pub(super) mod filters;
#[path = "triggers/instructions.rs"]
mod instructions;
#[path = "triggers/report.rs"]
pub(super) mod report;
#[cfg(test)]
#[path = "triggers/tests.rs"]
mod tests;
