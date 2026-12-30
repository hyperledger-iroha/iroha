//! Re-key typed ownership, direct permissions and sponsor ledgers. Each key
//! is decoded and sorted by its native type. Only schema-owned references are
//! rewritten. In particular no metadata, digest or signed order is searched
//! and replaced. All errors are safe for the isolated operator's report.

use super::TAIRA_DISCRIMINANT;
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
/// Any account can add rows to some of these tables for the fee alone, so only the limit of the
/// complete State stands here.
const MAX_BYTES: usize = iroha_adoption_import::OLD_SNAPSHOT_LIMIT;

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

/// The new ID of an old account that a row only names. The account may not exist.
///
/// In the old release an account can remove itself, or get another ID through a change of its
/// signers, while such a row still names it. Some rows can name an account before anybody
/// registers it. In both releases the same controller gives the same ID, whether or not the
/// account exists. So the published rule gives the ID that the row must hold, and an ordinary
/// transaction of one account cannot stop the cut.
///
/// Such an ID never enters the accounts, the controllers or the permissions of an account. Use
/// [`replace`] where the old release keeps the account alive or moves the row, and where money
/// depends on it. An unknown ID there needs a decision, so it refuses the cut (505), and
/// [`missing`] names the row and the account.
fn named(ids: &Addresses, old: &str) -> Checked<String> {
    if let Some(id) = ids.get(old) {
        // Registered protocol subjects must retain their derived identity.
        return Ok(id.clone());
    }
    // An account of the network keeps its kind also if nobody registered it.
    let id = super::identities::unlisted(old).map_err(|_| 543u32)?;
    Ok(id.to_string())
}
fn rename(ids: &Addresses, v: &mut Value) -> Checked<()> {
    *v = Value::String(named(ids, string(v)?)?);
    Ok(())
}
fn typed<T: JsonDeserialize + JsonSerialize>(v: Value) -> Checked<T> {
    let result: T = json::from_value(v.clone()).map_err(|_| 506u32)?;
    if json::to_value(&result).map_err(|_| 507u32)? != v {
        return Err(508);
    }
    Ok(result)
}
fn key<K: JsonKeyCodec>(s: &str) -> Checked<K> {
    K::decode_json_key(s).map_err(|_| 509)
}
fn amount_id(ids: &Addresses, v: &mut Value) -> Checked<()> {
    let (def, rest) = string(v)?.split_once('#').ok_or(510u32)?;
    let account = rest.split('#').next().ok_or(510u32)?;
    let new = format!("{def}#{}{}", named(ids, account)?, &rest[account.len()..]);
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
// The owner of an asset definition can grant a permission that names an
// account nobody has registered. The holder of a permission is an account.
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
            | "CanSetAssetHoldingLimit" => rename(ids, field(payload, "account")?)?,
            "CanRegisterGlobalDataTrigger" | "CanRegisterTrigger" => {
                rename(ids, field(payload, "authority")?)?
            }
            "CanReadStateScope" => {
                let scope = field(payload, "scope")?;
                if string(get(scope, "kind")?)? == "MultisigRecords" {
                    rename(ids, field(scope, "value")?)?;
                }
            }
            "CanManageFeeSponsorProgram" => rename(ids, field(payload, "sponsor")?)?,
            "CanEnrollFeeSponsorProgram" => {
                rename(ids, field(field(payload, "program_id")?, "sponsor")?)?
            }
            "CanBurnAsset" | "CanTransferAsset" | "CanModifyAssetMetadata" => {
                amount_id(ids, field(payload, "asset")?)?
            }
            // Both consents also hold a digest of the complete order, with the old IDs in it.
            // That digest stays. So an old consent matches no new order, and the payer has to
            // give it again.
            "CanExecuteSettlement" => {
                amount_id(ids, field(payload, "debited_asset")?)?;
                rename(ids, field(field(payload, "settlement_id")?, "owner")?)?;
            }
            "CanPrepareAmx" => {
                amount_id(ids, field(field(payload, "approval")?, "debited_asset")?)?
            }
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
// exist yet. A budget counter keeps its beneficiary for good, also after the
// account removed itself. The sponsor holds the money of the program, so it
// must be a known account.
fn compound(ids: &Addresses, table: &str, v: &mut Value) -> Checked<()> {
    sponsor(ids, v)?;
    if table == "fee_sponsor_enrollments" {
        rename(ids, field(v, "beneficiary")?)?;
    } else if table == "fee_sponsor_budget_counters" {
        let window = field(v, "window")?;
        if string(get(window, "kind")?)? == "beneficiary_epoch" {
            rename(ids, field(field(window, "value")?, "beneficiary")?)?;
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
                    // The rule lists who is eligible. It does not need the account.
                    rename(ids, account)?;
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

/// The authority that is in force. Its owner must be the owner of the provider, which the old
/// release keeps alive. Its signer may have removed itself, or changed its own signers.
fn completion(ids: &Addresses, row: &mut Value) -> Checked<()> {
    replace(ids, field(row, "provider_owner")?)?;
    rename(ids, field(row, "completion_signer")?)
}

/// The record of a finished order. It keeps the authority of its time, so both accounts may be
/// gone.
fn completed(ids: &Addresses, row: &mut Value) -> Checked<()> {
    rename(ids, field(row, "completed_by")?)?;
    let authority = field(row, "completion_authority")?;
    rename(ids, field(authority, "provider_owner")?)?;
    rename(ids, field(authority, "completion_signer")?)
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

fn storage<K, V>(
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
                // The old release keeps the payout account until the program is closed. A closed
                // program pays nobody any more.
                let closed = string(get(get(&v, "lifecycle")?, "state")?)? == "closed";
                let payout = field(&mut v, "payout_account")?;
                if closed {
                    rename(ids, payout)?;
                } else {
                    replace(ids, payout)?;
                }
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
        // The old release does not move these two tables with an account that changes its ID.
        // They record who submitted, ordered, paid or finished something.
        "pin_manifests" => storage(&root, key::<ManifestDigest>, |k, mut v| {
            rename(ids, field(&mut v, "submitted_by")?)?;
            if let Value::Object(m) = &mut v
                && let Some(payment) = m.get_mut("pin_fee_payment")
            {
                rename(ids, field(payment, "paid_by")?)?;
                rename(ids, field(payment, "treasury_account_id")?)?;
            }
            let manifest: PinManifestRecord = typed(v)?;
            if &manifest.digest != k {
                return Err(538);
            }
            Ok(manifest)
        }),
        "replication_orders" => storage(&root, key::<ReplicationOrderId>, |k, mut v| {
            rename(ids, field(&mut v, "issued_by")?)?;
            for item in list(field(&mut v, "provider_completions")?)? {
                completed(ids, item)?;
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

/// The permissions on one trigger. The old release takes them from every account and from every
/// role when somebody unregisters the trigger.
const OF_A_TRIGGER: [&str; 4] = [
    "CanExecuteTrigger",
    "CanModifyTrigger",
    "CanModifyTriggerMetadata",
    "CanUnregisterTrigger",
];

/// The permissions that ended with a trigger, by the ID of the trigger: the name of each one and
/// who had it, in words.
pub(super) type Ended = BTreeMap<String, BTreeSet<String>>;

/// `account_permissions` or `roles` without the permissions on the triggers in `gone`, in both
/// images. It is still the table of the old State.
///
/// These triggers stay in the archive, so nobody has a trigger of that name after the cut.
/// Without this step, the first one to register such a name again would get a trigger that the
/// former friends of another account may run, change and remove.
///
/// As in the old release, an account whose last permission ends has no row any more, and a role
/// stays without it.
///
/// # Errors
///
/// 500 to 504, 525, 529, 530 and 540, as in [`convert`].
pub(super) fn without_triggers(
    name: &str,
    raw: &str,
    gone: &BTreeSet<String>,
) -> Checked<(String, Ended)> {
    let of_accounts = match name {
        "account_permissions" => true,
        "roles" => false,
        _ => return Err(540),
    };
    let mut root: Value = json::from_str(raw).map_err(|_| 529u32)?;
    let mut ended = Ended::new();
    // Whether the row has nothing left.
    let mut take = |holder: &str, former: bool, row: &mut Value| -> Checked<bool> {
        let row = if of_accounts {
            row
        } else {
            field(row, "permissions")?
        };
        let Value::Array(permissions) = row else {
            return Err(503);
        };
        let all = permissions.len();
        let mut left = Vec::new();
        for permission in std::mem::take(permissions) {
            let own = string(get(&permission, "name")?)?;
            let trigger = get(&permission, "payload")?.get("trigger");
            match trigger.and_then(Value::as_str) {
                Some(trigger) if OF_A_TRIGGER.contains(&own) && gone.contains(trigger) => {
                    let who = if of_accounts { "" } else { "role " };
                    let when = if former { " before the last block" } else { "" };
                    let words = format!("{own} of {who}{holder}{when}");
                    ended.entry(trigger.to_owned()).or_default().insert(words);
                }
                _ => left.push(permission),
            }
        }
        *permissions = left;
        Ok(of_accounts && permissions.is_empty() && all > 0)
    };
    let Value::Object(rows) = field(&mut root, "blocks")? else {
        return Err(530);
    };
    let mut over = BTreeSet::new();
    for (holder, row) in rows.iter_mut() {
        if take(holder, false, row)? {
            over.insert(holder.clone());
        }
    }
    rows.retain(|holder, _| !over.contains(holder));
    let present: BTreeSet<String> = rows.keys().cloned().collect();
    let Value::Object(rows) = field(&mut root, "revert")? else {
        return Err(530);
    };
    for (holder, row) in rows.iter_mut() {
        if *row != Value::Null && take(holder, true, field(row, "value").map_err(|_| 525u32)?)? {
            *row = Value::Null;
        }
    }
    // Neither there before the last block nor there now: no change.
    rows.retain(|holder, row| *row != Value::Null || present.contains(holder));
    let table = json::to_json_bounded(&root, MAX_BYTES).map_err(|_| 527u32)?;
    Ok((table, ended))
}

/// Whether the table is refused with 505.
fn needs_account(name: &str, raw: &str, ids: &Addresses) -> bool {
    convert(name, raw, ids).err() == Some(505)
}

/// The reason for each 505 of a table, in words for the operators: the account that does not
/// exist, the first row that needs it, and the number of such rows.
///
/// A row can name more accounts that do not exist. Only those without which the row is refused
/// are in the list.
pub(super) fn missing(name: &str, raw: &str, ids: &Addresses) -> Vec<String> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let Ok(Value::Object(images)) = json::from_str(raw) else {
        return Vec::new();
    };
    let mut known = ids.clone();
    let mut found: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for image in ["blocks", "revert"] {
        let Some(Value::Object(rows)) = images.get(image) else {
            continue;
        };
        for (key, row) in rows {
            let rows = Value::Object(Map::from([(key.clone(), row.clone())]));
            let table = ["blocks", "revert"].map(|name| {
                let rows = if name == image {
                    rows.clone()
                } else {
                    Value::Object(Map::new())
                };
                (name.to_owned(), rows)
            });
            let Ok(table) = json::to_json(&Value::Object(Map::from(table))) else {
                continue;
            };
            if !needs_account(name, &table, &known) {
                continue;
            }
            let strangers: BTreeMap<_, _> = table
                .split(|symbol: char| !symbol.is_alphanumeric())
                .filter(|word| !ids.contains_key(*word))
                .filter_map(|word| {
                    let id = super::identities::unlisted(word).ok()?;
                    Some((word.to_owned(), id.to_string()))
                })
                .collect();
            known.extend(strangers.clone());
            for (old, new) in strangers.clone() {
                known.remove(&old);
                if needs_account(name, &table, &known) {
                    found
                        .entry(old.clone())
                        .or_insert_with(|| (key.clone(), 0))
                        .1 += 1;
                }
                known.insert(old, new);
            }
            known.retain(|old, _| !strangers.contains_key(old));
        }
    }
    found
        .into_iter()
        .map(|(account, (key, rows))| {
            format!(
                "505 in {name}, row {key} ({rows} such rows): the account {account} does not \
                 exist; anybody can register this address again"
            )
        })
        .collect()
}

#[cfg(test)]
#[path = "owners/tests.rs"]
mod tests;
