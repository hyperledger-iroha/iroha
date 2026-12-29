//! Convert the table `smart_contract_state`, in both images.
//!
//! The predecessor stored the controller transparently as each `AccountId`. The typed asset rows
//! move here and in [`links`], and `state_rows` moves all others. In particular, a historical FI
//! attestation contains an opaque reference and no signature or owner-approved link. Never
//! rewrite a proposal, derive a grant or infer approval from an address.
//!
//! A row that stops the conversion is named by its path. Only a kind that no account can make
//! today, or a broken invariant of the original release, can stop it. A row of a contract never
//! does: it goes on byte for byte if no rule can convert it, and [`archived`] names it.

use super::{
    TAIRA_DISCRIMINANT,
    open_rows::Archived,
    state_rows::{Rekey, Stay, Summary, contract},
};
use iroha_adoption_import::{
    OLD_SNAPSHOT_LIMIT as LIMIT, predecessor::predecessor_id_bytes, retired_literal,
};
use iroha_crypto::Hash;
use iroha_data_model::{
    account::{AccountClass, AccountController, AccountId, address::ChainDiscriminantGuard},
    asset::{
        AssetDefinitionId,
        uid::{AssetUidBindingV1, AssetUidDailyWindowV1, AssetUidPolicyV1, AssetUidUsageV1},
        uid_enrollment::{AssetUidEnrollmentV1, AssetUidSystemAccountV1},
    },
};
use iroha_model_base::state_path::StatePath;
use iroha_primitives::numeric::Quantity;
use norito::{
    derive::{JsonDeserialize, JsonSerialize},
    json,
};
use std::collections::{BTreeMap, BTreeSet};

#[path = "asset_state/links.rs"]
mod links;
#[path = "asset_state/listing.rs"]
mod listing;

use links::{Attestation, Fi, LINK, READER, RECEIPT};
use listing::Failed;
pub(super) use listing::{Sources, archived, blocked};

type Checked<T> = Result<T, u32>;
/// New ID of every account by its old literal, both as text.
pub(super) type Addresses = BTreeMap<String, String>;
const POLICY: &str = "asset_uid_policy_v1";
const BINDING: &str = "asset_uid_binding_v1";
const USAGE: &str = "asset_uid_usage_v1";
const ENROLLMENT: &str = "asset_uid_enrollment_v1";
const SYSTEM: &str = "asset_uid_system_v1";
const FI: &str = "asset_fi_v1";
const ATTESTATION: &str = "asset_fi_link_attestation_v1";

#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Storage {
    revert: BTreeMap<StatePath, Option<Before>>,
    blocks: BTreeMap<StatePath, Vec<u8>>,
}
#[derive(Debug, PartialEq, Eq, JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Before {
    value: Vec<u8>,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::asset::uid::AssetUidPolicyV1")]
struct Policy {
    asset_definition_id: AssetDefinitionId,
    uid: [u8; 32],
    revision: u64,
    // The old AccountId Ord compared the controllers, not the current commitments.
    accounts: BTreeSet<AccountController>,
    holding_limit: Option<Quantity>,
    daily_window: AssetUidDailyWindowV1,
    daily_spend_limit: Option<Quantity>,
    daily_outgoing_limit: Option<Quantity>,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::asset::uid::AssetUidBindingV1")]
struct Binding {
    asset_definition_id: AssetDefinitionId,
    account_id: AccountController,
    uid: [u8; 32],
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::asset::uid_enrollment::AssetUidSystemAccountV1")]
struct System {
    asset_definition_id: AssetDefinitionId,
    account_id: AccountController,
    revision: u64,
    enabled: bool,
}

fn canonical<T>(bytes: &[u8], code: u32) -> Checked<T>
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    let row: T =
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
            .map_err(|_| code)?;
    if norito::encode_canonical(&row).map_err(|_| code)? != bytes {
        return Err(code);
    }
    Ok(row)
}

fn native<T>(value: &T) -> Checked<Vec<u8>>
where
    T: Eq + norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    let bytes = norito::encode_canonical(value).map_err(|_| 1096u32)?;
    if canonical::<T>(&bytes, 1096)? != *value {
        return Err(1096);
    }
    Ok(bytes)
}

// Both generations hash the rendered chain-specific text, not the account wire.
fn digest(text: &str) -> String {
    hex::encode(Hash::new(text.as_bytes()).as_ref())
}

/// The old text address of an account.
fn text(old: &AccountController) -> Checked<String> {
    let bytes = predecessor_id_bytes(old).map_err(|_| 1097u32)?;
    retired_literal(&bytes, TAIRA_DISCRIMINANT).map_err(|_| 1097)
}

pub(super) fn owner(
    old: &AccountController,
    addresses: &Addresses,
) -> Checked<(String, AccountId)> {
    let literal = text(old)?;
    let id = old.account_id().map_err(|_| 1098u32)?;
    if !id.is_bound_to(old) || addresses.get(&literal) != Some(&id.to_string()) {
        return Err(1098);
    }
    Ok((digest(&literal), id))
}

