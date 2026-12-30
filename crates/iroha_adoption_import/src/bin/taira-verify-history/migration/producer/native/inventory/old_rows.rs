//! The rows that any account can leave behind, read from the old State a second time.
//!
//! Anybody could open an escrow, register an item or start a call on the original network. The
//! converter answers each of these rows with its own rules, in `open_rows`. This reader has other
//! rules for the same tables, written from the layouts of the old release, and calls none of
//! those. It computes every row that the converted State must hold and compares all members of
//! it. So a member that one of the two lists forgot makes them differ.
//!
//! A row that does not go on must hold no money. This reader checks that on the old row alone,
//! and it lists the row with its digest. The conversion compares the list with its own.
//!
//! Two things are left to this release. Its types read the converted tables, so they also know
//! the order of the movements in a receipt. And it says itself which hidden functions and which
//! identifier rules it can run, because it asks again when it opens the State. An escrow that holds
//! less than it owes is counted and not refused: the owner of a definition could make one and
//! stop the cut, and the converted State holds the same balance.

use super::{
    ArchivedRow, DOMAINS, OPEN, Parts, Refusal, Table,
    old_stakes::rows as texts,
    parts, same,
    source::{Names, images},
};
use iroha_core::{
    smartcontracts::isi::ram_lfe::validate_program_policy_for_chain,
    state::taira_successor::cold::opens_with_identifier_policy,
};
use iroha_data_model::{
    bond::BondRecordingCursor,
    identifier::{IdentifierPolicy, IdentifierPolicyId},
    ram_lfe::RamLfeProgramPolicy,
    sumeragi_finality::pq::TAIRA_CHAIN_ID_V1,
};
use iroha_model_base::chain::ChainId;
use iroha_primitives::numeric::Quantity;
use norito::json::{self, JsonDeserialize, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The account in the key of a row.
#[derive(Clone, Copy)]
pub(super) enum Key {
    /// The key names none.
    Plain,
    /// The key is an address, or a name of the author, `$` and an address.
    Text,
    /// The key is an address, `/` and a name of the author.
    First,
    /// The key is the name of a balance.
    Balance,
    /// The key is a JSON document.
    Document,
}

/// One more step for a row with the new IDs. `None`: the row has another form.
type Step = fn(&Names<'_>, &mut Value) -> Option<()>;

/// Where the rows of a table name accounts. A member counts at any depth.
#[derive(Clone, Copy)]
pub(super) struct Rule {
    pub(super) table: &'static str,
    pub(super) key: Key,
    /// Members that hold an address, or a list of them.
    pub(super) accounts: &'static [&'static str],
    /// Members that hold the name of a balance: definition, `#` and an address.
    pub(super) balances: &'static [&'static str],
    /// Members whose content the author chose. Nothing in them changes, also not an address.
    pub(super) chosen: &'static [&'static str],
    /// Members that hold a set of accounts. Its order follows from their IDs.
    pub(super) sets: &'static [&'static str],
    pub(super) more: Option<Step>,
}

/// A table with addresses in one or more members, and with none in its keys.
pub(super) const fn plain(
    table: &'static str,
    accounts: &'static [&'static str],
    chosen: &'static [&'static str],
) -> Rule {
    Rule {
        table,
        key: Key::Plain,
        accounts,
        balances: &[],
        chosen,
        sets: &[],
        more: None,
    }
}

