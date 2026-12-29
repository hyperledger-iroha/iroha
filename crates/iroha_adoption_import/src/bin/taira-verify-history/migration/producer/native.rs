//! Offline bridge from an independently pinned, verified record generation
//! to real native World and replay storage. Nothing in this module signs.
use super::super::{RetainedHistory, digest};
use super::{
    Files, Generation, Inputs, MAX_FILE, OriginalStore, Path, PrivateDirectory, Result,
    StakeStoreV1, TransitionRecordsV1, hash, money, validate_files, wallet_rows,
};
use iroha_adoption_import::{
    predecessor::predecessor_decode_i105,
    retained_history::producer::ReplayOwnersV1,
    transition_consensus::producer::native::{NativeNposRowsV1, verify_transitions},
};
use iroha_core::state::{
    AllocationBudget,
    taira_successor::{
        IssueRegistration, IssueRows, native_membership,
        npos::{NposRows, Services},
        stage_world,
    },
};
use iroha_crypto::PublicKey;
use iroha_data_model::{
    Identifiable,
    account::{
        Account, AccountDetails, AccountId, address::ChainDiscriminantGuard, rekey::AccountAlias,
    },
    asset::{AssetDefinition, AssetId, AssetValue},
    sumeragi_finality::{pq::TAIRA_NETWORK_ID_V1, taira_history::TairaOriginV1},
};
use norito::json::{self, JsonDeserialize, Value};
use std::{collections::BTreeMap, io::BufReader, str};

#[path = "native/address_table.rs"]
pub(in crate::migration) mod address_table;
#[path = "native/archive.rs"]
mod archive;
#[path = "native/asset_state.rs"]
mod asset_state;
#[path = "native/contracts.rs"]
pub(in crate::migration) mod contracts;
#[path = "native/convert.rs"]
pub(crate) mod convert;
#[path = "native/identities.rs"]
mod identities;
#[path = "native/inventory.rs"]
pub(in crate::migration) mod inventory;
#[path = "native/lane_custody.rs"]
mod lane_custody;
#[path = "native/ledger.rs"]
mod ledger;
#[path = "native/multisig_archive.rs"]
mod multisig_archive;
#[path = "native/multisig_registry.rs"]
mod multisig_registry;
#[cfg(feature = "cut-run")]
#[path = "native/node_settings.rs"]
pub(crate) mod node_settings;
#[path = "native/offline_money.rs"]
pub(crate) mod offline_money;
#[path = "native/open_rows.rs"]
mod open_rows;
#[path = "native/owners.rs"]
mod owners;
#[path = "native/parliament.rs"]
mod parliament;
#[path = "native/policy.rs"]
mod policy;
#[path = "native/reconstruct.rs"]
pub(in crate::migration) mod reconstruct;
#[path = "native/runtime.rs"]
mod runtime;
#[path = "../../../taira-review-runtime/plan.rs"]
mod runtime_plan;
#[path = "native/sccp.rs"]
mod sccp;
#[path = "native/stakes.rs"]
mod stakes;
#[path = "native/state_rows.rs"]
mod state_rows;
#[path = "native/triggers.rs"]
mod triggers;
#[path = "native/wallet.rs"]
mod wallet;

const LIMIT: usize = 8 << 20;
const TAIRA_DISCRIMINANT: u16 = 369;
const USAGE: &str = "native-components GENERATION SHA256 SOURCE RECEIPTS CATALOG CATALOG_SHA256 [CUSTODY ALIASES [CURRENCY]] NEW_DIR";

/// The one place where a check refuses the cut because of what the old network holds.
///
/// `world` is the World as the old release wrote it. The conversion calls this before it
/// converts any table, so a refusal always describes the source. `accepted` names where the
/// accepted offline remainders come from. After the four signatures that is the signed choices
/// and nothing else. A check adds one line here and passes its own text on.
///
/// It returns what the ledger says about each offline scheme, for the operator.
///
/// # Errors
///
/// Returns the first refusal with its full text.
fn refuse_cut(
    world: &reconstruct::Parts<'_>,
    accepted: offline_money::Accepted<'_>,
) -> Result<offline_money::Money> {
    // Working choice, owner decision 21: no cut while offline money is open, except for the
    // amounts that the four validators sign.
    let money = offline_money::check(offline_money::Tables::of(world)?, accepted)?;
    refuse_deferred_consents(world)?;
    refuse_evidence(world)?;
    Ok(money)
}

/// Whether a table of the source has no row, neither after its last block nor before it.
fn is_empty(table: &str) -> std::result::Result<bool, u32> {
    let images = reconstruct::parts(table)?;
    let empty = |image| images.get(image).is_some_and(|rows| rows.as_ref() == "{}");
    Ok(images.len() == 2 && empty("blocks") && empty("revert"))
}

/// Refuse a source World that holds a deferred consent.
///
/// Such a row binds a trigger or an open multisig proposal to an old account and to the old
/// digest of its program. No rule converts that consent, and dropping it would let the
/// occurrence run without it or block it for ever. The captured States do not have the table,
/// because the old network never selected the service.
fn refuse_deferred_consents(world: &reconstruct::Parts<'_>) -> Result<()> {
    let Some(table) = world.get("runtime_deferred_consents") else {
        return Ok(());
    };
    let empty = is_empty(table)
        .map_err(|code| format!("deferred_consents_refused={code}: the table does not decode"))?;
    if !empty {
        return Err(
            "deferred_consents_refused=1751: a trigger or an open multisig proposal \
            waits with a consent of the old release. It must run, execute or expire in the old \
            network, which must then make one more block, before the cut"
                .into(),
        );
    }
    Ok(())
}

/// Refuse a source World that holds evidence against a validator, open or closed.
///
/// The new release verifies such a row with the certified history around it, and at the end of
/// the archive nothing can. The old release deletes a settled row only 7,200 blocks after the
/// offence or at the later deadline of its lane, and a row about SCCP never
/// (`sumeragi/evidence.rs` and `sumeragi/penalties.rs` there). At the measured rate of the old
/// network that is about half a year, so waiting does not help. Opening the converted State
/// refuses the row too, but only after the whole conversion. It also refuses a State without
/// the table.
fn refuse_evidence(world: &reconstruct::Parts<'_>) -> Result<()> {
    let Some(table) = world.get("consensus_evidence") else {
        return Ok(());
    };
    let empty = is_empty(table)
        .map_err(|code| format!("consensus_evidence_refused={code}: the table does not decode"))?;
    if !empty {
        return Err(
            "consensus_evidence_refused=1757: the old network holds evidence against a \
            validator. No rule carries it. The old release keeps such a row for 7,200 blocks, \
            about half a year, or for ever. Stop the cut and report it: this needs a decision, \
            and waiting does not help"
                .into(),
        );
    }
    Ok(())
}

