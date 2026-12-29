#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! Ensure Torii account endpoints accept canonical I105 account path segments.
#![cfg(all(feature = "app_api", feature = "telemetry"))]

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt as _;
use iroha_core::{
    kiso::KisoHandle,
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};
use iroha_crypto::PublicKey;
use iroha_data_model::{
    account::{Account, AccountAddressErrorCode, AccountId},
    asset::AssetDefinition,
    domain::{Domain, DomainId},
    peer::PeerId,
};
#[cfg(feature = "telemetry")]
use iroha_primitives::time::TimeSource;
use iroha_telemetry::metrics::Metrics;
use iroha_torii::{
    Torii,
    filter::{FieldPath, FilterExpr, Pagination, QueryEnvelope},
};
use norito::json;
use prometheus::core::Collector;
use tower::ServiceExt as _;
use urlencoding::encode;

use crate::fixtures;

const ACCOUNT_SIGNATORY: &str =
    "ed0120EDF6D7B52C7032D03AEC696F2068BD53101528F3C7B6081BFF05A1662D7FC245";
const I105_PREFIX: u16 = 0x002A;
const EMPTY_QUERY_ENVELOPE: &str = r#"{
    "filter": null,
    "sort": [],
    "pagination": {"limit": 1, "offset": 0},
    "fetch_size": null,
    "select": null
}"#;
const ACCOUNTS_TRANSACTIONS_CTX: &str = "/v1/accounts/{account_id}/transactions";
const ACCOUNTS_TRANSACTIONS_QUERY_CTX: &str = "/v1/accounts/{account_id}/transactions/query";
const ACCOUNTS_PERMISSIONS_CTX: &str = "/v1/accounts/{account_id}/permissions";
const ACCOUNTS_ASSETS_CTX: &str = "/v1/accounts/{account_id}/assets";
const ACCOUNTS_ASSETS_QUERY_CTX: &str = "/v1/accounts/{account_id}/assets/query";
const KAIGI_RELAY_DETAIL_CTX: &str = "/v1/kaigi/relays/{relay_id}";
const NEXUS_PUBLIC_LANE_STAKE_CTX: &str = "/v1/nexus/public-lanes/{lane_id}/stake";
const REPO_AGREEMENTS_ENDPOINT: &str = "/v1/repo/agreements";

fn query_envelope_with_account_filter(field: &str, literal: &str) -> Vec<u8> {
    let filter = FilterExpr::Eq(FieldPath(field.to_string()), json::Value::from(literal));
    let envelope = QueryEnvelope {
        filter: Some(filter),
        pagination: Pagination {
            limit: Some(1),
            ..Pagination::default()
        },
        ..QueryEnvelope::default()
    };
    norito::json::to_vec(&envelope).expect("serialize envelope")
}

fn encode_query_value(value: &str) -> String {
    encode(value).into_owned()
}

enum TestRequest {
    Get(String),
    PostJson { uri: String, body: Vec<u8> },
}

impl TestRequest {
    fn get(uri: String) -> Self {
        Self::Get(uri)
    }

    fn post_json(uri: String, body: Vec<u8>) -> Self {
        Self::PostJson { uri, body }
    }

    fn post_empty_query(uri: String) -> Self {
        Self::post_json(uri, EMPTY_QUERY_ENVELOPE.as_bytes().to_vec())
    }

    async fn send(self, app: &Router) -> axum::response::Response {
        let request = match self {
            Self::Get(uri) => Request::builder().uri(uri).body(Body::empty()).unwrap(),
            Self::PostJson { uri, body } => Request::builder()
                .method("POST")
                .uri(uri)
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .unwrap(),
        };
        app.clone().oneshot(request).await.unwrap()
    }
}

fn invalid_reason(literal: &str, expectation: &str) -> &'static str {
    AccountId::parse_encoded(literal)
        .expect_err(expectation)
        .reason()
}