const ESCROWS: Rule = plain(
    "asset_escrows",
    &[
        "attestor",
        "buyer",
        "custody",
        "release_authority",
        "resolver",
        "seller",
    ],
    &["predicate"],
);
const ITEMS: Rule = plain("nfts", &["owned_by"], &["content"]);
const LOTS: Rule = plain("rwas", &["controller_accounts", "owned_by"], &["metadata"]);
const AGENDA: Rule = plain("ministry_agenda_proposals", &["authority"], &["proposal"]);
const PINS: Rule = Rule {
    key: Key::Text,
    ..plain("musubi_pin_outbox_high_waters", &["pin_authority"], &[])
};
const REPOS: Rule = Rule {
    balances: &["cash_source", "collateral_custody_asset"],
    ..plain(
        "repo_agreements",
        &["counterparty", "custodian", "initiator"],
        &["metadata"],
    )
};
const RECEIPTS: Rule = Rule {
    key: Key::Text,
    balances: &["destination", "source"],
    ..plain("settlement_receipts", &["authority"], &["metadata"])
};
const BONDS: Rule = Rule {
    balances: &["after_asset"],
    more: Some(restart),
    ..plain(
        "bonds",
        &["issuer", "paying_agent", "vault"],
        &["identifiers"],
    )
};
const ENTITLEMENTS: Rule = Rule {
    key: Key::Document,
    ..plain("bond_entitlements", &["holder"], &[])
};
const PROGRAMS: Rule = plain("ram_lfe_program_policies", &["owner"], &["note"]);
const POLICIES: Rule = plain("identifier_policies", &["owner"], &["note"]);
const CLAIMS: Rule = plain("identifier_claims", &["account_id"], &[]);
/// No row of these five tables goes on.
const GAMES: Rule = plain("game_sessions", &[], &[]);
const HELD: Rule = plain("nft_custody_records", &[], &[]);
const LEASES: Rule = plain("vpn_leases", &[], &[]);
const UPLOADS: [Rule; 2] = [
    plain("contract_code_uploads", &[], &[]),
    plain("contract_code_upload_chunks", &[], &[]),
];

const DOMAIN: Rule = plain(DOMAINS, &["owned_by"], &["metadata"]);
/// Names in the metadata of a domain that belong to calls and their relays.
const CALLS: [&str; 3] = ["kaigi__", "kaigi_relay__", "kaigi_relay_feedback__"];
/// The relays that the owner of a domain allows.
const RELAYS: &str = "kaigi_relay_allowlist";
const ALLOWED: Rule = plain(DOMAINS, &["allowed_relays"], &[]);

impl Rule {
    /// The row with the new ID of each account.
    fn members(&self, names: &Names<'_>, row: &Value) -> Option<Value> {
        let id = |old: &Value| Some(Value::String(names.of(old.as_str()?)?));
        Some(match row {
            Value::Object(members) => {
                let mut renamed = json::Map::new();
                for (name, value) in members {
                    let name = name.as_str();
                    let value = if self.chosen.contains(&name) || *value == Value::Null {
                        value.clone()
                    } else if self.accounts.contains(&name) {
                        match value {
                            Value::Array(list) => {
                                Value::Array(list.iter().map(id).collect::<Option<_>>()?)
                            }
                            one => id(one)?,
                        }
                    } else if let (true, Some(old)) =
                        (self.balances.contains(&name), value.as_str())
                    {
                        // The definition has another form than an address.
                        let new = names.text(old);
                        if new == old {
                            return None;
                        }
                        Value::String(new)
                    } else {
                        self.members(names, value)?
                    };
                    renamed.insert(name.to_owned(), value);
                }
                Value::Object(renamed)
            }
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| self.members(names, item))
                    .collect::<Option<_>>()?,
            ),
            other => other.clone(),
        })
    }

    /// The key of the row in the converted State.
    fn key(&self, names: &Names<'_>, old: &str) -> Option<String> {
        match self.key {
            Key::Plain => Some(old.to_owned()),
            Key::Text => {
                // The name before the last `$` can look like an address too.
                let (name, owner) = old.split_at(old.rfind('$').map_or(0, |at| at + 1));
                Some(format!("{name}{}", names.of(owner)?))
            }
            Key::First => {
                let (owner, name) = old.split_once('/')?;
                Some(format!("{}/{name}", names.of(owner)?))
            }
            Key::Balance => {
                let new = names.text(old);
                (new != old).then_some(new)
            }
            Key::Document => {
                let document: Value = json::from_str(old).ok()?;
                json::to_json(&self.members(names, &document)?).ok()
            }
        }
    }

    /// The key of a converted row, in the form that [`Self::key`] returns.
    fn converted_key(&self, key: String) -> Option<String> {
        match self.key {
            Key::Document => json::to_json(&json::from_str::<Value>(&key).ok()?).ok(),
            _ => Some(key),
        }
    }

    /// Sort each set of accounts, at any depth.
    fn sort_sets(&self, row: &mut Value) {
        match row {
            Value::Object(members) => {
                for (name, value) in members.iter_mut() {
                    let name = name.as_str();
                    if self.chosen.contains(&name) {
                        continue;
                    }
                    if let (true, Value::Array(set)) = (self.sets.contains(&name), &mut *value) {
                        set.sort_by_cached_key(|item| json::to_json(item).unwrap_or_default());
                    }
                    self.sort_sets(value);
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| self.sort_sets(item)),
            _ => {}
        }
    }

    /// Sort the lists whose order follows from the IDs of the accounts. Both States get this
    /// order.
    fn sort(&self, row: &mut Value) {
        if !self.sets.is_empty() {
            self.sort_sets(row);
        }
        let path: &[&str] = match self.table {
            "settlement_receipts" => &["details", "value", "movements"],
            DOMAINS => &["metadata", RELAYS, "allowed_relays"],
            _ => return,
        };
        let list = path
            .iter()
            .try_fold(row, |row, name| row.as_object_mut()?.get_mut(*name));
        if let Some(Value::Array(items)) = list {
            items.sort_by_cached_key(|item| json::to_json(item).unwrap_or_default());
        }
    }
}