fn object(v: &Value) -> Result<&json::native::Map> {
    let Value::Object(value) = v else {
        return Err("expected source object".into());
    };
    Ok(value)
}
fn member<'a>(v: &'a Value, name: &str) -> Result<&'a Value> {
    object(v)?
        .get(name)
        .ok_or_else(|| format!("missing public field {name}").into())
}
fn field<T: JsonDeserialize>(v: &Value, name: &str) -> Result<T> {
    json::from_value(member(v, name)?.clone())
        .map_err(|_| format!("invalid native field {name}").into())
}
fn checked_json(bytes: &[u8]) -> Result<Value> {
    let v: Value = json::from_str(str::from_utf8(bytes)?).map_err(|_| "invalid source JSON")?;
    if json::to_json_bounded(&v, MAX_FILE)?.as_bytes() != bytes {
        return Err("noncanonical source JSON".into());
    }
    Ok(v)
}

fn registry_field(catalog: &Value, name: &str) -> Result<Vec<u8>> {
    let record = member(member(catalog, "public_registry")?, name)?;
    let bytes = hex::decode(field::<String>(record, "encoded_hex")?)?;
    if bytes.is_empty() || hash(&bytes) != digest(&field::<String>(record, "sha256")?)? {
        return Err("original registry field differs".into());
    }
    Ok(bytes)
}

fn services(catalog: &Value, rows: &TransitionRecordsV1) -> Result<Services> {
    public_services(
        member(catalog, "public_consensus")?,
        [
            registry_field(catalog, "consensus_keys")?,
            registry_field(catalog, "consensus_keys_by_pk")?,
        ],
        rows,
    )
}

/// The same records, read from the source World instead of a prepared catalog.
fn source_services(world: &reconstruct::Parts<'_>, rows: &TransitionRecordsV1) -> Result<Services> {
    let table = |name: &str| {
        world
            .get(name)
            .ok_or_else(|| format!("the source World has no table {name}"))
    };
    let mut original = json::Map::new();
    for name in [
        "validator_committee_transitions",
        "global_beacon_pulses",
        "global_beacon_key_sessions",
        "global_beacon_dkg",
        "global_beacon_active_session",
        "global_beacon_latest_pulse",
    ] {
        let images = reconstruct::parts(table(name)?)
            .map_err(|code| format!("the source table {name} does not decode ({code})"))?;
        let current = images.get("blocks").ok_or("a source table has no rows")?;
        original.insert(
            name.to_owned(),
            json::from_str(current).map_err(|_| "invalid source JSON")?,
        );
    }
    let text = |name| table(name).map(|text| text.as_bytes().to_vec());
    public_services(
        &Value::Object(original),
        [text("consensus_keys")?, text("consensus_keys_by_pk")?],
        rows,
    )
}

/// `registry` holds the exact text of the key registry and of its index by public key.
fn public_services(
    original: &Value,
    registry: [Vec<u8>; 2],
    rows: &TransitionRecordsV1,
) -> Result<Services> {
    let mut transitions = member(original, "validator_committee_transitions")?.clone();
    let Value::Object(ref mut table) = transitions else {
        return Err("invalid election store".into());
    };
    // Taira's predecessor never enrolled a PQ voter. Read only the exact
    // historical layout with no credentials and no outstanding readiness.
    // The target has no PQ signatures until they are genuinely produced.
    for source in table.values_mut() {
        let Value::Object(row) = source else {
            return Err("invalid election row".into());
        };
        if row.len() != 4
            || row.get("credentials") != Some(&Value::Null)
            || row.get("readiness") != Some(&Value::Array(Vec::new()))
            || !row.contains_key("preparation")
            || !row.contains_key("outcome")
        {
            return Err("unreconciled validator credential or readiness".into());
        }
        row.insert("pq_readiness".into(), Value::Array(Vec::new()));
    }
    let transitions = json::from_value(transitions).map_err(|_| "invalid election progress")?;
    verify_transitions(rows, &transitions)?;
    let pulses: BTreeMap<
        [u8; 32],
        iroha_data_model::consensus::FinalizedGlobalThresholdBeaconPulseV1,
    > = field(original, "global_beacon_pulses")?;
    if pulses != rows.consensus.pulses {
        return Err("public pulse history differs".into());
    }
    let [consensus_keys, consensus_keys_by_pk] = registry;
    Ok(Services {
        consensus_keys,
        consensus_keys_by_pk,
        global_beacon_key_sessions: field(original, "global_beacon_key_sessions")?,
        global_beacon_dkg: field(original, "global_beacon_dkg")?,
        global_beacon_active_session: field(original, "global_beacon_active_session")?,
        global_beacon_latest_pulse: field(original, "global_beacon_latest_pulse")?,
        validator_committee_transitions: transitions,
    })
}

// The independently authenticated source audit must cover every alias, not
// just preferred labels. This path never collapses an actual rekey history.
fn initial_aliases(
    catalog: &Value,
    raw: &[u8],
    addresses: &BTreeMap<String, iroha_data_model::account::AccountId>,
) -> Result<BTreeMap<AccountAlias, iroha_data_model::account::AccountId>> {
    let audit = member(catalog, "alias_inventory")?;
    let registration = member(member(catalog, "registrations")?, "controllers")?;
    if !field::<bool>(audit, "initial_only")?
        || field::<bool>(audit, "upgrade_authorized")?
        || field::<u64>(audit, "height")? != field::<u64>(catalog, "height")?
        || member(audit, "source_sha256")? != member(member(catalog, "consensus")?, "source")?
        || member(audit, "records_sha256")? != member(registration, "records_sha256")?
        || member(audit, "ids_sha256")? != member(registration, "ids_sha256")?
    {
        return Err("unverified alias continuity".into());
    }
    read_aliases(audit, raw, addresses, addresses.len())
}

