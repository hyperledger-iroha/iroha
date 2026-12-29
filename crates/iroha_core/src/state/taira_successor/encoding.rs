//! Encode only explicitly rekeyed tables in the native storage writer's order.
//!
//! The predecessor can order account keys differently. A JSON value also
//! loses structure member order. Re-encoding must preserve every normalized
//! value, including the complete rollback image, before a cold restore.
use super::WorldData;
use crate::smartcontracts::isi::sorafs::validate_stored_capacity_declaration;
use iroha_data_model::{
    account::{AccountId, address::chain_discriminant},
    kagemusha::KagemushaWalletLedgerKeyV1,
    sorafs::capacity::{CapacityDeclarationRecord, ProviderId},
};
use iroha_model_base::name::Name;
use iroha_primitives::json::Json;
use mv::storage::{Storage, StorageReadOnly};
use norito::json::{self, JsonDeserialize, JsonSerialize, Value};
use std::collections::BTreeMap;

/// One table may fill the whole snapshot. On the original network anybody can register an account
/// with 16 MB of metadata for a fixed fee, so a lower limit would let a stranger stop the
/// conversion.
const LIMIT: usize = crate::snapshot::TAIRA_SNAPSHOT_BOUND;
const CAPACITY_OWNER: &str = "sorafs.owner_account_id";

/// Check a complete, ordered ledger using the node's reserve, spent-claim,
/// ordinal and credential checks. No row is inserted into a running ledger.
///
/// # Errors
/// Refuses a partial, inconsistent or noncanonical generation.
pub fn wallet_generation(
    rows: &BTreeMap<KagemushaWalletLedgerKeyV1, Vec<u8>>,
) -> Result<(), &'static str> {
    crate::kagemusha_wallet_v1::validate_snapshot(rows.iter(), |key| {
        rows.get(key).map(Vec::as_slice)
    })
    .map_err(|_| "wallet generation refused")
}

fn encode<T: JsonDeserialize + JsonSerialize>(
    input: &str,
    limit: usize,
    _: fn(&WorldData) -> &T,
) -> Result<String, &'static str> {
    if input.is_empty() || input.len() > limit {
        return Err("invalid owner table length");
    }
    let rows = json::from_str::<T>(input).map_err(|_| "owner table rejected")?;
    let canonical = json::to_json_bounded(&rows, limit).map_err(|_| "owner table overflow")?;
    if canonical != input {
        let parse = |s: &str| json::from_str::<Value>(s).map_err(|_| "invalid owner table");
        if parse(input)? != parse(&canonical)? {
            return Err("owner table changed during native encoding");
        }
    }
    Ok(canonical)
}

/// Turn a table of already converted current identities into a canonical
/// serialized native storage field. No source identity is inferred here.
///
/// # Errors
/// Rejects unsupported stores, unparseable keys, an excessive length or
/// a mismatch between the converted input and its native representation.
pub fn owner_table(name: &str, input: &str) -> Result<String, &'static str> {
    owner_table_within(name, input, LIMIT)
}

fn owner_table_within(name: &str, input: &str, limit: usize) -> Result<String, &'static str> {
    macro_rules! owners {
        ($($field:ident),+ $(,)?) => {
            match name {
                $(stringify!($field) => encode(input, limit, |world| &world.$field),)+
                _ => Err("not a rekeyed owner table"),
            }
        };
    }
    owners!(
        accounts,
        account_controllers,
        account_aliases,
        account_rekey_records,
        account_recovery_policies,
        account_recovery_requests,
        contract_subject_bindings,
        asset_definitions,
        assets,
        asset_metadata,
        tx_sequences,
        domains,
        roles,
        account_roles,
        account_permissions,
        citizens,
        governance_proposals,
        fee_sponsor_programs,
        fee_sponsor_program_revisions,
        fee_sponsor_enrollments,
        fee_sponsor_vaults,
        fee_sponsor_budget_counters,
        provider_owners,
        provider_ingest_completion_authorities,
        pin_manifests,
        replication_orders,
    )
}

// Unlike a general JSON transcode, both source maps have a known native key
// order. Require the exact original image, including every present undo wrapper.
fn capacity_source<T: JsonDeserialize + JsonSerialize>(raw: &str) -> Result<T, u32> {
    if raw.is_empty() || raw.len() > LIMIT {
        return Err(1150);
    }
    json::Parser::new(raw)
        .preflight_document()
        .map_err(|_| 1151u32)?;
    let table = json::from_str::<T>(raw).map_err(|_| 1152u32)?;
    if json::to_json_bounded(&table, LIMIT).map_err(|_| 1153u32)? != raw {
        return Err(1154);
    }
    Ok(table)
}