/// One row: its exact text and its members.
struct Row {
    text: String,
    members: Value,
}

impl Row {
    fn read(text: String) -> Option<Self> {
        let members = json::from_str(&text).ok()?;
        Some(Self { text, members })
    }
}

/// The rows after A, and the rows that A changed as they were before A.
struct Rows {
    now: Vec<(String, Row)>,
    undo: Vec<(String, Option<Row>)>,
}

fn read(world: &Parts<'_>, table: &'static str) -> Result<Rows, Refusal> {
    let former = |text: String| {
        if text == "null" {
            return Some(None);
        }
        let row = parts(&text).ok()?;
        let (1, Some(value)) = (row.len(), row.get("value")) else {
            return None;
        };
        Some(Some(Row::read(value.to_string())?))
    };
    let read = || {
        let [now, undo] = texts(world.get(table)?)?;
        Some(Rows {
            now: now
                .into_iter()
                .map(|(key, text)| Some((key, Row::read(text)?)))
                .collect::<Option<_>>()?,
            undo: undo
                .into_iter()
                .map(|(key, text)| Some((key, former(text)?)))
                .collect::<Option<_>>()?,
        })
    };
    read().ok_or_else(|| Refusal::form(table))
}

type Members = Table<String, Value>;

/// The rows of a table of the converted State.
fn converted(world: &Parts<'_>, rule: &Rule) -> Result<Members, Refusal> {
    let form = || Refusal::form(rule.table);
    let rows = read(world, rule.table)?;
    let mut table = Members {
        now: BTreeMap::new(),
        before: BTreeMap::new(),
    };
    for (key, mut row) in rows.now {
        rule.sort(&mut row.members);
        let key = rule.converted_key(key).ok_or_else(form)?;
        if table.now.insert(key, row.members).is_some() {
            return Err(form());
        }
    }
    for (key, row) in rows.undo {
        let key = rule.converted_key(key).ok_or_else(form)?;
        let former = row.map(|mut row| {
            rule.sort(&mut row.members);
            row.members
        });
        if former.is_none() && !table.now.contains_key(&key) {
            // Neither there before A nor there now: no change.
            continue;
        }
        if table.before.insert(key, former).is_some() {
            return Err(form());
        }
    }
    Ok(table)
}

fn member<T: JsonDeserialize>(row: &Value, name: &str) -> Option<T> {
    json::from_value(row.get(name)?.clone()).ok()
}

/// Whether each item of a list of the row is finished.
fn each(row: &Value, list: &str, finished: impl Fn(&Value) -> bool) -> bool {
    matches!(row.get(list), Some(Value::Array(items)) if items.iter().all(finished))
}

/// Whether a member is there and is not `null`.
fn given(row: &Value, name: &str) -> bool {
    row.get(name).is_some_and(|value| *value != Value::Null)
}