fn read_aliases(
    audit: &Value,
    raw: &[u8],
    addresses: &BTreeMap<String, AccountId>,
    primary: usize,
) -> Result<BTreeMap<AccountAlias, AccountId>> {
    let counts = member(audit, "counts")?;
    if hash(raw) != digest(&field::<String>(audit, "aliases_sha256")?)?
        || field::<usize>(counts, "accounts")? != addresses.len()
        || field::<usize>(counts, "primary_initial")? != primary
        || field::<usize>(counts, "records_with_history")? != 0
        || field::<usize>(counts, "selected_account_recovery_policies")? != 0
        || field::<usize>(counts, "selected_account_recovery_requests")? != 0
        || field::<usize>(counts, "additional_aliases")?
            != field::<usize>(counts, "additional_initial")?
        || primary.checked_add(field::<usize>(counts, "additional_initial")?)
            != Some(field::<usize>(counts, "bound_aliases")?)
    {
        return Err("unverified alias continuity".into());
    }
    let Value::Array(bindings) = checked_json(raw)? else {
        return Err("invalid original alias table".into());
    };
    let mut aliases = BTreeMap::new();
    for row in bindings {
        let Value::Array(pair) = row else {
            return Err("invalid original alias row".into());
        };
        let [key, Value::String(retired)] = pair.as_slice() else {
            return Err("invalid original alias pair".into());
        };
        let label: AccountAlias =
            json::from_value(key.clone()).map_err(|_| "invalid original alias key")?;
        let id = addresses
            .get(retired)
            .ok_or("unmapped original alias holder")?;
        if aliases.insert(label, id.clone()).is_some() {
            return Err("duplicate original alias".into());
        }
    }
    if aliases.len() != field::<usize>(counts, "bound_aliases")? {
        return Err("missing original aliases".into());
    }
    Ok(aliases)
}

fn registration(
    catalog: &Value,
    financial: money::FinancialStoreV1,
    issue: &super::MigratedIssueV1,
    authorities: &[u8],
    custody: Option<&(PrivateDirectory, PrivateDirectory)>,
) -> Result<IssueRows> {
    let info = member(catalog, "issue")?;
    if !object(member(info, "withheld_sha256")?)?.is_empty()
        || field::<u64>(info, "metadata_rows")? != 0
    {
        return Err("registration requires the original metadata".into());
    }
    let mut values = object(member(info, "public_fields")?)?.clone();
    let (id, money) = financial.definition;
    if values.len() != 10 {
        return Err("invalid registration shape".into());
    }
    for (name, v) in [
        ("id", json::to_value(&id)?),
        ("owned_by", json::to_value(&money.owned_by)?),
        ("total_quantity", json::to_value(&money.total_quantity)?),
    ] {
        if values.insert(name.to_string(), v).is_some() {
            return Err("duplicate monetary field".into());
        }
    }
    let definition: AssetDefinition =
        json::from_value(Value::Object(values)).map_err(|_| "invalid native definition")?;
    if definition.spec() != money.spec
        || definition.balance_scope_policy() != money.balance_scope_policy
        || definition.owned_by() != &issue.owner
        || definition.id() != &issue.id
        || definition.total_quantity() != &issue.supply
    {
        return Err("definition fails monetary reconciliation".into());
    }
    let registrations = member(member(catalog, "registrations")?, "controllers")?;
    if field::<usize>(registrations, "count")? != issue.accounts.len() {
        return Err("registration count differs".into());
    }
    let mut accounts = BTreeMap::new();
    let mut wallets = BTreeMap::new();
    let mut details = if let Some((directory, _)) = custody {
        let bytes = directory.read("source-accounts.json", LIMIT)?;
        if hash(&bytes) != digest(&field::<String>(registrations, "records_sha256")?)? {
            return Err("account source changed".into());
        }
        let raw = directory.read("source-wallet-rows.bin", MAX_FILE)?;
        if hash(&raw) != issue.controls.wallet_rows {
            return Err("wallet ledger source changed".into());
        }
        wallets = wallet_rows(&raw, issue.controls.wallet_count)?;
        let reserve = money::reserve_rows(issue, &wallets, TAIRA_NETWORK_ID_V1)?;
        money::verify_reserve_rows(issue, &wallets, TAIRA_NETWORK_ID_V1, &reserve)?;
        // Only registration and permanent index encodings have an authenticated
        // mapping to this release. Keep the remaining original rows in custody.
        wallets = reserve;
        Some(object(&checked_json(&bytes)?)?.clone())
    } else {
        None
    };
    let proof: Value =
        json::from_str(str::from_utf8(authorities)?).map_err(|_| "invalid authority evidence")?;
    let mut addresses = BTreeMap::new();
    for r in field::<Vec<Value>>(&proof, "controllers")? {
        let literal: String = field(&r, "retired")?;
        let target: String = field(&r, "target")?;
        let (_, retired) = predecessor_decode_i105(&literal, Some(TAIRA_DISCRIMINANT))
            .map_err(|_| "invalid historical controller address")?;
        if addresses.insert(retired, (literal, target)).is_some() {
            return Err("repeated source account".into());
        }
    }
    let mut keys: Vec<_> = addresses.values().map(|(key, _)| key.clone()).collect();
    keys.sort();
    if hash(json::to_json_bounded(&keys, LIMIT)?.as_bytes())
        != digest(&field::<String>(registrations, "ids_sha256")?)?
    {
        return Err("registration addresses differ".into());
    }
    let mut mapping = BTreeMap::new();
    for row in &issue.accounts {
        let (literal, target) = addresses
            .remove(&row.retired)
            .ok_or("missing historical registration")?;
        if row
            .account
            .canonical_i105()
            .map_err(|_| "invalid native address")?
            != target
        {
            return Err("controller target or Taira network differs".into());
        }
        let record: AccountDetails = if let Some(d) = details.as_mut() {
            let value = d.remove(&literal).ok_or("missing account details")?;
            json::from_value(value).map_err(|_| "invalid original account details")?
        } else {
            // The unqualified balance projection contains only the certified
            // identities. Never present it as a recovery of identity metadata.
            AccountDetails::default()
        };
        let id = row.account.clone();
        if mapping.insert(literal, id.clone()).is_some() {
            return Err("duplicate original controller".into());
        }
        let account = Account {
            id: id.clone(),
            metadata: record.metadata,
            label: record.label,
            uaid: record.uaid,
            opaque_ids: record.opaque_ids,
        };
        if accounts.insert(id, account).is_some() {
            return Err("controller collision".into());
        }
    }
    if !addresses.is_empty() || details.is_some_and(|d| !d.is_empty()) {
        return Err("surplus registration".into());
    }
    let aliases = if let Some((_, directory)) = custody {
        initial_aliases(
            catalog,
            &directory.read("source-aliases.json", LIMIT)?,
            &mapping,
        )?
    } else {
        BTreeMap::new()
    };
    Ok(IssueRows {
        aliases,
        definitions: BTreeMap::from([(
            id,
            IssueRegistration {
                definition,
                incarnation: field(info, "incarnation")?,
                home: field(info, "direct_home")?,
                binding: field(info, "alias_binding")?,
            },
        )]),
        accounts,
        controllers: financial.account_controllers,
        holdings: financial.assets,
        permissions: financial.account_permissions,
        wallets,
    })
}

