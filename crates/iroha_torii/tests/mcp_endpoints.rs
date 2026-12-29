#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! Integration coverage for Torii MCP endpoints.

use std::{collections::BTreeSet, net::SocketAddr, num::NonZeroU32, sync::Arc};

use axum::{
    body::{Body, Bytes},
    http::{Request, StatusCode, header},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use http_body_util::BodyExt as _;
use iroha_core::{
    kiso::KisoHandle,
    kura::Kura,
    query::store::LiveQueryStore,
    queue::Queue,
    state::{State, World},
};
use iroha_torii::{MaybeTelemetry, OnlinePeersProvider, Torii, test_utils};
use norito::json::Value;
use tower::ServiceExt as _;

const TOOL_LIST_PAGE_LIMIT: usize = 128;

fn build_router(cfg: iroha_config::parameters::actual::Root) -> axum::Router {
    let (kiso, _child) = KisoHandle::start(cfg.clone());
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = Arc::new(State::new_for_testing(
        World::default(),
        kura.clone(),
        query,
    ));
    let queue_cfg = iroha_config::parameters::actual::Queue::default();
    let events_sender: iroha_core::EventsSender = tokio::sync::broadcast::channel(1).0;
    let queue = Arc::new(Queue::from_config(queue_cfg, events_sender));
    let (peers_tx, peers_rx) = tokio::sync::watch::channel(<_>::default());
    let _ = peers_tx;

    let torii = Torii::new_with_handle(
        cfg.common.chain.clone(),
        kiso,
        cfg.torii.clone(),
        queue,
        tokio::sync::broadcast::channel(1).0,
        LiveQueryStore::start_test(),
        kura,
        state,
        cfg.common.key_pair.clone(),
        OnlinePeersProvider::new(peers_rx),
        None,
        MaybeTelemetry::disabled(),
    );

    torii.api_router_for_tests()
}

async fn read_json_body(response: axum::response::Response) -> Value {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("response body")
        .to_bytes();
    norito::json::from_slice(&bytes).unwrap_or_else(|err| {
        panic!(
            "valid json body: {err}; raw_body={}",
            String::from_utf8_lossy(&bytes)
        )
    })
}

async fn read_body_bytes(response: axum::response::Response) -> Bytes {
    response
        .into_body()
        .collect()
        .await
        .expect("response body")
        .to_bytes()
}

async fn call_app(app: &axum::Router, request: Request<Body>) -> axum::response::Response {
    let service = app
        .clone()
        .into_make_service_with_connect_info::<SocketAddr>()
        .oneshot(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("mcp make service");
    service.oneshot(request).await.expect("mcp response")
}

async fn post_mcp(app: &axum::Router, payload: Value) -> (StatusCode, Value) {
    post_raw_mcp(
        app,
        Body::from(norito::json::to_vec(&payload).expect("serialize payload")),
    )
    .await
}

async fn post_raw_mcp(app: &axum::Router, payload: Body) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri("/v1/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .body(payload)
        .expect("valid request");

    let response = call_app(app, request).await;
    let status = response.status();
    let body = read_json_body(response).await;
    (status, body)
}

async fn post_mcp_bytes(app: &axum::Router, payload: Value) -> (StatusCode, Bytes) {
    let request = Request::builder()
        .method("POST")
        .uri("/v1/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            norito::json::to_vec(&payload).expect("serialize payload"),
        ))
        .expect("valid request");

    let response = call_app(app, request).await;
    let status = response.status();
    let body = read_body_bytes(response).await;
    (status, body)
}

async fn post_mcp_with_headers(
    app: &axum::Router,
    payload: Value,
    headers: &[(&str, &str)],
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method("POST")
        .uri("/v1/mcp")
        .header(header::CONTENT_TYPE, "application/json");
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(Body::from(
            norito::json::to_vec(&payload).expect("serialize payload"),
        ))
        .expect("valid request");

    let response = call_app(app, request).await;
    let status = response.status();
    let body = read_json_body(response).await;
    (status, body)
}

async fn call_tool(
    app: &axum::Router,
    id: u64,
    name: &str,
    arguments: Option<Value>,
) -> (StatusCode, Value) {
    let payload = arguments.map_or_else(
        || {
            norito::json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name }
            })
        },
        |arguments| {
            norito::json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            })
        },
    );
    post_mcp(app, payload).await
}

fn assert_forwarded_http_status(response: &Value, tool_name: &str) {
    let status = structured_content(response)
        .get("status")
        .and_then(Value::as_u64);
    assert!(
        status.is_some(),
        "tool `{tool_name}` should return an HTTP status"
    );
    if tool_is_error(response) {
        assert!(
            status.is_some_and(|status| status >= 400),
            "error path for `{tool_name}` should reflect HTTP error status"
        );
    } else {
        assert_eq!(
            status,
            Some(200),
            "successful path for `{tool_name}` should return HTTP 200"
        );
    }
}

async fn list_all_tool_names(app: &axum::Router) -> Vec<String> {
    list_all_tools(app)
        .await
        .iter()
        .map(|tool| {
            tool.get("name")
                .and_then(Value::as_str)
                .expect("tool name")
                .to_owned()
        })
        .collect()
}

async fn list_all_tools(app: &axum::Router) -> Vec<Value> {
    let mut cursor: Option<String> = None;
    let mut seen_cursors = BTreeSet::new();
    let mut tools = Vec::new();

    for _ in 0..TOOL_LIST_PAGE_LIMIT {
        let payload = if let Some(cursor_value) = cursor.clone() {
            norito::json!({
                "jsonrpc": "2.0",
                "id": "tools-page",
                "method": "tools/list",
                "params": {
                    "cursor": cursor_value
                }
            })
        } else {
            norito::json!({
                "jsonrpc": "2.0",
                "id": "tools-page",
                "method": "tools/list"
            })
        };

        let (status, body) = post_mcp(app, payload).await;
        assert_eq!(status, StatusCode::OK);
        let result = body.get("result").expect("tools/list result");
        let page = result
            .get("tools")
            .and_then(Value::as_array)
            .expect("tools array");
        tools.extend(page.iter().cloned());

        let next_cursor = checked_next_tools_cursor(result, cursor.as_deref(), &mut seen_cursors);
        if next_cursor.is_none() {
            return tools;
        }
        cursor = next_cursor;
    }

    panic!("tools/list pagination exceeded {TOOL_LIST_PAGE_LIMIT} pages");
}

async fn find_tool(app: &axum::Router, target_name: &str) -> Value {
    list_all_tools(app)
        .await
        .into_iter()
        .find(|tool| tool.get("name").and_then(Value::as_str) == Some(target_name))
        .unwrap_or_else(|| panic!("tool {target_name} not found in tools/list"))
}

fn checked_next_tools_cursor(
    result: &Value,
    requested_cursor: Option<&str>,
    seen_cursors: &mut BTreeSet<String>,
) -> Option<String> {
    let next_cursor = result
        .get("nextCursor")
        .and_then(Value::as_str)
        .map(str::to_owned)?;
    assert_ne!(
        requested_cursor,
        Some(next_cursor.as_str()),
        "tools/list returned an unchanged nextCursor"
    );
    assert!(
        seen_cursors.insert(next_cursor.clone()),
        "tools/list repeated cursor {next_cursor}"
    );
    Some(next_cursor)
}

fn structured_content(response: &Value) -> &norito::json::Map {
    response
        .get("result")
        .and_then(|value| value.get("structuredContent"))
        .and_then(Value::as_object)
        .expect("structured content")
}

fn tool_is_error(response: &Value) -> bool {
    response
        .get("result")
        .and_then(|value| value.get("isError"))
        .and_then(Value::as_bool)
        .expect("tool isError flag")
}

