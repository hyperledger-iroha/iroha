use super::*;
use crate::tests_runtime_handlers::mk_app_state_for_tests;
use iroha_config::parameters::actual::ToriiMcpProfile;
use rand::rand_core::{TryCryptoRng, TryRngCore};

static MCP_ASYNC_JOBS_TEST_LOCK: LazyLock<std::sync::Mutex<()>> =
    LazyLock::new(|| std::sync::Mutex::new(()));

const TEST_ACCOUNT_I105: &str = "sorauﾛ1NﾗhBUd2BﾂｦﾄiﾔﾆﾂﾇKSﾃaﾘﾒﾓQﾗrﾒoﾘﾅnｳﾘbQｳQJﾆLJ5HSE";
const TEST_ASSET_ID: &str = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";

#[cfg(all(
    feature = "app_api",
    feature = "telemetry",
    feature = "profiling",
    feature = "schema",
    feature = "p2p_ws",
    feature = "connect",
    feature = "zk-verify-batch",
    feature = "push",
))]
#[test]
fn full_feature_tool_registry_matches_semantic_golden() {
    let mut cfg = iroha_config::parameters::actual::ToriiMcp::default();
    cfg.profile = ToriiMcpProfile::Operator;
    let mut actual = Vec::new();
    for tool in build_tool_specs(&cfg) {
        let effect = match tool.effect {
            ToolEffect::Read => "read",
            ToolEffect::BuildInstruction => "build_instruction",
            ToolEffect::Write => "write",
            ToolEffect::Operator => "operator",
        };
        actual.push(norito::json!({
            "name": (tool.name),
            "effect": effect,
            "description": (tool.description),
            "method": (tool.method.as_str()),
            "path_template": (tool.path_template),
            "input_schema": (tool.input_schema),
            "catalog_projection_override": (tool.catalog_projection_override),
        }));
    }
    const INVENTORY: &str = include_str!("../../../tests/fixtures/mcp_tool_inventory.json");
    let expected: Value = json::from_str(INVENTORY).expect("valid MCP tool inventory golden");
    assert_eq!(Value::Array(actual), expected);
}

fn manual_tool(name: &str) -> ToolSpec {
    MANUAL_TOOL_SPECS
        .iter()
        .find(|tool| tool.name == name)
        .unwrap_or_else(|| panic!("missing manual MCP tool `{name}`"))
        .clone()
}

fn checked_submission_receipt_signer_fixture() -> iroha_crypto::KeyPair {
    iroha_crypto::KeyPair::try_random()
        .expect("generate checked MCP submission-receipt fixture signer keypair")
}

#[test]
fn submission_receipt_signer_fixture_uses_checked_ed25519_key_generation() {
    let key_pair = checked_submission_receipt_signer_fixture();
    let algorithm = key_pair
        .public_key()
        .try_algorithm()
        .expect("fixture submission-receipt signer public key has a valid algorithm");

    assert_eq!(algorithm, iroha_crypto::Algorithm::Ed25519);
}

#[derive(Debug)]
struct FailingMcpRng;

#[derive(Debug)]
struct FailingMcpRngError;

impl std::fmt::Display for FailingMcpRngError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("failing MCP RNG")
    }
}

impl std::error::Error for FailingMcpRngError {}

impl TryRngCore for FailingMcpRng {
    type Error = FailingMcpRngError;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        Err(FailingMcpRngError)
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        Err(FailingMcpRngError)
    }

    fn try_fill_bytes(&mut self, _dst: &mut [u8]) -> Result<(), Self::Error> {
        Err(FailingMcpRngError)
    }
}

impl TryCryptoRng for FailingMcpRng {}

fn sample_tool(name: &str, method: Method, effect: ToolEffect) -> ToolSpec {
    ToolSpec {
        name: name.to_owned(),
        effect,
        description: "sample".to_owned(),
        method,
        path_template: "/v1/sample".to_owned(),
        input_schema: norito::json!({ "type": "object" }),
        catalog_projection_override: false,
    }
}

fn sample_tool_at(name: &str, method: Method, path_template: &str, effect: ToolEffect) -> ToolSpec {
    ToolSpec {
        name: name.to_owned(),
        effect,
        description: "sample".to_owned(),
        method,
        path_template: path_template.to_owned(),
        input_schema: norito::json!({ "type": "object" }),
        catalog_projection_override: false,
    }
}

fn remote_addr_probe_payload(
    headers: &HeaderMap,
    remote: SocketAddr,
    allow: &[crate::limits::IpNet],
) -> Value {
    let header_remote = headers
        .get(crate::limits::REMOTE_ADDR_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
        .map(Value::String)
        .unwrap_or(Value::Null);
    let mut payload = Map::new();
    payload.insert(
        "allowed_header_only".into(),
        Value::Bool(crate::limits::is_allowed_by_cidr(headers, None, allow)),
    );
    payload.insert(
        "allowed_with_remote".into(),
        Value::Bool(crate::limits::is_allowed_by_cidr(
            headers,
            Some(remote.ip()),
            allow,
        )),
    );
    payload.insert("remote".into(), Value::String(remote.ip().to_string()));
    payload.insert("header".into(), header_remote);
    Value::Object(payload)
}

fn install_remote_addr_probe_router(app: &mut SharedAppState) {
    let allow = vec![crate::limits::parse_cidr("127.0.0.0/8").expect("loopback cidr")];
    let router: axum::Router = axum::Router::new().route(
        "/v1/remote-probe",
        axum::routing::get_service(tower::service_fn(move |req: Request<Body>| {
            let allow = allow.clone();
            async move {
                let headers = req.headers().clone();
                let remote = req
                    .extensions()
                    .get::<axum::extract::ConnectInfo<SocketAddr>>()
                    .map(|connect| connect.0)
                    .unwrap_or_else(|| SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0));
                let payload = remote_addr_probe_payload(&headers, remote, &allow);
                let body =
                    Body::from(norito::json::to_string(&payload).expect("encode probe payload"));
                Ok::<_, std::convert::Infallible>(
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(body)
                        .expect("response"),
                )
            }
        })),
    );

    let app = std::sync::Arc::get_mut(app).expect("unique app state");
    let mut guard = app
        .mcp_dispatch_router
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = Some(router);
}

fn install_api_token_probe_router(app: &mut SharedAppState, configured_tokens: &[&str]) {
    let state = std::sync::Arc::get_mut(app).expect("unique app state");
    state.require_api_token = true;
    state.api_tokens_set = std::sync::Arc::new(
        configured_tokens
            .iter()
            .map(|token| (*token).to_owned())
            .collect(),
    );
    let router = axum::Router::new()
        .route(
            "/v1/api-token-probe",
            axum::routing::get(|| async { StatusCode::NO_CONTENT }),
        )
        .layer(axum::middleware::from_fn_with_state(
            std::sync::Arc::clone(app),
            crate::enforce_api_token,
        ));
    let mut guard = app
        .mcp_dispatch_router
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = Some(router);
}

