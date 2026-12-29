//! Carry, archive or refuse the rows that any account of the original network can leave behind.
//!
//! The network is public. Anybody can open an escrow, issue a bond, register an NFT or start a
//! call there, and most of these rows can never be removed. So every such row gets one answer:
//!
//! - **carry**: the members that hold an account get the ID of the published rule, and the typed
//!   reader of this release then reads the whole table;
//! - **archive**: the row holds no money and no right that still counts. The new State does not
//!   have it. The original store keeps it, and the list of [`Archived`] rows names it;
//! - **refuse**: the row still holds money that this release could not give back. The refusal
//!   names the row, its owner and the act that ends it on the original network.
//!
//! Only members that the schema types as an account or a balance change. Names, notes, metadata,
//! agenda texts, attested values and evidence hashes are the words of their authors: they stay
//! byte for byte, also where one equals an address. An undo row follows the answer for its key in
//! the present image. Refusals are numeric or name public keys of the ledger, never a secret.

use super::{TAIRA_DISCRIMINANT, hash, identities::unlisted, reconstruct::Parts};
use iroha_core::{
    smartcontracts::isi::ram_lfe::validate_program_policy_for_chain, state::taira_successor::cold,
};
use iroha_data_model::{
    account::{AccountClass, AccountId, address::ChainDiscriminantGuard},
    asset::{ASSET_ISSUER_USAGE_POLICY_METADATA_KEY, AssetId},
    bond::BondEntitlementId,
    identifier::{IdentifierPolicy, IdentifierPolicyId},
    kaigi::KaigiRelayAllowlist,
    ram_lfe::{RamLfeProgramId, RamLfeProgramPolicy},
    sumeragi_finality::pq::TAIRA_CHAIN_ID_V1,
};
use iroha_model_base::chain::ChainId;
use iroha_primitives::numeric::Quantity;
use norito::json::{self, JsonDeserialize, Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

type Checked<T> = Result<T, u32>;
type Addresses = BTreeMap<String, String>;
type Rows<'a> = BTreeMap<String, &'a str>;

const MALFORMED: &str = "the row does not have the form of the original release";

/// Tables of this module whose row exists only if its owner signed for it: whoever uploads,
/// plays, leases, registers a rule or gives an item to a game does it himself.
///
/// In every other table somebody else can write the owner: the host of a call in the free
/// metadata of a domain, the holder of a bond to whom anybody can send units, the account of a
/// claim that the owner of the identifier rule enters. A new table belongs to these until
/// somebody has read who writes its rows.
const SIGNED: [&str; 7] = [
    "contract_code_upload_chunks",
    "contract_code_uploads",
    "game_sessions",
    "identifier_policies",
    "nft_custody_records",
    "ram_lfe_program_policies",
    "vpn_leases",
];

/// Something that stays in the archive, or that goes on and has no use any more. The original
/// store keeps it in both cases.
///
/// This is the one form for all modules of the conversion. A module hands its rows to the
/// collection in `reconstruct` and prints none itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Archived {
    pub table: &'static str,
    pub key: String,
    /// The accounts of the row in their old form.
    pub owner: String,
    /// One of a few fixed texts. It holds nothing from the row.
    pub why: &'static str,
    /// Whether the original network checked the signature of `owner` for this row. It is `false`
    /// if somebody else can write the owner, so nobody can hide a row behind foreign names.
    pub signed: bool,
    /// The row exists only before the last block. It is gone in the present image, or it has
    /// changed there and goes on in its present form.
    pub undo: bool,
    /// [`Self::digest`] of the row.
    pub sha256: String,
    /// The new State has this row too. The list only says that nobody can use it there.
    pub kept: bool,
    /// Values of the row that a person needs, as `name=value`. Empty if there are none.
    pub detail: String,
}

impl Archived {
    /// SHA-256 of a row exactly as the original store has it: its JSON text in the snapshot.
    pub(super) fn digest(raw: &str) -> String {
        hex::encode(hash(raw.as_bytes()))
    }
}

/// A row that stops the conversion, in words for the operators.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Refusal {
    pub code: u32,
    pub table: &'static str,
    pub key: String,
    pub about: String,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            code,
            table,
            key,
            about,
        } = self;
        write!(f, "{code} in {table}, row {key}: {about}")
    }
}

/// The answers for all tables.
#[derive(Debug, Default)]
pub(super) struct Outcome {
    /// The tables that changed, in the storage form of this release. Every other table of this
    /// module has no row, or, for `domains`, nothing to change: its bytes stay as they are.
    pub tables: BTreeMap<&'static str, String>,
    pub archived: Vec<Archived>,
    pub refused: Vec<Refusal>,
}