/// New ID of an account that may be a protocol account, such as the stake escrow.
///
/// A protocol account has no signing key, so its new ID is not bound to the old placeholder
/// key and [`owner`] refuses it. Here the authenticated address table decides. It holds a
/// protocol ID only where the importer derived it from the chain's own records.
pub(super) fn holder(old: &AccountController, addresses: &Addresses) -> Checked<AccountId> {
    let mapped = addresses.get(&text(old)?).ok_or(1098u32)?;
    let id = AccountId::parse_encoded(mapped).map_err(|_| 1098u32)?;
    if id.class() == AccountClass::Protocol {
        return Ok(id);
    }
    owner(old, addresses).map(|(_, id)| id)
}

/// The digest of the old text of an account, for a path, and its new ID.
///
/// The owner of an asset can name any account in a UID rule, also the account of a contract. So
/// a protocol account is one here as well.
fn party(old: &AccountController, addresses: &Addresses) -> Checked<(String, AccountId)> {
    Ok((digest(&text(old)?), holder(old, addresses)?))
}

fn require_path(path: &StatePath, expected: &str) -> Checked<()> {
    if path.as_ref() != expected {
        return Err(1099);
    }
    Ok(())
}

type Member = (String, AccountId);
type Identity = (String, [u8; 32]);

// Verify reciprocal references regardless of the order of storage keys.
// The full World decoder subsequently checks the asset, accounts and balances.
// Every entry has the path of its row, so a refusal can name it.
#[derive(Default)]
struct Inventory {
    policies: BTreeMap<Identity, AssetUidDailyWindowV1>,
    members: BTreeMap<Member, ([u8; 32], StatePath)>,
    bindings: BTreeMap<Member, ([u8; 32], StatePath)>,
    usage: Vec<(Identity, AssetUidDailyWindowV1, StatePath)>,
    systems: BTreeMap<Member, StatePath>,
    institutions: BTreeMap<Member, StatePath>,
    /// The institutions that an attestation or a link names.
    named: Vec<(Member, StatePath)>,
}

/// Rows that stop the conversion, by original path and reason.
type Refused = BTreeSet<(StatePath, u32)>;

impl Inventory {
    fn check(&self) -> Refused {
        let mut refused = Refused::new();
        for (own, other) in [
            (&self.members, &self.bindings),
            (&self.bindings, &self.members),
        ] {
            for (member, (uid, path)) in own {
                if other.get(member).is_none_or(|(theirs, _)| theirs != uid) {
                    refused.insert((path.clone(), 1127));
                }
            }
        }
        for (key, window, path) in &self.usage {
            if self.policies.get(key) != Some(window) {
                refused.insert((path.clone(), 1127));
            }
        }
        for (member, path) in &self.systems {
            if self.institutions.contains_key(member) || self.members.contains_key(member) {
                refused.insert((path.clone(), 1128));
            }
        }
        for (member, path) in &self.institutions {
            if self.members.contains_key(member) {
                refused.insert((path.clone(), 1128));
            }
        }
        for (member, path) in &self.named {
            if !self.institutions.contains_key(member) {
                refused.insert((path.clone(), 1128));
            }
        }
        refused
    }