#[test]
fn sanitize_tool_input_schema_flattens_top_level_alias_combinators() {
    let schema = norito::json!({
        "type": "object",
        "additionalProperties": false,
        "anyOf": [
            {
                "properties": {
                    "sid": { "type": "string" }
                },
                "required": ["sid"]
            },
            {
                "properties": {
                    "session_id": {
                        "type": "string",
                        "description": "Alias for `sid`."
                    }
                },
                "required": ["session_id"]
            }
        ],
        "properties": {
            "path": {
                "type": "object",
                "properties": {
                    "sid": { "type": "string" },
                    "session_id": { "type": "string" }
                }
            }
        }
    });

    let sanitized = sanitize_tool_input_schema(&schema);
    let sanitized_obj = sanitized.as_object().expect("sanitized object schema");
    assert_eq!(
        sanitized_obj.get("type").and_then(Value::as_str),
        Some("object")
    );
    assert!(!sanitized_obj.contains_key("anyOf"));
    assert!(!sanitized_obj.contains_key("oneOf"));
    assert!(!sanitized_obj.contains_key("allOf"));
    assert!(!sanitized_obj.contains_key("enum"));
    assert!(!sanitized_obj.contains_key("not"));

    let properties = sanitized_obj
        .get("properties")
        .and_then(Value::as_object)
        .expect("properties object");
    assert!(properties.contains_key("sid"));
    assert!(properties.contains_key("session_id"));
    assert!(properties.contains_key("path"));
    let path_schema = properties
        .get("path")
        .and_then(Value::as_object)
        .expect("path schema");
    assert_eq!(
        path_schema
            .get("additionalProperties")
            .and_then(Value::as_bool),
        Some(false)
    );
}

#[test]
fn sanitize_tool_input_schema_keeps_only_raw_body_open() {
    let schema = norito::json!({
        "type": "object",
        "properties": {
            "headers": {
                "type": "object",
                "properties": {
                    "x-api-token": { "type": "string" }
                },
                "additionalProperties": true
            },
            "body": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "payload": {
                        "type": "object",
                        "additionalProperties": false
                    }
                }
            }
        }
    });

    let sanitized = sanitize_tool_input_schema(&schema);
    let properties = sanitized
        .get("properties")
        .and_then(Value::as_object)
        .expect("properties");
    let headers = properties
        .get("headers")
        .and_then(Value::as_object)
        .expect("headers schema");
    assert_eq!(
        headers.get("additionalProperties").and_then(Value::as_bool),
        Some(false)
    );
    let body = properties
        .get("body")
        .and_then(Value::as_object)
        .expect("body schema");
    assert_eq!(
        body.get("additionalProperties").and_then(Value::as_bool),
        Some(true)
    );
    let payload = body
        .get("properties")
        .and_then(Value::as_object)
        .and_then(|props| props.get("payload"))
        .and_then(Value::as_object)
        .expect("payload schema");
    assert_eq!(
        payload.get("additionalProperties").and_then(Value::as_bool),
        Some(true)
    );
}

#[test]
fn descriptor_publishes_openai_compatible_input_schema() {
    let tool = ToolSpec {
        name: "iroha.connect.session.delete".to_owned(),
        effect: ToolEffect::Write,
        description: "Delete/purge an Iroha Connect session by SID.".to_owned(),
        method: Method::DELETE,
        path_template: "/v1/connect/session/{sid}".to_owned(),
        catalog_projection_override: true,
        input_schema: norito::json!({
            "type": "object",
            "additionalProperties": false,
            "oneOf": [
                {
                    "properties": {
                        "sid": { "type": "string" }
                    },
                    "required": ["sid"]
                },
                {
                    "properties": {
                        "session_id": { "type": "string" }
                    },
                    "required": ["session_id"]
                }
            ]
        }),
    };

    let descriptor = tool.descriptor();
    let schema = descriptor
        .get("inputSchema")
        .and_then(Value::as_object)
        .expect("inputSchema object");
    assert_eq!(schema.get("type").and_then(Value::as_str), Some("object"));
    assert!(!schema.contains_key("oneOf"));
    assert!(!schema.contains_key("anyOf"));

    let properties = schema
        .get("properties")
        .and_then(Value::as_object)
        .expect("properties object");
    assert!(properties.contains_key("sid"));
    assert!(properties.contains_key("session_id"));
}

#[test]
fn jsonrpc_error_response_adds_stable_error_code() {
    let payload = jsonrpc_error_response(None, JSONRPC_INVALID_PARAMS, "bad input", None);
    let code = payload
        .get("error")
        .and_then(|err| err.get("data"))
        .and_then(|data| data.get("code"))
        .and_then(Value::as_str)
        .expect("error envelope code");
    assert_eq!(code, "invalid_params");
}

#[test]
fn jsonrpc_error_response_preserves_legacy_data_fields() {
    let payload = jsonrpc_error_response(
        None,
        JSONRPC_INVALID_REQUEST,
        "too large",
        Some(norito::json!({
            "error_code": "payload_too_large",
            "max_request_bytes": 32
        })),
    );
    let data = payload
        .get("error")
        .and_then(|err| err.get("data"))
        .and_then(Value::as_object)
        .expect("error data");
    assert_eq!(
        data.get("code").and_then(Value::as_str),
        Some("payload_too_large")
    );
    assert_eq!(
        data.get("error_code").and_then(Value::as_str),
        Some("payload_too_large")
    );
    assert_eq!(
        data.get("max_request_bytes").and_then(Value::as_u64),
        Some(32)
    );
}

#[test]
fn read_only_policy_blocks_mutating_tools() {
    let mut cfg = iroha_config::parameters::actual::ToriiMcp::default();
    cfg.profile = ToriiMcpProfile::ReadOnly;
    let read_tool = sample_tool("iroha.accounts.get", Method::GET, ToolEffect::Read);
    let instruction_builder_tool = sample_tool(
        "iroha.musubi.instructions.yank_release",
        Method::POST,
        ToolEffect::BuildInstruction,
    );
    let write_tool = sample_tool("iroha.transactions.submit", Method::POST, ToolEffect::Write);
    let name_only_query_tool = sample_tool("iroha.fake.query", Method::POST, ToolEffect::Write);
    let explicit_query_tool = sample_tool_at(
        "iroha.queries.submit",
        Method::POST,
        iroha_torii_shared::uri::QUERY,
        ToolEffect::Read,
    );
    assert!(is_tool_allowed_by_policy(&cfg, &read_tool));
    assert!(is_tool_allowed_by_policy(&cfg, &instruction_builder_tool));
    assert!(is_tool_allowed_by_policy(&cfg, &explicit_query_tool));
    assert!(!is_tool_allowed_by_policy(&cfg, &name_only_query_tool));
    assert!(!is_tool_allowed_by_policy(&cfg, &write_tool));
}

#[test]
fn openapi_tool_effects_drive_policy() {
    let mut cfg = iroha_config::parameters::actual::ToriiMcp::default();
    cfg.profile = ToriiMcpProfile::Operator;
    cfg.expose_operator_routes = true;
    let tools = build_tool_specs(&cfg);
    let mut read_only_cfg = cfg.clone();
    read_only_cfg.profile = ToriiMcpProfile::ReadOnly;

    let query = tools
        .iter()
        .find(|tool| {
            tool.method == Method::POST && tool.path_template == iroha_torii_shared::uri::QUERY
        })
        .expect("query tool");
    assert_eq!(query.effect, ToolEffect::Read);
    assert!(is_tool_allowed_by_policy(&read_only_cfg, query));

    let protected_update = tools
        .iter()
        .find(|tool| {
            tool.method == Method::POST && tool.path_template == "/v1/gov/protected-namespaces"
        })
        .expect("protected namespace update tool");
    assert_eq!(protected_update.effect, ToolEffect::Operator);
    assert!(!is_tool_allowed_by_policy(&read_only_cfg, protected_update));
}

