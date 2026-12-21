//! Re-key typed ownership, direct permissions and sponsor ledgers. Each key
//! is decoded and sorted by its native type. Only schema-owned references are
//! rewritten. In particular no metadata, digest or signed order is searched
//! and replaced. All errors are safe for the isolated operator's report.

use super::TAIRA_DISCRIMINANT;
use iroha_adoption_import::{decode_retired_literal, rekey_controller_id};
use iroha_core::state::{CitizenshipRecord, GovernanceProposalRecord};
use iroha_data_model::{
    Domain, Identifiable, Role, RoleId,
    account::{AccountId, address::ChainDiscriminantGuard},
    asset::AssetId,
    nexus::{
        FeeSponsorBudgetCounter, FeeSponsorBudgetCounterKey, FeeSponsorEnrollment,
        FeeSponsorEnrollmentKey, FeeSponsorProgram, FeeSponsorProgramId, FeeSponsorProgramRevision,
        FeeSponsorProgramRevisionKey, FeeSponsorVault, FeeSponsorVaultKey,
    },
    permission::Permissions,
    role::RoleIdWithOwner,
    sorafs::{
        capacity::ProviderId,
        pin_registry::{
            ManifestDigest, PinManifestRecord, ProviderIngestCompletionAuthorityV1,
            ReplicationOrderId, ReplicationOrderRecord,
        },
    },
};
use iroha_model_base::domain::DomainId;
use norito::json::{self, JsonDeserialize, JsonKeyCodec, JsonSerialize, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

type Checked<T> = Result<T, u32>;
type Addresses = BTreeMap<String, String>;
const MAX_BYTES: usize = 64 << 20;

/// These stores have a known predecessor layout at the authenticated stop.
pub(super) const FIELDS: &[&str] = &[
    "domains",
    "roles",
    "account_roles",
    "account_permissions",
    "citizens",
    "governance_proposals",
    "fee_sponsor_programs",
    "fee_sponsor_program_revisions",
    "fee_sponsor_enrollments",
    "fee_sponsor_vaults",
    "fee_sponsor_budget_counters",
    "provider_owners",
    "provider_ingest_completion_authorities",
    "pin_manifests",
    "replication_orders",
];

fn get<'a>(v: &'a Value, name: &str) -> Checked<&'a Value> {
    v.as_object().and_then(|m| m.get(name)).ok_or(500)
}
fn field<'a>(v: &'a mut Value, name: &str) -> Checked<&'a mut Value> {
    let Value::Object(m) = v else {
        return Err(501);
    };
    m.get_mut(name).ok_or(502)
}
fn list(v: &mut Value) -> Checked<&mut [Value]> {
    if let Value::Array(a) = v {
        Ok(a)
    } else {
        Err(503)
    }
}
fn string(v: &Value) -> Checked<&str> {
    v.as_str().ok_or(504)
}
fn owner<'a>(ids: &'a Addresses, old: &str) -> Checked<&'a str> {
    ids.get(old).map(String::as_str).ok_or(505)
}
fn replace(ids: &Addresses, v: &mut Value) -> Checked<()> {
    *v = Value::String(owner(ids, string(v)?)?.to_owned());
    Ok(())
}
pub(super) fn typed<T: JsonDeserialize + JsonSerialize>(v: Value) -> Checked<T> {
    let result: T = json::from_value(v.clone()).map_err(|_| 506u32)?;
    if json::to_value(&result).map_err(|_| 507u32)? != v {
        return Err(508);
    }
    Ok(result)
}
pub(super) fn key<K: JsonKeyCodec>(s: &str) -> Checked<K> {
    K::decode_json_key(s).map_err(|_| 509)
}
fn amount_id(ids: &Addresses, v: &mut Value) -> Checked<()> {
    let (def, rest) = string(v)?.split_once('#').ok_or(510u32)?;
    let account = rest.split('#').next().ok_or(510u32)?;
    let new = format!("{def}#{}{}", owner(ids, account)?, &rest[account.len()..]);
    if new
        .parse::<AssetId>()
        .map_err(|_| 511u32)?
        .canonical_literal()
        != new
    {
        return Err(512);
    }
    *v = Value::String(new);
    Ok(())
}

