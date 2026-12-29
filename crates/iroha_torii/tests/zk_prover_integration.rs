#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! Integration tests for /v1/zk/prover/reports endpoints (`app_api`).
#![cfg(all(feature = "app_api", feature = "ws_integration_tests"))]
#![allow(unexpected_cfgs, clippy::similar_names, unused_imports)]

use std::sync::{Arc, Once};

use axum::{
    Router,
    response::IntoResponse,
    routing::{delete, get},
};
use http_body_util::BodyExt as _;
use iroha_core::zk::{hash_vk, test_utils::halo2_fixture_envelope};
use iroha_data_model::{
    confidential::ConfidentialStatus,
    proof::{ProofAttachment, VerifyingKeyId, VerifyingKeyRecord},
    zk::BackendTag,
};
use iroha_torii::zk_attachments::AttachmentTenant;
use tower::ServiceExt as _;

const FIXTURE_BACKEND: &str = "halo2/ipa";
const FIXTURE_CIRCUIT_ID: &str = "tiny-add-public";
const FIXTURE_ENVELOPE_CIRCUIT_ID: &str = "halo2/ipa:tiny-add-public";
type ReportQuery = iroha_torii::NoritoQuery<iroha_torii::zk_prover::ProverListQuery>;

fn ensure_quota_config() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        iroha_torii::zk_attachments::configure(
            iroha_config::parameters::defaults::torii::ATTACHMENTS_TTL_SECS,
            iroha_config::parameters::defaults::torii::ATTACHMENTS_MAX_BYTES,
            iroha_config::parameters::defaults::torii::ATTACHMENTS_PER_TENANT_MAX_COUNT,
            8 * 1024 * 1024,
            iroha_config::parameters::defaults::torii::attachments_allowed_mime_types(),
            iroha_config::parameters::defaults::torii::ATTACHMENTS_MAX_EXPANDED_BYTES,
            iroha_config::parameters::defaults::torii::ATTACHMENTS_MAX_ARCHIVE_DEPTH,
            iroha_config::parameters::actual::AttachmentSanitizerMode::InProcess,
            iroha_config::parameters::defaults::torii::ATTACHMENTS_SANITIZE_TIMEOUT_MS,
            None,
            iroha_torii::MaybeTelemetry::disabled(),
        );
    });
    iroha_torii::zk_prover::configure(
        true,
        iroha_config::parameters::defaults::torii::ZK_PROVER_SCAN_PERIOD_SECS,
        iroha_config::parameters::defaults::torii::ZK_PROVER_REPORTS_TTL_SECS,
        iroha_config::parameters::defaults::torii::ZK_PROVER_MAX_INFLIGHT,
        iroha_config::parameters::defaults::torii::ZK_PROVER_MAX_SCAN_BYTES,
        iroha_config::parameters::defaults::torii::ZK_PROVER_MAX_SCAN_MILLIS,
        iroha_config::parameters::defaults::torii::zk_prover_keys_dir(),
        iroha_config::parameters::defaults::torii::zk_prover_allowed_backends(),
        iroha_config::parameters::defaults::torii::zk_prover_allowed_circuits(),
        Some(fixture_state()),
        iroha_torii::MaybeTelemetry::disabled(),
    );
}

fn fixture_attachment_bytes() -> Vec<u8> {
    let seed = halo2_fixture_envelope(FIXTURE_ENVELOPE_CIRCUIT_ID, [0u8; 32]);
    let vk = seed.vk_box(FIXTURE_BACKEND).expect("fixture vk bytes");
    let vk_commitment = hash_vk(&vk);
    let fixture = halo2_fixture_envelope(FIXTURE_ENVELOPE_CIRCUIT_ID, vk_commitment);
    let mut attachment = ProofAttachment::new_ref(
        FIXTURE_BACKEND.into(),
        fixture.proof_box(FIXTURE_BACKEND),
        VerifyingKeyId::new(FIXTURE_BACKEND, FIXTURE_CIRCUIT_ID),
    );
    attachment.vk_commitment = Some(vk_commitment);
    norito::to_bytes(&attachment).expect("proof attachment bytes")
}

