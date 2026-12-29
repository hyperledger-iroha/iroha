//! The storage of the contracts, read from both States without the converter.
//!
//! A contract writes values and map keys of its own. Two kinds of value hold an account: a
//! pointer to an account and a pointer to a balance. The old release wrote the controller of the
//! account there, this release writes its ID. Here every such pointer gives its place to a digest
//! of the new ID, once with the layouts of the old release and once with those of this one. Then
//! the two tables must be equal.
//!
//! The author of a contract can also store what no rule can convert: bytes in another form, a
//! structured value, or an old account in a text or behind a digest. Such a row goes on byte for
//! byte in both images and stands in the list of the archive. Two rows that would get one path do
//! so too. This side finds these rows by itself.
//!
//! Only the rows of contracts are compared. The other rows of the same table belong to
//! `native_rows`.

use super::{
    ArchivedRow, OPEN, Parts, Refusal, Table, each_row,
    network_accounts::OldAccount,
    old_forms::Forms,
    old_stakes::{OldAsset, decoded},
    parts,
    source::{Names, images, literal},
};
use iroha_crypto::Hash;
use iroha_data_model::{
    account::{AccountController, AccountId},
    asset::AssetId,
};
use ivm_abi::{
    pointer_abi::{PointerType, encode_tlv, validate_tlv_bytes},
    state_value::{StateValueAtomV1, decode_canonical_state_value_record_v1},
};
use norito::{core::Header, json};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const TABLE: &str = "smart_contract_state";

type Digest = [u8; 32];
/// Digests of the rows, by their paths with the new IDs.
type Rows = Table<String, Digest>;

fn sha(bytes: impl AsRef<[u8]>) -> Digest {
    Sha256::digest(bytes).into()
}

/// The accounts of one of the States.
struct Accounts<'a> {
    /// The old State has them. The converted State names each account by its new ID.
    old: Option<&'a Names<'a>>,
    /// The old addresses of the accounts in all pointers so far.
    named: BTreeSet<String>,
    /// What takes the place of each pointer. The same few accounts stand in many rows.
    seen: BTreeMap<Vec<u8>, Vec<u8>>,
}

pub(super) fn canonical<T>(frame: &[u8]) -> Option<T>
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    let limits = norito::canonical_decode_limits(frame.len());
    norito::decode_canonical_with_limits(frame, limits).ok()
}

impl<'a> Accounts<'a> {
    fn new(old: Option<&'a Names<'a>>) -> Self {
        Self {
            old,
            named: BTreeSet::new(),
            seen: BTreeMap::new(),
        }
    }

    /// The new ID of an old account. It may be one that the State does not register.
    fn id(&mut self, old: &AccountController) -> Option<String> {
        let old = literal(old)?;
        let id = self.old?.of(&old)?;
        self.named.insert(old);
        Some(id)
    }

    fn account(&mut self, frame: &[u8]) -> Option<String> {
        if self.old.is_none() {
            return Some(canonical::<AccountId>(frame)?.to_string());
        }
        // The frame has the name of an account around the controller.
        let account = OldAccount(decoded(frame.get(Header::SIZE..)?)?);
        if norito::encode_canonical(&account).ok()? != frame {
            return None;
        }
        self.id(&account.0)
    }

    fn balance(&mut self, frame: &[u8]) -> Option<String> {
        let id = if self.old.is_some() {
            let old: OldAsset = canonical(frame)?;
            let owner = AccountId::parse_encoded(&self.id(&old.account)?).ok()?;
            AssetId::with_scope(old.definition, owner, old.scope)
        } else {
            canonical(frame)?
        };
        Some(id.canonical_literal())
    }

