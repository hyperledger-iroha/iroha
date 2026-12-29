//! Reconstruct the whole private donor in memory. The only exported bytes are
//! an aggregate diagnostic. This path cannot commission an execution tip.
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use super::super::Wallet;
use super::{
    AccountId, AllocationBudget, Files, Generation, PrivateDirectory, Value, hash, identities, json,
};
use iroha_core::{
    smartcontracts::isi::multisig::TairaReservationCommitment,
    state::taira_successor::{cold, encoding},
};
use iroha_data_model::{
    runtime::lifecycle::ChangeSetV1, sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};

pub(super) const USAGE: &str = "native-state GENERATION SHA256 SOURCE RECEIPTS CATALOG CATALOG_SHA256 CUSTODY ALIASES CURRENCY DONOR DONOR_SHA256 [--rehearse-custody | --rehearse-runtime | --archive-terminal-support] NEW_DIR";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Strict,
    Archive,
    Runtime,
    Custody,
    /// Write the State for the cut. It installs the approved runtime and its receipt, and any
    /// refusal ends the conversion.
    Complete,
}

/// The cut that the caller has authenticated.
#[derive(Clone, Copy)]
pub(super) struct At {
    pub(super) height: u64,
    pub(super) block: [u8; 32],
    pub(super) source_snapshot: [u8; 32],
}

/// The signed objects that [`Mode::Complete`] installs or carries out. The caller has
/// verified them against the same cut.
#[derive(Clone, Copy)]
pub(super) struct Installed<'a> {
    pub(super) receipt: &'a [u8],
    pub(super) outcomes: &'a Outcomes,
}

const LIMIT: usize = iroha_adoption_import::OLD_SNAPSHOT_LIMIT;
const REPORT_LIMIT: usize = 65_536;
type Checked<T> = std::result::Result<T, u32>;
/// The members of one JSON object, each as its exact text.
pub(super) type Parts<'a> = BTreeMap<&'a str, Cow<'a, str>>;
type Status = BTreeMap<String, &'static str>;

// Retain large contract tables, signatures, fixed records and their undo
// images byte-for-byte. A DOM round trip could change numeric spelling or
// field order in authenticated data. Only decode the typed owners we change.
pub(in crate::migration) fn parts(input: &str) -> Checked<Parts<'_>> {
    bounded_parts(input, 1024)
}

fn bounded_parts(input: &str, maximum: usize) -> Checked<Parts<'_>> {
    let mut parser = json::Parser::new(input);
    let mut map = json::MapVisitor::new(&mut parser).map_err(|_| 1u32)?;
    if map.total_entries() > maximum {
        return Err(2);
    }
    let mut entries = Parts::new();
    while let Some(key) = map.next_key().map_err(|_| 3u32)? {
        let json::KeyRef::Borrowed(name) = key else {
            return Err(4);
        };
        let raw = map
            .parse_value_with_parser(|p| {
                p.skip_ws();
                let start = p.position();
                p.skip_value_lexical()?;
                Ok(&input[start..p.position()])
            })
            .map_err(|_| 5u32)?;
        if entries.insert(name, Cow::Borrowed(raw)).is_some() {
            return Err(6);
        }
    }
    map.finish().map_err(|_| 7u32)?;
    parser.skip_ws();
    if parser.position() != input.len() {
        return Err(8);
    }
    Ok(entries)
}

fn join(table: &Parts<'_>, order: &[&str]) -> Checked<String> {
    let mut size = 2usize;
    for (key, row) in table {
        size = size
            .checked_add(key.len() + 4)
            .and_then(|s| s.checked_add(row.len()))
            .filter(|n| *n <= LIMIT)
            .ok_or(9u32)?;
    }
    let mut out = String::new();
    out.try_reserve_exact(size).map_err(|_| 10u32)?;
    out.push('{');
    let mut seen = BTreeSet::new();
    for &k in order {
        if let Some(raw) = table.get(k) {
            if !seen.insert(k) || !k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
                return Err(11);
            }
            if seen.len() > 1 {
                out.push(',');
            }
            out.push('"');
            out.push_str(k);
            out.push_str("\":");
            out.push_str(raw);
        }
    }
    if seen.len() != table.len() {
        return Err(12);
    }
    out.push('}');
    Ok(out)
}

#[path = "reconstruct/archived.rs"]
pub(super) mod archived;
#[path = "reconstruct/authorization.rs"]
mod authorization;
use super::contracts::carry::{self, Carried, Outcomes, Refusal, Tables};
pub(super) use authorization::source_accounts;
pub(in crate::migration) use authorization::{review_cut, runtime_draft};

/// Verify the converted State at the source tip against its source.
///
/// The target is the source at A in the current encoding, plus the approved runtime, plus one
/// receipt row. No block has run on it yet. So the runtime tables have no undo rows, and the
/// contract storage has exactly the converted undo rows of the source's last block.
///
/// `outcomes` holds the decision for every stored program. The caller has verified it
/// against the authors' consents. The target must hold exactly the rows that this decision
/// and the authenticated source give. This does not admit a lifecycle event. The
/// authenticated donor has no pending change and therefore no sixth Scheduled row.
///
/// # Errors
///
/// Returns the first difference. It names a program if it concerns one.
pub(in crate::migration) fn verify_carried(
    source: &str,
    target_sccp: &str,
    target_world: &Parts<'_>,
    source_height: u64,
    request: &iroha_core::runtime::lifecycle_activation::taira_migration::Request,
    outcomes: &Outcomes,
    committee: &[iroha_crypto::PublicKey],
    inputs: &PrivateDirectory,
) -> Result<(), Refusal> {
    verify_against(
        source,
        target_sccp,
        target_world,
        source_height,
        outcomes,
        committee,
        inputs,
        |before, after| super::asset_state::check_runtime_receipt(before, after, request),
    )
}

/// [`verify_carried`] for a State with a receipt that nobody signed. The receipt check must
/// refuse with 1336, and all other checks must pass.
///
/// 1336 has two causes: the bytes in the row are no receipt at all, or their signatures do not
/// open. The rehearsal installs a plain text, so it is the first cause. A run that passes here
/// shows that the row is in its place and that everything else agrees. It does not show that
/// only the signatures are missing.
#[cfg(test)]
pub(super) fn verify_unsigned(
    source: &str,
    target_sccp: &str,
    target_world: &Parts<'_>,
    source_height: u64,
    request: &iroha_core::runtime::lifecycle_activation::taira_migration::Request,
    outcomes: &Outcomes,
    committee: &[iroha_crypto::PublicKey],
    inputs: &PrivateDirectory,
) -> Result<(), Refusal> {
    const NOT_SIGNED: u32 = 1336;
    verify_against(
        source,
        target_sccp,
        target_world,
        source_height,
        outcomes,
        committee,
        inputs,
        |before, after| match super::asset_state::check_runtime_receipt(before, after, request) {
            Err(NOT_SIGNED) => Ok(()),
            Ok(()) => Err(NOT_SIGNED),
            other => other,
        },
    )
}

/// `receipt` checks the one added row. It gets the contract storage of the source and of the
/// target.
fn verify_against(
    source: &str,
    target_sccp: &str,
    target_world: &Parts<'_>,
    source_height: u64,
    outcomes: &Outcomes,
    committee: &[iroha_crypto::PublicKey],
    inputs: &PrivateDirectory,
    receipt: impl FnOnce(&str, &str) -> Checked<()>,
) -> Result<(), Refusal> {
    // Account IDs are printed and compared below. Their text depends on the network that the
    // thread has entered, and the caller may have entered none.
    let _network = super::ChainDiscriminantGuard::enter(super::TAIRA_DISCRIMINANT);
    let mut state = parts(source)?;
    super::sccp::verify_transfers(state.get("sccp").ok_or(654u32)?, target_sccp)?;
    let source_world = state.remove("world").ok_or(1286u32)?;
    let mut original = parts(&source_world)?;
    // The target has the stakes and balances after this step. `source` stays the original text.
    super::stakes::settle(&mut state, &mut original, source_height).map_err(u32::from)?;
    super::policy::verify_staking_transition(
        original.get("parameters").ok_or(1300u32)?,
        target_world.get("parameters").ok_or(1300u32)?,
        &super::policy::recover_staking(
            inputs,
            &super::authenticated_origin(inputs).map_err(|_| 1313u32)?,
        )?,
    )?;
    super::lane_custody::same_policy(
        original.get("parameters").ok_or(1300u32)?,
        target_world.get("parameters").ok_or(1300u32)?,
    )?;
    super::asset_state::verify_reservations(
        target_world.get("smart_contract_state").ok_or(1320u32)?,
    )?;
    let root = original.get("runtime_selection").ok_or(1286u32)?;
    let retained = super::runtime::historical::retained_journal(
        original.get("runtime_change_sets").ok_or(1286u32)?,
        root,
        source_height,
        committee,
    )?;
    let (projection, draft) = projected_runtime(&original, source_height)?;
    super::runtime::boundary::review(&retained, &draft, source_height)?;
    receipt(
        original.get("smart_contract_state").ok_or(1334u32)?,
        target_world.get("smart_contract_state").ok_or(1335u32)?,
    )?;
    let accounts = verify_tables(
        &state,
        &original,
        target_world,
        outcomes,
        &retained,
        &projection,
    )?;
    let (rows, evidence, _) = super::asset_state::custody(
        original.get("smart_contract_state").ok_or(1334u32)?,
        &accounts.addresses,
        &super::asset_state::Sources::read(&original)?,
        source_height,
        source_time(&state)?,
        hash(source.as_bytes()),
    )?;
    evidence.recheck()?;
    super::asset_state::check_rows(
        &rows,
        target_world.get("smart_contract_state").ok_or(1341u32)?,
    )?;
    Ok(())
}