fn assert_tool_error(response: &Value, context: &str) {
    let result = response
        .get("result")
        .unwrap_or_else(|| panic!("{context}: expected MCP result, got {response:?}"));
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| panic!("{context}: expected MCP isError flag, got {response:?}"));
    assert!(
        is_error,
        "{context}: expected MCP tool error, got {response:?}"
    );
}

fn enable_writer_mcp(cfg: &mut iroha_config::parameters::actual::Root) {
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.profile = iroha_config::parameters::actual::ToriiMcpProfile::Writer;
}

#[tokio::test]
async fn mcp_alias_call_cases_preserve_argument_shapes_and_outcomes() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let cases: Value = norito::json::from_str(include_str!("fixtures/mcp_alias_call_cases.json"))
        .expect("valid MCP alias-call case fixture");
    let cases = cases.as_array().expect("MCP alias-call case array");

    let mut reader_cfg = test_utils::mk_minimal_root_cfg();
    reader_cfg.torii.mcp.enabled = true;
    let reader_app = build_router(reader_cfg);
    let mut writer_cfg = test_utils::mk_minimal_root_cfg();
    enable_writer_mcp(&mut writer_cfg);
    let writer_app = build_router(writer_cfg);

    for case in cases {
        let case_name = case
            .get("case")
            .and_then(Value::as_str)
            .expect("alias-call case name");
        let id = case.get("id").expect("alias-call case id");
        let tool = case
            .get("tool")
            .and_then(Value::as_str)
            .expect("alias-call tool name");
        let arguments = case
            .get("arguments")
            .cloned()
            .expect("alias-call arguments");
        let writer = case
            .get("writer")
            .and_then(Value::as_bool)
            .expect("alias-call writer flag");
        let outcome = case
            .get("outcome")
            .and_then(Value::as_str)
            .expect("alias-call expected outcome");
        let app = if writer { &writer_app } else { &reader_app };

        let (status, call) = post_mcp(
            app,
            norito::json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": tool, "arguments": arguments }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{case_name}: MCP HTTP status");

        let structured = structured_content(&call);
        let http_status = structured.get("status").and_then(Value::as_u64);
        match outcome {
            "error_status" => {
                assert!(tool_is_error(&call), "{case_name}: expected MCP tool error");
                assert!(
                    http_status.is_some_and(|status| status >= 400),
                    "{case_name}: expected rejected HTTP status, got {http_status:?}"
                );
            }
            "success_200" => {
                assert!(
                    !tool_is_error(&call),
                    "{case_name}: expected MCP tool success"
                );
                assert_eq!(http_status, Some(200), "{case_name}: expected HTTP 200");
            }
            "status_present" => assert!(
                http_status.is_some(),
                "{case_name}: expected dispatched HTTP status"
            ),
            "status_or_error" => {
                assert!(
                    http_status.is_some(),
                    "{case_name}: expected dispatched HTTP status"
                );
                if tool_is_error(&call) {
                    assert!(
                        http_status.is_some_and(|status| status >= 400),
                        "{case_name}: expected rejected HTTP status, got {http_status:?}"
                    );
                } else {
                    assert_eq!(http_status, Some(200), "{case_name}: expected HTTP 200");
                }
            }
            unexpected => panic!("{case_name}: unsupported expected outcome `{unexpected}`"),
        }
    }
}

fn assert_openai_compatible_top_level_input_schema(tool_name: &str, schema: &norito::json::Map) {
    assert_eq!(
        schema.get("type").and_then(Value::as_str),
        Some("object"),
        "{tool_name} schema must be a top-level object"
    );
    for keyword in ["anyOf", "oneOf", "allOf", "enum", "not"] {
        assert!(
            !schema.contains_key(keyword),
            "{tool_name} schema should not use top-level {keyword}"
        );
    }
}

#[tokio::test]
async fn mcp_capabilities_endpoint_exposes_server_metadata() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;

    let app = build_router(cfg);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/mcp")
                .body(Body::empty())
                .expect("valid request"),
        )
        .await
        .expect("mcp capability response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = read_json_body(response).await;
    assert_eq!(
        body.get("protocolVersion").and_then(Value::as_str),
        Some("2025-06-18")
    );
    assert_eq!(
        body.get("serverInfo")
            .and_then(|value| value.get("name"))
            .and_then(Value::as_str),
        Some("iroha-torii-mcp")
    );
    assert!(
        body.get("capabilities")
            .and_then(|value| value.get("tools"))
            .and_then(|value| value.get("count"))
            .and_then(Value::as_u64)
            .is_some_and(|count| count > 0),
        "tool count should be present and positive"
    );
    let toolset_version = body["capabilities"]["tools"]["toolsetVersion"]
        .as_str()
        .expect("MCP toolset version");
    assert!(!toolset_version.is_empty());
}

#[tokio::test]
async fn mcp_all_published_tool_schemas_are_openai_compatible_top_level_objects() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.profile = iroha_config::parameters::actual::ToriiMcpProfile::Operator;
    cfg.torii.connect.enabled = true;

    let app = build_router(cfg);
    let tools = list_all_tools(&app).await;
    assert!(
        !tools.is_empty(),
        "tools/list should expose at least one tool"
    );

    for tool in tools {
        let name = tool.get("name").and_then(Value::as_str).expect("tool name");
        let schema = tool
            .get("inputSchema")
            .and_then(Value::as_object)
            .expect("inputSchema object");
        assert_openai_compatible_top_level_input_schema(name, schema);
    }
}