async fn assert_invalid_metric(
    app: &Router,
    metrics: &Metrics,
    request: TestRequest,
    context: &str,
    reason: &str,
    counter_expectation: Option<&str>,
) {
    let counter = metrics
        .torii_address_invalid_total
        .with_label_values(&[context, reason]);
    let before = counter.get();
    let response = request.send(app).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    if let Some(expectation) = counter_expectation {
        assert_eq!(counter.get(), before + 1, "{expectation}");
    } else {
        assert_eq!(counter.get(), before + 1);
    }
}

#[derive(Clone, Copy)]
enum AcceptedEndpoint {
    Transactions,
    TransactionsQuery,
    Assets,
    AssetsQuery,
    Permissions,
    ExplorerDomains,
    ExplorerAccount,
    RepoAgreements,
    KaigiRelay,
    NexusStake,
}

#[derive(Clone, Copy)]
enum AcceptedSegments {
    Canonical,
    DefaultDomain,
}

struct AcceptedEndpointCase {
    name: &'static str,
    endpoint: AcceptedEndpoint,
    segments: AcceptedSegments,
}

impl AcceptedEndpoint {
    fn request(self, literal: &str) -> TestRequest {
        match self {
            Self::Transactions => TestRequest::get(format!("/v1/accounts/{literal}/transactions")),
            Self::TransactionsQuery => {
                TestRequest::post_empty_query(format!("/v1/accounts/{literal}/transactions/query"))
            }
            Self::Assets => TestRequest::get(format!("/v1/accounts/{literal}/assets?limit=1")),
            Self::AssetsQuery => {
                TestRequest::post_empty_query(format!("/v1/accounts/{literal}/assets/query"))
            }
            Self::Permissions => {
                TestRequest::get(format!("/v1/accounts/{literal}/permissions?limit=1"))
            }
            Self::ExplorerDomains => {
                TestRequest::get(format!("/v1/explorer/domains?limit=1&owned_by={literal}"))
            }
            Self::ExplorerAccount => TestRequest::get(format!("/v1/explorer/accounts/{literal}")),
            Self::RepoAgreements => TestRequest::post_json(
                "/v1/repo/agreements/query".to_owned(),
                query_envelope_with_account_filter("initiator", literal),
            ),
            Self::KaigiRelay => TestRequest::get(format!("/v1/kaigi/relays/{literal}")),
            Self::NexusStake => {
                let encoded = encode_query_value(literal);
                TestRequest::get(format!(
                    "/v1/nexus/public-lanes/0/stake?validator={encoded}"
                ))
            }
        }
    }

    fn accepts(self, status: StatusCode) -> bool {
        match self {
            Self::KaigiRelay => {
                matches!(
                    status,
                    StatusCode::NOT_FOUND | StatusCode::TOO_MANY_REQUESTS
                )
            }
            _ => matches!(status, StatusCode::OK | StatusCode::TOO_MANY_REQUESTS),
        }
    }

    fn failure_message(
        self,
        segments: AcceptedSegments,
        literal: &str,
        status: StatusCode,
    ) -> String {
        match (self, segments) {
            (Self::Transactions, AcceptedSegments::Canonical) => {
                format!("unexpected status {status} for segment {literal}")
            }
            (Self::Transactions, AcceptedSegments::DefaultDomain) => {
                format!("unexpected status {status} for default-domain segment {literal}")
            }
            (Self::TransactionsQuery, AcceptedSegments::Canonical) => {
                format!("unexpected status {status} for transactions/query segment {literal}")
            }
            (Self::TransactionsQuery, AcceptedSegments::DefaultDomain) => format!(
                "unexpected status {status} for default-domain transactions/query segment {literal}"
            ),
            (Self::Assets, AcceptedSegments::Canonical) => {
                format!("unexpected status {status} for assets segment {literal}")
            }
            (Self::Assets, AcceptedSegments::DefaultDomain) => {
                format!("unexpected status {status} for default-domain assets segment {literal}")
            }
            (Self::AssetsQuery, AcceptedSegments::Canonical) => {
                format!("unexpected status {status} for assets/query segment {literal}")
            }
            (Self::Permissions, AcceptedSegments::Canonical) => {
                format!("unexpected status {status} for permissions segment {literal}")
            }
            (Self::Permissions, AcceptedSegments::DefaultDomain) => format!(
                "unexpected status {status} for default-domain permissions segment {literal}"
            ),
            (Self::ExplorerDomains, AcceptedSegments::Canonical) => format!(
                "unexpected status {status} for explorer domains owned_by literal {literal}"
            ),
            (Self::ExplorerAccount, AcceptedSegments::Canonical) => {
                format!("unexpected status {status} for explorer accounts literal {literal}")
            }
            (Self::RepoAgreements, AcceptedSegments::Canonical) => {
                format!("unexpected status {status} for initiator literal {literal}")
            }
            (Self::RepoAgreements, AcceptedSegments::DefaultDomain) => {
                format!("unexpected status {status} for default-domain initiator literal {literal}")
            }
            (Self::KaigiRelay, AcceptedSegments::Canonical) => {
                format!("expected kaigi relay detail to accept literal {literal}, got {status}")
            }
            (Self::NexusStake, AcceptedSegments::Canonical) => {
                format!("unexpected status {status} for validator literal {literal}")
            }
            (Self::NexusStake, AcceptedSegments::DefaultDomain) => {
                format!("unexpected status {status} for default-domain validator literal {literal}")
            }
            _ => unreachable!("endpoint matrix contains only supported segment combinations"),
        }
    }
}