/// One table of the original store. An undo row is `None` if its key did not exist before.
struct Table<'a> {
    now: Rows<'a>,
    before: BTreeMap<String, Option<&'a str>>,
}

/// How the text of a key holds its account.
#[derive(Clone, Copy)]
enum Key {
    /// Not at all.
    Plain,
    /// The key is the account.
    Account,
    /// `reference$address`.
    Settlement,
    /// A document with the member `holder`.
    Entitlement,
}

/// Where a table holds accounts. A step `*` stands for every item of a list. A member that is
/// missing here cannot pass: the typed reader refuses its old address.
struct Rule {
    table: &'static str,
    key: Key,
    /// Whose row it is, for the printed lists.
    owner: &'static str,
    /// The member with the protocol account that holds the money or the item.
    custody: Option<&'static str>,
    accounts: &'static [&'static str],
    assets: &'static [&'static str],
}

const ESCROWS: Rule = Rule {
    table: "asset_escrows",
    key: Key::Plain,
    owner: "seller",
    custody: Some("custody"),
    accounts: &[
        "seller",
        "buyer",
        "custody",
        "release_authority",
        "conditions.*.condition.value.attestor",
        "conditions.*.attestation.attestor",
        "resolution.resolver",
    ],
    assets: &[],
};
const BONDS: Rule = Rule {
    table: "bonds",
    key: Key::Plain,
    owner: "terms.issuer",
    custody: Some("vault"),
    accounts: &["vault", "terms.issuer", "terms.paying_agent"],
    assets: &["state.cashflows.*.recording.after_asset"],
};
const ENTITLEMENTS: Rule = Rule {
    table: "bond_entitlements",
    key: Key::Entitlement,
    owner: "id.holder",
    custody: None,
    accounts: &["id.holder"],
    assets: &[],
};
const NFTS: Rule = Rule {
    table: "nfts",
    key: Key::Plain,
    owner: "owned_by",
    custody: None,
    accounts: &["owned_by"],
    assets: &[],
};
const LOTS: Rule = Rule {
    table: "rwas",
    key: Key::Plain,
    owner: "owned_by",
    custody: None,
    accounts: &["owned_by", "controls.controller_accounts.*"],
    assets: &[],
};
const AGENDA: Rule = Rule {
    table: "ministry_agenda_proposals",
    key: Key::Plain,
    owner: "authority",
    custody: None,
    accounts: &["authority"],
    assets: &[],
};
const PINS: Rule = Rule {
    table: "musubi_pin_outbox_high_waters",
    key: Key::Account,
    owner: "pin_authority",
    custody: None,
    accounts: &["pin_authority"],
    assets: &[],
};
const REPOS: Rule = Rule {
    table: "repo_agreements",
    key: Key::Plain,
    owner: "initiator",
    custody: None,
    accounts: &["initiator", "counterparty", "custodian"],
    assets: &["cash_source", "collateral_custody_asset"],
};
const RECEIPTS: Rule = Rule {
    table: "settlement_receipts",
    key: Key::Settlement,
    owner: "authority",
    custody: None,
    accounts: &["authority"],
    assets: &[
        "details.value.delivery.source",
        "details.value.delivery.destination",
        "details.value.payment.source",
        "details.value.payment.destination",
        "details.value.primary.source",
        "details.value.primary.destination",
        "details.value.counter.source",
        "details.value.counter.destination",
        "details.value.movements.*.source",
        "details.value.movements.*.destination",
    ],
};
const PROGRAMS: Rule = Rule {
    table: "ram_lfe_program_policies",
    key: Key::Plain,
    owner: "owner",
    custody: None,
    accounts: &["owner"],
    assets: &[],
};
const POLICIES: Rule = Rule {
    table: "identifier_policies",
    key: Key::Plain,
    owner: "owner",
    custody: None,
    accounts: &["owner"],
    assets: &[],
};
const CLAIMS: Rule = Rule {
    table: "identifier_claims",
    key: Key::Plain,
    owner: "account_id",
    custody: None,
    accounts: &["account_id"],
    assets: &[],
};
const LEASES: Rule = Rule {
    table: "vpn_leases",
    key: Key::Plain,
    owner: "client_account_id",
    custody: Some("custody_account_id"),
    accounts: &[],
    assets: &[],
};
const GAMES: Rule = Rule {
    table: "game_sessions",
    key: Key::Plain,
    owner: "participants.*.account",
    custody: Some("custody"),
    accounts: &[],
    assets: &[],
};
const HELD: Rule = Rule {
    table: "nft_custody_records",
    key: Key::Plain,
    owner: "original_owner",
    custody: Some("custody"),
    accounts: &[],
    assets: &[],
};

/// What becomes of one row.
enum Fate {
    Carry,
    Archive(&'static str),
    Refuse(u32, String),
}

/// The image of a row: the present one, or the one before the last block.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Image {
    Now,
    Before,
}