#[tokio::test]
async fn mcp_jsonrpc_initialize_list_and_call_connect_ticket() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.max_tools_per_list = 2;
    cfg.torii.mcp.rate_per_minute = Some(NonZeroU32::new(10_000).expect("nonzero rate"));
    cfg.torii.mcp.burst = Some(NonZeroU32::new(10_000).expect("nonzero burst"));

    let app = build_router(cfg);

    let (status, initialize) = post_mcp(
        &app,
        norito::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        initialize
            .get("result")
            .and_then(|value| value.get("protocolVersion"))
            .and_then(Value::as_str),
        Some("2025-06-18")
    );

    let (status, page1) = post_mcp(
        &app,
        norito::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let page1_tools = page1
        .get("result")
        .and_then(|value| value.get("tools"))
        .and_then(Value::as_array)
        .expect("tools list");
    assert_eq!(page1_tools.len(), 2);
    assert_eq!(
        page1
            .get("result")
            .and_then(|value| value.get("nextCursor"))
            .and_then(Value::as_str),
        Some("2")
    );

    let (status, page2) = post_mcp(
        &app,
        norito::json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/list",
            "params": {
                "cursor": "2"
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let page2_tools = page2
        .get("result")
        .and_then(|value| value.get("tools"))
        .and_then(Value::as_array)
        .expect("tools list page2");
    assert_eq!(page2_tools.len(), 2);
    let connect_ticket_tool = find_tool(&app, "connect.ws.ticket").await;
    assert_eq!(
        connect_ticket_tool.get("name").and_then(Value::as_str),
        Some("connect.ws.ticket"),
        "connect.ws.ticket should be discoverable across paginated tools/list responses"
    );

    let (status, call) = post_mcp(
        &app,
        norito::json!({
            "jsonrpc": "2.0",
            "id": "call-1",
            "method": "tools/call",
            "params": {
                "name": "connect.ws.ticket",
                "arguments": {
                    "sid": "sid-1",
                    "role": "app",
                    "token": "secret-token",
                    "node_url": "https://node.example"
                }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let structured = call
        .get("result")
        .and_then(|value| value.get("structuredContent"))
        .and_then(Value::as_object)
        .expect("structured content");
    assert_eq!(
        structured.get("ws_url").and_then(Value::as_str),
        Some("wss://node.example/v1/connect/ws?sid=sid-1&role=app")
    );
    assert_eq!(
        structured
            .get("authorization_header")
            .and_then(Value::as_str),
        Some("Bearer secret-token")
    );
    assert_eq!(
        structured
            .get("sec_websocket_protocol")
            .and_then(Value::as_str),
        Some("iroha-connect.token.v1.c2VjcmV0LXRva2Vu")
    );
}

#[tokio::test]
async fn mcp_jsonrpc_initialized_notification_returns_accepted_without_body() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.rate_per_minute = Some(NonZeroU32::new(10_000).expect("nonzero rate"));
    cfg.torii.mcp.burst = Some(NonZeroU32::new(10_000).expect("nonzero burst"));

    let app = build_router(cfg);

    let (status, initialize) = post_mcp(
        &app,
        norito::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        initialize.get("result").is_some(),
        "initialize should succeed before the client sends initialized"
    );

    let (status, body) = post_mcp_bytes(
        &app,
        norito::json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(
        body.is_empty(),
        "initialized notification should return 202 with no response body"
    );
}

#[tokio::test]
async fn mcp_jsonrpc_ping_returns_empty_result_object() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.rate_per_minute = Some(NonZeroU32::new(10_000).expect("nonzero rate"));
    cfg.torii.mcp.burst = Some(NonZeroU32::new(10_000).expect("nonzero burst"));

    let app = build_router(cfg);

    let (status, ping) = post_mcp(
        &app,
        norito::json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "ping"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ping.get("id").and_then(Value::as_u64), Some(7));
    assert_eq!(ping.get("result"), Some(&norito::json!({})));
}

#[tokio::test]
async fn mcp_writer_prefix_policy_lists_only_curated_iroha_tools() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.profile = iroha_config::parameters::actual::ToriiMcpProfile::Writer;
    cfg.torii.mcp.allow_tool_prefixes = vec!["iroha.".to_owned()];

    let app = build_router(cfg);
    let names = list_all_tool_names(&app).await;

    assert!(
        !names.is_empty(),
        "writer+allowlist policy should expose tools"
    );
    assert!(
        names.iter().all(|name| name.starts_with("iroha.")),
        "expected only curated iroha.* tools, got {names:?}"
    );
    for required in [
        "iroha.accounts.query",
        "iroha.contracts.call_and_wait",
        "iroha.accounts.onboard",
        "iroha.transactions.submit_and_wait",
    ] {
        assert!(
            names.iter().any(|name| name == required),
            "expected `{required}` in visible tool list, got {names:?}"
        );
    }
    for retired in [
        "iroha.contracts.deploy",
        "iroha.contracts.deploy_bundle",
        "iroha.contracts.deploy_bundles.get",
    ] {
        assert!(
            names.iter().all(|name| name != retired),
            "retired server-side deployment tool leaked into MCP: {retired}"
        );
    }
    assert!(
        !names.iter().any(|name| name.starts_with("torii.")),
        "raw torii.* tools must be hidden by the public allowlist"
    );
    assert!(
        !names.iter().any(|name| name.starts_with("connect.")),
        "connect.* tools must be hidden when the allowlist only permits iroha.*"
    );
}

#[tokio::test]
async fn mcp_writer_prefix_policy_rejects_hidden_raw_tool_calls() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.profile = iroha_config::parameters::actual::ToriiMcpProfile::Writer;
    cfg.torii.mcp.allow_tool_prefixes = vec!["iroha.".to_owned()];

    let app = build_router(cfg);
    let (status, call) = call_tool(&app, 7, "torii.post_v1_pipeline_transactions", None).await;

    assert_eq!(status, StatusCode::OK);
    assert!(
        call.get("error").is_some(),
        "hidden raw tool should be rejected at the JSON-RPC layer"
    );
    assert_eq!(
        call.get("error")
            .and_then(|value| value.get("data"))
            .and_then(|value| value.get("error_code"))
            .and_then(Value::as_str),
        Some("tool_not_allowed")
    );
}

#[tokio::test]
async fn mcp_jsonrpc_rejects_malformed_request_shapes() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;

    let app = build_router(cfg);
    for (label, payload, expected_status, expected_code) in [
        (
            "invalid JSON",
            Body::from("{\"jsonrpc\": \"2.0\", bad"),
            StatusCode::BAD_REQUEST,
            -32700,
        ),
        ("non-object", Body::from("1"), StatusCode::OK, -32600),
        ("empty batch", Body::from("[]"), StatusCode::OK, -32600),
    ] {
        let (status, body) = post_raw_mcp(&app, payload).await;
        assert_eq!(status, expected_status, "{label}");
        assert_eq!(
            body.get("error")
                .and_then(|value| value.get("code"))
                .and_then(Value::as_i64),
            Some(expected_code),
            "{label}"
        );
    }
}

#[tokio::test]
async fn mcp_jsonrpc_requires_exact_string_version() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;

    let app = build_router(cfg);
    for (label, request) in [
        (
            "wrong version",
            norito::json!({
                "jsonrpc": "1.0",
                "id": 7,
                "method": "initialize"
            }),
        ),
        (
            "missing version",
            norito::json!({
                "id": 8,
                "method": "initialize"
            }),
        ),
        (
            "null version",
            norito::json!({
                "jsonrpc": null,
                "id": 9,
                "method": "initialize"
            }),
        ),
        (
            "numeric version",
            norito::json!({
                "jsonrpc": 2,
                "id": 10,
                "method": "initialize"
            }),
        ),
    ] {
        let (status, body) = post_mcp(&app, request).await;

        assert_eq!(status, StatusCode::OK, "{label}");
        assert_eq!(
            body.get("error")
                .and_then(|value| value.get("code"))
                .and_then(Value::as_i64),
            Some(-32600),
            "{label}"
        );
    }
}

#[tokio::test]
async fn mcp_jsonrpc_enforces_rate_limit() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.rate_per_minute = Some(NonZeroU32::new(1).expect("nonzero rate"));
    cfg.torii.mcp.burst = Some(NonZeroU32::new(1).expect("nonzero burst"));

    let app = build_router(cfg);
    let request = norito::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize"
    });

    let (status, _) = post_mcp(&app, request.clone()).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = post_mcp(&app, request).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        body.get("error")
            .and_then(|value| value.get("code"))
            .and_then(Value::as_i64),
        Some(-32029)
    );
}

#[tokio::test]
async fn mcp_jsonrpc_rejects_oversized_payload() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.max_request_bytes = 32;

    let app = build_router(cfg);
    let (status, body) = post_raw_mcp(
        &app,
        Body::from("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\"}"),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        body.get("error")
            .and_then(|value| value.get("code"))
            .and_then(Value::as_i64),
        Some(-32600)
    );
    assert_eq!(
        body.get("error")
            .and_then(|value| value.get("data"))
            .and_then(|value| value.get("max_request_bytes"))
            .and_then(Value::as_u64),
        Some(32)
    );
}

#[tokio::test]
async fn mcp_jsonrpc_batch_returns_per_call_results() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;

    let app = build_router(cfg);
    let (status, body) = post_raw_mcp(
        &app,
        Body::from(
            r#"[{"jsonrpc":"2.0","id":1,"method":"initialize"},{"jsonrpc":"2.0","id":2,"method":"missing.method"}]"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let batch = body.as_array().expect("batch response");
    assert_eq!(batch.len(), 2);
    assert_eq!(
        batch[0]
            .get("result")
            .and_then(|value| value.get("protocolVersion"))
            .and_then(Value::as_str),
        Some("2025-06-18")
    );
    assert_eq!(
        batch[1]
            .get("error")
            .and_then(|value| value.get("code"))
            .and_then(Value::as_i64),
        Some(-32601)
    );
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_unknown_tool_returns_invalid_params() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;

    let app = build_router(cfg);
    let (status, body) = call_tool(&app, 99, "unknown.tool", None).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body.get("error")
            .and_then(|value| value.get("code"))
            .and_then(Value::as_i64),
        Some(-32602)
    );
}