const GENESIS_FILE: &str = "1.norito";
const GENESIS_BYTES: usize = 116_072;
const GENESIS_SHA256: &str = "b352b7478c8e120052c29d78802dd61ffbf557cece93ff4421cc05cd31a422a0";

// Pin the exact proof before decoding. Only its authenticated authority and
// signed consensus context may supply the historical escrow and staking terms.
pub(in crate::migration) fn authenticated_genesis<T>(
    inputs: &PrivateDirectory,
    project: impl FnOnce(&[u8]) -> T,
) -> Result<(TairaOriginV1, T)> {
    use iroha_data_model::sumeragi_finality::SumeragiFinalityProof;
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let bytes = inputs.read(GENESIS_FILE, GENESIS_BYTES)?;
    if bytes.len() != GENESIS_BYTES || hex::encode(hash(&bytes)) != GENESIS_SHA256 {
        return Err("genesis proof differs from the archive".into());
    }
    let proof: SumeragiFinalityProof = norito::decode_canonical_with_limits(
        &bytes,
        norito::canonical_decode_limits(GENESIS_BYTES),
    )?;
    if norito::encode_canonical(&proof)?.as_slice() != bytes.as_slice() {
        return Err("noncanonical genesis proof".into());
    }
    let origin =
        TairaOriginV1::authenticate(&proof).map_err(|_| "genesis authentication refused")?;
    Ok((origin, project(&bytes)))
}

pub(in crate::migration) fn authenticated_origin(
    inputs: &PrivateDirectory,
) -> Result<TairaOriginV1> {
    authenticated_genesis(inputs, |_| ()).map(|(origin, ())| origin)
}

// Reconstruct the same gas identity in intermediate projections without holding
// the operator's proof in process-global state. Authentication checks this pin.
fn genesis_escrow_seed() -> Result<Vec<u8>> {
    Ok(TairaOriginV1::pinned_authority()?.to_string().into_bytes())
}

#[cfg(test)]
fn synthetic_authority() -> PublicKey {
    iroha_crypto::KeyPair::from_seed(vec![82; 32], iroha_crypto::Algorithm::Ed25519)
        .public_key()
        .clone()
}

// The old gas custody public key was a deterministic non-signing placeholder.
// Recompute it from signed genesis. Only that exact historical ID can map
// to this protocol account, which must match the independently staged reserve.
fn currency_rekey(
    escrow: &AccountId,
    authority: &PublicKey,
) -> Result<iroha_adoption_import::AdoptionRekey> {
    use iroha_adoption_import::{AdoptionRekey, DerivedRow, PredecessorDerivation};
    use iroha_data_model::account::protocol_domains::LOCALNET_GAS_CUSTODY;
    let seed = authority.to_string().into_bytes();
    let expected = AccountId::protocol(LOCALNET_GAS_CUSTODY, &[&seed]);
    if escrow != &expected {
        return Err("unexpected currency escrow account".into());
    }
    let fields = vec![seed];
    let mut rekey = AdoptionRekey::new();
    let retired = rekey
        .insert_derived(DerivedRow {
            domain: LOCALNET_GAS_CUSTODY,
            predecessor: PredecessorDerivation::NonSigningKey(fields.clone()),
            fields,
            stored: None,
        })
        .map_err(|_| "currency escrow derivation failed")?;
    let target = rekey
        .rekey(&retired)
        .map_err(|_| "invalid currency escrow mapping")?;
    if AccountId::from_id_bytes(target) != expected {
        return Err("currency escrow identity differs".into());
    }
    Ok(rekey)
}