// A payload is an application's JSON, so interpret only the predecessor's
// exact permission names and their declared AccountId / AssetId fields.
fn grants(ids: &Addresses, rows: &mut Value) -> Checked<()> {
    let rows = list(rows)?;
    for grant in rows.iter_mut() {
        let name = string(get(grant, "name")?)?.to_owned();
        let payload = field(grant, "payload")?;
        match name.as_str() {
            "CanUnregisterAccount"
            | "CanModifyAccountMetadata"
            | "CanReplaceAccountController"
            | "CanReadAccountData"
            | "CanMintAssetToAccount"
            | "CanSetAssetTransferAvailability"
            | "CanSetAssetHoldingLimit" => replace(ids, field(payload, "account")?)?,
            "CanRegisterGlobalDataTrigger" | "CanRegisterTrigger" => {
                replace(ids, field(payload, "authority")?)?
            }
            "CanReadStateScope" => {
                let scope = field(payload, "scope")?;
                if string(get(scope, "kind")?)? == "MultisigRecords" {
                    replace(ids, field(scope, "value")?)?;
                }
            }
            "CanManageFeeSponsorProgram" => replace(ids, field(payload, "sponsor")?)?,
            "CanEnrollFeeSponsorProgram" => {
                replace(ids, field(field(payload, "program_id")?, "sponsor")?)?
            }
            "CanBurnAsset" | "CanTransferAsset" | "CanModifyAssetMetadata" => {
                amount_id(ids, field(payload, "asset")?)?
            }
            "CanExecuteSettlement" => amount_id(ids, field(payload, "debited_asset")?)?,
            _ => {}
        }
    }
    // The canonical order changes when the committed account text changes.
    let set: Permissions = json::from_value(Value::Array(rows.to_vec())).map_err(|_| 513u32)?;
    if set.len() != rows.len() {
        return Err(514);
    }
    let Value::Array(sorted) = json::to_value(&set).map_err(|_| 515u32)? else {
        return Err(515);
    };
    rows.clone_from_slice(&sorted);
    Ok(())
}

fn sponsor(ids: &Addresses, v: &mut Value) -> Checked<()> {
    replace(ids, field(field(v, "program_id")?, "sponsor")?)
}

// EnrollFeeSponsorBeneficiary can fund an identity's first registration.
// An enrollment therefore binds a beneficiary even if the account does not
// exist yet. Only this eligibility reference can use an unregistered
// controller. Never add it to the account, authority or controller census.
fn beneficiary(ids: &Addresses, v: &mut Value) -> Checked<()> {
    let old = string(v)?;
    if ids.contains_key(old) {
        // Registered protocol subjects must retain their derived identity.
        return replace(ids, v);
    }
    let bytes = decode_retired_literal(old, TAIRA_DISCRIMINANT).map_err(|_| 543u32)?;
    let id = AccountId::from_id_bytes(rekey_controller_id(&bytes).map_err(|_| 544u32)?);
    *v = Value::String(id.to_string());
    Ok(())
}

fn compound(ids: &Addresses, table: &str, v: &mut Value) -> Checked<()> {
    sponsor(ids, v)?;
    if table == "fee_sponsor_enrollments" {
        beneficiary(ids, field(v, "beneficiary")?)?;
    } else if table == "fee_sponsor_budget_counters" {
        let window = field(v, "window")?;
        if string(get(window, "kind")?)? == "beneficiary_epoch" {
            replace(ids, field(field(window, "value")?, "beneficiary")?)?;
        }
    }
    Ok(())
}

fn sponsor_key<T: JsonDeserialize + JsonSerialize>(
    ids: &Addresses,
    name: &str,
    source: &str,
) -> Checked<T> {
    let mut fields: Value = json::from_str(source).map_err(|_| 516u32)?;
    compound(ids, name, &mut fields)?;
    typed(fields)
}

fn sponsor_row<K: JsonSerialize, V: JsonDeserialize + JsonSerialize>(
    ids: &Addresses,
    name: &str,
    k: &K,
    mut row: Value,
) -> Checked<V> {
    let inner = field(&mut row, "key")?;
    compound(ids, name, inner)?;
    if &json::to_value(k).map_err(|_| 517u32)? != inner {
        return Err(518);
    }
    typed(row)
}