/// Compare the lanes, the contract tables, the triggers, the runtime and the balances of a
/// finished target with the source. Return the accounts of the source for the comparison of the
/// storage rows.
///
/// Every converter below enters the network of the original addresses itself.
fn verify_tables(
    state: &Parts<'_>,
    original: &Parts<'_>,
    target_world: &Parts<'_>,
    outcomes: &Outcomes,
    retained: &str,
    projection: &Projection,
) -> Result<authorization::Accounts, Refusal> {
    let accounts = authorization::source_accounts(original)?;
    let table = |name| {
        target_world
            .get(name)
            .map(|raw| raw.as_ref())
            .ok_or(1341u32)
    };
    super::lane_custody::verify(
        original.get("sumeragi_lanes").ok_or(1651u32)?,
        table("sumeragi_lanes")?,
        lane_stake(state)?,
        &accounts.addresses,
    )?;
    let carried = carry_contracts(
        original,
        &accounts.bindings,
        &accounts.addresses,
        Some(outcomes),
    )?;
    carry::verify(
        &carried,
        Tables {
            codes: table("contract_code")?,
            manifests: table("contract_manifests")?,
            instances: table("contract_instances")?,
            bindings: table("contract_subject_bindings")?,
            triggers: table("triggers")?,
        },
    )?;
    check_runtime_images(target_world, retained, projection)?;
    verify_balances(original, target_world, &accounts.addresses)?;
    Ok(accounts)
}

/// Compare accounts, controllers, balances, definitions, aliases and the sums of offline money
/// of a finished target World with the source World. No converter takes part.
///
/// `inventory::compare` begins with this comparison. [`verify_carried`] repeats it, because it
/// reads the State from a file, and an earlier comparison says nothing about the file.
///
/// # Errors
///
/// 80: a World has no offline ledger. Otherwise the codes of `wallet::verify_sums` and
/// `ledger::verify`.
pub(super) fn verify_balances(
    source: &Parts<'_>,
    target: &Parts<'_>,
    addresses: &BTreeMap<String, String>,
) -> Checked<super::ledger::Compared> {
    let ledger =
        |world: &Parts<'_>| decode_wallet(world.get("kagemusha_wallet_ledger").ok_or(80u32)?);
    super::wallet::verify_sums(&ledger(source)?, &ledger(target)?)?;
    super::ledger::verify(source, target, addresses)
}

/// The source's stake tables that explain the signer bindings of its native lanes.
fn lane_stake<'a>(state: &'a Parts<'_>) -> Checked<super::lane_custody::Stake<'a>> {
    let table = |name| state.get(name).map(AsRef::as_ref).ok_or(55u32);
    Ok(super::lane_custody::Stake {
        validators: table("public_lane_validators")?,
        custody: table("public_lane_stake_custody")?,
    })
}

/// Creation time of the newest source block.
fn source_time(state: &Parts<'_>) -> Checked<u64> {
    let tip = parts(state.get("native_execution_tip").ok_or(1290u32)?)?;
    let current = parts(tip.get("blocks").ok_or(1290u32)?)?;
    json::from_str(current.get("creation_time_ms").ok_or(1290u32)?).map_err(|_| 1290)
}

/// Carry the contract tables of a source World. `bindings` is the lifecycle table after its
/// account identifiers moved. Without a decision every program is kept and refused.
fn carry_contracts(
    world: &Parts<'_>,
    bindings: &str,
    addresses: &BTreeMap<String, String>,
    outcomes: Option<&Outcomes>,
) -> Result<Carried, Refusal> {
    let table = |name| world.get(name).map(|raw| raw.as_ref()).ok_or(1103u32);
    let _network = super::ChainDiscriminantGuard::enter(super::TAIRA_DISCRIMINANT);
    let bindings =
        encoding::owner_table("contract_subject_bindings", bindings).map_err(|_| 88u32)?;
    let triggers = super::triggers::convert(table("triggers")?, addresses)?;
    let source = Tables {
        codes: table("contract_code")?,
        manifests: table("contract_manifests")?,
        instances: table("contract_instances")?,
        bindings: &bindings,
        triggers: &triggers,
    };
    let retained;
    let outcomes = match outcomes {
        Some(outcomes) => outcomes,
        None => {
            retained = carry::retain_all(
                source.codes,
                source.manifests,
                source.instances,
                source.bindings,
            )?;
            &retained
        }
    };
    carry::carry(source, addresses, outcomes)
}

struct Projection {
    root: String,
    definitions: String,
}

// Native cold inspection checks the canonical codec first. Compare the complete
// publication map, including inactive publications.
//
// Both images of the converted State carry the approved runtime, so there is no undo row:
// not for the selection, and not for the added definitions. An undo row would restore the
// old selection. The current release does not know its services profile, so a State with
// such an undo image cannot be opened. The next block writes its own undo rows.
fn check_runtime_images(
    target: &Parts<'_>,
    retained: &str,
    projection: &Projection,
) -> Checked<()> {
    if target.get("runtime_change_sets").map(|s| s.as_ref()) != Some(retained) {
        return Err(1281);
    }
    let root = parts(target.get("runtime_selection").ok_or(1286u32)?)?;
    let defs = parts(target.get("runtime_definitions").ok_or(1286u32)?)?;
    if root.len() != 2 || root.get("blocks").map(|s| s.as_ref()) != Some(projection.root.as_str()) {
        return Err(1282);
    }
    if root.get("revert").map(|s| s.as_ref()) != Some("null") {
        return Err(1283);
    }
    // The pinned catalog has 1,241 publications before the seven additions.
    const MAX_PUBLICATIONS: usize = 2048;
    if defs.len() != 2
        || bounded_parts(defs.get("blocks").ok_or(1284u32)?, MAX_PUBLICATIONS)?
            != bounded_parts(&projection.definitions, MAX_PUBLICATIONS)?
    {
        return Err(1284);
    }
    if defs.get("revert").map(|s| s.as_ref()) != Some("{}") {
        return Err(1285);
    }
    Ok(())
}

fn value(s: &str) -> Checked<Value> {
    json::from_str(s).map_err(|_| 13)
}
fn blocks(v: &Value) -> Checked<&json::Map> {
    v.as_object()
        .and_then(|x| x.get("blocks"))
        .and_then(Value::as_object)
        .ok_or(14)
}
fn encode(v: &Value) -> Checked<String> {
    json::to_json_bounded(v, LIMIT).map_err(|_| 15)
}

// A projected subset must match every independent owner and amount. It is
// never copied over an original table. The original can have further rows.
fn subset(full: &Value, expected: &Value) -> Checked<()> {
    let all = blocks(full)?;
    if blocks(expected)?.iter().any(|(k, v)| all.get(k) != Some(v)) {
        return Err(16);
    }
    Ok(())
}

const IDENTITIES: &[&str] = &[
    "accounts",
    "account_aliases",
    "account_rekey_records",
    "account_recovery_policies",
    "account_recovery_requests",
    "contract_subject_bindings",
    "asset_definitions",
    "assets",
    "asset_metadata",
];

struct Census {
    accounts: usize,
    balances: usize,
    aliases: usize,
    controllers: usize,
    addresses: BTreeMap<String, String>,
}

/// The tables of the original World that name its accounts.
fn account_tables(world: &Parts<'_>) -> Checked<Value> {
    if world.contains_key("account_controllers") {
        return Err(17);
    }
    let mut original = json::Map::new();
    for &name in IDENTITIES.iter().chain(
        [
            "asset_escrows",
            "vpn_leases",
            "bonds",
            "nft_custody_records",
            "game_sessions",
            "parameters",
        ]
        .iter(),
    ) {
        original.insert(name.to_owned(), value(world.get(name).ok_or(18u32)?)?);
    }
    Ok(Value::Object(original))
}

