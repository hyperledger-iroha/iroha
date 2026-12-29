//! Translate the account-bearing originals of one authenticated Taira World.
//!
//! Only the isolated importer admits a retired controller. Resolve protocol
//! subjects first, then use one injective map for both images of every store.
//! Refusals are numeric because even a parser diagnostic can contain an ID.

use super::{PublicKey, TAIRA_DISCRIMINANT, currency_rekey};
use iroha_adoption_import::{
    AdoptionRekey, DerivedRow, PredecessorDerivation, decode_retired_literal, retired_controller,
};
use iroha_data_model::{
    Identifiable,
    account::{
        AccountClass, AccountController, AccountDetails, AccountId, ProtocolDomain,
        address::ChainDiscriminantGuard,
        protocol_domains as domains,
        recovery::{AccountRecoveryPolicy, AccountRecoveryRequest},
        rekey::{AccountAlias, AccountRekeyRecord},
    },
    asset::{AssetDefinition, AssetId},
    sccp::{
        escrow::SCCP_XOR_ASSET_ID_TEXT,
        registry::{SCCP_SOURCE_CHAINS_V1, route_id_for},
    },
    smart_contract::{ContractAddress, ContractLifecycleControlV1},
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use iroha_primitives::numeric::Quantity;
use norito::json::{self, JsonDeserialize, JsonSerialize, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

type Checked<T> = Result<T, u32>;
type Mapping = BTreeMap<String, AccountId>;
const FIELDS: [&str; 9] = [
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

fn obj(v: &Value) -> Checked<&Map> {
    if let Value::Object(m) = v {
        Ok(m)
    } else {
        Err(100)
    }
}
fn obj_mut(v: &mut Value) -> Checked<&mut Map> {
    if let Value::Object(m) = v {
        Ok(m)
    } else {
        Err(100)
    }
}
fn get<'a>(v: &'a Value, name: &str) -> Checked<&'a Value> {
    obj(v)?.get(name).ok_or(101)
}
fn at<'a>(v: &'a mut Value, name: &str) -> Checked<&'a mut Value> {
    obj_mut(v)?.get_mut(name).ok_or(101)
}
fn text(v: &Value) -> Checked<&str> {
    if let Value::String(s) = v {
        Ok(s)
    } else {
        Err(102)
    }
}
fn parse<T: JsonDeserialize>(v: &Value, code: u32) -> Checked<T> {
    json::from_value(v.clone()).map_err(|_| code)
}
fn encode<T: JsonSerialize>(v: &T) -> Checked<Value> {
    json::to_value(v).map_err(|_| 103)
}
fn account<'a>(ids: &'a Mapping, v: &Value) -> Checked<&'a AccountId> {
    ids.get(text(v)?).ok_or(104)
}
fn replace(ids: &Mapping, v: &mut Value) -> Checked<()> {
    *v = encode(account(ids, v)?)?;
    Ok(())
}
fn raw(s: &str) -> Checked<Vec<u8>> {
    decode_retired_literal(s, TAIRA_DISCRIMINANT).map_err(|_| 105)
}

// Taira's original profile names and configuration keys are wire inputs to
// the retired non-signing derivation. Never use a literal as a grant.
fn candidate(domain: ProtocolDomain, fields: &[&[u8]]) -> DerivedRow {
    let fields: Vec<Vec<u8>> = fields.iter().map(|s| s.to_vec()).collect();
    DerivedRow {
        domain,
        predecessor: PredecessorDerivation::NonSigningKey(fields.clone()),
        fields,
        stored: None,
    }
}