// Read the registration, union of original principals and complete currency
// table in the same private sandbox. Never infer a holding from a liability.
fn add_currency(
    catalog: &Value,
    directory: &PrivateDirectory,
    stakes: &NposRows,
    authority: &PublicKey,
    rows: &mut IssueRows,
) -> Result<()> {
    use iroha_adoption_import::{decode_retired_literal, retired_controller};
    use iroha_primitives::numeric::{Quantity, XorQuantity};
    use std::collections::BTreeSet;

    let audit = member(catalog, "currency_inventory")?;
    let groups = member(audit, "registrations")?;
    let original = member(catalog, "registrations")?;
    let union = member(groups, "union")?;
    let aliases = member(audit, "aliases")?;
    let info = member(catalog, "xor")?;
    let source = member(catalog, "consensus")?;
    let consensus = member(source, "projection")?;
    let backing = member(consensus, "escrow")?;
    let custody = member(consensus, "custody")?;
    let counts = member(aliases, "counts")?;

    if !field::<bool>(audit, "initial_registration_eligible")?
        || !field::<bool>(audit, "all_principals_registered")?
        || !field::<bool>(audit, "xor_supply_matches")?
        || field::<bool>(audit, "upgrade_authorized")?
        || field::<usize>(audit, "xor_metadata_rows")? != 0
        || !object(member(info, "withheld_sha256")?)?.is_empty()
        || member(audit, "height")? != member(catalog, "height")?
        || member(audit, "source_sha256")? != member(source, "source")?
        || member(audit, "receipt_sha256")?
            != member(member(catalog, "alias_inventory")?, "receipt_sha256")?
        || member(audit, "xor_definition_sha256")? != member(info, "definition_sha256")?
        || member(audit, "xor_balances_sha256")? != member(catalog, "xor_balances_sha256")?
        || member(audit, "genesis_registrations_sha256")?
            != member(custody, "genesis_registrations_sha256")?
        || member(audit, "self_stakes_matched")? != member(custody, "self_stakes_matched")?
        || member(audit, "escrow_holdings_sha256")? != member(backing, "holdings_sha256")?
        || member(audit, "reserves_sha256")? != member(backing, "reserves_sha256")?
        || member(aliases, "ids_sha256")? != member(union, "ids_sha256")?
        || member(aliases, "records_sha256")? != member(union, "records_sha256")?
        || !field::<bool>(aliases, "initial_only")?
    {
        return Err("unverified currency inventory".into());
    }
    for key in [
        "controllers",
        "xor_holders",
        "xor_owner",
        "stakers",
        "escrow",
    ] {
        if member(groups, key)? != member(original, key)? {
            return Err("inconsistent currency principals".into());
        }
    }
    let read = |filename: &str, record: &Value, key: &str| -> Result<Value> {
        let raw = directory.read(filename, LIMIT)?;
        if hash(&raw) != digest(&field::<String>(record, key)?)? {
            return Err("changed currency source".into());
        }
        checked_json(&raw)
    };
    let registrations = read("source-accounts.json", union, "records_sha256")?;
    let accounts = object(&registrations)?;
    let old = accounts.keys().cloned().collect::<BTreeSet<_>>();
    if accounts.len() != field::<usize>(union, "count")?
        || hash(json::to_json_bounded(&old.iter().collect::<Vec<_>>(), LIMIT)?.as_bytes())
            != digest(&field::<String>(union, "ids_sha256")?)?
    {
        return Err("currency account set differs".into());
    }
    let ids = old
        .iter()
        .map(|literal| decode_retired_literal(literal, TAIRA_DISCRIMINANT))
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| "invalid currency address")?;
    let escrow = stakes
        .escrow_holdings
        .keys()
        .next()
        .ok_or("missing currency escrow")?
        .account();
    if stakes.escrow_holdings.len() != 1 {
        return Err("unexpected currency escrow count".into());
    }
    let table = currency_rekey(escrow, authority)?
        .account_table(ids, TAIRA_DISCRIMINANT)
        .map_err(|_| "currency controller mapping refused")?;
    let mut mapping = BTreeMap::new();
    let mut required = rows.accounts.keys().cloned().collect::<BTreeSet<_>>();
    let mut primary = 0_usize;
    for row in table.rows() {
        let id = AccountId::from_id_bytes(row.new_id);
        let controller = if row.derived.is_some() {
            if &id != escrow {
                return Err("unrecognized currency protocol account".into());
            }
            None
        } else {
            let key =
                retired_controller(&row.retired).map_err(|_| "invalid currency controller")?;
            if !id.is_bound_to(&key) {
                return Err("currency controller differs".into());
            }
            Some(key)
        };
        if id.canonical_i105().map_err(|_| "invalid target")? != row.new_i105
            || mapping
                .insert(row.retired_i105.clone(), id.clone())
                .is_some()
        {
            return Err("ambiguous currency controller".into());
        }
        let details: AccountDetails = field(&registrations, &row.retired_i105)
            .map_err(|_| "unsupported currency account details")?;
        primary += usize::from(details.label.is_some());
        if let Some(prior) = rows.accounts.get(&id) {
            if prior.metadata != details.metadata
                || prior.label != details.label
                || prior.uaid != details.uaid
                || prior.opaque_ids != details.opaque_ids
                || rows.controllers.get(&id) != controller.as_ref()
            {
                return Err("inconsistent shared registration".into());
            }
        } else {
            if let Some(key) = controller {
                rows.controllers.insert(id.clone(), key);
            }
            rows.accounts.insert(
                id.clone(),
                Account {
                    id,
                    metadata: details.metadata,
                    label: details.label,
                    uaid: details.uaid,
                    opaque_ids: details.opaque_ids,
                },
            );
        }
    }
    if rows.accounts.len() != old.len()
        || mapping.len() != old.len()
        || field::<usize>(counts, "primary_initial")? != primary
        || field::<usize>(counts, "primary_labels")? != primary
    {
        return Err("incomplete currency account mapping".into());
    }
    let raw = directory.read("source-aliases.json", LIMIT)?;
    let bindings = read_aliases(aliases, &raw, &mapping, primary)?;
    if rows.aliases.iter().any(|(k, v)| bindings.get(k) != Some(v)) {
        return Err("currency aliases conflict with initial records".into());
    }
    rows.aliases = bindings;
    let mut original = read("source-definition.json", audit, "xor_definition_sha256")?;
    let owner: String = field(&original, "owned_by")?;
    let target = mapping.get(&owner).ok_or("currency owner not registered")?;
    required.insert(target.clone());
    let Value::Object(ref mut fields) = original else {
        return Err("invalid currency registration".into());
    };
    fields.insert("owned_by".to_owned(), json::to_value(target)?);
    let definition: AssetDefinition =
        json::from_value(original).map_err(|_| "currency definition rejected")?;
    let id = definition.id().clone();
    let prefix = format!("{id}#");
    if rows.definitions.contains_key(&id)
        || stakes.escrow_holdings.is_empty()
        || stakes
            .escrow_holdings
            .keys()
            .any(|asset| asset.definition() != &id)
    {
        return Err("currency differs from stake backing".into());
    }
    let balances = read("source-balances.json", audit, "xor_balances_sha256")?;
    let holdings = object(&balances)?;
    if holdings.len() != field::<usize>(member(groups, "xor_holders")?, "count")? {
        return Err("currency holder count differs".into());
    }
    let mut total = Quantity::zero();
    for (key, value) in holdings {
        let old_id = key
            .strip_prefix(&prefix)
            .ok_or("currency balance identity differs")?;
        let account = mapping.get(old_id).ok_or("unregistered currency holder")?;
        required.insert(account.clone());
        let units: Quantity =
            json::from_value(value.clone()).map_err(|_| "invalid currency units")?;
        XorQuantity::try_from_quantity(units.clone()).map_err(|_| "invalid currency precision")?;
        if units.is_zero()
            || definition.spec().check(units.as_numeric()).is_err()
            || rows
                .holdings
                .insert(
                    AssetId::new(id.clone(), account.clone()),
                    AssetValue::new(units.clone()),
                )
                .is_some()
        {
            return Err("invalid or repeated currency balance".into());
        }
        total = total.checked_add(&units).map_err(|_| "currency overflow")?;
    }
    required.extend(
        stakes
            .public_lane_validators
            .keys()
            .map(|(_, account)| account.clone()),
    );
    if definition.total_quantity() != &total {
        return Err("currency supply differs".into());
    }
    if !required.iter().eq(rows.accounts.keys()) {
        return Err("currency principal set differs".into());
    }
    if stakes
        .escrow_holdings
        .iter()
        .any(|(k, v)| rows.holdings.get(k).map(|q| &q.0) != Some(v))
    {
        return Err("currency backing differs".into());
    }
    rows.definitions.insert(
        id,
        IssueRegistration {
            definition,
            incarnation: field(info, "incarnation")?,
            home: field(info, "direct_home")?,
            binding: field(info, "alias_binding")?,
        },
    );
    Ok(())
}

/// Manifest of private components, deliberately distinct from generation.norito
/// and all launchable State and snapshot formats.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::OfflineNativeComponentsV1")]
struct Components {
    record_generation: [u8; 32],
    catalog: [u8; 32],
    height: u64,
    issue_account_details: bool,
    component_root: [u8; 32],
    fields: BTreeMap<String, [u8; 32]>,
}