/// Name every account whose policy is too large for this release, for the text of a refusal.
///
/// The original network had no limit but 65,535 members, and anybody could register such an
/// account there. Its address can have more than a million symbols, so the line has its start,
/// its length and its digest.
pub(super) fn too_large(world: &Parts<'_>) -> Vec<String> {
    use iroha_adoption_import::{
        decode_retired_literal, predecessor::PredecessorAddressError as Cause, rekey_controller_id,
    };
    use iroha_data_model::account::MultisigPolicyError;
    let images = world.get("accounts").and_then(|table| parts(table).ok());
    let mut lines = BTreeSet::new();
    for image in images.iter().flat_map(|images| images.values()) {
        for old in bounded_parts(image, usize::MAX).unwrap_or_default().keys() {
            let refused = decode_retired_literal(old, super::TAIRA_DISCRIMINANT)
                .and_then(|id| rekey_controller_id(&id));
            if let Err(
                cause @ (Cause::DecodeResourceLimit
                | Cause::InvalidMultisigPolicy(MultisigPolicyError::PolicyTooLarge {
                    ..
                })),
            ) = refused
            {
                let start: String = old.chars().take(40).collect();
                lines.insert(format!(
                    "the account {start}... ({} symbols, SHA-256 of its address {}): {cause}",
                    old.chars().count(),
                    hex::encode(hash(old.as_bytes()))
                ));
            }
        }
    }
    lines.into_iter().collect()
}

/// The old and new text of every account of the State and of a list of old addresses.
pub(super) fn listed_addresses(
    world: &Parts<'_>,
    escrow: &AccountId,
    listed: &[&str],
) -> Checked<BTreeMap<String, String>> {
    address_texts(identities::with_listed(
        &account_tables(world)?,
        escrow,
        listed,
    )?)
}

fn address_texts(
    mapping: impl IntoIterator<Item = (String, AccountId)>,
) -> Checked<BTreeMap<String, String>> {
    let mut addresses = BTreeMap::new();
    for (old, id) in mapping {
        let address = json::to_value(&id).map_err(|_| 30u32)?;
        addresses.insert(old, address.as_str().ok_or(31u32)?.to_owned());
    }
    Ok(addresses)
}

pub(super) fn account_projection(
    world: &Parts<'_>,
    escrow: &AccountId,
) -> Checked<(Value, BTreeMap<String, String>)> {
    let mut data = account_tables(world)?;
    let mapping = identities::convert(&mut data, escrow)?;
    Ok((data, address_texts(mapping)?))
}

/// Count the current accounts, those of them with a controller, the aliases and the balances.
///
/// A protocol account has no controller, and the original network always has one. A former ID in
/// the history of an alias keeps its controller although it is no account. It does not count.
fn count(converted: &json::Map) -> Checked<[usize; 4]> {
    let rows = |name: &str| blocks(converted.get(name).ok_or(20u32)?);
    let accounts = rows("accounts")?;
    let controllers = rows("account_controllers")?
        .keys()
        .filter(|id| accounts.contains_key(*id))
        .count();
    let accounts = accounts.len();
    let balances = rows("assets")?.len();
    if accounts == 0 || controllers >= accounts || balances == 0 {
        return Err(21);
    }
    Ok([
        accounts,
        controllers,
        rows("account_aliases")?.len(),
        balances,
    ])
}

fn owners(
    world: &mut Parts<'_>,
    expected: &Parts<'_>,
    escrow: &AccountId,
    status: &mut Status,
) -> Checked<Census> {
    let (data, addresses) = account_projection(world, escrow)?;
    let converted = data.as_object().ok_or(19u32)?;
    let get = |k: &str| converted.get(k).ok_or(20u32);
    let [accounts, controllers, aliases, balances] = count(converted)?;
    for &name in &[
        "accounts",
        "account_controllers",
        "assets",
        "asset_definitions",
        "account_aliases",
    ] {
        subset(get(name)?, &value(expected.get(name).ok_or(22u32)?)?).map_err(|_| match name {
            "accounts" => 23u32,
            "account_controllers" => 24,
            "assets" => 25,
            "asset_definitions" => 26,
            _ => 27,
        })?;
    }
    for name in IDENTITIES.iter().copied().chain(["account_controllers"]) {
        let previous = world.insert(name, Cow::Owned(both_images(get(name)?)?));
        status.insert(
            format!("world.{name}"),
            if previous.is_none() {
                "added"
            } else {
                "converted"
            },
        );
    }
    Ok(Census {
        accounts,
        balances,
        aliases,
        controllers,
        addresses,
    })
}

/// Write a converted table with its undo rows first, as Core stores it.
fn both_images(table: &Value) -> Checked<String> {
    let fields = table.as_object().ok_or(28u32)?;
    if fields.len() != 2 || !fields.contains_key("blocks") || !fields.contains_key("revert") {
        return Err(29);
    }
    Ok(format!(
        "{{\"revert\":{},\"blocks\":{}}}",
        encode(&fields["revert"])?,
        encode(&fields["blocks"])?
    ))
}

// Re-key an owner of a direct storage map, including the undo image. A
// collision, an unknown principal or a malformed row invalidates the cut.
// The value belongs to the original application and remains opaque.
fn owner_keys(raw: &str, addresses: &BTreeMap<String, String>) -> Checked<String> {
    let fields = parts(raw)?;
    let mut rebuilt = Parts::new();
    for name in ["revert", "blocks"] {
        let input = fields.get(name).ok_or(32u32)?;
        let mut parser = json::Parser::new(input);
        let mut map = json::MapVisitor::new(&mut parser).map_err(|_| 33u32)?;
        if map.total_entries() > addresses.len() {
            return Err(34);
        }
        let mut output = BTreeMap::new();
        while let Some(key) = map.next_key().map_err(|_| 35u32)? {
            let new = addresses.get(key.as_str()).ok_or(36u32)?;
            let data = map
                .parse_value_with_parser(|p| {
                    p.skip_ws();
                    let start = p.position();
                    p.skip_value_lexical()?;
                    Ok(&input[start..p.position()])
                })
                .map_err(|_| 37u32)?;
            if output.insert(new, data).is_some() {
                return Err(38);
            }
        }
        map.finish().map_err(|_| 39u32)?;
        let mut text = String::from("{");
        for (i, (key, entry)) in output.iter().enumerate() {
            if i > 0 {
                text.push(',');
            }
            text.push_str(&json::to_json(key.as_str()).map_err(|_| 40u32)?);
            text.push(':');
            text.push_str(entry);
        }
        text.push('}');
        rebuilt.insert(name, Cow::Owned(text));
    }
    if fields.len() != rebuilt.len() {
        return Err(41);
    }
    join(&rebuilt, &["revert", "blocks"])
}

// Only schema members and numeric codes are exported. Preserve the first
// cause even if the subsequent cold decode rejects the same field.
#[derive(Default)]
struct Refusals {
    custody: Option<Custody>,
    contracts: Option<carry::Summary>,
    program: Option<String>,
    /// The refused trigger and its owner.
    trigger: Option<String>,
    /// What the refusal of the Parliament stores is about.
    parliament: Option<String>,
    /// Each row of the open tables that stops the conversion: its key, its owner and the act
    /// that ends it on the original network.
    rows: Vec<String>,
    first: Option<u32>,
    fields: BTreeMap<String, Vec<u32>>,
}

/// Read-only commitments. Neither the projected metadata nor the isolated
/// storage view is returned. Execution refusals remain visible independently
/// of a successful storage-only read.
#[derive(norito::derive::JsonSerialize)]
struct Custody {
    archived_changes: usize,
    proposed_height: u64,
    proposed_change_sha256: String,
    historical_sha256: String,
    journal_sha256: String,
    multisig_sha256: String,
    state_rows_sha256: String,
    split_storage_read: bool,
    storage_read: bool,
    executable: bool,
}

/// Each code names a missing authorization: 1239 the runtime receipt, 1198 the decision
/// for every stored program, and 1287 the approved multisig archive.
fn require_blockers(report: &Refusals) -> Checked<()> {
    for (key, cause) in [
        ("world.runtime_change_sets", 1239),
        ("world.contract_code", 1198),
        ("world.contract_manifests", 1198),
    ] {
        if report.fields.get(key).and_then(|v| v.first()) != Some(&cause) {
            return Err(1280);
        }
    }
    Ok(())
}

impl Refusals {
    // A split read leaves the runtime, code, manifests and multisig archive
    // blocked. A second refusal on any of them, or any refusal of the verified
    // bridge transfers, is a failed read.
    fn split_read_matches(&self, keyed: bool) -> bool {
        keyed
            && require_blockers(self).is_ok()
            && self.fields.len() == 4
            && self.fields.values().all(|codes| codes.len() == 1)
            && self
                .fields
                .get("world.smart_contract_state")
                .map(Vec::as_slice)
                == Some(&[1287][..])
    }