fn capacity_row(
    provider: &ProviderId,
    source: &CapacityDeclarationRecord,
    old: &str,
    new: &str,
) -> Result<CapacityDeclarationRecord, u32> {
    if source.provider_id != *provider {
        return Err(1155);
    }
    let label = hex::encode(provider.as_bytes());
    let mut payload = validate_stored_capacity_declaration(source, &label).map_err(|_| 1156u32)?;
    if norito::encode_canonical(&payload).map_err(|_| 1157u32)? != source.declaration {
        return Err(1158);
    }
    // The unsigned payload is the sole embedded value we may re-encode.
    // The native validator also requires unique keys, storage class equality,
    // exact summary fields and retention of every payload metadata entry.
    let key = CAPACITY_OWNER.parse::<Name>().map_err(|_| 1159u32)?;
    let entry = payload
        .metadata
        .iter_mut()
        .find(|entry| entry.key == CAPACITY_OWNER)
        .ok_or(1160u32)?;
    if entry.value != old || source.metadata.get(&key) != Some(&Json::new(old.to_owned())) {
        return Err(1161);
    }
    new.clone_into(&mut entry.value);
    let mut target = source.clone();
    target.declaration = norito::encode_canonical(&payload).map_err(|_| 1162u32)?;
    target.metadata.insert(key, Json::new(new.to_owned()));
    if validate_stored_capacity_declaration(&target, &label).map_err(|_| 1163u32)? != payload {
        return Err(1164);
    }
    Ok(target)
}