fn publish_components(path: &Path, mut manifest: Components, files: Files) -> Result<[u8; 32]> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let dir = PrivateDirectory::open(parent)?;
    let name = path.file_name().ok_or("missing destination")?;
    if files.is_empty()
        || files.contains_key("components.norito")
        || files.values().any(|v| v.is_empty() || v.len() > MAX_FILE)
    {
        return Err("invalid component output".into());
    }
    manifest.fields = files.iter().map(|(k, v)| (k.clone(), hash(v))).collect();
    let wire = norito::encode_canonical(&manifest)?;
    let mut entries: Vec<_> = files
        .iter()
        .map(|(name, v)| (name.as_str(), v.as_slice()))
        .collect();
    entries.push(("components.norito", wire.as_slice()));
    let owned = dir.publish_private_child(name, &entries)?;
    let reopened = PrivateDirectory::open(path)?;
    if owned.identity()? != reopened.identity()?
        || reopened.entries(64)?.len() != entries.len()
        || reopened.read("components.norito", LIMIT)?.as_slice() != wire
    {
        return Err("published component identity changed".into());
    }
    for (name, pin) in &manifest.fields {
        if hash(&reopened.read(name, MAX_FILE)?) != *pin {
            return Err("published component changed".into());
        }
    }
    reopened.revalidate()?;
    owned.revalidate()?;
    dir.revalidate()?;
    Ok(hash(&wire))
}

fn read_catalog(path: &str, pin: [u8; 32], g: &Generation) -> Result<Value> {
    let bytes = super::super::read(Path::new(path), LIMIT)?;
    if hash(&bytes) != pin {
        return Err("unverified catalog".into());
    }
    let d = checked_json(&bytes)?;
    let consensus = member(&d, "consensus")?;
    if field::<u64>(&d, "height")? != g.height
        || field::<u64>(consensus, "height")? != g.height
        || digest(&field::<String>(consensus, "source")?)? != g.source_snapshot
        || field::<bool>(&d, "upgrade_authorized")?
        || field::<String>(&d, "state")? != "native_sources_compared"
    {
        return Err("catalog does not describe the source snapshot".into());
    }
    Ok(d)
}