fn protocol(rekey: &mut AdoptionRekey) -> Checked<()> {
    let mut add = |domain, fields: &[&[u8]]| {
        rekey
            .insert_derived(candidate(domain, fields))
            .map_err(|_| 106u32)
    };
    for profile in ["sora-nexus-v1", "sora-nexus-v1-qual", "iroha-dev-v1"] {
        add(domains::PROFILE_PROTOCOL_CUSTODY, &[profile.as_bytes()])?;
        for role in [
            "gov.citizenship_escrow_account",
            "gov.bond_escrow_account",
            "gov.slash_receiver_account",
            "gov.viral_incentive_pool_account",
            "gov.viral_escrow_account",
            "gov.sorafs_pin_fee_treasury_account",
            "network.soranet_vpn.operator_account_id",
        ] {
            add(
                domains::PROFILE_KEYLESS_ROLE,
                &[profile.as_bytes(), role.as_bytes()],
            )?;
        }
    }
    // The retired chain carried one XOR route per source chain and no other asset.
    for network in SCCP_SOURCE_CHAINS_V1 {
        let route = route_id_for(network).ok_or(107u32)?;
        add(
            domains::SCCP_ROUTE_ESCROW,
            &[
                &TAIRA_NETWORK_ID_V1,
                route.as_bytes(),
                SCCP_XOR_ASSET_ID_TEXT.as_bytes(),
            ],
        )?;
    }
    add(domains::NATIVE_AMX_CUSTODY, &[&TAIRA_NETWORK_ID_V1])?;
    Ok(())
}

// The deployment's two reserve accounts commit to the canonical *frame*
// of their operations authority, which changed representation at adoption.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::account::model::AccountId")]
struct EmbeddedAccount(AccountController);
impl norito::SerializePayload for EmbeddedAccount {
    fn serialize(&self, w: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        norito::SerializePayload::serialize(&self.0, w)
    }
}

fn reserve(rekey: &mut AdoptionRekey, originals: &BTreeSet<Vec<u8>>) -> Checked<()> {
    for operations in originals {
        if rekey.derived_entry(operations).is_some() {
            continue;
        }
        let old = retired_controller(operations).map_err(|_| 108u32)?;
        let selection = norito::encode_canonical(&EmbeddedAccount(old)).map_err(|_| 109u32)?;
        let mut found = 0;
        for domain in [
            domains::LOCALNET_STREAM_TOKEN_RESERVE_CUSTODY,
            domains::LOCALNET_STREAM_TOKEN_RESERVE_TREASURY,
        ] {
            let mut row = candidate(domain, &[&selection]);
            let retired = row.predecessor.retired_id(domain);
            if !originals.contains(&retired) {
                continue;
            }
            let id = AccountId::from_id_bytes(rekey.rekey(operations).map_err(|_| 110u32)?);
            row.fields = vec![norito::encode_canonical(&id).map_err(|_| 109u32)?];
            rekey.insert_derived(row).map_err(|_| 111u32)?;
            found += 1;
        }
        if found == 1 {
            return Err(112);
        }
    }
    Ok(())
}

// mv encodes a present predecessor as {"value": ...}, even when its
// inner type can itself encode null. Only the bare null denotes absence.
fn unwrapped<'a>(image: &str, row: &'a Value) -> Checked<&'a Value> {
    if image == "revert" && !matches!(row, Value::Null) {
        if obj(row)?.len() != 1 {
            return Err(173);
        }
        get(row, "value")
    } else {
        Ok(row)
    }
}
fn wrapped(row: Value) -> Value {
    Value::Object(Map::from([("value".to_owned(), row)]))
}