/// Start each list of holders again that stopped inside the balances, and return the numbers of
/// its payments. The list goes through the balances in the order of their names, and the new
/// IDs have another order.
fn restarted(bond: &mut Value) -> Option<BTreeSet<u64>> {
    let mut again = BTreeSet::new();
    let state = bond.as_object_mut()?.get_mut("state")?;
    let Value::Array(payments) = state.as_object_mut()?.get_mut("cashflows")? else {
        return None;
    };
    for payment in payments {
        let cursor = payment.get("recording")?;
        let holders = cursor.get("phase").and_then(Value::as_str) == Some("Holders");
        if !(holders && given(cursor, "after_asset")) {
            continue;
        }
        again.insert(member(payment.get("terms")?, "index")?);
        let nothing = json::to_value(&Quantity::zero()).ok()?;
        let payment = payment.as_object_mut()?;
        for (name, value) in [
            (
                "recording",
                json::to_value(&BondRecordingCursor::start()).ok()?,
            ),
            ("holders", Value::from(0u64)),
            ("entitled_units", nothing.clone()),
            ("amount_due", nothing),
        ] {
            *payment.get_mut(name)? = value;
        }
    }
    Some(again)
}

fn restart(_: &Names<'_>, bond: &mut Value) -> Option<()> {
    restarted(bond).map(|_| ())
}

/// What the comparison of these tables found.
#[derive(Default)]
pub(super) struct Found {
    /// The rows after A that go on.
    pub(super) carried: usize,
    /// Every row that does not go on.
    pub(super) archived: BTreeSet<ArchivedRow>,
    /// Escrows with less in custody than they still owe, in both States.
    pub(super) short: usize,
}

/// Whether an old row stays in the archive: its image (`true` before A), its key and its
/// members. `None`: it holds something, or it cannot be read, so it must not stay there.
type Archives<'f> = &'f dyn Fn(bool, &str, &Value) -> Option<bool>;

pub(super) struct Reader<'a> {
    old: &'a Parts<'a>,
    new: &'a Parts<'a>,
    names: &'a Names<'a>,
    pub(super) found: Found,
}

impl<'a> Reader<'a> {
    pub(super) fn new(old: &'a Parts<'a>, new: &'a Parts<'a>, names: &'a Names<'a>) -> Self {
        Self {
            old,
            new,
            names,
            found: Found::default(),
        }
    }

    fn archive(
        &mut self,
        table: &'static str,
        key: &str,
        undo: bool,
        text: &str,
    ) -> Result<(), Refusal> {
        let row = ArchivedRow::gone(table, key, undo, text);
        if self.found.archived.insert(row) {
            Ok(())
        } else {
            Err(Refusal::form(table))
        }
    }

    /// The converted form of a row that goes on.
    fn row(&self, rule: &Rule, old: &Value) -> Option<Value> {
        let mut row = rule.members(self.names, old)?;
        if let Some(more) = rule.more {
            more(self.names, &mut row)?;
        }
        rule.sort(&mut row);
        Some(row)
    }

    /// Compute the converted rows of a table and compare them with the target.
    pub(super) fn table(&mut self, rule: &Rule, archives: Archives<'_>) -> Result<(), Refusal> {
        let differs = || Refusal::new(OPEN, rule.table);
        let old = read(self.old, rule.table)?;
        let mut expected = Members {
            now: BTreeMap::new(),
            before: BTreeMap::new(),
        };
        let mut left = BTreeSet::new();
        for (key, row) in &old.now {
            if archives(false, key, &row.members).ok_or_else(differs)? {
                self.archive(rule.table, key, false, &row.text)?;
                left.insert(key);
                continue;
            }
            let new = rule.key(self.names, key).ok_or_else(differs)?;
            let row = self.row(rule, &row.members).ok_or_else(differs)?;
            if expected.now.insert(new, row).is_some() {
                return Err(differs());
            }
            self.found.carried += 1;
        }
        for (key, row) in &old.undo {
            if left.contains(key) {
                continue;
            }
            let mut former = None;
            if let Some(row) = row {
                if archives(true, key, &row.members).ok_or_else(differs)? {
                    self.archive(rule.table, key, true, &row.text)?;
                } else {
                    former = Some(self.row(rule, &row.members).ok_or_else(differs)?);
                }
            }
            let new = rule.key(self.names, key).ok_or_else(differs)?;
            if former.is_none() && !expected.now.contains_key(&new) {
                continue;
            }
            if expected.before.insert(new, former).is_some() {
                return Err(differs());
            }
        }
        same(&expected, &converted(self.new, rule)?, OPEN, rule.table)
    }