    /// A pointer with a digest of the new ID. A pointer to a plain value stays as it is.
    fn renamed(&mut self, pointer: &[u8]) -> Option<Vec<u8>> {
        if let Some(renamed) = self.seen.get(pointer) {
            return Some(renamed.clone());
        }
        let tlv = validate_tlv_bytes(pointer).ok()?;
        let text = match tlv.type_id {
            PointerType::AccountId => format!("account {}", self.account(tlv.payload)?),
            PointerType::AssetId => format!("balance {}", self.balance(tlv.payload)?),
            // A structured value can hold an account in a place that no rule knows.
            PointerType::NoritoBytes
            | PointerType::AxtDescriptor
            | PointerType::ProofBlob
            | PointerType::SoracloudRequest
            | PointerType::SoracloudResponse
            | PointerType::AxtAnchoredSpendV1 => return None,
            _ => return Some(pointer.to_vec()),
        };
        let renamed = encode_tlv(PointerType::Blob, &sha(text)).ok()?;
        self.seen.insert(pointer.to_vec(), renamed.clone());
        Some(renamed)
    }

    /// A stored value or a map key, with a digest in the place of each account.
    fn record(&mut self, bytes: &[u8]) -> Option<Vec<u8>> {
        let mut record = decode_canonical_state_value_record_v1(bytes).ok()?;
        if norito::encode_canonical(&record).ok()? != bytes {
            return None;
        }
        // A list can hold lists. The author chose how deep, so this does not call itself. The
        // first atom comes first: a rule ends at the first account that it cannot read.
        let mut open: Vec<_> = record.atoms.iter_mut().rev().collect();
        while let Some(atom) = open.pop() {
            match atom {
                StateValueAtomV1::Pointer(pointer) => {
                    *pointer = self.renamed(pointer)?;
                }
                StateValueAtomV1::List(items) => {
                    open.extend(items.iter_mut().flatten().rev());
                }
                _ => {}
            }
        }
        norito::encode_canonical(&record).ok()
    }

    /// The path of a row with the digest of its map key, and that key.
    fn path(&mut self, path: &str) -> Option<(String, Vec<u8>)> {
        let steps: Vec<&str> = path.split('/').collect();
        match steps[..] {
            [_, _, _] => Some((path.to_owned(), Vec::new())),
            [first, contract, name, key] => {
                let bytes = hex::decode(key).ok()?;
                if hex::encode(&bytes) != key {
                    return None;
                }
                let key = self.record(&bytes)?;
                let digest = hex::encode(sha(&key));
                Some((format!("{first}/{contract}/{name}/{digest}"), key))
            }
            _ => None,
        }
    }
}

/// Whether the row belongs to a contract. `native` is the storage of the release itself.
pub(super) fn of_contract(path: &str) -> bool {
    let mut steps = path.split('/');
    steps.next() == Some("sc") && steps.next().is_some_and(|name| name != "native")
}

/// Give `visit` the path, the image and the text of each row, first those after A. A row that did
/// not exist before A has no text.
fn each(
    world: &Parts<'_>,
    mut visit: impl FnMut(&str, bool, Option<&str>) -> Option<()>,
) -> Option<()> {
    let images = parts(world.get(TABLE)?).ok()?;
    let (2, Some(undo), Some(blocks)) = (images.len(), images.get("revert"), images.get("blocks"))
    else {
        return None;
    };
    each_row(blocks, |path, row| {
        if of_contract(path) {
            visit(path, false, Some(row))?;
        }
        Some(())
    })?;
    each_row(undo, |path, row| {
        if !of_contract(path) {
            return Some(());
        }
        if row == "null" {
            return visit(path, true, None);
        }
        let row = parts(row).ok()?;
        let (1, Some(value)) = (row.len(), row.get("value")) else {
            return None;
        };
        visit(path, true, Some(value.as_ref()))
    })
}

fn bytes(row: &str) -> Option<Vec<u8>> {
    json::from_str(row).ok()
}

/// One stored value of the old State.
struct Value {
    /// With the new IDs. `None`: no rule can read it.
    moved: Option<Digest>,
    /// The text of the value in the State.
    text: Digest,
}