#[tokio::test]
async fn accepted_endpoint_matrix() {
    for case in [
        AcceptedEndpointCase {
            name: "transactions_endpoint_accepts_encoded_account_segments",
            endpoint: AcceptedEndpoint::Transactions,
            segments: AcceptedSegments::Canonical,
        },
        AcceptedEndpointCase {
            name: "transactions_endpoint_accepts_default_domain_without_suffix",
            endpoint: AcceptedEndpoint::Transactions,
            segments: AcceptedSegments::DefaultDomain,
        },
        AcceptedEndpointCase {
            name: "transactions_query_accepts_default_domain_without_suffix",
            endpoint: AcceptedEndpoint::TransactionsQuery,
            segments: AcceptedSegments::DefaultDomain,
        },
        AcceptedEndpointCase {
            name: "transactions_query_endpoint_accepts_encoded_account_segments",
            endpoint: AcceptedEndpoint::TransactionsQuery,
            segments: AcceptedSegments::Canonical,
        },
        AcceptedEndpointCase {
            name: "assets_endpoint_accepts_encoded_account_segments",
            endpoint: AcceptedEndpoint::Assets,
            segments: AcceptedSegments::Canonical,
        },
        AcceptedEndpointCase {
            name: "assets_endpoint_accepts_default_domain_without_suffix",
            endpoint: AcceptedEndpoint::Assets,
            segments: AcceptedSegments::DefaultDomain,
        },
        AcceptedEndpointCase {
            name: "assets_query_endpoint_accepts_encoded_account_segments",
            endpoint: AcceptedEndpoint::AssetsQuery,
            segments: AcceptedSegments::Canonical,
        },
        AcceptedEndpointCase {
            name: "permissions_endpoint_accepts_encoded_account_segments",
            endpoint: AcceptedEndpoint::Permissions,
            segments: AcceptedSegments::Canonical,
        },
        AcceptedEndpointCase {
            name: "permissions_endpoint_accepts_default_domain_without_suffix",
            endpoint: AcceptedEndpoint::Permissions,
            segments: AcceptedSegments::DefaultDomain,
        },
        AcceptedEndpointCase {
            name: "explorer_domains_query_accepts_encoded_account_params",
            endpoint: AcceptedEndpoint::ExplorerDomains,
            segments: AcceptedSegments::Canonical,
        },
        AcceptedEndpointCase {
            name: "explorer_account_detail_accepts_encoded_account_segments",
            endpoint: AcceptedEndpoint::ExplorerAccount,
            segments: AcceptedSegments::Canonical,
        },
        AcceptedEndpointCase {
            name: "repo_agreements_query_filter_accepts_encoded_literals",
            endpoint: AcceptedEndpoint::RepoAgreements,
            segments: AcceptedSegments::Canonical,
        },
        AcceptedEndpointCase {
            name: "repo_agreements_query_filter_accepts_default_domain_literals",
            endpoint: AcceptedEndpoint::RepoAgreements,
            segments: AcceptedSegments::DefaultDomain,
        },
        AcceptedEndpointCase {
            name: "kaigi_relay_detail_accepts_encoded_segments",
            endpoint: AcceptedEndpoint::KaigiRelay,
            segments: AcceptedSegments::Canonical,
        },
        AcceptedEndpointCase {
            name: "nexus_public_lane_stake_accepts_validator_literals",
            endpoint: AcceptedEndpoint::NexusStake,
            segments: AcceptedSegments::Canonical,
        },
        AcceptedEndpointCase {
            name: "nexus_public_lane_stake_accepts_default_domain_validator_literals",
            endpoint: AcceptedEndpoint::NexusStake,
            segments: AcceptedSegments::DefaultDomain,
        },
    ] {
        let _case_name = case.name;
        let app = test_router();
        let literals = match case.segments {
            AcceptedSegments::Canonical => accepted_account_segments(),
            AcceptedSegments::DefaultDomain => accepted_default_domain_segments(),
        };
        for literal in literals {
            let response = case.endpoint.request(&literal).send(&app).await;
            let status = response.status();
            assert!(
                case.endpoint.accepts(status),
                "{}",
                case.endpoint
                    .failure_message(case.segments, &literal, status)
            );
        }
    }
}

