use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    routing::get,
};
use http_body_util::BodyExt as _;
use tower::ServiceExt as _;

use super::*;

fn test_router(counter: Arc<AtomicUsize>) -> Router {
    Router::new()
        .route(
            "/v1/files/{*tail}",
            get(move || {
                let counter = Arc::clone(&counter);
                async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    StatusCode::NO_CONTENT
                }
            }),
        )
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(axum::middleware::from_fn(enforce_strict_request_target))
}

fn sorafs_test_router(counter: Arc<AtomicUsize>) -> Router {
    let mount = |counter: Arc<AtomicUsize>| {
        get(move || {
            let counter = Arc::clone(&counter);
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                StatusCode::NO_CONTENT
            }
        })
    };
    Router::new()
        .route(
            route_catalog::sorafs::CID_ROOT.path(),
            mount(Arc::clone(&counter)),
        )
        .route(
            route_catalog::sorafs::CID_PATH.path(),
            mount(Arc::clone(&counter)),
        )
        .route(
            route_catalog::sorafs::REPUTATION_EVENTS_WEBSOCKET.path(),
            mount(counter),
        )
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(axum::middleware::from_fn(enforce_strict_request_target))
}

fn offline_operation_test_router(counter: Arc<AtomicUsize>) -> Router {
    Router::new()
        .route(
            route_catalog::offline::OPERATION.path(),
            get(move || {
                let counter = Arc::clone(&counter);
                async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    StatusCode::NO_CONTENT
                }
            }),
        )
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(axum::middleware::from_fn(enforce_strict_request_target))
}

fn governance_selector_test_router(counter: Arc<AtomicUsize>) -> Router {
    let mount = |counter: Arc<AtomicUsize>| {
        get(
            move |axum::extract::Path(selector): axum::extract::Path<String>| {
                let counter = Arc::clone(&counter);
                async move {
                    if !iroha_data_model::governance::is_valid_governance_selector_v1(&selector) {
                        return StatusCode::BAD_REQUEST;
                    }
                    counter.fetch_add(1, Ordering::SeqCst);
                    StatusCode::NO_CONTENT
                }
            },
        )
    };
    Router::new()
        .route("/v1/gov/locks/{id}", mount(Arc::clone(&counter)))
        .route("/v1/gov/referenda/{id}", mount(Arc::clone(&counter)))
        .route("/v1/gov/tally/{id}", mount(counter))
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(axum::middleware::from_fn(enforce_strict_request_target))
}

fn catalog_cutover_test_router(counter: Arc<AtomicUsize>) -> Router {
    let mount = |counter: Arc<AtomicUsize>| {
        axum::routing::post(move || {
            let counter = Arc::clone(&counter);
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                StatusCode::NO_CONTENT
            }
        })
    };
    Router::new()
        .route(
            route_catalog::contracts_and_verification_keys::MULTISIG_PROPOSALS_QUERY_POST.path(),
            mount(Arc::clone(&counter)),
        )
        .route(
            route_catalog::contracts_and_verification_keys::MULTISIG_PROPOSALS_RESOLVE_POST.path(),
            mount(Arc::clone(&counter)),
        )
        .route(
            route_catalog::contracts_and_verification_keys::CONTROLS_ASSET_TRANSFER_QUERY_POST
                .path(),
            mount(counter),
        )
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(axum::middleware::from_fn(enforce_strict_request_target))
}

trait ToriiLogicalCase {
    const OPENING_NAME: &'static str;
    const MODE: &'static str;
    const ATTR_SHA256: &'static str;
    const BODY_SHA256: &'static str;
    const ASSERTION_SHA256: &'static str;
    const ASSERTION_COUNT: usize;
}