pub(in crate::migration) fn run(args: &[String], whole: bool) -> Result<()> {
    // Match the live node's address context for both registration and the
    // round trip through the native JSON snapshot fields. Keep it thread-local.
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let [
        dir,
        manifest_pin,
        source,
        receipts,
        catalog,
        catalog_pin,
        options @ ..,
    ] = args
    else {
        return Err(USAGE.into());
    };
    let (private, currency, out, donor) = match options {
        [dest] if !whole => (None, None, dest, None),
        [custody, aliases, rest @ .., dest]
            if (!whole && rest.len() <= 1) || (whole && (3..=6).contains(&rest.len())) =>
        {
            (
                Some((
                    PrivateDirectory::open(Path::new(custody))?,
                    PrivateDirectory::open(Path::new(aliases))?,
                )),
                rest.first()
                    .map(|folder| PrivateDirectory::open(Path::new(folder)))
                    .transpose()?,
                dest,
                if let [_, folder, pin, ..] = rest {
                    Some((PrivateDirectory::open(Path::new(folder))?, digest(pin)?))
                } else {
                    None
                },
            )
        }
        _ if whole => return Err(reconstruct::USAGE.into()),
        _ => return Err(USAGE.into()),
    };
    let destination = Path::new(out);
    if destination.try_exists()? {
        return Err("expected an unused component directory".into());
    }
    let dir = PrivateDirectory::open(Path::new(dir))?;
    let pin = digest(manifest_pin)?;
    let wire = dir.read("generation.norito", 1 << 20)?;
    if hash(&wire) != pin {
        return Err("unverified record generation".into());
    }
    let g = decode!(Generation, &wire);
    if g.network != TAIRA_NETWORK_ID_V1
        || !g.includes_escrow
        || g.height <= super::super::FOUNDATION_HEIGHT
        || g.files.len() > 125
        || g.files.keys().any(|name| {
            name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        })
    {
        return Err("invalid Taira generation".into());
    }
    validate_files(&dir, &g)?;
    let catalog_pin = digest(catalog_pin)?;
    let catalog = read_catalog(catalog, catalog_pin, &g)?;
    let source = Inputs::new(
        Path::new(source),
        g.source_snapshot,
        g.source_inputs,
        if g.includes_custody {
            "produce-custody"
        } else {
            "produce-escrow"
        },
        (g.height, g.block, g.result),
    )?;
    let get = |name: &str| -> Result<Vec<u8>> {
        let bytes = dir.read(name, MAX_FILE)?;
        if g.files.get(name) != Some(&hash(&bytes)) {
            return Err("unbound stored rows".into());
        }
        Ok(bytes.to_vec())
    };
    for (k, v) in &source.files {
        if &get(k)? != v {
            return Err("source projection differs".into());
        }
    }
    let original = RetainedHistory::read(
        BufReader::new(super::super::regular(Path::new(receipts), MAX_FILE)?),
        g.height,
    )?;
    if original.commitments() != g.transaction_commitments {
        return Err("receipt commitment mismatch".into());
    }
    let count = g
        .files
        .keys()
        .filter(|k| k.starts_with("transactions-"))
        .count();
    let store = OriginalStore {
        membership: get("membership.norito")?,
        pages: (0..count)
            .map(|i| get(&format!("transactions-{i:03}.norito")))
            .collect::<Result<Vec<_>>>()?,
    };
    if store.readback(&original)? != original {
        return Err("original receipt archive differs".into());
    }
    let replay = decode!(ReplayOwnersV1, &store.membership);
    drop(store);
    let budget = AllocationBudget::new(512 << 20);
    let tx = native_membership(&budget, replay.height, &replay.blocks, &replay.latest_block)?;
    eprintln!(
        "native_membership_verified={} receipts={}",
        original.external_index().len(),
        original.receipts().len()
    );
    let rows = decode!(TransitionRecordsV1, &get("npos.norito")?);
    let escrow = decode!(StakeStoreV1, &get("escrow.norito")?);
    if norito::encode_canonical(&rows.consensus)?
        != source
            .src
            .read("pre-execution-npos.norito", MAX_FILE)?
            .as_slice()
        || rows.consensus.tip.0 != g.height
        || rows.consensus.tip.2 != g.result
    {
        return Err("stale consensus projection".into());
    }
    let binding = source.bindings.as_ref().ok_or("missing stake binding")?;
    let staged = NativeNposRowsV1::prepare(&rows, &escrow, &source.principal, binding)?;
    let wire = staged.to_bytes()?;
    staged.verify_readback(&wire)?;
    let services = services(&catalog, &rows)?;
    let stakes = decode!(NposRows, &wire);
    let monetary = get("monetary.norito")?;
    money::verify_readback(&source.issue, &source.grants, &monetary)?;
    let financial = decode!(money::FinancialStoreV1, &monetary);
    let mut issue = registration(
        &catalog,
        financial,
        &source.issue,
        &get("authorities.bin")?,
        private.as_ref(),
    )?;
    if let Some(dir) = &currency {
        let origin = authenticated_origin(&source.src)?;
        add_currency(&catalog, dir, &stakes, origin.authority(), &mut issue)?;
        dir.revalidate()?;
    }
    let world = stage_world(&budget, Some(&issue), &stakes, Some(&services))?;
    let mut files = Files::from([
        ("transactions.json".into(), tx),
        ("world.json".into(), world.field),
        ("native-npos.norito".into(), wire),
        ("target-history.norito".into(), original.to_bytes()?),
    ]);
    for (name, bytes) in stakes.stake_fields()? {
        files.insert(format!("{name}.json"), bytes);
    }
    source.src.revalidate()?;
    if let Some((private, aliases)) = &private {
        private.revalidate()?;
        aliases.revalidate()?;
    }
    dir.revalidate()?;
    if let Some((donor, donor_pin)) = donor {
        let (custody, _) = private
            .as_ref()
            .ok_or("missing retained wallet inventory")?;
        let input = custody.read("source-wallet-rows.bin", MAX_FILE)?;
        if hash(&input) != source.issue.controls.wallet_rows {
            return Err("wallet ledger source changed".into());
        }
        let originals = wallet_rows(&input, source.issue.controls.wallet_count)?;
        custody.revalidate()?;
        let escrow_asset = stakes
            .escrow_holdings
            .keys()
            .next()
            .ok_or("missing escrow")?;
        let committee = rows
            .consensus
            .schedule
            .ready(g.height.checked_add(1).ok_or("invalid donor height")?)
            .map_err(|_| "missing authenticated committee")?
            .epoch
            .committee
            .iter()
            .map(|seat| seat.validator.public_key().clone())
            .collect::<Vec<_>>();
        // The whole-state form above has five fixed private inputs and a destination.
        let flags = &options[5..options.len() - 1];
        let (mode, flags) = match flags {
            [flag] if flag == "--rehearse-runtime" => (reconstruct::Mode::Runtime, &flags[1..]),
            [flag] if flag == "--rehearse-custody" => (reconstruct::Mode::Custody, &flags[1..]),
            [flag, rest @ ..] if flag == "--archive-terminal-support" => {
                (reconstruct::Mode::Archive, rest)
            }
            _ => (reconstruct::Mode::Strict, flags),
        };
        if !flags.is_empty() {
            return Err(reconstruct::USAGE.into());
        }
        let review = reconstruct::check(
            &donor,
            donor_pin,
            &g,
            pin,
            catalog_pin,
            &files,
            escrow_asset,
            &originals,
            &committee,
            &source.src,
            mode,
        )
        .map_err(|code| {
            eprintln!("native_state_error={code}");
            "offline state reconstruction refused"
        })?;
        donor.revalidate()?;
        return reconstruct::publish(destination, g.height, &review);
    }
    let manifest = Components {
        record_generation: pin,
        catalog: catalog_pin,
        height: g.height,
        issue_account_details: private.is_some(),
        component_root: world.component_root,
        fields: BTreeMap::new(),
    };
    let result = publish_components(destination, manifest, files)?;
    println!(
        "native_components_sha256={} height={} entries={} accounts={} balances={} validators={} account_details={} full_state=false snapshot_created=false",
        hex::encode(result),
        g.height,
        world.entries,
        issue.accounts.len(),
        issue.holdings.len(),
        escrow.validators.len(),
        private.is_some()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_components_use_taira_addresses_and_restore_the_outer_network() {
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::account::AccountId;
        let pair = KeyPair::from_seed(vec![7; 32], Algorithm::Ed25519);
        let id = AccountId::new(pair.public_key().clone());
        let _outer = ChainDiscriminantGuard::enter(753);
        let before = id.canonical_i105().unwrap();
        {
            let _taira = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
            let target = id.canonical_i105().unwrap();
            assert!(target.starts_with("test"));
            assert_ne!(before, target);
            assert_eq!(json::to_value(&id).unwrap(), Value::String(target));
        }
        assert_eq!(id.canonical_i105().unwrap(), before);
    }
    #[test]
    fn native_components_rebind_initial_aliases_only() {
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::account::AccountId;
        use iroha_model_base::topology::DataSpaceId;
        let key = KeyPair::from_seed(vec![27; 32], Algorithm::Ed25519);
        let id = AccountId::new(key.public_key().clone());
        let addresses = BTreeMap::from([("old".to_owned(), id.clone())]);
        let alias = AccountAlias::domainless("driver".parse().unwrap(), DataSpaceId::new(7));
        let value = Value::Array(vec![Value::Array(vec![
            json::to_value(&alias).unwrap(),
            Value::String("old".to_owned()),
        ])]);
        let bytes = json::to_json_bounded(&value, LIMIT).unwrap();
        let pin = hex::encode(hash(bytes.as_bytes()));
        let template = r#"{
            "height":10,"consensus":{"source":"source"},
            "registrations":{"controllers":{"ids_sha256":"ids","records_sha256":"records"}},
            "alias_inventory":{"initial_only":true,"upgrade_authorized":false,
                "height":10,"ids_sha256":"ids","records_sha256":"records",
                "source_sha256":"source","aliases_sha256":"PIN",
                "counts":{"accounts":1,"primary_initial":1,"records_with_history":0,
                    "selected_account_recovery_policies":0,"selected_account_recovery_requests":0,
                    "bound_aliases":1,"additional_aliases":0,"additional_initial":0}}}"#
            .replace("PIN", &pin);
        let check =
            |s: &str| initial_aliases(&json::from_str(s).unwrap(), bytes.as_bytes(), &addresses);
        assert_eq!(check(&template).unwrap(), BTreeMap::from([(alias, id)]));
        for changed in [
            template.replace(&pin, &"0".repeat(64)),
            template.replace("history\":0", "history\":1"),
            template.replace("requests\":0", "requests\":1"),
            template.replace("bound_aliases\":1", "bound_aliases\":2"),
            template.replace("only\":true", "only\":false"),
        ] {
            assert!(check(&changed).is_err());
        }
    }
    #[test]
    fn native_currency_escrow_has_no_signing_controller() {
        check_currency_escrow(&synthetic_authority());
    }

    #[test]
    fn genesis_requires_the_exact_private_archive_file() {
        use iroha_fs::{OwnerDirectory, PublishMode};
        let tmp = tempfile::tempdir().unwrap();
        let inputs = OwnerDirectory::open(tmp.path())
            .unwrap()
            .create_private_child("inputs")
            .unwrap();
        assert!(authenticated_origin(&inputs).is_err());
        inputs
            .write_atomic("other.norito", &[1], PublishMode::CreateNew)
            .unwrap();
        assert!(authenticated_origin(&inputs).is_err());
        for size in [0, GENESIS_BYTES - 1, GENESIS_BYTES, GENESIS_BYTES + 1] {
            inputs
                .write_atomic(GENESIS_FILE, &vec![0; size], PublishMode::Replace)
                .unwrap();
            let failure = authenticated_origin(&inputs)
                .err()
                .expect("invalid genesis accepted");
            if size == GENESIS_BYTES {
                assert_eq!(
                    failure.to_string(),
                    "genesis proof differs from the archive"
                );
            }
        }
        #[cfg(unix)]
        {
            std::fs::remove_file(inputs.path().join(GENESIS_FILE)).unwrap();
            std::os::unix::fs::symlink("other.norito", inputs.path().join(GENESIS_FILE)).unwrap();
            assert!(authenticated_origin(&inputs).is_err());
        }
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn native_currency_genesis_escrow_has_no_signing_controller() {
        let directory =
            std::env::var_os("TAIRA_MIGRATION_INPUT_DIR").expect("private archive directory");
        let inputs = PrivateDirectory::open(directory).unwrap();
        let origin = authenticated_origin(&inputs).unwrap();
        assert_eq!(
            genesis_escrow_seed().unwrap(),
            origin.authority().to_string().into_bytes()
        );
        check_currency_escrow(origin.authority());
    }

    fn check_currency_escrow(authority: &PublicKey) {
        use iroha_adoption_import::{
            PredecessorDerivation, rekey_controller_id, retired_controller,
        };
        use iroha_data_model::account::protocol_domains::LOCALNET_GAS_CUSTODY;
        let key = authority.to_string().into_bytes();
        let escrow = AccountId::protocol(LOCALNET_GAS_CUSTODY, &[&key]);
        let original =
            PredecessorDerivation::NonSigningKey(vec![key]).retired_id(LOCALNET_GAS_CUSTODY);
        let signing = AccountId::from_id_bytes(rekey_controller_id(&original).unwrap());
        assert!(currency_rekey(&signing, authority).is_err());
        let mapping = currency_rekey(&escrow, authority).unwrap();
        let table = mapping
            .account_table([original.clone()], TAIRA_DISCRIMINANT)
            .unwrap();
        let row = &table.rows()[0];
        assert!(row.derived.is_some());
        assert_eq!(AccountId::from_id_bytes(row.new_id), escrow);
        assert!(!escrow.is_bound_to(&retired_controller(&original).unwrap()));
    }
    #[test]
    fn native_currency_accounts_may_have_no_primary_label() {
        use iroha_crypto::{Algorithm, KeyPair};
        let pair = KeyPair::from_seed(vec![19; 32], Algorithm::Ed25519);
        let addresses = BTreeMap::from([(
            "holder".to_owned(),
            AccountId::new(pair.public_key().clone()),
        )]);
        let template = r#"{"aliases_sha256":"PIN","counts":{"accounts":1,"primary_initial":0,
            "records_with_history":0,"selected_account_recovery_policies":0,
            "selected_account_recovery_requests":0,"bound_aliases":0,
            "additional_aliases":0,"additional_initial":0}}"#
            .replace("PIN", &hex::encode(hash(b"[]")));
        let audit = json::from_str(&template).unwrap();
        assert!(
            read_aliases(&audit, b"[]", &addresses, 0)
                .unwrap()
                .is_empty()
        );
        assert!(read_aliases(&audit, b"[]", &addresses, 1).is_err());
        assert!(read_aliases(&audit, b"[{}]", &addresses, 0).is_err());
    }

    #[test]
    fn a_deferred_consent_of_the_old_release_refuses_the_cut() {
        use std::borrow::Cow;
        let with = |table: &'static str| {
            refuse_deferred_consents(&BTreeMap::from([(
                "runtime_deferred_consents",
                Cow::Borrowed(table),
            )]))
        };
        refuse_deferred_consents(&BTreeMap::new()).unwrap();
        with(r#"{"revert":{},"blocks":{}}"#).unwrap();
        for table in [
            r#"{"revert":{},"blocks":{"key":{}}}"#,
            r#"{"revert":{"key":null},"blocks":{}}"#,
            r#"{"blocks":{}}"#,
        ] {
            let text = with(table).unwrap_err().to_string();
            assert!(text.contains("deferred_consents_refused=1751"), "{text}");
        }
        assert!(with("[]").is_err());
    }

    /// A closed row blocks like an open one, and so does a row that only the undo image holds.
    #[test]
    fn evidence_against_a_validator_refuses_the_cut_before_the_conversion() {
        use std::borrow::Cow;
        let with = |table: &'static str| {
            refuse_evidence(&BTreeMap::from([(
                "consensus_evidence",
                Cow::Borrowed(table),
            )]))
        };
        with(r#"{"revert":{},"blocks":{}}"#).unwrap();
        for table in [
            r#"{"revert":{},"blocks":{"key":{}}}"#,
            r#"{"revert":{"key":null},"blocks":{}}"#,
            r#"{"revert":{"key":{"value":{}}},"blocks":{}}"#,
            r#"{"blocks":{}}"#,
        ] {
            let text = with(table).unwrap_err().to_string();
            assert!(text.contains("consensus_evidence_refused=1757"), "{text}");
        }
        assert!(with("[]").is_err());
    }

    #[test]
    fn native_components_refuse_noncanonical_or_duplicate_source_values() {
        assert!(checked_json(br#"{"x":true}"#).is_ok());
        for malformed in [
            br#"{"x":true,"x":true}"#.as_slice(),
            br#"{ "x":true}"#,
            br#"{"x":tru}"#,
        ] {
            assert!(checked_json(malformed).is_err());
        }
    }
    #[test]
    fn native_components_pin_every_field_and_never_overwrite() {
        let root = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let path = root.path().join("output");
        let build = || {
            publish_components(
                &path,
                Components {
                    record_generation: [1; 32],
                    catalog: [2; 32],
                    height: 10000,
                    issue_account_details: false,
                    component_root: [3; 32],
                    fields: BTreeMap::new(),
                },
                Files::from([("field".into(), vec![5; 32])]),
            )
        };
        let expected = build().unwrap();
        assert!(build().is_err());
        assert_eq!(
            hash(&std::fs::read(path.join("components.norito")).unwrap()),
            expected
        );
    }
}