    fn row(
        &mut self,
        path: StatePath,
        bytes: Vec<u8>,
        addresses: &Addresses,
        rekey: &mut Rekey<'_>,
    ) -> Checked<(StatePath, Vec<u8>)> {
        let (key, encoded) = match namespace(&path) {
            POLICY => {
                let old: Policy = canonical(&bytes, 1120)?;
                let def = digest(&old.asset_definition_id.to_string());
                require_path(&path, &format!("{POLICY}/{def}/{}", hex::encode(old.uid)))?;
                let mut accounts = BTreeSet::new();
                for controller in old.accounts {
                    let (_, account) = party(&controller, addresses)?;
                    if !accounts.insert(account.clone())
                        || self
                            .members
                            .insert((def.clone(), account), (old.uid, path.clone()))
                            .is_some()
                    {
                        return Err(1120);
                    }
                }
                let policy = AssetUidPolicyV1 {
                    asset_definition_id: old.asset_definition_id,
                    uid: old.uid,
                    revision: old.revision,
                    accounts,
                    holding_limit: old.holding_limit,
                    daily_window: old.daily_window,
                    daily_spend_limit: old.daily_spend_limit,
                    daily_outgoing_limit: old.daily_outgoing_limit,
                };
                policy.validate_shape().map_err(|_| 1120u32)?;
                if self
                    .policies
                    .insert((def, policy.uid), policy.daily_window)
                    .is_some()
                {
                    return Err(1120);
                }
                return Ok((path, native(&policy)?));
            }
            BINDING => {
                let old: Binding = canonical(&bytes, 1121)?;
                let def = digest(&old.asset_definition_id.to_string());
                let (before, account_id) = party(&old.account_id, addresses)?;
                require_path(&path, &format!("{BINDING}/{def}/{before}"))?;
                if self
                    .bindings
                    .insert((def.clone(), account_id.clone()), (old.uid, path.clone()))
                    .is_some()
                {
                    return Err(1121);
                }
                (
                    format!("{BINDING}/{def}/{}", digest(&account_id.to_string())),
                    native(&AssetUidBindingV1 {
                        asset_definition_id: old.asset_definition_id,
                        account_id,
                        uid: old.uid,
                    })?,
                )
            }
            USAGE => {
                let usage: AssetUidUsageV1 = canonical(&bytes, 1122)?;
                let def = digest(&usage.asset_definition_id.to_string());
                require_path(
                    &path,
                    &format!(
                        "{USAGE}/{def}/{}/{}",
                        hex::encode(usage.uid),
                        usage.day_start_ms
                    ),
                )?;
                if usage.spend_amount > usage.outgoing_amount
                    || usage.daily_window.day_start_ms(usage.day_start_ms) != Ok(usage.day_start_ms)
                {
                    return Err(1122);
                }
                self.usage
                    .push(((def, usage.uid), usage.daily_window, path.clone()));
                return Ok((path, bytes));
            }
            ENROLLMENT => {
                let entry: AssetUidEnrollmentV1 = canonical(&bytes, 1123)?;
                require_path(
                    &path,
                    &format!(
                        "{ENROLLMENT}/{}",
                        digest(&entry.asset_definition_id.to_string())
                    ),
                )?;
                if entry.activated_at_height == 0 {
                    return Err(1123);
                }
                return Ok((path, bytes));
            }
            SYSTEM => {
                let old: System = canonical(&bytes, 1124)?;
                let def = digest(&old.asset_definition_id.to_string());
                let (before, account_id) = party(&old.account_id, addresses)?;
                require_path(&path, &format!("{SYSTEM}/{def}/{before}"))?;
                let member = (def.clone(), account_id.clone());
                if old.revision == 0 || self.systems.insert(member, path.clone()).is_some() {
                    return Err(1124);
                }
                (
                    format!("{SYSTEM}/{def}/{}", digest(&account_id.to_string())),
                    native(&AssetUidSystemAccountV1 {
                        asset_definition_id: old.asset_definition_id,
                        account_id,
                        revision: old.revision,
                        enabled: old.enabled,
                    })?,
                )
            }
            READER => links::reader(&path, bytes, addresses)?,
            FI => {
                let old: Fi = canonical(&bytes, 1125)?;
                let def = digest(&old.asset_definition_id.to_string());
                let (before, record) = old.moved(addresses)?;
                require_path(&path, &format!("{FI}/{def}/{before}"))?;
                let member = (def.clone(), record.fi_account_id.clone());
                if record.revision == 0 || self.institutions.insert(member, path.clone()).is_some()
                {
                    return Err(1125);
                }
                (
                    format!("{FI}/{def}/{}", digest(&record.fi_account_id.to_string())),
                    native(&record)?,
                )
            }
            ATTESTATION => {
                let old: Attestation = canonical(&bytes, 1126)?;
                let def = digest(&old.asset_definition_id.to_string());
                let ([wallet, bank], record) = old.moved(addresses)?;
                let reference = hex::encode(record.reference_digest);
                require_path(
                    &path,
                    &format!("{ATTESTATION}/{def}/{wallet}/{bank}/{reference}"),
                )?;
                if record.revision == 0
                    || record.account_id == record.fi_account_id
                    || record.reference_digest == [0; 32]
                {
                    return Err(1126);
                }
                let member = (def.clone(), record.fi_account_id.clone());
                self.named.push((member, path.clone()));
                (
                    format!(
                        "{ATTESTATION}/{def}/{}/{}/{reference}",
                        digest(&record.account_id.to_string()),
                        digest(&record.fi_account_id.to_string())
                    ),
                    native(&record)?,
                )
            }
            LINK => {
                let (key, value, bank) = links::link(&path, &bytes, addresses)?;
                self.named.push((bank, path.clone()));
                (key, value)
            }
            _ if path.as_ref().starts_with(RECEIPT) => links::receipt(&path, &bytes, addresses)?,
            _ => return rekey.row(path, bytes),
        };
        Ok((key.parse().map_err(|_| 1099u32)?, encoded))
    }
}

fn namespace(path: &StatePath) -> &str {
    path.as_ref().split('/').next().unwrap_or_default()
}

fn parse(raw: &str) -> Checked<Storage> {
    if raw.is_empty() || raw.len() > LIMIT {
        return Err(1093);
    }
    json::Parser::new(raw)
        .preflight_document()
        .map_err(|_| 1093u32)?;
    let rows: Storage = json::from_str(raw).map_err(|_| 1093u32)?;
    if json::to_json_bounded(&rows, LIMIT).map_err(|_| 1094u32)? != raw {
        return Err(1094);
    }
    Ok(rows)
}