/// One path of the old State in both images.
#[derive(Default)]
struct Place {
    /// The path with the new IDs, if a rule can convert the row in one of the images.
    new: Option<String>,
    /// The row goes on as it is, in both images.
    kept: bool,
    now: Option<Value>,
    /// A wrote or removed the row. `before` is its value until then, if it had one.
    changed: bool,
    before: Option<Value>,
}

type Places = BTreeMap<String, Place>;

/// The rows of the contracts in the old State, by their old paths. `others` are the old addresses
/// of the accounts that other rows name.
fn places(old: &Parts<'_>, names: &Names<'_>, others: &BTreeSet<String>) -> Option<Places> {
    let mut accounts = Accounts::new(Some(names));
    // One row can name an account that another one holds as a text. So all are read first.
    each(old, |path, _, row| {
        if accounts.path(path).is_some()
            && let Some(row) = row
        {
            // `None` is a row without a rule. The next step finds it again.
            let _ = accounts.record(&bytes(row)?);
        }
        Some(())
    })?;
    let known = names.registered();
    let others = others.iter().chain(&accounts.named).map(String::as_str);
    let forms = Forms::of(known.chain(others))?;

    let mut places = Places::new();
    each(old, |path, undo, row| {
        let first = !places.contains_key(path);
        let place = places.entry(path.to_owned()).or_default();
        let new = accounts.path(path);
        let clean = |(_, key): &(String, Vec<u8>)| !forms.within(key);
        // The key in the path is hexadecimal text of the old one. Only its new form counts.
        let rest = path.splitn(4, '/').take(3).collect::<Vec<_>>().join("/");
        place.kept |= forms.in_path(&rest) || !new.as_ref().is_some_and(clean);
        let value = match row {
            Some(row) => {
                let moved = accounts.record(&bytes(row)?);
                place.kept |= moved.as_ref().is_none_or(|moved| forms.within(moved));
                Some(Value {
                    moved: moved.map(sha),
                    text: sha(row),
                })
            }
            None => None,
        };
        // A row that A added has its present value. If that has no rule, the path has none.
        if value.as_ref().map_or(first, |value| value.moved.is_some()) {
            place.new = new.map(|(path, _)| path);
        }
        if undo {
            place.changed = true;
            place.before = value;
        } else {
            place.now = value;
        }
        Some(())
    })?;
    Some(places)
}

/// Rows that would get one path stay where they are, and so does a row whose new path belongs to
/// a row that stays.
fn keep_apart(places: &mut Places) {
    let mut taken = BTreeSet::new();
    let mut twice = BTreeSet::new();
    for new in places.values().filter_map(|place| place.new.as_ref()) {
        if !taken.insert(new) {
            twice.insert(new.clone());
        }
    }
    let mut converted = Accounts::new(None);
    loop {
        let mut more = false;
        for place in places.values_mut() {
            let meets = place.new.as_ref().is_some_and(|new| twice.contains(new));
            more |= meets && !place.kept;
            place.kept |= meets;
        }
        for (path, _) in places.iter().filter(|(_, place)| place.kept) {
            // The path that a converted row would need to stand in this place.
            if let Some((own, _)) = converted.path(path) {
                more |= twice.insert(own);
            }
        }
        if !more {
            return;
        }
    }
}

/// The rows that the converted State must hold.
struct Expected {
    rows: Rows,
    /// The paths of the rows that go on as they are.
    kept: BTreeSet<String>,
    archived: BTreeSet<ArchivedRow>,
}

/// The address of each contract, by the digest of it in the paths of the storage.
fn contracts(old: &Parts<'_>) -> Result<BTreeMap<String, String>, Refusal> {
    let images = images(old, "contract_subject_bindings")?;
    let addresses = images.iter().flat_map(|image| image.keys());
    Ok(addresses
        .map(|address| {
            let step = hex::encode(Hash::new(address).as_ref());
            (step, address.clone())
        })
        .collect())
}