    /// Bonds, and the claims of their holders to each payment.
    fn bonds(&mut self) -> Result<(), Refusal> {
        self.table(&BONDS, &|_, _, _| Some(false))?;
        let old = read(self.old, BONDS.table)?;
        let again = |bond: &Row| restarted(&mut bond.members.clone()).unwrap_or_default();
        let now: BTreeMap<_, _> = old.now.iter().map(|(key, row)| (key, again(row))).collect();
        let mut before = now.clone();
        for (key, row) in &old.undo {
            before.insert(key, row.as_ref().map(again).unwrap_or_default());
        }
        self.table(&ENTITLEMENTS, &|undo, _, row| {
            let id = row.get("id")?;
            let (bond, payment): (String, u64) = (member(id, "bond")?, member(id, "index")?);
            let bonds = if undo { &before } else { &now };
            let again = bonds.get(&bond);
            Some(again.is_some_and(|payments| payments.contains(&payment)))
        })
    }

    /// Games and their items. This release has other rules for a game, so none goes on.
    fn games(&mut self) -> Result<(), Refusal> {
        let nothing = |row: &Value, name: &str| {
            member::<Quantity>(row, name).is_some_and(|amount| amount.is_zero())
        };
        self.table(&GAMES, &|_, _, game| {
            let finished = nothing(game, "liability")
                && each(game, "payout_claims", |claim| nothing(claim, "remaining"))
                && each(game, "item_stakes", |item| {
                    item.get("claimed") == Some(&Value::Bool(true))
                })
                && each(game, "resources", |item| given(item, "released_at_height"));
            finished.then_some(true)
        })?;
        // A returned item must refer to a game present at the cut.
        let archived = self.found.archived.iter();
        let games: BTreeSet<String> = archived
            .filter(|row| row.table == GAMES.table && !row.undo)
            .map(|row| row.key.clone())
            .collect();
        self.table(&HELD, &|_, _, item| {
            let purpose = item.get("purpose")?.get("kind")?.as_str()?;
            let game = item.get("reservation_id")?.as_str()?;
            (purpose != "sale" && games.contains(game) && given(item, "released_to"))
                .then_some(true)
        })
    }

    /// Hidden functions, the identifier rules that need them, and the claims under the rules.
    ///
    /// The present rows of the old State decide for both images. This release itself says which
    /// functions and rules it can run, because it checks each of them again when it opens a
    /// State. A function or a rule that it can run may not stay in the archive.
    fn identifiers(&mut self) -> Result<(), Refusal> {
        let (names, chain) = (self.names, ChainId::from(TAIRA_CHAIN_ID_V1));
        let program = |row: &Value| {
            let policy: RamLfeProgramPolicy =
                json::from_value(PROGRAMS.members(names, row)?).ok()?;
            validate_program_policy_for_chain(&policy, &chain).ok()?;
            Some(policy)
        };
        let old = read(self.old, PROGRAMS.table)?;
        let programs: BTreeMap<_, _> = old
            .now
            .iter()
            .filter_map(|(_, row)| program(&row.members))
            .map(|program| (program.program_id.clone(), program))
            .collect();
        let policy = |row: &Value| {
            let policy: IdentifierPolicy = json::from_value(POLICIES.members(names, row)?).ok()?;
            let program = programs.get(&policy.program_id)?;
            opens_with_identifier_policy(&policy, Some(program)).then_some(policy.id)
        };
        let old = read(self.old, POLICIES.table)?;
        let policies: BTreeSet<_> = old
            .now
            .iter()
            .filter_map(|(_, row)| policy(&row.members))
            .collect();
        self.table(&PROGRAMS, &|_, _, row| Some(program(row).is_none()))?;
        self.table(&POLICIES, &|_, _, row| Some(policy(row).is_none()))?;
        self.table(&CLAIMS, &|_, _, row| {
            let policy: IdentifierPolicyId = member(row, "policy_id")?;
            Some(!policies.contains(&policy))
        })
    }

