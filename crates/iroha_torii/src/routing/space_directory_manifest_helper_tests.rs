use super::*;
use iroha_core::nexus::space_directory::SpaceDirectoryManifestSet;
use iroha_crypto::{Algorithm, Hash};
use iroha_data_model::{
    account::AccountId,
    nexus::{AssetPermissionManifest, DataSpaceId, ManifestVersion, UniversalAccountId},
};
use std::sync::Arc;

enum ManifestLifecycleFixture {
    Pending,
    Active(u64),
    Expired {
        activated: u64,
        expired: u64,
    },
    Revoked {
        activated: u64,
        revoked: u64,
        reason: Option<&'static str>,
    },
}

fn manifest_record(
    uaid: UniversalAccountId,
    dataspace: DataSpaceId,
    lifecycle: ManifestLifecycleFixture,
) -> SpaceDirectoryManifestRecord {
    let mut record = SpaceDirectoryManifestRecord::new(AssetPermissionManifest {
        version: ManifestVersion::V1,
        uaid,
        dataspace,
        issued_ms: 1_710_000_123_456,
        activation_epoch: 12,
        expiry_epoch: Some(24),
        entries: Vec::new(),
    });
    match lifecycle {
        ManifestLifecycleFixture::Pending => {}
        ManifestLifecycleFixture::Active(epoch) => record.lifecycle.mark_activated(epoch),
        ManifestLifecycleFixture::Expired { activated, expired } => {
            record.lifecycle.mark_activated(activated);
            record.lifecycle.mark_expired(expired);
        }
        ManifestLifecycleFixture::Revoked {
            activated,
            revoked,
            reason,
        } => {
            record.lifecycle.mark_activated(activated);
            record
                .lifecycle
                .mark_revoked(revoked, reason.map(str::to_owned));
        }
    }
    record
}

fn sample_manifest_record() -> SpaceDirectoryManifestRecord {
    let uaid = UniversalAccountId::from_hash(Hash::prehashed([0x44; Hash::LENGTH]));
    manifest_record(
        uaid,
        DataSpaceId::new(7),
        ManifestLifecycleFixture::Active(13),
    )
}
fn manifest_state(world: World, catalog: Option<DataSpaceCatalog>) -> Arc<CoreState> {
    let kura = Kura::blank_kura_for_testing();
    let query = iroha_core::query::store::LiveQueryStore::start_test();
    let mut state = CoreState::new_for_testing(world, kura, query);
    if let Some(catalog) = catalog {
        state.nexus.get_mut().dataspace_catalog = catalog;
    }
    Arc::new(state)
}
async fn response_json(response: Response) -> Value {
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    norito::json::from_slice(&body).unwrap()
}

async fn manifests_json(
    state: Arc<CoreState>,
    uaid_literal: String,
    query: SpaceDirectoryManifestQuery,
) -> Value {
    let response = handle_v1_space_directory_manifests(
        state,
        axum::extract::Path(uaid_literal),
        crate::NoritoQuery(query),
        MaybeTelemetry::disabled(),
    )
    .await
    .unwrap()
    .into_response();
    assert_eq!(response.status(), StatusCode::OK);
    response_json(response).await
}

async fn bindings_json(state: Arc<CoreState>, uaid_literal: String) -> Value {
    let response = handle_v1_space_directory_bindings(
        state,
        axum::extract::Path(uaid_literal),
        crate::NoritoQuery(SpaceDirectoryBindingsQuery::default()),
        MaybeTelemetry::disabled(),
    )
    .await
    .unwrap()
    .into_response();
    assert_eq!(response.status(), StatusCode::OK);
    response_json(response).await
}

fn world_with_manifests(
    uaid: UniversalAccountId,
    bindings: UaidDataspaceBindings,
    records: Vec<SpaceDirectoryManifestRecord>,
) -> World {
    let mut set = SpaceDirectoryManifestSet::default();
    for record in records {
        set.upsert(record);
    }
    let mut world = World::default();
    world
        .uaid_dataspaces_mut_for_testing()
        .insert(uaid, bindings);
    world
        .space_directory_manifests_mut_for_testing()
        .insert(uaid, set);
    world
}