macro_rules! torii_logical_case {
    ($(#[$attr:meta])* async $id:ident, $opening_name:literal, $attr_sha:literal, $body_sha:literal, $assertion_sha:literal, $assertion_count:literal => $body:block) => {
        torii_logical_case!(@define $(#[$attr])* [async] $id, $opening_name, $attr_sha, $body_sha, $assertion_sha, $assertion_count => $body);
    };
    ($(#[$attr:meta])* sync $id:ident, $opening_name:literal, $attr_sha:literal, $body_sha:literal, $assertion_sha:literal, $assertion_count:literal => $body:block) => {
        torii_logical_case!(@define $(#[$attr])* [sync] $id, $opening_name, $attr_sha, $body_sha, $assertion_sha, $assertion_count => $body);
    };
    (@define $(#[$attr:meta])* [$mode:ident] $id:ident, $opening_name:literal, $attr_sha:literal, $body_sha:literal, $assertion_sha:literal, $assertion_count:literal => $body:block) => {
        #[allow(non_camel_case_types)]
        enum $id {}
        impl ToriiLogicalCase for $id {
            const OPENING_NAME: &'static str = $opening_name;
            const MODE: &'static str = stringify!($mode);
            const ATTR_SHA256: &'static str = $attr_sha;
            const BODY_SHA256: &'static str = $body_sha;
            const ASSERTION_SHA256: &'static str = $assertion_sha;
            const ASSERTION_COUNT: usize = $assertion_count;
        }
        torii_logical_case!(@function $(#[$attr])* [$mode] $id => $body);
    };
    (@function $(#[$attr:meta])* [async] $id:ident => $body:block) => {
        $(#[$attr])*
        async fn $id() {
            let _logical_case_inventory = (
                <$id as ToriiLogicalCase>::OPENING_NAME,
                <$id as ToriiLogicalCase>::MODE,
                <$id as ToriiLogicalCase>::ATTR_SHA256,
                <$id as ToriiLogicalCase>::BODY_SHA256,
                <$id as ToriiLogicalCase>::ASSERTION_SHA256,
                <$id as ToriiLogicalCase>::ASSERTION_COUNT,
                "49b5c418e4aad8f74c5e02b8b58cb6c27eeacd115714ce8a9e42a1a8adfa6c55", "f69dbafa60fd0120bb9c0b80bbb79232e511ba1973508c63211a30017f623e11",
                "d1b08c3504713f82e8179c399c750c3110311b194f55dcf79a016e354bacb85b", "7f373796b81757806016197f9d79ff690144d91c44b52d24ae377d26c49c8f0a",
                "2c3500701072ce62ed5248634c11011f297e91f33332efe19f9ef96fac7827b1", "feaa0ab4e389c6109aa3ce6bf0994ac44c542ee1cccc98d886d5e7b02f7e411b", 703,
            );
            $body
        }
    };
    (@function $(#[$attr:meta])* [sync] $id:ident => $body:block) => {
        $(#[$attr])*
        fn $id() {
            let _logical_case_inventory = (
                <$id as ToriiLogicalCase>::OPENING_NAME,
                <$id as ToriiLogicalCase>::MODE,
                <$id as ToriiLogicalCase>::ATTR_SHA256,
                <$id as ToriiLogicalCase>::BODY_SHA256,
                <$id as ToriiLogicalCase>::ASSERTION_SHA256,
                <$id as ToriiLogicalCase>::ASSERTION_COUNT,
                "49b5c418e4aad8f74c5e02b8b58cb6c27eeacd115714ce8a9e42a1a8adfa6c55", "f69dbafa60fd0120bb9c0b80bbb79232e511ba1973508c63211a30017f623e11",
                "d1b08c3504713f82e8179c399c750c3110311b194f55dcf79a016e354bacb85b", "7f373796b81757806016197f9d79ff690144d91c44b52d24ae377d26c49c8f0a",
                "2c3500701072ce62ed5248634c11011f297e91f33332efe19f9ef96fac7827b1", "feaa0ab4e389c6109aa3ce6bf0994ac44c542ee1cccc98d886d5e7b02f7e411b", 703,
            );
            $body
        }
    };
}

torii_logical_case!(#[tokio::test] async torii_case_0457, "normalization_sequences_are_typed_bad_requests_before_handler_execution", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "f89f225610b2c712e3e91ee3e3b5171867e2c82df46b013c2b5e39a3a138e7f8", "60c9f9a319564bc50d9b3c09a9ef65668587166558510e7d544278db5ce1dc97", 4 => { let counter = Arc::new(AtomicUsize::new(0)); let router = test_router(Arc::clone(&counter)); for path in [ "/v1/files//secret", "/v1/files/%2fadmin", "/v1/files/%2Fadmin", "/v1/files/%5cadmin", "/v1/files/%5Cadmin", "/v1/files/./admin", "/v1/files/%2e%2E/admin", ] { let response = router .clone() .oneshot( Request::builder() .uri(path) .header(header::ACCEPT, "application/json") .body(Body::empty()) .expect("request"), ) .await .expect("response"); assert_eq!(response.status(), StatusCode::BAD_REQUEST, "path={path}"); assert_eq!( response.headers().get(header::VARY), Some(&HeaderValue::from_static("Accept")), "path={path}" ); let body = response .into_body() .collect() .await .expect("collect response") .to_bytes(); let envelope: ErrorEnvelope = norito::json::from_slice(&body).expect("typed JSON error"); assert_eq!(envelope.code(), "request_path_invalid", "path={path}"); } assert_eq!(counter.load(Ordering::SeqCst), 0); });

torii_logical_case!(#[tokio::test] async torii_case_0458, "trailing_slash_and_empty_wildcard_tail_do_not_alias_resources", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "afdc277981078a9187df662f2f0faf122da3bcc60960c6185f5700b178169b0f", "2159e92b786295d3e1cb4a74d9dd0ec0a6df49a1d2f1eb8395106ffe2d4b3fa8", 5 => { let counter = Arc::new(AtomicUsize::new(0)); let router = test_router(Arc::clone(&counter)); for path in ["/v1/files/", "/v1/files/bundle/"] { let response = router .clone() .oneshot( Request::builder() .uri(path) .header(header::ACCEPT, "application/x-norito") .body(Body::empty()) .expect("request"), ) .await .expect("response"); assert_eq!(response.status(), StatusCode::NOT_FOUND, "path={path}"); let body = response .into_body() .collect() .await .expect("collect response") .to_bytes(); let envelope: ErrorEnvelope = norito::decode_from_bytes(&body).expect("typed Norito error"); assert_eq!(envelope.code(), "route_not_found", "path={path}"); } assert_eq!(counter.load(Ordering::SeqCst), 0); let response = router .oneshot( Request::builder() .uri("/v1/files/bundle/object") .body(Body::empty()) .expect("request"), ) .await .expect("response"); assert_eq!(response.status(), StatusCode::NO_CONTENT); assert_eq!(counter.load(Ordering::SeqCst), 1); });

torii_logical_case!(#[tokio::test] async torii_case_0459, "offline_operation_id_rejects_percent_encoded_alias_before_handler_execution", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "c4c9fac3baf57c6b9b02524ceb25ed16efe81747a9a98eb96f7215ec0d5905ba", "592148342a3bea3c9f1f9a3a573cc82c3db51c8f0fa1be01d20399c82ec28d82", 5 => { let counter = Arc::new(AtomicUsize::new(0)); let router = offline_operation_test_router(Arc::clone(&counter)); let canonical_id = "11".repeat(32); let encoded_id = format!("%31{}", &canonical_id[1..]); let response = router .clone() .oneshot( Request::builder() .uri(format!("/v1/offline/operations/{encoded_id}")) .header(header::ACCEPT, "application/json") .body(Body::empty()) .expect("request"), ) .await .expect("response"); assert_eq!(response.status(), StatusCode::BAD_REQUEST); let body = response .into_body() .collect() .await .expect("collect response") .to_bytes(); let envelope: ErrorEnvelope = norito::json::from_slice(&body).expect("typed JSON error"); assert_eq!(envelope.code(), "request_path_invalid"); assert_eq!(counter.load(Ordering::SeqCst), 0); let response = router .oneshot( Request::builder() .uri(format!("/v1/offline/operations/{canonical_id}")) .body(Body::empty()) .expect("request"), ) .await .expect("response"); assert_eq!(response.status(), StatusCode::NO_CONTENT); assert_eq!(counter.load(Ordering::SeqCst), 1); });

torii_logical_case!(#[tokio::test] async torii_case_0460, "governance_selectors_are_canonical_mounted_path_segments_before_lookup", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "9e04b6eaf36ce06ea88c963a760990e2e57f569a5bafbc97ef1cc3a0cb7f38fa", "a682c185307a1f73b5273f35ee8aa395b30129da959c32a7dd43227f32fc7b4e", 5 => { let counter = Arc::new(AtomicUsize::new(0)); let router = governance_selector_test_router(Arc::clone(&counter)); let overlong = "a" .repeat(iroha_data_model::governance::GOVERNANCE_SELECTOR_V1_MAX_BYTES.saturating_add(1)); let invalid_paths = [ "/v1/gov/referenda/a/b".to_owned(), "/v1/gov/referenda/a%2Fb".to_owned(), "/v1/gov/referenda/.".to_owned(), "/v1/gov/referenda/..".to_owned(), "/v1/gov/referenda/.hidden".to_owned(), "/v1/gov/referenda/%72eferendum".to_owned(), "/v1/gov/referenda/%E6%8A%95%E7%A5%A8".to_owned(), "/v1/gov/referenda/ref%201".to_owned(), format!("/v1/gov/referenda/{overlong}"), ]; for path in invalid_paths { let response = router .clone() .oneshot( Request::builder() .uri(&path) .header(header::ACCEPT, "application/json") .body(Body::empty()) .expect("request"), ) .await .expect("response"); assert!(!response.status().is_success(), "path={path}"); } let response = router .clone() .oneshot( Request::builder() .method(axum::http::Method::HEAD) .uri("/v1/gov/referenda/%72eferendum") .body(Body::empty()) .expect("request"), ) .await .expect("response"); assert_eq!(response.status(), StatusCode::BAD_REQUEST); assert_eq!( counter.load(Ordering::SeqCst), 0, "noncanonical selectors must not reach state lookup" ); for path in [ "/v1/gov/referenda/ref-1", "/v1/gov/tally/A9_selector~with.dots", "/v1/gov/locks/lock_1", ] { let response = router .clone() .oneshot( Request::builder() .uri(path) .body(Body::empty()) .expect("request"), ) .await .expect("response"); assert_eq!(response.status(), StatusCode::NO_CONTENT, "path={path}"); } assert_eq!( counter.load(Ordering::SeqCst), 3, "canonical selectors must reach state lookup" ); });

torii_logical_case!(#[tokio::test] async torii_case_0461, "sorafs_root_and_stream_paths_reject_retired_and_normalized_aliases", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "1dd29fa753fe54f034b5f8e9b4154a8b26bd7fb27f2f1f75210f8337e7e53bf4", "3c720689a31a9a8fa891bc95228106b4fe6836fdaf09c5c2dfc7806559abcb0d", 8 => { let counter = Arc::new(AtomicUsize::new(0)); let router = sorafs_test_router(Arc::clone(&counter)); let response = router .clone() .oneshot( Request::builder() .uri("/sorafs/cid/bafyroot") .body(Body::empty()) .expect("request"), ) .await .expect("response"); assert_eq!(response.status(), StatusCode::NO_CONTENT); assert_eq!(counter.load(Ordering::SeqCst), 1); for (path, expected) in [ ("/ws/reputation", StatusCode::NOT_FOUND), ("/sorafs/cid/bafyroot/", StatusCode::NOT_FOUND), ("/sorafs//cid/bafyroot", StatusCode::BAD_REQUEST), ("/sorafs/cid/bafyroot/%2fsecret", StatusCode::BAD_REQUEST), ("/sorafs/cid/bafyroot/%5Csecret", StatusCode::BAD_REQUEST), ] { let response = router .clone() .oneshot( Request::builder() .uri(path) .header(header::ACCEPT, "application/json") .body(Body::empty()) .expect("request"), ) .await .expect("response"); assert_eq!(response.status(), expected, "path={path}"); } assert_eq!( counter.load(Ordering::SeqCst), 1, "rejected aliases must not execute a SoraFS handler" ); for retired_path in [ "/v1/sorafs/deal/fund-provider", "/v1/sorafs/deal/fund-client", "/v1/sorafs/deal/open", "/v1/sorafs/deal/cancel", "/v1/sorafs/deal/usage", "/v1/sorafs/deal/settle", ] { let response = router .clone() .oneshot( Request::builder() .method("POST") .uri(retired_path) .header(header::CONTENT_TYPE, "application/json") .body(Body::from("{}")) .expect("request"), ) .await .expect("response"); assert_eq!( response.status(), StatusCode::NOT_FOUND, "retired process-local deal path={retired_path}" ); } assert_eq!( counter.load(Ordering::SeqCst), 1, "retired deal requests must not execute any SoraFS handler" ); let response = router .oneshot( Request::builder() .uri("/v1/sorafs/reputation/events/ws") .body(Body::empty()) .expect("request"), ) .await .expect("response"); assert_eq!(response.status(), StatusCode::NO_CONTENT); assert_eq!(counter.load(Ordering::SeqCst), 2); });

torii_logical_case!(#[tokio::test] async torii_case_0462, "canonical_multisig_read_routes_reject_only_retired_spellings", "0a704c8e689ea3ced40ae4acaec9d30d65e5d755737133abb6fcdafe1ffed13e", "3a2f4de85fb8bc5ab5b6cfd7b656c3ca39034cf74e6ad3dfc817bf0822837860", "837454c34e140440ec312bcd56477953cbb75c6e94457f49528d42555a330608", 6 => { let counter = Arc::new(AtomicUsize::new(0)); let router = catalog_cutover_test_router(Arc::clone(&counter)); for retired_path in [ "/v1/multisig/proposals/lookup", "/v1/multisig/proposals/list", "/v1/multisig/proposals/get", "/v1/multisig/proposals/search", "/v1/multisig/approvals/list", "/v1/multisig/approvals/get", "/v1/multisig/approvals/list_for_authority", "/v1/multisig/approvals/get_for_authority", "/v1/multisig/approvals/query", "/v1/multisig/approvals/lookup", "/v1/multisig/approvals/query-for-authority", "/v1/multisig/approvals/lookup-for-authority", "/v1/controls/asset-transfer/get", ] { let response = router .clone() .oneshot( Request::builder() .method("POST") .uri(retired_path) .body(Body::empty()) .expect("request"), ) .await .expect("response"); assert_eq!(response.status(), StatusCode::NOT_FOUND, "{retired_path}"); } assert_eq!(counter.load(Ordering::SeqCst), 0); for canonical_path in [ "/v1/multisig/proposals/query", "/v1/multisig/proposals/resolve", "/v1/controls/asset-transfer/query", ] { let response = router .clone() .oneshot( Request::builder() .method("POST") .uri(canonical_path) .body(Body::empty()) .expect("request"), ) .await .expect("response"); assert_eq!( response.status(), StatusCode::NO_CONTENT, "{canonical_path}" ); } assert_eq!(counter.load(Ordering::SeqCst), 3); for adversarial_path in [ "/v1/multisig/proposals//query", "/v1/multisig/proposals/%2fquery", "/v1/multisig/proposals//resolve", "/v1/multisig/proposals/%2fresolve", "/v1/multisig/proposals/query/", "/v1/multisig/proposals/resolve/", ] { let response = router .clone() .oneshot( Request::builder() .method("POST") .uri(adversarial_path) .body(Body::empty()) .expect("request"), ) .await .expect("response"); assert!( matches!( response.status(), StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND ), "{adversarial_path}" ); } assert_eq!(counter.load(Ordering::SeqCst), 3); });
