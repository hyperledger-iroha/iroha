//! The triggers, read from both States without the converter.
//!
//! A trigger names its owner. Its selector and its stored instructions can name more accounts,
//! also ones that nobody registered. Here `wire` puts the new ID in each of these places, and the
//! result must be the trigger of the converted State, member by member. No selector and no
//! instruction is decoded into a type of either release.
//!
//! Any account could register a trigger that this release cannot take over. Such a trigger may be
//! missing in the converted State, and then it is in the list of the archive. This reader does
//! not judge why: the list says it, and the seats sign the list. It requires that no trigger of
//! the genesis is missing, and that a missing one left nothing behind: no undo row, no entry in
//! the index and no program.
//!
//! The author of a contract could give another program for it. Then the two tables of the
//! contract addresses have the hash of that program, and each call of the old one must have it.

use super::{
    ArchivedRow, OPEN, Parts, Refusal,
    contract_rows::canonical,
    old_stakes::{decoded, former},
    parts,
    source::{Names, images},
    wire::{Accounts, Shape, reframed},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use iroha_crypto::Hash;
use iroha_data_model::{
    smart_contract::{
        ContractAddress, ContractArtifactId,
        entrypoint::{EntrypointArgumentRecordV1, EntrypointValueAtomV1},
    },
    transaction::executable::ContractInvocation,
};
use ivm_abi::pointer_abi::{PointerType, validate_tlv_bytes};
use norito::{
    codec::Encode as _,
    json::{self, Value},
};
use std::collections::{BTreeMap, BTreeSet};

const TABLE: &str = "triggers";
/// Each store, and its word in the index.
const STORES: [(&str, &str); 4] = [
    ("data_triggers", r#""Data""#),
    ("pipeline_triggers", r#""Pipeline""#),
    ("time_triggers", r#""Time""#),
    ("by_call_triggers", r#""ExecuteTrigger""#),
];
const INDEX: &str = "ids";
/// The programs that triggers brought along.
const PROGRAMS: &str = "contracts";

const ACCOUNT: Shape = Shape::Account;
const PERHAPS: Shape = Shape::Maybe(&ACCOUNT);
/// The name of a balance: account, definition and data space.
const BALANCE: Shape = Shape::Members(3, &[(0, ACCOUNT)]);
/// Of all selectors of events, only those of accounts, balances and escrows name an account.
static EVENTS: Shape = Shape::OneOf(&[
    (3, Shape::Members(2, &[(0, PERHAPS)])),
    (
        4,
        Shape::Members(
            5,
            &[(0, Shape::Maybe(&BALANCE)), (2, PERHAPS), (3, PERHAPS)],
        ),
    ),
    (19, Shape::Members(5, &[(1, PERHAPS), (2, PERHAPS)])),
]);
/// The name of a trigger, and the account that owns it.
static CALLS: Shape = Shape::Members(2, &[(1, PERHAPS)]);
/// From, what, to. The third kind moves a balance.
static TRANSFER: Shape = Shape::OneOf(&[
    (0, Shape::Members(3, &[(0, ACCOUNT), (2, ACCOUNT)])),
    (1, Shape::Members(3, &[(0, ACCOUNT), (2, ACCOUNT)])),
    (2, Shape::Members(3, &[(0, BALANCE), (2, ACCOUNT)])),
    (3, Shape::Members(3, &[(0, ACCOUNT), (2, ACCOUNT)])),
]);
static SUPPLY: Shape = Shape::OneOf(&[(0, Shape::Members(2, &[(1, BALANCE)]))]);
static SET: Shape = Shape::OneOf(&[(1, Shape::Members(3, &[(0, ACCOUNT)]))]);
static REMOVE: Shape = Shape::OneOf(&[(1, Shape::Members(2, &[(0, ACCOUNT)]))]);
static NOBODY: Shape = Shape::Same;

/// Where a stored instruction has an account, by its name. `None`: this reader does not know the
/// instruction, so a trigger with it may not go on.
fn instruction(name: &str) -> Option<&'static Shape> {
    Some(match name {
        "iroha.transfer" => &TRANSFER,
        "iroha.mint" | "iroha.burn" => &SUPPLY,
        "iroha.set_key_value" => &SET,
        "iroha.remove_key_value" => &REMOVE,
        "iroha.execute_trigger" | "iroha.log" => &NOBODY,
        _ => return None,
    })
}

/// What took the place of a program that its author replaced.
pub(super) type Programs = BTreeMap<ContractArtifactId, Hash>;

/// The replaced programs, as the two tables of the contract addresses tell them.
///
/// `None`: an address is missing, or two addresses of one program got different ones.
fn replaced(old: &Parts<'_>, new: &Parts<'_>) -> Option<Programs> {
    const ACTIVE: &str = "contract_instances";
    const CONTROLS: &str = "contract_subject_bindings";
    let mut found = Programs::new();
    for table in [ACTIVE, CONTROLS] {
        let hashes = |row: &Value| -> [Option<Hash>; 2] {
            let row = row.get("value").unwrap_or(row);
            let hash = |value: Option<&Value>| json::from_value(value?.clone()).ok();
            if table == ACTIVE {
                return [hash(Some(row)), None];
            }
            let control = row.get("lifecycle");
            ["active_code_hash", "retained_code_hash"].map(|name| hash(control?.get(name)))
        };
        let (old, new) = (images(old, table).ok()?, images(new, table).ok()?);
        for (old, new) in old.iter().zip(&new) {
            for (address, row) in old {
                let place: ContractAddress = address.parse().ok()?;
                let pairs = hashes(row).into_iter().zip(hashes(new.get(address)?));
                for (old, new) in pairs {
                    let (Some(old), Some(new)) = (old, new) else {
                        if old == new {
                            continue;
                        }
                        return None;
                    };
                    let program = ContractArtifactId::for_address(&place, old).ok()?;
                    if *found.entry(program).or_insert(new) != new {
                        return None;
                    }
                }
            }
        }
    }
    found.retain(|program, new| program.code_hash != *new);
    Some(found)
}

/// Store and ID of a trigger.
type Key = (&'static str, String);

/// The triggers of one State. An undo row without a trigger, now or before A, is not there.
struct Set {
    now: BTreeMap<Key, String>,
    undo: BTreeMap<Key, Option<String>>,
    /// The kind of each trigger under its ID, after A and before A.
    index: [BTreeMap<String, String>; 2],
    /// Whether no trigger brought a program along, in both images.
    alone: bool,
    programs: String,
}

fn read(world: &Parts<'_>) -> Result<Set, Refusal> {
    let form = || Refusal::form(TABLE);
    let stores = parts(world.get(TABLE).ok_or_else(form)?).map_err(|_| form())?;
    if stores.len() != STORES.len() + 2 {
        return Err(form());
    }
    let [mut now, mut undo] = [BTreeMap::new(), BTreeMap::new()];
    for (store, _) in STORES {
        let [current, former] = former(&stores, store)?;
        for (id, row) in current {
            now.insert((store, id), row.ok_or_else(form)?);
        }
        for (id, row) in former {
            let key = (store, id);
            if row.is_some() || now.contains_key(&key) {
                undo.insert(key, row);
            }
        }
    }
    let [current, former] = former(&stores, INDEX)?;
    let index: Option<BTreeMap<_, _>> = current
        .into_iter()
        .map(|(id, kind)| Some((id, kind?)))
        .collect();
    let index = index.ok_or_else(form)?;
    let mut before = index.clone();
    for (id, kind) in former {
        if let Some(kind) = kind {
            before.insert(id, kind);
        } else {
            before.remove(&id);
        }
    }
    let programs = self::former(&stores, PROGRAMS)?;
    Ok(Set {
        now,
        undo,
        index: [index, before],
        alone: programs.iter().all(Vec::is_empty),
        programs: stores[PROGRAMS].to_string(),
    })
}

/// What the comparison found.
pub(super) struct Found {
    /// The triggers after A that go on.
    pub(super) carried: usize,
    pub(super) archived: BTreeSet<ArchivedRow>,
    /// The names that no trigger has any more. The permissions on such a name end with it.
    pub(super) ended: BTreeSet<String>,
    pub(super) programs: Programs,
}

struct Reader<'a> {
    names: &'a Names<'a>,
    accounts: Accounts<'a>,
    programs: Programs,
    archived: BTreeSet<ArchivedRow>,
}

impl Reader<'_> {
    /// Put the program of the author into a call. `supplied` gets its hash.
    fn call(&self, call: &mut Value, supplied: &mut Option<Hash>) -> Option<()> {
        let typed: ContractInvocation = json::from_value(call.clone()).ok()?;
        if let Some(arguments) = &typed.arguments {
            // The converted State has no call with an account in it.
            let record: EntrypointArgumentRecordV1 = canonical(arguments.as_bytes())?;
            for atom in &record.atoms {
                if let EntrypointValueAtomV1::Pointer(pointer) = atom {
                    let kind = validate_tlv_bytes(pointer).ok()?.type_id;
                    if matches!(kind, PointerType::AccountId | PointerType::AssetId) {
                        return None;
                    }
                }
            }
        }
        let old = typed.expected_code_hash;
        let program = ContractArtifactId::for_address(&typed.contract_address, old).ok()?;
        if let Some(new) = self.programs.get(&program) {
            let hash = call.as_object_mut()?.get_mut("expected_code_hash")?;
            *hash = json::to_value(new).ok()?;
            *supplied = Some(*new);
        }
        Some(())
    }

    /// Put the new IDs into a stored instruction. It is a frame with a name and with one more
    /// frame.
    fn instruction(&mut self, stored: &mut Value) -> Option<()> {
        let accounts = &mut self.accounts;
        let new = reframed(&STANDARD.decode(stored.as_str()?).ok()?, |outer| {
            let (name, frame): (String, Vec<u8>) = decoded(outer)?;
            let shape = instruction(&name)?;
            let frame = reframed(&frame, |content| shape.renamed(content, accounts))?;
            Some((name, frame).encode())
        })?;
        *stored = Value::String(STANDARD.encode(new));
        Some(())
    }

    /// The trigger in the converted State. `None`: a trigger of this form does not go on.
    fn action(&mut self, store: &str, old: &str) -> Option<Value> {
        let mut row: Value = json::from_str(old).ok()?;
        let members = row.as_object_mut()?;
        let owner = members.get_mut("authority")?;
        *owner = Value::String(self.names.account(owner.as_str()?)?);
        let selector = match store {
            "data_triggers" => Some(&EVENTS),
            "by_call_triggers" => Some(&CALLS),
            // The selectors of blocks and of time name no account.
            _ => None,
        };
        if let Some(shape) = selector {
            let accounts = &mut self.accounts;
            let filter = members.get_mut("filter")?;
            let frame = STANDARD.decode(filter.as_str()?).ok()?;
            let frame = reframed(&frame, |filter| shape.renamed(filter, accounts))?;
            *filter = Value::String(STANDARD.encode(frame));
        }
        let mut supplied = None;
        let work = members.get_mut("executable")?.as_object_mut()?;
        if work.len() != 1 {
            return None;
        }
        for (kind, body) in work.iter_mut() {
            match (kind.as_str(), body) {
                ("ContractCall", call) => self.call(call, &mut supplied)?,
                ("Instructions", Value::Array(list)) => {
                    for stored in list {
                        self.instruction(stored)?;
                    }
                }
                ("Batch", Value::Array(list)) => {
                    for item in list {
                        let item = item.as_object_mut()?;
                        if item.len() != 1 {
                            return None;
                        }
                        for (kind, body) in item.iter_mut() {
                            match kind.as_str() {
                                "Instruction" => self.instruction(body)?,
                                "ContractCall" => {
                                    let mut other = None;
                                    self.call(body, &mut other)?;
                                    // Nobody reviewed another program for such a call.
                                    other.is_none().then_some(())?;
                                }
                                _ => return None,
                            }
                        }
                    }
                }
                _ => return None,
            }
        }
        let metadata = members.get_mut("metadata")?.as_object_mut()?;
        if store == "data_triggers"
            && let Some(grantee) = metadata.get_mut("__data_scope_authorization_grantee_v1")
        {
            *grantee = Value::String(self.names.account(grantee.as_str()?)?);
        }
        if let (Some(program), Some(recorded)) = (supplied, metadata.get_mut("contract_code_hash"))
        {
            *recorded = Value::String(hex::encode(program.as_ref()));
        }
        Some(row)
    }

    fn carried(&mut self, store: &str, old: &str, new: &str) -> Option<()> {
        let new: Value = json::from_str(new).ok()?;
        (self.action(store, old)? == new).then_some(())
    }

    /// Put a trigger into the list. The node wrote the height of the registration into it, and no
    /// transaction can change that. A trigger of the genesis is of the network itself.
    fn left(&mut self, (store, id): &Key, undo: bool, old: &str) -> Option<()> {
        let row: Value = json::from_str(old).ok()?;
        let height = row.get("metadata")?.get("__registered_block_height");
        let height = height.and_then(|height| json::from_value::<u64>(height.clone()).ok());
        if height == Some(1) {
            return None;
        }
        let row = ArchivedRow::gone(TABLE, format!("{store}/{id}"), undo, old);
        self.archived.insert(row).then_some(())
    }

    /// The triggers that go on, in each image. `None`: a trigger differs, or a missing one left
    /// something behind.
    fn rows(&mut self, old: &Set, new: &Set) -> Option<[BTreeSet<Key>; 2]> {
        let mut now = BTreeSet::new();
        for (key, row) in &old.now {
            if let Some(found) = new.now.get(key) {
                self.carried(key.0, row, found)?;
                now.insert(key.clone());
            } else {
                self.left(key, false, row)?;
            }
        }
        // A trigger without an undo row was the same before A.
        let mut before: BTreeSet<_> = now
            .iter()
            .filter(|key| !old.undo.contains_key(*key))
            .cloned()
            .collect();
        let mut undo = 0;
        for (key, row) in &old.undo {
            let found = new.undo.get(key);
            let present = now.contains(key);
            undo += usize::from(found.is_some());
            if !present && old.now.contains_key(key) {
                // The undo row goes with its trigger, and the list does not name it.
                found.is_none().then_some(())?;
                continue;
            }
            match (row, found) {
                (Some(row), Some(Some(found))) => {
                    self.carried(key.0, row, found)?;
                    before.insert(key.clone());
                }
                (Some(row), found) => {
                    self.left(key, true, row)?;
                    (found.is_some() == present).then_some(())?;
                }
                (None, found) => matches!(found, Some(None)).then_some(())?,
            }
        }
        (new.now.len() == now.len() && new.undo.len() == undo).then_some([now, before])
    }
}

/// Compare the triggers in both images.
///
/// # Errors
///
/// 1765: a trigger differs or is new, one of the genesis is missing, or a missing one left
/// something behind. Also: the addresses of the contracts differ. 1761: a table is missing or
/// has another form.
pub(super) fn compare(
    old: &Parts<'_>,
    new: &Parts<'_>,
    names: &Names<'_>,
) -> Result<Found, Refusal> {
    let differs = || Refusal::new(OPEN, TABLE);
    let (before, after) = (read(old)?, read(new)?);
    let mut reader = Reader {
        names,
        accounts: Accounts::new(names),
        programs: replaced(old, new).ok_or(Refusal::new(OPEN, "contract_instances"))?,
        archived: BTreeSet::new(),
    };
    let going = reader.rows(&before, &after).ok_or_else(differs)?;
    for (keys, index) in going.iter().zip(&after.index) {
        let kind = |store| STORES.iter().find(|(name, _)| *name == store);
        let expected: Option<BTreeMap<_, _>> = keys
            .iter()
            .map(|(store, id)| Some((id.clone(), kind(*store)?.1.to_owned())))
            .collect();
        if expected.as_ref() != Some(index) {
            return Err(differs());
        }
    }
    // A trigger with a program of its own never goes on.
    let programs = if reader.archived.is_empty() {
        before.programs == after.programs
    } else {
        after.alone
    };
    if !programs {
        return Err(differs());
    }
    let [now, _] = going;
    let going: BTreeSet<_> = now.iter().map(|(_, id)| id.as_str()).collect();
    let ended = reader
        .archived
        .iter()
        .filter_map(|(_, key, ..)| key.split_once('/'))
        .filter(|(_, id)| !going.contains(id))
        .map(|(_, id)| id.to_owned())
        .collect();
    Ok(Found {
        carried: now.len(),
        archived: reader.archived,
        ended,
        programs: reader.programs,
    })
}
