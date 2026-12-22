//! Re-encode native asset records in the authenticated StatePath table.
//! The predecessor stored the controller transparently as each AccountId.
//! Only these typed rows move. In particular, a historical FI attestation
//! contains an opaque reference and no signature or owner-approved link.
//! Never rewrite a proposal, derive a grant or infer approval from an address.

use super::TAIRA_DISCRIMINANT;
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_crypto::Hash;
use iroha_data_model::{
    account::{AccountController, AccountId, address::ChainDiscriminantGuard},
    asset::{
        AssetDefinitionId,
        fi_link::{AssetFiLinkAttestationV1, AssetFiV1},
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

type Checked<T> = Result<T, u32>;
type Addresses = BTreeMap<String, String>;
const LIMIT: usize = 1 << 30;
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
#[derive(JsonDeserialize, JsonSerialize)]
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

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::asset::fi_link::AssetFiV1")]
struct Fi {
    asset_definition_id: AssetDefinitionId,
    fi_account_id: AccountController,
    revision: u64,
    enabled: bool,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::asset::fi_link::AssetFiLinkAttestationV1")]
struct Attestation {
    asset_definition_id: AssetDefinitionId,
    account_id: AccountController,
    fi_account_id: AccountController,
    reference_digest: [u8; 32],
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

fn owner(old: &AccountController, addresses: &Addresses) -> Checked<(String, AccountId)> {
    let bytes = predecessor_id_bytes(old).map_err(|_| 1097u32)?;
    let literal = retired_literal(&bytes, TAIRA_DISCRIMINANT).map_err(|_| 1097u32)?;
    let id = old.account_id().map_err(|_| 1098u32)?;
    if !id.is_bound_to(old) || addresses.get(&literal) != Some(&id.to_string()) {
        return Err(1098);
    }
    Ok((digest(&literal), id))
}

fn require_path(path: &StatePath, expected: String) -> Checked<()> {
    if path.as_ref() != expected {
        return Err(1099);
    }
    Ok(())
}

type Member = (String, AccountId);
type Identity = (String, [u8; 32]);

// Verify reciprocal references regardless of the order of storage keys.
// The full World decoder subsequently checks the asset, accounts and balances.
#[derive(Default)]
struct Inventory {
    policies: BTreeMap<Identity, AssetUidDailyWindowV1>,
    members: BTreeMap<Member, [u8; 32]>,
    bindings: BTreeMap<Member, [u8; 32]>,
    usage: Vec<(Identity, AssetUidDailyWindowV1)>,
    systems: BTreeSet<Member>,
    institutions: BTreeSet<Member>,
    attestations: BTreeSet<Member>,
}

impl Inventory {
    fn check(self) -> Checked<()> {
        if self.bindings != self.members
            || self
                .usage
                .iter()
                .any(|(key, window)| self.policies.get(key) != Some(window))
        {
            return Err(1127);
        }
        if !self.systems.is_disjoint(&self.institutions)
            || self
                .members
                .keys()
                .any(|k| self.systems.contains(k) || self.institutions.contains(k))
            || !self.attestations.is_subset(&self.institutions)
        {
            return Err(1128);
        }
        Ok(())
    }

    fn row(
        &mut self,
        path: StatePath,
        bytes: Vec<u8>,
        addresses: &Addresses,
    ) -> Checked<(StatePath, Vec<u8>)> {
        let root = namespace(&path);
        let (key, encoded) = match root {
            POLICY => {
                let old: Policy = canonical(&bytes, 1120)?;
                let def = digest(&old.asset_definition_id.to_string());
                require_path(&path, format!("{POLICY}/{def}/{}", hex::encode(old.uid)))?;
                let mut accounts = BTreeSet::new();
                for controller in old.accounts {
                    let (_, account) = owner(&controller, addresses)?;
                    if !accounts.insert(account.clone())
                        || self
                            .members
                            .insert((def.clone(), account), old.uid)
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
                let (before, account_id) = owner(&old.account_id, addresses)?;
                require_path(&path, format!("{BINDING}/{def}/{before}"))?;
                if self
                    .bindings
                    .insert((def.clone(), account_id.clone()), old.uid)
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
                    format!(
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
                self.usage.push(((def, usage.uid), usage.daily_window));
                return Ok((path, bytes));
            }
            ENROLLMENT => {
                let entry: AssetUidEnrollmentV1 = canonical(&bytes, 1123)?;
                require_path(
                    &path,
                    format!(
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
                let (before, account_id) = owner(&old.account_id, addresses)?;
                require_path(&path, format!("{SYSTEM}/{def}/{before}"))?;
                if old.revision == 0 || !self.systems.insert((def.clone(), account_id.clone())) {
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
            FI => {
                let old: Fi = canonical(&bytes, 1125)?;
                let def = digest(&old.asset_definition_id.to_string());
                let (before, fi_account_id) = owner(&old.fi_account_id, addresses)?;
                require_path(&path, format!("{FI}/{def}/{before}"))?;
                if old.revision == 0
                    || !self
                        .institutions
                        .insert((def.clone(), fi_account_id.clone()))
                {
                    return Err(1125);
                }
                (
                    format!("{FI}/{def}/{}", digest(&fi_account_id.to_string())),
                    native(&AssetFiV1 {
                        asset_definition_id: old.asset_definition_id,
                        fi_account_id,
                        revision: old.revision,
                        enabled: old.enabled,
                    })?,
                )
            }
            ATTESTATION => {
                let old: Attestation = canonical(&bytes, 1126)?;
                let def = digest(&old.asset_definition_id.to_string());
                let (before, account_id) = owner(&old.account_id, addresses)?;
                let (bank, fi_account_id) = owner(&old.fi_account_id, addresses)?;
                let reference = hex::encode(old.reference_digest);
                require_path(
                    &path,
                    format!("{ATTESTATION}/{def}/{before}/{bank}/{reference}"),
                )?;
                if old.revision == 0
                    || account_id == fi_account_id
                    || old.reference_digest == [0; 32]
                {
                    return Err(1126);
                }
                self.attestations
                    .insert((def.clone(), fi_account_id.clone()));
                (
                    format!(
                        "{ATTESTATION}/{def}/{}/{}/{reference}",
                        digest(&account_id.to_string()),
                        digest(&fi_account_id.to_string())
                    ),
                    native(&AssetFiLinkAttestationV1 {
                        asset_definition_id: old.asset_definition_id,
                        account_id,
                        fi_account_id,
                        reference_digest: old.reference_digest,
                        revision: old.revision,
                        enabled: old.enabled,
                    })?,
                )
            }
            _ => return Ok((path, bytes)),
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

/// A new certificate has no predecessor. No old vote can be resurrected
/// by undoing it, and no preexisting receipt may be overwritten.
pub(super) fn check_runtime_receipt(
    original: &str,
    target: &str,
    request: &iroha_core::runtime::lifecycle_activation::taira_migration::Request,
) -> Checked<()> {
    use iroha_core::runtime::lifecycle_activation::taira_migration::CERTIFICATE_PATH;
    let key: StatePath = CERTIFICATE_PATH.parse().map_err(|_| 1334u32)?;
    let before = parse(original)?;
    if before.blocks.contains_key(&key) || before.revert.contains_key(&key) {
        return Err(1334);
    }
    let after = parse(target)?;
    if !matches!(after.revert.get(&key), Some(None)) {
        return Err(1335);
    }
    request
        .verify_stored(after.blocks.get(&key).ok_or(1335u32)?)
        .map_err(|_| 1336)
}

fn convert_assets(raw: &str, addresses: &Addresses) -> Checked<Storage> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let Storage { revert, blocks } = parse(raw)?;
    // No changes to these native namespaces in the reviewed donor block.
    // A touched key (including a null undo) would need both images rekeyed.
    if revert.keys().any(|k| {
        matches!(
            namespace(k),
            POLICY | BINDING | USAGE | ENROLLMENT | SYSTEM | FI | ATTESTATION
        )
    }) {
        return Err(1095);
    }
    let mut inventory = Inventory::default();
    let mut current = BTreeMap::new();
    for (path, bytes) in blocks {
        let (key, bytes) = inventory.row(path, bytes, addresses)?;
        if current.insert(key, bytes).is_some() {
            return Err(1129);
        }
    }
    inventory.check()?;
    Ok(Storage {
        revert,
        blocks: current,
    })
}

fn encode(storage: Storage) -> Checked<String> {
    let result = json::to_json_bounded(&storage, LIMIT).map_err(|_| 1130u32)?;
    parse(&result)?;
    Ok(result)
}

#[cfg(test)]
fn convert(raw: &str, addresses: &Addresses) -> Checked<String> {
    encode(convert_assets(raw, addresses)?)
}

pub(super) fn custody(
    raw: &str,
    addresses: &Addresses,
    height: u64,
    time: u64,
    snapshot: [u8; 32],
) -> Checked<(String, super::multisig_archive::Evidence)> {
    let mut storage = convert_assets(raw, addresses)?;
    let evidence = super::multisig_archive::split(
        height,
        time,
        snapshot,
        &mut storage.blocks,
        storage.revert.keys(),
        addresses,
    )?;
    Ok((encode(storage)?, evidence))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::sccp::escrow::sccp_taira_xor_asset_definition_id as asset;

    fn fixture() -> (Storage, Addresses, [AccountController; 3]) {
        let mut ids = Addresses::new();
        let mut storage = Storage {
            revert: BTreeMap::from([
                (
                    "opaque/yesterday".parse().unwrap(),
                    Some(Before { value: vec![1, 2] }),
                ),
                ("opaque/today".parse().unwrap(), None),
            ]),
            blocks: BTreeMap::from([
                ("multisig/proposal/example".parse().unwrap(), vec![77, 88]),
                ("opaque/today".parse().unwrap(), vec![9]),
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
        let uid = [9; 32];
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
                hex::encode([4; 32])
            ),
            norito::encode_canonical(&Attestation {
                asset_definition_id: asset(),
                account_id: user.clone(),
                fi_account_id: bank.clone(),
                reference_digest: [4; 32],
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
        table.revert.insert(path.clone(), None);
        assert_eq!(check(&table, &ids), Err(1095));
        table.revert.remove(&path);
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
}
