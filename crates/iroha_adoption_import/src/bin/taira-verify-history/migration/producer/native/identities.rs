//! Translate the account-bearing originals of one authenticated Taira World.
//!
//! Only the isolated importer admits a retired controller. Resolve protocol
//! subjects first, then use one injective map for both images of every store.
//! Refusals are numeric because even a parser diagnostic can contain an ID.

use super::{TAIRA_DISCRIMINANT, currency_rekey, open_rows::usage_policy};
use iroha_adoption_import::{
    AdoptionRekey, DerivedRow, PredecessorDerivation, decode_retired_literal, retired_controller,
};
use iroha_crypto::Hash;
use iroha_data_model::{
    Identifiable,
    account::{
        AccountClass, AccountController, AccountDetails, AccountId, ProtocolDomain,
        address::ChainDiscriminantGuard,
        protocol_domains as domains,
        recovery::{AccountRecoveryPolicy, AccountRecoveryRequest},
        rekey::{AccountAlias, AccountRekeyRecord},
    },
    asset::{AssetDefinition, AssetDefinitionId, AssetId},
    bridge::SccpNetworkV1,
    nft::NftId,
    nft_market::NftCustodyPurposeV1,
    sccp::{escrow::SCCP_XOR_ASSET_ID_TEXT, registry::route_id_for},
    smart_contract::{ContractAddress, ContractLifecycleControlV1},
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use iroha_primitives::numeric::Quantity;
use norito::json::{self, JsonDeserialize, JsonKeyCodec, JsonSerialize, Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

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
/// The new ID of an account that a row only names, as `owners::named` gives it. The account may
/// not exist: the old release takes any account as a guardian, and a guardian can remove itself.
fn rename(ids: &Mapping, v: &mut Value) -> Checked<()> {
    let old = text(v)?;
    let id = match ids.get(old) {
        Some(id) => id.clone(),
        None => unlisted(old)?,
    };
    *v = encode(&id)?;
    Ok(())
}
/// The new ID of an old address that no row of the State explains.
///
/// The accounts, contracts and custody rows of the State are in the map that [`convert`] returns.
/// Look there first. The protocol accounts of the network's own profiles and bridge routes can be
/// named before anybody registers them, so they are compared here: such an address keeps its kind
/// and never becomes an ordinary account. Every other address follows the published rule. A
/// custody key looks like any other key, so nothing can tell that it is one without its row.
pub(super) fn unlisted(old: &str) -> Checked<AccountId> {
    static CONSTANTS: OnceLock<AdoptionRekey> = OnceLock::new();
    let constants = if let Some(known) = CONSTANTS.get() {
        known
    } else {
        let mut known = AdoptionRekey::new();
        protocol(&mut known)?;
        CONSTANTS.get_or_init(|| known)
    };
    let id = constants.rekey(&raw(old)?).map_err(|_| 173u32)?;
    Ok(AccountId::from_id_bytes(id))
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
    // The retired chain carried one XOR route for each of these chains and no other asset.
    for network in [
        SccpNetworkV1::EthereumMainnet,
        SccpNetworkV1::BscMainnet,
        SccpNetworkV1::TonMainnet,
        SccpNetworkV1::TonTestnet,
    ] {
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

/// Enter the two reserve accounts of an operator, each if the ledger has it.
///
/// The original release lets anybody register such an address, so one can be there without the
/// other. Its ID follows from the operator and its kind alone, and nobody can sign for it.
fn reserve(rekey: &mut AdoptionRekey, originals: &BTreeSet<Vec<u8>>) -> Checked<()> {
    for operations in originals {
        if rekey.derived_entry(operations).is_some() {
            continue;
        }
        let old = retired_controller(operations).map_err(|_| 108u32)?;
        let selection = norito::encode_canonical(&EmbeddedAccount(old)).map_err(|_| 109u32)?;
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
        }
    }
    Ok(())
}

// mv encodes a present predecessor as {"value": ...}, even when its
// inner type can itself encode null. Only the bare null denotes absence.
fn unwrapped<'a>(image: &str, row: &'a Value) -> Checked<&'a Value> {
    if image == "revert" && !matches!(row, Value::Null) {
        if obj(row)?.len() != 1 {
            return Err(178);
        }
        get(row, "value")
    } else {
        Ok(row)
    }
}
fn wrapped(row: Value) -> Value {
    Value::Object(Map::from([("value".to_owned(), row)]))
}

type CustodyFields = fn(&str, &Value) -> Checked<Vec<Vec<u8>>>;

fn network(row: &Value) -> Checked<Vec<u8>> {
    let network = parse::<iroha_data_model::NetworkId>(get(row, "network_id")?, 176)?;
    if network.as_bytes() != &TAIRA_NETWORK_ID_V1 {
        return Err(177);
    }
    Ok(TAIRA_NETWORK_ID_V1.to_vec())
}
fn definition(row: &Value) -> Checked<Vec<u8>> {
    let id = parse::<AssetDefinitionId>(get(row, "asset_definition")?, 176)?;
    Ok(id.to_string().into_bytes())
}
fn hash_key(key: &str) -> Checked<Vec<u8>> {
    let hash = Hash::decode_json_key(key).map_err(|_| 176u32)?;
    Ok(<[u8; Hash::LENGTH]>::from(hash).to_vec())
}
fn escrow_fields(key: &str, row: &Value) -> Checked<Vec<Vec<u8>>> {
    Ok(vec![
        TAIRA_NETWORK_ID_V1.to_vec(),
        hash_key(key)?,
        definition(row)?,
    ])
}
fn lease_fields(key: &str, row: &Value) -> Checked<Vec<Vec<u8>>> {
    let lease = <[u8; 32]>::decode_json_key(key).map_err(|_| 176u32)?;
    Ok(vec![
        TAIRA_NETWORK_ID_V1.to_vec(),
        lease.to_vec(),
        definition(row)?,
    ])
}
fn vault_fields(key: &str, _: &Value) -> Checked<Vec<Vec<u8>>> {
    let bond = AssetDefinitionId::decode_json_key(key).map_err(|_| 176u32)?;
    Ok(vec![bond.aid_bytes().to_vec()])
}
fn game_fields(key: &str, row: &Value) -> Checked<Vec<Vec<u8>>> {
    Ok(vec![network(row)?, hash_key(key)?, definition(row)?])
}
fn nft_fields(key: &str, row: &Value) -> Checked<Vec<Vec<u8>>> {
    use norito::codec::Encode as _;
    if text(get(row, "custody")?)? != key {
        return Err(176);
    }
    let purpose = parse::<NftCustodyPurposeV1>(get(row, "purpose")?, 176)?;
    let nft = parse::<NftId>(get(row, "nft_id")?, 176)?;
    let reservation = parse::<Hash>(get(row, "reservation_id")?, 176)?;
    Ok(vec![
        network(row)?,
        <[u8; Hash::LENGTH]>::from(reservation).to_vec(),
        purpose.encode(),
        nft.encode(),
    ])
}

/// The tables whose rows own a custody account: the table, the member that stores the account,
/// its kind, and the fields of the rule. The rule and its fields are the same in both releases.
const CUSTODY: [(&str, &str, ProtocolDomain, CustodyFields); 5] = [
    (
        "asset_escrows",
        "custody",
        domains::ESCROW_CUSTODY,
        escrow_fields,
    ),
    (
        "vpn_leases",
        "custody_account_id",
        domains::VPN_LEASE_CUSTODY,
        lease_fields,
    ),
    ("bonds", "vault", domains::BOND_VAULT, vault_fields),
    (
        "nft_custody_records",
        "custody",
        domains::NFT_CUSTODY,
        nft_fields,
    ),
    (
        "game_sessions",
        "custody",
        domains::GAME_CUSTODY,
        game_fields,
    ),
];

/// Enter the custody account of every escrow, lock, lease, bond, game and held NFT, in both images.
///
/// Such an account holds the money of others and nobody can sign for it. Its new ID comes from
/// the rule of its kind. The row must store exactly the account that the old release made from
/// the same fields (114). So no row can give an ordinary key the ID of a custody account, or the
/// other way round. What becomes of the rows themselves is decided in `open_rows`.
fn custody(
    rekey: &mut AdoptionRekey,
    originals: &mut BTreeSet<Vec<u8>>,
    world: &Value,
) -> Checked<()> {
    for (name, member, domain, fields) in CUSTODY {
        let table = get(world, name)?;
        for image in ["blocks", "revert"] {
            for (key, row) in obj(get(table, image)?)? {
                let row = unwrapped(image, row)?;
                if matches!(row, Value::Null) {
                    continue;
                }
                let fields = fields(key, row)?;
                let retired = rekey
                    .insert_derived(DerivedRow {
                        domain,
                        predecessor: PredecessorDerivation::NonSigningKey(fields.clone()),
                        fields,
                        stored: Some(raw(text(get(row, member)?)?)?),
                    })
                    .map_err(|_| 114u32)?;
                originals.insert(retired);
            }
        }
    }
    Ok(())
}

/// `listed` holds old IDs that a file outside the ledger names. The conversion has none.
fn enumerate(
    world: &Value,
    escrow: &AccountId,
    listed: &BTreeSet<Vec<u8>>,
) -> Checked<(Mapping, Map)> {
    let mut rekey = currency_rekey(escrow).map_err(|_| 113u32)?;
    protocol(&mut rekey)?;
    let mut originals = listed.clone();
    custody(&mut rekey, &mut originals, world)?;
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
            rename(ids, at(guardian, "account")?)?;
        }
        let p: AccountRecoveryPolicy = parse(v, 135)?;
        let checked =
            AccountRecoveryPolicy::new(p.guardians, p.quorum, p.timelock_ms).map_err(|_| 136u32)?;
        if &encode(&checked)? != v {
            return Err(137);
        }
    } else {
        for name in ["active_account_id_at_proposal", "proposed_by"] {
            rename(ids, at(v, name)?)?;
        }
        for name in ["approvals", "cancellation_approvals"] {
            let Value::Array(owners) = at(v, name)? else {
                return Err(138);
            };
            let mut set = BTreeSet::new();
            for id in owners {
                rename(ids, id)?;
                if !set.insert(parse::<AccountId>(id, 139)?) {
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
    // Only the record of who published it. The owners below are accounts.
    rename(ids, at(origin, role)?)?;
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
                        // A policy can name an account that does not exist, like a guardian.
                        usage_policy(&mut row, |old| {
                            let id = ids.get(old).cloned();
                            id.or_else(|| unlisted(old).ok()).map(|id| id.to_string())
                        })?;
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

/// The accounts of the State and those of a list of old addresses, in one map.
///
/// A seat's file can name an account that the State does not know. It goes through the same map,
/// so that a protocol account keeps its class. Refuses if a listed address is not in its
/// canonical old text, or if the list would give an account of the State another ID.
pub(super) fn with_listed(world: &Value, escrow: &AccountId, listed: &[&str]) -> Checked<Mapping> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let ids = listed.iter().map(|old| raw(old)).collect::<Checked<_>>()?;
    let (state, _) = enumerate(world, escrow, &BTreeSet::new())?;
    let (all, _) = enumerate(world, escrow, &ids)?;
    if !listed.iter().all(|old| all.contains_key(*old)) {
        return Err(174);
    }
    if !state.iter().all(|(old, id)| all.get(old) == Some(id)) {
        return Err(175);
    }
    Ok(all)
}

/// Rebuild all authoritatively stored bindings before replacing any field.
/// The caller authenticates the input snapshot and independently checks the
/// escrow against the stake inventory. The returned map also includes former
/// identities with retained rekey history. No signing key is ever enrolled.
pub(super) fn convert(world: &mut Value, escrow: &AccountId) -> Checked<Mapping> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    if obj(world)?.contains_key("account_controllers") {
        return Err(171);
    }
    let (ids, mut controllers) = enumerate(world, escrow, &BTreeSet::new())?;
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