/// Rebind the unsigned SoraFS capacity records to the verified successor owners.
/// Both arguments are original native storage fields. The caller supplies the
/// authenticated address census and the Taira I105 discriminant guard.
///
/// # Errors
/// Rejects noncanonical storage, ambiguous or missing owners, disagreement
/// across either cut, or invalid native records before or after conversion.
pub fn capacity_declarations(
    declarations: &str,
    owners: &str,
    addresses: &BTreeMap<String, String>,
) -> Result<String, u32> {
    if chain_discriminant() != 369 {
        return Err(1165);
    }
    let original: Storage<ProviderId, CapacityDeclarationRecord> = capacity_source(declarations)?;
    let governance: Storage<ProviderId, String> = capacity_source(owners)?;
    let records = original.snapshot();
    let registry = governance.snapshot();
    let mut reverse = BTreeMap::new();
    for old in registry
        .current()
        .iter()
        .map(|(_, v)| v)
        .chain(registry.revert_map().iter().filter_map(|(_, v)| v.as_ref()))
    {
        let new = addresses.get(old).ok_or(1166u32)?;
        let account = AccountId::parse_encoded(new).map_err(|_| 1167u32)?;
        if old.is_empty()
            || account.canonical_i105().map_err(|_| 1167u32)? != *new
            || reverse.insert(new, old).is_some_and(|other| other != old)
        {
            return Err(1168);
        }
    }
    let previous_owner = |key: &ProviderId| match registry.revert_map().get(key) {
        Some(before) => before.as_ref(),
        None => registry.current().get(key),
    };
    let mut current = BTreeMap::new();
    for (key, row) in records.current().iter() {
        let old = registry.current().get(key).ok_or(1169u32)?;
        // Untouched declarations must also agree with the rollback owner.
        // An explicit null preimage instead means no earlier declaration.
        if records.revert_map().get(key).is_none() && previous_owner(key) != Some(old) {
            return Err(1170);
        }
        let new = addresses.get(old).ok_or(1166u32)?;
        current.insert(*key, capacity_row(key, row, old, new)?);
    }
    let mut undo = BTreeMap::new();
    for (key, before) in records.revert_map().iter() {
        let converted = if let Some(row) = before {
            let old = previous_owner(key).ok_or(1171u32)?;
            let new = addresses.get(old).ok_or(1166u32)?;
            Some(capacity_row(key, row, old, new)?)
        } else {
            None
        };
        undo.insert(*key, converted);
    }
    let target = Storage::from_snapshot_parts(current, undo);
    let encoded = json::to_json_bounded(&target, LIMIT).map_err(|_| 1172u32)?;
    let restored: Storage<ProviderId, CapacityDeclarationRecord> = capacity_source(&encoded)?;
    let check = restored.snapshot();
    let expected = target.snapshot();
    if !check.current().iter().eq(expected.current().iter())
        || !check.revert_map().iter().eq(expected.revert_map().iter())
    {
        return Err(1173);
    }
    Ok(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::account::{address::ChainDiscriminantGuard, protocol_domains};
    use iroha_model_base::metadata::Metadata;
    use sorafs_manifest::{
        capacity::{
            CAPACITY_DECLARATION_VERSION_V1, CapacityDeclarationV1, CapacityMetadataEntry,
            ChunkerCommitmentV1,
        },
        provider_advert::{CapabilityType, StakePointer},
    };

    fn capacity_fixture(id: ProviderId, owner: &str) -> CapacityDeclarationRecord {
        let declaration = CapacityDeclarationV1 {
            version: CAPACITY_DECLARATION_VERSION_V1,
            provider_id: *id.as_bytes(),
            stake: StakePointer {
                pool_id: [42; 32],
                stake_amount: "17".parse().unwrap(),
            },
            committed_capacity_gib: 3,
            chunker_commitments: vec![ChunkerCommitmentV1 {
                profile_id: "sorafs.sf1@1.0.0".into(),
                profile_aliases: None,
                committed_gib: 3,
                capability_refs: vec![CapabilityType::ToriiGateway],
            }],
            lane_commitments: Vec::new(),
            pricing: None,
            valid_from: 100,
            valid_until: 2_000_000_000,
            metadata: [
                (CAPACITY_OWNER, owner),
                ("sorafs.storage_class", "hot"),
                ("unrelated", "first"),
            ]
            .into_iter()
            .map(|(key, value)| CapacityMetadataEntry {
                key: key.into(),
                value: value.into(),
            })
            .collect(),
        };
        let mut metadata = Metadata::default();
        for m in &declaration.metadata {
            metadata.insert(m.key.parse().unwrap(), Json::new(m.value.clone()));
        }
        metadata.insert("retained_only".parse().unwrap(), Json::new("second"));
        CapacityDeclarationRecord::new(
            id,
            norito::encode_canonical(&declaration).unwrap(),
            3,
            120,
            declaration.valid_from,
            declaration.valid_until,
            metadata,
        )
    }

    fn capacity_table<T: JsonSerialize + Clone + 'static>(
        rows: impl IntoIterator<Item = (ProviderId, T)>,
        undo: impl IntoIterator<Item = (ProviderId, Option<T>)>,
    ) -> String {
        let table =
            Storage::from_snapshot_parts(rows.into_iter().collect(), undo.into_iter().collect());
        json::to_json_bounded(&table, LIMIT).unwrap()
    }

    fn capacity_address(n: u8) -> String {
        AccountId::protocol(protocol_domains::ESCROW_CUSTODY, &[&[n]]).to_string()
    }

    #[test]
    fn taira_native_capacity_preserves_exact_rows_and_undo_across_owner_changes() {
        let _chain = ChainDiscriminantGuard::enter(369);
        let [changed, added, deleted, absent] = [1, 2, 3, 4].map(|i| ProviderId::new([i; 32]));
        let first = capacity_address(1);
        let second = capacity_address(2);
        let ids = BTreeMap::from([
            ("first".into(), first.clone()),
            ("second".into(), second.clone()),
        ]);
        let build = |a: &str, b: &str| {
            capacity_table(
                [
                    (changed, capacity_fixture(changed, b)),
                    (added, capacity_fixture(added, a)),
                ],
                [
                    (changed, Some(capacity_fixture(changed, a))),
                    (added, None),
                    (deleted, Some(capacity_fixture(deleted, b))),
                    (absent, None),
                ],
            )
        };
        let owners = capacity_table(
            [(changed, "second"), (added, "first"), (deleted, "second")],
            [(changed, Some("first")), (added, None)],
        );
        let actual = capacity_declarations(&build("first", "second"), &owners, &ids).unwrap();
        assert_eq!(actual, build(&first, &second));
    }

    #[test]
    fn taira_native_capacity_requires_the_governed_owner_of_each_image() {
        let _chain = ChainDiscriminantGuard::enter(369);
        let p = ProviderId::new([8; 32]);
        let mut ids = BTreeMap::from([
            ("first".into(), capacity_address(1)),
            ("second".into(), capacity_address(2)),
        ]);
        let current = capacity_table([(p, capacity_fixture(p, "first"))], []);
        let before = capacity_table([], [(p, Some(capacity_fixture(p, "first")))]);
        let registry = capacity_table([(p, "first")], []);
        let changed = capacity_table([(p, "first")], [(p, Some("second"))]);
        let added = capacity_table([(p, "first")], [(p, None)]);
        assert_eq!(capacity_declarations(&current, &changed, &ids), Err(1170));
        assert_eq!(capacity_declarations(&before, &changed, &ids), Err(1161));
        assert_eq!(capacity_declarations(&before, &added, &ids), Err(1171));
        assert_eq!(
            capacity_declarations(&current, &registry, &BTreeMap::new()),
            Err(1166)
        );
        ids.insert("second".into(), capacity_address(1));
        assert_eq!(capacity_declarations(&current, &changed, &ids), Err(1168));
        ids.insert("first".into(), "alias".into());
        assert_eq!(capacity_declarations(&current, &registry, &ids), Err(1167));
    }

    #[test]
    fn taira_native_capacity_refuses_inconsistent_payloads_and_noncanonical_images() {
        let _chain = ChainDiscriminantGuard::enter(369);
        let p = ProviderId::new([4; 32]);
        let ids = BTreeMap::from([("first".into(), capacity_address(1))]);
        let owners = capacity_table([(p, "first")], []);
        let check = |row| capacity_declarations(&capacity_table([(p, row)], []), &owners, &ids);
        let good = capacity_fixture(p, "first");
        let mut bad = good.clone();
        bad.declaration.push(0);
        assert!(check(bad).is_err());
        let mut bad = good.clone();
        bad.committed_capacity_gib += 1;
        assert_eq!(check(bad), Err(1156));
        let mut bad = good.clone();
        bad.metadata
            .insert(CAPACITY_OWNER.parse().unwrap(), Json::new("second"));
        assert_eq!(check(bad), Err(1156));
        assert_eq!(
            check(capacity_fixture(ProviderId::new([5; 32]), "first")),
            Err(1155)
        );
        let rows = capacity_table([(p, good)], []);
        assert!(capacity_declarations(&format!("{rows} "), &owners, &ids).is_err());
        assert!(
            capacity_declarations(
                &rows,
                &owners.replace("\"blocks\"", "\"extra\":0,\"blocks\""),
                &ids
            )
            .is_err()
        );
        let _other = ChainDiscriminantGuard::enter(100);
        assert_eq!(capacity_declarations(&rows, &owners, &ids), Err(1165));
    }

    #[test]
    fn taira_native_wallet_generation_refuses_broken_records() {
        let key = KagemushaWalletLedgerKeyV1::from_parts(1, [1; 32], [2; 32], [0; 32]);
        assert!(wallet_generation(&BTreeMap::from([(key, vec![0])])).is_err());
    }

    #[test]
    fn taira_native_owner_table_may_fill_the_whole_snapshot() {
        const EMPTY: &str = r#"{"revert":{},"blocks":{}}"#;
        assert_eq!(LIMIT, crate::snapshot::TAIRA_SNAPSHOT_BOUND);
        for table in ["domains", "assets", "asset_definitions", "accounts"] {
            let within = |limit| owner_table_within(table, EMPTY, limit);
            assert_eq!(within(EMPTY.len()).unwrap(), EMPTY);
            assert!(within(EMPTY.len() - 1).is_err());
        }
    }

    #[test]
    fn taira_native_owner_order_matches_storage_and_refuses_changed_schema() {
        for table in [
            "accounts",
            "account_controllers",
            "assets",
            "account_permissions",
            "tx_sequences",
        ] {
            let bytes = owner_table(table, r#"{"blocks":{},"revert":{}}"#).unwrap();
            assert_eq!(bytes, r#"{"revert":{},"blocks":{}}"#);
            assert_eq!(owner_table(table, &bytes).unwrap(), bytes);
            for bad in [
                "",
                "{}",
                r#"{"blocks":{},"revert":{},"extra":true}"#,
                r#"{"blocks":{},"revert":{"invalid":null}}"#,
            ] {
                assert!(owner_table(table, bad).is_err());
            }
        }
        assert!(owner_table("smart_contract_state", r#"{"blocks":{},"revert":{}}"#).is_err());
    }
}
