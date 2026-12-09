//! Integration tests for GET /v1/zk/vk (list with filters).
#![cfg(feature = "app_api")]
use axum::{Router, routing::get};
use http_body_util::BodyExt as _;
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};
use iroha_data_model::{
    confidential::ConfidentialStatus,
    proof::{VerifyingKeyBox, VerifyingKeyId, VerifyingKeyRecord},
    zk::BackendTag,
};
use std::sync::Arc;
use tower::ServiceExt as _;
fn vk_router<'a>(rows: impl IntoIterator<Item = (&'a str, String, ConfidentialStatus)>) -> Router {
    let mut world = World::new();
    for (i, (backend, name, status)) in rows.into_iter().enumerate() {
        let vk = VerifyingKeyBox::new(backend.into(), vec![u8::try_from(i).unwrap()]);
        let commitment = iroha_core_zk::hash_vk(&vk);
        let mut rec = VerifyingKeyRecord::new(
            1,
            format!("{backend}:{name}"),
            BackendTag::NativePipaRPasta,
            "vesta",
            [u8::try_from(i + 1).unwrap_or(1); 32],
            commitment,
        );
        rec.vk_len = 1;
        rec.key = Some(vk);
        rec.status = status;
        rec.gas_schedule_id = Some("test_schedule".into());
        let id = VerifyingKeyId::new(backend, name);
        world.verifying_keys_mut_for_testing().insert(id, rec);
    }
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new_for_testing(world, kura, query);
    let state = Arc::new(state);
    Router::new().route(
        "/v1/zk/vk",
        get({
            let state = state.clone();
            move |q: iroha_torii::NoritoQuery<iroha_torii::VkListQuery>| async move {
                iroha_torii::handle_list_vk(state, q).await
            }
        }),
    )
}

#[tokio::test]
async fn vk_list_filters_by_backend_and_status() {
    let backend = "pipa-r/pasta";
    let neighbor = "pipa-r/pasta2";
    let app = vk_router(
        [
            (backend, "vk_0", ConfidentialStatus::Active),
            (backend, "vk_1", ConfidentialStatus::Active),
            (backend, "vk_2", ConfidentialStatus::Proposed),
            (neighbor, "vk_0", ConfidentialStatus::Active),
            (neighbor, "vk_1", ConfidentialStatus::Active),
        ]
        .map(|(backend, name, status)| (backend, name.to_owned(), status)),
    );
    // List all
    let req_all = http::Request::builder()
        .method("GET")
        .uri("/v1/zk/vk")
        .body(axum::body::Body::empty())
        .unwrap();
    let resp_all = app.clone().oneshot(req_all).await.unwrap();
    assert_eq!(resp_all.status(), http::StatusCode::OK);
    let v_all: norito::json::Value =
        norito::json::from_slice(&resp_all.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    let arr_all = v_all.as_array().unwrap();
    assert_eq!(arr_all.len(), 5);
    // Filter Proposed
    let req_prop = http::Request::builder()
        .method("GET")
        .uri("/v1/zk/vk?status=Proposed")
        .body(axum::body::Body::empty())
        .unwrap();
    let resp_prop = app.clone().oneshot(req_prop).await.unwrap();
    assert_eq!(resp_prop.status(), http::StatusCode::OK);
    let v_prop: norito::json::Value =
        norito::json::from_slice(&resp_prop.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    let arr_prop = v_prop.as_array().unwrap();
    assert_eq!(arr_prop.len(), 1);

    for (query, expected) in [
        (
            "offset=1&limit=3&order=asc",
            vec![(neighbor, "vk_0"), (backend, "vk_1"), (neighbor, "vk_1")],
        ),
        (
            "offset=1&limit=3&order=desc",
            vec![(neighbor, "vk_1"), (backend, "vk_1"), (neighbor, "vk_0")],
        ),
        (
            "backend=pipa-r%2Fpasta&offset=1&limit=1&order=asc",
            vec![(backend, "vk_1")],
        ),
        (
            "backend=pipa-r%2Fpasta&status=Active&name_contains=vk_&order=desc",
            vec![(backend, "vk_1"), (backend, "vk_0")],
        ),
        ("backend=pipa-r%2Fpasta&name_contains=vk_2&offset=1", vec![]),
        ("backend=pipa-r", vec![]),
    ] {
        let response = app
            .clone()
            .oneshot(
                http::Request::builder()
                    .uri(format!("/v1/zk/vk?ids_only=true&{query}"))
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), http::StatusCode::OK, "{query}");
        let rows: norito::json::Value =
            norito::json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let actual: Vec<_> = rows
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                assert_eq!(row.as_object().unwrap().len(), 2);
                (
                    row.get("backend").unwrap().as_str().unwrap(),
                    row.get("name").unwrap().as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(actual, expected, "{query}");
    }

    for uri in [
        "/v1/zk/vk?status=Unknown",
        "/v1/zk/vk?order=sideways",
        "/v1/zk/vk?limit=0",
        "/v1/zk/vk?limit=1001",
        "/v1/zk/vk?offset=4294967295",
    ] {
        let response = app
            .clone()
            .oneshot(
                http::Request::builder()
                    .method("GET")
                    .uri(uri)
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), http::StatusCode::BAD_REQUEST, "{uri}");
    }
}

#[tokio::test]
async fn vk_list_stops_at_backend_boundaries_across_tree_leaves() {
    let app = vk_router(["p0", "p1", "p2"].into_iter().flat_map(|backend| {
        (0..7).map(move |i| (backend, format!("key-{i:04}"), ConfidentialStatus::Active))
    }));
    for order in ["asc", "desc"] {
        let uri = format!("/v1/zk/vk?backend=p1&order={order}&offset=7&limit=1");
        let response = app
            .clone()
            .oneshot(
                http::Request::builder()
                    .uri(uri)
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), http::StatusCode::OK);
        let rows: norito::json::Value =
            norito::json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(rows.as_array().unwrap().is_empty(), "{order}");
    }
}