fn revision(
    ids: &Addresses,
    key: &FeeSponsorProgramRevisionKey,
    mut row: Value,
) -> Checked<FeeSponsorProgramRevision> {
    sponsor(ids, &mut row)?;
    for rule in list(field(&mut row, "rules")?)? {
        for selector in list(field(rule, "selectors")?)? {
            if string(get(selector, "kind")?)? == "multisig" {
                let accounts = field(field(selector, "value")?, "account_ids")?;
                let mut sorted = BTreeSet::new();
                for account in list(accounts)? {
                    replace(ids, account)?;
                    if !sorted.insert(typed::<AccountId>(account.clone())?) {
                        return Err(519);
                    }
                }
                *accounts = json::to_value(&sorted).map_err(|_| 520u32)?;
            }
        }
    }
    let r: FeeSponsorProgramRevision = typed(row)?;
    if key.program_id != r.program_id || key.revision != r.revision {
        return Err(521);
    }
    r.validate().map_err(|_| 522u32)?;
    Ok(r)
}

fn completion(ids: &Addresses, row: &mut Value) -> Checked<()> {
    replace(ids, field(row, "provider_owner")?)?;
    replace(ids, field(row, "completion_signer")?)
}

fn append(out: &mut String, text: &str) -> Checked<()> {
    if out
        .len()
        .checked_add(text.len())
        .is_none_or(|n| n > MAX_BYTES)
    {
        return Err(523);
    }
    out.push_str(text);
    Ok(())
}

pub(super) fn storage<K, V>(
    root: &Map,
    mut key: impl FnMut(&str) -> Checked<K>,
    mut value: impl FnMut(&K, Value) -> Checked<V>,
) -> Checked<String>
where
    K: JsonKeyCodec + Ord,
    V: JsonSerialize,
{
    let mut out = String::new();
    for (image, header) in [("revert", "{\"revert\":{"), ("blocks", ",\"blocks\":{")] {
        append(&mut out, header)?;
        let original = root.get(image).and_then(Value::as_object).ok_or(524u32)?;
        let mut rows = BTreeMap::new();
        for (old, raw) in original {
            let key = key(old)?;
            let present = match (image, raw) {
                ("revert", Value::Null) => None,
                ("revert", Value::Object(envelope)) if envelope.len() == 1 => {
                    Some(envelope.get("value").ok_or(525u32)?)
                }
                ("revert", _) => return Err(525),
                _ => Some(raw),
            };
            let row = present.map(|v| value(&key, v.clone())).transpose()?;
            if rows.insert(key, row).is_some() {
                return Err(526);
            }
        }
        for (index, (key, row)) in rows.into_iter().enumerate() {
            if index > 0 {
                append(&mut out, ",")?;
            }
            let mut encoded = String::new();
            key.encode_json_key(&mut encoded);
            append(&mut out, &encoded)?;
            append(&mut out, ":")?;
            if let Some(row) = row {
                if image == "revert" {
                    append(&mut out, "{\"value\":")?;
                }
                append(
                    &mut out,
                    &json::to_json_bounded(&row, MAX_BYTES).map_err(|_| 527u32)?,
                )?;
                if image == "revert" {
                    append(&mut out, "}")?;
                }
            } else {
                append(&mut out, "null")?;
            }
        }
        append(&mut out, "}")?;
    }
    append(&mut out, "}")?;
    Ok(out)
}

