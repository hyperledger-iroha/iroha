use axum::{
    Extension,
    body::Body,
    http::{Request, StatusCode, header},
};
use iroha_torii_shared::route_catalog::{
    ApiSurface, EnabledFeatures, HttpMethod, Listener, RouteDescriptor, RouteProjections,
};
use tower::ServiceExt as _;

use super::*;

const ITEM: RouteDescriptor = RouteDescriptor::new(
    "test.item.read",
    HttpMethod::Get,
    "/v1/tests/items/{item_id}",
    ApiSurface::Public,
    Listener::Torii,
)
.with_projections(RouteProjections::OPENAPI_AND_SDK)
.with_implicit_head(true);
const CORS_ITEM: RouteDescriptor = RouteDescriptor::new(
    "test.cors_item.read",
    HttpMethod::Get,
    "/v1/tests/cors-items/{item_id}",
    ApiSurface::Public,
    Listener::Torii,
)
.with_implicit_head(true)
.with_cors_options(true);

async fn metadata_handler(Extension(metadata): Extension<MatchedRouteMetadata>) -> Response {
    assert_eq!(metadata.stable_route_id(), "test.item.read");
    assert_eq!(metadata.path_template(), "/v1/tests/items/{item_id}");
    StatusCode::NO_CONTENT.into_response()
}

#[test]
fn gateway_metrics_use_only_cataloged_bounded_labels() {
    let car = MatchedRouteMetadata::from_descriptor(route_catalog::sorafs::STORAGE_CAR);
    let labels = sorafs_gateway_request_metric_labels(&car, "GET").expect("gateway metric route");
    assert_eq!(labels.endpoint, route_catalog::sorafs::STORAGE_CAR.path());
    assert_eq!(labels.method, "GET");
    assert_eq!(labels.variant, "car");
    assert_eq!(labels.chunker, "unknown");
    assert_eq!(labels.profile, "unknown");

    let proof = MatchedRouteMetadata::from_descriptor(route_catalog::sorafs::PROOF_STREAM);
    let labels = sorafs_gateway_request_metric_labels(&proof, "POST").expect("proof metric route");
    assert_eq!(labels.variant, "proof_stream");
    assert_eq!(labels.chunker, "none");
    assert_eq!(
        labels.profile,
        sorafs_manifest::gateway_fixture::SORAFS_GATEWAY_PROFILE_VERSION
    );

    let unrelated = MatchedRouteMetadata::from_descriptor(ITEM);
    assert!(sorafs_gateway_request_metric_labels(&unrelated, "GET").is_none());
}

#[tokio::test]
async fn concrete_identifier_and_cursor_never_enter_matched_route_metadata() {
    let mut builder = RouterBuilder::new((), RouteCatalog::new(&[ITEM]), EnabledFeatures::none())
        .expect("valid test catalog");
    builder.route(&ITEM, catalog_get(metadata_handler));
    let (router, manifest) = builder.finish().expect("complete test router");
    let router = router
        .layer(axum::middleware::from_fn_with_state(
            manifest.route_index(),
            attach_matched_route_metadata,
        ))
        .with_state(());

    let response = router
        .oneshot(
            Request::builder()
                .uri("/v1/tests/items/customer-secret?cursor=eyJzbmFwc2hvdCI6MTIzfQ")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let metadata = response
        .extensions()
        .get::<MatchedRouteMetadata>()
        .expect("response route metadata");
    assert_eq!(metadata.stable_route_id(), "test.item.read");
    assert_eq!(metadata.path_template(), "/v1/tests/items/{item_id}");
    assert!(!metadata.path_template().contains("customer-secret"));
    assert!(!metadata.path_template().contains("cursor"));
}

#[test]
fn uncataloged_resolution_keeps_only_axum_template() {
    let builder = RouterBuilder::new((), RouteCatalog::new(&[ITEM]), EnabledFeatures::none())
        .expect("valid test catalog");
    let errors = builder.finish().expect_err("missing mount must fail");
    assert_eq!(
        errors,
        vec![
            crate::router::builder::RouterAssemblyError::MissingRegistrations(vec![
                "test.item.read"
            ])
        ]
    );
}

#[tokio::test]
async fn cors_cannot_create_undeclared_options_routes() {
    use http_body_util::BodyExt as _;
    use tower_http::cors::{Any, CorsLayer};

    let mut builder = RouterBuilder::new(
        (),
        RouteCatalog::new(&[ITEM, CORS_ITEM]),
        EnabledFeatures::none(),
    )
    .expect("valid test catalog");
    builder.route(&ITEM, catalog_get(|| async { StatusCode::NO_CONTENT }));
    builder.route(&CORS_ITEM, catalog_get(|| async { StatusCode::NO_CONTENT }));
    let (router, manifest) = builder.finish().expect("complete test router");
    let router = router
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods([axum::http::Method::GET]),
        )
        .layer(axum::middleware::from_fn(enforce_cataloged_cors_preflight))
        .layer(axum::middleware::from_fn_with_state(
            manifest.route_index(),
            attach_matched_route_metadata,
        ))
        .with_state(());

    let preflight = |path: &'static str| {
        Request::builder()
            .method(axum::http::Method::OPTIONS)
            .uri(path)
            .header(header::ORIGIN, "https://wallet.example")
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())
            .expect("preflight")
    };

    let response = router
        .clone()
        .oneshot(preflight("/v1/tests/items/secret"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    let body = response
        .into_body()
        .collect()
        .await
        .expect("collect response")
        .to_bytes();
    let envelope: ErrorEnvelope = norito::json::from_slice(&body).expect("typed error envelope");
    assert_eq!(envelope.code(), "method_not_allowed");

    let response = router
        .clone()
        .oneshot(preflight("/v1/tests/cors-items/secret"))
        .await
        .expect("response");
    assert!(response.status().is_success());
    assert!(
        response
            .headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN)
    );

    let response = router
        .oneshot(preflight("/v1/tests/unknown/secret"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}