fn fixture_state() -> Arc<iroha_core::state::State> {
    let seed = halo2_fixture_envelope(FIXTURE_ENVELOPE_CIRCUIT_ID, [0u8; 32]);
    let vk = seed.vk_box(FIXTURE_BACKEND).expect("fixture vk bytes");
    let vk_commitment = hash_vk(&vk);
    let fixture = halo2_fixture_envelope(FIXTURE_ENVELOPE_CIRCUIT_ID, vk_commitment);
    let vk_id = VerifyingKeyId::new(FIXTURE_BACKEND, FIXTURE_CIRCUIT_ID);
    let mut record = VerifyingKeyRecord::new_with_owner(
        1,
        FIXTURE_CIRCUIT_ID,
        None,
        "test",
        BackendTag::Halo2IpaPasta,
        "pasta",
        fixture.schema_hash,
        vk_commitment,
    );
    record.vk_len = u32::try_from(vk.bytes.len()).expect("fixture vk length fits");
    record.max_proof_bytes = 1024 * 1024;
    record.status = ConfidentialStatus::Active;
    record.key = Some(vk);

    let mut world = iroha_core::state::World::new();
    world
        .verifying_keys_mut_for_testing()
        .insert(vk_id.clone(), record);
    world
        .verifying_keys_by_circuit_mut_for_testing()
        .insert((FIXTURE_CIRCUIT_ID.into(), 1), vk_id);
    let mut state = iroha_core::state::State::new_for_testing(
        world,
        iroha_core::kura::Kura::blank_kura_for_testing(),
        iroha_core::query::store::LiveQueryStore::start_test(),
    );
    let mut zk = state.zk_snapshot();
    zk.halo2.enabled = true;
    state
        .set_zk(zk)
        .expect("empty SCCP outbox accepts prover test configuration");
    Arc::new(state)
}

async fn created_attachment_id(resp: axum::response::Response) -> String {
    assert_eq!(resp.status(), axum::http::StatusCode::CREATED);
    let (_parts, body) = resp.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    let meta: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
    meta.get("id").and_then(|v| v.as_str()).unwrap().to_string()
}

fn configured_test_data_dir() -> iroha_torii::test_utils::TestDataDirGuard {
    let guard = iroha_torii::test_utils::TestDataDirGuard::new();
    ensure_quota_config();
    guard
}

async fn list_reports(query: ReportQuery) -> axum::response::Response {
    iroha_torii::zk_prover::handle_list_reports(query)
        .await
        .into_response()
}

async fn count_reports(query: ReportQuery) -> axum::response::Response {
    iroha_torii::zk_prover::handle_count_reports(query)
        .await
        .into_response()
}

async fn delete_reports(query: ReportQuery) -> axum::response::Response {
    iroha_torii::zk_prover::handle_delete_reports(query)
        .await
        .into_response()
}

async fn get_report(id: axum::extract::Path<String>) -> axum::response::Response {
    iroha_torii::zk_prover::handle_get_report(id)
        .await
        .into_response()
}

async fn delete_report(id: axum::extract::Path<String>) -> axum::response::Response {
    iroha_torii::zk_prover::handle_delete_report(id)
        .await
        .into_response()
}

fn reports_list_router() -> Router {
    Router::new().route("/v1/zk/prover/reports", get(list_reports))
}

fn reports_list_item_router() -> Router {
    reports_list_router().route("/v1/zk/prover/reports/{id}", get(get_report))
}

fn reports_mutable_item_router() -> Router {
    reports_list_item_router().route("/v1/zk/prover/reports/{id}", delete(delete_report))
}

fn reports_bulk_delete_router() -> Router {
    reports_list_router().route("/v1/zk/prover/reports", delete(delete_reports))
}

fn reports_bulk_delete_count_router() -> Router {
    reports_bulk_delete_router().route("/v1/zk/prover/reports/count", get(count_reports))
}

fn reports_list_count_router() -> Router {
    reports_list_router().route("/v1/zk/prover/reports/count", get(count_reports))
}

async fn submit_attachment(
    content_type: &'static str,
    body: axum::body::Bytes,
) -> axum::response::Response {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static(content_type),
    );
    iroha_torii::zk_attachments::handle_post_attachment(
        AttachmentTenant::anonymous(),
        headers,
        body,
    )
    .await
    .into_response()
}