/// Decides about one row, from its image, its key and its members.
type Decide<'f> = &'f dyn Fn(Image, &str, &Value) -> Checked<Fate>;

fn rows(input: &str) -> Checked<Rows<'_>> {
    let mut parser = json::Parser::new(input);
    let mut map = json::MapVisitor::new(&mut parser).map_err(|_| 1771u32)?;
    let mut rows = Rows::new();
    while let Some(key) = map.next_key().map_err(|_| 1771u32)? {
        let key = key.as_str().to_owned();
        let row = map
            .parse_value_with_parser(|p| {
                p.skip_ws();
                let start = p.position();
                p.skip_value_lexical()?;
                Ok(&input[start..p.position()])
            })
            .map_err(|_| 1771u32)?;
        if rows.insert(key, row).is_some() {
            return Err(1771);
        }
    }
    map.finish().map_err(|_| 1771u32)?;
    parser.skip_ws();
    if parser.position() != input.len() {
        return Err(1771);
    }
    Ok(rows)
}

fn split(raw: &str) -> Checked<Table<'_>> {
    let mut images = rows(raw)?;
    let now = rows(images.remove("blocks").ok_or(1771u32)?)?;
    let undo = rows(images.remove("revert").ok_or(1771u32)?)?;
    if !images.is_empty() {
        return Err(1771);
    }
    let mut before = BTreeMap::new();
    for (key, row) in undo {
        let row = if row == "null" {
            None
        } else {
            let mut wrapper = rows(row)?;
            let value = wrapper.remove("value").ok_or(1771u32)?;
            if !wrapper.is_empty() {
                return Err(1771);
            }
            Some(value)
        };
        before.insert(key, row);
    }
    Ok(Table { now, before })
}

fn table<'a>(world: &'a Parts<'_>, name: &str) -> Checked<Table<'a>> {
    let raw: &'a str = world.get(name).ok_or(1770u32)?;
    split(raw)
}

fn row(raw: &str) -> Checked<Value> {
    json::from_str(raw).map_err(|_| 1772)
}

fn typed<T: JsonDeserialize>(v: &Value) -> Checked<T> {
    json::from_value(v.clone()).map_err(|_| 1772)
}

/// A member of a row. An absent member and `null` are the same: there is no value.
fn member<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    v.as_object()?
        .get(name)
        .filter(|value| !matches!(value, Value::Null))
}

fn text<'a>(v: &'a Value, name: &str) -> Checked<&'a str> {
    member(v, name).and_then(Value::as_str).ok_or(1772)
}

/// The variant of a tagged value such as `{"kind":"lobby","value":null}`.
fn variant<'a>(v: &'a Value, name: &str, tag: &str) -> Checked<&'a str> {
    text(member(v, name).ok_or(1772u32)?, tag)
}

fn all(v: &Value, list: &str, holds: impl Fn(&Value) -> bool) -> Checked<bool> {
    match v.as_object().and_then(|row| row.get(list)) {
        Some(Value::Array(items)) => Ok(items.iter().all(holds)),
        _ => Err(1772),
    }
}

/// A member at the end of a path of members.
fn inner<'a>(mut v: &'a mut Value, path: &[&str]) -> Option<&'a mut Value> {
    for step in path {
        v = v.as_object_mut()?.get_mut(*step)?;
    }
    Some(v)
}

/// Give every text at `path` to `change` and keep its answer. A member that is absent or `null`
/// names nobody.
fn visit(
    v: &mut Value,
    path: &[&str],
    change: &mut dyn FnMut(&str) -> Checked<String>,
) -> Checked<()> {
    let Some((step, rest)) = path.split_first() else {
        match v {
            Value::Null => {}
            Value::String(old) => *old = change(old)?,
            _ => return Err(1773),
        }
        return Ok(());
    };
    match v {
        Value::Null => Ok(()),
        Value::Array(items) if *step == "*" => items
            .iter_mut()
            .try_for_each(|item| visit(item, rest, change)),
        Value::Object(members) if *step != "*" => match members.get_mut(*step) {
            Some(inner) => visit(inner, rest, change),
            None => Ok(()),
        },
        _ => Err(1773),
    }
}

fn at(v: &mut Value, path: &str, change: &mut dyn FnMut(&str) -> Checked<String>) -> Checked<()> {
    visit(v, &path.split('.').collect::<Vec<_>>(), change)
}

/// The old addresses at `path`, for the printed lists.
fn owners(v: &Value, path: &str) -> String {
    let mut found = Vec::new();
    let mut copy = v.clone();
    // A row with another shape is refused elsewhere. Here it only has no owner to print.
    let _ = at(&mut copy, path, &mut |old| {
        found.push(old.to_owned());
        Ok(old.to_owned())
    });
    found.join(", ")
}

