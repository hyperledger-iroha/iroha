//! Reconstruct the whole private donor in memory. The only exported bytes are
//! an aggregate diagnostic. This path cannot commission an execution tip.
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use super::super::Wallet;
use super::{
    AccountId, AllocationBudget, Files, Generation, PrivateDirectory, PublicKey, TairaOriginV1,
    Value, hash, identities, json,
};
use iroha_core::state::taira_successor::{cold, encoding};
use iroha_data_model::{
    runtime::lifecycle::ChangeSetV1, sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};

pub(super) const USAGE: &str = "native-state GENERATION SHA256 SOURCE RECEIPTS CATALOG CATALOG_SHA256 CUSTODY ALIASES CURRENCY DONOR DONOR_SHA256 [--rehearse-custody | --rehearse-runtime | [--archive-terminal-support] [--prepare-manifests | --manifest-approvals DIRECTORY]] NEW_DIR";

#[derive(Clone, Copy)]
pub(super) enum Mode<'a> {
    Strict,
    Archive,
    Runtime,
    Custody(&'a PrivateDirectory),
}
const LIMIT: usize = 1 << 30;
const REPORT_LIMIT: usize = 65_536;
type Checked<T> = std::result::Result<T, u32>;
type Parts<'a> = BTreeMap<&'a str, Cow<'a, str>>;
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

#[path = "reconstruct/authorization.rs"]
mod authorization;
pub(in crate::migration) use authorization::{author_review, review_cut, runtime_draft};