    fn reject(&mut self, status: &mut Status, key: String, code: u32) {
        self.first.get_or_insert(code);
        status.insert(key.clone(), "rejected");
        let codes = self.fields.entry(key).or_default();
        if !codes.contains(&code) {
            codes.push(code);
        }
    }
}

fn record_failure(status: &mut Status, diagnostic: &mut Refusals, error: cold::ColdError) {
    let field = error.field();
    for k in [
        field.to_owned(),
        format!("state.{field}"),
        format!("world.{field}"),
    ] {
        if status.contains_key(&k) {
            diagnostic.reject(status, k, error.code());
            return;
        }
    }
    diagnostic.reject(status, "state.world".into(), error.code());
}

fn checked_source<'a>(
    s: &'a str,
    scope: &str,
    names: &[&str],
    status: &mut Status,
) -> Checked<Parts<'a>> {
    let rows = parts(s)?;
    for &name in rows.keys() {
        if !names.contains(&name) {
            return Err(if scope == "state" { 42 } else { 43 });
        }
        status.insert(format!("{scope}.{name}"), "retained");
    }
    Ok(rows)
}

// Core's Storage uses JsonKeyCodec. Generic BTreeMap JSON keys have
// a different contract. Round-trip the complete, ordered storage image.
pub(super) fn encode_wallet(rows: &Wallet) -> Checked<String> {
    use json::JsonKeyCodec as _;
    let mut blocks = BTreeMap::new();
    for (key, row) in rows {
        let mut quoted = String::new();
        key.encode_json_key(&mut quoted);
        let text = json::from_str::<String>(&quoted).map_err(|_| 83u32)?;
        if blocks.insert(text, row.clone()).is_some() {
            return Err(84);
        }
    }
    let encoded = json::to_json_bounded(&blocks, LIMIT).map_err(|_| 78u32)?;
    Ok(format!("{{\"revert\":{{}},\"blocks\":{encoded}}}"))
}

pub(super) fn decode_wallet(raw: &str) -> Checked<Wallet> {
    use iroha_data_model::kagemusha::KagemushaWalletLedgerKeyV1;
    use json::JsonKeyCodec as _;
    let fields = parts(raw)?;
    if fields.len() != 2 || fields.get("revert").map(|v| v.as_ref()) != Some("{}") {
        return Err(73);
    }
    let input = fields.get("blocks").ok_or(74u32)?;
    let blocks: BTreeMap<String, Vec<u8>> = json::from_str(input).map_err(|_| 75u32)?;
    let mut rows = Wallet::new();
    for (text, row) in blocks {
        let key = KagemushaWalletLedgerKeyV1::decode_json_key(&text).map_err(|_| 85u32)?;
        if rows.insert(key, row).is_some() {
            return Err(86);
        }
    }
    if encode_wallet(&rows)? != raw {
        return Err(87);
    }
    Ok(rows)
}

fn wallet(
    raw: &str,
    projection: Option<&str>,
    originals: &Wallet,
    addresses: &BTreeMap<String, String>,
    history: &[u8],
    source_snapshot: [u8; 32],
) -> Checked<String> {
    if &decode_wallet(raw)? != originals {
        return Err(76);
    }
    let projection = projection.map(decode_wallet).transpose()?;
    let merged = super::wallet::merge(
        originals,
        projection.as_ref(),
        addresses,
        history,
        source_snapshot,
    )?;
    encoding::wallet_generation(&merged).map_err(|_| 77u32)?;
    let field = encode_wallet(&merged)?;
    if decode_wallet(&field)? != merged {
        return Err(79);
    }
    Ok(field)
}

// The owner is the address that registered the child. Never replace it with
// a current alias owner, or modify the authenticated child registration.
fn dataspaces(raw: &str, addresses: &BTreeMap<String, String>) -> Checked<String> {
    use iroha_data_model::private_dataspace::PrivateDataspaceRegistry;
    let registry = |raw: &str| -> Checked<String> {
        let mut expected = value(raw)?;
        let Value::Object(ref mut data) = expected else {
            return Err(801);
        };
        let Some(Value::Array(rows)) = data.get_mut("records") else {
            return Err(802);
        };
        for row in rows {
            let Value::Object(record) = row else {
                return Err(803);
            };
            let Some(Value::String(owner)) = record.get_mut("owner") else {
                return Err(804);
            };
            *owner = addresses.get(owner.as_str()).ok_or(805u32)?.clone();
        }
        let typed =
            json::from_value::<PrivateDataspaceRegistry>(expected.clone()).map_err(|_| 806u32)?;
        typed.validate().map_err(|_| 807u32)?;
        let bytes = json::to_json_bounded(&typed, LIMIT).map_err(|_| 808u32)?;
        if value(&bytes)? != expected {
            return Err(809);
        }
        Ok(bytes)
    };
    let cell = parts(raw)?;
    if cell.len() != 2 {
        return Err(810);
    }
    let current = registry(cell.get("blocks").ok_or(811u32)?)?;
    let undo = match cell.get("revert").ok_or(812u32)?.as_ref() {
        "null" => "null".to_string(),
        prior => {
            let wrapped = parts(prior)?;
            if wrapped.len() != 1 {
                return Err(813);
            }
            let registry = registry(wrapped.get("value").ok_or(814u32)?)?;
            format!("{{\"value\":{registry}}}")
        }
    };
    Ok(format!("{{\"revert\":{undo},\"blocks\":{current}}}"))
}

// The staged native transitions have already been independently checked
// against the election schedule, authorized committee, and beacon pulses.
// Bind them to every original row, including the empty undo table. The
// only permitted new field is an empty list of PQ readiness statements.
fn check_transitions(original: &str, staged: &str) -> Checked<()> {
    let mut before = value(original)?;
    let expected = value(staged)?;
    let Value::Object(ref mut storage) = before else {
        return Err(90);
    };
    if storage.len() != 2 || storage.get("revert") != Some(&Value::Object(json::Map::new())) {
        return Err(91);
    }
    let Some(Value::Object(rows)) = storage.get_mut("blocks") else {
        return Err(92);
    };
    if rows.is_empty() {
        return Err(93);
    }
    for row in rows.values_mut() {
        let Value::Object(record) = row else {
            return Err(94);
        };
        if record.len() != 4
            || !record.contains_key("preparation")
            || !record.contains_key("outcome")
            || record.get("credentials") != Some(&Value::Null)
            || record.get("readiness") != Some(&Value::Array(Vec::new()))
        {
            return Err(95);
        }
        record.insert("pq_readiness".into(), Value::Array(Vec::new()));
    }
    if before != expected {
        return Err(96);
    }
    Ok(())
}

// The original signed donor remains immutable. This path can only review
// a candidate in memory. It cannot publish a reduced governance history.
pub(super) fn historical_ballots(
    world: &Parts<'_>,
    sccp: &str,
    height: u64,
) -> Result<super::parliament::Closed, super::parliament::Refusal> {
    let get = |k| world.get(k).map(|v| v.as_ref()).ok_or(1105u32);
    let [attempts, boards, registrations, proposals] = super::parliament::FIELDS;
    super::parliament::close(&super::parliament::Cut {
        height,
        stores: [
            get(attempts)?,
            get(boards)?,
            get(registrations)?,
            get(proposals)?,
        ],
        due: get("parliament_anonymous_due")?,
        runtime_enactments: world
            .get("parliament_anonymous_runtime_enactments")
            .map(|s| s.as_ref()),
        ordinary_attempts: get("parliament_attempts")?,
        histories: get("account_rekey_records")?,
        revisions: super::sccp::historical_revisions(sccp)?,
    })
}

// Check the complete publication map before installing anything in the
// disposable World. Both cells have empty undo at these two cuts. Preserve
// their donor undo exactly. Never add an activation to the source journal.
fn projected_runtime(world: &Parts<'_>, height: u64) -> Checked<(Projection, ChangeSetV1)> {
    use super::runtime_plan::Draft;
    use norito::json::JsonKeyCodec;
    const ROOT: &str = "runtime_selection";
    const DEFS: &str = "runtime_definitions";
    const NEW: &str = "parliament_anonymous_runtime_enactments";
    let select = parts(world.get(ROOT).ok_or(1240u32)?)?;
    let published = parts(world.get(DEFS).ok_or(1241u32)?)?;
    if select.len() != 2
        || published.len() != 2
        || select.get("revert").map(|s| s.as_ref()) != Some("null")
        || published.get("revert").map(|s| s.as_ref()) != Some("{}")
        || world.contains_key(NEW)
    {
        return Err(1242);
    }
    let (draft, descriptors, change) = Draft::project(
        select.get("blocks").ok_or(1243u32)?,
        published.get("blocks").ok_or(1244u32)?,
        height.checked_add(1).ok_or(1245u32)?,
    )?;
    if change.qualification != [0; 32] {
        return Err(1246);
    }
    let mut keyed = BTreeMap::new();
    for (id, descriptor) in descriptors {
        let mut raw = String::new();
        id.encode_json_key(&mut raw);
        let name = json::from_str::<String>(&raw).map_err(|_| 1247u32)?;
        if keyed.insert(name, descriptor).is_some() {
            return Err(1248);
        }
    }
    let root = json::to_json_bounded(&draft.selection, 4 << 20).map_err(|_| 1249u32)?;
    let defs = json::to_json_bounded(&keyed, 64 << 20).map_err(|_| 1250u32)?;
    Ok((
        Projection {
            root,
            definitions: defs,
        },
        change,
    ))
}