/// Reopen the exact commissioned image independently of the projection.
/// A reverted occurrence lock would allow a retired proposal to reappear.
pub(super) fn verify_reservations(raw: &str) -> Checked<()> {
    let storage = parse(raw)?;
    super::multisig_archive::verify_transition(&storage.blocks, storage.revert.keys())
}

/// Require the approved receipt in the converted State at the source tip, and no older one
/// in the source.
///
/// The conversion installs the receipt, not a block. It must not leave an undo row: a
/// reverted State would hold the new runtime without the receipt that explains it.
///
/// # Errors
///
/// 1334: the source holds a receipt already. 1335: the target has none, or an undo row for it.
/// 1336: the row is not the signed receipt of `request`. It may be no receipt at all, or its
/// signatures do not open.
pub(super) fn check_runtime_receipt(
    original: &str,
    target: &str,
    request: &iroha_core::runtime::lifecycle_activation::taira_migration::Request,
) -> Checked<()> {
    request
        .verify_stored(&receipt_row(original, target)?)
        .map_err(|_| 1336)
}

/// The one receipt row that the conversion added, from the finished text.
fn receipt_row(original: &str, target: &str) -> Checked<Vec<u8>> {
    use iroha_core::runtime::lifecycle_activation::taira_migration::CERTIFICATE_PATH;
    let key: StatePath = CERTIFICATE_PATH.parse().map_err(|_| 1334u32)?;
    let before = parse(original)?;
    if before.blocks.contains_key(&key) || before.revert.contains_key(&key) {
        return Err(1334);
    }
    let mut after = parse(target)?;
    if after.revert.contains_key(&key) {
        return Err(1335);
    }
    after.blocks.remove(&key).ok_or(1335)
}

/// Add the receipt of operation 1 to a converted table, as one current row.
///
/// The row gets no undo entry. The conversion installs it, not a block. The next block of the
/// chain replaces the undo rows of the source's last block with its own.
pub(super) fn install_receipt(converted: &str, receipt: &[u8]) -> Checked<String> {
    use iroha_core::runtime::lifecycle_activation::taira_migration::CERTIFICATE_PATH;
    let key: StatePath = CERTIFICATE_PATH.parse().map_err(|_| 1334u32)?;
    let mut storage = parse(converted)?;
    if storage.revert.contains_key(&key) || storage.blocks.insert(key, receipt.to_vec()).is_some() {
        return Err(1334);
    }
    encode(storage)
}

/// Require that a target holds every converted row of the source unchanged, in both images.
/// The conversion adds the runtime receipt to the current image and nothing else to this table.
pub(super) fn check_rows(converted: &str, target: &str) -> Checked<()> {
    use iroha_core::runtime::lifecycle_activation::taira_migration::CERTIFICATE_PATH;
    let key: StatePath = CERTIFICATE_PATH.parse().map_err(|_| 1337u32)?;
    let own = parse(converted)?;
    let mut given = parse(target)?;
    if given.blocks.remove(&key).is_none()
        || given.blocks != own.blocks
        || given.revert != own.revert
    {
        return Err(1337);
    }
    Ok(())
}

/// The finished table, and what does not simply go on in it.
struct Converted {
    storage: Storage,
    summary: Summary,
    left: Vec<Left>,
}

/// A row that stays in the archive, or goes on without a rule.
struct Left {
    path: StatePath,
    undo: bool,
    /// Why the row stays in the archive. `None`: no rule can convert this row of a contract, and
    /// the new table has it byte for byte.
    stay: Option<Stay>,
    /// [`Archived::digest`] of the original value.
    sha256: String,
}

impl Left {
    fn new(path: &StatePath, undo: bool, value: &Vec<u8>, stay: Option<Stay>) -> Checked<Self> {
        let text = json::to_json(value).map_err(|_| 1130u32)?;
        Ok(Self {
            path: path.clone(),
            undo,
            stay,
            sha256: Archived::digest(&text),
        })
    }
}

/// Finished rows by their new path, each with its original path.
type Finished = BTreeMap<StatePath, (StatePath, Option<Vec<u8>>)>;

/// Add a finished row. Two rows with one path stop the conversion, or both stay as they are.
fn put(
    rows: &mut Finished,
    refused: &mut Refused,
    key: StatePath,
    path: &StatePath,
    value: Option<Vec<u8>>,
) {
    if let Some((other, _)) = rows.get(&key) {
        refused.extend([(other.clone(), 1129), (path.clone(), 1129)]);
        return;
    }
    rows.insert(key, (path.clone(), value));
}

