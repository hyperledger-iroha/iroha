use super::*;
use http_body_util::BodyExt as _;
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};
use iroha_crypto::Algorithm;
use iroha_data_model::{Registrable as _, prelude as dm};
use std::sync::Arc;
fn checked_asset_definition_authority(seed: u8) -> dm::AccountId {
    dm::AccountId::new(
        checked_routing_fixture_keypair(seed, Algorithm::Ed25519, "asset definition test fixture")
            .public_key()
            .clone(),
    )
}
fn state_with_asset_definitions() -> Arc<CoreState> {
    let authority = checked_asset_definition_authority(0xC0);
    let domain_id: dm::DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let domain = dm::Domain::new(domain_id.clone()).build(&authority);
    let account = dm::Account::new(authority.clone()).build(&authority);
    let mut cbdc_metadata = dm::Metadata::default();
    cbdc_metadata.insert("rank".parse().unwrap(), 2_u32);
    let cbdc_id = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400dd");
    let cbdc = dm::AssetDefinition::numeric(cbdc_id.clone())
        .with_name("CBDC".to_owned())
        .with_metadata(cbdc_metadata)
        .build(&authority);
    let mut usd_metadata = dm::Metadata::default();
    usd_metadata.insert("rank".parse().unwrap(), 1_u32);
    let usd = dm::AssetDefinition::numeric(test_asset_definition_id_from_hex(
        "550e8400e29b41d4a7164466554400ee",
    ))
    .with_name("USD".to_owned())
    .with_metadata(usd_metadata)
    .build(&authority);
    let state = Arc::new(State::new_for_testing(
        World::with([domain], [account], [cbdc, usd]),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ));
    bind_permanent_asset_alias_for_test(&state, &authority, &cbdc_id, "CBDC#centralbank");
    state
}
async fn response_json(response: impl IntoResponse) -> norito::json::Value {
    let body = response
        .into_response()
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    norito::json::from_slice(&body).unwrap()
}

fn asset_definition_query(
    filter: Option<crate::filter::FilterExpr>,
    sort: Vec<crate::filter::SortKey>,
) -> crate::filter::QueryEnvelope {
    crate::filter::QueryEnvelope {
        filter,
        sort,
        pagination: crate::filter::Pagination {
            limit: Some(8),
            offset: 0,
        },
        ..Default::default()
    }
}

async fn asset_definition_query_json(
    state: Arc<CoreState>,
    query: crate::filter::QueryEnvelope,
) -> norito::json::Value {
    response_json(
        handle_v1_assets_definitions_query(state, crate::utils::extractors::NoritoJson(query))
            .await
            .unwrap(),
    )
    .await
}