#[tokio::test]
async fn mcp_jsonrpc_rejects_every_unlisted_tool_alias() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.profile = iroha_config::parameters::actual::ToriiMcpProfile::Operator;

    let app = build_router(cfg);
    let names = list_all_tool_names(&app).await;
    assert!(!names.iter().any(|name| name == "torii.post_transaction"));
    assert!(!names.iter().any(|name| name == "torii.healthCheck"));
    assert!(names.iter().any(|name| name == "torii.get_health"));
    assert!(names.iter().any(|name| name == "iroha.transactions.submit"));

    for alias in ["torii.post_transaction", "torii.healthCheck"] {
        let (status, body) = post_mcp(
            &app,
            norito::json!({
                "jsonrpc": "2.0",
                "id": alias,
                "method": "tools/call",
                "params": {
                    "name": alias,
                    "arguments": {}
                }
            }),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body.get("error")
                .and_then(|value| value.get("code"))
                .and_then(Value::as_i64),
            Some(-32602),
            "unlisted alias must be rejected: {alias}"
        );
        assert_eq!(
            body.get("error")
                .and_then(|value| value.get("data"))
                .and_then(|value| value.get("error_code"))
                .and_then(Value::as_str),
            Some("tool_not_found"),
            "unlisted alias must not reach dispatch: {alias}"
        );
    }
}