/// Convert the current and the undo image of the whole table.
///
/// An undo row restores the state before the newest block. Its key must name
/// the same row as the current image, so both move by the same rule.
///
/// Anybody can store anything in a contract. A contract row without a rule goes on byte for
/// byte, in both images: this release reads no storage of a contract before the contract has a
/// new program, and then only this program reads it. Every other row must have a rule.
///
/// # Errors
///
/// Names every native row that stops the conversion.
fn convert_rows(raw: &str, addresses: &Addresses, sources: &Sources) -> Result<Converted, Failed> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let source = parse(raw)?;
    let mut unread = BTreeSet::new();
    loop {
        let rows = match attempt(&source, addresses, sources, &unread) {
            Err(Failed::Rows(rows)) => rows,
            other => return other,
        };
        let (programs, native): (Vec<_>, Vec<_>) = rows
            .into_iter()
            .partition(|(path, _)| contract(path).is_some());
        if !native.is_empty() {
            return Err(Failed::Rows(native));
        }
        let before = unread.len();
        unread.extend(programs.into_iter().map(|(path, _)| path));
        // A row that stays as it is cannot be refused alone, so each round adds one.
        if unread.len() == before {
            return Err(Failed::Table(1129));
        }
    }
}

/// One conversion of the whole table, in which the rows of `unread` stay as they are.
fn attempt(
    source: &Storage,
    addresses: &Addresses,
    sources: &Sources,
    unread: &BTreeSet<StatePath>,
) -> Result<Converted, Failed> {
    let before = source
        .revert
        .iter()
        .filter_map(|(path, row)| row.as_ref().map(|row| (path, row.value.as_slice())));
    let mut rekey = Rekey::new(
        addresses,
        source
            .blocks
            .iter()
            .map(|(path, value)| (path, value.as_slice()))
            .chain(before),
    )?
    .with(&sources.pinned);
    let mut refused = Refused::new();
    let mut left = Vec::new();
    let mut inventory = Inventory::default();
    let mut current = Finished::new();
    let mut moved = BTreeMap::new();
    for (path, value) in &source.blocks {
        if unread.contains(path) {
            left.push(Left::new(path, false, value, None)?);
            put(
                &mut current,
                &mut refused,
                path.clone(),
                path,
                Some(value.clone()),
            );
            continue;
        }
        if let Some(stay) = rekey.stays(path, value)? {
            left.push(Left::new(path, false, value, Some(stay))?);
            continue;
        }
        match inventory.row(path.clone(), value.clone(), addresses, &mut rekey) {
            Ok((key, value)) => {
                put(&mut current, &mut refused, key.clone(), path, Some(value));
                moved.insert(path, key);
            }
            Err(code) => {
                refused.insert((path.clone(), code));
            }
        }
    }
    if refused.is_empty() {
        refused = inventory.check();
    }
    let mut undo = Finished::new();
    for (path, row) in &source.revert {
        let value = row.as_ref().map(|row| &row.value);
        if unread.contains(path) {
            if let Some(value) = value {
                left.push(Left::new(path, true, value, None)?);
            }
            if let Some((other, _)) = current.get(path)
                && other != path
            {
                refused.insert((other.clone(), 1129));
            }
            put(&mut undo, &mut refused, path.clone(), path, value.cloned());
            continue;
        }
        let now = moved.get(path);
        let row = match value {
            Some(value) => {
                if let Some(stay) = rekey.stays(path, value)? {
                    left.push(Left::new(path, true, value, Some(stay))?);
                    continue;
                }
                // The reciprocal checks above describe the current image only.
                Inventory::default()
                    .row(path.clone(), value.clone(), addresses, &mut rekey)
                    .and_then(|(key, value)| {
                        if now.is_some_and(|now| *now != key) {
                            return Err(1095);
                        }
                        Ok(Some((key, Some(value))))
                    })
            }
            None => match now {
                Some(now) => Ok(Some((now.clone(), None))),
                // The present row stays in the archive, or stops the conversion already.
                None if source.blocks.contains_key(path) => Ok(None),
                None => absent(path, &mut rekey),
            },
        };
        match row {
            Ok(Some((key, value))) => {
                // The undo row of one row must never name another row of the current image.
                if let Some((other, _)) = current.get(&key)
                    && other != path
                {
                    refused.extend([(other.clone(), 1129), (path.clone(), 1129)]);
                }
                put(&mut undo, &mut refused, key, path, value);
            }
            Ok(None) => {}
            Err(code) => {
                refused.insert((path.clone(), code));
            }
        }
    }
    let traces = rekey.traces()?;
    for (key, (path, value)) in current.iter().chain(&undo) {
        if !unread.contains(path) && traces.holds(key, value.as_deref()) {
            refused.insert((path.clone(), 1612));
        }
    }
    if !refused.is_empty() {
        return Err(Failed::Rows(refused.into_iter().collect()));
    }
    let blocks = current
        .into_iter()
        .filter_map(|(key, (_, value))| Some((key, value?)))
        .collect();
    let revert = undo
        .into_iter()
        .map(|(key, (_, value))| (key, value.map(|value| Before { value })))
        .collect();
    Ok(Converted {
        storage: Storage { revert, blocks },
        summary: rekey.summary(),
        left,
    })
}