fn enumerate(world: &Value, escrow: &AccountId, authority: &PublicKey) -> Checked<(Mapping, Map)> {
    let mut rekey = currency_rekey(escrow, authority).map_err(|_| 113u32)?;
    protocol(&mut rekey)?;
    // Other custody owners have no records at this historical stop. Never
    // silently assign their retired protocol keys to ordinary signers.
    for name in [
        "asset_escrows",
        "vpn_leases",
        "bonds",
        "nft_custody_records",
        "game_sessions",
    ] {
        let table = get(world, name)?;
        for image in ["blocks", "revert"] {
            if !obj(get(table, image)?)?.is_empty() {
                return Err(114);
            }
        }
    }
    let params = get(world, "parameters")?;
    for image in ["blocks", "revert"] {
        let row = unwrapped(image, get(params, image)?)?;
        if !matches!(row, Value::Null)
            && let Some(custom) = obj(row)?.get("custom")
            && obj(custom)?.contains_key("iroha:fx_corridor_policies")
        {
            return Err(115);
        }
    }
    let mut originals = BTreeSet::new();
    for image in ["blocks", "revert"] {
        for key in obj(get(get(world, "accounts")?, image)?)?.keys() {
            originals.insert(raw(key)?);
        }
        for record in obj(get(get(world, "account_rekey_records")?, image)?)?.values() {
            let record = unwrapped(image, record)?;
            if matches!(record, Value::Null) {
                continue;
            }
            for key in parse::<Vec<String>>(get(record, "previous_account_ids")?, 116)? {
                originals.insert(raw(&key)?);
            }
        }
        for (key, row) in obj(get(get(world, "contract_subject_bindings")?, image)?)? {
            let row = unwrapped(image, row)?;
            if matches!(row, Value::Null) {
                continue;
            }
            let address = key.parse::<ContractAddress>().map_err(|_| 117u32)?;
            if address.as_str() != key {
                return Err(117);
            }
            let stored = raw(text(get(row, "subject")?)?)?;
            rekey
                .insert_derived(DerivedRow {
                    domain: domains::CONTRACT_SUBJECT,
                    predecessor: PredecessorDerivation::ContractSubject(address),
                    fields: vec![key.as_bytes().to_vec()],
                    stored: Some(stored),
                })
                .map_err(|_| 118u32)?;
        }
    }
    reserve(&mut rekey, &originals)?;
    let table = rekey
        .account_table(originals, TAIRA_DISCRIMINANT)
        .map_err(|_| 119u32)?;
    let mut ids = Mapping::new();
    let mut controllers = Map::new();
    for row in table.rows() {
        let id = AccountId::from_id_bytes(row.new_id);
        if row.derived.is_none() {
            let key = retired_controller(&row.retired).map_err(|_| 120u32)?;
            if !id.is_bound_to(&key)
                || controllers
                    .insert(row.new_i105.clone(), encode(&key)?)
                    .is_some()
            {
                return Err(121);
            }
        } else if id.class() != AccountClass::Protocol {
            return Err(122);
        }
        if ids.insert(row.retired_i105.clone(), id).is_some() {
            return Err(123);
        }
    }
    if !ids.values().any(|id| id == escrow) {
        return Err(124);
    }
    Ok((ids, controllers))
}

// Verify the redundant signatory fields before removing them. The retained
// chain stores only the prior single keys, omitting multisig steps.
fn rekey_record(ids: &Mapping, key: &str, v: &mut Value) -> Checked<()> {
    let mut expected = Vec::new();
    let Value::Array(history) = at(v, "previous_account_ids")? else {
        return Err(128);
    };
    for prior in history {
        if let Some(signer) = retired_controller(&raw(text(prior)?)?)
            .map_err(|_| 129u32)?
            .single_signatory()
        {
            expected.push(signer.clone());
        }
        replace(ids, prior)?;
    }
    let current =
        retired_controller(&raw(text(get(v, "active_account_id")?)?)?).map_err(|_| 129u32)?;
    let map = obj_mut(v)?;
    if map.remove("active_signatory") != Some(encode(&current.single_signatory().cloned())?)
        || map.remove("previous_signatories") != Some(encode(&expected)?)
    {
        return Err(130);
    }
    replace(ids, at(v, "active_account_id")?)?;
    let row: AccountRekeyRecord = parse(v, 131)?;
    if row.label != alias(key)?
        || row.previous_account_ids.len() != row.transition_provenance.len()
        || &encode(&row)? != v
    {
        return Err(132);
    }
    Ok(())
}

fn alias(key: &str) -> Checked<AccountAlias> {
    json::from_str(key).map_err(|_| 133)
}

fn recovery(ids: &Mapping, key: &str, v: &mut Value, policy: bool) -> Checked<()> {
    if policy {
        let Value::Array(guardians) = at(v, "guardians")? else {
            return Err(134);
        };
        if guardians.len() > u16::MAX as usize {
            return Err(134);
        }
        for guardian in guardians {
            replace(ids, at(guardian, "account")?)?;
        }
        let p: AccountRecoveryPolicy = parse(v, 135)?;
        let checked =
            AccountRecoveryPolicy::new(p.guardians, p.quorum, p.timelock_ms).map_err(|_| 136u32)?;
        if &encode(&checked)? != v {
            return Err(137);
        }
    } else {
        for name in ["active_account_id_at_proposal", "proposed_by"] {
            replace(ids, at(v, name)?)?;
        }
        for name in ["approvals", "cancellation_approvals"] {
            let Value::Array(owners) = at(v, name)? else {
                return Err(138);
            };
            let mut set = BTreeSet::new();
            for id in owners.iter() {
                if !set.insert(account(ids, id)?.clone()) {
                    return Err(139);
                }
            }
            *at(v, name)? = encode(&set)?;
        }
        let req: AccountRecoveryRequest = parse(v, 140)?;
        if req.alias != alias(key)?
            || !req.approvals.is_disjoint(&req.cancellation_approvals)
            || &encode(&req)? != v
        {
            return Err(141);
        }
    }
    Ok(())
}