async fn submit_attachment_id(content_type: &'static str, body: axum::body::Bytes) -> String {
    created_attachment_id(submit_attachment(content_type, body).await).await
}

fn zk1_attachment_body(entries: &[(&[u8; 4], u32, &[u8])]) -> Vec<u8> {
    let mut body = b"ZK1\0".to_vec();
    for (tag, declared_len, payload) in entries {
        body.extend_from_slice(*tag);
        body.extend_from_slice(&declared_len.to_le_bytes());
        body.extend_from_slice(payload);
    }
    body
}

async fn send_request(
    app: &Router,
    method: &str,
    uri: &str,
    expected_status: axum::http::StatusCode,
) -> axum::response::Response {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), expected_status);
    response
}

async fn collect_response_bytes(response: axum::response::Response) -> axum::body::Bytes {
    response.into_body().collect().await.unwrap().to_bytes()
}

async fn fetch_report_list(app: &Router, uri: &str) -> Vec<norito::json::Value> {
    let response = send_request(app, "GET", uri, axum::http::StatusCode::OK).await;
    norito::json::from_slice(&collect_response_bytes(response).await).unwrap()
}

async fn fetch_report_value(app: &Router, uri: &str) -> norito::json::Value {
    let response = send_request(app, "GET", uri, axum::http::StatusCode::OK).await;
    norito::json::from_slice(&collect_response_bytes(response).await).unwrap()
}

async fn fetch_report_ids(app: &Router, uri: &str) -> Vec<String> {
    let response = send_request(app, "GET", uri, axum::http::StatusCode::OK).await;
    norito::json::from_slice(&collect_response_bytes(response).await).unwrap()
}

async fn assert_rejected_query_contains(app: &Router, method: &str, uri: &str, expected: &str) {
    let response = send_request(app, method, uri, http::StatusCode::BAD_REQUEST).await;
    let body = collect_response_bytes(response).await;
    assert!(std::str::from_utf8(&body).unwrap().contains(expected));
}

#[tokio::test]
async fn prover_reports_list_get_delete() {
    // Use a temp dir for persistence
    let _data_dir = configured_test_data_dir();
    // Build a minimal router wiring prover endpoints
    let app = reports_mutable_item_router();

    // Create an attachment
    iroha_torii::zk_attachments::init_persistence();
    let id = submit_attachment_id(
        "application/x-norito",
        axum::body::Bytes::from(fixture_attachment_bytes()),
    )
    .await;

    // Trigger scan once
    let created = iroha_torii::zk_prover::scan_once();
    assert!(created >= 1);

    // List reports
    let arr = fetch_report_list(&app, "/v1/zk/prover/reports").await;
    assert!(
        arr.iter()
            .any(|m| m.get("id").and_then(|v| v.as_str()) == Some(&id))
    );

    // Get specific report
    let v = fetch_report_value(&app, &format!("/v1/zk/prover/reports/{id}")).await;
    assert_eq!(
        v.get("ok").and_then(norito::json::Value::as_bool),
        Some(true)
    );
    assert_eq!(v.get("backend").and_then(|x| x.as_str()), Some("halo2/ipa"));
    assert!(v.get("proof_hash").and_then(|x| x.as_str()).is_some());

    // Delete the report
    send_request(
        &app,
        "DELETE",
        &format!("/v1/zk/prover/reports/{id}"),
        http::StatusCode::NO_CONTENT,
    )
    .await;

    // Getting it again should 404
    send_request(
        &app,
        "GET",
        &format!("/v1/zk/prover/reports/{id}"),
        http::StatusCode::NOT_FOUND,
    )
    .await;
}