/// The undo row of a row that the newest block wrote and removed again, if its new path can be
/// known. The path of some kinds is a digest of an account that no remaining row names. Such an
/// undo row says that a row is absent which is absent already, so it is left out.
fn absent(
    path: &StatePath,
    rekey: &mut Rekey<'_>,
) -> Checked<Option<(StatePath, Option<Vec<u8>>)>> {
    if matches!(
        namespace(path),
        BINDING | SYSTEM | READER | FI | ATTESTATION | LINK
    ) || path.as_ref().starts_with(RECEIPT)
    {
        return Ok(None);
    }
    Ok(rekey.absent(path)?.map(|key| (key, None)))
}

fn encode(storage: Storage) -> Checked<String> {
    let result = json::to_json_bounded(&storage, LIMIT).map_err(|_| 1130u32)?;
    parse(&result)?;
    Ok(result)
}

#[cfg(test)]
fn convert(raw: &str, addresses: &Addresses) -> Checked<String> {
    let converted = convert_rows(raw, addresses, &Sources::default());
    encode(converted.map_err(|failed| failed.code())?.storage)
}

/// Convert the table and take the multisig occurrences out of it.
///
/// # Errors
///
/// The first cause. [`blocked`] names all rows.
pub(super) fn custody(
    raw: &str,
    addresses: &Addresses,
    sources: &Sources,
    height: u64,
    time: u64,
    snapshot: [u8; 32],
) -> Checked<(String, super::multisig_archive::Evidence, Summary)> {
    let Converted {
        mut storage,
        summary,
        ..
    } = convert_rows(raw, addresses, sources).map_err(|failed| failed.code())?;
    let evidence = super::multisig_archive::split(
        height,
        time,
        snapshot,
        &mut storage.blocks,
        storage.revert.keys(),
        addresses,
    )?;
    Ok((encode(storage)?, evidence, summary))
}