#[tokio::test]
async fn mcp_jsonrpc_excludes_cataloged_offline_operations_even_for_operator_profile() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.profile = iroha_config::parameters::actual::ToriiMcpProfile::Operator;
    cfg.torii.mcp.expose_operator_routes = true;

    let app = build_router(cfg);
    let names = list_all_tool_names(&app).await;
    let excluded = [
        "torii.get_v1_offline_readiness",
        "torii.post_v1_offline_top_up",
        "torii.post_v1_offline_redeem",
        "torii.get_v1_offline_operations_operation_id",
    ];
    for name in excluded {
        assert!(
            !names.iter().any(|candidate| candidate == name),
            "catalog-excluded offline operation leaked into tools/list: {name}"
        );

        let (status, body) = post_mcp(
            &app,
            norito::json!({
                "jsonrpc": "2.0",
                "id": name,
                "method": "tools/call",
                "params": {
                    "name": name,
                    "arguments": {}
                }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body.get("error")
                .and_then(|value| value.get("data"))
                .and_then(|value| value.get("error_code"))
                .and_then(Value::as_str),
            Some("tool_not_found"),
            "catalog-excluded offline operation must not be callable: {name}"
        );
    }

    assert!(names.iter().any(|name| name == "iroha.health"));
    assert!(names.iter().any(|name| name == "iroha.transactions.submit"));
}

#[tokio::test]
async fn mcp_jsonrpc_uncataloged_openapi_operation_fails_closed() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.profile = iroha_config::parameters::actual::ToriiMcpProfile::Operator;
    cfg.torii.mcp.expose_operator_routes = true;

    let app = build_router(cfg);
    let unprojected_name = "torii.get_v1_accounts";
    let names = list_all_tool_names(&app).await;
    assert!(
        !names.iter().any(|name| name == unprojected_name),
        "OpenAPI presence without an exact catalog MCP projection must not publish a tool"
    );

    let (status, body) = post_mcp(
        &app,
        norito::json!({
            "jsonrpc": "2.0",
            "id": "uncataloged-openapi",
            "method": "tools/call",
            "params": {
                "name": unprojected_name,
                "arguments": {}
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body.get("error")
            .and_then(|value| value.get("data"))
            .and_then(|value| value.get("error_code"))
            .and_then(Value::as_str),
        Some("tool_not_found"),
        "uncataloged OpenAPI operations must be rejected before dispatch"
    );
}

#[tokio::test]
async fn mcp_jsonrpc_rejects_manual_tools_without_catalog_projection() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.profile = iroha_config::parameters::actual::ToriiMcpProfile::Operator;
    cfg.torii.mcp.expose_operator_routes = true;

    let app = build_router(cfg);
    let names = list_all_tool_names(&app).await;
    let excluded = [
        "iroha.status",
        "iroha.time.now",
        "iroha.time.status",
        "iroha.ledger.headers",
        "iroha.ledger.state_root",
        "iroha.ledger.state_proof",
        "iroha.ledger.block_proof",
        "iroha.proofs.get",
        "iroha.proofs.retention",
    ];
    for name in excluded {
        assert!(
            !names.iter().any(|candidate| candidate == name),
            "non-projected manual tool leaked into tools/list: {name}"
        );

        let (status, body) = post_mcp(
            &app,
            norito::json!({
                "jsonrpc": "2.0",
                "id": name,
                "method": "tools/call",
                "params": {
                    "name": name,
                    "arguments": {}
                }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body.get("error")
                .and_then(|value| value.get("data"))
                .and_then(|value| value.get("error_code"))
                .and_then(Value::as_str),
            Some("tool_not_found"),
            "non-projected manual tool must not be callable: {name}"
        );
    }

    assert!(names.iter().any(|name| name == "iroha.health"));
    assert!(names.iter().any(|name| name == "iroha.queries.submit"));
    assert!(names.iter().any(|name| name == "iroha.transactions.submit"));
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_openapi_healthcheck_dispatches_route() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;

    let app = build_router(cfg);
    let (status, call) = call_tool(&app, 100, "torii.get_health", None).await;

    assert_eq!(status, StatusCode::OK);
    assert!(
        !tool_is_error(&call),
        "health check should not be an MCP error"
    );
    let structured = call
        .get("result")
        .and_then(|value| value.get("structuredContent"))
        .and_then(Value::as_object)
        .expect("structured content");
    assert_eq!(structured.get("status").and_then(Value::as_u64), Some(200));
    assert_eq!(
        structured.get("body").and_then(Value::as_str),
        Some("Healthy")
    );
    assert!(
        structured
            .get("content_type")
            .and_then(Value::as_str)
            .is_some_and(|content_type| content_type.contains("text/plain")),
        "expected text/plain content type"
    );
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_openapi_healthcheck_requires_token_when_enabled() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.require_api_token = true;
    cfg.torii.api_tokens = vec!["mcp-token".to_owned()];

    let app = build_router(cfg);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/mcp")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    norito::json::to_vec(&norito::json!({
                        "jsonrpc": "2.0",
                        "id": 101,
                        "method": "tools/call",
                        "params": {
                            "name": "torii.get_health"
                        }
                    }))
                    .expect("serialize payload"),
                ))
                .expect("valid request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn retired_transaction_status_alias_is_not_mounted() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let app = build_router(test_utils::mk_minimal_root_cfg());
    let response = call_app(
        &app,
        Request::builder()
            .uri("/v1/transactions/status")
            .body(Body::empty())
            .expect("retired status request"),
    )
    .await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_openapi_healthcheck_accepts_token_from_mcp_request_headers() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.require_api_token = true;
    cfg.torii.api_tokens = vec!["mcp-token".to_owned()];

    let app = build_router(cfg);
    let (status, call) = post_mcp_with_headers(
        &app,
        norito::json!({
            "jsonrpc": "2.0",
            "id": 103,
            "method": "tools/call",
            "params": {
                "name": "torii.get_health"
            }
        }),
        &[("x-api-token", "mcp-token")],
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    let structured = call
        .get("result")
        .and_then(|value| value.get("structuredContent"))
        .and_then(Value::as_object)
        .expect("structured content");
    assert_eq!(structured.get("status").and_then(Value::as_u64), Some(200));
    assert_eq!(
        structured.get("body").and_then(Value::as_str),
        Some("Healthy")
    );
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_projected_node_operational_endpoints_dispatch() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;

    let app = build_router(cfg);
    for (id, tool_name) in [
        (1031, "iroha.health"),
        (1033, "iroha.parameters.get"),
        (1034, "iroha.node.capabilities"),
        (1037, "torii.get_v1_api_version"),
    ] {
        let (status, call) = call_tool(&app, id, tool_name, None).await;

        assert_eq!(status, StatusCode::OK);
        let structured = structured_content(&call);
        let http_status = structured.get("status").and_then(Value::as_u64);
        assert!(
            !tool_is_error(&call),
            "projected operational tool `{tool_name}` should not be an MCP tool error"
        );
        assert_eq!(
            http_status,
            Some(200),
            "projected operational tool `{tool_name}` should return HTTP 200 in test harness"
        );
    }
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_agent_alias_sumeragi_commit_certificates_accepts_flat_query_fields()
{
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;

    let app = build_router(cfg);
    let (status, call) = call_tool(
        &app,
        1038,
        "iroha.sumeragi.commit_certificates",
        Some(norito::json!({ "from": 1, "limit": 1 })),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_forwarded_http_status(&call, "iroha.sumeragi.commit_certificates");
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_agent_alias_sumeragi_endpoints_dispatch() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.profile = iroha_config::parameters::actual::ToriiMcpProfile::Operator;

    let app = build_router(cfg);
    for (id, tool_name, arguments) in [
        (
            1039,
            "iroha.sumeragi.validator_sets.list",
            norito::json!({}),
        ),
        (
            1040,
            "iroha.sumeragi.validator_sets.get",
            norito::json!({
                "block_height": 1
            }),
        ),
        (1042, "iroha.sumeragi.pacemaker", norito::json!({})),
        (1043, "iroha.sumeragi.phases", norito::json!({})),
        (1044, "iroha.sumeragi.params", norito::json!({})),
        (1045, "iroha.sumeragi.status", norito::json!({})),
        (1046, "iroha.sumeragi.leader", norito::json!({})),
        (1047, "iroha.sumeragi.qc", norito::json!({})),
        (1048, "iroha.sumeragi.checkpoints", norito::json!({})),
        (1049, "iroha.sumeragi.consensus_keys", norito::json!({})),
        (1050, "iroha.sumeragi.bls_keys", norito::json!({})),
        (1051, "iroha.sumeragi.key_lifecycle", norito::json!({})),
        (1052, "iroha.sumeragi.telemetry", norito::json!({})),
        (
            1054,
            "iroha.sumeragi.commit_qc.get",
            norito::json!({
                "hash": "0xabc123"
            }),
        ),
        (1056, "iroha.sumeragi.evidence.count", norito::json!({})),
        (1057, "iroha.sumeragi.evidence.list", norito::json!({})),
        (
            1065,
            "iroha.sumeragi.evidence.submit",
            norito::json!({
                "evidence_hex": "deadbeef"
            }),
        ),
        (
            1060,
            "iroha.sumeragi.vrf.penalties",
            norito::json!({
                "epoch": 0
            }),
        ),
        (
            1061,
            "iroha.sumeragi.vrf.epoch",
            norito::json!({
                "epoch": 0
            }),
        ),
        (1062, "iroha.sumeragi.vrf.commit", norito::json!({})),
        (1063, "iroha.sumeragi.vrf.reveal", norito::json!({})),
    ] {
        let (status, call) = call_tool(&app, id, tool_name, Some(arguments)).await;
        assert_eq!(status, StatusCode::OK);
        assert_forwarded_http_status(&call, tool_name);
    }
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_agent_alias_da_read_endpoints_dispatch() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;

    let app = build_router(cfg);
    for (id, tool_name, arguments) in [
        (1045, "iroha.da.proof_policies", norito::json!({})),
        (1046, "iroha.da.proof_policy_snapshot", norito::json!({})),
        (
            1047,
            "iroha.da.manifests.get",
            norito::json!({
                "id": "manifest-ticket-001"
            }),
        ),
    ] {
        let (status, call) = call_tool(&app, id, tool_name, Some(arguments)).await;
        assert_eq!(status, StatusCode::OK);
        assert_forwarded_http_status(&call, tool_name);
    }
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_agent_alias_da_ingest_accepts_body() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    enable_writer_mcp(&mut cfg);

    let app = build_router(cfg);
    let tool_name = "iroha.da.ingest";
    let (status, call) =
        call_tool(&app, 1048, tool_name, Some(norito::json!({ "body": {} }))).await;
    assert_eq!(status, StatusCode::OK);
    assert_forwarded_http_status(&call, tool_name);
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_agent_alias_da_proof_endpoints_accept_body() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    enable_writer_mcp(&mut cfg);

    let app = build_router(cfg);
    for (id, tool_name) in [
        (1048, "iroha.da.commitments.list"),
        (1049, "iroha.da.commitments.prove"),
        (1050, "iroha.da.commitments.verify"),
        (1058, "iroha.da.pin_intents.list"),
        (1059, "iroha.da.pin_intents.prove"),
        (1060, "iroha.da.pin_intents.verify"),
    ] {
        let (status, call) =
            call_tool(&app, id, tool_name, Some(norito::json!({ "body": {} }))).await;
        assert_eq!(status, StatusCode::OK);
        assert_forwarded_http_status(&call, tool_name);
    }
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_agent_alias_runtime_endpoints_dispatch() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;

    let app = build_router(cfg);
    for (id, tool_name) in [
        (1051, "iroha.runtime.abi.active"),
        (1052, "iroha.runtime.abi.hash"),
        (1053, "iroha.runtime.metrics"),
        (1054, "iroha.runtime.upgrades.list"),
    ] {
        let (status, call) = call_tool(&app, id, tool_name, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_forwarded_http_status(&call, tool_name);
    }
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_agent_alias_runtime_upgrade_mutation_endpoints_dispatch() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    enable_writer_mcp(&mut cfg);

    let app = build_router(cfg);
    for (id, tool_name, arguments) in [
        (
            1055,
            "iroha.runtime.upgrades.propose",
            norito::json!({ "body": {} }),
        ),
        (
            1056,
            "iroha.runtime.upgrades.activate",
            norito::json!({
                "upgrade_id": "upgrade-001",
                "body": {}
            }),
        ),
        (
            1057,
            "iroha.runtime.upgrades.cancel",
            norito::json!({
                "id": "upgrade-001",
                "body": {}
            }),
        ),
    ] {
        let (status, call) = call_tool(&app, id, tool_name, Some(arguments)).await;
        assert_eq!(status, StatusCode::OK);
        assert_forwarded_http_status(&call, tool_name);
    }
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_finality_endpoints_accept_block_height_shortcut() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;

    let app = build_router(cfg);
    for (id, tool_name) in [
        (1041, "iroha.bridge.finality.proof"),
        (1042, "iroha.bridge.finality.bundle"),
    ] {
        let (status, call) = call_tool(
            &app,
            id,
            tool_name,
            Some(norito::json!({ "block_height": 1 })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_forwarded_http_status(&call, tool_name);
    }
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_uncataloged_proof_query_dispatches() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;

    let app = build_router(cfg);
    let tool_name = "iroha.proofs.query";
    let (status, call) =
        call_tool(&app, 10311, tool_name, Some(norito::json!({ "body": {} }))).await;
    assert_eq!(status, StatusCode::OK);
    assert_forwarded_http_status(&call, tool_name);
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_agent_alias_gov_endpoints_dispatch() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.profile = iroha_config::parameters::actual::ToriiMcpProfile::Operator;

    let app = build_router(cfg);
    for (id, tool_name, arguments) in [
        (
            10320,
            "iroha.gov.contract.get",
            norito::json!({
                "contract_address": "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7"
            }),
        ),
        (
            10321,
            "iroha.gov.proposals.deploy_contract",
            norito::json!({
                "body": {}
            }),
        ),
        (
            10322,
            "iroha.gov.proposals.get",
            norito::json!({
                "proposal_id": "proposal-001"
            }),
        ),
        (
            10323,
            "iroha.gov.locks.get",
            norito::json!({
                "rid": "referendum-001"
            }),
        ),
        (
            10324,
            "iroha.gov.referenda.get",
            norito::json!({
                "referendum_id": "referendum-001"
            }),
        ),
        (
            10325,
            "iroha.gov.tally.get",
            norito::json!({
                "tally_id": "tally-001"
            }),
        ),
        (
            10326,
            "iroha.gov.ballots.zk",
            norito::json!({
                "body": {}
            }),
        ),
        (
            10327,
            "iroha.gov.ballots.zk_v1",
            norito::json!({
                "body": {}
            }),
        ),
        (
            10328,
            "iroha.gov.ballots.zk_v1.ballot_proof",
            norito::json!({
                "body": {}
            }),
        ),
        (
            10329,
            "iroha.gov.ballots.plain",
            norito::json!({
                "body": {}
            }),
        ),
        (
            10330,
            "iroha.gov.protected_namespaces.list",
            norito::json!({}),
        ),
        (
            10331,
            "iroha.gov.protected_namespaces.update",
            norito::json!({
                "body": {}
            }),
        ),
        (10332, "iroha.gov.unlocks.stats", norito::json!({})),
        (10333, "iroha.gov.council.current", norito::json!({})),
        (
            10338,
            "iroha.gov.enact",
            norito::json!({
                "body": {}
            }),
        ),
        (
            10339,
            "iroha.gov.finalize",
            norito::json!({
                "body": {}
            }),
        ),
    ] {
        let (status, call) = call_tool(&app, id, tool_name, Some(arguments)).await;
        assert_eq!(status, StatusCode::OK);
        assert_forwarded_http_status(&call, tool_name);
    }
}

#[tokio::test]
async fn mcp_contract_aliases_dispatch_and_surface_submit_errors() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.profile = iroha_config::parameters::actual::ToriiMcpProfile::Operator;

    let app = build_router(cfg);
    let (status, call) = call_tool(
        &app,
        10403,
        "iroha.contracts.call",
        Some(norito::json!({ "body": {} })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(call.get("result").is_some());
    assert!(
        structured_content(&call)
            .get("status")
            .and_then(Value::as_u64)
            .is_some(),
        "contract call should dispatch and return an HTTP status"
    );

    let (status, call) = call_tool(
        &app,
        10408,
        "iroha.contracts.call_and_wait",
        Some(norito::json!({
            "body": {},
            "timeout_ms": 1000,
            "poll_interval_ms": 100
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        tool_is_error(&call),
        "invalid contract call payload should be surfaced as MCP tool error"
    );
    let structured = structured_content(&call);
    assert!(
        structured
            .get("status")
            .and_then(Value::as_u64)
            .is_some_and(|status| status >= 400),
        "expected contract call-and-wait alias to surface submit HTTP error"
    );
}

#[tokio::test]
async fn retired_server_contract_deploy_mcp_tools_are_not_callable() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;

    let app = build_router(cfg);
    for (id, name) in [
        (10410, "iroha.contracts.deploy"),
        (10411, "iroha.contracts.deploy_bundle"),
        (10412, "iroha.contracts.deploy_bundles.get"),
    ] {
        let (status, call) = call_tool(&app, id, name, Some(norito::json!({}))).await;

        assert_eq!(status, StatusCode::OK);
        assert!(
            tool_is_error(&call),
            "retired tool remained callable: {name}"
        );
    }
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_agent_alias_musubi_search_accepts_flat_query_fields() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;

    let app = build_router(cfg);
    let (status, call) = call_tool(
        &app,
        10622301,
        "iroha.musubi.search",
        Some(norito::json!({
            "query": "swap",
            "namespace": "dex.universal",
            "limit": 10
        })),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert!(
        !tool_is_error(&call),
        "Musubi search alias with flat query fields should dispatch successfully"
    );
    let structured = structured_content(&call);
    assert_eq!(structured.get("status").and_then(Value::as_u64), Some(200));
    assert!(
        structured
            .get("body")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty),
        "empty registry should return an empty package list"
    );
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_agent_alias_musubi_yank_instruction_builds_unsigned_payload() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;

    let app = build_router(cfg);
    let (status, call) = call_tool(
        &app,
        10622302,
        "iroha.musubi.instructions.yank_release",
        Some(norito::json!({
            "package": "dex.universal/swap-core@1.2.3",
            "reason": "bad archive"
        })),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert!(
        !tool_is_error(&call),
        "Musubi yank instruction builder should return an unsigned payload"
    );
    let structured = structured_content(&call);
    assert_eq!(structured.get("status").and_then(Value::as_u64), Some(200));
    let body = structured
        .get("body")
        .and_then(Value::as_object)
        .expect("instruction response body");
    assert_eq!(
        body.get("wire_id").and_then(Value::as_str),
        Some("iroha.musubi.release.yank")
    );
    assert!(
        body.get("instruction_base64")
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty()),
        "instruction base64 should be present"
    );
    assert!(
        !body.contains_key("private_key"),
        "instruction builders must not accept or return private keys"
    );
}

#[tokio::test]
async fn mcp_musubi_instruction_schemas_do_not_publish_private_key_fields() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.profile = iroha_config::parameters::actual::ToriiMcpProfile::Operator;

    let app = build_router(cfg);
    for tool_name in [
        "iroha.musubi.instructions.publish_release",
        "iroha.musubi.instructions.yank_release",
        "iroha.musubi.instructions.set_alias",
        "iroha.musubi.instructions.assert_release_exists",
    ] {
        let tool = find_tool(&app, tool_name).await;
        let schema = tool.get("inputSchema").expect("input schema");
        let encoded = norito::json::to_string(schema).expect("schema JSON");
        assert!(
            !encoded.contains("private_key") && !encoded.contains("authority"),
            "Musubi pre-signing tool `{tool_name}` must not publish server-side signing fields"
        );
    }
}

#[tokio::test]
async fn mcp_jsonrpc_tools_call_agent_alias_subscription_actions_accept_flat_subscription_id() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    enable_writer_mcp(&mut cfg);

    let app = build_router(cfg);
    for (id, tool_name) in [
        (10622341, "iroha.subscriptions.pause"),
        (10622342, "iroha.subscriptions.resume"),
        (10622343, "iroha.subscriptions.keep"),
        (10622344, "iroha.subscriptions.usage"),
        (10622345, "iroha.subscriptions.charge_now"),
    ] {
        let (status, call) = call_tool(
            &app,
            id,
            tool_name,
            Some(norito::json!({
                "subscription_id": "not-a-subscription-id",
                "body": {}
            })),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert!(
            tool_is_error(&call),
            "invalid subscription id should be marked as MCP tool error for `{tool_name}`"
        );
        let structured = structured_content(&call);
        assert!(
            structured
                .get("status")
                .and_then(Value::as_u64)
                .is_some_and(|status| status >= 400),
            "expected invalid subscription id to be rejected by `{tool_name}`"
        );
    }
}

#[tokio::test]
async fn mcp_binary_submit_tools_dispatch_and_reject_invalid_payloads() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.profile = iroha_config::parameters::actual::ToriiMcpProfile::Operator;

    let app = build_router(cfg);
    for (id, tool_name, body_base64) in [
        (112, "iroha.transactions.submit", "AQIDBA"),
        (1133, "iroha.queries.submit", "AQIDBA=="),
    ] {
        let (status, call) = call_tool(
            &app,
            id,
            tool_name,
            Some(norito::json!({ "body_base64": body_base64 })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_tool_error(&call, "invalid signed bytes should be an MCP tool error");
        assert!(
            structured_content(&call)
                .get("status")
                .and_then(Value::as_u64)
                .is_some_and(|status| status >= 400),
            "expected invalid Norito bytes to be rejected for `{tool_name}`"
        );
    }
}

#[tokio::test]
async fn mcp_binary_submit_tools_reject_unknown_payload_fields() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = true;
    cfg.torii.mcp.profile = iroha_config::parameters::actual::ToriiMcpProfile::Operator;

    let app = build_router(cfg);
    for (id, tool_name, arguments) in [
        (
            1131,
            "iroha.transactions.submit",
            norito::json!({ "wire_hex": "01020304" }),
        ),
        (
            1134,
            "iroha.queries.submit",
            norito::json!({ "wire_hex": "01020304" }),
        ),
        (
            1132,
            "iroha.transactions.submit_and_wait",
            norito::json!({
                "wire_hex": "01020304",
                "timeout_ms": 1000,
                "poll_interval_ms": 100
            }),
        ),
    ] {
        let (status, call) = call_tool(&app, id, tool_name, Some(arguments)).await;
        assert_eq!(status, StatusCode::OK);
        assert_tool_error(
            &call,
            "unknown signed payload field should be an MCP tool error",
        );
        let message = structured_content(&call)
            .get("message")
            .and_then(Value::as_str)
            .expect("tool error message");
        assert!(message.contains("wire_hex"), "tool: {tool_name}");
        assert!(message.contains("body_base64"), "tool: {tool_name}");
    }
}

#[tokio::test]
async fn mcp_iso20022_alias_shortcuts_dispatch_and_surface_http_errors() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    enable_writer_mcp(&mut cfg);

    let app = build_router(cfg);
    for (id, tool_name, arguments) in [
        (
            1135,
            "iroha.iso20022.pacs008.submit",
            norito::json!({ "message_xml": "<Document/>" }),
        ),
        (
            1136,
            "iroha.iso20022.pacs009.submit",
            norito::json!({ "xml": "<Document/>" }),
        ),
        (
            1137,
            "iroha.iso20022.status.get",
            norito::json!({ "message_id": "msg-001" }),
        ),
    ] {
        let (status, call) = call_tool(&app, id, tool_name, Some(arguments)).await;
        assert_eq!(status, StatusCode::OK);
        assert_tool_error(&call, "ISO alias should surface bridge HTTP errors");
        assert!(
            structured_content(&call)
                .get("status")
                .and_then(Value::as_u64)
                .is_some_and(|status| status >= 400),
            "expected `{tool_name}` to dispatch and surface non-success status"
        );
    }
}

#[tokio::test]
async fn mcp_jsonrpc_connect_session_create_and_ticket_dispatches_routes() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    enable_writer_mcp(&mut cfg);
    cfg.torii.connect.enabled = true;

    let app = build_router(cfg);
    for (id, tool_name, sid_bytes, role, token_key) in [
        (
            1078,
            "connect.session.create_and_ticket",
            [0x77u8; 32],
            "app",
            "token_app",
        ),
        (
            1079,
            "iroha.connect.session.create_and_ticket",
            [0x78u8; 32],
            "wallet",
            "token_wallet",
        ),
    ] {
        let sid = B64.encode(sid_bytes);
        let (status, call) = call_tool(
            &app,
            id,
            tool_name,
            Some(norito::json!({
                "session_id": sid,
                "role": role,
                "node_url": "https://node.example"
            })),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert!(
            !tool_is_error(&call),
            "create-and-ticket alias `{tool_name}` should not be an MCP tool error"
        );
        let structured = structured_content(&call);
        assert_eq!(structured.get("status").and_then(Value::as_u64), Some(200));
        assert_eq!(
            structured.get("sid").and_then(Value::as_str),
            Some(sid.as_str())
        );
        assert_eq!(structured.get("role").and_then(Value::as_str), Some(role));

        let create = structured
            .get("create")
            .and_then(Value::as_object)
            .expect("create response");
        assert_eq!(create.get("status").and_then(Value::as_u64), Some(200));
        let create_body = create
            .get("body")
            .and_then(Value::as_object)
            .expect("create response body");
        let token = create_body
            .get(token_key)
            .and_then(Value::as_str)
            .expect("role token in create response");

        let ticket = structured
            .get("ticket")
            .and_then(Value::as_object)
            .expect("ticket payload");
        assert_eq!(
            ticket.get("ws_url").and_then(Value::as_str),
            Some(format!("wss://node.example/v1/connect/ws?sid={sid}&role={role}").as_str())
        );
        assert_eq!(
            ticket.get("authorization_header").and_then(Value::as_str),
            Some(format!("Bearer {token}").as_str())
        );
    }
}

#[tokio::test]
async fn mcp_jsonrpc_connect_session_create_generates_sid_when_omitted() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    enable_writer_mcp(&mut cfg);
    cfg.torii.connect.enabled = true;

    let app = build_router(cfg);
    for (id, tool_name) in [
        (2080, "connect.session.create"),
        (2081, "iroha.connect.session.create"),
    ] {
        let (status, call) = call_tool(
            &app,
            id,
            tool_name,
            Some(norito::json!({ "node_url": "https://node.example" })),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert!(
            !tool_is_error(&call),
            "create alias `{tool_name}` should auto-generate sid"
        );
        let structured = structured_content(&call);
        assert_eq!(structured.get("status").and_then(Value::as_u64), Some(200));
        let body = structured
            .get("body")
            .and_then(Value::as_object)
            .expect("create response body");
        let sid = body
            .get("sid")
            .and_then(Value::as_str)
            .expect("generated sid");
        let sid_bytes = B64.decode(sid).expect("base64url sid");
        assert_eq!(sid_bytes.len(), 32, "sid should be 32 bytes");
    }
}

#[tokio::test]
async fn mcp_jsonrpc_connect_session_create_and_ticket_generates_sid_when_omitted() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    enable_writer_mcp(&mut cfg);
    cfg.torii.connect.enabled = true;

    let app = build_router(cfg);
    for (id, tool_name, role) in [
        (2082, "connect.session.create_and_ticket", "app"),
        (2083, "iroha.connect.session.create_and_ticket", "wallet"),
    ] {
        let (status, call) = call_tool(
            &app,
            id,
            tool_name,
            Some(norito::json!({
                "role": role,
                "node_url": "https://node.example"
            })),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert!(
            !tool_is_error(&call),
            "create-and-ticket alias `{tool_name}` should auto-generate sid"
        );
        let structured = structured_content(&call);
        let sid = structured
            .get("sid")
            .and_then(Value::as_str)
            .expect("generated sid");
        assert_eq!(B64.decode(sid).expect("base64url sid").len(), 32);
        assert_eq!(structured.get("role").and_then(Value::as_str), Some(role));
        let ticket = structured
            .get("ticket")
            .and_then(Value::as_object)
            .expect("ticket payload");
        assert_eq!(
            ticket.get("ws_url").and_then(Value::as_str),
            Some(format!("wss://node.example/v1/connect/ws?sid={sid}&role={role}").as_str())
        );
    }
}

#[tokio::test]
async fn mcp_jsonrpc_connect_session_create_and_ticket_surfaces_create_error() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    enable_writer_mcp(&mut cfg);
    cfg.torii.connect.enabled = true;

    let app = build_router(cfg);
    for (id, tool_name) in [
        (1080, "connect.session.create_and_ticket"),
        (1081, "iroha.connect.session.create_and_ticket"),
    ] {
        let (status, call) = call_tool(
            &app,
            id,
            tool_name,
            Some(norito::json!({
                "sid": "not_base64url",
                "role": "app",
                "node_url": "https://node.example"
            })),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert!(
            tool_is_error(&call),
            "create-and-ticket alias `{tool_name}` should surface create errors"
        );
        let structured = structured_content(&call);
        assert!(
            structured
                .get("status")
                .and_then(Value::as_u64)
                .is_some_and(|status| status >= 400),
            "expected create error status to be forwarded unchanged"
        );
        assert!(
            structured.get("ticket").is_none(),
            "error response should be raw create response without ticket payload"
        );
    }
}

#[tokio::test]
async fn mcp_jsonrpc_connect_session_lifecycle_dispatches_routes() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    enable_writer_mcp(&mut cfg);
    cfg.torii.connect.enabled = true;

    let app = build_router(cfg);
    let sid = B64.encode([0x55u8; 32]);

    let (status, create_call) = call_tool(
        &app,
        108,
        "connect.session.create",
        Some(norito::json!({ "session_id": sid })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !tool_is_error(&create_call),
        "session creation should not be an MCP tool error"
    );
    let create_structured = structured_content(&create_call);
    assert_eq!(
        create_structured.get("status").and_then(Value::as_u64),
        Some(200)
    );
    let create_body = create_structured
        .get("body")
        .and_then(Value::as_object)
        .expect("session create body");
    assert_eq!(
        create_body.get("sid").and_then(Value::as_str),
        Some(sid.as_str())
    );
    assert!(
        create_body
            .get("token_app")
            .and_then(Value::as_str)
            .is_some_and(|token| !token.is_empty()),
        "session create response should contain token_app"
    );
    assert!(
        create_body
            .get("token_wallet")
            .and_then(Value::as_str)
            .is_some_and(|token| !token.is_empty()),
        "session create response should contain token_wallet"
    );
    assert!(
        create_body
            .get("token_management")
            .and_then(Value::as_str)
            .is_some_and(|token| !token.is_empty()),
        "session create response should contain token_management"
    );
    let token_app = create_body
        .get("token_app")
        .and_then(Value::as_str)
        .expect("token_app present")
        .to_owned();
    let token_wallet = create_body
        .get("token_wallet")
        .and_then(Value::as_str)
        .expect("token_wallet present")
        .to_owned();
    let token_management = create_body
        .get("token_management")
        .and_then(Value::as_str)
        .expect("token_management present")
        .to_owned();

    let (status, ws_ticket_app_call) = call_tool(
        &app,
        109,
        "connect.ws.ticket",
        Some(norito::json!({
            "session_id": sid,
            "role": "app",
            "token_app": token_app,
            "node_url": "https://node.example"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !tool_is_error(&ws_ticket_app_call),
        "ticket generation should not be an MCP tool error"
    );
    let ws_ticket_app = structured_content(&ws_ticket_app_call);
    assert_eq!(
        ws_ticket_app.get("ws_url").and_then(Value::as_str),
        Some(
            "wss://node.example/v1/connect/ws?sid=VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVU&role=app"
        )
    );
    assert_eq!(
        ws_ticket_app
            .get("authorization_header")
            .and_then(Value::as_str),
        Some(format!("Bearer {token_app}").as_str())
    );
    assert_eq!(
        ws_ticket_app
            .get("sec_websocket_protocol")
            .and_then(Value::as_str),
        Some(
            format!(
                "iroha-connect.token.v1.{}",
                B64.encode(token_app.as_bytes())
            )
            .as_str()
        )
    );

    let (status, ws_ticket_wallet_call) = call_tool(
        &app,
        110,
        "connect.ws.ticket",
        Some(norito::json!({
            "sid": sid,
            "role": "wallet",
            "token_wallet": token_wallet,
            "node_url": "https://node.example"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !tool_is_error(&ws_ticket_wallet_call),
        "wallet ticket generation should not be an MCP tool error"
    );
    let ws_ticket_wallet = structured_content(&ws_ticket_wallet_call);
    assert_eq!(
        ws_ticket_wallet
            .get("authorization_header")
            .and_then(Value::as_str),
        Some(format!("Bearer {token_wallet}").as_str())
    );

    let (status, status_call) = call_tool(&app, 111, "connect.status", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !tool_is_error(&status_call),
        "connect status should not be an MCP tool error"
    );
    let status_structured = structured_content(&status_call);
    assert_eq!(
        status_structured.get("status").and_then(Value::as_u64),
        Some(200)
    );

    let (status, delete_call) = call_tool(
        &app,
        112,
        "connect.session.delete",
        Some(norito::json!({
            "path": { "session_id": sid },
            "token_management": token_management
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !tool_is_error(&delete_call),
        "successful delete should not be an MCP tool error"
    );
    let delete_structured = structured_content(&delete_call);
    assert_eq!(
        delete_structured.get("status").and_then(Value::as_u64),
        Some(204)
    );

    let (status, delete_again_call) = call_tool(
        &app,
        113,
        "connect.session.delete",
        Some(norito::json!({
            "sid": sid,
            "token_management": token_management
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        tool_is_error(&delete_again_call),
        "404 delete should be marked as MCP tool error"
    );
    let delete_again_structured = structured_content(&delete_again_call);
    assert_eq!(
        delete_again_structured
            .get("status")
            .and_then(Value::as_u64),
        Some(404)
    );
}

#[tokio::test]
async fn mcp_jsonrpc_connect_alias_lifecycle_dispatches_routes() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    enable_writer_mcp(&mut cfg);
    cfg.torii.connect.enabled = true;

    let app = build_router(cfg);
    let sid = B64.encode([0x66u8; 32]);

    let (status, create_call) = call_tool(
        &app,
        114,
        "iroha.connect.session.create",
        Some(norito::json!({ "session_id": sid })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !tool_is_error(&create_call),
        "connect alias create should not be an MCP tool error"
    );
    let create_structured = structured_content(&create_call);
    assert_eq!(
        create_structured.get("status").and_then(Value::as_u64),
        Some(200)
    );
    let create_body = create_structured
        .get("body")
        .and_then(Value::as_object)
        .expect("session create body");
    let token_app = create_body
        .get("token_app")
        .and_then(Value::as_str)
        .expect("token_app present")
        .to_owned();
    let token_management = create_body
        .get("token_management")
        .and_then(Value::as_str)
        .expect("token_management present")
        .to_owned();

    let (status, ticket_call) = call_tool(
        &app,
        115,
        "iroha.connect.ws.ticket",
        Some(norito::json!({
            "session_id": sid,
            "role": "app",
            "token_app": token_app,
            "node_url": "https://node.example"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !tool_is_error(&ticket_call),
        "connect alias ticket should not be an MCP tool error"
    );
    let ticket_structured = structured_content(&ticket_call);
    assert_eq!(
        ticket_structured.get("ws_url").and_then(Value::as_str),
        Some(
            "wss://node.example/v1/connect/ws?sid=ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY&role=app"
        )
    );

    let (status, status_call) = call_tool(&app, 116, "iroha.connect.status", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !tool_is_error(&status_call),
        "connect alias status should not be an MCP tool error"
    );
    let status_structured = structured_content(&status_call);
    assert_eq!(
        status_structured.get("status").and_then(Value::as_u64),
        Some(200)
    );

    let (status, delete_call) = call_tool(
        &app,
        117,
        "iroha.connect.session.delete",
        Some(norito::json!({
            "path": { "session_id": sid },
            "token_management": token_management
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !tool_is_error(&delete_call),
        "connect alias delete should not be an MCP tool error"
    );
    let delete_structured = structured_content(&delete_call);
    assert_eq!(
        delete_structured.get("status").and_then(Value::as_u64),
        Some(204)
    );
}

#[tokio::test]
async fn mcp_routes_remain_registered_and_report_disabled_state() {
    let _data_dir = test_utils::TestDataDirGuard::new();
    let mut cfg = test_utils::mk_minimal_root_cfg();
    cfg.torii.mcp.enabled = false;

    let app = build_router(cfg);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/mcp")
                .body(Body::empty())
                .expect("valid request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let capabilities = read_json_body(response).await;
    assert_eq!(
        capabilities.get("enabled").and_then(Value::as_bool),
        Some(false)
    );

    let (status, error) = post_mcp(
        &app,
        norito::json!({
            "jsonrpc": "2.0",
            "id": "disabled",
            "method": "ping"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        error.get("code").and_then(Value::as_str),
        Some("mcp_disabled")
    );
}