/// The new ID of an account that a row names. The accounts, contracts and custody rows of the
/// State come first, then the known protocol accounts, then the published rule.
fn named(addresses: &Addresses, old: &str) -> Checked<String> {
    match addresses.get(old) {
        Some(new) => Ok(new.clone()),
        None => Ok(unlisted(old)?.to_string()),
    }
}

/// `definition#address` or `definition#address#scope`. Only the address changes.
fn balance(addresses: &Addresses, old: &str) -> Checked<String> {
    let (definition, tail) = old.split_once('#').ok_or(1774u32)?;
    let account = tail.split('#').next().ok_or(1774u32)?;
    let new = format!(
        "{definition}#{}{}",
        named(addresses, account)?,
        &tail[account.len()..]
    );
    let parsed = new.parse::<AssetId>().map_err(|_| 1774u32)?;
    if parsed.canonical_literal() != new {
        return Err(1774);
    }
    Ok(new)
}

fn wrapped(row: Value) -> Value {
    Value::Object(Map::from([("value".to_owned(), row)]))
}

/// Start the list of holders of a record date again, if it stopped inside the balances.
///
/// The original release pages through the balances in the order of the old addresses. The new
/// addresses have another order, so the mark says nothing there. All units of the bond are frozen
/// while the list is open, so a list from the start gives every holder the same entitlement. It
/// starts with the next `RecordBondCashflow`, which anybody may send. A list that already pages
/// through the escrows keeps its place: escrow IDs do not change.
fn restarted(bond: &mut Value) -> Checked<BTreeSet<u64>> {
    let mut found = BTreeSet::new();
    let Some(Value::Array(flows)) = inner(bond, &["state", "cashflows"]) else {
        return Err(1772);
    };
    for flow in flows {
        let Some(mark) = member(flow, "recording") else {
            continue;
        };
        if text(mark, "phase")? != "Holders" || member(mark, "after_asset").is_none() {
            continue;
        }
        let index = member(flow, "terms")
            .and_then(|terms| member(terms, "index"))
            .and_then(Value::as_u64)
            .ok_or(1772u32)?;
        found.insert(index);
        let flow = flow.as_object_mut().ok_or(1772u32)?;
        let start = [
            ("phase", Value::String("Holders".to_owned())),
            ("after_asset", Value::Null),
            ("after_escrow", Value::Null),
        ];
        let zero = || Value::String("0".to_owned());
        for (name, value) in [
            (
                "recording",
                Value::Object(start.map(|(k, v)| (k.to_owned(), v)).into()),
            ),
            ("holders", Value::from(0u64)),
            ("entitled_units", zero()),
            ("amount_due", zero()),
        ] {
            *flow.get_mut(name).ok_or(1772u32)? = value;
        }
    }
    Ok(found)
}

/// Put the movements of an atomic settlement into the order of this release.
///
/// A receipt lists them strictly by source and receiver, and the reader refuses another order.
/// The new IDs have another order than the old addresses. No movement changes, and no reader
/// compares the list with the hash of the signed intent, which stays.
fn ordered(receipt: &mut Value) -> Checked<()> {
    let list = inner(receipt, &["details", "value", "movements"]);
    let Some(Value::Array(movements)) = list else {
        return Ok(());
    };
    let mut sorted = Vec::with_capacity(movements.len());
    for movement in std::mem::take(movements) {
        let place = |name| {
            text(&movement, name)?
                .parse::<AssetId>()
                .map_err(|_| 1774u32)
        };
        let order = (place("source")?, place("destination")?.account().clone());
        sorted.push((order, movement));
    }
    sorted.sort_by(|left, right| left.0.cmp(&right.0));
    *movements = sorted.into_iter().map(|(_, movement)| movement).collect();
    Ok(())
}

struct Work<'a> {
    world: &'a Parts<'a>,
    addresses: &'a Addresses,
    out: Outcome,
}

