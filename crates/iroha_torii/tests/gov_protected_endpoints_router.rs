//! Router-level tests for protected-namespaces endpoints.
#![allow(clippy::redundant_closure_for_method_calls)]
#![cfg(all(feature = "app_api", feature = "ws_integration_tests"))]
#![allow(unexpected_cfgs)]
use crate::gov_protected_endpoints::{drafted_instruction, governed_chain, protected, unset};
use axum::{Router, body::Body, routing::get};
use http_body_util::BodyExt as _;
use iroha_data_model::transaction::{FeePaymentIntent, TransactionBuilder};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};
use norito::{json, json::Value};
use tower::ServiceExt as _; // for Router::oneshot
async fn call(app: &Router, method: &str, body: Body) -> Value {
    let request = http::Request::builder()
        .method(method)
        .uri("/v1/gov/protected-namespaces")
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(body)
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), http::StatusCode::OK, "{method}");
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    json::from_slice(&bytes).unwrap()
}
#[tokio::test]
async fn protected_namespaces_endpoints_work() {
    let mut chain = governed_chain();
    let state = chain.state().clone();
    // Wire routes for GET and POST
    let app = Router::new().route(
        "/v1/gov/protected-namespaces",
        get({
            let state = state.clone();
            move || async move { iroha_torii::handle_gov_protected_get(state).await }
        })
        .post({
            let state = state.clone();
            move |req: iroha_torii::NoritoJson<iroha_torii::ProtectedNamespacesDto>| {
                let state = state.clone();
                async move {
                    iroha_torii::handle_gov_protected_set(
                        state,
                        iroha_torii::MaybeTelemetry::disabled(),
                        req,
                    )
                    .await
                }
            }
        }),
    );
    assert_eq!(call(&app, "GET", Body::empty()).await, unset());
    // Without `authority` the caller builds its own transaction from the drafted instruction.
    let request = json::to_string(&json!({ "namespaces": ["apps", "system"] })).unwrap();
    let draft = call(&app, "POST", Body::from(request)).await;
    let instruction = drafted_instruction(&draft);
    assert_eq!(draft["signable_transaction_b64"], Value::Null);
    assert_eq!(state.committed_height(), 1);
    assert_eq!(call(&app, "GET", Body::empty()).await, unset());
    let transaction = TransactionBuilder::new(
        chain.network_id(),
        ALICE_ID.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([instruction])
    .sign(ALICE_KEYPAIR.private_key());
    assert_eq!(chain.commit(vec![transaction]), vec![true]);
    assert_eq!(call(&app, "GET", Body::empty()).await, protected());
}