    /// A domain without the calls in its metadata, and the text of each call with its name.
    fn domain(&self, old: &Value) -> Option<(Value, Vec<(String, String)>)> {
        let mut row = DOMAIN.members(self.names, old)?;
        let Value::Object(metadata) = row.as_object_mut()?.get_mut("metadata")? else {
            return None;
        };
        if let Some(relays) = metadata.get_mut(RELAYS) {
            *relays = ALLOWED.members(self.names, relays)?;
        }
        let mut calls = Vec::new();
        for (name, call) in &*metadata {
            if CALLS.iter().any(|kind| name.starts_with(kind)) {
                calls.push((name.clone(), json::to_json(call).ok()?));
            }
        }
        for (name, _) in &calls {
            metadata.remove(name);
        }
        DOMAIN.sort(&mut row);
        Some((row, calls))
    }

    /// Every member of every domain, also of those without a call.
    fn domains(&mut self) -> Result<(), Refusal> {
        let differs = || Refusal::new(OPEN, DOMAINS);
        let old = read(self.old, DOMAINS)?;
        let mut expected = Members {
            now: BTreeMap::new(),
            before: BTreeMap::new(),
        };
        let now = old.now.iter().map(|(key, row)| (false, key, Some(row)));
        let undo = old.undo.iter().map(|(key, row)| (true, key, row.as_ref()));
        for (undo, key, row) in now.chain(undo) {
            let new = if let Some(row) = row {
                let (domain, calls) = self.domain(&row.members).ok_or_else(differs)?;
                for (name, call) in calls {
                    self.archive(DOMAINS, &format!("{key}/{name}"), undo, &call)?;
                }
                Some(domain)
            } else {
                None
            };
            let twice = match (undo, new) {
                (false, Some(domain)) => expected.now.insert(key.clone(), domain).is_some(),
                (true, None) if !expected.now.contains_key(key) => false,
                (_, former) => expected.before.insert(key.clone(), former).is_some(),
            };
            if twice {
                return Err(differs());
            }
        }
        same(&expected, &converted(self.new, &DOMAIN)?, OPEN, DOMAINS)
    }

    /// Count the escrows that hold less than they owe. The comparison of the balances has shown
    /// that each custody account has the same money in both States.
    fn escrows(&mut self) -> Result<(), Refusal> {
        self.table(&ESCROWS, &|_, _, _| Some(false))?;
        let old = read(self.old, ESCROWS.table)?;
        if old.now.is_empty() {
            return Ok(());
        }
        let [balances, _] = images(self.old, "assets")?;
        let short = |row: &Value| {
            let owed: Quantity = member(row, "remaining_amount")?;
            let definition = row.get("asset_definition")?.as_str()?;
            let own = format!("{definition}#{}", row.get("custody")?.as_str()?);
            let mut held = Quantity::zero();
            // A balance of one data space has its name behind the account.
            let names = balances.range(own.clone()..);
            for (_, balance) in names.take_while(|(name, _)| name.starts_with(&own)) {
                let balance: Quantity = json::from_value(balance.clone()).ok()?;
                held = held.checked_add(&balance).ok()?;
            }
            Some(held < owed)
        };
        for (_, row) in &old.now {
            let short = short(&row.members).ok_or(Refusal::form(ESCROWS.table))?;
            self.found.short += usize::from(short);
        }
        Ok(())
    }
}

/// Compare every table with rows that any account can leave behind, in both images.
///
/// # Errors
///
/// 1765: a row differs, is missing or is new, or an old row that is missing still holds
/// something. 1761: a table is missing or has another form.
pub(super) fn compare(
    old: &Parts<'_>,
    new: &Parts<'_>,
    names: &Names<'_>,
) -> Result<Found, Refusal> {
    let mut reader = Reader::new(old, new, names);
    reader.escrows()?;
    for rule in [ITEMS, LOTS, AGENDA, PINS, REPOS, RECEIPTS] {
        reader.table(&rule, &|_, _, _| Some(false))?;
    }
    reader.bonds()?;
    reader.games()?;
    reader.identifiers()?;
    reader.table(&LEASES, &|_, _, lease| {
        let status = lease.get("status")?.get("status")?.as_str()?;
        matches!(status, "Settled" | "Refunded").then_some(true)
    })?;
    for rule in UPLOADS {
        reader.table(&rule, &|_, _, _| Some(true))?;
    }
    reader.domains()?;
    Ok(reader.found)
}