fn contract(ids: &Mapping, key: &str, v: &mut Value) -> Checked<()> {
    let address = key.parse::<ContractAddress>().map_err(|_| 117u32)?;
    if obj(v)?.len() != 2 || account(ids, get(v, "subject")?)? != &address.subject_id() {
        return Err(142);
    }
    replace(ids, at(v, "subject")?)?;
    let lifecycle = at(v, "lifecycle")?;
    let origin = at(at(lifecycle, "origin")?, "value")?;
    let role = if obj(origin)?.contains_key("deployer") {
        "deployer"
    } else {
        "proposer"
    };
    replace(ids, at(origin, role)?)?;
    for name in ["owner", "pending_owner"] {
        let owner = at(lifecycle, name)?;
        if !matches!(owner, Value::Null)
            && let Some(old) = obj_mut(owner)?.get_mut("value")
            && !matches!(old, Value::Null)
        {
            replace(ids, old)?;
        }
    }
    let controls: ContractLifecycleControlV1 = parse(lifecycle, 143)?;
    controls.validate().map_err(|_| 144u32)?;
    if &encode(&controls)? != lifecycle {
        return Err(145);
    }
    Ok(())
}

// Only the ownership segment changes. Parsing the new literal also checks
// the exact definition and disallows alternate scope spellings.
fn bucket(ids: &Mapping, old: &str) -> Checked<String> {
    let (definition, tail) = old.split_once('#').ok_or(146u32)?;
    let account = tail.split('#').next().ok_or(146u32)?;
    let mapped = ids.get(account).ok_or(147u32)?;
    let key = format!("{definition}#{mapped}{}", &tail[account.len()..]);
    let parsed = key.parse::<AssetId>().map_err(|_| 148u32)?;
    if parsed.account() != mapped || parsed.canonical_literal() != key {
        return Err(149);
    }
    Ok(key)
}

fn translate(ids: &Mapping, name: &str, table: &Value) -> Checked<Value> {
    if obj(table)?.len() != 2 {
        return Err(150);
    }
    let mut replacement = Map::new();
    for image in ["blocks", "revert"] {
        let mut out = Map::new();
        let mut labels = BTreeSet::new();
        for (key, value) in obj(get(table, image)?)? {
            let new_key = match name {
                "accounts" => ids.get(key).ok_or(151u32)?.to_string(),
                "assets" | "asset_metadata" => bucket(ids, key)?,
                "account_aliases"
                | "account_rekey_records"
                | "account_recovery_policies"
                | "account_recovery_requests" => {
                    if !labels.insert(alias(key)?) {
                        return Err(152);
                    }
                    key.clone()
                }
                _ => key.clone(),
            };
            let mut row = unwrapped(image, value)?.clone();
            if matches!(row, Value::Null) {
                if image != "revert" || !matches!(value, Value::Null) {
                    return Err(153);
                }
            } else {
                match name {
                    "accounts" => {
                        let details: AccountDetails = parse(&row, 154)?;
                        if encode(&details)? != row {
                            return Err(155);
                        }
                    }
                    "account_aliases" => replace(ids, &mut row)?,
                    "account_rekey_records" => rekey_record(ids, key, &mut row)?,
                    "account_recovery_policies" | "account_recovery_requests" => {
                        recovery(ids, key, &mut row, name == "account_recovery_policies")?
                    }
                    "contract_subject_bindings" => contract(ids, key, &mut row)?,
                    "asset_definitions" => {
                        replace(ids, at(&mut row, "owned_by")?)?;
                        let definition: AssetDefinition = parse(&row, 156)?;
                        if definition.id().to_string() != *key || encode(&definition)? != row {
                            return Err(157);
                        }
                    }
                    "assets" => {
                        let _: Quantity = parse(&row, 158)?;
                    }
                    "asset_metadata" => {}
                    _ => return Err(159),
                }
            }
            if image == "revert" && !matches!(value, Value::Null) {
                row = wrapped(row);
            }
            if out.insert(new_key, row).is_some() {
                return Err(160);
            }
        }
        replacement.insert(image.to_owned(), Value::Object(out));
    }
    Ok(Value::Object(replacement))
}

