//! Real account signatures, admission and finality for read-only repair planning.
use super::*;
use crate::{
    router::builder::{RouterBuilder, catalog_post},
    tests_runtime_handlers::{
        app_auth_test_guard, mk_app_state_for_tests, signed_network_app_headers,
    },
};
use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit},
    http::{Method, Request, Uri, header},
};
use iroha_core::{
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::AccountId,
    isi::{InstructionBox, Log},
    level::Level,
};
use iroha_torii_shared::route_catalog::{EnabledFeatures, RouteCatalog, sorafs::REPAIR_PLAN};
use std::sync::Arc;
use tower::ServiceExt as _;

fn router(app: SharedAppState) -> Router {
    let mut builder = RouterBuilder::new(
        app.clone(),
        RouteCatalog::new(&[REPAIR_PLAN]),
        EnabledFeatures::new(&["app_api"]),
    )
    .unwrap();
    builder.route(
        &REPAIR_PLAN,
        catalog_post(plan_recovery)
            .layer(DefaultBodyLimit::max(4096))
            .authenticated_canonical_account_body(app.clone(), 4096),
    );
    let (router, manifest) = builder.finish().unwrap();
    router
        .layer(axum::middleware::from_fn(crate::capture_response_format))
        .layer(axum::middleware::from_fn(
            crate::enforce_typed_error_contract,
        ))
        .layer(axum::middleware::from_fn_with_state(
            manifest.route_index(),
            crate::attach_matched_route_metadata,
        ))
        .layer(axum::middleware::from_fn(
            crate::enforce_catalog_private_no_store,
        ))
        .with_state(app)
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repair_plan_requires_a_signed_ticket_and_eligible_issuer() {
    let _guard = app_auth_test_guard(crate::app_auth::CanonicalRequestAuthConfig::default());
    let signer = KeyPair::from_seed(vec![0xBB; 32], Algorithm::Ed25519);
    let account = AccountId::new(signer.public_key().clone());
    let mut config = TestChainConfig::new(World::new(), 1_000);
    config.genesis_key = signer.clone();
    let mut chain = CertifiedTestChain::start(config).unwrap();
    let clock = KeyPair::from_seed(vec![0xCC; 32], Algorithm::Ed25519);
    let log: InstructionBox = Log::new(Level::INFO, "certify recovery view".into()).into();
    let signed = chain.sign(&clock, [log], 1_001);
    assert_eq!(chain.commit(vec![signed]), vec![true]);
    let height = chain.height();
    let mut app = mk_app_state_for_tests();
    let state = Arc::get_mut(&mut app).unwrap();
    state.state = Arc::clone(chain.state());
    state.kura = Arc::clone(chain.kura());
    state.chain_id = Arc::new(chain.state().chain_id_ref().clone());
    state.signed_query_admission = Arc::new(
        crate::routing::SignedQueryAdmission::new(
            chain.network_id(),
            std::time::Duration::from_secs(1),
            std::time::Duration::from_secs(120),
            std::num::NonZeroUsize::new(1_024).unwrap(),
        )
        .expect("recovery plan query admission"),
    );
    let app = router(app);
    let ticket = sorafs_manifest::repair::RepairTicketId("REP-LOST-1".into());
    let exact = norito::encode_canonical(&ticket).unwrap();
    let invalid =
        norito::encode_canonical(&sorafs_manifest::repair::RepairTicketId("invalid".into()))
            .unwrap();
    let request = |bytes: Vec<u8>, signed: bool| {
        let uri: Uri = REPAIR_PLAN.path().parse().unwrap();
        let mut request = Request::builder()
            .method(Method::POST)
            .uri(uri.clone())
            .header(header::CONTENT_TYPE, "application/x-norito")
            .header(header::ACCEPT, "application/x-norito")
            .body(Body::from(bytes.clone()))
            .unwrap();
        if signed {
            request.headers_mut().extend(signed_network_app_headers(
                &chain.network_id(),
                &account,
                &signer,
                &Method::POST,
                &uri,
                &bytes,
            ));
        }
        request.extensions_mut().insert(ConnectInfo(
            "127.0.0.1:15431".parse::<std::net::SocketAddr>().unwrap(),
        ));
        request
    };
    for (bytes, signed, status) in [
        (exact.clone(), false, StatusCode::UNAUTHORIZED),
        (invalid, true, StatusCode::BAD_REQUEST),
        (exact, true, StatusCode::CONFLICT),
        (vec![1], true, StatusCode::BAD_REQUEST),
    ] {
        let response = app.clone().oneshot(request(bytes, signed)).await.unwrap();
        assert_eq!(response.status(), status);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/x-norito"
        );
    }
    assert_eq!(chain.height(), height);
}