fn manifest_catalog(entries: &[(DataSpaceId, &str)]) -> DataSpaceCatalog {
    let mut metadata = vec![iroha_data_model::nexus::DataSpaceMetadata::default()];
    metadata.extend(
        entries
            .iter()
            .map(|(id, alias)| iroha_data_model::nexus::DataSpaceMetadata {
                id: *id,
                alias: (*alias).to_owned(),
                description: None,
                fault_tolerance: 1,
            }),
    );
    DataSpaceCatalog::new(metadata).unwrap()
}
fn checked_space_directory_account(seed: u8) -> AccountId {
    AccountId::new(
        checked_routing_fixture_keypair(seed, Algorithm::Ed25519, "space directory test fixture")
            .public_key()
            .clone(),
    )
}
#[test]
fn space_directory_manifest_status_parsing_is_case_insensitive_and_rejects_unknown_values() {
    assert_eq!(
        "ACTIVE".parse::<SpaceDirectoryManifestStatus>(),
        Ok(SpaceDirectoryManifestStatus::Active)
    );
    assert_eq!(
        "inactive".parse::<SpaceDirectoryManifestStatus>(),
        Ok(SpaceDirectoryManifestStatus::Inactive)
    );
    assert_eq!(
        "AlL".parse::<SpaceDirectoryManifestStatus>(),
        Ok(SpaceDirectoryManifestStatus::All)
    );
    assert_eq!(
        "stale".parse::<SpaceDirectoryManifestStatus>(),
        Err("status must be one of: active, inactive, all")
    );
}
#[test]
fn manifest_status_and_matching_cover_pending_active_expired_and_revoked_rows() {
    let uaid = UniversalAccountId::from_hash(Hash::prehashed([0x44; Hash::LENGTH]));
    let dataspace = DataSpaceId::new(7);
    let cases = [
        (ManifestLifecycleFixture::Pending, "Pending", false),
        (ManifestLifecycleFixture::Active(13), "Active", true),
        (
            ManifestLifecycleFixture::Expired {
                activated: 13,
                expired: 25,
            },
            "Expired",
            false,
        ),
        (
            ManifestLifecycleFixture::Revoked {
                activated: 13,
                revoked: 26,
                reason: Some("operator request"),
            },
            "Revoked",
            false,
        ),
    ];
    for (lifecycle, expected_status, is_active) in cases {
        let record = manifest_record(uaid, dataspace, lifecycle);
        assert_eq!(manifest_status(&record), expected_status);
        assert_eq!(
            manifest_status_matches(&record, SpaceDirectoryManifestStatus::Active),
            is_active
        );
        assert_eq!(
            manifest_status_matches(&record, SpaceDirectoryManifestStatus::Inactive),
            !is_active
        );
        assert!(manifest_status_matches(
            &record,
            SpaceDirectoryManifestStatus::All
        ));
    }
}
#[test]
fn manifest_lifecycle_json_keeps_reasonless_revocation_shape() {
    let mut lifecycle = SpaceDirectoryManifestLifecycle::default();
    lifecycle.mark_activated(13);
    lifecycle.mark_revoked(21, None);
    let payload = manifest_lifecycle_json(&lifecycle);
    let obj = payload.as_object().unwrap();
    assert_eq!(obj.get("activated_epoch").and_then(Value::as_u64), Some(13));
    assert!(obj.get("expired_epoch").is_some_and(Value::is_null));
    let revocation = obj.get("revocation").and_then(Value::as_object).unwrap();
    assert_eq!(revocation.get("epoch").and_then(Value::as_u64), Some(21));
    assert!(revocation.get("reason").is_some_and(Value::is_null),);
}
#[test]
fn manifest_lifecycle_json_keeps_reasonful_revocation_shape() {
    let mut lifecycle = SpaceDirectoryManifestLifecycle::default();
    lifecycle.mark_expired(34);
    lifecycle.mark_revoked(55, Some("operator request".to_owned()));
    let payload = manifest_lifecycle_json(&lifecycle);
    let obj = payload.as_object().unwrap();
    assert!(obj.get("activated_epoch").is_some_and(Value::is_null));
    assert_eq!(obj.get("expired_epoch").and_then(Value::as_u64), Some(34));
    let revocation = obj.get("revocation").and_then(Value::as_object).unwrap();
    assert_eq!(revocation.get("epoch").and_then(Value::as_u64), Some(55));
    assert_eq!(
        revocation.get("reason").and_then(Value::as_str),
        Some("operator request")
    );
}
#[test]
fn bindings_for_dataspace_filters_to_requested_scope_and_handles_missing_bindings() {
    let dataspace = DataSpaceId::new(7);
    let other_dataspace = DataSpaceId::new(8);
    let primary_account = checked_space_directory_account(0xA3);
    let secondary_account = checked_space_directory_account(0xA4);
    let other_account = checked_space_directory_account(0xA5);
    let mut bindings = UaidDataspaceBindings::default();
    bindings.bind_account(dataspace, primary_account.clone());
    bindings.bind_account(dataspace, secondary_account.clone());
    bindings.bind_account(other_dataspace, other_account.clone());
    let matching = bindings_for_dataspace(Some(&bindings), dataspace);
    let mut matching: Vec<_> = matching
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect();
    let mut expected = vec![
        crate::account_literal::display_literal(&primary_account),
        crate::account_literal::display_literal(&secondary_account),
    ];
    matching.sort_unstable();
    expected.sort_unstable();
    assert_eq!(matching, expected);
    let non_matching = bindings_for_dataspace(Some(&bindings), DataSpaceId::new(999));
    assert_eq!(non_matching.as_array().unwrap().len(), 0);
    let missing = bindings_for_dataspace(None, dataspace);
    assert_eq!(missing.as_array().unwrap().len(), 0);
}
#[tokio::test]
async fn handle_v1_space_directory_bindings_returns_empty_payload_when_bindings_are_missing() {
    let uaid = UniversalAccountId::from_hash(Hash::prehashed([0x59; Hash::LENGTH]));
    let state = manifest_state(World::default(), None);
    let response = handle_v1_space_directory_bindings(
        state,
        axum::extract::Path(uaid.to_string()),
        crate::NoritoQuery(SpaceDirectoryBindingsQuery::default()),
        MaybeTelemetry::disabled(),
    )
    .await
    .unwrap()
    .into_response();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/json")
    );
    let json = response_json(response).await;
    assert_eq!(json["uaid"].as_str(), Some(uaid.to_string().as_str()));
    assert_eq!(json["dataspaces"].as_array().unwrap().len(), 0);
}
#[tokio::test]
async fn handle_v1_space_directory_bindings_accepts_raw_hex_uaid_literals() {
    let uaid = UniversalAccountId::from_hash(Hash::prehashed([0x5C; Hash::LENGTH]));
    let raw_hex = uaid.to_string().trim_start_matches("uaid:").to_owned();
    let state = manifest_state(World::default(), None);
    let json = bindings_json(state, raw_hex).await;
    assert_eq!(json["uaid"].as_str(), Some(uaid.to_string().as_str()));
    assert_eq!(json["dataspaces"].as_array().unwrap().len(), 0);
}
#[tokio::test]
async fn handle_v1_space_directory_bindings_rejects_invalid_uaid_literals() {
    let state = manifest_state(World::default(), None);
    let error = match handle_v1_space_directory_bindings(
        state,
        axum::extract::Path("uaid:1234".to_owned()),
        crate::NoritoQuery(SpaceDirectoryBindingsQuery::default()),
        MaybeTelemetry::disabled(),
    )
    .await
    {
        Ok(_) => panic!("invalid UAID literal should fail"),
        Err(error) => error,
    };
    assert_eq!(error.into_response().status(), StatusCode::BAD_REQUEST);
}
#[tokio::test]
async fn handle_v1_space_directory_bindings_returns_aliases_and_sorted_accounts() {
    let uaid = UniversalAccountId::from_hash(Hash::prehashed([0x5A; Hash::LENGTH]));
    let primary_dataspace = DataSpaceId::new(7);
    let secondary_dataspace = DataSpaceId::new(9);
    let primary_account = checked_space_directory_account(0xA6);
    let secondary_account = checked_space_directory_account(0xA7);
    let tertiary_account = checked_space_directory_account(0xA8);
    let mut bindings = UaidDataspaceBindings::default();
    bindings.bind_account(primary_dataspace, secondary_account.clone());
    bindings.bind_account(primary_dataspace, primary_account.clone());
    bindings.bind_account(secondary_dataspace, tertiary_account.clone());
    let world = world_with_manifests(
        uaid,
        bindings,
        vec![
            manifest_record(
                uaid,
                primary_dataspace,
                ManifestLifecycleFixture::Active(13),
            ),
            manifest_record(
                uaid,
                secondary_dataspace,
                ManifestLifecycleFixture::Active(14),
            ),
        ],
    );
    let catalog = manifest_catalog(&[(primary_dataspace, "retail")]);
    let state = manifest_state(world, Some(catalog));
    let json = bindings_json(state, uaid.to_string()).await;
    let dataspaces = json["dataspaces"].as_array().unwrap();
    assert_eq!(dataspaces.len(), 2);
    assert_eq!(
        dataspaces[0]["dataspace_id"].as_u64(),
        Some(primary_dataspace.as_u64())
    );
    assert_eq!(dataspaces[0]["dataspace_alias"].as_str(), Some("retail"));
    let mut expected_primary_accounts = vec![
        crate::account_literal::display_literal(&primary_account),
        crate::account_literal::display_literal(&secondary_account),
    ];
    let mut actual_primary_accounts: Vec<_> = dataspaces[0]["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect();
    expected_primary_accounts.sort_unstable();
    actual_primary_accounts.sort_unstable();
    assert_eq!(actual_primary_accounts, expected_primary_accounts);
    assert_eq!(
        dataspaces[1]["dataspace_id"].as_u64(),
        Some(secondary_dataspace.as_u64())
    );
    assert!(dataspaces[1]["dataspace_alias"].is_null());
    assert_eq!(
        dataspaces[1]["accounts"][0].as_str(),
        Some(crate::account_literal::display_literal(&tertiary_account).as_str())
    );
}
#[tokio::test]
async fn manifest_entry_to_json_includes_alias_hash_status_lifecycle_and_accounts() {
    let dataspace = DataSpaceId::new(7);
    let account = checked_space_directory_account(0xA9);
    let mut bindings = UaidDataspaceBindings::default();
    bindings.bind_account(dataspace, account.clone());
    let alias_lookup = DataspaceAliasLookup::new(manifest_catalog(&[(dataspace, "retail")]));
    let mut record = sample_manifest_record();
    record
        .lifecycle
        .mark_revoked(77, Some("operator request".to_owned()));
    let payload =
        manifest_entry_to_json(dataspace, &record, &alias_lookup, Some(&bindings)).unwrap();
    let obj = payload.as_object().unwrap();
    assert_eq!(obj.get("dataspace_id").and_then(Value::as_u64), Some(7));
    assert_eq!(
        obj.get("dataspace_alias").and_then(Value::as_str),
        Some("retail")
    );
    assert_eq!(obj.get("status").and_then(Value::as_str), Some("Revoked"));
    assert_eq!(
        obj.get("manifest_hash").and_then(Value::as_str),
        Some(
            record
                .manifest_hash
                .as_ref()
                .encode_hex::<String>()
                .as_str()
        )
    );
    assert_eq!(
        obj.get("manifest"),
        Some(&norito::json::to_value(&record.manifest).unwrap())
    );
    assert_eq!(
        obj.get("accounts")
            .and_then(Value::as_array)
            .and_then(|accounts| accounts.first())
            .and_then(Value::as_str),
        Some(crate::account_literal::display_literal(&account).as_str())
    );
    assert_eq!(
        obj.get("lifecycle")
            .and_then(Value::as_object)
            .and_then(|lifecycle| lifecycle.get("revocation"))
            .and_then(Value::as_object)
            .and_then(|revocation| revocation.get("reason"))
            .and_then(Value::as_str),
        Some("operator request")
    );
}
#[tokio::test]
async fn manifest_entry_to_json_uses_null_alias_and_empty_accounts_when_context_is_missing() {
    let record = sample_manifest_record();
    let payload = manifest_entry_to_json(
        record.manifest.dataspace,
        &record,
        &DataspaceAliasLookup::new(DataSpaceCatalog::default()),
        None,
    )
    .unwrap();
    let obj = payload.as_object().unwrap();
    assert!(obj.get("dataspace_alias").is_some_and(Value::is_null));
    assert_eq!(obj.get("status").and_then(Value::as_str), Some("Active"));
    assert_eq!(
        obj.get("accounts").and_then(Value::as_array).unwrap().len(),
        0
    );
}
#[tokio::test]
async fn handle_v1_space_directory_manifests_returns_empty_payload_when_manifest_set_is_missing() {
    let uaid = UniversalAccountId::from_hash(Hash::prehashed([0x55; Hash::LENGTH]));
    let state = manifest_state(World::default(), None);
    let json = manifests_json(
        state,
        uaid.to_string(),
        SpaceDirectoryManifestQuery::default(),
    )
    .await;
    let uaid_literal = uaid.to_string();
    assert_eq!(json["uaid"].as_str(), Some(uaid_literal.as_str()));
    assert_eq!(json["total"].as_u64(), Some(0));
    assert_eq!(json["manifests"].as_array().unwrap().len(), 0);
}
#[tokio::test]
async fn handle_v1_space_directory_manifests_rejects_invalid_status_queries() {
    let uaid = UniversalAccountId::from_hash(Hash::prehashed([0x56; Hash::LENGTH]));
    let state = manifest_state(World::default(), None);
    let error = match handle_v1_space_directory_manifests(
        state,
        axum::extract::Path(uaid.to_string()),
        crate::NoritoQuery(SpaceDirectoryManifestQuery {
            status: Some("DefinitelyNotAStatus".to_owned()),
            ..SpaceDirectoryManifestQuery::default()
        }),
        MaybeTelemetry::disabled(),
    )
    .await
    {
        Ok(_) => panic!("invalid manifest status should fail"),
        Err(error) => error,
    };
    assert_eq!(error.into_response().status(), StatusCode::BAD_REQUEST);
}
#[tokio::test]
async fn handle_v1_space_directory_manifests_accepts_raw_hex_uaid_literals() {
    let uaid = UniversalAccountId::from_hash(Hash::prehashed([0x5D; Hash::LENGTH]));
    let raw_hex = uaid.to_string().trim_start_matches("uaid:").to_owned();
    let state = manifest_state(World::default(), None);
    let json = manifests_json(state, raw_hex, SpaceDirectoryManifestQuery::default()).await;
    assert_eq!(json["uaid"].as_str(), Some(uaid.to_string().as_str()));
    assert_eq!(json["total"].as_u64(), Some(0));
    assert_eq!(json["manifests"].as_array().unwrap().len(), 0);
}
#[tokio::test]
async fn handle_v1_space_directory_manifests_rejects_invalid_uaid_literals() {
    let state = manifest_state(World::default(), None);
    let error = match handle_v1_space_directory_manifests(
        state,
        axum::extract::Path("uaid:1234".to_owned()),
        crate::NoritoQuery(SpaceDirectoryManifestQuery::default()),
        MaybeTelemetry::disabled(),
    )
    .await
    {
        Ok(_) => panic!("invalid UAID literal should fail"),
        Err(error) => error,
    };
    assert_eq!(error.into_response().status(), StatusCode::BAD_REQUEST);
}
#[tokio::test]
async fn handle_v1_space_directory_manifests_inactive_filter_returns_pending_and_revoked_rows() {
    let uaid = UniversalAccountId::from_hash(Hash::prehashed([0x5B; Hash::LENGTH]));
    let active_dataspace = DataSpaceId::new(7);
    let pending_dataspace = DataSpaceId::new(8);
    let revoked_dataspace = DataSpaceId::new(9);
    let revoked_account = checked_space_directory_account(0xAA);
    let mut bindings = UaidDataspaceBindings::default();
    bindings.bind_account(revoked_dataspace, revoked_account.clone());
    let world = world_with_manifests(
        uaid,
        bindings,
        vec![
            manifest_record(uaid, active_dataspace, ManifestLifecycleFixture::Active(13)),
            manifest_record(uaid, pending_dataspace, ManifestLifecycleFixture::Pending),
            manifest_record(
                uaid,
                revoked_dataspace,
                ManifestLifecycleFixture::Revoked {
                    activated: 14,
                    revoked: 15,
                    reason: Some("operator request"),
                },
            ),
        ],
    );
    let catalog = manifest_catalog(&[(revoked_dataspace, "revoked")]);
    let state = manifest_state(world, Some(catalog));
    let json = manifests_json(
        state,
        uaid.to_string(),
        SpaceDirectoryManifestQuery {
            status: Some("Inactive".to_owned()),
            ..SpaceDirectoryManifestQuery::default()
        },
    )
    .await;
    assert_eq!(json["total"].as_u64(), Some(3));
    let manifests = json["manifests"].as_array().unwrap();
    assert_eq!(manifests.len(), 2);
    assert_eq!(
        manifests[0]["dataspace_id"].as_u64(),
        Some(pending_dataspace.as_u64())
    );
    assert_eq!(manifests[0]["status"].as_str(), Some("Pending"));
    assert!(manifests[0]["dataspace_alias"].is_null());
    assert_eq!(manifests[0]["accounts"].as_array().unwrap().len(), 0);
    assert_eq!(
        manifests[1]["dataspace_id"].as_u64(),
        Some(revoked_dataspace.as_u64())
    );
    assert_eq!(manifests[1]["status"].as_str(), Some("Revoked"));
    assert_eq!(manifests[1]["dataspace_alias"].as_str(), Some("revoked"));
    assert_eq!(
        manifests[1]["accounts"][0].as_str(),
        Some(crate::account_literal::display_literal(&revoked_account).as_str())
    );
}
#[tokio::test]
async fn handle_v1_space_directory_manifests_applies_dataspace_filter_and_treats_zero_limit_as_unbounded()
 {
    let uaid = UniversalAccountId::from_hash(Hash::prehashed([0x58; Hash::LENGTH]));
    let first_dataspace = DataSpaceId::new(7);
    let second_dataspace = DataSpaceId::new(8);
    let account = checked_space_directory_account(0xAB);
    let mut bindings = UaidDataspaceBindings::default();
    bindings.bind_account(second_dataspace, account.clone());
    let world = world_with_manifests(
        uaid,
        bindings,
        vec![
            manifest_record(uaid, first_dataspace, ManifestLifecycleFixture::Active(13)),
            manifest_record(uaid, second_dataspace, ManifestLifecycleFixture::Active(14)),
        ],
    );
    let state = manifest_state(world, None);
    let json = manifests_json(
        state,
        uaid.to_string(),
        SpaceDirectoryManifestQuery {
            dataspace: Some(second_dataspace.as_u64()),
            limit: Some(0),
            ..SpaceDirectoryManifestQuery::default()
        },
    )
    .await;
    assert_eq!(json["total"].as_u64(), Some(1));
    let manifests = json["manifests"].as_array().unwrap();
    assert_eq!(manifests.len(), 1,);
    assert_eq!(
        manifests[0]["dataspace_id"].as_u64(),
        Some(second_dataspace.as_u64())
    );
    assert_eq!(manifests[0]["status"].as_str(), Some("Active"));
    assert_eq!(
        manifests[0]["accounts"][0].as_str(),
        Some(crate::account_literal::display_literal(&account).as_str())
    );
}
#[tokio::test]
async fn handle_v1_space_directory_manifests_keeps_prefilter_total_when_status_and_offset_clear_page()
 {
    let uaid = UniversalAccountId::from_hash(Hash::prehashed([0x57; Hash::LENGTH]));
    let active_dataspace = DataSpaceId::new(7);
    let revoked_dataspace = DataSpaceId::new(8);
    let account = checked_space_directory_account(0xAC);
    let mut bindings = UaidDataspaceBindings::default();
    bindings.bind_account(active_dataspace, account);
    let world = world_with_manifests(
        uaid,
        bindings,
        vec![
            manifest_record(uaid, active_dataspace, ManifestLifecycleFixture::Active(13)),
            manifest_record(
                uaid,
                revoked_dataspace,
                ManifestLifecycleFixture::Revoked {
                    activated: 14,
                    revoked: 15,
                    reason: None,
                },
            ),
        ],
    );
    let catalog = manifest_catalog(&[(active_dataspace, "active"), (revoked_dataspace, "revoked")]);
    let state = manifest_state(world, Some(catalog));
    let json = manifests_json(
        state,
        uaid.to_string(),
        SpaceDirectoryManifestQuery {
            status: Some("Active".to_owned()),
            limit: Some(1),
            offset: Some(1),
            ..SpaceDirectoryManifestQuery::default()
        },
    )
    .await;
    assert_eq!(json["total"].as_u64(), Some(2));
    assert_eq!(json["manifests"].as_array().unwrap().len(), 0,);
}