#[test]
fn telemetry_operator_get_tools_are_operator_only_when_feature_enabled() {
    const TELEMETRY_GROUPS: &[CatalogProjectionGroup] = &[CatalogProjectionGroup {
        routes: route_catalog::CATALOGED_ROUTES,
        enabled_features: EnabledFeatures::new(&["telemetry"]),
    }];

    let mut cfg = iroha_config::parameters::actual::ToriiMcp::default();
    cfg.profile = ToriiMcpProfile::Operator;
    cfg.expose_operator_routes = true;
    let mut tools = vec![
        manual_tool("iroha.sumeragi.pacemaker"),
        manual_tool("iroha.sumeragi.phases"),
    ];
    retain_catalog_mcp_tools(&mut tools, TELEMETRY_GROUPS);
    assert_eq!(tools.len(), 2, "telemetry feature keeps both exact routes");
    apply_catalog_operator_effects_to_manual_tools(&mut tools, TELEMETRY_GROUPS);
    validate_tool_registry(&tools, TELEMETRY_GROUPS).expect("valid operator registry");

    for tool in &tools {
        assert_eq!(tool.effect, ToolEffect::Operator, "{}", tool.name);
        let mut restricted = cfg.clone();
        restricted.profile = ToriiMcpProfile::ReadOnly;
        assert!(
            !is_tool_allowed_by_policy(&restricted, tool),
            "{}",
            tool.name
        );
        restricted.profile = ToriiMcpProfile::Writer;
        assert!(
            !is_tool_allowed_by_policy(&restricted, tool),
            "{}",
            tool.name
        );
    }
}

#[test]
fn mcp_policy_keeps_operator_tools_operator_only() {
    let protected_update = sample_tool_at(
        "iroha.gov.protected_namespaces.update",
        Method::POST,
        "/v1/gov/protected-namespaces",
        ToolEffect::Operator,
    );
    let mut cfg = iroha_config::parameters::actual::ToriiMcp::default();
    cfg.profile = ToriiMcpProfile::ReadOnly;
    assert!(!is_tool_allowed_by_policy(&cfg, &protected_update));
    cfg.profile = ToriiMcpProfile::Writer;
    assert!(!is_tool_allowed_by_policy(&cfg, &protected_update));
    cfg.profile = ToriiMcpProfile::Operator;
    assert!(is_tool_allowed_by_policy(&cfg, &protected_update));
}

#[test]
fn manual_sumeragi_snapshot_tools_remain_read_only() {
    let mut cfg = iroha_config::parameters::actual::ToriiMcp::default();
    cfg.profile = ToriiMcpProfile::ReadOnly;

    for tool in [
        manual_tool("iroha.sumeragi.vrf.commit"),
        manual_tool("iroha.sumeragi.vrf.reveal"),
    ] {
        assert_eq!(tool.effect, ToolEffect::Read, "{}", tool.name);
        assert!(is_tool_allowed_by_policy(&cfg, &tool), "{}", tool.name);
    }

    let submit = manual_tool("iroha.sumeragi.evidence.submit");
    assert_eq!(submit.effect, ToolEffect::Operator);
    assert_eq!(submit.path_template, "/v1/sumeragi/evidence");
    assert!(!is_tool_allowed_by_policy(&cfg, &submit));
}

#[test]
fn tool_descriptor_sanitizes_top_level_function_schema_keywords() {
    let tool = ToolSpec {
        name: "iroha.test.invalid_schema".to_owned(),
        effect: ToolEffect::Write,
        description: "sample".to_owned(),
        method: Method::POST,
        path_template: "/v1/test".to_owned(),
        catalog_projection_override: true,
        input_schema: norito::json!({
            "oneOf": [{ "type": "string" }, { "type": "null" }],
            "enum": ["bad"],
            "not": { "type": "null" }
        }),
    };

    let descriptor = tool.descriptor();
    let schema = descriptor
        .get("inputSchema")
        .and_then(Value::as_object)
        .expect("sanitized input schema object");

    assert_eq!(schema.get("type").and_then(Value::as_str), Some("object"));
    assert!(
        !schema.contains_key("anyOf")
            && !schema.contains_key("oneOf")
            && !schema.contains_key("allOf")
            && !schema.contains_key("enum")
            && !schema.contains_key("not"),
        "descriptor should strip OpenAI-incompatible top-level schema keywords"
    );
    assert!(
        schema.get("properties").is_some_and(Value::is_object),
        "descriptor should always emit an object properties map"
    );
}

#[test]
fn connect_management_extra_headers_allow_authorization_only() {
    let mut out = HeaderMap::new();
    let headers = norito::json!({
        "Authorization": "Bearer management",
        "x-iroha-account": "injected",
        "x-iroha-remote-addr": "127.0.0.1"
    });

    apply_extra_headers_with_policy(
        &mut out,
        Some(&headers),
        ExtraHeaderPolicy::ConnectManagement,
    )
    .expect("headers accepted");

    assert_eq!(
        out.get("authorization")
            .and_then(|value| value.to_str().ok()),
        Some("Bearer management")
    );
    assert!(!out.contains_key("x-iroha-account"));
    assert!(!out.contains_key("x-iroha-remote-addr"));
}

#[tokio::test]
async fn tools_call_batch_returns_per_call_errors_for_unknown_tools() {
    let app = mk_app_state_for_tests();
    let params = norito::json!({
        "calls": [
            { "name": "torii.missing.one" },
            { "name": "torii.missing.two", "arguments": { "x": 1 } }
        ]
    });
    let response = handle_tools_call_batch(
        Some(Value::from(1_u64)),
        app,
        &HeaderMap::new(),
        params.as_object().expect("params object"),
    )
    .await;
    let results = response
        .get("result")
        .and_then(|value| value.get("results"))
        .and_then(Value::as_array)
        .expect("batch results");
    assert_eq!(results.len(), 2);
    for result in results {
        let code = result
            .get("error")
            .and_then(|error| error.get("data"))
            .and_then(|data| data.get("code"))
            .and_then(Value::as_str)
            .expect("error code");
        assert_eq!(code, MCP_TOOL_NOT_FOUND);
    }
}