/// `contracts` is the result of [`contracts`].
fn expected(places: Places, contracts: &BTreeMap<String, String>) -> Option<Expected> {
    let mut expected = Expected {
        rows: Rows {
            now: BTreeMap::new(),
            before: BTreeMap::new(),
        },
        kept: BTreeSet::new(),
        archived: BTreeSet::new(),
    };
    for (path, place) in places {
        let Place { new, kept, .. } = place;
        let digest = |value: &Value| if kept { Some(value.text) } else { value.moved };
        if kept {
            let contract = path.split('/').nth(1).and_then(|step| contracts.get(step));
            for (undo, value) in [(false, &place.now), (true, &place.before)] {
                let row = value.as_ref().map(|value| ArchivedRow {
                    table: TABLE,
                    key: path.clone(),
                    undo,
                    sha256: hex::encode(value.text),
                    kept: true,
                    contract: contract.map_or("unknown", String::as_str).to_owned(),
                });
                expected.archived.extend(row);
            }
            expected.kept.insert(path.clone());
        }
        let path = if kept { path } else { new? };
        if let Some(value) = &place.now {
            let twice = expected.rows.now.insert(path.clone(), digest(value)?);
            twice.is_none().then_some(())?;
        }
        if place.changed {
            let value = match &place.before {
                Some(value) => Some(digest(value)?),
                None => None,
            };
            let twice = expected.rows.before.insert(path, value);
            twice.is_none().then_some(())?;
        }
    }
    changed(&mut expected.rows);
    Some(expected)
}

/// Leave out the rows that were not there before A and are not there now.
fn changed(Rows { now, before }: &mut Rows) {
    before.retain(|path, row| row.is_some() || now.contains_key(path));
}

/// The rows of the converted State. Those of `kept` must have the bytes of the old release.
fn converted(new: &Parts<'_>, kept: &BTreeSet<String>) -> Option<Rows> {
    let mut accounts = Accounts::new(None);
    let mut rows = Rows {
        now: BTreeMap::new(),
        before: BTreeMap::new(),
    };
    each(new, |path, undo, row| {
        let (path, row) = if kept.contains(path) {
            (path.to_owned(), row.map(sha))
        } else {
            let row = match row {
                Some(row) => Some(sha(accounts.record(&bytes(row)?)?)),
                None => None,
            };
            (accounts.path(path)?.0, row)
        };
        let twice = if undo {
            rows.before.insert(path, row).is_some()
        } else {
            rows.now.insert(path, row?).is_some()
        };
        (!twice).then_some(())
    })?;
    changed(&mut rows);
    Some(rows)
}

/// What the comparison found.
pub(super) struct Found {
    /// The rows after A.
    pub(super) rows: usize,
    /// The rows that go on as they are because no rule can convert them, in both images.
    pub(super) archived: BTreeSet<ArchivedRow>,
}

/// Compare the storage of all contracts in both images. `others` are the old addresses of the
/// accounts that the other rows of the same table name.
///
/// # Errors
///
/// 1765: a row is missing or new, or it holds another account or another value. 1761: a row of
/// the converted State has another form, and it is not one that goes on as it is.
pub(super) fn compare(
    old: &Parts<'_>,
    new: &Parts<'_>,
    names: &Names<'_>,
    others: &BTreeSet<String>,
) -> Result<Found, Refusal> {
    let form = || Refusal::form(TABLE);
    let mut places = places(old, names, others).ok_or_else(form)?;
    keep_apart(&mut places);
    let expected = expected(places, &contracts(old)?).ok_or_else(form)?;
    let found = converted(new, &expected.kept).ok_or_else(form)?;
    super::same(&expected.rows, &found, OPEN, TABLE)?;
    Ok(Found {
        rows: expected.rows.now.len(),
        archived: expected.archived,
    })
}