fn review_runtime(world: &mut Parts<'_>, status: &mut Status, height: u64) -> Checked<ChangeSetV1> {
    const ROOT: &str = "runtime_selection";
    const DEFS: &str = "runtime_definitions";
    const NEW: &str = "parliament_anonymous_runtime_enactments";
    let (
        Projection {
            root,
            definitions: defs,
        },
        change,
    ) = projected_runtime(world, height)?;
    world.insert(
        ROOT,
        Cow::Owned(format!(r#"{{"revert":null,"blocks":{root}}}"#)),
    );
    world.insert(
        DEFS,
        Cow::Owned(format!(r#"{{"revert":{{}},"blocks":{defs}}}"#)),
    );
    world.insert(NEW, Cow::Borrowed(r#"{"revert":{},"blocks":{}}"#));
    for k in [ROOT, DEFS, NEW] {
        status.insert(format!("world.{k}"), "converted");
    }
    Ok(change)
}

/// A State in the current encoding, with the record of how it was made.
struct Materialized {
    text: String,
    status: Status,
    census: Census,
    diagnostic: Refusals,
    /// Count and digest of the multisig proposals that stay reserved.
    reservations: Option<TairaReservationCommitment>,
    registry: Option<Registry>,
    /// Parliament proposals that stay in the archive only.
    archived_proposals: Vec<String>,
    /// Rows of other accounts that stay in the archive only.
    archived_rows: Vec<super::open_rows::Archived>,
}

/// The converted multisig registry, for the operator and for the comparison of the seats. The
/// conversion does not refuse a missing registration, but a person can see it here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Registry {
    /// Registered multisig accounts.
    pub(super) accounts: usize,
    /// All rows: one for each account and one for each signer.
    pub(super) rows: u32,
    pub(super) sha256: [u8; 32],
}

fn materialize(
    input: &str,
    g: At,
    files: &Files,
    escrow: &super::AssetId,
    originals: &Wallet,
    committee: &[iroha_crypto::PublicKey],
    installed: Option<Installed<'_>>,
    inputs: &PrivateDirectory,
    mode: Mode,
) -> Checked<Materialized> {
    if (mode == Mode::Complete) != installed.is_some() {
        return Err(1750);
    }
    let outcomes = installed.map(|signed| signed.outcomes);
    let (state_names, world_names) = cold::schema();
    let mut status = Status::new();
    let mut diagnostic = Refusals::default();
    let mut state = checked_source(input, "state", state_names, &mut status)?;
    let donor_world = state.remove("world").ok_or(44u32)?;
    let mut world = checked_source(&donor_world, "world", world_names, &mut status)?;
    // The caller settled its own copy and has the list of what is paid back. `input` is the
    // original text, so its rows need the same step before any converter reads them.
    let settled = super::stakes::settle(&mut state, &mut world, g.height)?;
    // The list of what stays in the archive comes from these tables. Most of them are still the
    // text of `input`, so the copies are small.
    let old_world = world.clone();
    let original_sccp = state.get("sccp").ok_or(82u32)?.clone();
    let ballots = historical_ballots(&world, &original_sccp, g.height);
    if let Ok(closed) = &ballots {
        // The owner conversion below checks the two decisions only. A proposal that stays in the
        // archive may name an account that nobody registered.
        world.insert("governance_proposals", Cow::Owned(closed.known.clone()));
    }
    let component = |name: &str| -> Checked<&str> {
        std::str::from_utf8(files.get(name).ok_or(45u32)?).map_err(|_| 46)
    };
    let staged = parts(component("world.json")?)?;
    let census = owners(&mut world, &staged, escrow.account(), &mut status)?;
    let original_parameters = world.get("parameters").ok_or(1100u32)?.clone();
    // Keep every unsuccessful conversion visible even when a later independent
    // diagnostic fails. A linked set of privacy stores is replaced atomically.
    for (scope, fields, name) in [
        ("state", &mut state, "nexus_runtime"),
        ("world", &mut world, "parameters"),
    ] {
        let key = format!("{scope}.{name}");
        let input = fields.get(name).ok_or(1100u32)?;
        match super::policy::convert(name, input, &census.addresses) {
            Ok(text) => {
                fields.insert(name, Cow::Owned(text));
                status.insert(key, "converted");
            }
            Err(code) => diagnostic.reject(&mut status, key, code),
        }
    }
    super::lane_custody::same_policy(
        original_parameters.as_ref(),
        world.get("parameters").ok_or(1100u32)?,
    )?;
    const CHANGES: &str = "runtime_change_sets";
    let history = world.get(CHANGES).ok_or(1101u32)?;
    let selection = world.get("runtime_selection").ok_or(1102u32)?;
    // Bind the optional storage review to the untouched donor and original
    // runtime, before deriving any projected fields. No fallback on failure.
    let closed = if matches!(mode, Mode::Custody | Mode::Complete) {
        let archive = super::runtime::historical::project(
            history,
            selection,
            g.height,
            g.source_snapshot,
            committee,
        )?;
        if archive.len() != 5
            || archive.index().is_empty()
            || archive.evidence() != history.as_ref()
        {
            return Err(1267);
        }
        Some((
            archive.len(),
            archive.commitment(),
            archive.journal().to_owned(),
        ))
    } else {
        None
    };
    let support = match mode {
        Mode::Strict => super::runtime::verify(history, selection, g.height, committee),
        // The signed receipt of operation 1 answers the refusal 1239 of the reviews below.
        Mode::Complete => {
            super::runtime::historical::verify(history, selection, g.height, committee)
        }
        // Authentic closed decisions still cannot serve as current-format
        // records. Preserve them byte-for-byte, including both storage images.
        Mode::Archive | Mode::Runtime | Mode::Custody => {
            super::runtime::historical::verify(history, selection, g.height, committee)
                .and(Err(1239))
        }
    };
    match support {
        Ok(()) => {
            status.insert(format!("world.{CHANGES}"), "verified");
        }
        Err(code) => diagnostic.reject(&mut status, format!("world.{CHANGES}"), code),
    }
    let mut change_digest = None;
    if matches!(mode, Mode::Runtime | Mode::Custody | Mode::Complete) {
        match support {
            Ok(()) if mode == Mode::Complete => {}
            Ok(()) => return Err(1240),
            Err(1239) if mode != Mode::Complete => {}
            Err(code) => return Err(code),
        }
        if let Some((_, _, journal)) = &closed {
            // Rehearse the actual donor boundary, never the fixed comparison cut.
            let change = review_runtime(&mut world, &mut status, g.height)?;
            change_digest = Some(super::runtime::boundary::review(
                journal, &change, g.height,
            )?);
        } else if let Err(code) = review_runtime(&mut world, &mut status, g.height) {
            diagnostic.reject(&mut status, "world.runtime_selection".into(), code);
        }
    }
    const CONTRACTS: [&str; 5] = [
        "contract_code",
        "contract_manifests",
        "contract_instances",
        "contract_subject_bindings",
        "triggers",
    ];
    let bindings = world.get(CONTRACTS[3]).ok_or(1103u32)?;
    match carry_contracts(&world, bindings, &census.addresses, outcomes) {
        Ok(carried) => {
            let tables = [
                carried.codes,
                carried.manifests,
                carried.instances,
                carried.bindings,
                carried.triggers,
            ];
            for (name, text) in CONTRACTS.into_iter().zip(tables) {
                world.insert(name, Cow::Owned(text));
                status.insert(format!("world.{name}"), "carried");
            }
            diagnostic.contracts = Some(carried.summary);
            if outcomes.is_none() {
                // The default decision serves this review only. The four validators have not
                // approved it, and none of these programs may enter a successor without that.
                for name in &CONTRACTS[..2] {
                    diagnostic.reject(&mut status, format!("world.{name}"), 1198);
                }
            }
        }
        Err(refusal) => {
            diagnostic.program = refusal
                .program
                .map(|program| hex::encode(program.code_hash.as_ref()));
            diagnostic.trigger = refusal.trigger;
            for name in CONTRACTS {
                diagnostic.reject(&mut status, format!("world.{name}"), refusal.code);
            }
        }
    }
    let mut multisig_archive = None;
    let mut reservations = None;
    let mut registry = None;
    if let Some((count, commitment, journal)) = closed {
        if mode == Mode::Custody {
            require_blockers(&diagnostic)?;
        }
        // Only the independently authenticated closed donor may project the
        // genesis-bound staking terms. Reopening them grants no authority.
        if status.get("world.parameters") != Some(&"converted") {
            return Err(1300);
        }
        let recovered = super::policy::review_staking(
            world.get("parameters").ok_or(1300u32)?,
            escrow,
            &super::policy::recover_staking(
                inputs,
                &super::authenticated_origin(inputs).map_err(|_| 1313u32)?,
            )?,
        )?;
        world.insert("parameters", Cow::Owned(recovered));
        // Retain the complete closed lineage in the native codec. The
        // separately verified signatures remain solely in the original.
        // No new activation or Parliament bootstrap receipt is synthesized.
        let journal_sha256 = hex::encode(hash(journal.as_bytes()));
        world.insert(CHANGES, Cow::Owned(journal));
        // The old UID and FI paths bind rendered account identifiers. Recheck
        // both keys and payloads in this disposable projection. Never apply
        // account remapping to a multisig occurrence or its approvals.
        const SMART: &str = "smart_contract_state";
        let storage = world.get(SMART).ok_or(1104u32)?;
        let sources = super::asset_state::Sources::read(&old_world)?;
        let (converted, evidence, rows) = super::asset_state::custody(
            storage,
            &census.addresses,
            &sources,
            g.height,
            source_time(&state)?,
            g.source_snapshot,
        )
        .inspect_err(|_| {
            // The operators need the path of each row that stops the conversion.
            for line in super::asset_state::blocked(storage, &census.addresses, &sources) {
                eprintln!("{line}");
            }
        })?;
        let multisig_sha256 = hex::encode(evidence.recheck()?);
        reservations = Some(evidence.commitment());
        let (rows_of_registry, sha256) = evidence.registry;
        registry = Some(Registry {
            accounts: registered_accounts(&converted),
            rows: rows_of_registry,
            sha256,
        });
        multisig_archive = Some(evidence);
        super::asset_state::verify_reservations(&converted)?;
        if let Some(signed) = installed {
            // The validators approve the reserved names with the choices, which name the
            // digest of this State and the count and digest of the table.
            let table = super::asset_state::install_receipt(&converted, signed.receipt)?;
            world.insert(SMART, Cow::Owned(table));
            status.insert(format!("world.{SMART}"), "converted");
        } else {
            world.insert(SMART, Cow::Owned(converted));
            // Replay protection is checked above. Archive publication still needs
            // an approved transition over the matching immutable evidence.
            diagnostic.reject(&mut status, format!("world.{SMART}"), 1287);
        }
        diagnostic.custody = Some(Custody {
            archived_changes: count,
            proposed_height: g.height.checked_add(1).ok_or(1245u32)?,
            proposed_change_sha256: change_digest.ok_or(1331u32)?,
            historical_sha256: hex::encode(commitment),
            journal_sha256,
            multisig_sha256,
            state_rows_sha256: hex::encode(rows.commitment),
            split_storage_read: false,
            storage_read: false,
            executable: false,
        });
    }
    const PRIVACY: [&str; 4] = [
        "privacy_commitments",
        "privacy_roots",
        "privacy_nullifiers",
        "privacy_root_heads",
    ];
    let store = |name| world.get(name).map(|v| v.as_ref()).ok_or(1104u32);
    match super::contracts::privacy(
        store(PRIVACY[0])?,
        store(PRIVACY[1])?,
        store(PRIVACY[2])?,
        store(PRIVACY[3])?,
        &census.addresses,
    ) {
        Ok(tables) => {
            for (name, text) in PRIVACY.into_iter().zip(tables) {
                world.insert(name, Cow::Owned(text));
                status.insert(format!("world.{name}"), "converted");
            }
        }
        Err(code) => diagnostic.reject(&mut status, "world.privacy_commitments".into(), code),
    }
    const PRIVATE: &str = "private_dataspaces";
    match dataspaces(world.get(PRIVATE).ok_or(815u32)?, &census.addresses) {
        Ok(bytes) => {
            world.insert(PRIVATE, Cow::Owned(bytes));
            status.insert(format!("world.{PRIVATE}"), "converted");
        }
        Err(code) => diagnostic.reject(&mut status, format!("world.{PRIVATE}"), code),
    }
    const ELECTIONS: &str = "validator_committee_transitions";
    let native = staged.get(ELECTIONS).ok_or(97u32)?;
    match check_transitions(world.get(ELECTIONS).ok_or(98u32)?, native) {
        Ok(()) => {
            world.insert(ELECTIONS, native.clone());
            status.insert(format!("world.{ELECTIONS}"), "converted");
        }
        Err(code) => diagnostic.reject(&mut status, format!("world.{ELECTIONS}"), code),
    }
    // Preserve immutable bridge messages and commitments. Rebind the
    // enclosing storage owners independently of the Core restore checks.
    match super::sccp::convert(&original_sccp, &census.addresses) {
        Ok(rows) => {
            state.insert("sccp", Cow::Owned(rows));
            status.insert("state.sccp".into(), "converted");
        }
        Err(code) => {
            diagnostic.reject(&mut status, "state.sccp".into(), code);
        }
    }
    const LEDGER: &str = "kagemusha_wallet_ledger";
    match wallet(
        world.get(LEDGER).ok_or(80u32)?,
        // A seat's own State has no separate export of one issue. `wallet::merge` still checks
        // every original row, and `wallet::verify_sums` compares the money of the finished
        // ledger with the source.
        (mode != Mode::Complete)
            .then(|| staged.get(LEDGER).map(AsRef::as_ref).ok_or(81u32))
            .transpose()?,
        originals,
        &census.addresses,
        files.get("target-history.norito").ok_or(816u32)?,
        g.source_snapshot,
    ) {
        Ok(rows) => {
            world.insert(LEDGER, Cow::Owned(rows));
            status.insert(format!("world.{LEDGER}"), "converted");
        }
        Err(code) => {
            diagnostic.reject(&mut status, format!("world.{LEDGER}"), code);
        }
    }
    // Provider identity is duplicated in the typed capacity payload and
    // its retained metadata. Compare both to the ORIGINAL owner map before
    // converting the standalone governor-controlled owner table below.
    const CAPACITY: &str = "capacity_declarations";
    let declarations = {
        let _guard = iroha_data_model::account::address::ChainDiscriminantGuard::enter(
            super::TAIRA_DISCRIMINANT,
        );
        encoding::capacity_declarations(
            world.get(CAPACITY).ok_or(1150u32)?,
            world.get("provider_owners").ok_or(1150u32)?,
            &census.addresses,
        )
    };
    match declarations {
        Ok(text) => {
            world.insert(CAPACITY, Cow::Owned(text));
            status.insert(format!("world.{CAPACITY}"), "converted");
        }
        Err(code) => diagnostic.reject(&mut status, format!("world.{CAPACITY}"), code),
    }
    let old = archived::Old {
        world: &old_world,
        addresses: &census.addresses,
        settled: &settled,
    };
    // The permissions on a trigger that stays in the archive end with it. If this refuses, the
    // table with the cause is refused above, and `collect` below names the cause again.
    for (name, text) in archived::permissions(&old).unwrap_or_default() {
        world.insert(name, Cow::Owned(text));
    }
    for name in super::owners::FIELDS
        .iter()
        .copied()
        .chain(["tx_sequences"])
    {
        let input = world.get(name).ok_or(47u32)?;
        let converted = if name == "tx_sequences" {
            owner_keys(input, &census.addresses)
        } else {
            super::owners::convert(name, input, &census.addresses)
        };
        match converted {
            Ok(bytes) => {
                world.insert(name, Cow::Owned(bytes));
                status.insert(format!("world.{name}"), "converted");
            }
            Err(code) => {
                if code == 505 {
                    let missing = super::owners::missing(name, input, &census.addresses);
                    diagnostic.rows.extend(missing);
                }
                diagnostic.reject(&mut status, format!("world.{name}"), code);
            }
        }
    }

    for name in IDENTITIES
        .iter()
        .copied()
        .chain(["account_controllers", "tx_sequences"])
        .chain(super::owners::FIELDS.iter().copied())
    {
        let key = format!("world.{name}");
        if status.get(&key) == Some(&"rejected") {
            continue;
        }
        match encoding::owner_table(name, world.get(name).ok_or(67u32)?) {
            Ok(canonical) => {
                world.insert(name, Cow::Owned(canonical));
            }
            Err(cause) => {
                let code = match cause {
                    "owner table rejected" => 88,
                    "owner table changed during native encoding" => 89,
                    _ => 68,
                };
                diagnostic.reject(&mut status, key, code);
            }
        }
    }
    // Rows that any account of the original network can leave behind. The converter reads the
    // original tables. Only `domains` has its new owners already.
    let open = super::open_rows::convert(&world, &census.addresses)?;
    for refusal in &open.refused {
        diagnostic.reject(
            &mut status,
            format!("world.{}", refusal.table),
            refusal.code,
        );
        diagnostic.rows.push(refusal.to_string());
    }
    for (name, text) in open.tables {
        let key = format!("world.{name}");
        if status.get(&key) != Some(&"rejected") {
            world.insert(name, Cow::Owned(text));
            status.insert(key, "converted");
        }
    }
    let archived_rows = archived::collect(&old).unwrap_or_else(|causes| {
        // Most causes stand with their table already.
        for cause in causes {
            if !diagnostic.rows.contains(&cause) {
                diagnostic.rows.push(cause);
            }
        }
        if diagnostic.first.is_none() {
            diagnostic.reject(&mut status, "archived_rows".into(), 1766);
        }
        Vec::new()
    });
    // Check the ordinary proposal owner conversion even for terminal
    // proposals. Archive the set atomically only if every check succeeded.
    let ballot_fields = super::parliament::FIELDS;
    let owner_rejected = ballot_fields
        .iter()
        .any(|k| status.get(&format!("world.{k}")) == Some(&"rejected"));
    let mut archived_proposals = Vec::new();
    match ballots {
        Ok(closed) if !owner_rejected => {
            // Only the independently checked closed decisions can explain
            // the redundant genesis entry. Keep the ordinary importer strict.
            // Verify the original message, its owner and every refund status
            // before Core binds the projected sender to the historical leaf.
            if matches!(mode, Mode::Custody | Mode::Complete)
                && status.get("state.sccp") == Some(&"converted")
            {
                let raw = state.get("sccp").ok_or(82u32)?;
                let projection = super::sccp::project_profiles(raw).and_then(|view| {
                    super::sccp::verify_transfers(&original_sccp, &view)?;
                    Ok(view)
                });
                match projection {
                    Ok(view) => {
                        state.insert("sccp", Cow::Owned(view));
                    }
                    Err(code) => diagnostic.reject(&mut status, "state.sccp".into(), code),
                }
            }
            for (name, bytes) in ballot_fields.into_iter().zip(closed.stores) {
                world.insert(name, Cow::Owned(bytes));
                status.insert(format!("world.{name}"), "converted");
            }
            // The index of the attempts, which are all gone. `close` has checked it.
            const DUE: &str = "parliament_anonymous_due";
            world.insert(DUE, Cow::Borrowed(r#"{"revert":{},"blocks":{}}"#));
            status.insert(format!("world.{DUE}"), "converted");
            archived_proposals = closed.archived;
        }
        error => {
            let refusal = error.err().unwrap_or_else(|| 1106.into());
            for name in ballot_fields {
                diagnostic.reject(&mut status, format!("world.{name}"), refusal.code);
            }
            diagnostic.parliament = refusal.about;
        }
    }
    // Read the original installed selection before introducing new stores.
    // Never discard a source field because a newer release omits it.
    let mut absent = BTreeSet::new();
    match cold::omitted(world.get("runtime_selection").ok_or(48u32)?) {
        Ok(fields) => {
            for (name, child) in fields {
                if let Some(child) = child {
                    if let Some(raw) = world.get(name)
                        && parts(raw)?.contains_key(child)
                    {
                        diagnostic.reject(&mut status, format!("world.{name}"), 49);
                    }
                } else {
                    absent.insert(name);
                    if world.contains_key(name) {
                        diagnostic.reject(&mut status, format!("world.{name}"), 50);
                    }
                }
            }
        }
        Err(err) => record_failure(&mut status, &mut diagnostic, err),
    }
    for &name in world_names {
        if !world.contains_key(name) && !absent.contains(name) {
            let Some(default) = staged.get(name) else {
                diagnostic.reject(&mut status, format!("world.{name}"), 51);
                continue;
            };
            // Only empty, newly introduced tables can use the release's
            // default storage. A populated projection is never a default.
            let empty = parts(default).is_ok_and(|parts| {
                parts.len() == 2
                    && ["blocks", "revert"].iter().all(|k| {
                        parts
                            .get(k)
                            .is_some_and(|v| matches!(v.as_ref(), "{}" | "[]" | "null"))
                    })
            });
            if empty {
                world.insert(name, default.clone());
                status.insert(format!("world.{name}"), "added");
            } else {
                diagnostic.reject(&mut status, format!("world.{name}"), 52);
            }
        }
    }
    // Membership includes the most recent block and every old external
    // entry. The native page audit above also covers anonymous receipts.
    let target = component("transactions.json")?;
    same_transactions(state.get("transactions").map(AsRef::as_ref), target)?;
    state.insert("transactions", Cow::Borrowed(target));
    status.insert("state.transactions".into(), "verified");
    // Read the original stake tables before the loop below replaces them.
    match super::lane_custody::convert(
        world.get("sumeragi_lanes").ok_or(1651u32)?,
        lane_stake(&state)?,
        &census.addresses,
    ) {
        Ok(lanes) => {
            world.insert("sumeragi_lanes", Cow::Owned(lanes));
            status.insert("world.sumeragi_lanes".into(), "converted");
        }
        Err(code) => diagnostic.reject(&mut status, "world.sumeragi_lanes".into(), code),
    }
    for name in [
        "public_lane_validators",
        "public_lane_stake_reserves",
        "public_lane_stake_shares",
        "public_lane_stake_custody",
    ] {
        let field = component(&format!("{name}.json"))?;
        let src = state.get(name).ok_or(55u32)?;
        // The generation authenticates the entire stake table independently.
        // Converting an unrecognised undo history to an empty one is forbidden.
        let a = parts(src)?;
        let b = parts(field)?;
        let empty = |x: &Parts<'_>| {
            x.get("revert")
                .is_some_and(|v| matches!(v.as_ref(), "{}" | "[]"))
        };
        let count = |x: &Parts<'_>| -> Checked<usize> {
            match &value(x.get("blocks").ok_or(56u32)?)? {
                Value::Array(a) => Ok(a.len()),
                Value::Object(m) => Ok(m.len()),
                _ => Err(57),
            }
        };
        if a.len() != 2 || b.len() != 2 || !empty(&a) || !empty(&b) || count(&a)? != count(&b)? {
            diagnostic.reject(&mut status, format!("state.{name}"), 58);
        } else {
            state.insert(name, Cow::Borrowed(field));
            status.insert(format!("state.{name}"), "converted");
        }
    }
    state.insert("world", Cow::Owned(join(&world, world_names)?));
    let candidate = join(&state, state_names)?;
    drop(state);
    drop(world);
    // The rows in memory can be larger than their text. `commission` counts in the same way when it
    // opens the finished State.
    let budget = AllocationBudget::new(4 * LIMIT);
    match cold::inspect_fields(candidate.as_bytes(), &budget) {
        Ok(errors) => {
            if !errors.is_empty() {
                let rows = blocking_rows(&candidate, &errors);
                diagnostic.rows.extend(rows.unwrap_or_default());
            }
            for error in errors {
                record_failure(&mut status, &mut diagnostic, error);
            }
        }
        Err(e) => record_failure(&mut status, &mut diagnostic, e),
    }
    let mut keyed_custody_read = false;
    match cold::inspect(candidate.as_bytes(), g.height, g.block, &budget) {
        Ok(readback) => {
            if readback.accounts != census.accounts as u64
                || readback.assets != census.balances as u64
                || readback.height != g.height
            {
                return Err(59);
            }
            if mode == Mode::Custody {
                require_blockers(&diagnostic)?;
                keyed_custody_read = readback.keyed;
            } else if mode == Mode::Complete && !readback.keyed {
                return Err(1752);
            } else if diagnostic.first.is_none() {
                status.insert("state.world".into(), "verified");
            }
        }
        Err(e) => {
            // Keep the original failure. The isolated projection can additionally
            // diagnose independent families sharing this one storage field.
            record_failure(&mut status, &mut diagnostic, e);
            if matches!(mode, Mode::Custody | Mode::Complete) && e.field() == "smart_contract_state"
            {
                match cold::inspect_contract_fields(candidate.as_bytes(), &budget) {
                    Ok(errors) => {
                        for error in errors {
                            record_failure(&mut status, &mut diagnostic, error);
                        }
                    }
                    Err(error) => record_failure(&mut status, &mut diagnostic, error),
                }
            }
        }
    }
    if let Some(evidence) = multisig_archive {
        let split_read = diagnostic.split_read_matches(keyed_custody_read);
        let report = diagnostic.custody.as_mut().ok_or(1280u32)?;
        if report.storage_read
            || report.executable
            || report.multisig_sha256 != hex::encode(evidence.recheck()?)
        {
            return Err(1295);
        }
        report.split_storage_read = split_read;
    }
    Ok(Materialized {
        text: candidate,
        status,
        census,
        diagnostic,
        reservations,
        registry,
        archived_proposals,
        archived_rows,
    })
}

/// Name the row for which the typed reader of this release refuses a whole table, in each table
/// that still holds an old address.
fn blocking_rows(candidate: &str, errors: &[cold::ColdError]) -> Option<Vec<String>> {
    let state = parts(candidate).ok()?;
    let world = parts(state.get("world")?).ok()?;
    let row = |error: &cold::ColdError| {
        let table = error.field();
        let row = super::open_rows::locate(world.get(table)?)?;
        let code = error.code();
        Some(format!(
            "{code} in {table}, row {row}: it holds an address of the original release"
        ))
    };
    Some(errors.iter().filter_map(row).collect())
}

/// Registered multisig accounts in the text of the converted contract storage. Each has one row
/// under this path, and no undo row may name the registry.
fn registered_accounts(storage: &str) -> usize {
    storage.matches("\"multisig/account/").count()
}

/// The State's table of committed transactions must equal the one made from the archive. With a
/// gap in it the node would accept an old payment a second time.
fn same_transactions(stored: Option<&str>, archived: &str) -> Checked<()> {
    if value(stored.ok_or(53u32)?)? != value(archived)? {
        return Err(54);
    }
    Ok(())
}

/// The complete State for the cut, before the independent checks of its caller.
pub(super) struct Complete {
    pub(super) text: String,
    pub(super) reservations: TairaReservationCommitment,
    pub(super) registry: Registry,
    /// The IDs of the Parliament proposals that the new State does not hold. They had no effect
    /// and stay in the archive with the old State.
    pub(super) archived_proposals: Vec<String>,
    /// The rows of other accounts that the new State does not hold. They hold no money and stay
    /// in the archive too.
    pub(super) archived_rows: Vec<super::open_rows::Archived>,
}

/// Convert the whole source State and install the signed objects. Nothing is written here.
///
/// The result is a State at A. The caller still compares it with the source, in two ways:
/// `inventory::compare` shares no code with the converters and can find a fault in one of them.
/// [`verify_carried`] finds what was changed or lost between a converter and the finished text.
/// It makes only some of the tables a second time: stakes, staking and lane policy, reservations,
/// runtime, receipts, lanes, contracts, triggers and storage rows, and it compares the balances.
/// For the tables of owners, the open rows, Parliament, capacity, privacy, `private_dataspaces`,
/// `tx_sequences` and the bridge beyond its transfers, only `inventory::compare` counts.
///
/// # Errors
///
/// Returns the number of the first refusal, or the refused fields with all their numbers.
pub(super) fn complete(
    input: &str,
    at: At,
    files: &Files,
    escrow: &super::AssetId,
    committee: &[iroha_crypto::PublicKey],
    installed: Installed<'_>,
    inputs: &PrivateDirectory,
) -> Result<Complete, String> {
    let refused = |code: u32| format!("converted_state_refused={code}");
    let originals = source_wallet(input).map_err(refused)?;
    let made = materialize(
        input,
        at,
        files,
        escrow,
        &originals,
        committee,
        Some(installed),
        inputs,
        Mode::Complete,
    )
    .map_err(refused)?;
    require_complete(&made.status, &made.diagnostic)?;
    Ok(Complete {
        text: made.text,
        reservations: made.reservations.ok_or_else(|| refused(1753))?,
        registry: made.registry.ok_or_else(|| refused(1753))?,
        archived_proposals: made.archived_proposals,
        archived_rows: made.archived_rows,
    })
}

/// The wallet ledger of the source World. No other export of it is needed.
fn source_wallet(input: &str) -> Checked<Wallet> {
    let state = parts(input)?;
    let world = parts(state.get("world").ok_or(44u32)?)?;
    decode_wallet(world.get("kagemusha_wallet_ledger").ok_or(80u32)?)
}

/// A State for the cut has no refused field at all. The review modes report them instead.
fn require_complete(status: &Status, diagnostic: &Refusals) -> Result<(), String> {
    if diagnostic.first.is_none()
        && diagnostic.fields.is_empty()
        && status.values().all(|outcome| *outcome != "rejected")
        && status.get("state.world") == Some(&"verified")
    {
        return Ok(());
    }
    let fields: Vec<_> = diagnostic
        .fields
        .iter()
        .map(|(field, codes)| format!("{field}={codes:?}"))
        .collect();
    Err(format!(
        "converted_state_refused={} fields: {} program: {} trigger: {} parliament: {} rows: {}",
        diagnostic.first.unwrap_or(1754),
        fields.join(" "),
        diagnostic.program.as_deref().unwrap_or("none"),
        diagnostic.trigger.as_deref().unwrap_or("none"),
        diagnostic.parliament.as_deref().unwrap_or("none"),
        if diagnostic.rows.is_empty() {
            "none".to_owned()
        } else {
            diagnostic.rows.join("; ")
        }
    ))
}

pub(super) fn check(
    donor: &PrivateDirectory,
    donor_pin: [u8; 32],
    g: &Generation,
    pin: [u8; 32],
    catalog: [u8; 32],
    files: &Files,
    escrow: &super::AssetId,
    originals: &Wallet,
    committee: &[iroha_crypto::PublicKey],
    inputs: &PrivateDirectory,
    mode: Mode,
) -> Checked<Vec<u8>> {
    if donor_pin != g.source_snapshot
        || g.network != TAIRA_NETWORK_ID_V1
        || donor.entries(2).map_err(|_| 60u32)?.len() != 1
    {
        return Err(61);
    }
    let bytes = donor.read("snapshot.data", LIMIT).map_err(|_| 62u32)?;
    if hash(&bytes) != donor_pin {
        return Err(63);
    }
    let raw = std::str::from_utf8(&bytes).map_err(|_| 64u32)?;
    let at = At {
        height: g.height,
        block: g.block,
        source_snapshot: g.source_snapshot,
    };
    let Materialized {
        status,
        census: counts,
        diagnostic,
        archived_rows,
        ..
    } = materialize(
        raw, at, files, escrow, originals, committee, None, inputs, mode,
    )?;
    let mut report = json::Map::new();
    macro_rules! put {
        ($name:literal,$val:expr) => {
            report.insert($name.to_owned(), json::to_value(&$val).map_err(|_| 65u32)?);
        };
    }
    put!("height", g.height);
    put!("generation_sha256", hex::encode(pin));
    put!("catalog_sha256", hex::encode(catalog));
    put!("source_sha256", hex::encode(donor_pin));
    put!("fields", status);
    put!("balances", counts.balances);
    put!("accounts", counts.accounts);
    put!("controllers", counts.controllers);
    put!("protocol_accounts", (counts.accounts - counts.controllers));
    put!("aliases", counts.aliases);
    if mode == Mode::Custody {
        require_blockers(&diagnostic)?;
        put!("custody", diagnostic.custody.as_ref().ok_or(1280u32)?);
    }
    if let Some(contracts) = &diagnostic.contracts {
        put!("contracts", contracts);
    }
    if let Some(program) = &diagnostic.program {
        put!("refused_program", program);
    }
    if let Some(trigger) = &diagnostic.trigger {
        put!("refused_trigger", trigger);
    }
    if let Some(parliament) = &diagnostic.parliament {
        put!("refused_parliament", parliament);
    }
    if !diagnostic.rows.is_empty() {
        put!("refused_rows", diagnostic.rows);
    }
    put!("archived_rows", archived_rows.len());
    if let Some(code) = diagnostic.first {
        put!("field_codes", diagnostic.fields);
        put!("diagnostic", code);
    }
    put!("full_state", false);
    put!("upgrade_authorized", false);
    put!("snapshot_created", false);
    Ok(json::to_json_bounded(&Value::Object(report), REPORT_LIMIT)
        .map_err(|_| 66u32)?
        .into_bytes())
}

pub(super) fn publish(dest: &Path, height: u64, report: &[u8]) -> super::Result<()> {
    let parent = PrivateDirectory::open(dest.parent().ok_or("missing private parent")?)?;
    let files = [("state-review.json", report)];
    let child =
        parent.publish_private_child(dest.file_name().ok_or("invalid output path")?, &files)?;
    let reopened = PrivateDirectory::open(dest)?;
    if child.identity()? != reopened.identity()?
        || reopened.entries(files.len() + 1)?.len() != files.len()
    {
        return Err("state review readback mismatch".into());
    }
    for (name, bytes) in files {
        if reopened.read(name, bytes.len())?.as_slice() != bytes {
            return Err("state review file mismatch".into());
        }
    }
    parent.revalidate()?;
    println!(
        "native_state_review_sha256={} height={height} full_state=false snapshot_created=false",
        hex::encode(hash(report))
    );
    Ok(())
}

#[cfg(test)]
#[path = "reconstruct/carried_tests.rs"]
mod carried_tests;
#[cfg(test)]
#[path = "reconstruct/tests.rs"]
mod tests;