#[tokio::test]
async fn tools_call_async_job_can_be_fetched_after_completion() {
    let _guard = MCP_ASYNC_JOBS_TEST_LOCK.lock().expect("async job lock");
    MCP_ASYNC_JOBS.clear();

    let app = mk_app_state_for_tests();
    let params = norito::json!({
        "name": "torii.missing.async"
    });
    let response = handle_tools_call_async(
        Some(Value::from(2_u64)),
        app.clone(),
        &HeaderMap::new(),
        params.as_object().expect("params object"),
    )
    .await;
    let job_id = response
        .get("result")
        .and_then(|value| value.get("job_id"))
        .and_then(Value::as_str)
        .expect("job id")
        .to_owned();

    let mut final_state = None;
    for _ in 0..40 {
        let mut get_params = norito::json::Map::new();
        get_params.insert("job_id".into(), Value::String(job_id.clone()));
        let jobs = handle_tools_jobs_get(None, &app.mcp, &get_params);
        let state = jobs
            .get("result")
            .and_then(|value| value.get("state"))
            .and_then(|value| value.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("pending");
        if state != "pending" {
            final_state = Some(state.to_owned());
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(final_state.as_deref(), Some("failed"));

    let mut get_params = norito::json::Map::new();
    get_params.insert("job_id".into(), Value::String(job_id));
    let jobs = handle_tools_jobs_get(None, &app.mcp, &get_params);
    let error_code = jobs
        .get("result")
        .and_then(|value| value.get("state"))
        .and_then(|value| value.get("error"))
        .and_then(|value| value.get("data"))
        .and_then(|value| value.get("code"))
        .and_then(Value::as_str)
        .expect("error code");
    assert_eq!(error_code, MCP_TOOL_NOT_FOUND);
}

#[tokio::test]
async fn tools_call_async_reports_job_id_rng_failure() {
    let _guard = MCP_ASYNC_JOBS_TEST_LOCK.lock().expect("async job lock");
    MCP_ASYNC_JOBS.clear();

    let app = mk_app_state_for_tests();
    let params = norito::json!({
        "name": "torii.missing.async"
    });
    let response = handle_tools_call_async_with_rng(
        Some(Value::from(7_u64)),
        app,
        &HeaderMap::new(),
        params.as_object().expect("params object"),
        &mut FailingMcpRng,
    )
    .await;

    assert_eq!(
        response
            .get("error")
            .and_then(|value| value.get("code"))
            .and_then(Value::as_i64),
        Some(JSONRPC_INTERNAL_ERROR)
    );
    let data = response
        .get("error")
        .and_then(|value| value.get("data"))
        .expect("error data");
    assert_eq!(
        data.get("error_code").and_then(Value::as_str),
        Some("random_bytes")
    );
    assert!(
        data.get("source")
            .and_then(Value::as_str)
            .is_some_and(|source| source.contains("failing MCP RNG"))
    );
    assert!(MCP_ASYNC_JOBS.is_empty());
}

#[tokio::test]
async fn tools_list_list_changed_tracks_toolset_version() {
    let app = mk_app_state_for_tests();
    let visible_tools = visible_tools_for_policy(&app.mcp, app.mcp_tools.as_slice());
    let version = compute_toolset_version(&visible_tools);

    let same_version = norito::json!({ "toolsetVersion": version });
    let same_response = handle_tools_list(None, &app, same_version.as_object().expect("map"));
    assert_eq!(
        same_response
            .get("result")
            .and_then(|value| value.get("listChanged"))
            .and_then(Value::as_bool),
        Some(false)
    );

    let different_version = norito::json!({ "toolset_version": "different" });
    let different_response =
        handle_tools_list(None, &app, different_version.as_object().expect("map"));
    assert_eq!(
        different_response
            .get("result")
            .and_then(|value| value.get("listChanged"))
            .and_then(Value::as_bool),
        Some(true)
    );
}

#[test]
fn prune_async_jobs_applies_ttl_and_capacity_limits() {
    let _guard = MCP_ASYNC_JOBS_TEST_LOCK.lock().expect("async job lock");
    MCP_ASYNC_JOBS.clear();

    let mut cfg = iroha_config::parameters::actual::ToriiMcp::default();
    cfg.async_job_ttl_secs = 1;
    cfg.async_job_max_entries = 2;

    let now = Instant::now();
    MCP_ASYNC_JOBS.insert(
        "old".to_owned(),
        AsyncJobRecord {
            state: norito::json!({ "status": "completed" }),
            updated_at: now - Duration::from_secs(3),
        },
    );
    MCP_ASYNC_JOBS.insert(
        "recent-1".to_owned(),
        AsyncJobRecord {
            state: norito::json!({ "status": "completed" }),
            updated_at: now - Duration::from_millis(30),
        },
    );
    MCP_ASYNC_JOBS.insert(
        "recent-2".to_owned(),
        AsyncJobRecord {
            state: norito::json!({ "status": "completed" }),
            updated_at: now - Duration::from_millis(20),
        },
    );
    MCP_ASYNC_JOBS.insert(
        "recent-3".to_owned(),
        AsyncJobRecord {
            state: norito::json!({ "status": "completed" }),
            updated_at: now - Duration::from_millis(10),
        },
    );

    prune_async_jobs(&cfg, now);

    assert!(!MCP_ASYNC_JOBS.contains_key("old"));
    assert!(!MCP_ASYNC_JOBS.contains_key("recent-1"));
    assert!(MCP_ASYNC_JOBS.contains_key("recent-2"));
    assert!(MCP_ASYNC_JOBS.contains_key("recent-3"));
}

#[test]
fn catalog_projection_decision_is_fail_closed_and_feature_aware() {
    use iroha_torii_shared::route_catalog::{ApiSurface, FeatureGate, Listener, RouteProjections};

    const ROUTES: &[RouteDescriptor] = &[
        RouteDescriptor::new(
            "test.mcp_included",
            CatalogHttpMethod::Get,
            "/v1/tests/mcp-included",
            ApiSurface::Public,
            Listener::Torii,
        )
        .with_projections(RouteProjections::MCP),
        RouteDescriptor::new(
            "test.mcp_excluded",
            CatalogHttpMethod::Post,
            "/v1/tests/mcp-excluded",
            ApiSurface::Public,
            Listener::Torii,
        )
        .with_projections(RouteProjections::OPENAPI_AND_SDK),
        RouteDescriptor::new(
            "test.mcp_featured",
            CatalogHttpMethod::Get,
            "/v1/tests/mcp-featured",
            ApiSurface::Public,
            Listener::Torii,
        )
        .with_feature_gate(FeatureGate::Feature("test_feature"))
        .with_projections(RouteProjections::MCP),
    ];
    const DISABLED_GROUPS: &[CatalogProjectionGroup] = &[CatalogProjectionGroup {
        routes: ROUTES,
        enabled_features: EnabledFeatures::none(),
    }];
    const ENABLED_GROUPS: &[CatalogProjectionGroup] = &[CatalogProjectionGroup {
        routes: ROUTES,
        enabled_features: EnabledFeatures::new(&["test_feature"]),
    }];

    assert_eq!(
        catalog_mcp_projection_decision(DISABLED_GROUPS, &Method::GET, "/v1/tests/mcp-included",),
        Some(true)
    );
    assert_eq!(
        catalog_mcp_projection_decision(DISABLED_GROUPS, &Method::POST, "/v1/tests/mcp-excluded",),
        Some(false)
    );
    assert_eq!(
        catalog_mcp_projection_decision(DISABLED_GROUPS, &Method::GET, "/v1/tests/mcp-excluded",),
        None,
        "catalog policy is keyed by the exact method/path pair"
    );
    assert_eq!(
        catalog_mcp_projection_decision(DISABLED_GROUPS, &Method::GET, "/v1/tests/uncataloged",),
        None,
        "uncataloged OpenAPI operations must remain distinguishable and fail closed"
    );
    assert_eq!(
        catalog_mcp_projection_decision(DISABLED_GROUPS, &Method::GET, "/v1/tests/mcp-featured",),
        Some(false),
        "a disabled feature gate excludes an otherwise allowlisted operation"
    );
    assert_eq!(
        catalog_mcp_projection_decision(ENABLED_GROUPS, &Method::GET, "/v1/tests/mcp-featured",),
        Some(true)
    );

    let mut tools = vec![
        sample_tool_at(
            "test.catalog_included",
            Method::GET,
            "/v1/tests/mcp-included",
            ToolEffect::Read,
        ),
        sample_tool_at(
            "test.catalog_excluded",
            Method::POST,
            "/v1/tests/mcp-excluded",
            ToolEffect::Write,
        ),
        sample_tool_at(
            "test.uncataloged",
            Method::GET,
            "/v1/tests/uncataloged",
            ToolEffect::Read,
        ),
        sample_tool_at(
            "iroha.tests.featured",
            Method::GET,
            "/v1/tests/mcp-featured",
            ToolEffect::Read,
        ),
    ];
    retain_catalog_mcp_tools(&mut tools, DISABLED_GROUPS);
    assert_eq!(
        tools
            .iter()
            .map(|tool| tool.name.as_str())
            .collect::<Vec<_>>(),
        vec!["test.catalog_included", "test.uncataloged"],
        "purpose-built manual tools remain an explicit allowlist even when their HTTP family is not cataloged"
    );

    let mut enabled_tools = vec![sample_tool_at(
        "iroha.tests.featured",
        Method::GET,
        "/v1/tests/mcp-featured",
        ToolEffect::Read,
    )];
    retain_catalog_mcp_tools(&mut enabled_tools, ENABLED_GROUPS);
    assert_eq!(enabled_tools.len(), 1, "enabled feature keeps the tool");
}

#[test]
fn tool_registry_validation_rejects_duplicates_aliases_and_implicit_routes() {
    use iroha_torii_shared::route_catalog::{
        ApiSurface, AuthenticationPolicy, Listener, RouteProjections,
    };

    const ROUTES: &[RouteDescriptor] = &[
        RouteDescriptor::new(
            "test.allowed",
            CatalogHttpMethod::Get,
            "/v1/tests/allowed",
            ApiSurface::Public,
            Listener::Torii,
        )
        .with_projections(RouteProjections::MCP),
        RouteDescriptor::new(
            "test.operator",
            CatalogHttpMethod::Post,
            "/v1/tests/operator",
            ApiSurface::Operator,
            Listener::Torii,
        )
        .with_authentication(AuthenticationPolicy::OperatorSignature)
        .with_projections(RouteProjections::MCP),
    ];
    const GROUPS: &[CatalogProjectionGroup] = &[CatalogProjectionGroup {
        routes: ROUTES,
        enabled_features: EnabledFeatures::none(),
    }];

    let canonical = sample_tool_at(
        "torii.get_v1_tests_allowed",
        Method::GET,
        "/v1/tests/allowed",
        ToolEffect::Read,
    );
    let manual = sample_tool_at(
        "iroha.tests.allowed",
        Method::GET,
        "/v1/tests/allowed",
        ToolEffect::Read,
    );
    assert_eq!(
        validate_tool_registry(&[canonical.clone(), manual], GROUPS),
        Ok(())
    );

    let duplicate = canonical.clone();
    assert!(
        validate_tool_registry(&[canonical.clone(), duplicate], GROUPS)
            .expect_err("duplicate names must fail")
            .contains("duplicate tool name")
    );

    let alias = sample_tool_at(
        "torii.allowedOperation",
        Method::GET,
        "/v1/tests/allowed",
        ToolEffect::Read,
    );
    assert!(
        validate_tool_registry(&[alias], GROUPS)
            .expect_err("operationId-style aliases must fail")
            .contains("is an alias")
    );

    let uncataloged = sample_tool_at(
        "torii.get_v1_tests_uncataloged",
        Method::GET,
        "/v1/tests/uncataloged",
        ToolEffect::Read,
    );
    assert!(
        validate_tool_registry(&[uncataloged], GROUPS)
            .expect_err("uncataloged OpenAPI route must fail")
            .contains("lacks an enabled exact catalog MCP projection")
    );

    let unreviewed_namespace = sample_tool_at(
        "admin.tests.allowed",
        Method::GET,
        "/v1/tests/allowed",
        ToolEffect::Operator,
    );
    assert!(
        validate_tool_registry(&[unreviewed_namespace], GROUPS)
            .expect_err("unreviewed manual namespace must fail")
            .contains("outside the explicit")
    );

    for name in ["torii.post_v1_tests_operator", "iroha.tests.operator"] {
        let misclassified_operator =
            sample_tool_at(name, Method::POST, "/v1/tests/operator", ToolEffect::Write);
        assert!(
            validate_tool_registry(&[misclassified_operator], GROUPS)
                .expect_err("operator routes must not inherit writer visibility")
                .contains("must have operator effect"),
            "operator-effect guard must apply to {name}"
        );
    }
}

#[test]
fn tool_registry_honors_offline_catalog_mcp_exclusion() {
    let mut cfg = iroha_config::parameters::actual::ToriiMcp::default();
    cfg.profile = ToriiMcpProfile::Operator;
    cfg.expose_operator_routes = true;
    let tools = build_tool_specs(&cfg);

    for route in route_catalog::offline::ROUTES {
        let method = match route.method() {
            CatalogHttpMethod::Any => {
                panic!("offline routes must never use protocol-wide ANY matching")
            }
            CatalogHttpMethod::Get => Method::GET,
            CatalogHttpMethod::Post => Method::POST,
            CatalogHttpMethod::Put => Method::PUT,
            CatalogHttpMethod::Patch => Method::PATCH,
            CatalogHttpMethod::Delete => Method::DELETE,
        };
        assert!(
            tools
                .iter()
                .all(|tool| tool.method != method || tool.path_template != route.path()),
            "catalog-excluded route leaked into MCP: {} {}",
            route.method().as_str(),
            route.path()
        );
    }

    assert!(tools.iter().any(|tool| tool.name == "iroha.health"));
    assert!(
        tools
            .iter()
            .any(|tool| tool.name == "iroha.transactions.submit")
    );
    assert!(tools.iter().any(|tool| {
        tool.method == Method::POST
            && tool.path_template == iroha_torii_shared::uri::TRANSACTION
            && tool.name.starts_with("torii.")
    }));
}

#[test]
fn streaming_response_contracts_are_not_ordinary_mcp_tools() {
    let spec = norito::json!({
        "components": {
            "responses": {
                "LiveEvents": {
                    "description": "live events",
                    "content": {
                        "text/event-stream; charset=utf-8": {
                            "schema": { "type": "string" }
                        }
                    }
                }
            }
        }
    });
    let inline = norito::json!({
        "responses": {
            "200": {
                "description": "live events",
                "content": {
                    "text/event-stream": {
                        "schema": { "type": "string" }
                    }
                }
            }
        }
    });
    let referenced = norito::json!({
        "responses": {
            "200": { "$ref": "#/components/responses/LiveEvents" }
        }
    });
    let switching_protocols = norito::json!({
        "responses": {
            "101": { "description": "websocket upgrade" }
        }
    });
    let ordinary = norito::json!({
        "responses": {
            "200": {
                "description": "snapshot",
                "content": {
                    "application/json": {
                        "schema": { "type": "object" }
                    }
                }
            }
        }
    });

    for operation in [&inline, &referenced, &switching_protocols] {
        let operation = operation.as_object().expect("operation object");
        assert!(operation_uses_streaming_transport(&spec, operation));
        assert!(should_skip_operation(
            &spec,
            "/v1/events/live",
            operation,
            false
        ));
    }
    assert!(!operation_uses_streaming_transport(
        &spec,
        ordinary.as_object().expect("operation object")
    ));
}

#[test]
fn find_tool_spec_by_name_rejects_removed_post_transaction_alias() {
    let cfg = iroha_config::parameters::actual::ToriiMcp::default();
    let tools = build_tool_specs(&cfg);

    assert!(find_tool_spec_by_name(&tools, "torii.post_transaction").is_none());
    let tool = find_tool_spec_by_name(&tools, "iroha.transactions.submit")
        .expect("canonical transaction submit tool must remain available");
    assert_eq!(tool.path_template, iroha_torii_shared::uri::TRANSACTION);
    assert_eq!(tool.method, Method::POST);
}

#[tokio::test]
async fn dispatch_route_preserves_inbound_remote_addr_for_internal_allowlist_checks() {
    let mut app = mk_app_state_for_tests();
    install_remote_addr_probe_router(&mut app);

    let mut inbound_headers = HeaderMap::new();
    inbound_headers.insert(
        HeaderName::from_static(crate::limits::REMOTE_ADDR_HEADER),
        HeaderValue::from_static("198.51.100.23"),
    );

    let result = dispatch_route(
        &app,
        &inbound_headers,
        Method::GET,
        "/v1/remote-probe",
        None,
        Vec::new(),
        None,
        None,
    )
    .await
    .expect("dispatch succeeds");

    assert_eq!(result.get("status").and_then(Value::as_u64), Some(200));
    let body = result
        .get("body")
        .and_then(Value::as_object)
        .expect("response body");
    assert_eq!(
        body.get("allowed_header_only").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        body.get("allowed_with_remote").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        body.get("remote").and_then(Value::as_str),
        Some("198.51.100.23")
    );
    assert_eq!(
        body.get("header").and_then(Value::as_str),
        Some("198.51.100.23")
    );
}

#[tokio::test]
async fn dispatch_route_blocks_remote_addr_spoofing_from_extra_headers() {
    let mut app = mk_app_state_for_tests();
    install_remote_addr_probe_router(&mut app);

    let mut extra_headers = Map::new();
    extra_headers.insert(
        crate::limits::REMOTE_ADDR_HEADER.to_owned(),
        Value::String("127.0.0.1".to_owned()),
    );
    let extra_headers = Value::Object(extra_headers);

    let result = dispatch_route(
        &app,
        &HeaderMap::new(),
        Method::GET,
        "/v1/remote-probe",
        Some(&extra_headers),
        Vec::new(),
        None,
        None,
    )
    .await
    .expect("dispatch succeeds");

    assert_eq!(result.get("status").and_then(Value::as_u64), Some(200));
    let body = result
        .get("body")
        .and_then(Value::as_object)
        .expect("response body");
    assert_eq!(
        body.get("allowed_header_only").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        body.get("allowed_with_remote").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(body.get("remote").and_then(Value::as_str), Some("0.0.0.0"));
    assert!(body.get("header").is_some_and(Value::is_null));
}

#[tokio::test]
async fn dispatch_route_fails_closed_when_required_api_tokens_are_unconfigured() {
    let mut app = mk_app_state_for_tests();
    install_api_token_probe_router(&mut app, &[]);

    let result = dispatch_route(
        &app,
        &HeaderMap::new(),
        Method::GET,
        "/v1/api-token-probe",
        None,
        Vec::new(),
        None,
        None,
    )
    .await
    .expect("inner router returns the authentication response");

    assert_eq!(result.get("status").and_then(Value::as_u64), Some(503));
}

#[tokio::test]
async fn dispatch_route_extra_headers_cannot_inject_an_api_token() {
    let mut app = mk_app_state_for_tests();
    install_api_token_probe_router(&mut app, &["configured-token"]);
    let extra_headers = norito::json!({
        "x-api-token": "configured-token"
    });

    let rejected = dispatch_route(
        &app,
        &HeaderMap::new(),
        Method::GET,
        "/v1/api-token-probe",
        Some(&extra_headers),
        Vec::new(),
        None,
        None,
    )
    .await
    .expect("inner router returns the authentication response");
    assert_eq!(rejected.get("status").and_then(Value::as_u64), Some(401));

    let mut inbound = HeaderMap::new();
    inbound.insert(
        HEADER_X_API_TOKEN,
        HeaderValue::from_static("configured-token"),
    );
    let accepted = dispatch_route(
        &app,
        &inbound,
        Method::GET,
        "/v1/api-token-probe",
        None,
        Vec::new(),
        None,
        None,
    )
    .await
    .expect("single trusted outer token dispatches");
    assert_eq!(accepted.get("status").and_then(Value::as_u64), Some(204));
}

#[test]
fn fill_path_template_substitutes_required_values() {
    let args = norito::json!({
        "sid": "abc",
        "role": "wallet"
    });
    let path = fill_path_template("/v1/connect/session/{sid}/{role}", Some(&args)).expect("filled");
    assert_eq!(path, "/v1/connect/session/abc/wallet");
}

#[test]
fn ws_ticket_uses_ws_url_and_protocol_token() {
    let mut headers = HeaderMap::new();
    headers.insert(header::HOST, HeaderValue::from_static("node.example"));
    let args = norito::json!({
        "sid": "Z2Fr",
        "role": "app",
        "token": "my-token"
    });
    let ticket =
        build_connect_ws_ticket(args.as_object().expect("object"), &headers).expect("ticket");
    let ws_url = ticket
        .get("ws_url")
        .and_then(Value::as_str)
        .expect("ws url");
    assert!(ws_url.starts_with("ws://node.example/v1/connect/ws?"));
    assert_eq!(
        ticket
            .get("sec_websocket_protocol")
            .and_then(Value::as_str)
            .expect("protocol"),
        "iroha-connect.token.v1.bXktdG9rZW4"
    );
}

#[test]
fn ws_ticket_accepts_role_specific_token_aliases() {
    let mut headers = HeaderMap::new();
    headers.insert(header::HOST, HeaderValue::from_static("node.example"));
    let args = norito::json!({
        "sid": "YWJj",
        "role": "wallet",
        "token_wallet": "wallet-token"
    });
    let ticket =
        build_connect_ws_ticket(args.as_object().expect("object"), &headers).expect("ticket");
    assert_eq!(
        ticket
            .get("authorization_header")
            .and_then(Value::as_str)
            .expect("authorization"),
        "Bearer wallet-token"
    );
}

#[test]
fn ws_ticket_accepts_session_id_alias() {
    let mut headers = HeaderMap::new();
    headers.insert(header::HOST, HeaderValue::from_static("node.example"));
    let args = norito::json!({
        "session_id": "YWJj",
        "role": "app",
        "token": "app-token"
    });
    let ticket =
        build_connect_ws_ticket(args.as_object().expect("object"), &headers).expect("ticket");
    let ws_url = ticket
        .get("ws_url")
        .and_then(Value::as_str)
        .expect("ws url");
    assert!(ws_url.contains("sid=YWJj"));
}

#[test]
fn build_connect_session_create_body_generates_sid_when_missing() {
    let args = norito::json!({
        "node": "https://node.example"
    });
    let body =
        build_connect_session_create_body(args.as_object().expect("object")).expect("create body");
    let payload = body.as_object().expect("object");
    let sid = payload
        .get("sid")
        .and_then(Value::as_str)
        .expect("generated sid");
    assert_eq!(
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(sid)
            .expect("base64url sid")
            .len(),
        32
    );
    assert_eq!(
        payload.get("node").and_then(Value::as_str),
        Some("https://node.example")
    );
}

#[test]
fn build_connect_session_create_body_reports_sid_rng_failure() {
    let args = norito::json!({
        "node": "https://node.example"
    });
    let err = build_connect_session_create_body_with_rng(
        args.as_object().expect("object"),
        &mut FailingMcpRng,
    )
    .expect_err("Connect SID RNG failure");
    assert!(err.contains("Connect session sid RNG failed"));
    assert!(err.contains("failing MCP RNG"));
}

#[test]
fn build_connect_session_create_body_preserves_sid_in_body() {
    let args = norito::json!({
        "sid": "ignored-shortcut",
        "body": {
            "sid": "body-sid",
            "node": "https://in-body.example"
        }
    });
    let body =
        build_connect_session_create_body(args.as_object().expect("object")).expect("create body");
    let payload = body.as_object().expect("object");
    assert_eq!(payload.get("sid").and_then(Value::as_str), Some("body-sid"));
    assert_eq!(
        payload.get("node").and_then(Value::as_str),
        Some("https://in-body.example")
    );
}

#[test]
fn build_connect_session_create_body_accepts_session_id_shortcut() {
    let args = norito::json!({
        "session_id": "shortcut-sid"
    });
    let body =
        build_connect_session_create_body(args.as_object().expect("object")).expect("create body");
    let payload = body.as_object().expect("object");
    assert_eq!(
        payload.get("sid").and_then(Value::as_str),
        Some("shortcut-sid")
    );
}

#[test]
fn extract_connect_sid_argument_accepts_path_session_id_alias() {
    let args = norito::json!({
        "path": {
            "session_id": "nested-sid"
        }
    });
    let sid = extract_connect_sid_argument(args.as_object().expect("object")).expect("sid alias");
    assert_eq!(sid, "nested-sid");
}

#[test]
fn connect_management_headers_maps_token_to_authorization() {
    let args = norito::json!({
        "token_management": "management-token",
        "headers": {
            "Accept": "application/json"
        }
    });
    let headers = connect_management_headers(args.as_object().expect("object"))
        .expect("headers")
        .expect("headers value");
    let headers = headers.as_object().expect("headers object");
    assert_eq!(
        headers.get("Authorization").and_then(Value::as_str),
        Some("Bearer management-token")
    );
    assert_eq!(
        headers.get("Accept").and_then(Value::as_str),
        Some("application/json")
    );
}

#[test]
fn extract_vpn_session_id_argument_accepts_path_id_alias() {
    let args = norito::json!({
        "path": {
            "id": "nested-vpn-session"
        }
    });
    let session_id =
        extract_vpn_session_id_argument(args.as_object().expect("object")).expect("vpn session id");
    assert_eq!(session_id, "nested-vpn-session");
}

#[test]
fn extract_vpn_session_id_argument_accepts_top_level_id_alias() {
    let args = norito::json!({
        "id": "top-level-vpn-session"
    });
    let session_id =
        extract_vpn_session_id_argument(args.as_object().expect("object")).expect("vpn session id");
    assert_eq!(session_id, "top-level-vpn-session");
}

#[test]
fn collect_query_map_accepts_flat_query_fields_when_query_absent() {
    let args = norito::json!({
        "account_id": TEST_ACCOUNT_I105,
        "limit": 20,
        "offset": 0,
        "headers": {"x": "1"}
    });
    let map = collect_query_map(
        args.as_object().expect("object"),
        &["account_id", "headers", "accept", "query"],
    )
    .expect("query map");
    assert_eq!(map.get("limit").and_then(Value::as_u64), Some(20));
    assert_eq!(map.get("offset").and_then(Value::as_u64), Some(0));
    assert!(!map.contains_key("account_id"));
    assert!(!map.contains_key("headers"));
}

#[test]
fn collect_query_map_rejects_non_object_query() {
    let args = norito::json!({
        "query": "not-an-object"
    });
    let err = collect_query_map(args.as_object().expect("object"), &["query"]).expect_err("error");
    assert!(err.contains("`query` must be an object"));
}

#[test]
fn extract_account_id_argument_accepts_top_level_shortcut() {
    let args = norito::json!({
        "account_id": TEST_ACCOUNT_I105
    });
    let account_id =
        extract_account_id_argument(args.as_object().expect("object")).expect("account id");
    assert_eq!(account_id, TEST_ACCOUNT_I105);
}

#[test]
fn extract_uaid_argument_accepts_top_level_shortcut() {
    let args = norito::json!({
        "uaid": "uaid:00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"
    });
    let uaid = extract_uaid_argument(args.as_object().expect("object")).expect("uaid");
    assert_eq!(
        uaid,
        "uaid:00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"
    );
}

#[test]
fn extract_domain_id_argument_accepts_top_level_shortcut() {
    let args = norito::json!({
        "domain_id": "wonderland"
    });
    let domain_id = extract_domain_id_argument(args.as_object().expect("object")).expect("domain");
    assert_eq!(domain_id, "wonderland");
}

#[test]
fn extract_subscription_id_argument_accepts_alias_shortcut() {
    let args = norito::json!({
        "id": "sub-001"
    });
    let subscription_id =
        extract_subscription_id_argument(args.as_object().expect("object")).expect("subscription");
    assert_eq!(subscription_id, "sub-001");
}

#[test]
fn subscription_draft_arguments_reject_aliases_and_missing_body() {
    for args in [
        norito::json!({ "id": "sub-001", "body": { "authority": TEST_ACCOUNT_I105 } }),
        norito::json!({
            "path": { "subscription_id": "sub-001" },
            "body": { "authority": TEST_ACCOUNT_I105 }
        }),
    ] {
        assert!(extract_exact_subscription_id_argument(args.as_object().expect("object")).is_err());
    }

    let exact = norito::json!({
        "subscription_id": "sub-001",
        "body": { "authority": TEST_ACCOUNT_I105 }
    });
    let exact = exact.as_object().expect("object");
    assert_eq!(
        extract_exact_subscription_id_argument(exact).unwrap(),
        "sub-001"
    );
    assert!(build_required_object_body(exact).is_ok());
    assert!(
        build_required_exact_object_body(
            exact,
            &["authority"],
            &["authority"],
            "subscription action draft body",
        )
        .is_ok()
    );

    let missing_body = norito::json!({ "subscription_id": "sub-001" });
    assert!(build_required_object_body(missing_body.as_object().expect("object")).is_err());
    let private_key = norito::json!({
        "subscription_id": "sub-001",
        "body": {
            "authority": TEST_ACCOUNT_I105,
            "private_key": "forbidden"
        }
    });
    assert!(
        build_required_exact_object_body(
            private_key.as_object().expect("object"),
            &["authority"],
            &["authority"],
            "subscription action draft body",
        )
        .is_err()
    );
}

#[test]
fn subscription_draft_tools_publish_exact_secret_free_inputs() {
    let create = manual_tool("iroha.subscriptions.create");
    let create_schema = create.input_schema.as_object().expect("create schema");
    let create_required = create_schema
        .get("required")
        .and_then(Value::as_array)
        .expect("create required");
    assert_eq!(create_required, &[Value::String("body".to_owned())]);
    let create_body = create_schema
        .get("properties")
        .and_then(Value::as_object)
        .and_then(|properties| properties.get("body"))
        .and_then(Value::as_object)
        .expect("create body schema");
    assert_eq!(
        create_body.get("additionalProperties"),
        Some(&Value::Bool(false))
    );
    assert!(
        !create_body
            .get("properties")
            .and_then(Value::as_object)
            .expect("create body properties")
            .contains_key("private_key")
    );

    for tool in [
        manual_tool("iroha.subscriptions.pause"),
        manual_tool("iroha.subscriptions.resume"),
        manual_tool("iroha.subscriptions.cancel"),
        manual_tool("iroha.subscriptions.keep"),
        manual_tool("iroha.subscriptions.charge_now"),
    ] {
        assert!(tool.description.contains("unsigned"));
        let schema = tool.input_schema.as_object().expect("action schema");
        let properties = schema
            .get("properties")
            .and_then(Value::as_object)
            .expect("action properties");
        assert!(properties.contains_key("subscription_id"));
        assert!(properties.contains_key("body"));
        assert!(!properties.contains_key("id"));
        assert!(!properties.contains_key("path"));
        let body_properties = properties
            .get("body")
            .and_then(Value::as_object)
            .and_then(|body| body.get("properties"))
            .and_then(Value::as_object)
            .expect("action body properties");
        assert!(body_properties.contains_key("authority"));
        assert!(!body_properties.contains_key("private_key"));
    }
}

#[test]
fn extract_iso20022_message_id_argument_accepts_alias_shortcut() {
    let args = norito::json!({
        "message_id": "msg-001"
    });
    let msg_id = extract_iso20022_message_id_argument(args.as_object().expect("object"))
        .expect("message id");
    assert_eq!(msg_id, "msg-001");
}

#[test]
fn extract_ticket_argument_accepts_id_alias_shortcut() {
    let args = norito::json!({
        "id": "manifest-ticket-001"
    });
    let ticket = extract_ticket_argument(args.as_object().expect("object")).expect("ticket");
    assert_eq!(ticket, "manifest-ticket-001");
}

#[test]
fn extract_proof_record_id_argument_accepts_proof_id_alias_shortcut() {
    let args = norito::json!({
        "proof_id": "proof-001"
    });
    let proof_id = extract_proof_record_id_argument(args.as_object().expect("object")).expect("id");
    assert_eq!(proof_id, "proof-001");
}

#[test]
fn extract_governance_entity_id_argument_accepts_alias_shortcuts() {
    let proposal_args = norito::json!({
        "proposal_id": "proposal-001"
    });
    let proposal_id =
        extract_governance_entity_id_argument(proposal_args.as_object().expect("object"))
            .expect("proposal id");
    assert_eq!(proposal_id, "proposal-001");

    let referendum_args = norito::json!({
        "referendum_id": "referendum-001"
    });
    let referendum_id =
        extract_governance_entity_id_argument(referendum_args.as_object().expect("object"))
            .expect("referendum id");
    assert_eq!(referendum_id, "referendum-001");

    let tally_args = norito::json!({
        "tally_id": "tally-001"
    });
    let tally_id = extract_governance_entity_id_argument(tally_args.as_object().expect("object"))
        .expect("tally id");
    assert_eq!(tally_id, "tally-001");

    let lock_args = norito::json!({
        "rid": "referendum-002"
    });
    let lock_id = extract_governance_entity_id_argument(lock_args.as_object().expect("object"))
        .expect("lock id");
    assert_eq!(lock_id, "referendum-002");
}

#[test]
fn extract_runtime_upgrade_id_argument_accepts_upgrade_id_alias_shortcut() {
    let args = norito::json!({
        "upgrade_id": "upgrade-001"
    });
    let upgrade_id =
        extract_runtime_upgrade_id_argument(args.as_object().expect("object")).expect("id");
    assert_eq!(upgrade_id, "upgrade-001");
}

#[test]
fn extract_height_argument_accepts_block_height_alias_shortcut() {
    let args = norito::json!({
        "block_height": 7
    });
    let height = extract_height_argument(args.as_object().expect("object")).expect("height");
    assert_eq!(height, "7");
}

#[test]
fn extract_view_argument_accepts_top_level_shortcut() {
    let args = norito::json!({
        "view": 3
    });
    let view = extract_view_argument(args.as_object().expect("object")).expect("view");
    assert_eq!(view, "3");
}

#[test]
fn extract_epoch_argument_accepts_top_level_shortcut() {
    let args = norito::json!({
        "epoch": 11
    });
    let epoch = extract_epoch_argument(args.as_object().expect("object")).expect("epoch");
    assert_eq!(epoch, "11");
}

#[test]
fn extract_entry_hash_argument_accepts_alias_shortcut() {
    let args = norito::json!({
        "tx_hash": "abc123"
    });
    let entry_hash =
        extract_entry_hash_argument(args.as_object().expect("object")).expect("entry hash");
    assert_eq!(entry_hash, "abc123");
}

#[test]
fn build_iso20022_payload_body_accepts_xml_shortcut() {
    let args = norito::json!({
        "message_xml": "<Document>ok</Document>"
    });
    let (body, content_type) =
        build_iso20022_payload_body(args.as_object().expect("object")).expect("iso body");
    assert_eq!(body, b"<Document>ok</Document>".to_vec());
    assert_eq!(content_type.as_deref(), Some("application/xml"));
}

#[test]
fn extract_definition_id_argument_accepts_top_level_shortcut() {
    let args = norito::json!({
        "definition_id": "62Fk4FPcMuLvW5QjDGNF2a4jAmjM"
    });
    let definition_id =
        extract_definition_id_argument(args.as_object().expect("object")).expect("definition");
    assert_eq!(definition_id, "62Fk4FPcMuLvW5QjDGNF2a4jAmjM");
}

#[test]
fn extract_asset_id_argument_accepts_top_level_shortcut() {
    let args = norito::json!({
        "asset_id": TEST_ASSET_ID
    });
    let asset_id = extract_asset_id_argument(args.as_object().expect("object")).expect("asset id");
    assert_eq!(asset_id, TEST_ASSET_ID);
}
