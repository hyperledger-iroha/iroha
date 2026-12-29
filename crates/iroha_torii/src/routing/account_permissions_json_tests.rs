use super::*;
use http_body_util::BodyExt as _;
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};
use iroha_data_model::{
    account::Account, nexus::DataSpaceId, permission::Permissions, prelude::AccountId,
};
use iroha_executor_data_model::permission::{
    account::CanModifyAccountMetadata, nexus::CanPublishSpaceDirectoryManifest,
    parameter::CanSetParameters,
};
use std::sync::Arc;
fn test_state_with_permissions(account_id: &AccountId) -> Arc<CoreState> {
    let account = Account::new(account_id.clone()).build(account_id);
    let role_id: RoleId = "effective-permission-test".parse().unwrap();
    let role = Role::new(role_id.clone(), account_id.clone())
        .add_permission(CanSetParameters)
        .build(account_id);
    let mut world = World::with_assets_and_roles([], [account], [], [], [], [role]);
    world.grant_role_for_tests(account_id.clone(), role_id);
    let mut permissions = Permissions::new();
    permissions.insert(
        CanModifyAccountMetadata {
            account: account_id.clone(),
        }
        .into(),
    );
    permissions.insert(
        CanPublishSpaceDirectoryManifest {
            dataspace: DataSpaceId::new(7),
        }
        .into(),
    );
    world
        .account_permissions_mut_for_testing()
        .insert(account_id.clone(), permissions);
    Arc::new(State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ))
}
#[tokio::test]
async fn account_permissions_handler_preserves_structured_payloads() {
    let authority = AccountId::new(
        checked_routing_fixture_keypair(
            0xA2,
            Algorithm::Ed25519,
            "derive account permissions fixture authority key",
        )
        .public_key()
        .clone(),
    );
    let state = test_state_with_permissions(&authority);
    let authority_literal = authority.to_string();
    let response = handle_v1_account_permissions_with_policy(
        state,
        axum::extract::Path(authority_literal.clone()),
        crate::NoritoQuery(PaginationParams {
            limit: Some(8),
            offset: 0,
            count_mode: None,
        }),
        MaybeTelemetry::disabled(),
    )
    .await
    .unwrap()
    .into_response();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let doc: norito::json::Value = norito::json::from_slice(&body).unwrap();
    let items = doc["items"].as_array().unwrap();
    let metadata_permission = items
        .iter()
        .find(|item| item["name"].as_str() == Some("CanModifyAccountMetadata"))
        .unwrap();
    assert_eq!(
        metadata_permission["payload"]["account"].as_str(),
        Some(authority_literal.as_str())
    );
    let manifest_permission = items
        .iter()
        .find(|item| item["name"].as_str() == Some("CanPublishSpaceDirectoryManifest"))
        .unwrap();
    assert_eq!(
        manifest_permission["payload"]["dataspace"].as_u64(),
        Some(7)
    );
    items
        .iter()
        .find(|item| item["name"].as_str() == Some("CanSetParameters"))
        .unwrap();
}
