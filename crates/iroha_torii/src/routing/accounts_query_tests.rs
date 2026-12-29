use super::*;
use axum::http::StatusCode;
use http_body_util::BodyExt as _;
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};
use iroha_crypto::Algorithm;
use iroha_data_model::prelude as dm;
use std::sync::Arc;
fn checked_accounts_query_authority(seed: u8) -> dm::AccountId {
    dm::AccountId::new(
        checked_routing_fixture_keypair(seed, Algorithm::Ed25519, "accounts query test fixture")
            .public_key()
            .clone(),
    )
}
fn accounts_alias_fixture() -> (Arc<CoreState>, dm::AccountId, String) {
    let domain_id = DomainId::try_new("aliases", "universal").unwrap();
    let authority = checked_accounts_query_authority(0xB6);
    let account_id = checked_accounts_query_authority(0xB7);
    let alias = dm::AccountAlias::new(
        "primary".parse().unwrap(),
        Some(iroha_data_model::account::rekey::AccountAliasDomain::new(
            domain_id.name().clone(),
        )),
        iroha_data_model::nexus::DataSpaceId::UNIVERSAL,
    );
    let state = Arc::new(State::new_for_testing(
        World::with(
            [dm::Domain::new(domain_id).build(&authority)],
            [
                dm::Account::new(authority.clone()).build(&authority),
                dm::Account::new(account_id.clone()).build(&account_id),
            ],
            [],
        ),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ));
    let alias = alias
        .to_literal(&state.nexus_snapshot().dataspace_catalog)
        .unwrap();
    bind_account_alias_for_test(&state, &account_id, &alias);
    (state, account_id, alias)
}
fn account_ids_from_json(doc: &Value) -> Vec<String> {
    doc["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["id"].as_str().map(str::to_owned))
        .collect()
}
async fn account_query_ids(state: Arc<CoreState>, literal: String) -> Result<Vec<String>> {
    let response = handle_v1_accounts_query(
        state,
        crate::utils::extractors::NoritoJson(crate::filter::QueryEnvelope {
            filter: Some(crate::filter::FilterExpr::Eq(
                crate::filter::FieldPath("id".to_owned()),
                Value::String(literal),
            )),
            pagination: crate::filter::Pagination {
                limit: Some(8),
                offset: 0,
            },
            ..Default::default()
        }),
        crate::routing::MaybeTelemetry::for_tests(),
    )
    .await?
    .into_response();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    Ok(account_ids_from_json(
        &norito::json::from_slice(&body).unwrap(),
    ))
}
#[tokio::test]
async fn accounts_query_streams_without_sort() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let domain_id: dm::DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let exec_authority = checked_accounts_query_authority(0xB0);
    let exec_id = exec_authority.clone();
    let domain = dm::Domain::new(domain_id.clone()).build(&exec_authority);
    let mut accounts = vec![dm::Account::new(exec_id.account().clone()).build(&exec_authority)];
    for seed in 0xB1..=0xB5 {
        let authority = checked_accounts_query_authority(seed);
        let account_id = authority.clone();
        accounts.push(dm::Account::new(account_id.account().clone()).build(&authority));
    }
    let state = Arc::new(State::new_for_testing(
        World::with([domain], accounts, []),
        kura,
        query,
    ));
    let env = crate::filter::QueryEnvelope {
        pagination: crate::filter::Pagination {
            limit: Some(2),
            offset: 0,
        },
        fetch_size: Some(2),
        count_mode: Some("exact".to_owned()),
        ..Default::default()
    };
    let resp = handle_v1_accounts_query(
        state,
        crate::utils::extractors::NoritoJson(env),
        crate::routing::MaybeTelemetry::for_tests(),
    )
    .await
    .unwrap()
    .into_response();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let doc: norito::json::Value = norito::json::from_slice(&body).unwrap();
    assert_eq!(doc["items"].as_array().unwrap().len(), 2);
    assert_eq!(doc["total"].as_u64(), Some(4));
}
#[tokio::test]
async fn accounts_list_and_query_filters_resolve_aliases_to_canonical_i105_ids() {
    let (state, account_id, alias) = accounts_alias_fixture();
    let expected = account_id.account().to_string();
    for literal in [alias.clone(), expected.clone()] {
        let ids = account_query_ids(Arc::clone(&state), literal)
            .await
            .unwrap();
        assert!(ids.iter().any(|id| id == &expected));
        assert!(ids.iter().all(|id| !id.contains('@')));
    }
    let noncanonical = expected.replacen("sora", "ｓｏｒａ", 1);
    assert!(
        account_query_ids(Arc::clone(&state), noncanonical)
            .await
            .is_err()
    );

    let filter = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("id".to_owned()),
        Value::String(alias),
    );
    let response = handle_v1_accounts(
        state,
        crate::NoritoQuery(ListFilterParams {
            filter: Some(
                norito::json::to_string(&norito::json::to_value(&filter).unwrap()).unwrap(),
            ),
            limit: Some(8),
            offset: 0,
            sort: None,
            count_mode: None,
        }),
        crate::routing::MaybeTelemetry::for_tests(),
    )
    .await
    .unwrap()
    .into_response();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let ids = account_ids_from_json(&norito::json::from_slice(&body).unwrap());
    assert!(ids.iter().any(|id| id == &expected));
    assert!(ids.iter().all(|id| !id.contains('@')));
}
#[tokio::test]
async fn accounts_query_aggregate_groups_by_primary_alias_domain() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let domain_id: dm::DomainId = DomainId::try_new("aggregate-aliases", "universal").unwrap();
    let exec_authority = checked_accounts_query_authority(0xBA);
    let exec_id = exec_authority.clone();
    let domain = dm::Domain::new(domain_id).build(&exec_authority);
    let hbl_authority = checked_accounts_query_authority(0xBB);
    let hbl_id = hbl_authority.clone();
    let ubl_authority = checked_accounts_query_authority(0xBC);
    let ubl_id = ubl_authority.clone();
    let state = Arc::new(State::new_for_testing(
        World::with(
            [domain],
            [
                dm::Account::new(exec_id.account().clone()).build(&exec_authority),
                dm::Account::new(hbl_id.account().clone()).build(&hbl_authority),
                dm::Account::new(ubl_id.account().clone()).build(&ubl_authority),
            ],
            [],
        ),
        kura,
        query,
    ));
    bind_account_alias_for_test(&state, &hbl_id, "alice@hbl.universal");
    bind_account_alias_for_test(&state, &ubl_id, "bob@ubl.universal");
    let env = crate::filter::QueryEnvelope {
        filter: Some(crate::filter::FilterExpr::In(
            crate::filter::FieldPath("primary_alias_domain".into()),
            vec![
                norito::json::Value::from("hbl.universal"),
                norito::json::Value::from("ubl.universal"),
            ],
        )),
        aggregate: Some(crate::filter::AggregateSpec {
            group_by: vec![crate::filter::FieldPath("primary_alias_domain".into())],
            metrics: vec![
                crate::filter::AggregateMetric {
                    alias: "row_count".into(),
                    r#fn: crate::filter::AggregateFn::Count,
                    field: None,
                },
                crate::filter::AggregateMetric {
                    alias: "user_count".into(),
                    r#fn: crate::filter::AggregateFn::DistinctCount,
                    field: Some(crate::filter::FieldPath("id".into())),
                },
            ],
            having: None,
        }),
        sort: vec![crate::filter::SortKey {
            key: crate::filter::FieldPath("primary_alias_domain".into()),
            order: crate::filter::Order::Asc,
        }],
        pagination: crate::filter::Pagination {
            limit: Some(8),
            offset: 0,
        },
        count_mode: Some("exact".to_owned()),
        ..Default::default()
    };
    let response = handle_v1_accounts_query(
        state,
        crate::utils::extractors::NoritoJson(env),
        crate::routing::MaybeTelemetry::for_tests(),
    )
    .await
    .unwrap()
    .into_response();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let doc: norito::json::Value = norito::json::from_slice(&body).unwrap();
    assert_eq!(doc["total"].as_u64(), Some(2));
    assert!(doc["indexed_height"].as_u64().is_some());
    assert!(doc["indexed_block_hash"].is_string() || doc["indexed_block_hash"].is_null());
    let items = doc["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(
        items[0]["primary_alias_domain"].as_str(),
        Some("hbl.universal")
    );
    assert_eq!(items[0]["row_count"].as_u64(), Some(1));
    assert_eq!(items[0]["user_count"].as_u64(), Some(1));
    assert_eq!(
        items[1]["primary_alias_domain"].as_str(),
        Some("ubl.universal")
    );
    assert_eq!(items[1]["row_count"].as_u64(), Some(1));
    assert_eq!(items[1]["user_count"].as_u64(), Some(1));
}