impl Work<'_> {
    fn refuse(&mut self, table: &'static str, key: &str, code: u32, about: String) {
        self.out.refused.push(Refusal {
            code,
            table,
            key: key.to_owned(),
            about,
        });
    }

    fn archive(&mut self, table: &'static str, place: (&str, Image), raw: &str, note: Note) {
        let (key, image) = place;
        self.out.archived.push(Archived {
            table,
            key: key.to_owned(),
            owner: note.owner,
            why: note.why,
            signed: SIGNED.contains(&table),
            undo: image == Image::Before,
            sha256: Archived::digest(raw),
            kept: false,
            detail: String::new(),
        });
    }

    fn rekeyed(&self, rule: &Rule, key: &str) -> Checked<String> {
        match rule.key {
            Key::Plain => Ok(key.to_owned()),
            Key::Account => named(self.addresses, key),
            Key::Settlement => {
                let (reference, owner) = key.split_once('$').ok_or(1778u32)?;
                Ok(format!("{reference}${}", named(self.addresses, owner)?))
            }
            Key::Entitlement => {
                let mut id: Value = json::from_str(key).map_err(|_| 1778u32)?;
                at(&mut id, "holder", &mut |old| named(self.addresses, old))?;
                // The document of a key has one spelling, with its members in a fixed order.
                let id: BondEntitlementId = json::from_value(id).map_err(|_| 1778u32)?;
                json::to_json(&id).map_err(|_| 1778)
            }
        }
    }

    /// Give each account of a row its new ID.
    fn renamed(&self, rule: &Rule, row: &mut Value) -> Checked<()> {
        if let Some(custody) = rule.custody {
            // `identities` derived this account from the row. It must never fall back to the
            // rule for ordinary accounts.
            let new = self.addresses.get(text(row, custody)?).ok_or(1776u32)?;
            let id = AccountId::parse_encoded(new).map_err(|_| 1776u32)?;
            if id.class() != AccountClass::Protocol {
                return Err(1776);
            }
        }
        for path in rule.accounts {
            at(row, path, &mut |old| named(self.addresses, old))?;
        }
        for path in rule.assets {
            at(row, path, &mut |old| balance(self.addresses, old))?;
        }
        Ok(())
    }

    /// Convert a row that goes on, and return its new key.
    fn carried(&self, rule: &Rule, key: &str, row: &mut Value) -> Checked<String> {
        if rule.table == BONDS.table {
            restarted(row)?;
        }
        self.renamed(rule, row)?;
        if rule.table == RECEIPTS.table {
            ordered(row)?;
        }
        self.rekeyed(rule, key)
    }

    /// The new key and row, or `None` if the row does not go on.
    fn answer(
        &mut self,
        rule: &Rule,
        place: (&str, Image),
        raw: &str,
        fate: Decide<'_>,
    ) -> Option<(String, Value)> {
        let (key, image) = place;
        let read = row(raw).and_then(|row| Ok((fate(image, key, &row)?, row)));
        let code = match read {
            Err(code) => code,
            Ok((Fate::Archive(why), row)) => {
                let owner = owners(&row, rule.owner);
                self.archive(rule.table, place, raw, Note { owner, why });
                return None;
            }
            Ok((Fate::Refuse(code, about), row)) => {
                let owner = owners(&row, rule.owner);
                self.refuse(rule.table, key, code, format!("{about} (owner: {owner})"));
                return None;
            }
            Ok((Fate::Carry, mut row)) => match self.carried(rule, key, &mut row) {
                Ok(key) => return Some((key, row)),
                Err(code) => code,
            },
        };
        self.refuse(rule.table, key, code, MALFORMED.to_owned());
        None
    }

    /// Answer every row of a table and put the rest together again.
    fn settle(&mut self, rule: &Rule, fate: Decide<'_>) -> Checked<()> {
        let table = table(self.world, rule.table)?;
        if table.now.is_empty() && table.before.is_empty() {
            return Ok(());
        }
        let refused = self.out.refused.len();
        let [mut now, mut before] = [Map::new(), Map::new()];
        let mut dropped = BTreeSet::new();
        for (key, raw) in &table.now {
            match self.answer(rule, (key, Image::Now), raw, fate) {
                Some((new, row)) => {
                    if now.insert(new, row).is_some() {
                        return Err(1777);
                    }
                }
                None => {
                    dropped.insert(key.as_str());
                }
            }
        }
        for (key, raw) in &table.before {
            if dropped.contains(key.as_str()) {
                continue;
            }
            let earlier = raw.and_then(|raw| self.answer(rule, (key, Image::Before), raw, fate));
            let (new, row) = match earlier {
                Some((new, row)) => (new, wrapped(row)),
                // There was no row before, or it does not go on although its present form does.
                None if raw.is_none() || table.now.contains_key(key) => {
                    (self.rekeyed(rule, key)?, Value::Null)
                }
                None => continue,
            };
            if before.insert(new, row).is_some() {
                return Err(1777);
            }
        }
        if self.out.refused.len() == refused {
            self.store(rule.table, now, before)?;
        }
        Ok(())
    }

    /// Read the converted rows with the types of this release and keep their storage form.
    fn store(&mut self, table: &'static str, now: Map, before: Map) -> Checked<()> {
        let rows = Value::Object(Map::from([
            ("blocks".to_owned(), Value::Object(now)),
            ("revert".to_owned(), Value::Object(before)),
        ]));
        let text = json::to_json(&rows).map_err(|_| 1779u32)?;
        match cold::open_table(table, &text) {
            Ok(native) => {
                self.out.tables.insert(table, native);
            }
            Err(error) => {
                let key = locate(&text).unwrap_or_default();
                let about = format!("this release cannot read the converted rows: {error}");
                self.refuse(table, &key, 1779, about);
            }
        }
        Ok(())
    }

    /// Leave out every row of a table. `owner` reads the old address from a key.
    fn leave(
        &mut self,
        name: &'static str,
        why: &'static str,
        owner: fn(&str) -> &str,
    ) -> Checked<()> {
        let table = table(self.world, name)?;
        if table.now.is_empty() && table.before.is_empty() {
            return Ok(());
        }
        let now = table.now.iter().map(|(key, raw)| (key, Image::Now, *raw));
        let gone = table
            .before
            .iter()
            .filter(|(key, _)| !table.now.contains_key(*key))
            .filter_map(|(key, raw)| Some((key, Image::Before, (*raw)?)));
        for (key, image, raw) in now.chain(gone) {
            let owner = owner(key).to_owned();
            self.archive(name, (key, image), raw, Note { owner, why });
        }
        self.store(name, Map::new(), Map::new())
    }

    fn archived(&self, table: &str) -> BTreeSet<String> {
        let rows = self.out.archived.iter();
        rows.filter(|row| row.table == table && !row.undo)
            .map(|row| row.key.clone())
            .collect()
    }

    fn bonds(&mut self) -> Checked<()> {
        let mut again = BTreeSet::new();
        let table = table(self.world, BONDS.table)?;
        let now = table.now.iter().map(|(key, raw)| (false, key, *raw));
        let before = table.before.iter();
        let before = before.filter_map(|(key, raw)| Some((true, key, (*raw)?)));
        for (undo, key, raw) in now.chain(before) {
            // A row that cannot be read is refused below, with its key.
            for index in row(raw)
                .and_then(|mut bond| restarted(&mut bond))
                .unwrap_or_default()
            {
                again.insert((undo, key.clone(), index));
            }
        }
        self.settle(&BONDS, &|_, _, _| Ok(Fate::Carry))?;
        self.settle(&ENTITLEMENTS, &|image, _, row| {
            let id = member(row, "id").ok_or(1772u32)?;
            let bond = text(id, "bond")?.to_owned();
            let index = member(id, "index").and_then(Value::as_u64).ok_or(1772u32)?;
            Ok(if again.contains(&(image == Image::Before, bond, index)) {
                Fate::Archive("the list of holders of this payment starts again from the balances")
            } else {
                Fate::Carry
            })
        })
    }

    fn games(&mut self) -> Checked<()> {
        self.settle(&GAMES, &|_, _, row| {
            let liability = typed::<Quantity>(member(row, "liability").ok_or(1772u32)?)?;
            let back = |item: &Value| matches!(member(item, "claimed"), Some(Value::Bool(true)));
            let released = |item: &Value| member(item, "released_at_height").is_some();
            if liability.is_zero()
                && all(row, "item_stakes", back)?
                && all(row, "resources", released)?
            {
                return Ok(Fate::Archive(
                    "a game without money or items inside, under rules that this release does not have",
                ));
            }
            let end = match variant(row, "phase", "kind")? {
                "lobby" => {
                    "ExpireGameSession after the join deadline, or StartGameSession if enough players joined"
                }
                "settled" | "cancelled" => "ClaimGamePayout for every open claim",
                _ => "AdvanceGameDeadline after each deadline, then SettleGameSession with the proof",
            };
            Ok(Fate::Refuse(
                1780,
                format!("this game still holds {liability} or an item of its players; anybody can end it with {end}"),
            ))
        })?;
        let games = self.archived(GAMES.table);
        self.settle(&HELD, &|_, _, row| {
            let game = variant(row, "purpose", "kind")? != "sale"
                && games.contains(text(row, "reservation_id")?);
            Ok(if game && member(row, "released_to").is_some() {
                Fate::Archive("the item of an archived game, which went back when the game ended")
            } else {
                Fate::Refuse(
                    1781,
                    "an item is still in custody; it goes back when its game or its sale ends"
                        .into(),
                )
            })
        })
    }

    /// Hidden functions and the identifiers that they serve. This release checks each function
    /// when it opens a State, so one with other keys must not go on.
    fn identifiers(&mut self) -> Checked<()> {
        let chain = ChainId::from(TAIRA_CHAIN_ID_V1);
        let addresses = self.addresses;
        let owned = |row: &Value| -> Checked<Value> {
            let mut row = row.clone();
            at(&mut row, "owner", &mut |old| named(addresses, old))?;
            Ok(row)
        };
        let program = |row: &Value| -> Option<RamLfeProgramPolicy> {
            let policy: RamLfeProgramPolicy = typed(&owned(row).ok()?).ok()?;
            validate_program_policy_for_chain(&policy, &chain).ok()?;
            Some(policy)
        };
        let mut programs: BTreeMap<RamLfeProgramId, RamLfeProgramPolicy> = BTreeMap::new();
        for raw in table(self.world, PROGRAMS.table)?.now.values() {
            let policy = row(raw).ok().as_ref().and_then(program);
            programs.extend(policy.map(|policy| (policy.program_id.clone(), policy)));
        }
        let policy = |row: &Value| -> Option<IdentifierPolicyId> {
            let policy: IdentifierPolicy = typed(&owned(row).ok()?).ok()?;
            let program = programs.get(&policy.program_id)?;
            cold::opens_with_identifier_policy(&policy, Some(program)).then_some(policy.id)
        };
        let mut policies = BTreeSet::new();
        for raw in table(self.world, POLICIES.table)?.now.values() {
            policies.extend(row(raw).ok().as_ref().and_then(policy));
        }
        self.settle(&PROGRAMS, &|_, _, row| {
            Ok(if program(row).is_some() {
                Fate::Carry
            } else {
                Fate::Archive(
                    "this release cannot run the function: its keys, its mode or its form",
                )
            })
        })?;
        self.settle(&POLICIES, &|_, _, row| {
            Ok(if policy(row).is_some() {
                Fate::Carry
            } else {
                Fate::Archive("an identifier rule whose function or attestor does not go on")
            })
        })?;
        self.settle(&CLAIMS, &|_, _, row| {
            let id: IdentifierPolicyId = typed(member(row, "policy_id").ok_or(1772u32)?)?;
            Ok(if policies.contains(&id) {
                Fate::Carry
            } else {
                Fate::Archive("a claim under an identifier rule that does not go on")
            })
        })
    }

    /// Calls and relays live in the metadata of a domain, under reserved names.
    ///
    /// They hold no money. This release accepts a relay only with a signed lease of one hour and
    /// limits a call to one day, and it checks both when it opens a State. No rule can make them,
    /// so hosts and relays register again. The owner's list of allowed relays goes on.
    fn calls(&mut self) -> Checked<()> {
        const DOMAINS: &str = "domains";
        const ALLOWED: &str = "kaigi_relay_allowlist";
        let raw = self.world.get(DOMAINS).ok_or(1770u32)?;
        if !raw.contains("kaigi") {
            return Ok(());
        }
        let table = split(raw)?;
        let [mut now, mut before] = [Map::new(), Map::new()];
        let mut changed = false;
        let refused = self.out.refused.len();
        let current = table.now.iter().map(|(key, raw)| (key, Some(*raw), true));
        let earlier = table.before.iter().map(|(key, raw)| (key, *raw, false));
        for (domain, raw, present) in current.chain(earlier) {
            let image = if present { Image::Now } else { Image::Before };
            let mut domain_row = raw.map_or(Ok(Value::Null), row)?;
            if raw.is_some() {
                let metadata = inner(&mut domain_row, &["metadata"])
                    .and_then(Value::as_object_mut)
                    .ok_or(1772u32)?;
                let names: Vec<_> = metadata.keys().cloned().collect();
                for name in names {
                    let entry = metadata.get_mut(&name).ok_or(1772u32)?;
                    if name == ALLOWED {
                        match relays(self.addresses, entry) {
                            Ok(new) => *entry = new,
                            Err(code) => self.refuse(
                                DOMAINS,
                                &format!("{domain}/{name}"),
                                code,
                                MALFORMED.to_owned(),
                            ),
                        }
                        changed = true;
                    } else if ["kaigi__", "kaigi_relay__", "kaigi_relay_feedback__"]
                        .iter()
                        .any(|kind| name.starts_with(kind))
                    {
                        let text = json::to_json(entry).map_err(|_| 1772u32)?;
                        let owner = [owners(entry, "host"), owners(entry, "relay_id")]
                            .into_iter()
                            .find(|owner| !owner.is_empty())
                            .unwrap_or_default();
                        let why = "a call or a relay; the host or the relay registers again";
                        self.archive(
                            DOMAINS,
                            (&format!("{domain}/{name}"), image),
                            &text,
                            Note { owner, why },
                        );
                        metadata.remove(&name);
                        changed = true;
                    }
                }
                if !present {
                    domain_row = wrapped(domain_row);
                }
            }
            let target = if present { &mut now } else { &mut before };
            target.insert(domain.clone(), domain_row);
        }
        if changed && self.out.refused.len() == refused {
            self.store(DOMAINS, now, before)?;
        }
        Ok(())
    }
}