#[cfg(test)]
#[path = "asset_state/row_tests.rs"]
mod row_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        asset::fi_link::AssetFiLinkAttestationV1,
        sccp::escrow::sccp_taira_xor_asset_definition_id as asset,
    };

    /// Every kind of asset row for one wallet, one institution and one system account.
    pub(super) fn fixture() -> (Storage, Addresses, [AccountController; 3]) {
        under([9; 32], [4; 32])
    }

    /// The same rows with this UID of the wallet and this reference of its institution.
    pub(super) fn under(
        uid: [u8; 32],
        reference_digest: [u8; 32],
    ) -> (Storage, Addresses, [AccountController; 3]) {
        let mut ids = Addresses::new();
        let mut storage = Storage {
            revert: BTreeMap::from([
                (
                    "lc/yesterday".parse().unwrap(),
                    Some(Before { value: vec![1, 2] }),
                ),
                ("lc/today".parse().unwrap(), None),
            ]),
            blocks: BTreeMap::from([
                ("multisig/proposal/example".parse().unwrap(), vec![77, 88]),
                ("lc/today".parse().unwrap(), vec![9]),
            ]),
        };
        let controllers = [3, 5, 7].map(|n| {
            let pair = KeyPair::from_seed(vec![n; 32], Algorithm::Ed25519);
            let controller = AccountController::single(pair.public_key().clone());
            let address = retired_literal(
                &predecessor_id_bytes(&controller).unwrap(),
                TAIRA_DISCRIMINANT,
            )
            .unwrap();
            ids.insert(address, controller.account_id().unwrap().to_string());
            controller
        });
        let [user, bank, system] = &controllers;
        let def = digest(&asset().to_string());
        let previous = |who: &AccountController| owner(who, &ids).unwrap().0;
        let daily_window = AssetUidDailyWindowV1::UtcDay;
        let mut add = |key: String, bytes: Vec<u8>| {
            assert!(storage.blocks.insert(key.parse().unwrap(), bytes).is_none())
        };
        add(
            format!("{POLICY}/{def}/{}", hex::encode(uid)),
            norito::encode_canonical(&Policy {
                asset_definition_id: asset(),
                uid,
                revision: 4,
                accounts: BTreeSet::from([user.clone()]),
                holding_limit: Some(40u32.into()),
                daily_window,
                daily_spend_limit: Some(7u32.into()),
                daily_outgoing_limit: None,
            })
            .unwrap(),
        );
        add(
            format!("{BINDING}/{def}/{}", previous(user)),
            norito::encode_canonical(&Binding {
                asset_definition_id: asset(),
                account_id: user.clone(),
                uid,
            })
            .unwrap(),
        );
        add(
            format!("{USAGE}/{def}/{}/0", hex::encode(uid)),
            native(&AssetUidUsageV1 {
                asset_definition_id: asset(),
                uid,
                daily_window,
                day_start_ms: 0,
                spend_amount: 1u32.into(),
                outgoing_amount: 2u32.into(),
            })
            .unwrap(),
        );
        add(
            format!("{ENROLLMENT}/{def}"),
            native(&AssetUidEnrollmentV1 {
                asset_definition_id: asset(),
                activated_at_height: 10,
            })
            .unwrap(),
        );
        add(
            format!("{SYSTEM}/{def}/{}", previous(system)),
            norito::encode_canonical(&System {
                asset_definition_id: asset(),
                account_id: system.clone(),
                revision: 11,
                enabled: false,
            })
            .unwrap(),
        );
        add(
            format!("{FI}/{def}/{}", previous(bank)),
            norito::encode_canonical(&Fi {
                asset_definition_id: asset(),
                fi_account_id: bank.clone(),
                revision: 2,
                enabled: true,
            })
            .unwrap(),
        );
        add(
            format!(
                "{ATTESTATION}/{def}/{}/{}/{}",
                previous(user),
                previous(bank),
                hex::encode(reference_digest)
            ),
            norito::encode_canonical(&Attestation {
                asset_definition_id: asset(),
                account_id: user.clone(),
                fi_account_id: bank.clone(),
                reference_digest,
                revision: 3,
                enabled: false,
            })
            .unwrap(),
        );
        (storage, ids, controllers)
    }

    #[test]
    fn reciprocal_rekey_preserves_usage_and_disabled_rows_without_adding_authority() {
        let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let (before, ids, controllers) = fixture();
        let [user, bank, system] = controllers.map(|c| c.account_id().unwrap());
        let after = parse(&convert(&json::to_json(&before).unwrap(), &ids).unwrap()).unwrap();
        assert_eq!(before.blocks.len(), after.blocks.len());
        assert_eq!(
            json::to_json(&before.revert).unwrap(),
            json::to_json(&after.revert).unwrap()
        );
        for (key, bytes) in &before.blocks {
            match namespace(key) {
                SYSTEM | BINDING | ATTESTATION | FI => assert!(!after.blocks.contains_key(key)),
                POLICY => {
                    let policy: AssetUidPolicyV1 = canonical(&after.blocks[key], 1120).unwrap();
                    assert_eq!(policy.accounts, BTreeSet::from([user.clone()]));
                    assert_eq!(policy.holding_limit, Some(40u32.into()));
                    assert_eq!(policy.revision, 4);
                }
                _ => assert_eq!(&after.blocks[key], bytes),
            }
        }
        let def = digest(&asset().to_string());
        let wallet = digest(&user.to_string());
        let institution = digest(&bank.to_string());
        let key = format!(
            "{ATTESTATION}/{def}/{wallet}/{institution}/{}",
            hex::encode([4; 32])
        );
        let row: AssetFiLinkAttestationV1 = canonical(&after.blocks[key.as_str()], 1126).unwrap();
        assert_eq!(
            (
                row.account_id,
                row.fi_account_id,
                row.reference_digest,
                row.revision,
                row.enabled
            ),
            (user, bank, [4; 32], 3, false)
        );
        let key = format!("{SYSTEM}/{def}/{}", digest(&system.to_string()));
        let system_record: AssetUidSystemAccountV1 =
            canonical(&after.blocks[key.as_str()], 1124).unwrap();
        assert_eq!(
            (
                system_record.account_id,
                system_record.revision,
                system_record.enabled
            ),
            (system, 11, false)
        );
    }

    #[test]
    fn whole_table_requires_exact_owners_paths_and_preimages() {
        let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let (mut table, mut ids, [user, bank, _]) = fixture();
        let check = |table: &Storage, ids: &Addresses| convert(&json::to_json(table).unwrap(), ids);
        let user_key =
            retired_literal(&predecessor_id_bytes(&user).unwrap(), TAIRA_DISCRIMINANT).unwrap();
        let original = ids
            .insert(user_key.clone(), bank.account_id().unwrap().to_string())
            .unwrap();
        assert_eq!(check(&table, &ids), Err(1098));
        ids.insert(user_key, original);
        let path = table
            .blocks
            .keys()
            .find(|k| namespace(k) == BINDING)
            .unwrap()
            .clone();
        // Created in the newest block: the undo key follows the current row.
        table.revert.insert(path.clone(), None);
        let after = parse(&check(&table, &ids).unwrap()).unwrap();
        let undo = after
            .revert
            .keys()
            .find(|k| namespace(k) == BINDING)
            .unwrap();
        assert_ne!(*undo, path);
        assert!(after.revert[undo].is_none() && after.blocks.contains_key(undo));
        // Changed in the newest block: the previous value moves as well.
        let value = table.blocks[&path].clone();
        table.revert.insert(path.clone(), Some(Before { value }));
        let after = parse(&check(&table, &ids).unwrap()).unwrap();
        let undo = after
            .revert
            .keys()
            .find(|k| namespace(k) == BINDING)
            .unwrap();
        assert_eq!(
            after.revert[undo].as_ref().unwrap().value,
            after.blocks[undo]
        );
        // Created and removed again: nothing names the account any more, and nothing is there.
        table.revert.clear();
        let gone: StatePath = format!("{SYSTEM}/a/b").parse().unwrap();
        table.revert.insert(gone, None);
        let after = parse(&check(&table, &ids).unwrap()).unwrap();
        assert!(after.revert.is_empty());
        table.revert.clear();
        let mut bytes = table.blocks.remove(&path).unwrap();
        assert_eq!(check(&table, &ids), Err(1127));
        let wrong: StatePath = format!("{path}/alias").parse().unwrap();
        table.blocks.insert(wrong.clone(), bytes.clone());
        assert_eq!(check(&table, &ids), Err(1099));
        table.blocks.remove(&wrong);
        bytes.push(0);
        table.blocks.insert(path, bytes);
        assert_eq!(check(&table, &ids), Err(1121));
    }

    #[test]
    fn orphan_attestation_or_noncanonical_input_is_refused() {
        let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let (mut table, ids, _) = fixture();
        assert!(convert(&format!("{} ", json::to_json(&table).unwrap()), &ids).is_err());
        table.blocks.retain(|k, _| namespace(k) != FI);
        assert_eq!(convert(&json::to_json(&table).unwrap(), &ids), Err(1128));
    }

    #[test]
    fn a_target_keeps_every_row_and_adds_only_the_runtime_receipt() {
        use iroha_core::runtime::lifecycle_activation::taira_migration::CERTIFICATE_PATH;
        let table = |rows: &[(&str, u8)], undo: &[&str]| {
            encode(Storage {
                revert: undo
                    .iter()
                    .map(|path| (path.parse().unwrap(), None))
                    .collect(),
                blocks: rows
                    .iter()
                    .map(|(path, byte)| (path.parse().unwrap(), vec![*byte]))
                    .collect(),
            })
            .unwrap()
        };
        // The undo rows of the source's last block stay as they are.
        let own = table(&[("sc/kept", 1), ("sc/other", 2)], &["sc/other"]);
        let kept = [("sc/kept", 1), ("sc/other", 2), (CERTIFICATE_PATH, 3)];
        let undo = ["sc/other"];
        let target = table(&kept, &undo);
        assert_eq!(check_rows(&own, &target), Ok(()));
        for refused in [
            own.clone(),
            table(&kept, &[]),
            // A block would leave this undo row. The conversion is not a block.
            table(&kept, &[CERTIFICATE_PATH]),
            table(&kept, &[CERTIFICATE_PATH, "sc/other"]),
            table(&kept, &["sc/other", "sc/kept"]),
            target.replace(r#""sc/other":null"#, r#""sc/other":{"value":[7]}"#),
            table(&kept[1..], &undo),
            table(&[("sc/kept", 9), kept[1], kept[2]], &undo),
            table(&[kept[0], kept[1], kept[2], ("sc/invented", 4)], &undo),
        ] {
            assert_ne!(refused, target);
            assert_eq!(check_rows(&own, &refused), Err(1337));
        }
    }

    #[test]
    fn the_receipt_is_one_new_current_row_and_is_installed_once() {
        use iroha_core::runtime::lifecycle_activation::taira_migration::CERTIFICATE_PATH;
        let (storage, _, _) = fixture();
        let own = encode(storage).unwrap();
        let target = install_receipt(&own, &[3, 4]).unwrap();
        assert_eq!(check_rows(&own, &target), Ok(()));
        let key: StatePath = CERTIFICATE_PATH.parse().unwrap();
        let rows = parse(&target).unwrap();
        assert_eq!(rows.blocks.get(&key), Some(&vec![3, 4]));
        assert!(!rows.revert.contains_key(&key));
        // A source that already names a receipt is another network or another cut.
        assert_eq!(install_receipt(&target, &[3, 4]), Err(1334));
        let mut undone = parse(&own).unwrap();
        undone.revert.insert(key, None);
        assert_eq!(install_receipt(&encode(undone).unwrap(), &[3]), Err(1334));
    }

    #[test]
    fn a_missing_receipt_an_undo_row_and_an_older_receipt_are_refused() {
        use iroha_core::runtime::lifecycle_activation::taira_migration::CERTIFICATE_PATH;
        let key: StatePath = CERTIFICATE_PATH.parse().unwrap();
        let own = encode(fixture().0).unwrap();
        let target = install_receipt(&own, &[3, 4]).unwrap();
        assert_eq!(receipt_row(&own, &target), Ok(vec![3, 4]));
        // The target lost its receipt.
        assert_eq!(receipt_row(&own, &own), Err(1335));
        // The conversion is not a block. An undo row would take the receipt away again, or
        // bring back a row that never was there.
        let undone = |table: &str, before: Option<Vec<u8>>| {
            let mut rows = parse(table).unwrap();
            rows.revert
                .insert(key.clone(), before.map(|value| Before { value }));
            encode(rows).unwrap()
        };
        for before in [None, Some(vec![3])] {
            assert_eq!(
                receipt_row(&own, &undone(&target, before.clone())),
                Err(1335)
            );
            // The source has never had a receipt, in no image.
            assert_eq!(receipt_row(&undone(&own, before), &target), Err(1334));
        }
        assert_eq!(receipt_row(&target, &target), Err(1334));
    }
}