#[tokio::test]
async fn prover_reports_zk1_tags_present_for_norito() {
    // Use a temp dir for persistence
    let _data_dir = configured_test_data_dir();
    // Build a minimal router wiring prover endpoints
    let app = reports_list_item_router();

    // Create a ZK1 attachment with minimal envelope and one TLV: PROF (0 bytes)
    iroha_torii::zk_attachments::init_persistence();
    let id = submit_attachment_id(
        "application/x-zk1",
        axum::body::Bytes::from(zk1_attachment_body(&[(b"PROF", 0u32, &[])])),
    )
    .await;

    // Trigger scan once
    let created = iroha_torii::zk_prover::scan_once();
    assert!(created >= 1);

    // List reports and assert zk1_tags present with ["PROF"]
    let arr = fetch_report_list(&app, "/v1/zk/prover/reports").await;
    let rec = arr
        .iter()
        .find(|m| m.get("id").and_then(|v| v.as_str()) == Some(&id))
        .cloned()
        .expect("report exists");
    assert_eq!(
        rec.get("ok").and_then(norito::json::Value::as_bool),
        Some(false)
    );
    let err = rec.get("error").and_then(|x| x.as_str()).unwrap_or("");
    assert!(err.contains("unsupported ZK1"));
    let tags = rec.get("zk1_tags").and_then(|v| v.as_array()).cloned();
    assert!(tags.is_some(), "zk1_tags must be present for ZK1 envelope");
    assert_eq!(tags.unwrap(), vec![norito::json::Value::from("PROF")]);

    // Get specific report and assert zk1_tags again
    let v = fetch_report_value(&app, &format!("/v1/zk/prover/reports/{id}")).await;
    assert_eq!(
        v.get("ok").and_then(norito::json::Value::as_bool),
        Some(false)
    );
    let tags = v.get("zk1_tags").and_then(|x| x.as_array()).cloned();
    assert!(tags.is_some());
    assert_eq!(tags.unwrap(), vec![norito::json::Value::from("PROF")]);
}