/// Whose row an [`Archived`] row was, and why it does not go on.
struct Note {
    owner: String,
    why: &'static str,
}

/// The list of allowed relays with their new IDs, in the order of this release.
fn relays(addresses: &Addresses, old: &Value) -> Checked<Value> {
    let mut list = old.clone();
    at(&mut list, "allowed_relays.*", &mut |old| {
        named(addresses, old)
    })?;
    let count = match member(&list, "allowed_relays") {
        Some(Value::Array(items)) => items.len(),
        _ => return Err(1775),
    };
    let set: KaigiRelayAllowlist = json::from_value(list).map_err(|_| 1775u32)?;
    if set.allowed_relays.len() != count {
        return Err(1775);
    }
    json::to_value(&set).map_err(|_| 1775)
}

/// Give the accounts of the usage policy inside an asset definition their new text.
///
/// The owner of a definition can write any free metadata, and that stays byte for byte. This one
/// key is no free text: both releases read it at every movement of the asset, with accounts as
/// the keys of a map. With an old address in it every movement would fail.
///
/// `new` gives the new text of an old address, and `None` for any other text. A policy with such
/// a text was unreadable before and stays as it is. The answer says whether something changed.
///
/// # Errors
/// Refuses two accounts that would become one (1783).
pub(super) fn usage_policy(
    definition: &mut Value,
    new: impl Fn(&str) -> Option<String>,
) -> Checked<bool> {
    const PATH: [&str; 3] = [
        "metadata",
        ASSET_ISSUER_USAGE_POLICY_METADATA_KEY,
        "subject_bindings",
    ];
    let Some(Value::Object(bindings)) = inner(definition, &PATH) else {
        return Ok(false);
    };
    let mut moved = Map::new();
    for (old, binding) in bindings.iter() {
        let Some(id) = new(old) else {
            return Ok(false);
        };
        if moved.insert(id, binding.clone()).is_some() {
            return Err(1783);
        }
    }
    let changed = moved != *bindings;
    *bindings = moved;
    Ok(changed)
}