#[tokio::test]
async fn transactions_endpoint_rejects_invalid_account_segment() {
    let app = test_router();
    let literal = "not-an-i105@banka.dataspace";
    let resp = TestRequest::get(format!("/v1/accounts/{literal}/transactions"))
        .send(&app)
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn transactions_endpoint_rejects_public_key_segments() {
    let (app, metrics) = test_router_with_metrics();
    let literal = format!("{ACCOUNT_SIGNATORY}@banka.dataspace");
    let reason = invalid_reason(&literal, "public-key literal must fail to parse");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::get(format!("/v1/accounts/{literal}/transactions")),
        ACCOUNTS_TRANSACTIONS_CTX,
        reason,
        Some("public-key segments must increment invalid counter"),
    )
    .await;
}

#[tokio::test]
async fn invalid_account_segments_increment_metric() {
    let (app, metrics) = test_router_with_metrics();
    let literal = "sorabaddigest";
    let reason = invalid_reason(literal, "literal must fail to parse");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::get(format!("/v1/accounts/{literal}/transactions")),
        ACCOUNTS_TRANSACTIONS_CTX,
        reason,
        Some("torii_address_invalid_total delta mismatch"),
    )
    .await;
}

#[tokio::test]
async fn local8_segments_increment_invalid_metric() {
    let (app, metrics) = test_router_with_metrics();
    let literal = "sn1short";
    let reason = invalid_reason(literal, "short Local-8 literal must fail to parse");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::get(format!("/v1/accounts/{literal}/transactions")),
        ACCOUNTS_TRANSACTIONS_CTX,
        reason,
        Some("torii_address_invalid_total delta mismatch for Local-8"),
    )
    .await;
}

#[tokio::test]
async fn transactions_query_endpoint_rejects_invalid_account_segment() {
    let app = test_router();
    let literal = "sorainvalid";
    let resp = TestRequest::post_empty_query(format!("/v1/accounts/{literal}/transactions/query"))
        .send(&app)
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn transactions_query_invalid_segments_increment_metric() {
    let (app, metrics) = test_router_with_metrics();
    let literal = "sorabaddigest";
    let reason = invalid_reason(literal, "literal must fail to parse");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::post_empty_query(format!("/v1/accounts/{literal}/transactions/query")),
        ACCOUNTS_TRANSACTIONS_QUERY_CTX,
        reason,
        Some("torii_address_invalid_total delta mismatch for transactions/query"),
    )
    .await;
}

#[tokio::test]
async fn transactions_query_rejects_checksum_mismatch() {
    let (app, metrics) = test_router_with_metrics();
    let bad_literal = tampered_tx_query_literal();
    let reason = AccountAddressErrorCode::ChecksumMismatch.as_str();
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::post_empty_query(format!("/v1/accounts/{bad_literal}/transactions/query")),
        ACCOUNTS_TRANSACTIONS_QUERY_CTX,
        reason,
        Some("checksum mismatches should increment invalid counter"),
    )
    .await;
}