#[tokio::test]
async fn assets_definitions_list_exposes_name_and_nullable_alias() {
    let state = state_with_asset_definitions();
    let params = ListFilterParams {
        filter: None,
        limit: Some(8),
        offset: 0,
        sort: Some("name:asc".to_owned()),
        count_mode: Some("exact".to_owned()),
    };
    let doc = response_json(
        handle_v1_assets_definitions(state, crate::NoritoQuery(params))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(doc["total"].as_u64(), Some(2));
    let items = doc["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["name"].as_str(), Some("CBDC"));
    assert_eq!(items[0]["alias"].as_str(), Some("CBDC#centralbank"));
    assert_eq!(items[1]["name"].as_str(), Some("USD"));
    assert!(items[1]["alias"].is_null());
}
#[tokio::test]
async fn assets_definitions_query_filters_name_alias_and_null_alias() {
    let state = state_with_asset_definitions();
    let cases = [
        (
            crate::filter::FilterExpr::Eq(
                crate::filter::FieldPath("name".into()),
                norito::json::Value::from("USD"),
            ),
            "USD",
            None,
        ),
        (
            crate::filter::FilterExpr::Eq(
                crate::filter::FieldPath("alias".into()),
                norito::json::Value::from("CBDC#centralbank"),
            ),
            "CBDC",
            Some("CBDC#centralbank"),
        ),
        (
            crate::filter::FilterExpr::IsNull(crate::filter::FieldPath("alias".into())),
            "USD",
            None,
        ),
    ];
    for (filter, expected_name, expected_alias) in cases {
        let doc = asset_definition_query_json(
            Arc::clone(&state),
            asset_definition_query(Some(filter), Vec::new()),
        )
        .await;
        let items = doc["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["name"].as_str(), Some(expected_name));
        assert_eq!(items[0]["alias"].as_str(), expected_alias);
        assert_eq!(items[0]["alias"].is_null(), expected_alias.is_none());
    }
}
#[tokio::test]
async fn assets_definitions_query_sorts_by_name_alias_and_metadata() {
    let state = state_with_asset_definitions();
    for (field, order) in [
        ("name", crate::filter::Order::Desc),
        ("alias", crate::filter::Order::Asc),
    ] {
        let doc = asset_definition_query_json(
            Arc::clone(&state),
            asset_definition_query(
                None,
                vec![crate::filter::SortKey {
                    key: crate::filter::FieldPath(field.into()),
                    order,
                }],
            ),
        )
        .await;
        let items = doc["items"].as_array().unwrap();
        assert_eq!(items[0]["name"].as_str(), Some("USD"));
        assert_eq!(items[1]["name"].as_str(), Some("CBDC"));
    }
    let metadata_sort = asset_definition_query(
        Some(crate::filter::FilterExpr::Eq(
            crate::filter::FieldPath("metadata.rank".into()),
            norito::json::Value::from(1_u64),
        )),
        vec![crate::filter::SortKey {
            key: crate::filter::FieldPath("metadata.rank".into()),
            order: crate::filter::Order::Asc,
        }],
    );
    let doc = asset_definition_query_json(state, metadata_sort).await;
    let items = doc["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["name"].as_str(), Some("USD"));
}
#[cfg(feature = "app_api")]
#[test]
fn asset_definition_sort_key_orders_alias_binding_bound_at_desc() {
    let authority = checked_asset_definition_authority(0xC1);
    let older = AssetDefinitionListItem {
        definition: dm::AssetDefinition::numeric(test_asset_definition_id_from_hex(
            "550e8400e29b41d4a7164466554400dd",
        ))
        .with_name("CBDC".to_owned())
        .build(&authority),
        id: "older".to_owned(),
        name: "CBDC".to_owned(),
        alias: Some("cbdc#centralbank".to_owned()),
        alias_binding: Some(AssetAliasBindingDto {
            alias: "cbdc#centralbank".to_owned(),
            status: "permanent".to_owned(),
            lease_expiry_ms: None,
            grace_until_ms: None,
            bound_at_ms: 0,
        }),
    };
    let newer = AssetDefinitionListItem {
        definition: dm::AssetDefinition::numeric(test_asset_definition_id_from_hex(
            "550e8400e29b41d4a7164466554400ee",
        ))
        .with_name("USD".to_owned())
        .build(&authority),
        id: "newer".to_owned(),
        name: "USD".to_owned(),
        alias: Some("usd#lease".to_owned()),
        alias_binding: Some(AssetAliasBindingDto {
            alias: "usd#lease".to_owned(),
            status: "leased_active".to_owned(),
            lease_expiry_ms: Some(5_000),
            grace_until_ms: Some(1_328_405_000),
            bound_at_ms: 1_000,
        }),
    };
    let selectors = compile_asset_definition_sort_spec(&[crate::filter::SortKey {
        key: crate::filter::FieldPath("alias_binding.bound_at_ms".into()),
        order: crate::filter::Order::Desc,
    }]);
    let older_key = asset_definition_sort_key(&older, &selectors);
    let newer_key = asset_definition_sort_key(&newer, &selectors);
    assert!(newer_key < older_key);
    let (items, total) = collect_page_streaming(
        vec![(older_key, "older"), (newer_key, "newer")],
        0,
        None,
        None,
    );
    assert_eq!(total, 2);
    assert_eq!(items, vec!["newer", "older"]);
}