#[tokio::test]
async fn prover_reports_zk1_tags_order_prof_ipak() {
    // Use a temp dir for persistence
    let _data_dir = configured_test_data_dir();
    // Build a minimal router wiring prover endpoints
    let app = reports_list_item_router();

    // Create a ZK1 attachment with envelope containing two TLVs: PROF (0), IPAK (4 -> k=5)
    iroha_torii::zk_attachments::init_persistence();
    let five = 5u32.to_le_bytes();
    let id = submit_attachment_id(
        "application/x-zk1",
        axum::body::Bytes::from(zk1_attachment_body(&[
            (b"PROF", 0u32, &[]),
            (b"IPAK", 4u32, &five),
        ])),
    )
    .await;

    // Trigger scan once
    let created = iroha_torii::zk_prover::scan_once();
    assert!(created >= 1);

    // List and check exact order
    let arr = fetch_report_list(&app, "/v1/zk/prover/reports").await;
    let rec = arr
        .iter()
        .find(|m| m.get("id").and_then(|v| v.as_str()) == Some(&id))
        .cloned()
        .expect("report exists");
    assert_eq!(
        rec.get("ok").and_then(norito::json::Value::as_bool),
        Some(false)
    );
    let err = rec.get("error").and_then(|x| x.as_str()).unwrap_or("");
    assert!(err.contains("unsupported ZK1"));
    let tags = rec.get("zk1_tags").and_then(|v| v.as_array()).cloned();
    assert_eq!(
        tags.unwrap(),
        vec![
            norito::json::Value::from("PROF"),
            norito::json::Value::from("IPAK")
        ]
    );

    // Get and check order again
    let v = fetch_report_value(&app, &format!("/v1/zk/prover/reports/{id}")).await;
    assert_eq!(
        v.get("ok").and_then(norito::json::Value::as_bool),
        Some(false)
    );
    let tags = v.get("zk1_tags").and_then(|x| x.as_array()).cloned();
    assert_eq!(
        tags.unwrap(),
        vec![
            norito::json::Value::from("PROF"),
            norito::json::Value::from("IPAK")
        ]
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
#[allow(clippy::items_after_statements)]
async fn prover_reports_error_for_truncated_tlv() {
    // Use a temp dir for persistence
    let _data_dir = configured_test_data_dir();
    // Build a minimal router wiring prover endpoints
    let app = reports_list_item_router();

    // Create a ZK1 attachment with truncated TLV payload
    iroha_torii::zk_attachments::init_persistence();
    // TLV header present: PROF + len=10, but payload missing
    let id = submit_attachment_id(
        "application/x-zk1",
        axum::body::Bytes::from(zk1_attachment_body(&[(b"PROF", 10u32, &[])])),
    )
    .await;

    // Scan once
    let created = iroha_torii::zk_prover::scan_once();
    assert!(created >= 1);

    // List and assert error present and ok=false
    let arr = fetch_report_list(&app, "/v1/zk/prover/reports").await;
    let rec = arr
        .iter()
        .find(|m| m.get("id").and_then(|v| v.as_str()) == Some(&id))
        .cloned()
        .expect("report exists");
    assert_eq!(
        rec.get("ok").and_then(norito::json::Value::as_bool),
        Some(false)
    );
    let err = rec.get("error").and_then(|v| v.as_str()).unwrap_or("");
    assert!(err.contains("truncated TLV"));
    assert!(rec.get("zk1_tags").is_none(), "tags not present on error");

    // Get and assert error again
    let v = fetch_report_value(&app, &format!("/v1/zk/prover/reports/{id}")).await;
    assert_eq!(
        v.get("ok").and_then(norito::json::Value::as_bool),
        Some(false)
    );
    let err2 = v.get("error").and_then(|x| x.as_str()).unwrap_or("");
    assert!(err2.contains("truncated TLV"));

    // Query errors_only filter should include this report
    let arr = fetch_report_list(&app, "/v1/zk/prover/reports?errors_only=true").await;
    assert!(
        arr.iter()
            .any(|m| m.get("id").and_then(|x| x.as_str()) == Some(&id))
    );

    // messages_only projection returns array of { id, error }
    let msgs = fetch_report_list(&app, "/v1/zk/prover/reports?messages_only=true").await;
    assert!(
        msgs.iter()
            .any(|m| m.get("id").and_then(|x| x.as_str()) == Some(&id))
    );
    let errv = msgs
        .iter()
        .find(|m| m.get("id").and_then(|x| x.as_str()) == Some(&id))
        .and_then(|m| m.get("error"))
        .and_then(|x| x.as_str())
        .unwrap_or("");
    assert!(errv.contains("truncated TLV"));
}

#[tokio::test]
async fn prover_reports_invalid_query_id_is_rejected() {
    let _data_dir = configured_test_data_dir();
    let app = reports_bulk_delete_count_router();

    for (method, uri) in [
        ("GET", "/v1/zk/prover/reports?id=bad"),
        ("GET", "/v1/zk/prover/reports/count?id=bad"),
        ("DELETE", "/v1/zk/prover/reports?id=bad"),
    ] {
        assert_rejected_query_contains(&app, method, uri, "invalid report id").await;
    }
}

#[tokio::test]
async fn prover_reports_invalid_tag_filter_is_rejected() {
    let _data_dir = configured_test_data_dir();
    let app = reports_bulk_delete_count_router();

    for (method, uri) in [
        ("GET", "/v1/zk/prover/reports?has_tag=ABCDE"),
        ("GET", "/v1/zk/prover/reports/count?has_tag=AB%20C"),
        (
            "DELETE",
            "/v1/zk/prover/reports?has_tag=%C3%A9%C3%A9%C3%A9%C3%A9",
        ),
    ] {
        assert_rejected_query_contains(&app, method, uri, "invalid ZK1 tag filter").await;
    }
}

#[tokio::test]
async fn prover_reports_ok_and_failed_filters_together_return_all_reports() {
    let _data_dir = configured_test_data_dir();
    let app = reports_list_router();

    iroha_torii::zk_attachments::init_persistence();
    let _proof_id = submit_attachment_id(
        "application/x-norito",
        axum::body::Bytes::from(fixture_attachment_bytes()),
    )
    .await;
    let _zk1_id = submit_attachment_id(
        "application/x-zk1",
        axum::body::Bytes::from(zk1_attachment_body(&[(b"PROF", 0u32, &[])])),
    )
    .await;

    let created = iroha_torii::zk_prover::scan_once();
    assert!(created >= 2);

    let arr = fetch_report_list(
        &app,
        "/v1/zk/prover/reports?ok_only=true&failed_only=true&order=asc",
    )
    .await;
    assert_eq!(arr.len(), 2);
    assert!(arr.iter().any(|report| {
        report.get("ok").and_then(norito::json::Value::as_bool) == Some(true)
            && report.get("content_type").and_then(|x| x.as_str()) == Some("application/x-norito")
    }));
    assert!(arr.iter().any(|report| {
        report.get("ok").and_then(norito::json::Value::as_bool) == Some(false)
            && report.get("content_type").and_then(|x| x.as_str()) == Some("application/x-zk1")
    }));
}

#[tokio::test]
async fn prover_reports_latest_messages_only_ignores_order_offset_and_limit() {
    use std::time::Duration;

    let _data_dir = configured_test_data_dir();
    let app = reports_list_router();

    iroha_torii::zk_attachments::init_persistence();
    let first_id = submit_attachment_id(
        "application/x-zk1",
        axum::body::Bytes::from(zk1_attachment_body(&[(b"PROF", 0u32, &[])])),
    )
    .await;
    let second_id = submit_attachment_id(
        "application/x-zk1",
        axum::body::Bytes::from(zk1_attachment_body(&[(b"PROF", 10u32, &[])])),
    )
    .await;

    let first = iroha_torii::zk_prover::process_attachment_once(&first_id).expect("first report");
    std::thread::sleep(Duration::from_millis(2));
    let second =
        iroha_torii::zk_prover::process_attachment_once(&second_id).expect("second report");
    assert!(first.processed_ms <= second.processed_ms);

    let arr = fetch_report_list(
        &app,
        "/v1/zk/prover/reports?messages_only=true&latest=true&order=asc&offset=1&limit=1",
    )
    .await;
    assert_eq!(arr.len(), 1);
    assert_eq!(
        arr[0].get("id").and_then(|x| x.as_str()),
        Some(second_id.as_str())
    );
    let error = arr[0].get("error").and_then(|x| x.as_str()).unwrap_or("");
    assert!(error.contains("truncated TLV"));
}

#[tokio::test]
async fn prover_reports_server_side_filters() {
    // Use a temp dir for persistence
    let _data_dir = configured_test_data_dir();
    let app = reports_list_router();

    // Create two attachments: proof (ok) and ZK1 (unsupported but tagged)
    iroha_torii::zk_attachments::init_persistence();
    let response = submit_attachment(
        "application/x-norito",
        axum::body::Bytes::from(fixture_attachment_bytes()),
    )
    .await;
    assert_eq!(response.status(), axum::http::StatusCode::CREATED);
    // ZK1 with PROF
    let response = submit_attachment(
        "application/x-zk1",
        axum::body::Bytes::from(zk1_attachment_body(&[(b"PROF", 0u32, &[])])),
    )
    .await;
    assert_eq!(response.status(), axum::http::StatusCode::CREATED);

    // Scan
    let _ = iroha_torii::zk_prover::scan_once();

    // Filter: content_type application/x-zk1 and has_tag=PROF
    let arr = fetch_report_list(
        &app,
        "/v1/zk/prover/reports?content_type=application/x-zk1&has_tag=PROF",
    )
    .await;
    assert_eq!(arr.len(), 1, "should return only the ZK1 report");
    let ct = arr[0]
        .get("content_type")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    assert!(ct.contains("application/x-zk1"));

    // Filter ids_only
    let ids = fetch_report_ids(
        &app,
        "/v1/zk/prover/reports?content_type=application/x-zk1&ids_only=true",
    )
    .await;
    assert!(!ids.is_empty());
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
#[allow(clippy::items_after_statements)]
async fn prover_reports_server_side_paging_limit_since() {
    use std::time::Duration;
    // Use a temp dir for persistence
    let _data_dir = configured_test_data_dir();
    let app = reports_list_router();

    // Create three attachments and process in order with delays to ensure increasing processed_ms
    iroha_torii::zk_attachments::init_persistence();
    let mk_json = |s: &str| axum::body::Bytes::from(format!("{{\"v\":\"{s}\"}}"));
    let id1 = submit_attachment_id("application/json", mk_json("a")).await;
    let id2 = submit_attachment_id("application/json", mk_json("b")).await;
    let id3 = submit_attachment_id("application/json", mk_json("c")).await;

    // Process in order with sleep to ensure processed_ms increases
    let rep1 = iroha_torii::zk_prover::process_attachment_once(&id1).expect("rep1");
    std::thread::sleep(Duration::from_millis(2));
    let rep2 = iroha_torii::zk_prover::process_attachment_once(&id2).expect("rep2");
    std::thread::sleep(Duration::from_millis(2));
    let rep3 = iroha_torii::zk_prover::process_attachment_once(&id3).expect("rep3");

    assert!(rep1.processed_ms <= rep2.processed_ms && rep2.processed_ms <= rep3.processed_ms);

    // Query since_ms just after rep1, limit=1 => should return only rep2
    let uri = format!(
        "/v1/zk/prover/reports?since_ms={}&limit=1",
        rep1.processed_ms + 1
    );
    let arr = fetch_report_list(&app, &uri).await;
    assert_eq!(arr.len(), 1);
    let got_id = arr[0].get("id").and_then(|x| x.as_str());
    assert_eq!(got_id, Some(id2.as_str()));

    // Query since_ms after rep2, limit=10 => should return rep3 only
    let uri = format!(
        "/v1/zk/prover/reports?since_ms={}&limit=10",
        rep2.processed_ms + 1
    );
    let arr = fetch_report_list(&app, &uri).await;
    assert_eq!(arr.len(), 1);
    let got_id = arr[0].get("id").and_then(|x| x.as_str());
    assert_eq!(got_id, Some(id3.as_str()));

    // Order desc, limit=1 should return latest (rep3)
    let uri = "/v1/zk/prover/reports?order=desc&limit=1";
    let arr = fetch_report_list(&app, uri).await;
    assert_eq!(arr.len(), 1);
    let got_id = arr[0].get("id").and_then(|x| x.as_str());
    assert_eq!(got_id, Some(id3.as_str()));

    // latest=true should also return rep3
    let uri = "/v1/zk/prover/reports?latest=true";
    let arr = fetch_report_list(&app, uri).await;
    assert_eq!(arr.len(), 1);
    let got_id = arr[0].get("id").and_then(|x| x.as_str());
    assert_eq!(got_id, Some(id3.as_str()));

    // Query before_ms just before rep2 => should return rep1 only
    let uri = format!(
        "/v1/zk/prover/reports?before_ms={}",
        rep2.processed_ms.saturating_sub(1)
    );
    let arr = fetch_report_list(&app, &uri).await;
    assert_eq!(arr.len(), 1);
    let got_id = arr[0].get("id").and_then(|x| x.as_str());
    assert_eq!(got_id, Some(id1.as_str()));
}

#[tokio::test]
async fn prover_reports_server_side_count_matches_filtered_list() {
    // Use a temp dir for persistence
    let _data_dir = configured_test_data_dir();
    let app = reports_list_count_router();

    // Create attachments: one JSON and two ZK1 (PROF and IPAK)
    iroha_torii::zk_attachments::init_persistence();
    // JSON
    let _ = submit_attachment(
        "application/json",
        axum::body::Bytes::from_static(br#"{"a":1}"#),
    )
    .await;

    // ZK1 with PROF
    let _ = submit_attachment(
        "application/x-zk1",
        axum::body::Bytes::from(zk1_attachment_body(&[(b"PROF", 0u32, &[])])),
    )
    .await;
    // ZK1 with IPAK
    let five = 5u32.to_le_bytes();
    let _ = submit_attachment(
        "application/x-zk1",
        axum::body::Bytes::from(zk1_attachment_body(&[(b"IPAK", 4u32, &five)])),
    )
    .await;

    // Scan
    let _ = iroha_torii::zk_prover::scan_once();

    // List with has_tag=PROF and count with same filter should match length
    let arr = fetch_report_list(
        &app,
        "/v1/zk/prover/reports?content_type=application/x-zk1&has_tag=PROF",
    )
    .await;
    let expected_len = arr.len() as u64;

    let v = fetch_report_value(
        &app,
        "/v1/zk/prover/reports/count?content_type=application/x-zk1&has_tag=PROF",
    )
    .await;
    let got = v
        .get("count")
        .and_then(norito::json::Value::as_u64)
        .unwrap();
    assert_eq!(got, expected_len);
}

#[tokio::test]
async fn prover_reports_server_side_bulk_delete() {
    // Use a temp dir for persistence
    let _data_dir = configured_test_data_dir();
    let app = reports_bulk_delete_router();

    // Create attachments: one JSON and one ZK1
    iroha_torii::zk_attachments::init_persistence();
    // JSON
    let _ = submit_attachment(
        "application/json",
        axum::body::Bytes::from_static(br#"{"a":1}"#),
    )
    .await;
    // ZK1
    let _ = submit_attachment(
        "application/x-zk1",
        axum::body::Bytes::from(zk1_attachment_body(&[(b"PROF", 0u32, &[])])),
    )
    .await;

    // Scan
    let _ = iroha_torii::zk_prover::scan_once();

    // Delete JSON reports only
    send_request(
        &app,
        "DELETE",
        "/v1/zk/prover/reports?content_type=application/json",
        http::StatusCode::OK,
    )
    .await;

    // Verify only Norito report(s) remain
    let arr = fetch_report_list(&app, "/v1/zk/prover/reports").await;
    assert!(arr.iter().all(
        |v| v.get("content_type").and_then(|x| x.as_str()).unwrap_or("") != "application/json"
    ));
}

#[tokio::test]
async fn prover_reports_error_for_oversized_tlv() {
    // Use a temp dir for persistence
    let _data_dir = configured_test_data_dir();
    // Build a minimal router wiring prover endpoints
    let app = reports_list_item_router();

    // Create a ZK1 attachment with oversized TLV payload length (> 8 MiB)
    iroha_torii::zk_attachments::init_persistence();
    let oversized: u32 = (8 * 1024 * 1024 + 1) as u32; // 8 MiB + 1
    let id = submit_attachment_id(
        "application/x-zk1",
        axum::body::Bytes::from(zk1_attachment_body(&[(b"PROF", oversized, &[])])),
    )
    .await;

    // Scan once
    let created = iroha_torii::zk_prover::scan_once();
    assert!(created >= 1);

    // Fetch report and assert error about payload too large
    let v = fetch_report_value(&app, &format!("/v1/zk/prover/reports/{id}")).await;
    assert_eq!(
        v.get("ok").and_then(norito::json::Value::as_bool),
        Some(false)
    );
    let err = v
        .get("error")
        .and_then(norito::json::Value::as_str)
        .unwrap_or("");
    assert!(err.contains("too large"), "unexpected error: {err}");
}

#[tokio::test]
async fn prover_reports_ttl_gc_deletes_old_reports() {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    // Use a temp dir for persistence
    let data_dir = configured_test_data_dir();

    // Create a simple JSON attachment and produce a report
    iroha_torii::zk_attachments::init_persistence();
    let id = submit_attachment_id(
        "application/json",
        axum::body::Bytes::from_static(br#"{"a":1}"#),
    )
    .await;

    // Generate report
    let _ = iroha_torii::zk_prover::scan_once();

    // Overwrite report's processed_ms to an old timestamp (now - 10 seconds)
    let base = iroha_torii::zk_prover::handle_get_report(axum::extract::Path(id.clone()))
        .await
        .into_response();
    assert_eq!(
        base.status(),
        axum::http::StatusCode::OK,
        "report must exist"
    );
    let report_path = data_dir
        .path()
        .join("zk_prover")
        .join("reports")
        .join(format!("{id}.json"));
    // Load, edit processed_ms, and write back
    let mut rep: norito::json::Value =
        norito::json::from_slice(&std::fs::read(&report_path).unwrap()).unwrap();
    let now_ms = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    // Make it older than default TTL (7 days)
    let old = now_ms.saturating_sub(8 * 24 * 60 * 60 * 1000);
    if let Some(obj) = rep.as_object_mut() {
        obj.insert("processed_ms".to_string(), norito::json::Value::from(old));
    }
    std::fs::write(&report_path, norito::json::to_vec_pretty(&rep).unwrap()).unwrap();
    // Force GC to rebuild summaries from edited report payloads.
    let report_index_dir = data_dir.path().join("zk_prover").join("report_index");
    let _ = std::fs::remove_dir_all(report_index_dir);

    // Run GC once with default TTL; should delete the old report
    let deleted = iroha_torii::zk_prover::gc_reports_once();
    assert!(deleted >= 1, "expected GC to delete at least one report");

    // Ensure fetching the report now fails (404)
    let get = iroha_torii::zk_prover::handle_get_report(axum::extract::Path(id.clone())).await;
    assert_eq!(
        get.into_response().status(),
        axum::http::StatusCode::NOT_FOUND
    );
}