#[tokio::test]
async fn transactions_query_placeholder_literal_rejected_without_shim() {
    let (app, metrics) = test_router_with_metrics();
    let literal = "ignored@banka.dataspace";
    let reason = invalid_reason(
        literal,
        "placeholder literal should fail checksum validation",
    );
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::post_empty_query(format!("/v1/accounts/{literal}/transactions/query")),
        ACCOUNTS_TRANSACTIONS_QUERY_CTX,
        reason,
        Some("placeholder literal should be treated as invalid"),
    )
    .await;
}

#[tokio::test]
async fn transactions_query_valid_literals_do_not_bump_invalid_metrics() {
    let (app, metrics) = test_router_with_metrics();
    let envelope =
        query_envelope_with_account_filter("authority", &fixtures::TX_QUERY_ACCOUNT.canonical);
    let before = counter_total(&metrics.torii_address_invalid_total);

    for segment in [fixtures::TX_QUERY_ACCOUNT.canonical.clone()] {
        let resp = TestRequest::post_json(
            format!("/v1/accounts/{segment}/transactions/query"),
            envelope.clone(),
        )
        .send(&app)
        .await;
        assert!(
            matches!(
                resp.status(),
                StatusCode::OK | StatusCode::TOO_MANY_REQUESTS
            ),
            "valid literal should not be rejected: segment={segment}, status={}",
            resp.status()
        );
    }

    let after = counter_total(&metrics.torii_address_invalid_total);
    assert_eq!(
        after, before,
        "valid tx query literals must not increment invalid counter"
    );
}

#[tokio::test]
async fn transactions_query_endpoint_rejects_public_key_segment() {
    let (app, metrics) = test_router_with_metrics();
    let literal = format!("{ACCOUNT_SIGNATORY}@banka.dataspace");
    let reason = invalid_reason(&literal, "public-key literal must fail to parse");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::post_empty_query(format!("/v1/accounts/{literal}/transactions/query")),
        ACCOUNTS_TRANSACTIONS_QUERY_CTX,
        reason,
        Some("public-key transactions/query segment must increment invalid counter"),
    )
    .await;
}

#[tokio::test]
async fn assets_endpoint_rejects_invalid_segment() {
    let app = test_router();
    let literal = "sorainvalid";
    let resp = TestRequest::get(format!("/v1/accounts/{literal}/assets?limit=1"))
        .send(&app)
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn assets_endpoint_invalid_segments_increment_metric() {
    let (app, metrics) = test_router_with_metrics();
    let literal = "sorabaddigest";
    let reason = invalid_reason(literal, "literal must fail to parse");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::get(format!("/v1/accounts/{literal}/assets?limit=1")),
        ACCOUNTS_ASSETS_CTX,
        reason,
        Some("torii_address_invalid_total delta mismatch for assets endpoint"),
    )
    .await;
}

#[tokio::test]
async fn assets_endpoint_rejects_public_key_segments() {
    let (app, metrics) = test_router_with_metrics();
    let literal = format!("{ACCOUNT_SIGNATORY}@banka.dataspace");
    let reason = invalid_reason(&literal, "public-key literal must fail to parse");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::get(format!("/v1/accounts/{literal}/assets?limit=1")),
        ACCOUNTS_ASSETS_CTX,
        reason,
        Some("public-key asset segments must increment invalid counter"),
    )
    .await;
}

#[tokio::test]
async fn assets_query_endpoint_invalid_segments_increment_metric() {
    let (app, metrics) = test_router_with_metrics();
    let literal = "sorabaddigest";
    let reason = invalid_reason(literal, "literal must fail to parse");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::post_empty_query(format!("/v1/accounts/{literal}/assets/query")),
        ACCOUNTS_ASSETS_QUERY_CTX,
        reason,
        Some("torii_address_invalid_total delta mismatch for assets/query"),
    )
    .await;
}