// Verify the storage delta for a separately commissioned encoding boundary.
// This does not admit a lifecycle event. The authenticated donor has no
// pending change and therefore no sixth Scheduled row to restore on undo.
pub(in crate::migration) fn verify_transition(
    source: &str,
    target_sccp: &str,
    target_world: &Parts<'_>,
    source_height: u64,
    request: &iroha_core::runtime::lifecycle_activation::taira_migration::Request,
    approvals: &str,
    committee: &[iroha_crypto::PublicKey],
    inputs: &PrivateDirectory,
) -> Checked<()> {
    let state = parts(source)?;
    super::sccp::verify_transfers(state.get("sccp").ok_or(654u32)?, target_sccp)?;
    let original = parts(state.get("world").ok_or(1286u32)?)?;
    let origin = super::authenticated_origin(inputs).map_err(|_| 1313u32)?;
    super::policy::verify_staking_transition(
        original.get("parameters").ok_or(1300u32)?,
        target_world.get("parameters").ok_or(1300u32)?,
        &super::policy::recover_staking(inputs, &origin)?,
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
    let previous = parts(root)?;
    let (projection, draft) = projected_runtime(&original, source_height)?;
    super::runtime::boundary::review(&retained, &draft, source_height)?;
    super::asset_state::check_runtime_receipt(
        original.get("smart_contract_state").ok_or(1334u32)?,
        target_world.get("smart_contract_state").ok_or(1335u32)?,
        request,
    )?;
    author_review(
        source,
        Some(approvals),
        Some(target_world),
        origin.authority(),
    )?;
    check_runtime_images(
        target_world,
        &retained,
        previous.get("blocks").ok_or(1286u32)?,
        &projection,
    )
}

struct Projection {
    root: String,
    definitions: String,
    additions: BTreeSet<String>,
}

// Native cold inspection checks the canonical codec first. Compare both
// images, including inactive publications. A null undo entry means that
// this definition was absent at A. A missing entry means it already existed.
fn check_runtime_images(
    target: &Parts<'_>,
    retained: &str,
    previous: &str,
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
    let undo = parts(root.get("revert").ok_or(1283u32)?)?;
    if undo.len() != 1 || undo.get("value").map(|s| s.as_ref()) != Some(previous) {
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
    let revert = parts(defs.get("revert").ok_or(1285u32)?)?;
    if revert.len() != projection.additions.len()
        || revert
            .iter()
            .any(|(k, v)| !projection.additions.contains(*k) || v != "null")
    {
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

fn account_projection(
    world: &Parts<'_>,
    escrow: &AccountId,
    authority: &PublicKey,
) -> Checked<(Value, BTreeMap<String, String>)> {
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
    let mut data = Value::Object(original);
    let mapping = identities::convert(&mut data, escrow, authority)?;
    let mut addresses = BTreeMap::new();
    for (old, id) in mapping {
        let address = json::to_value(&id).map_err(|_| 30u32)?;
        addresses.insert(old, address.as_str().ok_or(31u32)?.to_owned());
    }
    Ok((data, addresses))
}

fn owners(
    world: &mut Parts<'_>,
    expected: &Parts<'_>,
    escrow: &AccountId,
    authority: &PublicKey,
    status: &mut Status,
) -> Checked<Census> {
    let (data, addresses) = account_projection(world, escrow, authority)?;
    let converted = data.as_object().ok_or(19u32)?;
    let get = |k: &str| converted.get(k).ok_or(20u32);
    let accounts = blocks(get("accounts")?)?.len();
    let controllers = blocks(get("account_controllers")?)?.len();
    let aliases = blocks(get("account_aliases")?)?.len();
    let balances = blocks(get("assets")?)?.len();
    if accounts == 0 || controllers >= accounts || balances == 0 {
        return Err(21);
    }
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
        let row = get(name)?;
        let fields = row.as_object().ok_or(28u32)?;
        if fields.len() != 2 || !fields.contains_key("blocks") || !fields.contains_key("revert") {
            return Err(29);
        }
        let raw = format!(
            "{{\"revert\":{},\"blocks\":{}}}",
            encode(&fields["revert"])?,
            encode(&fields["blocks"])?
        );
        let previous = world.insert(name, Cow::Owned(raw));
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
    projected_code: usize,
    projected_manifests: usize,
    distinct_images: usize,
    projected_bindings: usize,
    bound_images: usize,
    unbound_images: usize,
    retained_caps: usize,
    unmapped_literals: usize,
    projection_sha256: String,
    bound_sha256: String,
    historical_sha256: String,
    journal_sha256: String,
    multisig_sha256: String,
    split_storage_read: bool,
    contracts_sha256: String,
    active_images: usize,
    detached_callbacks: usize,
    storage_read: bool,
    executable: bool,
}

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
fn encode_wallet(rows: &Wallet) -> Checked<String> {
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
    let encoded = json::to_json_bounded(&blocks, super::MAX_FILE).map_err(|_| 78u32)?;
    Ok(format!("{{\"revert\":{{}},\"blocks\":{encoded}}}"))
}

fn decode_wallet(raw: &str) -> Checked<Wallet> {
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
    projection: &str,
    originals: &Wallet,
    addresses: &BTreeMap<String, String>,
    history: &[u8],
    source_snapshot: [u8; 32],
) -> Checked<String> {
    if &decode_wallet(raw)? != originals {
        return Err(76);
    }
    let merged = super::wallet::merge(
        originals,
        &decode_wallet(projection)?,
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
        let bytes = json::to_json_bounded(&typed, super::MAX_FILE).map_err(|_| 808u32)?;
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
fn historical_ballots(world: &Parts<'_>, sccp: &str, height: u64) -> Checked<[String; 4]> {
    let get = |k| world.get(k).map(|v| v.as_ref()).ok_or(1105u32);
    let [attempts, boards, registrations, proposals] = super::parliament::FIELDS;
    super::parliament::project(
        height,
        [
            get(attempts)?,
            get(boards)?,
            get(registrations)?,
            get(proposals)?,
        ],
        get("parliament_anonymous_due")?,
        world
            .get("parliament_anonymous_runtime_enactments")
            .map(|s| s.as_ref()),
        super::sccp::historical_revisions(sccp)?,
    )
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
    let mut additions = BTreeSet::new();
    let mut keyed = BTreeMap::new();
    for (id, descriptor) in descriptors {
        let mut raw = String::new();
        id.encode_json_key(&mut raw);
        let name = json::from_str::<String>(&raw).map_err(|_| 1247u32)?;
        if draft.additions.contains_key(&id) {
            additions.insert(name.clone());
        }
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
            additions,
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
            ..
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

fn materialize(
    input: &str,
    g: &Generation,
    files: &Files,
    escrow: &super::AssetId,
    origin: &TairaOriginV1,
    originals: &Wallet,
    committee: &[iroha_crypto::PublicKey],
    review: &mut super::contracts::Review,
    mode: Mode<'_>,
) -> Checked<(Status, Census, Refusals)> {
    let (state_names, world_names) = cold::schema();
    let mut status = Status::new();
    let mut diagnostic = Refusals::default();
    let mut state = checked_source(input, "state", state_names, &mut status)?;
    let donor_world = state.remove("world").ok_or(44u32)?;
    let mut world = checked_source(&donor_world, "world", world_names, &mut status)?;
    let original_sccp = state.get("sccp").ok_or(82u32)?.clone();
    let ballots = historical_ballots(&world, &original_sccp, g.height);
    let component = |name: &str| -> Checked<&str> {
        std::str::from_utf8(files.get(name).ok_or(45u32)?).map_err(|_| 46)
    };
    let staged = parts(component("world.json")?)?;
    let census = owners(
        &mut world,
        &staged,
        escrow.account(),
        origin.authority(),
        &mut status,
    )?;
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
    const CHANGES: &str = "runtime_change_sets";
    let history = world.get(CHANGES).ok_or(1101u32)?;
    let selection = world.get("runtime_selection").ok_or(1102u32)?;
    // Bind the optional storage review to the untouched donor and original
    // runtime, before deriving any projected fields. No fallback on failure.
    let closed = if let Mode::Custody(inputs) = mode {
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
            super::policy::recover_staking(inputs, origin)?,
        ))
    } else {
        None
    };
    let support = if !matches!(mode, Mode::Strict) {
        // Authentic closed decisions still cannot serve as current-format
        // records. Preserve them byte-for-byte, including both storage images.
        super::runtime::historical::verify(
            history,
            selection,
            g.height,
            g.source_snapshot,
            committee,
        )
        .and(Err(1239))
    } else {
        super::runtime::verify(history, selection, g.height, committee)
    };
    match support {
        Ok(()) => {
            status.insert(format!("world.{CHANGES}"), "verified");
        }
        Err(code) => diagnostic.reject(&mut status, format!("world.{CHANGES}"), code),
    }
    let mut change_digest = None;
    if matches!(mode, Mode::Runtime | Mode::Custody(_)) {
        if let Err(code) = support
            && code != 1239
        {
            return Err(code);
        }
        if support.is_ok() {
            return Err(1240);
        }
        if let Some((_, _, journal, _)) = &closed {
            // Rehearse the actual donor boundary, never the fixed comparison cut.
            let change = review_runtime(&mut world, &mut status, g.height)?;
            change_digest = Some(super::runtime::boundary::review(
                journal, &change, g.height,
            )?);
        } else if let Err(code) = review_runtime(&mut world, &mut status, 22_451) {
            diagnostic.reject(&mut status, "world.runtime_selection".into(), code);
        }
    }
    const MANIFESTS: &str = "contract_manifests";
    match super::contracts::convert(
        MANIFESTS,
        world.get(MANIFESTS).ok_or(1103u32)?,
        &census.addresses,
        review,
    ) {
        Ok(text) => {
            world.insert(MANIFESTS, Cow::Owned(text));
            status.insert(format!("world.{MANIFESTS}"), "converted");
        }
        Err(code) => {
            diagnostic.reject(&mut status, format!("world.{MANIFESTS}"), code);
            if code == 1198 {
                diagnostic.reject(&mut status, "world.contract_code".into(), code);
            }
        }
    }
    let mut multisig_archive = None;
    if let Some((count, commitment, journal, staking)) = closed {
        require_blockers(&diagnostic)?;
        // Only the independently authenticated closed donor may project the
        // genesis-bound staking terms. Reopening them grants no authority.
        if status.get("world.parameters") != Some(&"converted") {
            return Err(1300);
        }
        let recovered = super::policy::review_staking(
            world.get("parameters").ok_or(1300u32)?,
            escrow,
            &staking,
        )?;
        world.insert("parameters", Cow::Owned(recovered));
        let inspection = super::contracts::custody::inspect(
            world.get("contract_code").ok_or(1270u32)?,
            world.get(MANIFESTS).ok_or(1270u32)?,
            world.get("contract_instances").ok_or(1270u32)?,
            &census.addresses,
        )?;
        // Retain the complete closed lineage in the native codec. The
        // separately verified signatures remain solely in the original.
        // No new activation or Parliament bootstrap receipt is synthesized.
        let journal_sha256 = hex::encode(hash(journal.as_bytes()));
        world.insert(CHANGES, Cow::Owned(journal));
        world.insert(MANIFESTS, Cow::Owned(inspection.metadata));
        // The old UID and FI paths bind rendered account identifiers. Recheck
        // both keys and payloads in this disposable projection. Never apply
        // account remapping to a multisig occurrence or its approvals.
        const SMART: &str = "smart_contract_state";
        let tip = parts(state.get("native_execution_tip").ok_or(1290u32)?)?;
        let current = parts(tip.get("blocks").ok_or(1290u32)?)?;
        let time = json::from_str::<u64>(current.get("creation_time_ms").ok_or(1290u32)?)
            .map_err(|_| 1290u32)?;
        let (converted, evidence) = super::asset_state::custody(
            world.get(SMART).ok_or(1104u32)?,
            &census.addresses,
            g.height,
            time,
            g.source_snapshot,
        )?;
        let multisig_sha256 = hex::encode(evidence.recheck()?);
        multisig_archive = Some(evidence);
        super::asset_state::verify_reservations(&converted)?;
        world.insert(SMART, Cow::Owned(converted));
        // Replay protection is checked above. Archive publication still needs
        // an approved transition over the matching immutable evidence.
        diagnostic.reject(&mut status, format!("world.{SMART}"), 1287);
        let projected = inspection.projection?;
        diagnostic.custody = Some(Custody {
            archived_changes: count,
            proposed_height: g.height.checked_add(1).ok_or(1245u32)?,
            proposed_change_sha256: change_digest.ok_or(1331u32)?,
            projected_code: projected.code,
            projected_manifests: projected.manifests,
            distinct_images: projected.distinct,
            projected_bindings: projected.bindings,
            bound_images: projected.bound,
            unbound_images: projected.unbound,
            retained_caps: projected.caps,
            unmapped_literals: projected.unmapped_literals,
            projection_sha256: hex::encode(projected.commitment),
            bound_sha256: hex::encode(projected.bound_commitment),
            historical_sha256: hex::encode(commitment),
            journal_sha256,
            multisig_sha256,
            split_storage_read: false,
            contracts_sha256: hex::encode(inspection.commitment),
            active_images: inspection.referenced,
            detached_callbacks: inspection.pending,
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
    const TRIGGERS: &str = "triggers";
    match super::triggers::convert(world.get(TRIGGERS).ok_or(817u32)?, &census.addresses) {
        Ok(bytes) => {
            world.insert(TRIGGERS, Cow::Owned(bytes));
            status.insert(format!("world.{TRIGGERS}"), "converted");
        }
        Err(code) => diagnostic.reject(&mut status, format!("world.{TRIGGERS}"), code),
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
        staged.get(LEDGER).ok_or(81u32)?,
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
    // Check the ordinary proposal owner conversion even for terminal
    // proposals. Archive the set atomically only if every check succeeded.
    let ballot_fields = super::parliament::FIELDS;
    let owner_rejected = ballot_fields
        .iter()
        .any(|k| status.get(&format!("world.{k}")) == Some(&"rejected"));
    match ballots {
        Ok(projected) if !owner_rejected => {
            // Only the independently checked closed decisions can explain
            // the redundant genesis entry. Keep the ordinary importer strict.
            // Verify the original message, its owner and every refund status
            // before Core binds the projected sender to the historical leaf.
            if matches!(mode, Mode::Custody(_)) && status.get("state.sccp") == Some(&"converted") {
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
            for (name, bytes) in ballot_fields.into_iter().zip(projected) {
                world.insert(name, Cow::Owned(bytes));
                status.insert(format!("world.{name}"), "converted");
            }
        }
        error => {
            let code = error.err().unwrap_or(1106);
            for name in ballot_fields {
                diagnostic.reject(&mut status, format!("world.{name}"), code);
            }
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
    if value(state.get("transactions").ok_or(53u32)?)? != value(target)? {
        return Err(54);
    }
    state.insert("transactions", Cow::Borrowed(target));
    status.insert("state.transactions".into(), "verified");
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
    let budget = AllocationBudget::new(4usize << 30);
    match cold::inspect_fields(candidate.as_bytes(), &budget) {
        Ok(errors) => {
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
            if matches!(mode, Mode::Custody(_)) {
                require_blockers(&diagnostic)?;
                keyed_custody_read = readback.keyed;
            } else if diagnostic.first.is_none() {
                status.insert("state.world".into(), "verified");
            }
        }
        Err(e) => {
            // Keep the original failure. The isolated projection can additionally
            // diagnose independent families sharing this one storage field.
            record_failure(&mut status, &mut diagnostic, e);
            if matches!(mode, Mode::Custody(_)) && e.field() == "smart_contract_state" {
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
    Ok((status, census, diagnostic))
}

pub(super) fn check(
    donor: &PrivateDirectory,
    donor_pin: [u8; 32],
    g: &Generation,
    pin: [u8; 32],
    catalog: [u8; 32],
    files: &Files,
    escrow: &super::AssetId,
    origin: &TairaOriginV1,
    originals: &Wallet,
    committee: &[iroha_crypto::PublicKey],
    review: &mut super::contracts::Review,
    mode: Mode<'_>,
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
    let (status, counts, diagnostic) = materialize(
        raw, g, files, escrow, origin, originals, committee, review, mode,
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
    if matches!(mode, Mode::Custody(_)) {
        require_blockers(&diagnostic)?;
        put!("custody", diagnostic.custody.as_ref().ok_or(1280u32)?);
    }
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

pub(super) fn publish(
    dest: &Path,
    height: u64,
    report: &[u8],
    requests: Option<&str>,
) -> super::Result<()> {
    let parent = PrivateDirectory::open(dest.parent().ok_or("missing private parent")?)?;
    let mut files = vec![("state-review.json", report)];
    if let Some(requests) = requests {
        files.push(("manifest-requests.json", requests.as_bytes()));
    }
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
#[path = "reconstruct/tests.rs"]
mod tests;