fn view<'a>(tables: &'a Map, name: &str, before: bool) -> Checked<BTreeMap<&'a str, &'a Value>> {
    let table = tables.get(name).ok_or(161u32)?;
    let mut result: BTreeMap<_, _> = obj(get(table, "blocks")?)?
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect();
    if before {
        for (key, row) in obj(get(table, "revert")?)? {
            if matches!(row, Value::Null) {
                result.remove(key.as_str());
            } else {
                result.insert(key.as_str(), unwrapped("revert", row)?);
            }
        }
    }
    Ok(result)
}

fn validate(tables: &Map, before: bool) -> Checked<BTreeSet<String>> {
    let accounts = view(tables, "accounts", before)?;
    let controls = view(tables, "account_rekey_records", before)?;
    let mut known: BTreeSet<String> = accounts.keys().map(|s| s.to_string()).collect();
    let mut aliases = BTreeMap::new();
    for (key, v) in view(tables, "account_aliases", before)? {
        let id = text(v)?;
        let record = controls.get(key).ok_or(162u32)?;
        if !accounts.contains_key(id)
            || get(record, "active_account_id")? != v
            || aliases.insert(alias(key)?, id).is_some()
        {
            return Err(163);
        }
    }
    for record in controls.values() {
        if !accounts.contains_key(text(get(record, "active_account_id")?)?) {
            return Err(164);
        }
        known.extend(parse::<Vec<String>>(
            get(record, "previous_account_ids")?,
            165,
        )?);
    }
    for (owner, v) in &accounts {
        let label = get(v, "label")?;
        if !matches!(label, Value::Null)
            && aliases.get(&parse::<AccountAlias>(label, 166)?) != Some(owner)
        {
            return Err(167);
        }
    }
    for contract in view(tables, "contract_subject_bindings", before)?.values() {
        if !accounts.contains_key(text(get(contract, "subject")?)?) {
            return Err(168);
        }
    }
    let defs = view(tables, "asset_definitions", before)?;
    for row in defs.values() {
        if !accounts.contains_key(text(get(row, "owned_by")?)?) {
            return Err(169);
        }
    }
    for key in view(tables, "assets", before)?.keys() {
        let mut parts = key.split('#');
        if !defs.contains_key(parts.next().ok_or(170u32)?)
            || !accounts.contains_key(parts.next().ok_or(170u32)?)
        {
            return Err(170);
        }
    }
    Ok(known)
}

/// Rebuild all authoritatively stored bindings before replacing any field.
/// The caller authenticates the input snapshot and independently checks the
/// escrow against the stake inventory. The returned map also includes former
/// identities with retained rekey history. No signing key is ever enrolled.
pub(super) fn convert(
    world: &mut Value,
    escrow: &AccountId,
    authority: &PublicKey,
) -> Checked<Mapping> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    if obj(world)?.contains_key("account_controllers") {
        return Err(171);
    }
    let (ids, mut controllers) = enumerate(world, escrow, authority)?;
    let mut tables = Map::new();
    for name in FIELDS {
        tables.insert(name.to_owned(), translate(&ids, name, get(world, name)?)?);
    }
    let active = validate(&tables, false)?;
    let previous = validate(&tables, true)?;
    if !active.contains(&escrow.to_string()) || !previous.contains(&escrow.to_string()) {
        return Err(172);
    }
    let mut undo = Map::new();
    for key in active.symmetric_difference(&previous) {
        if let Some(controller) = controllers.get(key) {
            if active.contains(key) {
                undo.insert(key.clone(), Value::Null);
            } else {
                undo.insert(key.clone(), wrapped(controller.clone()));
            }
        }
    }
    controllers.retain(|k, _| active.contains(k));
    tables.insert(
        "account_controllers".to_owned(),
        Value::Object(Map::from([
            ("blocks".to_owned(), Value::Object(controllers)),
            ("revert".to_owned(), Value::Object(undo)),
        ])),
    );
    obj_mut(world)?.extend(tables);
    Ok(ids)
}

#[cfg(test)]
#[path = "identities/tests.rs"]
mod tests;