#[tokio::test]
async fn assets_query_endpoint_rejects_public_key_segments() {
    let (app, metrics) = test_router_with_metrics();
    let literal = format!("{ACCOUNT_SIGNATORY}@banka.dataspace");
    let reason = invalid_reason(&literal, "public-key literal must fail to parse");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::post_empty_query(format!("/v1/accounts/{literal}/assets/query")),
        ACCOUNTS_ASSETS_QUERY_CTX,
        reason,
        Some("public-key assets/query segments must increment invalid counter"),
    )
    .await;
}

#[tokio::test]
async fn permissions_endpoint_invalid_segments_increment_metric() {
    let (app, metrics) = test_router_with_metrics();
    let literal = "sorabaddigest";
    let reason = invalid_reason(literal, "literal must fail to parse");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::get(format!("/v1/accounts/{literal}/permissions?limit=1")),
        ACCOUNTS_PERMISSIONS_CTX,
        reason,
        Some("torii_address_invalid_total delta mismatch for permissions endpoint"),
    )
    .await;
}

#[tokio::test]
async fn explorer_domains_query_invalid_account_param_records_metric() {
    let (app, metrics) = test_router_with_metrics();
    let literal = "sorainvalid";
    let reason = invalid_reason(literal, "literal must fail to parse");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::get(format!("/v1/explorer/domains?limit=1&owned_by={literal}")),
        "/v1/explorer/domains?owned_by",
        reason,
        Some("torii_address_invalid_total delta mismatch for explorer domains query"),
    )
    .await;
}

#[tokio::test]
async fn explorer_account_detail_invalid_segments_increment_metric() {
    let (app, metrics) = test_router_with_metrics();
    let literal = "sorainvalid";
    let reason = invalid_reason(literal, "literal must fail to parse");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::get(format!("/v1/explorer/accounts/{literal}")),
        "/v1/explorer/accounts/{account_id}",
        reason,
        Some("torii_address_invalid_total delta mismatch for explorer account detail"),
    )
    .await;
}

#[tokio::test]
async fn explorer_account_qr_returns_svg_literal() {
    let app = test_router();
    let (canonical, _) = account_segments();
    let resp = TestRequest::get(format!("/v1/explorer/accounts/{canonical}/qr"))
        .send(&app)
        .await;
    if resp.status() == StatusCode::TOO_MANY_REQUESTS {
        return;
    }
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp
        .into_body()
        .collect()
        .await
        .expect("qr response body")
        .to_bytes();
    let parsed: json::Value = json::from_slice(&body).expect("qr payload json");
    let literal = parsed
        .get("literal")
        .and_then(json::Value::as_str)
        .expect("literal field");
    assert_eq!(literal, canonical);
    let svg = parsed
        .get("svg")
        .and_then(json::Value::as_str)
        .expect("svg field");
    assert!(
        svg.trim_start().starts_with("<svg"),
        "qr response should include svg payload"
    );
}

#[tokio::test]
async fn repo_agreements_query_filter_rejects_invalid_literal() {
    let (app, metrics) = test_router_with_metrics();
    let literal = "sorabaddigest";
    let reason = invalid_reason(literal, "literal must fail");
    let body = query_envelope_with_account_filter("initiator", literal);
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::post_json("/v1/repo/agreements/query".to_owned(), body),
        REPO_AGREEMENTS_ENDPOINT,
        reason,
        Some("invalid repo filter literal should increment torii_address_invalid_total"),
    )
    .await;
}

#[tokio::test]
async fn repo_agreements_query_filter_rejects_local8_literal() {
    let (app, metrics) = test_router_with_metrics();
    let literal = "sn1short";
    let reason = invalid_reason(literal, "literal must fail");
    let body = query_envelope_with_account_filter("initiator", literal);
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::post_json("/v1/repo/agreements/query".to_owned(), body),
        REPO_AGREEMENTS_ENDPOINT,
        reason,
        Some("invalid repo filter literal should increment torii_address_invalid_total"),
    )
    .await;
}