/// Rebuild one source map in the new key order, preserving undo wrappers.
pub(super) fn convert(name: &str, raw: &str, ids: &Addresses) -> Checked<String> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    if raw.len() > MAX_BYTES {
        return Err(528);
    }
    let Value::Object(root) = json::from_str(raw).map_err(|_| 529u32)? else {
        return Err(530);
    };
    if root.len() != 2 {
        return Err(530);
    }
    let address = |s: &str| key::<AccountId>(owner(ids, s)?);
    match name {
        "account_roles" => storage(
            &root,
            |s| {
                let (account, role) = s.split_once('|').ok_or(531u32)?;
                key::<RoleIdWithOwner>(&format!("{}|{role}", owner(ids, account)?))
            },
            |_, v| {
                if matches!(v, Value::Null) {
                    Ok(())
                } else {
                    Err(532)
                }
            },
        ),
        "roles" => storage(&root, key::<RoleId>, |k, mut v| {
            grants(ids, field(&mut v, "permissions")?)?;
            let role: Role = typed(v)?;
            if role.id() != k {
                return Err(533);
            }
            Ok(role)
        }),
        "account_permissions" => storage(&root, address, |_, mut v| {
            grants(ids, &mut v)?;
            typed::<Permissions>(v)
        }),
        "domains" => storage(&root, key::<DomainId>, |k, mut v| {
            replace(ids, field(&mut v, "owned_by")?)?;
            let domain: Domain = typed(v)?;
            if domain.id() != k {
                return Err(534);
            }
            Ok(domain)
        }),
        "citizens" => storage(&root, address, |k, mut v| {
            replace(ids, field(&mut v, "owner")?)?;
            let record: CitizenshipRecord = typed(v)?;
            if &record.owner != k {
                return Err(535);
            }
            Ok(record)
        }),
        "governance_proposals" => storage(&root, key::<[u8; 32]>, |k, mut v| {
            // The historical content ID commits to the complete proposal kind.
            // Rebind only the surrounding ledger reference. Never substitute
            // an address inside an authorized payload or reassign its key.
            replace(ids, field(&mut v, "proposer")?)?;
            let record: GovernanceProposalRecord = typed(v)?;
            if record.kind.checked_fingerprint_v1().map_err(|_| 541u32)? != *k
                || record
                    .kind
                    .proposal_operator_v1()
                    .is_some_and(|operator| operator != &record.proposer)
            {
                return Err(542);
            }
            Ok(record)
        }),
        "fee_sponsor_programs" => storage(
            &root,
            |s| {
                let (account, name) = s.split_once('/').ok_or(536u32)?;
                key::<FeeSponsorProgramId>(&format!("{}/{name}", owner(ids, account)?))
            },
            |k, mut v| {
                replace(ids, field(field(&mut v, "id")?, "sponsor")?)?;
                replace(ids, field(&mut v, "payout_account")?)?;
                let p: FeeSponsorProgram = typed(v)?;
                if &p.id != k {
                    return Err(537);
                }
                Ok(p)
            },
        ),
        "fee_sponsor_program_revisions" => storage(
            &root,
            |s| sponsor_key(ids, name, s),
            |k, v| revision(ids, k, v),
        ),
        "fee_sponsor_enrollments" => storage(
            &root,
            |s| sponsor_key::<FeeSponsorEnrollmentKey>(ids, name, s),
            |k, v| sponsor_row::<_, FeeSponsorEnrollment>(ids, name, k, v),
        ),
        "fee_sponsor_vaults" => storage(
            &root,
            |s| sponsor_key::<FeeSponsorVaultKey>(ids, name, s),
            |k, v| sponsor_row::<_, FeeSponsorVault>(ids, name, k, v),
        ),
        "fee_sponsor_budget_counters" => storage(
            &root,
            |s| sponsor_key::<FeeSponsorBudgetCounterKey>(ids, name, s),
            |k, v| sponsor_row::<_, FeeSponsorBudgetCounter>(ids, name, k, v),
        ),
        "provider_owners" => storage(&root, key::<ProviderId>, |_, v| address(string(&v)?)),
        "provider_ingest_completion_authorities" => {
            storage(&root, key::<ProviderId>, |_, mut v| {
                completion(ids, &mut v)?;
                typed::<ProviderIngestCompletionAuthorityV1>(v)
            })
        }
        "pin_manifests" => storage(&root, key::<ManifestDigest>, |k, mut v| {
            replace(ids, field(&mut v, "submitted_by")?)?;
            if let Value::Object(m) = &mut v
                && let Some(payment) = m.get_mut("pin_fee_payment")
            {
                replace(ids, field(payment, "paid_by")?)?;
                replace(ids, field(payment, "treasury_account_id")?)?;
            }
            let manifest: PinManifestRecord = typed(v)?;
            if &manifest.digest != k {
                return Err(538);
            }
            Ok(manifest)
        }),
        "replication_orders" => storage(&root, key::<ReplicationOrderId>, |k, mut v| {
            replace(ids, field(&mut v, "issued_by")?)?;
            for item in list(field(&mut v, "provider_completions")?)? {
                replace(ids, field(item, "completed_by")?)?;
                completion(ids, field(item, "completion_authority")?)?;
            }
            let order: ReplicationOrderRecord = typed(v)?;
            if &order.order_id != k {
                return Err(539);
            }
            Ok(order)
        }),
        _ => Err(540),
    }
}

#[cfg(test)]
#[path = "owners/tests.rs"]
mod tests;