/// The first row of a table that still holds an exact old address, in its key or in a member.
///
/// For the text of a refusal only: a person can write an address into a free text, so a hit is
/// no proof that the row is wrong.
pub(super) fn locate(raw: &str) -> Option<String> {
    fn old(text: &str) -> bool {
        text.split(['#', '|', '$', '/', '"'])
            .any(|part| part.starts_with("test") && unlisted(part).is_ok())
    }
    fn holds(v: &Value) -> bool {
        match v {
            Value::String(text) => old(text),
            Value::Array(items) => items.iter().any(holds),
            Value::Object(members) => members.iter().any(|(key, v)| old(key) || holds(v)),
            _ => false,
        }
    }
    let table = split(raw).ok()?;
    let now = table.now.into_iter().map(|(key, raw)| (key, Some(raw)));
    now.chain(table.before)
        .find(|(key, raw)| old(key) || raw.and_then(|raw| row(raw).ok()).is_some_and(|v| holds(&v)))
        .map(|(key, _)| key)
}

/// Answer the rows of every open table.
///
/// `world` holds the tables of the original release. Only `domains` has its new owners already.
/// `addresses` is the map of `identities::convert`, with the custody accounts of these rows.
/// The caller installs [`Outcome::tables`], prints both lists, and does not install a table that
/// has a refusal.
///
/// # Errors
/// Refuses a table that is missing (1770) or is no table (1771, 1772), and two rows that would
/// get one key (1777). Everything that one row can cause is a [`Refusal`] with its key.
pub(super) fn convert(world: &Parts<'_>, addresses: &Addresses) -> Checked<Outcome> {
    const AGAIN: &str = "an unfinished upload of a program; its author uploads the program again";
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut work = Work {
        world,
        addresses,
        out: Outcome::default(),
    };
    for rule in [&ESCROWS, &NFTS, &LOTS, &AGENDA, &PINS, &REPOS, &RECEIPTS] {
        work.settle(rule, &|_, _, _| Ok(Fate::Carry))?;
    }
    work.bonds()?;
    work.games()?;
    work.identifiers()?;
    work.calls()?;
    work.settle(&LEASES, &|_, _, row| {
        Ok(if variant(row, "status", "status")? == "Active" {
            let operator = text(row, "operator_account_id")?;
            Fate::Refuse(
                1782,
                format!(
                    "an open lease with prepaid money; its operator {operator} ends it with SettleVpnLease, or RefundExpiredVpnLease ends it after its time and grace"
                ),
            )
        } else {
            Fate::Archive("a closed lease, signed by its operator over the old addresses")
        })
    })?;
    for name in ["contract_code_uploads", "contract_code_upload_chunks"] {
        work.leave(name, AGAIN, |key| key.split('|').next().unwrap_or(key))?;
    }
    Ok(work.out)
}

#[cfg(test)]
#[path = "open_rows/tests.rs"]
mod tests;