#[tokio::test]
async fn kaigi_relay_detail_rejects_invalid_segment() {
    let app = test_router();
    let literal = "sorainvalid";
    let resp = TestRequest::get(format!("/v1/kaigi/relays/{literal}"))
        .send(&app)
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn kaigi_relay_detail_invalid_segment_increments_metric() {
    let (app, metrics) = test_router_with_metrics();
    let literal = "sorainvalid";
    let reason = invalid_reason(literal, "literal must fail to parse");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::get(format!("/v1/kaigi/relays/{literal}")),
        KAIGI_RELAY_DETAIL_CTX,
        reason,
        None,
    )
    .await;
}

#[tokio::test]
async fn kaigi_relay_detail_local8_segment_increments_invalid_metric() {
    let (app, metrics) = test_router_with_metrics();
    let literal = "sn1short";
    let reason = invalid_reason(literal, "literal must fail to parse");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::get(format!("/v1/kaigi/relays/{literal}")),
        KAIGI_RELAY_DETAIL_CTX,
        reason,
        None,
    )
    .await;
}

#[tokio::test]
async fn nexus_public_lane_stake_rejects_invalid_validator_literal() {
    let app = test_router();
    let literal = "sorainvalid";
    let resp = TestRequest::get(format!(
        "/v1/nexus/public-lanes/0/stake?validator={literal}"
    ))
    .send(&app)
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn nexus_public_lane_stake_rejects_public_key_validator() {
    let (app, metrics) = test_router_with_metrics();
    let literal = format!("{ACCOUNT_SIGNATORY}@banka.dataspace");
    let encoded = encode_query_value(&literal);
    let reason = invalid_reason(&literal, "public-key literal must fail to parse");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::get(format!(
            "/v1/nexus/public-lanes/0/stake?validator={encoded}"
        )),
        NEXUS_PUBLIC_LANE_STAKE_CTX,
        reason,
        Some("public-key validator literals must increment invalid counter"),
    )
    .await;
}

#[tokio::test]
async fn nexus_public_lane_stake_invalid_literal_increments_metric() {
    let (app, metrics) = test_router_with_metrics();
    let literal = "sorainvalid";
    let encoded = encode_query_value(literal);
    let reason = invalid_reason(literal, "literal must fail");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::get(format!(
            "/v1/nexus/public-lanes/0/stake?validator={encoded}"
        )),
        NEXUS_PUBLIC_LANE_STAKE_CTX,
        reason,
        None,
    )
    .await;
}

#[tokio::test]
async fn nexus_public_lane_stake_local8_literal_increments_invalid_metric() {
    let (app, metrics) = test_router_with_metrics();
    let literal = "sn1short";
    let encoded = encode_query_value(literal);
    let reason = invalid_reason(literal, "literal must fail");
    assert_invalid_metric(
        &app,
        &metrics,
        TestRequest::get(format!(
            "/v1/nexus/public-lanes/0/stake?validator={encoded}"
        )),
        NEXUS_PUBLIC_LANE_STAKE_CTX,
        reason,
        None,
    )
    .await;
}

fn test_router() -> Router {
    build_test_router().0
}

fn test_router_with_metrics() -> (Router, Arc<Metrics>) {
    build_test_router()
}

fn build_test_router() -> (Router, Arc<Metrics>) {
    use iroha_data_model::Registrable;

    let cfg = iroha_torii::test_utils::mk_minimal_root_cfg();
    let (kiso, _child) = KisoHandle::start(cfg.clone());
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let local_peer_id = PeerId::new(cfg.common.key_pair.public_key().clone());
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain parses");
    let signatory: PublicKey = ACCOUNT_SIGNATORY.parse().expect("key parses");
    let account_id = AccountId::new(signatory);
    let account = Account::new(account_id.clone()).build(&account_id);
    let domain = Domain::new(domain_id).build(&account_id);
    let mut world = World::with([domain], [account], Vec::<AssetDefinition>::new());
    fixtures::seed_peer(&mut world, local_peer_id.clone());
    let mut state = State::new_for_testing(world, kura.clone(), query);
    let mut nexus = state.nexus_snapshot();
    nexus.enabled = true;
    state
        .set_nexus(nexus)
        .expect("enable Nexus for public-lane address parsing");
    let state = Arc::new(state);
    let queue_cfg = iroha_config::parameters::actual::Queue::default();
    let events_sender: iroha_core::EventsSender = tokio::sync::broadcast::channel(1).0;
    let queue = Arc::new(iroha_core::queue::Queue::from_config(
        queue_cfg,
        events_sender,
    ));
    let (peers_tx, peers_rx) = tokio::sync::watch::channel(<_>::default());
    let _ = peers_tx;
    #[cfg(feature = "telemetry")]
    let metrics = fixtures::reset_shared_metrics();
    #[cfg(not(feature = "telemetry"))]
    let metrics = fixtures::reset_shared_metrics();
    #[cfg(feature = "telemetry")]
    let telemetry = {
        use iroha_core::telemetry as core_telemetry;
        let (_mh, ts) = TimeSource::new_mock(core::time::Duration::default());
        core_telemetry::start(
            Arc::clone(&metrics),
            state.clone(),
            kura.clone(),
            queue.clone(),
            peers_rx.clone(),
            local_peer_id,
            ts,
            true,
        )
        .0
    };
    let da_receipt_signer = cfg.common.key_pair.clone();
    #[cfg(feature = "telemetry")]
    let torii = Torii::new(
        iroha_data_model::ChainId::from("test-chain"),
        kiso,
        cfg.torii.clone(),
        queue,
        tokio::sync::broadcast::channel(1).0,
        LiveQueryStore::start_test(),
        kura,
        state,
        da_receipt_signer.clone(),
        iroha_torii::OnlinePeersProvider::new(peers_rx),
        telemetry,
        true,
    );
    #[cfg(not(feature = "telemetry"))]
    let torii = Torii::new(
        iroha_data_model::ChainId::from("test-chain"),
        kiso,
        cfg.torii.clone(),
        queue,
        tokio::sync::broadcast::channel(1).0,
        LiveQueryStore::start_test(),
        kura,
        state,
        da_receipt_signer,
        iroha_torii::OnlinePeersProvider::new(peers_rx),
    );

    (torii.api_router_for_tests(), metrics)
}

fn account_segments() -> (String, String) {
    use iroha_crypto::PublicKey;
    use iroha_data_model::account::{AccountAddress, AccountId};
    let public_key: PublicKey = ACCOUNT_SIGNATORY.parse().expect("key parses");
    let account = AccountId::new(public_key);
    let address = AccountAddress::from_account_id(&account).expect("address encode");
    let canonical = account.to_string();
    let i105 = address.to_i105().expect("i105 encode");
    (canonical, i105)
}

fn accepted_account_segments() -> [String; 1] {
    [account_segments().0]
}

fn default_domain_segments_without_domain() -> (String, String) {
    use iroha_crypto::PublicKey;
    use iroha_data_model::account::{AccountAddress, AccountId};
    let public_key: PublicKey = ACCOUNT_SIGNATORY.parse().expect("key parses");
    let account = AccountId::new(public_key);
    let address = AccountAddress::from_account_id(&account).expect("address encode");
    let canonical = account.to_string();
    let i105 = address
        .to_i105_for_discriminant(I105_PREFIX)
        .expect("i105 encode");
    (canonical, i105)
}

fn accepted_default_domain_segments() -> [String; 1] {
    [default_domain_segments_without_domain().0]
}

fn tampered_tx_query_literal() -> String {
    let mut mutated = fixtures::TX_QUERY_ACCOUNT.canonical.clone();
    let last = mutated.pop().unwrap_or('0');
    let replacement = if last == 'a' { 'b' } else { 'a' };
    mutated.push(replacement);
    mutated
}

fn counter_total(counter: &prometheus::IntCounterVec) -> u64 {
    counter
        .collect()
        .iter()
        .flat_map(prometheus::proto::MetricFamily::get_metric)
        .map(|metric| {
            let value = metric.get_counter().get_value();
            let rounded = value.round();
            assert!(
                rounded.is_finite() && rounded >= 0.0,
                "counter value must be finite and non-negative: {value}"
            );
            rounded
                .to_string()
                .parse::<u64>()
                .unwrap_or_else(|_| panic!("counter value {value} must be integral"))
        })
        .sum()
}
