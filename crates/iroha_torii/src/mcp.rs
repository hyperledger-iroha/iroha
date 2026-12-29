//! Native MCP endpoint support for Torii.
//!
//! This module exposes a lightweight JSON-RPC bridge that maps MCP tool calls to
//! existing Torii HTTP routes. OpenAPI supplies operation schemas, but an HTTP
//! operation becomes an MCP tool only after its exact method/path pair opts
//! into the catalog's MCP projection. Purpose-built `iroha.*` tools form a
//! separate, explicit allowlist.
//!
//! Route response bytes never become raw MCP JSON or free-form success text.
//! JSON responses are parsed into [`norito::json::Value`], other response
//! bodies become JSON strings, and the typed value is placed under
//! `structuredContent`. This keeps ledger-controlled content in the data plane
//! instead of promoting it into the MCP result's text summary.

use std::{
    collections::BTreeSet,
    fmt::Write as _,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::LazyLock,
    time::{Duration, Instant},
};

use axum::{
    body::Body,
    http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, header},
    response::Response,
};
use base64::Engine as _;
use blake3::Hasher as Blake3Hasher;
use dashmap::DashMap;
use http_body_util::BodyExt as _;
use iroha_torii_shared::route_catalog::{
    self, ApiSurface, CatalogProjection, EnabledFeatures, HttpMethod as CatalogHttpMethod,
    RouteCatalog, RouteDescriptor,
};
use norito::json::{self, Map, Value};
use rand::{
    rand_core::{TryCryptoRng, TryRngCore as _},
    rngs::OsRng,
};
use tower::ServiceExt as _;

use crate::{SharedAppState, limits, openapi};

const JSONRPC_VERSION: &str = "2.0";
const MCP_PROTOCOL_VERSION: &str = "2025-06-18";

const JSONRPC_PARSE_ERROR: i64 = -32700;
const JSONRPC_INVALID_REQUEST: i64 = -32600;
const JSONRPC_METHOD_NOT_FOUND: i64 = -32601;
const JSONRPC_INVALID_PARAMS: i64 = -32602;
const JSONRPC_INTERNAL_ERROR: i64 = -32603;
const MCP_TOOL_EXECUTION_ERROR: i64 = -32001;
const MCP_RATE_LIMITED: i64 = -32029;
const MCP_TOOL_NOT_ALLOWED: &str = "tool_not_allowed";
const MCP_TOOL_NOT_FOUND: &str = "tool_not_found";
const MCP_TOOL_EXECUTION_ERROR_CODE: &str = "tool_execution_error";
const MCP_JOB_NOT_FOUND: &str = "job_not_found";

const HEADER_X_API_TOKEN: &str = "x-api-token";
const HEADER_X_IROHA_ACCOUNT: &str = "x-iroha-account";
const HEADER_X_IROHA_SIGNATURE: &str = "x-iroha-signature";
const HEADER_X_FORWARDED_PROTO: &str = "x-forwarded-proto";
const DEFAULT_TX_SUBMIT_WAIT_TIMEOUT_MS: u64 = 30_000;
const MAX_TX_SUBMIT_WAIT_TIMEOUT_MS: u64 = 600_000;
const DEFAULT_TX_SUBMIT_WAIT_POLL_INTERVAL_MS: u64 = 500;
const MIN_TX_SUBMIT_WAIT_POLL_INTERVAL_MS: u64 = 50;
const DEFAULT_TX_SUBMIT_WAIT_TERMINAL_STATUSES: &[&str] = &["Applied"];
const SUPPORTED_PIPELINE_STATUS_KINDS: &[&str] = &[
    "Queued",
    "Approved",
    "Committed",
    "Applied",
    "Rejected",
    "Expired",
];

#[derive(Debug, Clone)]
struct AsyncJobRecord {
    state: Value,
    updated_at: Instant,
}

static MCP_ASYNC_JOBS: LazyLock<DashMap<String, AsyncJobRecord>> = LazyLock::new(DashMap::new);

/// Tool metadata used for MCP discovery and dispatch.
#[derive(Debug, Clone)]
pub(crate) struct ToolSpec {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) effect: ToolEffect,
    pub(crate) method: Method,
    pub(crate) path_template: String,
    pub(crate) input_schema: Value,
    catalog_projection_override: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolEffect {
    Read,
    BuildInstruction,
    Write,
    Operator,
}

impl ToolSpec {
    pub(crate) fn descriptor(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("name".into(), Value::String(self.name.clone()));
        obj.insert(
            "description".into(),
            Value::String(self.description.clone()),
        );
        obj.insert(
            "inputSchema".into(),
            sanitize_tool_input_schema(&self.input_schema),
        );
        obj.insert("outputSchema".into(), default_tool_output_schema());
        Value::Object(obj)
    }
}

const MANUAL_TOOL_CATALOG_JSON: &str = include_str!("mcp/manual_tools.json");
const MANUAL_TOOL_COUNT: usize = 175;
static MANUAL_TOOL_SPECS: LazyLock<Vec<ToolSpec>> = LazyLock::new(|| {
    let document: Value = json::from_str(MANUAL_TOOL_CATALOG_JSON)
        .expect("checked-in MCP manual tool catalog must be valid Norito JSON");
    let entries = document
        .as_array()
        .expect("checked-in MCP manual tool catalog must be an array");
    assert_eq!(
        entries.len(),
        MANUAL_TOOL_COUNT,
        "checked-in MCP manual tool catalog entry count drifted"
    );

    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let entry = entry.as_object().unwrap_or_else(|| {
                panic!("MCP manual tool catalog entry {index} must be an object")
            });
            let string = |field: &str| {
                entry.get(field).and_then(Value::as_str).unwrap_or_else(|| {
                    panic!("MCP manual tool catalog entry {index} needs string field `{field}`")
                })
            };
            let name = string("name").to_owned();
            ToolSpec {
                effect: manual_tool_effect_from_name(&name),
                name,
                description: string("description").to_owned(),
                method: method_from_key(string("method")).unwrap_or_else(|| {
                    panic!("MCP manual tool catalog entry {index} has an invalid method")
                }),
                path_template: string("path_template").to_owned(),
                input_schema: entry.get("input_schema").cloned().unwrap_or_else(|| {
                    panic!("MCP manual tool catalog entry {index} needs `input_schema`")
                }),
                catalog_projection_override: entry
                    .get("catalog_projection_override")
                    .and_then(Value::as_bool)
                    .unwrap_or_else(|| {
                        panic!(
                            "MCP manual tool catalog entry {index} needs boolean field \
                             `catalog_projection_override`"
                        )
                    }),
            }
        })
        .collect()
});

fn sanitize_tool_input_schema(schema: &Value) -> Value {
    let root = match schema {
        Value::Object(map) => map,
        _ => {
            return norito::json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            });
        }
    };

    let has_disallowed_top_level_keywords = ["anyOf", "oneOf", "allOf", "enum", "not"]
        .iter()
        .any(|key| root.contains_key(*key));
    let is_object_schema = root.get("type").and_then(Value::as_str) == Some("object");
    if is_object_schema && !has_disallowed_top_level_keywords {
        let mut strict = schema.clone();
        stricten_tool_input_schema(&mut strict, false);
        return strict;
    }

    let mut schema_obj = root.clone();
    let mut properties = schema_obj
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    for keyword in ["anyOf", "oneOf", "allOf"] {
        let Some(branches) = root.get(keyword).and_then(Value::as_array) else {
            continue;
        };
        for branch in branches {
            let Some(branch_obj) = branch.as_object() else {
                continue;
            };
            let Some(branch_properties) = branch_obj.get("properties").and_then(Value::as_object)
            else {
                continue;
            };
            for (name, value) in branch_properties {
                properties
                    .entry(name.clone())
                    .or_insert_with(|| value.clone());
            }
        }
    }

    schema_obj.remove("anyOf");
    schema_obj.remove("oneOf");
    schema_obj.remove("allOf");
    schema_obj.remove("enum");
    schema_obj.remove("not");
    schema_obj.insert("type".into(), Value::String("object".to_owned()));
    schema_obj.insert("properties".into(), Value::Object(properties));
    schema_obj
        .entry("additionalProperties".into())
        .or_insert(Value::Bool(false));

    let mut schema = Value::Object(schema_obj);
    stricten_tool_input_schema(&mut schema, false);
    schema
}

fn stricten_tool_input_schema(schema: &mut Value, inside_body: bool) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    let is_object_schema = object.get("type").and_then(Value::as_str) == Some("object")
        || object.contains_key("properties");
    if is_object_schema {
        object.insert("additionalProperties".into(), Value::Bool(inside_body));
    }
    if let Some(properties) = object.get_mut("properties").and_then(Value::as_object_mut) {
        for (name, value) in properties {
            stricten_tool_input_schema(value, inside_body || name == "body");
        }
    }
    for keyword in ["items", "additionalItems", "contains"] {
        if let Some(value) = object.get_mut(keyword) {
            stricten_tool_input_schema(value, inside_body);
        }
    }
    for keyword in ["anyOf", "oneOf", "allOf"] {
        if let Some(values) = object.get_mut(keyword).and_then(Value::as_array_mut) {
            for value in values {
                stricten_tool_input_schema(value, inside_body);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParameterInfo {
    name: String,
    location: String,
    required: bool,
    schema: Value,
}

#[derive(Debug, Clone, Copy)]
struct CatalogProjectionGroup {
    routes: &'static [RouteDescriptor],
    enabled_features: EnabledFeatures<'static>,
}

const COMPILED_CATALOG_FEATURES: &[&str] = &[
    #[cfg(feature = "app_api")]
    "app_api",
    #[cfg(feature = "profiling")]
    "profiling",
    #[cfg(feature = "schema")]
    "schema",
    #[cfg(feature = "telemetry")]
    "telemetry",
    #[cfg(feature = "p2p_ws")]
    "p2p_ws",
    #[cfg(feature = "connect")]
    "connect",
];

// OpenAPI-derived tools fail closed against this catalog. A route which has not
// entered the authoritative catalog is not an MCP operation; adding it to
// OpenAPI alone can never expand the agent-facing tool surface.
const CATALOG_PROJECTION_GROUPS: &[CatalogProjectionGroup] = &[CatalogProjectionGroup {
    routes: route_catalog::CATALOGED_ROUTES,
    enabled_features: EnabledFeatures::new(COMPILED_CATALOG_FEATURES),
}];

static VALIDATED_MCP_ROUTE_CATALOG: LazyLock<()> = LazyLock::new(|| {
    for group in CATALOG_PROJECTION_GROUPS {
        if let Err(errors) = RouteCatalog::new(group.routes).validate() {
            panic!("invalid Torii route catalog used for MCP projection: {errors:?}");
        }
    }
});

/// Build the MCP tool registry from OpenAPI operations.
pub(crate) fn build_tool_specs(cfg: &iroha_config::parameters::actual::ToriiMcp) -> Vec<ToolSpec> {
    LazyLock::force(&VALIDATED_MCP_ROUTE_CATALOG);
    let mut tools = Vec::new();
    let spec = openapi::generate_spec();
    let Some(paths) = spec.get("paths").and_then(Value::as_object) else {
        return tools;
    };
    let allow_operator_routes = cfg.expose_operator_routes
        || cfg.profile == iroha_config::parameters::actual::ToriiMcpProfile::Operator;

    for (path, path_item) in paths {
        let Some(path_map) = path_item.as_object() else {
            continue;
        };

        let path_parameters = parse_parameters(&spec, path_map.get("parameters"));

        for method_key in ["get", "post", "put", "patch", "delete", "head", "options"] {
            let Some(operation) = path_map.get(method_key).and_then(Value::as_object) else {
                continue;
            };
            let Some(method) = method_from_key(method_key) else {
                continue;
            };
            if should_skip_operation(&spec, path, operation, allow_operator_routes)
                || catalog_mcp_projection_decision(
                    CATALOG_PROJECTION_GROUPS,
                    &method,
                    path.as_str(),
                ) != Some(true)
            {
                continue;
            }

            // Keep OpenAPI-derived names stable regardless of mutable `operationId` fields.
            let operation_id = generated_operation_id(method_key, path);
            let description = operation
                .get("summary")
                .and_then(Value::as_str)
                .or_else(|| operation.get("description").and_then(Value::as_str))
                .unwrap_or("Torii API operation")
                .to_owned();

            let mut parameters = path_parameters.clone();
            parameters.extend(parse_parameters(&spec, operation.get("parameters")));
            let input_schema =
                build_input_schema(&spec, path, &parameters, operation.get("requestBody"));

            let effect = openapi_tool_effect(path, method_key, operation);
            tools.push(ToolSpec {
                name: format!("torii.{operation_id}"),
                description,
                effect,
                method,
                path_template: path.clone(),
                input_schema,
                catalog_projection_override: false,
            });
        }
    }

    tools.extend(MANUAL_TOOL_SPECS.iter().cloned());

    // Manual tools share the same projection boundary as OpenAPI-derived tools.
    // Keep this final guard so a custom dispatcher cannot bypass the catalog.
    retain_catalog_mcp_tools(&mut tools, CATALOG_PROJECTION_GROUPS);
    apply_catalog_operator_effects_to_manual_tools(&mut tools, CATALOG_PROJECTION_GROUPS);
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    if let Err(error) = validate_tool_registry(&tools, CATALOG_PROJECTION_GROUPS) {
        panic!("invalid Torii MCP tool registry: {error}");
    }
    tools
}

fn visible_tools_for_policy<'a>(
    cfg: &iroha_config::parameters::actual::ToriiMcp,
    tools: &'a [ToolSpec],
) -> Vec<&'a ToolSpec> {
    tools
        .iter()
        .filter(|tool| is_tool_allowed_by_policy(cfg, tool))
        .collect()
}

pub(crate) fn capabilities_payload(tools: &[&ToolSpec]) -> Value {
    let toolset_version = compute_toolset_version(tools);
    let mut server_info = Map::new();
    server_info.insert("name".into(), Value::String("iroha-torii-mcp".to_owned()));
    server_info.insert("version".into(), Value::String("0.0.0-dev".to_owned()));

    let mut tools_cap = Map::new();
    tools_cap.insert("listChanged".into(), Value::Bool(false));
    tools_cap.insert("count".into(), Value::from(tools.len() as u64));
    tools_cap.insert("toolsetVersion".into(), Value::String(toolset_version));

    let mut capabilities = Map::new();
    capabilities.insert("tools".into(), Value::Object(tools_cap));

    let mut out = Map::new();
    out.insert(
        "protocolVersion".into(),
        Value::String(MCP_PROTOCOL_VERSION.to_owned()),
    );
    out.insert("serverInfo".into(), Value::Object(server_info));
    out.insert("capabilities".into(), Value::Object(capabilities));
    Value::Object(out)
}

pub(crate) fn capabilities_payload_for_state(app: &SharedAppState) -> Value {
    let visible_tools = visible_tools_for_policy(&app.mcp, app.mcp_tools.as_slice());
    let mut payload = capabilities_payload(&visible_tools);
    payload
        .as_object_mut()
        .expect("MCP capabilities payload is an object")
        .insert("enabled".into(), Value::Bool(app.mcp.enabled));
    payload
}

fn default_tool_output_schema() -> Value {
    norito::json!({
        "type": "object",
        "description": "Tool structured output payload. Route-dispatched tools include status/headers/content_type/body.",
        "properties": {
            "status": { "type": "integer", "minimum": 100, "maximum": 599 },
            "headers": {
                "type": "object",
                "additionalProperties": { "type": "string" }
            },
            "content_type": {
                "oneOf": [{ "type": "string" }, { "type": "null" }]
            },
            "body": {}
        },
        "additionalProperties": true
    })
}

fn compute_toolset_version(tools: &[&ToolSpec]) -> String {
    let mut hasher = Blake3Hasher::new();
    for tool in tools {
        let rendered =
            norito::json::to_string(&tool.descriptor()).unwrap_or_else(|_| tool.name.clone());
        hasher.update(rendered.as_bytes());
        hasher.update(&[0x0a]);
    }
    hasher.finalize().to_hex().to_string()
}

fn is_tool_allowed_by_policy(
    cfg: &iroha_config::parameters::actual::ToriiMcp,
    tool: &ToolSpec,
) -> bool {
    use iroha_config::parameters::actual::ToriiMcpProfile;

    let profile_allowed = match (cfg.profile, tool.effect) {
        (ToriiMcpProfile::Operator, _) => true,
        (ToriiMcpProfile::Writer, ToolEffect::Operator) => false,
        (ToriiMcpProfile::Writer, _) => true,
        (ToriiMcpProfile::ReadOnly, ToolEffect::Read | ToolEffect::BuildInstruction) => true,
        (ToriiMcpProfile::ReadOnly, ToolEffect::Write | ToolEffect::Operator) => false,
    };
    if !profile_allowed {
        return false;
    }

    if cfg
        .deny_tool_prefixes
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .any(|prefix| !prefix.is_empty() && tool.name.starts_with(prefix))
    {
        return false;
    }

    if cfg.allow_tool_prefixes.is_empty() {
        return true;
    }

    cfg.allow_tool_prefixes
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .any(|prefix| !prefix.is_empty() && tool.name.starts_with(prefix))
}

fn openapi_tool_effect(path: &str, method_key: &str, operation: &Map) -> ToolEffect {
    let value = operation
        .get(openapi::TOOL_EFFECT_EXTENSION)
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!(
                "OpenAPI operation {method_key} {path} is missing `{}`",
                openapi::TOOL_EFFECT_EXTENSION
            )
        });
    parse_tool_effect(value).unwrap_or_else(|| {
        panic!(
            "OpenAPI operation {method_key} {path} has invalid `{}` value `{value}`",
            openapi::TOOL_EFFECT_EXTENSION
        )
    })
}

fn parse_tool_effect(value: &str) -> Option<ToolEffect> {
    match value {
        "read" => Some(ToolEffect::Read),
        "build_instruction" => Some(ToolEffect::BuildInstruction),
        "write" => Some(ToolEffect::Write),
        "operator" => Some(ToolEffect::Operator),
        _ => None,
    }
}

fn manual_tool_effect_from_name(name: &str) -> ToolEffect {
    if is_operator_tool_name(name) {
        return ToolEffect::Operator;
    }
    if is_musubi_pre_signing_instruction_tool(name) {
        return ToolEffect::BuildInstruction;
    }
    if is_manual_read_tool_name(name) {
        return ToolEffect::Read;
    }
    ToolEffect::Write
}

fn is_operator_tool_name(name: &str) -> bool {
    matches!(
        name,
        "iroha.gov.protected_namespaces.update" | "iroha.sumeragi.evidence.submit"
    )
}

fn is_manual_read_tool_name(name: &str) -> bool {
    matches!(
        name,
        "connect.ws.ticket"
            | "connect.status"
            | "iroha.connect.ws.ticket"
            | "iroha.connect.status"
            | "iroha.health"
            | "iroha.accounts.qr"
            | "iroha.accounts.transactions"
            | "iroha.accounts.history"
            | "iroha.accounts.onboard.plan"
            | "iroha.da.commitments.prove"
            | "iroha.da.pin_intents.prove"
            | "iroha.node.query_projection_checkpoint"
            | "iroha.node.query_projection_checkpoint_plan"
            | "iroha.node.query_projection_shard_catalog"
            | "iroha.queries.submit"
            | "iroha.sumeragi.vrf.commit"
            | "iroha.sumeragi.vrf.reveal"
    ) || name.ends_with(".get")
        || name.ends_with(".list")
        || name.ends_with(".query")
        || name.ends_with(".status")
        || name.ends_with(".profile")
        || name.ends_with(".capabilities")
        || name.ends_with(".versions")
        || name.ends_with(".current")
        || name.ends_with(".stats")
        || name.ends_with(".audit")
        || name.ends_with(".proof")
        || name.ends_with(".bundle")
        || name.ends_with(".bundles")
        || name.ends_with(".retention")
        || name.ends_with(".metrics")
        || name.ends_with(".now")
        || name.ends_with(".active")
        || name.ends_with(".hash")
        || name.ends_with(".headers")
        || name.ends_with(".state_root")
        || name.ends_with(".state_proof")
        || name.ends_with(".block_proof")
        || name.ends_with(".commit_certificates")
        || name.ends_with(".validator_sets")
        || name.ends_with(".rbc")
        || name.ends_with(".pacemaker")
        || name.ends_with(".phases")
        || name.ends_with(".params")
        || name.ends_with(".leader")
        || name.ends_with(".qc")
        || name.ends_with(".checkpoints")
        || name.ends_with(".consensus_keys")
        || name.ends_with(".bls_keys")
        || name.ends_with(".key_lifecycle")
        || name.ends_with(".telemetry")
        || name.ends_with(".sessions")
        || name.ends_with(".collectors")
        || name.ends_with(".count")
        || name.ends_with(".penalties")
        || name.ends_with(".epoch")
        || name.ends_with(".proof_policies")
        || name.ends_with(".proof_policy_snapshot")
        || name.ends_with(".verify")
        || name.ends_with(".resolve")
        || name.ends_with(".resolve_index")
        || name.ends_with(".by_account")
        || name.ends_with(".search")
        || name.ends_with(".releases")
        || name.ends_with(".versions")
        || name.ends_with(".instructions")
        || name.ends_with(".assets")
        || name.ends_with(".permissions")
        || name.ends_with(".portfolio")
        || name.ends_with(".holders")
        || name.ends_with(".definitions")
        || name.ends_with(".chain.list")
        || name.ends_with(".wait")
}

fn is_musubi_pre_signing_instruction_tool(name: &str) -> bool {
    matches!(
        name,
        "iroha.musubi.instructions.publish_release"
            | "iroha.musubi.instructions.yank_release"
            | "iroha.musubi.instructions.set_alias"
            | "iroha.musubi.instructions.assert_release_exists"
    )
}

pub(crate) fn jsonrpc_invalid_request(message: &str) -> Value {
    jsonrpc_error_response(None, JSONRPC_INVALID_REQUEST, message, None)
}

pub(crate) fn jsonrpc_parse_error(message: &str) -> Value {
    jsonrpc_error_response(None, JSONRPC_PARSE_ERROR, message, None)
}

pub(crate) fn jsonrpc_rate_limited() -> Value {
    jsonrpc_error_response(
        None,
        MCP_RATE_LIMITED,
        "mcp request rate limited",
        Some(norito::json!({
            "error": "rate_limited"
        })),
    )
}

/// Execute one MCP JSON-RPC request value.
pub(crate) async fn handle_jsonrpc_request(
    app: SharedAppState,
    inbound_headers: &HeaderMap,
    request: Value,
) -> Value {
    let Some(req_obj) = request.as_object() else {
        return jsonrpc_invalid_request("request must be an object");
    };
    if req_obj.get("jsonrpc").and_then(Value::as_str) != Some(JSONRPC_VERSION) {
        return jsonrpc_error_response(
            req_obj.get("id").cloned(),
            JSONRPC_INVALID_REQUEST,
            "jsonrpc must be \"2.0\"",
            None,
        );
    }

    let id = req_obj.get("id").cloned();
    let Some(method) = req_obj.get("method").and_then(Value::as_str) else {
        return jsonrpc_error_response(
            id,
            JSONRPC_INVALID_REQUEST,
            "method must be a string",
            None,
        );
    };
    let params = req_obj
        .get("params")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    match method {
        "initialize" => {
            let visible_tools = visible_tools_for_policy(&app.mcp, app.mcp_tools.as_slice());
            jsonrpc_result_response(id, capabilities_payload(&visible_tools))
        }
        "ping" => jsonrpc_result_response(id, Value::Object(Map::new())),
        "tools/list" => handle_tools_list(id, &app, &params),
        "tools/call_batch" => handle_tools_call_batch(id, app, inbound_headers, &params).await,
        "tools/call_async" => handle_tools_call_async(id, app, inbound_headers, &params).await,
        "tools/jobs/get" => handle_tools_jobs_get(id, &app.mcp, &params),
        "tools/call" => handle_tools_call(id, app, inbound_headers, &params).await,
        _ => jsonrpc_error_response(
            id,
            JSONRPC_METHOD_NOT_FOUND,
            "method not found",
            Some(norito::json!({ "method": method })),
        ),
    }
}

/// Return true when the payload is the MCP post-initialize notification.
pub(crate) fn is_initialized_notification(request: &Value) -> bool {
    let Some(req_obj) = request.as_object() else {
        return false;
    };
    if req_obj.get("jsonrpc").and_then(Value::as_str) != Some(JSONRPC_VERSION) {
        return false;
    }

    req_obj.get("id").is_none()
        && req_obj.get("method").and_then(Value::as_str) == Some("notifications/initialized")
}

fn handle_tools_list(id: Option<Value>, app: &SharedAppState, params: &Map) -> Value {
    let visible_tools = visible_tools_for_policy(&app.mcp, app.mcp_tools.as_slice());
    let toolset_version = compute_toolset_version(&visible_tools);
    let list_changed = params
        .get("toolset_version")
        .or_else(|| params.get("toolsetVersion"))
        .and_then(Value::as_str)
        .is_some_and(|client| client != toolset_version);
    let requested_start = params
        .get("cursor")
        .and_then(Value::as_str)
        .and_then(|cursor| cursor.parse::<usize>().ok())
        .unwrap_or(0);
    let start = requested_start.min(visible_tools.len());
    let page_size = app.mcp.max_tools_per_list.max(1);
    let end = start.saturating_add(page_size).min(visible_tools.len());

    let tools = visible_tools[start..end]
        .iter()
        .map(|tool| tool.descriptor())
        .collect::<Vec<_>>();
    let next_cursor = if end < visible_tools.len() {
        Value::String(end.to_string())
    } else {
        Value::Null
    };

    jsonrpc_result_response(
        id,
        norito::json!({
            "tools": tools,
            "nextCursor": next_cursor,
            "listChanged": list_changed,
            "toolsetVersion": toolset_version
        }),
    )
}

async fn handle_tools_call(
    id: Option<Value>,
    app: SharedAppState,
    inbound_headers: &HeaderMap,
    params: &Map,
) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return jsonrpc_error_response(
            id,
            JSONRPC_INVALID_PARAMS,
            "tools/call params.name must be a string",
            None,
        );
    };
    let Some(tool_spec) = find_tool_spec_by_name(app.mcp_tools.as_slice(), name) else {
        return jsonrpc_error_response(
            id,
            JSONRPC_INVALID_PARAMS,
            "tool not found",
            Some(norito::json!({ "name": name, "error_code": MCP_TOOL_NOT_FOUND })),
        );
    };
    if !is_tool_allowed_by_policy(&app.mcp, tool_spec) {
        return jsonrpc_error_response(
            id,
            JSONRPC_INVALID_PARAMS,
            "tool is not enabled by MCP policy",
            Some(norito::json!({ "name": name, "error_code": MCP_TOOL_NOT_ALLOWED })),
        );
    }
    let arguments = params
        .get("arguments")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let tool_result = if let Some(result) =
        dispatch_simple_manual_tool(name, &app, inbound_headers, &arguments).await
    {
        mcp_tool_result(result)
    } else {
        match name {
            "connect.ws.ticket" | "iroha.connect.ws.ticket" => {
                build_connect_ws_ticket(&arguments, inbound_headers)
                    .map(mcp_tool_success)
                    .unwrap_or_else(mcp_tool_error)
            }
            "connect.session.create" | "iroha.connect.session.create" => mcp_tool_result(
                dispatch_connect_session_create(&app, inbound_headers, &arguments).await,
            ),
            "connect.session.create_and_ticket" | "iroha.connect.session.create_and_ticket" => {
                mcp_tool_result(
                    dispatch_connect_session_create_and_ticket(&app, inbound_headers, &arguments)
                        .await,
                )
            }
            "connect.session.delete" | "iroha.connect.session.delete" => mcp_tool_result(
                dispatch_connect_session_delete(&app, inbound_headers, &arguments).await,
            ),
            "connect.status" | "iroha.connect.status" => {
                mcp_tool_result(dispatch_connect_status(&app, inbound_headers, &arguments).await)
            }
            "iroha.vpn.sessions.delete" => mcp_tool_result(
                dispatch_iroha_vpn_sessions_delete(&app, inbound_headers, &arguments).await,
            ),
            "iroha.node.query_projection_shard_catalog" => mcp_tool_result(
                dispatch_iroha_node_query_projection_shard_catalog(
                    &app,
                    inbound_headers,
                    &arguments,
                )
                .await,
            ),
            "iroha.node.query_projection_checkpoint" => mcp_tool_result(
                dispatch_iroha_node_query_projection_checkpoint(&app, inbound_headers, &arguments)
                    .await,
            ),
            "iroha.runtime.upgrades.activate" => mcp_tool_result(
                dispatch_iroha_runtime_upgrades_activate(&app, inbound_headers, &arguments).await,
            ),
            "iroha.runtime.upgrades.cancel" => mcp_tool_result(
                dispatch_iroha_runtime_upgrades_cancel(&app, inbound_headers, &arguments).await,
            ),
            "iroha.gov.ballots.zk" => mcp_tool_result(
                dispatch_iroha_gov_ballots_zk(&app, inbound_headers, &arguments).await,
            ),
            "iroha.gov.ballots.zk_v1" => mcp_tool_result(
                dispatch_iroha_gov_ballots_zk_v1(&app, inbound_headers, &arguments).await,
            ),
            "iroha.aliases.resolve" => mcp_tool_result(
                dispatch_iroha_aliases_resolve(&app, inbound_headers, &arguments).await,
            ),
            "iroha.contracts.call" => mcp_tool_result(
                dispatch_iroha_contracts_call(&app, inbound_headers, &arguments).await,
            ),
            "iroha.contracts.call_and_wait" => mcp_tool_result(
                dispatch_iroha_contracts_call_and_wait(&app, inbound_headers, &arguments).await,
            ),
            "iroha.accounts.onboard" => mcp_tool_result(
                dispatch_iroha_accounts_onboard(&app, inbound_headers, &arguments).await,
            ),
            "iroha.accounts.transactions" => mcp_tool_result(
                dispatch_iroha_account_transactions(&app, inbound_headers, &arguments).await,
            ),
            "iroha.accounts.history" => mcp_tool_result(
                dispatch_iroha_account_history(&app, inbound_headers, &arguments).await,
            ),
            "iroha.accounts.transactions.query" => mcp_tool_result(
                dispatch_iroha_account_transactions_query(&app, inbound_headers, &arguments).await,
            ),
            "iroha.transactions.query" => mcp_tool_result(
                dispatch_iroha_transactions_query(&app, inbound_headers, &arguments).await,
            ),
            "iroha.transactions.visible.query" => mcp_tool_result(
                dispatch_iroha_transactions_visible_query(&app, inbound_headers, &arguments).await,
            ),
            "iroha.accounts.assets" => mcp_tool_result(
                dispatch_iroha_account_assets(&app, inbound_headers, &arguments).await,
            ),
            "iroha.accounts.assets.query" => mcp_tool_result(
                dispatch_iroha_account_assets_query(&app, inbound_headers, &arguments).await,
            ),
            "iroha.accounts.portfolio" => mcp_tool_result(
                dispatch_iroha_account_portfolio(&app, inbound_headers, &arguments).await,
            ),
            "iroha.musubi.search" => mcp_tool_result(
                dispatch_iroha_musubi_search(&app, inbound_headers, &arguments).await,
            ),
            "iroha.musubi.release.get" => mcp_tool_result(
                dispatch_iroha_musubi_release_get(&app, inbound_headers, &arguments).await,
            ),
            "iroha.musubi.package.releases" => mcp_tool_result(
                dispatch_iroha_musubi_package_releases(&app, inbound_headers, &arguments).await,
            ),
            "iroha.musubi.package.versions" => mcp_tool_result(
                dispatch_iroha_musubi_package_versions(&app, inbound_headers, &arguments).await,
            ),
            "iroha.musubi.instructions.publish_release" => mcp_tool_result(
                dispatch_iroha_musubi_instructions_publish_release(
                    &app,
                    inbound_headers,
                    &arguments,
                )
                .await,
            ),
            "iroha.musubi.instructions.yank_release" => mcp_tool_result(
                dispatch_iroha_musubi_instructions_yank_release(&app, inbound_headers, &arguments)
                    .await,
            ),
            "iroha.musubi.instructions.set_alias" => mcp_tool_result(
                dispatch_iroha_musubi_instructions_set_alias(&app, inbound_headers, &arguments)
                    .await,
            ),
            "iroha.musubi.instructions.assert_release_exists" => mcp_tool_result(
                dispatch_iroha_musubi_instructions_assert_release_exists(
                    &app,
                    inbound_headers,
                    &arguments,
                )
                .await,
            ),
            "iroha.subscriptions.create" => mcp_tool_result(
                dispatch_iroha_subscriptions_create(&app, inbound_headers, &arguments).await,
            ),
            "iroha.subscriptions.pause" => mcp_tool_result(
                dispatch_iroha_subscriptions_pause(&app, inbound_headers, &arguments).await,
            ),
            "iroha.subscriptions.resume" => mcp_tool_result(
                dispatch_iroha_subscriptions_resume(&app, inbound_headers, &arguments).await,
            ),
            "iroha.subscriptions.cancel" => mcp_tool_result(
                dispatch_iroha_subscriptions_cancel(&app, inbound_headers, &arguments).await,
            ),
            "iroha.subscriptions.keep" => mcp_tool_result(
                dispatch_iroha_subscriptions_keep(&app, inbound_headers, &arguments).await,
            ),
            "iroha.subscriptions.usage" => mcp_tool_result(
                dispatch_iroha_subscriptions_usage(&app, inbound_headers, &arguments).await,
            ),
            "iroha.subscriptions.charge_now" => mcp_tool_result(
                dispatch_iroha_subscriptions_charge_now(&app, inbound_headers, &arguments).await,
            ),
            "iroha.assets.definitions" => mcp_tool_result(
                dispatch_iroha_asset_definitions(&app, inbound_headers, &arguments).await,
            ),
            "iroha.assets.holders" => mcp_tool_result(
                dispatch_iroha_asset_holders(&app, inbound_headers, &arguments).await,
            ),
            "iroha.assets.holders.query" => mcp_tool_result(
                dispatch_iroha_asset_holders_query(&app, inbound_headers, &arguments).await,
            ),
            "iroha.iso20022.pacs008.submit" => mcp_tool_result(
                dispatch_iroha_iso20022_pacs008_submit(&app, inbound_headers, &arguments).await,
            ),
            "iroha.iso20022.pacs009.submit" => mcp_tool_result(
                dispatch_iroha_iso20022_pacs009_submit(&app, inbound_headers, &arguments).await,
            ),
            "iroha.iso20022.pacs002.submit" => mcp_tool_result(
                dispatch_iroha_iso20022_lifecycle_submit(
                    &app,
                    inbound_headers,
                    &arguments,
                    "/v1/iso20022/pacs002",
                )
                .await,
            ),
            "iroha.iso20022.pacs004.submit" => mcp_tool_result(
                dispatch_iroha_iso20022_lifecycle_submit(
                    &app,
                    inbound_headers,
                    &arguments,
                    "/v1/iso20022/pacs004",
                )
                .await,
            ),
            "iroha.iso20022.camt056.submit" => mcp_tool_result(
                dispatch_iroha_iso20022_lifecycle_submit(
                    &app,
                    inbound_headers,
                    &arguments,
                    "/v1/iso20022/camt056",
                )
                .await,
            ),
            "iroha.iso20022.sese023.submit" => mcp_tool_result(
                dispatch_iroha_iso20022_lifecycle_submit(
                    &app,
                    inbound_headers,
                    &arguments,
                    "/v1/iso20022/sese023",
                )
                .await,
            ),
            "iroha.iso20022.sese024.submit" => mcp_tool_result(
                dispatch_iroha_iso20022_lifecycle_submit(
                    &app,
                    inbound_headers,
                    &arguments,
                    "/v1/iso20022/sese024",
                )
                .await,
            ),
            "iroha.iso20022.sese025.submit" => mcp_tool_result(
                dispatch_iroha_iso20022_lifecycle_submit(
                    &app,
                    inbound_headers,
                    &arguments,
                    "/v1/iso20022/sese025",
                )
                .await,
            ),
            "iroha.iso20022.colr012.submit" => mcp_tool_result(
                dispatch_iroha_iso20022_lifecycle_submit(
                    &app,
                    inbound_headers,
                    &arguments,
                    "/v1/iso20022/colr012",
                )
                .await,
            ),
            "iroha.queries.submit" => mcp_tool_result(
                dispatch_iroha_queries_submit(&app, inbound_headers, &arguments).await,
            ),
            "iroha.transactions.submit" => mcp_tool_result(
                dispatch_iroha_transactions_submit(&app, inbound_headers, &arguments).await,
            ),
            "iroha.transactions.submit_and_wait" => mcp_tool_result(
                dispatch_iroha_transactions_submit_and_wait(&app, inbound_headers, &arguments)
                    .await,
            ),
            "iroha.transactions.wait" => mcp_tool_result(
                dispatch_iroha_transactions_wait(&app, inbound_headers, &arguments).await,
            ),
            "iroha.transactions.status" => mcp_tool_result(
                dispatch_iroha_transactions_status(&app, inbound_headers, &arguments).await,
            ),
            _ => mcp_tool_result(
                dispatch_openapi_tool(&app, inbound_headers, tool_spec, &arguments).await,
            ),
        }
    };

    jsonrpc_result_response(id, tool_result)
}

async fn handle_tools_call_batch(
    id: Option<Value>,
    app: SharedAppState,
    inbound_headers: &HeaderMap,
    params: &Map,
) -> Value {
    let Some(calls) = params.get("calls").and_then(Value::as_array) else {
        return jsonrpc_error_response(
            id,
            JSONRPC_INVALID_PARAMS,
            "tools/call_batch params.calls must be an array",
            None,
        );
    };

    let mut results = Vec::with_capacity(calls.len());
    for call in calls {
        let Some(call_obj) = call.as_object() else {
            results.push(norito::json!({
                "error": {
                    "code": JSONRPC_INVALID_PARAMS,
                    "message": "batch item must be an object",
                    "data": { "error_code": "invalid_params" }
                }
            }));
            continue;
        };

        let Some(name) = call_obj.get("name").and_then(Value::as_str) else {
            results.push(norito::json!({
                "error": {
                    "code": JSONRPC_INVALID_PARAMS,
                    "message": "batch item `name` must be a string",
                    "data": { "error_code": "invalid_params" }
                }
            }));
            continue;
        };

        let args = call_obj
            .get("arguments")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut call_params = Map::new();
        call_params.insert("name".into(), Value::String(name.to_owned()));
        call_params.insert("arguments".into(), Value::Object(args));

        let response = handle_tools_call(None, app.clone(), inbound_headers, &call_params).await;
        if let Some(result) = response.get("result") {
            let result_value = result.clone();
            results.push(norito::json!({ "result": result_value }));
        } else if let Some(error) = response.get("error") {
            let error_value = error.clone();
            results.push(norito::json!({ "error": error_value }));
        } else {
            results.push(norito::json!({
                "error": {
                    "code": JSONRPC_INTERNAL_ERROR,
                    "message": "batch item returned malformed response",
                    "data": { "error_code": "internal_error" }
                }
            }));
        }
    }

    jsonrpc_result_response(id, norito::json!({ "results": results }))
}

async fn handle_tools_call_async(
    id: Option<Value>,
    app: SharedAppState,
    inbound_headers: &HeaderMap,
    params: &Map,
) -> Value {
    let mut rng = OsRng;
    handle_tools_call_async_with_rng(id, app, inbound_headers, params, &mut rng).await
}

async fn handle_tools_call_async_with_rng<R: TryCryptoRng + ?Sized>(
    id: Option<Value>,
    app: SharedAppState,
    inbound_headers: &HeaderMap,
    params: &Map,
    rng: &mut R,
) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return jsonrpc_error_response(
            id,
            JSONRPC_INVALID_PARAMS,
            "tools/call_async params.name must be a string",
            None,
        );
    };
    let arguments = params
        .get("arguments")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let job_id = match generate_mcp_job_id_with_rng(rng) {
        Ok(job_id) => job_id,
        Err(err) => {
            return jsonrpc_error_response(
                id,
                JSONRPC_INTERNAL_ERROR,
                "failed to generate MCP async job id",
                Some(norito::json!({
                    "error_code": "random_bytes",
                    "operation": "generating MCP async job id",
                    "source": err,
                })),
            );
        }
    };
    upsert_async_job_state(
        &app.mcp,
        job_id.clone(),
        norito::json!({ "status": "pending" }),
    );

    let mut call_params = Map::new();
    call_params.insert("name".into(), Value::String(name.to_owned()));
    call_params.insert("arguments".into(), Value::Object(arguments));
    let headers = inbound_headers.clone();
    let app_cloned = app.clone();
    let job_id_cloned = job_id.clone();
    tokio::spawn(async move {
        let response = handle_tools_call(None, app_cloned.clone(), &headers, &call_params).await;
        let job_state = if let Some(result) = response.get("result") {
            let result_value = result.clone();
            norito::json!({
                "status": "completed",
                "result": result_value
            })
        } else if let Some(error) = response.get("error") {
            let error_value = error.clone();
            norito::json!({
                "status": "failed",
                "error": error_value
            })
        } else {
            norito::json!({
                "status": "failed",
                "error": {
                    "code": JSONRPC_INTERNAL_ERROR,
                    "message": "asynchronous call produced malformed response",
                    "data": { "error_code": "internal_error" }
                }
            })
        };
        upsert_async_job_state(&app_cloned.mcp, job_id_cloned, job_state);
    });

    jsonrpc_result_response(
        id,
        norito::json!({
            "job_id": job_id,
            "status": "pending"
        }),
    )
}

fn handle_tools_jobs_get(
    id: Option<Value>,
    mcp_cfg: &iroha_config::parameters::actual::ToriiMcp,
    params: &Map,
) -> Value {
    let Some(job_id) = params
        .get("job_id")
        .or_else(|| params.get("jobId"))
        .and_then(Value::as_str)
    else {
        return jsonrpc_error_response(
            id,
            JSONRPC_INVALID_PARAMS,
            "tools/jobs/get params.job_id must be a string",
            None,
        );
    };

    prune_async_jobs(mcp_cfg, Instant::now());

    let Some(state) = MCP_ASYNC_JOBS.get(job_id) else {
        return jsonrpc_error_response(
            id,
            JSONRPC_INVALID_PARAMS,
            "job not found",
            Some(norito::json!({
                "error_code": MCP_JOB_NOT_FOUND,
                "job_id": job_id
            })),
        );
    };
    let state_value = state.state.clone();

    jsonrpc_result_response(
        id,
        norito::json!({
            "job_id": job_id,
            "state": state_value
        }),
    )
}

fn upsert_async_job_state(
    mcp_cfg: &iroha_config::parameters::actual::ToriiMcp,
    job_id: String,
    state: Value,
) {
    let now = Instant::now();
    MCP_ASYNC_JOBS.insert(
        job_id,
        AsyncJobRecord {
            state,
            updated_at: now,
        },
    );
    prune_async_jobs(mcp_cfg, now);
}

fn prune_async_jobs(mcp_cfg: &iroha_config::parameters::actual::ToriiMcp, now: Instant) {
    let ttl = Duration::from_secs(mcp_cfg.async_job_ttl_secs.max(1));
    MCP_ASYNC_JOBS.retain(|_, entry| now.saturating_duration_since(entry.updated_at) <= ttl);

    let max_entries = mcp_cfg.async_job_max_entries.max(1);
    let current_len = MCP_ASYNC_JOBS.len();
    if current_len <= max_entries {
        return;
    }

    let mut by_age = MCP_ASYNC_JOBS
        .iter()
        .map(|entry| (entry.key().clone(), entry.value().updated_at))
        .collect::<Vec<_>>();
    by_age.sort_by_key(|(_, updated_at)| *updated_at);

    let remove_count = current_len.saturating_sub(max_entries);
    for (job_id, _) in by_age.into_iter().take(remove_count) {
        MCP_ASYNC_JOBS.remove(&job_id);
    }
}

fn generate_mcp_job_id_with_rng<R: TryCryptoRng + ?Sized>(rng: &mut R) -> Result<String, String> {
    let mut bytes = [0_u8; 20];
    rng.try_fill_bytes(&mut bytes)
        .map_err(|err| format!("MCP async job id RNG failed: {err}"))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

fn mcp_tool_success(structured: Value) -> Value {
    let status = structured.get("status").and_then(Value::as_u64);
    let is_http_error = status.is_some_and(|code| code >= 400);
    let mut structured = structured;
    if is_http_error && let Some(map) = structured.as_object_mut() {
        let error_code = status
            .map(http_status_error_code)
            .unwrap_or("http_error")
            .to_owned();
        map.entry("error_code".into())
            .or_insert(Value::String(error_code));
    }
    let text = match status {
        Some(code) if is_http_error => format!("http error {code}"),
        Some(code) => format!("http {code}"),
        None => "ok".to_owned(),
    };
    norito::json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "isError": is_http_error,
        "structuredContent": structured
    })
}

fn mcp_tool_result(result: Result<Value, String>) -> Value {
    result.map(mcp_tool_success).unwrap_or_else(mcp_tool_error)
}

fn mcp_tool_error(message: String) -> Value {
    let error_message = message.clone();
    let envelope = error_envelope_value(
        MCP_TOOL_EXECUTION_ERROR_CODE,
        error_message.as_str(),
        Some(norito::json!({
            "layer": "mcp"
        })),
    );
    norito::json!({
        "content": [
            {
                "type": "text",
                "text": message
            }
        ],
        "isError": true,
        "structuredContent": envelope
    })
}

fn error_envelope_value(code: &str, message: &str, details: Option<Value>) -> Value {
    let mut envelope = Map::new();
    envelope.insert("code".into(), Value::String(code.to_owned()));
    envelope.insert("message".into(), Value::String(message.to_owned()));
    if let Some(details) = details {
        envelope.insert("details".into(), details);
    }
    Value::Object(envelope)
}

fn jsonrpc_result_response(id: Option<Value>, result: Value) -> Value {
    let mut obj = Map::new();
    obj.insert("jsonrpc".into(), Value::String(JSONRPC_VERSION.to_owned()));
    obj.insert("id".into(), id.unwrap_or(Value::Null));
    obj.insert("result".into(), result);
    Value::Object(obj)
}

fn jsonrpc_error_response(
    id: Option<Value>,
    code: i64,
    message: &str,
    data: Option<Value>,
) -> Value {
    let input_data = match data {
        Some(Value::Object(map)) => map,
        Some(other) => {
            let mut map = Map::new();
            map.insert("details".into(), other);
            map
        }
        None => Map::new(),
    };
    let label = input_data
        .get("error_code")
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| jsonrpc_error_code_label(code).to_owned());
    let mut data_object = if input_data.contains_key("code") {
        input_data.clone()
    } else {
        let mut details_object = input_data.clone();
        details_object.remove("error_code");
        let details = if details_object.is_empty() {
            Some(norito::json!({ "layer": "mcp" }))
        } else {
            Some(Value::Object(details_object))
        };
        let mut envelope = match error_envelope_value(label.as_str(), message, details) {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        for (key, value) in input_data {
            envelope.entry(key).or_insert(value);
        }
        envelope
    };
    data_object
        .entry("error_code".into())
        .or_insert_with(|| Value::String(label));

    let mut err = Map::new();
    err.insert("code".into(), Value::from(code));
    err.insert("message".into(), Value::String(message.to_owned()));
    err.insert("data".into(), Value::Object(data_object));
    let mut obj = Map::new();
    obj.insert("jsonrpc".into(), Value::String(JSONRPC_VERSION.to_owned()));
    obj.insert("id".into(), id.unwrap_or(Value::Null));
    obj.insert("error".into(), Value::Object(err));
    Value::Object(obj)
}

fn jsonrpc_error_code_label(code: i64) -> &'static str {
    match code {
        JSONRPC_PARSE_ERROR => "parse_error",
        JSONRPC_INVALID_REQUEST => "invalid_request",
        JSONRPC_METHOD_NOT_FOUND => "method_not_found",
        JSONRPC_INVALID_PARAMS => "invalid_params",
        JSONRPC_INTERNAL_ERROR => "internal_error",
        MCP_TOOL_EXECUTION_ERROR => MCP_TOOL_EXECUTION_ERROR_CODE,
        MCP_RATE_LIMITED => "rate_limited",
        _ => "unknown_error",
    }
}

fn http_status_error_code(status: u64) -> &'static str {
    match status {
        400 => "bad_request",
        401 => "unauthorized",
        403 => "forbidden",
        404 => "not_found",
        405 => "method_not_allowed",
        409 => "conflict",
        413 => "payload_too_large",
        415 => "unsupported_media_type",
        422 => "unprocessable_entity",
        429 => "rate_limited",
        500..=599 => "server_error",
        _ => "http_error",
    }
}

fn parse_parameters(spec: &Value, value: Option<&Value>) -> Vec<ParameterInfo> {
    let Some(array) = value.and_then(Value::as_array) else {
        return Vec::new();
    };

    array
        .iter()
        .map(|param| deref_openapi_value(spec, param))
        .filter_map(Value::as_object)
        .filter_map(|param| {
            let name = param.get("name").and_then(Value::as_str)?;
            let location = param.get("in").and_then(Value::as_str)?;
            let required = param
                .get("required")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let schema = param
                .get("schema")
                .map(|schema| deref_openapi_value(spec, schema).clone())
                .unwrap_or_else(string_schema);
            Some(ParameterInfo {
                name: name.to_owned(),
                location: location.to_owned(),
                required,
                schema,
            })
        })
        .collect()
}

fn build_input_schema(
    spec: &Value,
    path: &str,
    parameters: &[ParameterInfo],
    request_body: Option<&Value>,
) -> Value {
    let mut path_props = Map::new();
    let mut path_required = Vec::new();
    let mut query_props = Map::new();
    let mut header_props = Map::new();

    for param in parameters {
        match param.location.as_str() {
            "path" => {
                path_props.insert(param.name.clone(), param.schema.clone());
                if param.required || path.contains(&format!("{{{}}}", param.name)) {
                    path_required.push(Value::String(param.name.clone()));
                }
            }
            "query" => {
                query_props.insert(param.name.clone(), param.schema.clone());
            }
            "header" => {
                header_props.insert(param.name.clone(), param.schema.clone());
            }
            _ => {}
        }
    }

    let mut properties = Map::new();
    let mut required = Vec::new();

    if !path_props.is_empty() {
        let mut path_schema = Map::new();
        path_schema.insert("type".into(), Value::String("object".to_owned()));
        path_schema.insert("properties".into(), Value::Object(path_props));
        path_schema.insert("additionalProperties".into(), Value::Bool(false));
        if !path_required.is_empty() {
            path_schema.insert("required".into(), Value::Array(path_required));
        }
        properties.insert("path".into(), Value::Object(path_schema));
        required.push(Value::String("path".to_owned()));
    }

    if !query_props.is_empty() {
        let mut query_schema = Map::new();
        query_schema.insert("type".into(), Value::String("object".to_owned()));
        query_schema.insert("properties".into(), Value::Object(query_props));
        query_schema.insert("additionalProperties".into(), Value::Bool(false));
        properties.insert("query".into(), Value::Object(query_schema));
    }

    if !header_props.is_empty() {
        let mut headers_schema = Map::new();
        headers_schema.insert("type".into(), Value::String("object".to_owned()));
        headers_schema.insert("properties".into(), Value::Object(header_props));
        headers_schema.insert("additionalProperties".into(), Value::Bool(false));
        properties.insert("headers".into(), Value::Object(headers_schema));
    } else {
        properties.insert(
            "headers".into(),
            norito::json!({
                "type": "object",
                "additionalProperties": false
            }),
        );
    }

    if let Some(request_body) = request_body {
        let body_schema = build_request_body_schema(spec, request_body);
        properties.insert(
            "body".into(),
            body_schema.unwrap_or_else(|| {
                norito::json!({
                    "description": "Request body payload. JSON values are encoded as application/json unless `content_type` overrides it."
                })
            }),
        );
        properties.insert(
            "body_base64".into(),
            norito::json!({
                "type": "string",
                "description": "Base64-encoded request body payload for binary formats."
            }),
        );
    }

    properties.insert("content_type".into(), string_schema());
    properties.insert("accept".into(), string_schema());
    properties.insert(
        "project".into(),
        norito::json!({
            "type": "array",
            "description": "Optional projection keys applied to `structuredContent.body` object items.",
            "items": { "type": "string" }
        }),
    );

    let mut schema = Map::new();
    schema.insert("type".into(), Value::String("object".to_owned()));
    schema.insert("properties".into(), Value::Object(properties));
    schema.insert("additionalProperties".into(), Value::Bool(false));
    if !required.is_empty() {
        schema.insert("required".into(), Value::Array(required));
    }
    Value::Object(schema)
}

fn build_request_body_schema(spec: &Value, request_body: &Value) -> Option<Value> {
    let request_body = deref_openapi_value(spec, request_body);
    let content = request_body.get("content").and_then(Value::as_object)?;
    let mut schemas = Vec::new();
    for media in content.values() {
        let Some(media_obj) = media.as_object() else {
            continue;
        };
        let Some(schema) = media_obj.get("schema") else {
            continue;
        };
        schemas.push(deref_openapi_value(spec, schema).clone());
    }
    match schemas.len() {
        0 => None,
        1 => schemas.into_iter().next(),
        _ => Some(norito::json!({ "oneOf": schemas })),
    }
}

fn deref_openapi_value<'a>(spec: &'a Value, value: &'a Value) -> &'a Value {
    let mut current = value;
    for _ in 0..8 {
        let Some(reference) = current
            .as_object()
            .and_then(|obj| obj.get("$ref"))
            .and_then(Value::as_str)
        else {
            break;
        };
        let Some(resolved) = resolve_openapi_ref(spec, reference) else {
            break;
        };
        current = resolved;
    }
    current
}

fn resolve_openapi_ref<'a>(spec: &'a Value, reference: &str) -> Option<&'a Value> {
    let path = reference.strip_prefix("#/")?;
    let mut current = spec;
    for raw in path.split('/') {
        let key = raw.replace("~1", "/").replace("~0", "~");
        current = current.get(key.as_str())?;
    }
    Some(current)
}

fn string_schema() -> Value {
    norito::json!({ "type": "string" })
}

fn method_from_key(key: &str) -> Option<Method> {
    match key {
        "get" => Some(Method::GET),
        "post" => Some(Method::POST),
        "put" => Some(Method::PUT),
        "patch" => Some(Method::PATCH),
        "delete" => Some(Method::DELETE),
        "head" => Some(Method::HEAD),
        "options" => Some(Method::OPTIONS),
        _ => None,
    }
}

fn catalog_method(method: &Method) -> Option<CatalogHttpMethod> {
    match *method {
        Method::GET => Some(CatalogHttpMethod::Get),
        Method::POST => Some(CatalogHttpMethod::Post),
        Method::PUT => Some(CatalogHttpMethod::Put),
        Method::PATCH => Some(CatalogHttpMethod::Patch),
        Method::DELETE => Some(CatalogHttpMethod::Delete),
        _ => None,
    }
}

/// Return the explicit MCP decision for a cataloged method/path pair.
///
/// `None` means the operation is not represented by one of `groups`. Callers
/// which generate tools must treat that as deny: OpenAPI presence alone is not
/// authorization to expose a route through MCP.
fn catalog_mcp_projection_decision(
    groups: &[CatalogProjectionGroup],
    method: &Method,
    path: &str,
) -> Option<bool> {
    let method = catalog_method(method)?;

    for group in groups {
        let catalog = RouteCatalog::new(group.routes);
        let is_cataloged = catalog
            .routes()
            .iter()
            .any(|route| route.method() == method && route.path() == path);
        if !is_cataloged {
            continue;
        }

        return Some(
            catalog
                .project(CatalogProjection::Mcp, group.enabled_features)
                .into_iter()
                .any(|route| route.method() == method && route.path() == path),
        );
    }

    None
}

fn retain_catalog_mcp_tools(tools: &mut Vec<ToolSpec>, groups: &[CatalogProjectionGroup]) {
    tools.retain(|tool| {
        let projection =
            catalog_mcp_projection_decision(groups, &tool.method, tool.path_template.as_str());
        if projection != Some(false) {
            return true;
        }

        // Purpose-built tools are their own explicit MCP allowlist. Some wrap
        // operations which deliberately are not generic catalog projections
        // (for example Connect handshakes and consensus snapshots).
        tool.catalog_projection_override
    });
}

fn apply_catalog_operator_effects_to_manual_tools(
    tools: &mut [ToolSpec],
    groups: &[CatalogProjectionGroup],
) {
    for tool in tools
        .iter_mut()
        .filter(|tool| !tool.name.starts_with("torii."))
    {
        let descriptor =
            catalog_descriptor_for_method_path(groups, &tool.method, tool.path_template.as_str());
        if descriptor.is_some_and(|route| route.surface() == ApiSurface::Operator) {
            tool.effect = ToolEffect::Operator;
        }
    }
}

fn validate_tool_registry(
    tools: &[ToolSpec],
    groups: &[CatalogProjectionGroup],
) -> Result<(), String> {
    let mut names = BTreeSet::new();
    for tool in tools {
        if !names.insert(tool.name.as_str()) {
            return Err(format!("duplicate tool name `{}`", tool.name));
        }

        let descriptor =
            catalog_descriptor_for_method_path(groups, &tool.method, tool.path_template.as_str());
        if descriptor.is_some_and(|route| route.surface() == ApiSurface::Operator)
            && tool.effect != ToolEffect::Operator
        {
            return Err(format!(
                "operator route tool `{}` must have operator effect, not {:?}",
                tool.name, tool.effect
            ));
        }

        if !tool.name.starts_with("torii.") {
            if !tool.name.starts_with("iroha.") && !tool.name.starts_with("connect.") {
                return Err(format!(
                    "purpose-built tool `{}` is outside the explicit iroha.* or connect.* namespaces",
                    tool.name
                ));
            }
            continue;
        }

        if catalog_mcp_projection_decision(groups, &tool.method, tool.path_template.as_str())
            != Some(true)
        {
            return Err(format!(
                "OpenAPI-derived tool `{}` lacks an enabled exact catalog MCP projection for {} {}",
                tool.name, tool.method, tool.path_template
            ));
        }

        descriptor.expect("an enabled catalog MCP projection has an exact descriptor");

        let Some(method_key) = canonical_tool_method_key(&tool.method) else {
            return Err(format!(
                "OpenAPI-derived tool `{}` uses unsupported HTTP method {}",
                tool.name, tool.method
            ));
        };
        let expected = format!(
            "torii.{}",
            generated_operation_id(method_key, tool.path_template.as_str())
        );
        if tool.name != expected {
            return Err(format!(
                "OpenAPI-derived tool `{}` is an alias; canonical exact name is `{expected}`",
                tool.name
            ));
        }
    }
    Ok(())
}

fn catalog_descriptor_for_method_path(
    groups: &[CatalogProjectionGroup],
    method: &Method,
    path: &str,
) -> Option<&'static RouteDescriptor> {
    let method = catalog_method(method)?;
    groups
        .iter()
        .flat_map(|group| group.routes)
        .find(|route| route.method() == method && route.path() == path)
}

fn canonical_tool_method_key(method: &Method) -> Option<&'static str> {
    match *method {
        Method::GET => Some("get"),
        Method::POST => Some("post"),
        Method::PUT => Some("put"),
        Method::PATCH => Some("patch"),
        Method::DELETE => Some("delete"),
        _ => None,
    }
}

fn operation_uses_streaming_transport(spec: &Value, operation: &Map) -> bool {
    operation
        .get("responses")
        .and_then(Value::as_object)
        .is_some_and(|responses| {
            responses.iter().any(|(status, response)| {
                if status == "101" {
                    return true;
                }
                let response = deref_openapi_value(spec, response);
                response
                    .get("content")
                    .and_then(Value::as_object)
                    .is_some_and(|content| {
                        content.keys().any(|media_type| {
                            media_type.split(';').next().is_some_and(|essence| {
                                essence.trim().eq_ignore_ascii_case("text/event-stream")
                            })
                        })
                    })
            })
        })
}

fn should_skip_operation(
    spec: &Value,
    path: &str,
    operation: &Map,
    expose_operator_routes: bool,
) -> bool {
    if matches!(
        path,
        iroha_torii_shared::uri::SUBSCRIPTION
            | iroha_torii_shared::uri::BLOCKS_STREAM
            | "/p2p"
            | "/v1/connect/ws"
            | "/v1/mcp"
    ) {
        return true;
    }
    if path.ends_with("/sse") {
        return true;
    }
    if operation_uses_streaming_transport(spec, operation) {
        return true;
    }
    if path.starts_with("/openapi") {
        return true;
    }
    if !expose_operator_routes {
        let has_operator_tag =
            operation
                .get("tags")
                .and_then(Value::as_array)
                .is_some_and(|tags| {
                    tags.iter()
                        .filter_map(Value::as_str)
                        .any(|tag| tag == "OperatorAuth")
                });
        if has_operator_tag || path.starts_with("/v1/operator/") {
            return true;
        }
    }
    false
}

fn generated_operation_id(method: &str, path: &str) -> String {
    let mut out = String::new();
    out.push_str(method);
    out.push('_');
    for c in path.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else {
            out.push('_');
        }
    }
    while out.contains("__") {
        out = out.replace("__", "_");
    }
    out.trim_matches('_').to_owned()
}

fn find_tool_spec_by_name<'a>(tools: &'a [ToolSpec], requested_name: &str) -> Option<&'a ToolSpec> {
    tools.iter().find(|tool| tool.name == requested_name)
}

#[derive(Clone, Copy)]
enum SimpleManualRoute {
    Get,
    JsonPost,
    BuiltJsonPost,
    QueryGet,
    PathGet,
}

fn simple_manual_route(name: &str) -> Option<(SimpleManualRoute, &'static str)> {
    use SimpleManualRoute::{BuiltJsonPost, Get, JsonPost, PathGet, QueryGet};

    Some(match name {
        "iroha.vpn.profile" => (Get, "/v1/vpn/profile"),
        "iroha.vpn.quotes.create" => (JsonPost, "/v1/vpn/quotes"),
        "iroha.vpn.sessions.create" => (JsonPost, "/v1/vpn/sessions"),
        "iroha.vpn.receipts.list" => (Get, "/v1/vpn/receipts"),
        "iroha.vpn.receipts.submit" => (JsonPost, "/v1/vpn/receipts"),
        "iroha.health" => (Get, "/health"),
        "iroha.status" => (Get, "/status"),
        "iroha.parameters.get" => (Get, "/v1/parameters"),
        "iroha.node.capabilities" => (Get, "/v1/node/capabilities"),
        "iroha.time.now" => (Get, "/v1/time/now"),
        "iroha.time.status" => (Get, "/v1/time/status"),
        "iroha.sumeragi.validator_sets.list" => (Get, "/v1/sumeragi/validator-sets"),
        "iroha.sumeragi.pacemaker" => (Get, "/v1/sumeragi/pacemaker"),
        "iroha.sumeragi.phases" => (Get, "/v1/sumeragi/phases"),
        "iroha.sumeragi.params" => (Get, "/v1/sumeragi/params"),
        "iroha.sumeragi.status" => (Get, "/v1/sumeragi/status"),
        "iroha.sumeragi.leader" => (Get, "/v1/sumeragi/leader"),
        "iroha.sumeragi.qc" => (Get, "/v1/sumeragi/qc"),
        "iroha.sumeragi.checkpoints" => (Get, "/v1/sumeragi/checkpoints"),
        "iroha.sumeragi.consensus_keys" => (Get, "/v1/sumeragi/consensus-keys"),
        "iroha.sumeragi.bls_keys" => (Get, "/v1/sumeragi/bls-keys"),
        "iroha.sumeragi.key_lifecycle" => (Get, "/v1/sumeragi/key-lifecycle"),
        "iroha.sumeragi.telemetry" => (Get, "/v1/sumeragi/telemetry"),
        "iroha.sumeragi.evidence.count" => (Get, "/v1/sumeragi/evidence/count"),
        "iroha.sumeragi.evidence.submit" => (JsonPost, "/v1/sumeragi/evidence"),
        "iroha.sumeragi.vrf.commit" => (Get, "/v1/sumeragi/vrf/commit"),
        "iroha.sumeragi.vrf.reveal" => (Get, "/v1/sumeragi/vrf/reveal"),
        "iroha.da.ingest" => (JsonPost, "/v1/da/ingest"),
        "iroha.da.proof_policies" => (Get, "/v1/da/proof-policies"),
        "iroha.da.proof_policy_snapshot" => (Get, "/v1/da/proof-policies/snapshot"),
        "iroha.da.commitments.list" => (JsonPost, "/v1/da/commitments"),
        "iroha.da.commitments.prove" => (JsonPost, "/v1/da/commitments/prove"),
        "iroha.da.commitments.verify" => (JsonPost, "/v1/da/commitments/verify"),
        "iroha.da.pin_intents.list" => (JsonPost, "/v1/da/pin-intents"),
        "iroha.da.pin_intents.prove" => (JsonPost, "/v1/da/pin-intents/prove"),
        "iroha.da.pin_intents.verify" => (JsonPost, "/v1/da/pin-intents/verify"),
        "iroha.runtime.abi.active" => (Get, "/v1/runtime/abi/active"),
        "iroha.runtime.abi.hash" => (Get, "/v1/runtime/abi/hash"),
        "iroha.runtime.metrics" => (Get, "/v1/runtime/metrics"),
        "iroha.runtime.upgrades.list" => (Get, "/v1/runtime/upgrades"),
        "iroha.runtime.upgrades.propose" => (JsonPost, "/v1/runtime/upgrades/propose"),
        "iroha.proofs.query" => (JsonPost, "/v1/proofs/query"),
        "iroha.proofs.retention" => (Get, "/v1/proofs/retention"),
        "iroha.gov.proposals.deploy_contract" => (JsonPost, "/v1/gov/proposals/deploy-contract"),
        "iroha.gov.ballots.zk_v1.ballot_proof" => (JsonPost, "/v1/gov/ballots/zk-v1/ballot-proof"),
        "iroha.gov.ballots.plain" => (JsonPost, "/v1/gov/ballots/plain"),
        "iroha.gov.protected_namespaces.list" => (Get, "/v1/gov/protected-namespaces"),
        "iroha.gov.protected_namespaces.update" => (JsonPost, "/v1/gov/protected-namespaces"),
        "iroha.gov.unlocks.stats" => (Get, "/v1/gov/unlocks/stats"),
        "iroha.gov.council.current" => (Get, "/v1/gov/council/current"),
        "iroha.gov.citizens.count" => (Get, "/v1/gov/citizens"),
        "iroha.gov.enact" => (JsonPost, "/v1/gov/enact"),
        "iroha.gov.finalize" => (JsonPost, "/v1/gov/finalize"),
        "iroha.aliases.resolve_index" => (JsonPost, "/v1/aliases/resolve-index"),
        "iroha.aliases.by_account" => (JsonPost, "/v1/aliases/by-account"),
        "iroha.nfts.chain.list" => (Get, "/v1/nfts"),
        "iroha.rwas.chain.list" => (Get, "/v1/rwas"),
        "iroha.accounts.permissions" => (PathGet, "/v1/accounts/{account_id}/permissions"),
        "iroha.accounts.get" => (PathGet, "/v1/accounts/{account_id}"),
        "iroha.accounts.list" => (QueryGet, "/v1/accounts"),
        "iroha.accounts.qr" => (PathGet, "/v1/explorer/accounts/{account_id}/qr"),
        "iroha.assets.definitions.get" => {
            (PathGet, "/v1/explorer/asset-definitions/{definition_id}")
        }
        "iroha.assets.get" => (PathGet, "/v1/explorer/assets/{asset_id}"),
        "iroha.assets.list" => (QueryGet, "/v1/explorer/assets"),
        "iroha.blocks.get" => (PathGet, "/v1/explorer/blocks/{identifier}"),
        "iroha.blocks.list" => (QueryGet, "/v1/explorer/blocks"),
        "iroha.bridge.finality.bundle" => (PathGet, "/v1/bridge/finality/bundle/{height}"),
        "iroha.bridge.finality.proof" => (PathGet, "/v1/bridge/finality/{height}"),
        "iroha.contracts.code.bytes.get" => (PathGet, "/v1/contracts/code-bytes/{code_hash}"),
        "iroha.contracts.code.get" => (PathGet, "/v1/contracts/code/{code_hash}"),
        "iroha.contracts.state.get" => (QueryGet, "/v1/contracts/state"),
        "iroha.da.manifests.get" => (PathGet, "/v1/da/manifests/{ticket}"),
        "iroha.domains.get" => (PathGet, "/v1/explorer/domains/{domain_id}"),
        "iroha.domains.list" => (QueryGet, "/v1/domains"),
        "iroha.gov.contract.get" => (PathGet, "/v1/gov/contracts/{contract_address}"),
        "iroha.gov.locks.get" => (PathGet, "/v1/gov/locks/{rid}"),
        "iroha.gov.proposals.get" => (PathGet, "/v1/gov/proposals/{id}"),
        "iroha.gov.referenda.get" => (PathGet, "/v1/gov/referenda/{id}"),
        "iroha.gov.tally.get" => (PathGet, "/v1/gov/tally/{id}"),
        "iroha.instructions.get" => (PathGet, "/v1/explorer/instructions/{hash}/{index}"),
        "iroha.instructions.list" => (QueryGet, "/v1/explorer/instructions"),
        "iroha.iso20022.status.get" => (PathGet, "/v1/iso20022/messages/{msg_id}"),
        "iroha.ledger.block_proof" => (PathGet, "/v1/ledger/block/{height}/proof/{entry_hash}"),
        "iroha.ledger.headers" => (QueryGet, "/v1/ledger/headers"),
        "iroha.ledger.state_proof" => (PathGet, "/v1/ledger/state-proof/{height}"),
        "iroha.ledger.state_root" => (PathGet, "/v1/ledger/state/{height}"),
        "iroha.musubi.alias.resolve" => (PathGet, "/v1/musubi/aliases/{alias}"),
        "iroha.nfts.get" => (PathGet, "/v1/explorer/nfts/{nft_id}"),
        "iroha.nfts.list" => (QueryGet, "/v1/explorer/nfts"),
        "iroha.proofs.get" => (PathGet, "/v1/proofs/{id}"),
        "iroha.rwas.get" => (PathGet, "/v1/explorer/rwas/{rwa_id}"),
        "iroha.rwas.list" => (QueryGet, "/v1/explorer/rwas"),
        "iroha.subscriptions.get" => (PathGet, "/v1/subscriptions/{subscription_id}"),
        "iroha.subscriptions.list" => (QueryGet, "/v1/subscriptions"),
        "iroha.subscriptions.plans.list" => (QueryGet, "/v1/subscriptions/plans"),
        "iroha.sumeragi.commit_certificates" => (QueryGet, "/v1/sumeragi/commit-certificates"),
        "iroha.sumeragi.commit_qc.get" => (PathGet, "/v1/sumeragi/commit-qcs/{block_hash}"),
        "iroha.sumeragi.evidence.list" => (QueryGet, "/v1/sumeragi/evidence"),
        "iroha.sumeragi.validator_sets.get" => (PathGet, "/v1/sumeragi/validator-sets/{height}"),
        "iroha.sumeragi.vrf.epoch" => (PathGet, "/v1/sumeragi/vrf/epoch/{epoch}"),
        "iroha.sumeragi.vrf.penalties" => (PathGet, "/v1/sumeragi/vrf/penalties/{epoch}"),
        "iroha.transactions.get" => (PathGet, "/v1/explorer/transactions/{hash}"),
        "iroha.transactions.list" => (QueryGet, "/v1/explorer/transactions"),
        "iroha.vpn.sessions.get" => (PathGet, "/v1/vpn/sessions/{session_id}"),
        "iroha.node.query_projection_checkpoint_plan" => {
            (BuiltJsonPost, "/v1/node/query/projection/checkpoint/plan")
        }
        "iroha.node.query_projection_checkpoint_publish" => (
            BuiltJsonPost,
            "/v1/node/query/projection/checkpoint/publish",
        ),
        "iroha.accounts.query" => (BuiltJsonPost, "/v1/accounts/query"),
        "iroha.accounts.onboard.plan" => (BuiltJsonPost, "/v1/accounts/onboard/plan"),
        "iroha.accounts.faucet" => (BuiltJsonPost, "/v1/accounts/faucet"),
        "iroha.domains.query" => (BuiltJsonPost, "/v1/domains/query"),
        "iroha.subscriptions.plans.create" => (BuiltJsonPost, "/v1/subscriptions/plans"),
        "iroha.assets.definitions.query" => (BuiltJsonPost, "/v1/assets/definitions/query"),
        "iroha.nfts.query" => (BuiltJsonPost, "/v1/nfts/query"),
        "iroha.rwas.query" => (BuiltJsonPost, "/v1/rwas/query"),
        _ => return None,
    })
}

fn simple_manual_path_arguments(name: &str, arguments: &Map) -> Result<Value, String> {
    let mut path = Map::new();
    macro_rules! insert {
        ($key:literal, $extractor:ident) => {{
            let _ = path.insert($key.into(), Value::String($extractor(arguments)?));
        }};
    }
    match name {
        "iroha.accounts.get" | "iroha.accounts.permissions" | "iroha.accounts.qr" => {
            insert!("account_id", extract_account_id_argument);
        }
        "iroha.assets.definitions.get" => insert!("definition_id", extract_definition_id_argument),
        "iroha.assets.get" => insert!("asset_id", extract_asset_id_argument),
        "iroha.blocks.get" => insert!("identifier", extract_block_identifier_argument),
        "iroha.bridge.finality.bundle"
        | "iroha.bridge.finality.proof"
        | "iroha.ledger.state_proof"
        | "iroha.ledger.state_root"
        | "iroha.sumeragi.validator_sets.get" => insert!("height", extract_height_argument),
        "iroha.contracts.code.bytes.get" | "iroha.contracts.code.get" => {
            insert!("code_hash", extract_code_hash_argument);
        }
        "iroha.da.manifests.get" => insert!("ticket", extract_ticket_argument),
        "iroha.domains.get" => insert!("domain_id", extract_domain_id_argument),
        "iroha.gov.contract.get" => {
            insert!("contract_address", extract_contract_address_argument);
        }
        "iroha.gov.locks.get" => insert!("rid", extract_governance_entity_id_argument),
        "iroha.gov.proposals.get" | "iroha.gov.referenda.get" | "iroha.gov.tally.get" => {
            insert!("id", extract_governance_entity_id_argument);
        }
        "iroha.instructions.get" => {
            insert!("hash", extract_transaction_hash_argument);
            insert!("index", extract_instruction_index_argument);
        }
        "iroha.iso20022.status.get" => {
            insert!("msg_id", extract_iso20022_message_id_argument);
        }
        "iroha.ledger.block_proof" => {
            insert!("height", extract_height_argument);
            insert!("entry_hash", extract_entry_hash_argument);
        }
        "iroha.musubi.alias.resolve" => insert!("alias", extract_musubi_alias_argument),
        "iroha.nfts.get" => insert!("nft_id", extract_nft_id_argument),
        "iroha.proofs.get" => insert!("id", extract_proof_record_id_argument),
        "iroha.rwas.get" => insert!("rwa_id", extract_rwa_id_argument),
        "iroha.subscriptions.get" => {
            insert!("subscription_id", extract_subscription_id_argument);
        }
        "iroha.sumeragi.commit_qc.get" => {
            insert!("block_hash", extract_block_hash_argument);
        }
        "iroha.sumeragi.vrf.epoch" | "iroha.sumeragi.vrf.penalties" => {
            insert!("epoch", extract_epoch_argument);
        }
        "iroha.transactions.get" => insert!("hash", extract_transaction_hash_argument),
        "iroha.vpn.sessions.get" => insert!("session_id", extract_vpn_session_id_argument),
        _ => return Err(format!("unsupported simple MCP path route `{name}`")),
    }
    Ok(Value::Object(path))
}

fn simple_manual_json_body(name: &str, arguments: &Map) -> Result<Value, String> {
    match name {
        "iroha.node.query_projection_checkpoint_plan"
        | "iroha.node.query_projection_checkpoint_publish" => {
            build_iroha_node_query_projection_checkpoint_body(arguments)
        }
        "iroha.accounts.query"
        | "iroha.domains.query"
        | "iroha.assets.definitions.query"
        | "iroha.nfts.query"
        | "iroha.rwas.query" => build_query_envelope_body(arguments),
        "iroha.accounts.onboard.plan" => build_accounts_onboard_plan_body(arguments),
        "iroha.accounts.faucet" => build_accounts_faucet_body(arguments),
        "iroha.subscriptions.plans.create" => build_object_body_or_default(arguments),
        _ => Err(format!("unsupported simple MCP JSON route `{name}`")),
    }
}

async fn dispatch_simple_manual_route(
    name: &str,
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let (kind, route) = simple_manual_route(name)
        .ok_or_else(|| format!("unsupported simple MCP route `{name}`"))?;
    match kind {
        SimpleManualRoute::Get => dispatch_get_route(app, inbound_headers, route, arguments).await,
        SimpleManualRoute::JsonPost => {
            let body =
                build_object_body_or_flat_shortcuts(arguments, &["body", "headers", "accept"])?;
            let body = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
            dispatch_json_route(app, inbound_headers, Method::POST, route, body, arguments).await
        }
        SimpleManualRoute::BuiltJsonPost => {
            let body = simple_manual_json_body(name, arguments)?;
            let body = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
            dispatch_json_route(app, inbound_headers, Method::POST, route, body, arguments).await
        }
        SimpleManualRoute::QueryGet => {
            let query = collect_query_arguments(arguments, &["query", "headers", "accept"])?;
            let route = append_query(route.to_owned(), query.as_ref())?;
            dispatch_get_route(app, inbound_headers, route.as_str(), arguments).await
        }
        SimpleManualRoute::PathGet => {
            let path = simple_manual_path_arguments(name, arguments)?;
            let route = fill_path_template(route, Some(&path))?;
            dispatch_get_route(app, inbound_headers, route.as_str(), arguments).await
        }
    }
}

async fn dispatch_simple_manual_tool(
    name: &str,
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Option<Result<Value, String>> {
    simple_manual_route(name)?;
    Some(dispatch_simple_manual_route(name, app, inbound_headers, arguments).await)
}

async fn dispatch_openapi_tool(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    tool: &ToolSpec,
    arguments: &Map,
) -> Result<Value, String> {
    let route = fill_path_template(&tool.path_template, arguments.get("path"))?;
    let route = append_query(route, arguments.get("query"))?;
    let (body, content_type) = build_request_body(arguments)?;
    let accept = arguments
        .get("accept")
        .and_then(Value::as_str)
        .map(str::to_owned);

    let structured = dispatch_route(
        app,
        inbound_headers,
        tool.method.clone(),
        route.as_str(),
        arguments.get("headers"),
        body,
        content_type,
        accept,
    )
    .await?;

    Ok(apply_body_projection(structured, arguments.get("project")))
}

async fn dispatch_connect_session_create(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let body = build_connect_session_create_body(arguments)?;
    let body_bytes = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
    dispatch_json_route(
        app,
        inbound_headers,
        Method::POST,
        "/v1/connect/session",
        body_bytes,
        arguments,
    )
    .await
}

fn build_connect_session_create_body(arguments: &Map) -> Result<Value, String> {
    let mut rng = OsRng;
    build_connect_session_create_body_with_rng(arguments, &mut rng)
}

fn build_connect_session_create_body_with_rng<R: TryCryptoRng + ?Sized>(
    arguments: &Map,
    rng: &mut R,
) -> Result<Value, String> {
    let node = arguments
        .get("node")
        .or_else(|| arguments.get("node_url"))
        .and_then(Value::as_str);

    let mut body = arguments
        .get("body")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));

    if let Value::Object(payload) = &mut body {
        if !payload.contains_key("sid") {
            let sid = arguments
                .get("sid")
                .or_else(|| arguments.get("session_id"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .map(Ok)
                .unwrap_or_else(|| generate_connect_session_sid_b64url_with_rng(rng))?;
            payload.insert("sid".into(), Value::String(sid));
        }
        if !payload.contains_key("node") {
            if let Some(node) = node {
                payload.insert("node".into(), Value::String(node.to_owned()));
            }
        }
    }

    Ok(body)
}

fn generate_connect_session_sid_b64url_with_rng<R: TryCryptoRng + ?Sized>(
    rng: &mut R,
) -> Result<String, String> {
    let mut sid = [0_u8; 32];
    rng.try_fill_bytes(&mut sid)
        .map_err(|err| format!("Connect session sid RNG failed: {err}"))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sid))
}

async fn dispatch_connect_session_create_and_ticket(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let role = arguments
        .get("role")
        .and_then(Value::as_str)
        .ok_or_else(|| "`role` is required".to_owned())?;
    if role != "app" && role != "wallet" {
        return Err("`role` must be `app` or `wallet`".to_owned());
    }

    let create = dispatch_connect_session_create(app, inbound_headers, arguments).await?;
    let create_status = create.get("status").and_then(Value::as_u64).unwrap_or(0);
    if !(200..300).contains(&create_status) {
        return Ok(create);
    }

    let (sid, token, create_node) = {
        let create_body = create
            .get("body")
            .and_then(Value::as_object)
            .ok_or_else(|| "connect session create response is missing `body` object".to_owned())?;
        let sid = create_body
            .get("sid")
            .and_then(Value::as_str)
            .or_else(|| arguments.get("sid").and_then(Value::as_str))
            .or_else(|| arguments.get("session_id").and_then(Value::as_str))
            .ok_or_else(|| "connect session create response is missing `body.sid`".to_owned())?
            .to_owned();
        let token_key = if role == "app" {
            "token_app"
        } else {
            "token_wallet"
        };
        let token = create_body
            .get(token_key)
            .and_then(Value::as_str)
            .ok_or_else(|| {
                format!("connect session create response is missing `body.{token_key}`")
            })?
            .to_owned();
        let create_node = create_body
            .get("node")
            .and_then(Value::as_str)
            .map(str::to_owned);
        (sid, token, create_node)
    };

    let mut ticket_arguments = Map::new();
    ticket_arguments.insert("sid".into(), Value::String(sid.clone()));
    ticket_arguments.insert("role".into(), Value::String(role.to_owned()));
    ticket_arguments.insert("token".into(), Value::String(token.clone()));
    if let Some(node_url) = arguments
        .get("ticket_node_url")
        .or_else(|| arguments.get("node_url"))
        .or_else(|| arguments.get("node"))
        .and_then(Value::as_str)
        .or(create_node.as_deref())
    {
        ticket_arguments.insert("node_url".into(), Value::String(node_url.to_owned()));
    }

    let ticket = build_connect_ws_ticket(&ticket_arguments, inbound_headers)?;
    Ok(norito::json!({
        "status": create_status,
        "sid": sid,
        "role": role,
        "create": create,
        "ticket": ticket
    }))
}

async fn dispatch_connect_session_delete(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let sid = extract_connect_sid_argument(arguments)?;
    let mut path = String::from("/v1/connect/session/");
    path.push_str(&urlencoding::encode(sid));
    let extra_headers = connect_management_headers(arguments)?;
    dispatch_route_with_extra_header_policy(
        app,
        inbound_headers,
        Method::DELETE,
        path.as_str(),
        extra_headers.as_ref(),
        Vec::new(),
        None,
        arguments
            .get("accept")
            .and_then(Value::as_str)
            .map(str::to_owned),
        ExtraHeaderPolicy::ConnectManagement,
    )
    .await
}

async fn dispatch_connect_status(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let mut path = String::from("/v1/connect/status");
    if let Some(sid) = extract_optional_connect_sid_argument(arguments)? {
        path.push_str("?sid=");
        path.push_str(&urlencoding::encode(sid));
    }
    let extra_headers = connect_management_headers(arguments)?;
    dispatch_route_with_extra_header_policy(
        app,
        inbound_headers,
        Method::GET,
        path.as_str(),
        extra_headers.as_ref(),
        Vec::new(),
        None,
        arguments
            .get("accept")
            .and_then(Value::as_str)
            .map(str::to_owned),
        ExtraHeaderPolicy::ConnectManagement,
    )
    .await
}

async fn dispatch_iroha_vpn_sessions_delete(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let session_id = extract_vpn_session_id_argument(arguments)?;
    let mut path_args = Map::new();
    path_args.insert("session_id".into(), Value::String(session_id));
    let path_value = Value::Object(path_args);
    let route = fill_path_template("/v1/vpn/sessions/{session_id}", Some(&path_value))?;
    dispatch_route(
        app,
        inbound_headers,
        Method::DELETE,
        route.as_str(),
        arguments.get("headers"),
        Vec::new(),
        None,
        arguments
            .get("accept")
            .and_then(Value::as_str)
            .map(str::to_owned),
    )
    .await
}

fn build_iroha_node_query_projection_checkpoint_body(arguments: &Map) -> Result<Value, String> {
    let mut body = arguments
        .get("body")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    let payload = body
        .as_object_mut()
        .ok_or_else(|| "`body` must be an object".to_owned())?;

    if !payload.contains_key("emitted_at_unix")
        && let Some(emitted_at_unix) = arguments.get("emitted_at_unix")
    {
        payload.insert("emitted_at_unix".into(), emitted_at_unix.clone());
    }
    if !payload.contains_key("shards")
        && let Some(shards) = arguments.get("shards")
    {
        payload.insert("shards".into(), shards.clone());
    }
    if !payload.contains_key("shards") {
        return Err("`shards` is required".to_owned());
    }

    Ok(body)
}

async fn dispatch_iroha_node_query_projection_shard_catalog(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let resource = arguments
        .get("resource")
        .and_then(Value::as_str)
        .ok_or_else(|| "`resource` is required".to_owned())?;
    let path_value = norito::json!({ "resource": resource });
    let route = fill_path_template(
        "/v1/node/query/projection/catalog/{resource}",
        Some(&path_value),
    )?;

    let mut query = Map::new();
    if let Some(asset_definition_id) = arguments.get("asset_definition_id") {
        query.insert("asset_definition_id".into(), asset_definition_id.clone());
    }
    if let Some(offset) = arguments.get("offset") {
        query.insert("offset".into(), offset.clone());
    }
    if let Some(limit) = arguments.get("limit") {
        query.insert("limit".into(), limit.clone());
    }
    let query_value = (!query.is_empty()).then(|| Value::Object(query));
    let route = append_query(route, query_value.as_ref())?;

    dispatch_get_route(app, inbound_headers, route.as_str(), arguments).await
}

async fn dispatch_iroha_node_query_projection_checkpoint(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_get_route(
        app,
        inbound_headers,
        "/v1/node/query/projection/checkpoint",
        arguments,
    )
    .await
}

async fn dispatch_iroha_runtime_upgrades_activate(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_runtime_upgrades_action(
        app,
        inbound_headers,
        arguments,
        "/v1/runtime/upgrades/activate/{id}",
    )
    .await
}

async fn dispatch_iroha_runtime_upgrades_cancel(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_runtime_upgrades_action(
        app,
        inbound_headers,
        arguments,
        "/v1/runtime/upgrades/cancel/{id}",
    )
    .await
}

async fn dispatch_iroha_runtime_upgrades_action(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
    route_template: &str,
) -> Result<Value, String> {
    let upgrade_id = extract_runtime_upgrade_id_argument(arguments)?;
    let mut path_args = Map::new();
    path_args.insert("id".into(), Value::String(upgrade_id));
    let path_value = Value::Object(path_args);
    let route = fill_path_template(route_template, Some(&path_value))?;
    let body = build_object_body_or_flat_shortcuts(
        arguments,
        &["body", "path", "id", "upgrade_id", "headers", "accept"],
    )?;
    let body_bytes = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
    dispatch_json_route(
        app,
        inbound_headers,
        Method::POST,
        route.as_str(),
        body_bytes,
        arguments,
    )
    .await
}

async fn dispatch_iroha_gov_ballots_zk(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let body = build_object_body_or_flat_shortcuts(arguments, &["body", "headers", "accept"])?;
    let body_bytes = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
    dispatch_json_route(
        app,
        inbound_headers,
        Method::POST,
        "/v1/gov/ballots/zk",
        body_bytes,
        arguments,
    )
    .await
}

async fn dispatch_iroha_gov_ballots_zk_v1(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let body = build_object_body_or_flat_shortcuts(arguments, &["body", "headers", "accept"])?;
    let body_bytes = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
    dispatch_json_route(
        app,
        inbound_headers,
        Method::POST,
        "/v1/gov/ballots/zk-v1",
        body_bytes,
        arguments,
    )
    .await
}

async fn dispatch_iroha_aliases_resolve(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let body = build_object_body_or_flat_shortcuts(arguments, &["body", "headers", "accept"])?;
    let body_bytes = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
    dispatch_json_route(
        app,
        inbound_headers,
        Method::POST,
        "/v1/aliases/resolve",
        body_bytes,
        arguments,
    )
    .await
}

async fn dispatch_iroha_contracts_call(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_contracts_post(app, inbound_headers, arguments, "/v1/contracts/call").await
}

async fn dispatch_iroha_contracts_call_and_wait(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let timeout_ms = resolve_submit_wait_timeout_ms(arguments)?;
    let poll_interval_ms = resolve_submit_wait_poll_interval_ms(arguments)?;
    let terminal_statuses = resolve_submit_wait_terminal_statuses(arguments)?;

    let submit = dispatch_iroha_contracts_call(app, inbound_headers, arguments).await?;
    let submit_status = submit.get("status").and_then(Value::as_u64).unwrap_or(0);
    if !(200..300).contains(&submit_status) {
        return Ok(submit);
    }

    let tx_hash = extract_optional_transaction_hash_argument(arguments)
        .or_else(|| extract_transaction_hash_from_submit_result(&submit).ok())
        .ok_or_else(|| {
            "could not resolve transaction hash; provide `hash`/`transaction_hash` explicitly"
                .to_owned()
        })?;

    wait_for_terminal_transaction_status(
        app,
        inbound_headers,
        arguments,
        tx_hash,
        Some(submit),
        timeout_ms,
        poll_interval_ms,
        terminal_statuses,
    )
    .await
}

async fn dispatch_iroha_contracts_post(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
    route: &str,
) -> Result<Value, String> {
    let body = build_object_body_or_flat_shortcuts(arguments, &["body", "headers", "accept"])?;
    let body_bytes = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
    dispatch_json_route(
        app,
        inbound_headers,
        Method::POST,
        route,
        body_bytes,
        arguments,
    )
    .await
}

async fn dispatch_iroha_accounts_onboard(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let body = build_accounts_onboard_apply_body(arguments)?;
    let body_bytes = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
    dispatch_json_route(
        app,
        inbound_headers,
        Method::POST,
        "/v1/accounts/onboard",
        body_bytes,
        arguments,
    )
    .await
}

async fn dispatch_iroha_account_transactions(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let account_id = extract_account_id_argument(arguments)?;
    let mut path_args = Map::new();
    path_args.insert("account_id".into(), Value::String(account_id));
    let path_value = Value::Object(path_args);
    let route = fill_path_template("/v1/accounts/{account_id}/transactions", Some(&path_value))?;
    let query = collect_query_arguments(
        arguments,
        &["path", "account_id", "query", "headers", "accept"],
    )?;
    let route = append_query(route, query.as_ref())?;
    dispatch_get_route(app, inbound_headers, route.as_str(), arguments).await
}

async fn dispatch_iroha_account_history(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let account_id = extract_account_id_argument(arguments)?;
    let mut path_args = Map::new();
    path_args.insert("account_id".into(), Value::String(account_id));
    let path_value = Value::Object(path_args);
    let route = fill_path_template("/v1/accounts/{account_id}/history", Some(&path_value))?;
    let query = collect_query_arguments(
        arguments,
        &["path", "account_id", "query", "headers", "accept"],
    )?;
    let route = append_query(route, query.as_ref())?;
    dispatch_get_route(app, inbound_headers, route.as_str(), arguments).await
}

async fn dispatch_iroha_account_transactions_query(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let account_id = extract_account_id_argument(arguments)?;
    let mut path_args = Map::new();
    path_args.insert("account_id".into(), Value::String(account_id));
    let path_value = Value::Object(path_args);
    let route = fill_path_template(
        "/v1/accounts/{account_id}/transactions/query",
        Some(&path_value),
    )?;
    let body = build_query_envelope_body(arguments)?;
    let body_bytes = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
    dispatch_json_route(
        app,
        inbound_headers,
        Method::POST,
        route.as_str(),
        body_bytes,
        arguments,
    )
    .await
}

async fn dispatch_iroha_transactions_query(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_transactions_query_path(
        app,
        inbound_headers,
        arguments,
        "/v1/transactions/query",
    )
    .await
}

async fn dispatch_iroha_transactions_visible_query(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_transactions_query_path(
        app,
        inbound_headers,
        arguments,
        "/v1/transactions/visible/query",
    )
    .await
}

async fn dispatch_iroha_transactions_query_path(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
    route: &str,
) -> Result<Value, String> {
    let body = build_query_envelope_body(arguments)?;
    let body_bytes = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
    dispatch_json_route(
        app,
        inbound_headers,
        Method::POST,
        route,
        body_bytes,
        arguments,
    )
    .await
}

async fn dispatch_iroha_account_assets(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let account_id = extract_account_id_argument(arguments)?;
    let mut path_args = Map::new();
    path_args.insert("account_id".into(), Value::String(account_id));
    let path_value = Value::Object(path_args);
    let route = fill_path_template("/v1/accounts/{account_id}/assets", Some(&path_value))?;
    let query = collect_query_arguments(
        arguments,
        &["path", "account_id", "query", "headers", "accept"],
    )?;
    let route = append_query(route, query.as_ref())?;
    dispatch_get_route(app, inbound_headers, route.as_str(), arguments).await
}

async fn dispatch_iroha_account_assets_query(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let account_id = extract_account_id_argument(arguments)?;
    let mut path_args = Map::new();
    path_args.insert("account_id".into(), Value::String(account_id));
    let path_value = Value::Object(path_args);
    let route = fill_path_template("/v1/accounts/{account_id}/assets/query", Some(&path_value))?;
    let body = build_query_envelope_body(arguments)?;
    let body_bytes = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
    dispatch_json_route(
        app,
        inbound_headers,
        Method::POST,
        route.as_str(),
        body_bytes,
        arguments,
    )
    .await
}

async fn dispatch_iroha_account_portfolio(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let uaid = extract_uaid_argument(arguments)?;
    let mut path_args = Map::new();
    path_args.insert("uaid".into(), Value::String(uaid));
    let path_value = Value::Object(path_args);
    let route = fill_path_template("/v1/accounts/{uaid}/portfolio", Some(&path_value))?;
    let query =
        collect_query_arguments(arguments, &["path", "uaid", "query", "headers", "accept"])?;
    let route = append_query(route, query.as_ref())?;
    dispatch_get_route(app, inbound_headers, route.as_str(), arguments).await
}

async fn dispatch_iroha_musubi_search(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let query = collect_musubi_query_arguments(
        arguments,
        &["query", "namespace", "include_yanked", "offset", "limit"],
        true,
    )?;
    let query_value = Value::Object(query);
    let route = append_query("/v1/musubi/packages".to_owned(), Some(&query_value))?;
    dispatch_get_route(app, inbound_headers, route.as_str(), arguments).await
}

async fn dispatch_iroha_musubi_release_get(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_musubi_get_with_package_query(
        app,
        inbound_headers,
        arguments,
        "/v1/musubi/release",
        &["package"],
    )
    .await
}

async fn dispatch_iroha_musubi_package_releases(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_musubi_get_with_package_query(
        app,
        inbound_headers,
        arguments,
        "/v1/musubi/releases",
        &["package", "include_yanked"],
    )
    .await
}

async fn dispatch_iroha_musubi_package_versions(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_musubi_get_with_package_query(
        app,
        inbound_headers,
        arguments,
        "/v1/musubi/versions",
        &["package"],
    )
    .await
}

async fn dispatch_iroha_musubi_instructions_publish_release(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_musubi_instruction_post(
        app,
        inbound_headers,
        arguments,
        "/v1/musubi/instructions/publish-release",
    )
    .await
}

async fn dispatch_iroha_musubi_instructions_yank_release(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_musubi_instruction_post(
        app,
        inbound_headers,
        arguments,
        "/v1/musubi/instructions/yank-release",
    )
    .await
}

async fn dispatch_iroha_musubi_instructions_set_alias(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_musubi_instruction_post(
        app,
        inbound_headers,
        arguments,
        "/v1/musubi/instructions/set-alias",
    )
    .await
}

async fn dispatch_iroha_musubi_instructions_assert_release_exists(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_musubi_instruction_post(
        app,
        inbound_headers,
        arguments,
        "/v1/musubi/instructions/assert-release-exists",
    )
    .await
}

async fn dispatch_iroha_musubi_get_with_package_query(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
    path: &str,
    allowed_flat_keys: &[&str],
) -> Result<Value, String> {
    let query = collect_musubi_query_arguments(arguments, allowed_flat_keys, false)?;
    let query_value = Value::Object(query);
    let route = append_query(path.to_owned(), Some(&query_value))?;
    dispatch_get_route(app, inbound_headers, route.as_str(), arguments).await
}

async fn dispatch_iroha_musubi_instruction_post(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
    path: &str,
) -> Result<Value, String> {
    let body = build_object_body_or_flat_shortcuts(arguments, &["body", "headers", "accept"])?;
    let body_bytes = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
    dispatch_json_route(
        app,
        inbound_headers,
        Method::POST,
        path,
        body_bytes,
        arguments,
    )
    .await
}

async fn dispatch_iroha_subscriptions_create(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    reject_unknown_arguments(
        arguments,
        &["body", "headers", "accept"],
        "subscription creation draft",
    )?;
    let body = build_required_exact_object_body(
        arguments,
        &[
            "authority",
            "subscription_id",
            "plan_id",
            "billing_trigger_id",
            "usage_trigger_id",
            "first_charge_ms",
            "grant_usage_to_provider",
        ],
        &["authority", "subscription_id", "plan_id"],
        "subscription creation draft body",
    )?;
    let body_bytes = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
    dispatch_json_route(
        app,
        inbound_headers,
        Method::POST,
        "/v1/subscriptions",
        body_bytes,
        arguments,
    )
    .await
}

async fn dispatch_iroha_subscriptions_cancel(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_subscription_draft_action(app, inbound_headers, arguments, "cancel").await
}

async fn dispatch_iroha_subscriptions_pause(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_subscription_draft_action(app, inbound_headers, arguments, "pause").await
}

async fn dispatch_iroha_subscriptions_resume(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_subscription_draft_action(app, inbound_headers, arguments, "resume").await
}

async fn dispatch_iroha_subscriptions_keep(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_subscription_draft_action(app, inbound_headers, arguments, "keep").await
}

async fn dispatch_iroha_subscriptions_usage(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_subscription_action(app, inbound_headers, arguments, "usage").await
}

async fn dispatch_iroha_subscriptions_charge_now(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_iroha_subscription_draft_action(app, inbound_headers, arguments, "charge-now").await
}

async fn dispatch_iroha_subscription_draft_action(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
    action: &str,
) -> Result<Value, String> {
    reject_unknown_arguments(
        arguments,
        &["subscription_id", "body", "headers", "accept"],
        "subscription action draft",
    )?;
    let subscription_id = extract_exact_subscription_id_argument(arguments)?;
    let mut path_args = Map::new();
    path_args.insert("subscription_id".into(), Value::String(subscription_id));
    let path_value = Value::Object(path_args);
    let route = fill_path_template(
        format!("/v1/subscriptions/{{subscription_id}}/{action}").as_str(),
        Some(&path_value),
    )?;
    let (body_fields, required_fields): (&[&str], &[&str]) = match action {
        "pause" | "keep" => (&["authority"], &["authority"]),
        "resume" | "charge-now" => (&["authority", "charge_at_ms"], &["authority"]),
        "cancel" => (&["authority", "cancel_mode"], &["authority", "cancel_mode"]),
        _ => return Err(format!("unsupported subscription draft action `{action}`")),
    };
    let body = build_required_exact_object_body(
        arguments,
        body_fields,
        required_fields,
        "subscription action draft body",
    )?;
    let body_bytes = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
    dispatch_json_route(
        app,
        inbound_headers,
        Method::POST,
        route.as_str(),
        body_bytes,
        arguments,
    )
    .await
}

async fn dispatch_iroha_subscription_action(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
    action: &str,
) -> Result<Value, String> {
    let subscription_id = extract_subscription_id_argument(arguments)?;
    let mut path_args = Map::new();
    path_args.insert("subscription_id".into(), Value::String(subscription_id));
    let path_value = Value::Object(path_args);
    let route = fill_path_template(
        format!("/v1/subscriptions/{{subscription_id}}/{action}").as_str(),
        Some(&path_value),
    )?;
    let body = build_object_body_or_default(arguments)?;
    let body_bytes = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
    dispatch_json_route(
        app,
        inbound_headers,
        Method::POST,
        route.as_str(),
        body_bytes,
        arguments,
    )
    .await
}

async fn dispatch_iroha_asset_definitions(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let query = collect_query_arguments(arguments, &["query", "headers", "accept"])?;
    let route = append_query("/v1/assets/definitions".to_owned(), query.as_ref())?;
    dispatch_get_route(app, inbound_headers, route.as_str(), arguments).await
}

async fn dispatch_iroha_asset_holders(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let definition_id = extract_definition_id_argument(arguments)?;
    let mut path_args = Map::new();
    path_args.insert("definition_id".into(), Value::String(definition_id));
    let path_value = Value::Object(path_args);
    let route = fill_path_template("/v1/assets/{definition_id}/holders", Some(&path_value))?;
    let query = collect_query_arguments(
        arguments,
        &["path", "definition_id", "query", "headers", "accept"],
    )?;
    let route = append_query(route, query.as_ref())?;
    dispatch_get_route(app, inbound_headers, route.as_str(), arguments).await
}

async fn dispatch_iroha_asset_holders_query(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let definition_id = extract_definition_id_argument(arguments)?;
    let mut path_args = Map::new();
    path_args.insert("definition_id".into(), Value::String(definition_id));
    let path_value = Value::Object(path_args);
    let route = fill_path_template(
        "/v1/assets/{definition_id}/holders/query",
        Some(&path_value),
    )?;
    let body = build_query_envelope_body(arguments)?;
    let body_bytes = json::to_vec(&body).map_err(|err| format!("encode request body: {err}"))?;
    dispatch_json_route(
        app,
        inbound_headers,
        Method::POST,
        route.as_str(),
        body_bytes,
        arguments,
    )
    .await
}

async fn dispatch_iroha_transactions_submit(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let body = canonical_norito_body_base64(
        arguments,
        "versioned SignedTransaction",
        &["body_base64", "headers", "accept"],
    )?;
    dispatch_route(
        app,
        inbound_headers,
        Method::POST,
        iroha_torii_shared::uri::TRANSACTION,
        arguments.get("headers"),
        body,
        Some(crate::utils::NORITO_MIME_TYPE.to_owned()),
        arguments
            .get("accept")
            .and_then(Value::as_str)
            .map(str::to_owned),
    )
    .await
}

async fn dispatch_iroha_queries_submit(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let body = canonical_norito_body_base64(
        arguments,
        "versioned SignedQuery",
        &["body_base64", "headers", "accept"],
    )?;
    dispatch_route(
        app,
        inbound_headers,
        Method::POST,
        iroha_torii_shared::uri::QUERY,
        arguments.get("headers"),
        body,
        Some(crate::utils::NORITO_MIME_TYPE.to_owned()),
        arguments
            .get("accept")
            .and_then(Value::as_str)
            .map(str::to_owned),
    )
    .await
}

fn canonical_norito_body_base64(
    arguments: &Map,
    label: &str,
    allowed_fields: &[&str],
) -> Result<Vec<u8>, String> {
    reject_unknown_arguments(
        arguments,
        allowed_fields,
        &format!("canonical {label} submission"),
    )?;
    let encoded = arguments
        .get("body_base64")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("body_base64 is required for canonical {label} submission"))?;
    decode_base64_any(encoded)
        .ok_or_else(|| "body_base64 must be valid base64/base64url".to_owned())
}

fn reject_unknown_arguments(
    arguments: &Map,
    allowed_fields: &[&str],
    context: &str,
) -> Result<(), String> {
    for field in arguments.keys() {
        if !allowed_fields.contains(&field.as_str()) {
            return Err(format!(
                "unexpected `{field}` for {context}; allowed fields: {}",
                allowed_fields.join(", ")
            ));
        }
    }
    Ok(())
}

fn build_iso20022_payload_body(arguments: &Map) -> Result<(Vec<u8>, Option<String>), String> {
    let mut adapted = arguments.clone();
    if !adapted.contains_key("body_base64") && !adapted.contains_key("body") {
        if let Some(xml) = arguments
            .get("message_xml")
            .or_else(|| arguments.get("xml"))
            .and_then(Value::as_str)
        {
            adapted.insert(
                "body_base64".into(),
                Value::String(base64::engine::general_purpose::STANDARD.encode(xml.as_bytes())),
            );
            if !adapted.contains_key("content_type") {
                adapted.insert(
                    "content_type".into(),
                    Value::String("application/xml".to_owned()),
                );
            }
        }
    }

    if !adapted.contains_key("body_base64") && !adapted.contains_key("body") {
        return Err("one of `body_base64`, `message_xml`, `xml`, or `body` is required".to_owned());
    }

    build_request_body(&adapted)
}

fn iso20022_profile_headers_argument(arguments: &Map) -> Result<Option<Value>, String> {
    let mut headers = arguments
        .get("headers")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(raw_profile) = arguments.get("profile") {
        let profile = raw_profile
            .as_str()
            .ok_or_else(|| "`profile` must be a string".to_owned())?
            .trim();
        if profile.is_empty() {
            return Err("`profile` must not be empty".to_owned());
        }
        headers.insert(
            "X-Iroha-Iso-Profile".to_owned(),
            Value::String(profile.to_owned()),
        );
    }
    if headers.is_empty() {
        Ok(None)
    } else {
        Ok(Some(Value::Object(headers)))
    }
}

async fn dispatch_iroha_iso20022_pacs008_submit(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let (body, content_type) = build_iso20022_payload_body(arguments)?;
    let headers = iso20022_profile_headers_argument(arguments)?;
    dispatch_route(
        app,
        inbound_headers,
        Method::POST,
        "/v1/iso20022/pacs008",
        headers.as_ref(),
        body,
        content_type,
        arguments
            .get("accept")
            .and_then(Value::as_str)
            .map(str::to_owned),
    )
    .await
}

async fn dispatch_iroha_iso20022_pacs009_submit(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let (body, content_type) = build_iso20022_payload_body(arguments)?;
    let headers = iso20022_profile_headers_argument(arguments)?;
    dispatch_route(
        app,
        inbound_headers,
        Method::POST,
        "/v1/iso20022/pacs009",
        headers.as_ref(),
        body,
        content_type,
        arguments
            .get("accept")
            .and_then(Value::as_str)
            .map(str::to_owned),
    )
    .await
}

async fn dispatch_iroha_iso20022_lifecycle_submit(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
    route: &str,
) -> Result<Value, String> {
    let (body, content_type) = build_iso20022_payload_body(arguments)?;
    let headers = iso20022_profile_headers_argument(arguments)?;
    dispatch_route(
        app,
        inbound_headers,
        Method::POST,
        route,
        headers.as_ref(),
        body,
        content_type,
        arguments
            .get("accept")
            .and_then(Value::as_str)
            .map(str::to_owned),
    )
    .await
}

async fn dispatch_iroha_transactions_submit_and_wait(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let timeout_ms = resolve_submit_wait_timeout_ms(arguments)?;
    let poll_interval_ms = resolve_submit_wait_poll_interval_ms(arguments)?;
    let terminal_statuses = resolve_submit_wait_terminal_statuses(arguments)?;

    reject_unknown_arguments(
        arguments,
        &[
            "body_base64",
            "hash",
            "transaction_hash",
            "timeout_ms",
            "poll_interval_ms",
            "terminal_statuses",
            "status_accept",
            "headers",
            "accept",
        ],
        "canonical submit-and-wait transaction submission",
    )?;
    let submit_arguments = canonical_submit_arguments(arguments);
    let submit =
        dispatch_iroha_transactions_submit(app, inbound_headers, &submit_arguments).await?;
    let submit_status = submit.get("status").and_then(Value::as_u64).unwrap_or(0);
    if !(200..300).contains(&submit_status) {
        return Ok(submit);
    }

    let tx_hash = extract_optional_transaction_hash_argument(arguments)
        .or_else(|| extract_transaction_hash_from_submit_result(&submit).ok())
        .ok_or_else(|| {
            "could not resolve transaction hash; provide `hash`/`transaction_hash` explicitly"
                .to_owned()
        })?;

    wait_for_terminal_transaction_status(
        app,
        inbound_headers,
        arguments,
        tx_hash,
        Some(submit),
        timeout_ms,
        poll_interval_ms,
        terminal_statuses,
    )
    .await
}

fn canonical_submit_arguments(arguments: &Map) -> Map {
    let mut submit_arguments = Map::new();
    for field in ["body_base64", "headers", "accept"] {
        if let Some(value) = arguments.get(field) {
            submit_arguments.insert(field.to_owned(), value.clone());
        }
    }
    submit_arguments
}

async fn dispatch_iroha_transactions_wait(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let timeout_ms = resolve_submit_wait_timeout_ms(arguments)?;
    let poll_interval_ms = resolve_submit_wait_poll_interval_ms(arguments)?;
    let terminal_statuses = resolve_submit_wait_terminal_statuses(arguments)?;
    let tx_hash = extract_optional_transaction_hash_argument(arguments).ok_or_else(|| {
        "`hash` is required (provide `hash`, `transaction_hash`, `query.hash`, or `query.transaction_hash`)".to_owned()
    })?;

    wait_for_terminal_transaction_status(
        app,
        inbound_headers,
        arguments,
        tx_hash,
        None,
        timeout_ms,
        poll_interval_ms,
        terminal_statuses,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn wait_for_terminal_transaction_status(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
    tx_hash: String,
    submit: Option<Value>,
    timeout_ms: u64,
    poll_interval_ms: u64,
    terminal_statuses: Vec<String>,
) -> Result<Value, String> {
    let start = tokio::time::Instant::now();
    let timeout = Duration::from_millis(timeout_ms);
    let poll_interval = Duration::from_millis(poll_interval_ms);
    let mut attempts = 0_u64;
    let mut last_kind: Option<String> = None;
    let status_accept = arguments
        .get("status_accept")
        .or_else(|| arguments.get("accept"))
        .and_then(Value::as_str)
        .unwrap_or("application/json")
        .to_owned();

    loop {
        attempts = attempts.saturating_add(1);

        let mut status_arguments = Map::new();
        status_arguments.insert("hash".into(), Value::String(tx_hash.clone()));
        status_arguments.insert("scope".into(), Value::String("local".to_owned()));
        status_arguments.insert("accept".into(), Value::String(status_accept.clone()));
        if let Some(headers) = arguments.get("headers") {
            status_arguments.insert("headers".into(), headers.clone());
        }

        let status_result =
            dispatch_iroha_transactions_status(app, inbound_headers, &status_arguments).await?;
        let status_code = status_result
            .get("status")
            .and_then(Value::as_u64)
            .unwrap_or(0);

        if (200..300).contains(&status_code) {
            let kind = extract_pipeline_status_kind(&status_result).ok_or_else(|| {
                format!(
                    "status polling response is missing `body.status.kind` for `{tx_hash}`; last_status=decode_failed"
                )
            })?;
            last_kind = Some(kind.to_owned());
            if !SUPPORTED_PIPELINE_STATUS_KINDS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(kind))
            {
                return Err(format!(
                    "unsupported transaction status kind `{kind}` for `{tx_hash}`; last_status={kind}"
                ));
            }
            if is_terminal_pipeline_status(kind, &terminal_statuses) {
                let mut out = Map::new();
                out.insert("status".into(), Value::from(status_code));
                out.insert("hash".into(), Value::String(tx_hash.clone()));
                out.insert("tx_hash".into(), Value::String(tx_hash.clone()));
                out.insert("terminal_kind".into(), Value::String(kind.to_owned()));
                out.insert(
                    "terminal_statuses".into(),
                    Value::Array(
                        terminal_statuses
                            .iter()
                            .cloned()
                            .map(Value::String)
                            .collect(),
                    ),
                );
                out.insert("attempts".into(), Value::from(attempts));
                out.insert(
                    "elapsed_ms".into(),
                    Value::from(
                        start
                            .elapsed()
                            .as_millis()
                            .min(u128::from(u64::MAX))
                            .try_into()
                            .unwrap_or(u64::MAX),
                    ),
                );
                if let Some(submit) = submit.as_ref() {
                    out.insert("submit".into(), submit.clone());
                }
                out.insert("final_status".into(), status_result.clone());
                out.insert("final".into(), status_result);
                return Ok(Value::Object(out));
            }
            if should_error_on_unrequested_terminal_failure(kind, &terminal_statuses) {
                return Err(format!(
                    "transaction `{tx_hash}` reached terminal failure status `{kind}` before requested terminal statuses ({}); last_status={kind}",
                    format_submit_wait_terminal_statuses(&terminal_statuses)
                ));
            }
        } else {
            let retryable_http = status_code == 404 || status_code == 429 || status_code >= 500;
            if let Some(kind) = extract_pipeline_status_kind(&status_result) {
                last_kind = Some(kind.to_owned());
            }
            if !retryable_http {
                return Ok(status_result);
            }
        }

        if start.elapsed() >= timeout {
            break;
        }
        let remaining = timeout.saturating_sub(start.elapsed());
        tokio::time::sleep(poll_interval.min(remaining)).await;
    }

    let last_kind = last_kind
        .map(|kind| format!(" (last status kind: `{kind}`)"))
        .unwrap_or_else(|| " (last status kind: `not_observed`)".to_owned());
    Err(format!(
        "timed out waiting for terminal transaction status after {timeout_ms}ms for `{tx_hash}`{last_kind}"
    ))
}

async fn dispatch_iroha_transactions_status(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    arguments: &Map,
) -> Result<Value, String> {
    let mut query = collect_query_map(
        arguments,
        &["query", "headers", "accept", "hash", "transaction_hash"],
    )?;
    if !query
        .get("hash")
        .and_then(Value::as_str)
        .is_some_and(|hash| !hash.is_empty())
    {
        if let Some(hash) = extract_optional_transaction_hash_argument(arguments) {
            query.insert("hash".into(), Value::String(hash));
        }
    }
    // Canonicalize alias query keys before route dispatch.
    query.remove("transaction_hash");
    if !query
        .get("hash")
        .and_then(Value::as_str)
        .is_some_and(|hash| !hash.is_empty())
    {
        return Err(
            "`hash` is required (provide `hash`, `transaction_hash`, `query.hash`, or `query.transaction_hash`)"
                .to_owned(),
        );
    }

    let query_value = Value::Object(query);
    let route = append_query(
        "/v1/pipeline/transactions/status".to_owned(),
        Some(&query_value),
    )?;
    dispatch_get_route(app, inbound_headers, route.as_str(), arguments).await
}

fn resolve_submit_wait_timeout_ms(arguments: &Map) -> Result<u64, String> {
    let timeout_ms = match arguments.get("timeout_ms") {
        Some(value) => value
            .as_u64()
            .ok_or_else(|| "`timeout_ms` must be an unsigned integer".to_owned())?,
        None => DEFAULT_TX_SUBMIT_WAIT_TIMEOUT_MS,
    };
    if timeout_ms == 0 {
        return Err("`timeout_ms` must be greater than zero".to_owned());
    }
    if timeout_ms > MAX_TX_SUBMIT_WAIT_TIMEOUT_MS {
        return Err(format!(
            "`timeout_ms` must be <= {MAX_TX_SUBMIT_WAIT_TIMEOUT_MS}"
        ));
    }
    Ok(timeout_ms)
}

fn resolve_submit_wait_poll_interval_ms(arguments: &Map) -> Result<u64, String> {
    let poll_interval_ms = match arguments.get("poll_interval_ms") {
        Some(value) => value
            .as_u64()
            .ok_or_else(|| "`poll_interval_ms` must be an unsigned integer".to_owned())?,
        None => DEFAULT_TX_SUBMIT_WAIT_POLL_INTERVAL_MS,
    };
    if poll_interval_ms < MIN_TX_SUBMIT_WAIT_POLL_INTERVAL_MS {
        return Err(format!(
            "`poll_interval_ms` must be >= {MIN_TX_SUBMIT_WAIT_POLL_INTERVAL_MS}"
        ));
    }
    Ok(poll_interval_ms)
}

fn resolve_submit_wait_terminal_statuses(arguments: &Map) -> Result<Vec<String>, String> {
    let statuses = match arguments.get("terminal_statuses") {
        Some(value) => {
            let array = value
                .as_array()
                .ok_or_else(|| "`terminal_statuses` must be an array of strings".to_owned())?;
            if array.is_empty() {
                return Err("`terminal_statuses` must not be empty".to_owned());
            }
            let mut out = Vec::with_capacity(array.len());
            for value in array {
                let status = value
                    .as_str()
                    .ok_or_else(|| "`terminal_statuses` must be an array of strings".to_owned())?;
                if !SUPPORTED_PIPELINE_STATUS_KINDS
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(status))
                {
                    return Err(format!(
                        "unsupported terminal status `{status}` (supported: {})",
                        SUPPORTED_PIPELINE_STATUS_KINDS.join(", ")
                    ));
                }
                out.push(status.to_owned());
            }
            out
        }
        None => DEFAULT_TX_SUBMIT_WAIT_TERMINAL_STATUSES
            .iter()
            .map(|status| (*status).to_owned())
            .collect(),
    };
    Ok(statuses)
}

fn extract_optional_transaction_hash_argument(arguments: &Map) -> Option<String> {
    if let Some(query) = arguments.get("query").and_then(Value::as_object)
        && let Some(hash) = query.get("hash").and_then(Value::as_str)
        && !hash.is_empty()
    {
        return Some(hash.to_owned());
    }
    if let Some(query) = arguments.get("query").and_then(Value::as_object)
        && let Some(hash) = query.get("transaction_hash").and_then(Value::as_str)
        && !hash.is_empty()
    {
        return Some(hash.to_owned());
    }

    arguments
        .get("hash")
        .or_else(|| arguments.get("transaction_hash"))
        .and_then(Value::as_str)
        .filter(|hash| !hash.is_empty())
        .map(str::to_owned)
}

fn extract_connect_sid_argument(arguments: &Map) -> Result<&str, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(sid) = path.get("sid").and_then(Value::as_str)
            && !sid.is_empty()
        {
            return Ok(sid);
        }
        if let Some(sid) = path.get("session_id").and_then(Value::as_str)
            && !sid.is_empty()
        {
            return Ok(sid);
        }
    }

    arguments
        .get("sid")
        .or_else(|| arguments.get("session_id"))
        .and_then(Value::as_str)
        .filter(|sid| !sid.is_empty())
        .ok_or_else(|| {
            "`sid` is required (provide `sid`, `session_id`, `path.sid`, or `path.session_id`)"
                .to_owned()
        })
}

fn extract_optional_connect_sid_argument(arguments: &Map) -> Result<Option<&str>, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(sid) = path.get("sid").and_then(Value::as_str)
            && !sid.is_empty()
        {
            return Ok(Some(sid));
        }
        if let Some(sid) = path.get("session_id").and_then(Value::as_str)
            && !sid.is_empty()
        {
            return Ok(Some(sid));
        }
    }

    Ok(arguments
        .get("sid")
        .or_else(|| arguments.get("session_id"))
        .and_then(Value::as_str)
        .filter(|sid| !sid.is_empty()))
}

fn connect_management_headers(arguments: &Map) -> Result<Option<Value>, String> {
    let token = arguments
        .get("token_management")
        .or_else(|| arguments.get("tokenManagement"))
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty());
    let Some(token) = token else {
        return Ok(arguments.get("headers").cloned());
    };

    let mut headers = match arguments.get("headers") {
        Some(Value::Object(headers)) => headers.clone(),
        Some(_) => return Err("`headers` must be an object".to_owned()),
        None => Map::new(),
    };
    if !headers.contains_key("Authorization") && !headers.contains_key("authorization") {
        headers.insert(
            "Authorization".into(),
            Value::String(format!("Bearer {token}")),
        );
    }
    Ok(Some(Value::Object(headers)))
}

fn extract_vpn_session_id_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(session_id) = path.get("session_id").and_then(Value::as_str)
            && !session_id.is_empty()
        {
            return Ok(session_id.to_owned());
        }
        if let Some(session_id) = path.get("id").and_then(Value::as_str)
            && !session_id.is_empty()
        {
            return Ok(session_id.to_owned());
        }
    }

    arguments
        .get("session_id")
        .or_else(|| arguments.get("id"))
        .and_then(Value::as_str)
        .filter(|session_id| !session_id.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            "`session_id` is required (provide `session_id`, `id`, `path.session_id`, or `path.id`)"
                .to_owned()
        })
}

fn extract_transaction_hash_from_submit_result(submit_result: &Value) -> Result<String, String> {
    let status = submit_result
        .get("status")
        .and_then(Value::as_u64)
        .ok_or_else(|| "submit response missing HTTP status".to_owned())?;
    if !(200..300).contains(&status) {
        return Err(format!(
            "submit response status `{status}` is not successful"
        ));
    }

    let body = submit_result
        .get("body")
        .ok_or_else(|| "submit response missing `body`".to_owned())?;

    if let Some(hash) = body
        .get("tx_hash_hex")
        .and_then(Value::as_str)
        .or_else(|| body.get("tx_hash").and_then(Value::as_str))
        .or_else(|| body.get("transaction_hash").and_then(Value::as_str))
        .or_else(|| {
            body.get("payload")
                .and_then(|payload| payload.get("tx_hash"))
                .and_then(Value::as_str)
        })
        .filter(|hash| !hash.is_empty())
    {
        return normalize_submission_receipt_hash(hash);
    }

    if let Some(encoded) = body.as_str().filter(|body| !body.is_empty()) {
        let bytes = decode_base64_any(encoded)
            .ok_or_else(|| "submission response body is not valid base64/base64url".to_owned())?;
        let receipt: iroha_data_model::transaction::TransactionSubmissionReceipt =
            norito::decode_from_bytes(&bytes)
                .map_err(|err| format!("decode submission receipt: {err}"))?;
        return Ok(receipt.payload.tx_hash.to_string());
    }

    Err("submission response missing transaction hash field (`tx_hash_hex`, `tx_hash`, `transaction_hash`, `payload.tx_hash`, or base64 Norito receipt body)".to_owned())
}

fn normalize_submission_receipt_hash(hash: &str) -> Result<String, String> {
    if !hash.starts_with("hash:") {
        return Ok(hash.to_owned());
    }

    let body = norito::literal::parse("hash", hash)
        .map_err(|err| format!("decode submission receipt hash literal: {err}"))?;
    body.parse::<iroha_crypto::Hash>()
        .map(|hash| hash.to_string())
        .map_err(|err| format!("decode submission receipt hash literal body: {err}"))
}

fn extract_pipeline_status_kind(status_result: &Value) -> Option<&str> {
    let body = status_result.get("body")?;
    body.get("status")
        .and_then(Value::as_object)
        .and_then(|status| status.get("kind"))
        .and_then(Value::as_str)
}

fn is_terminal_pipeline_status(status: &str, terminal_statuses: &[String]) -> bool {
    terminal_statuses
        .iter()
        .any(|terminal| terminal.eq_ignore_ascii_case(status))
}

fn should_error_on_unrequested_terminal_failure(
    status: &str,
    terminal_statuses: &[String],
) -> bool {
    matches!(status, "Rejected" | "Expired")
        && !is_terminal_pipeline_status(status, terminal_statuses)
}

fn format_submit_wait_terminal_statuses(terminal_statuses: &[String]) -> String {
    terminal_statuses.join(", ")
}

fn extract_account_id_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(account_id) = path.get("account_id").and_then(Value::as_str) {
            return Ok(account_id.to_owned());
        }
    }
    arguments
        .get("account_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "`account_id` is required (provide `account_id` or `path.account_id`)".to_owned()
        })
}

fn extract_uaid_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(uaid) = path.get("uaid").and_then(Value::as_str) {
            return Ok(uaid.to_owned());
        }
    }
    arguments
        .get("uaid")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "`uaid` is required (provide `uaid` or `path.uaid`)".to_owned())
}

fn extract_domain_id_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(domain_id) = path.get("domain_id").and_then(Value::as_str) {
            return Ok(domain_id.to_owned());
        }
    }
    arguments
        .get("domain_id")
        .or_else(|| arguments.get("domain"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "`domain_id` is required (provide `domain_id`, `domain`, or `path.domain_id`)"
                .to_owned()
        })
}

fn extract_subscription_id_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(subscription_id) = path.get("subscription_id").and_then(Value::as_str) {
            return Ok(subscription_id.to_owned());
        }
    }
    arguments
        .get("subscription_id")
        .or_else(|| arguments.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "`subscription_id` is required (provide `subscription_id`, `id`, or `path.subscription_id`)".to_owned()
        })
}

fn extract_exact_subscription_id_argument(arguments: &Map) -> Result<String, String> {
    if arguments.contains_key("id") || arguments.contains_key("path") {
        return Err(
            "subscription draft actions accept only the exact top-level `subscription_id` field"
                .to_owned(),
        );
    }
    arguments
        .get("subscription_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "non-empty `subscription_id` is required".to_owned())
}

fn extract_iso20022_message_id_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(msg_id) = path.get("msg_id").and_then(Value::as_str) {
            return Ok(msg_id.to_owned());
        }
    }
    arguments
        .get("msg_id")
        .or_else(|| arguments.get("message_id"))
        .or_else(|| arguments.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "`msg_id` is required (provide `msg_id`, `message_id`, `id`, or `path.msg_id`)"
                .to_owned()
        })
}

fn extract_ticket_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(ticket) = path.get("ticket").and_then(Value::as_str) {
            return Ok(ticket.to_owned());
        }
    }
    arguments
        .get("ticket")
        .or_else(|| arguments.get("manifest_ticket"))
        .or_else(|| arguments.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "`ticket` is required (provide `ticket`, `manifest_ticket`, `id`, or `path.ticket`)"
                .to_owned()
        })
}

fn extract_proof_record_id_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(proof_id) = path.get("id").and_then(Value::as_str) {
            return Ok(proof_id.to_owned());
        }
    }
    arguments
        .get("id")
        .or_else(|| arguments.get("proof_id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "`id` is required (provide `id`, `proof_id`, or `path.id`)".to_owned())
}

fn extract_governance_entity_id_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(id) = path.get("id").and_then(Value::as_str) {
            return Ok(id.to_owned());
        }
        if let Some(rid) = path.get("rid").and_then(Value::as_str) {
            return Ok(rid.to_owned());
        }
    }
    arguments
        .get("id")
        .or_else(|| arguments.get("rid"))
        .or_else(|| arguments.get("proposal_id"))
        .or_else(|| arguments.get("referendum_id"))
        .or_else(|| arguments.get("tally_id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "`id` is required (provide `id`, `rid`, `proposal_id`, `referendum_id`, `tally_id`, `path.id`, or `path.rid`)".to_owned()
        })
}

fn extract_runtime_upgrade_id_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(upgrade_id) = path.get("id").and_then(Value::as_str) {
            return Ok(upgrade_id.to_owned());
        }
    }
    arguments
        .get("id")
        .or_else(|| arguments.get("upgrade_id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "`id` is required (provide `id`, `upgrade_id`, or `path.id`)".to_owned())
}

fn extract_height_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(height) = path.get("height").and_then(value_to_string) {
            return Ok(height);
        }
    }
    arguments
        .get("height")
        .or_else(|| arguments.get("block_height"))
        .and_then(value_to_string)
        .ok_or_else(|| {
            "`height` is required (provide `height`, `block_height`, or `path.height`)".to_owned()
        })
}

fn extract_view_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(view) = path.get("view").and_then(value_to_string) {
            return Ok(view);
        }
    }
    arguments
        .get("view")
        .and_then(value_to_string)
        .ok_or_else(|| "`view` is required (provide `view` or `path.view`)".to_owned())
}

fn extract_epoch_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(epoch) = path.get("epoch").and_then(value_to_string) {
            return Ok(epoch);
        }
    }
    arguments
        .get("epoch")
        .and_then(value_to_string)
        .ok_or_else(|| "`epoch` is required (provide `epoch` or `path.epoch`)".to_owned())
}

fn extract_entry_hash_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(entry_hash) = path.get("entry_hash").and_then(Value::as_str) {
            return Ok(entry_hash.to_owned());
        }
    }
    arguments
        .get("entry_hash")
        .or_else(|| arguments.get("tx_hash"))
        .or_else(|| arguments.get("hash"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "`entry_hash` is required (provide `entry_hash`, `tx_hash`, `hash`, or `path.entry_hash`)".to_owned()
        })
}

fn extract_definition_id_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(definition_id) = path.get("definition_id").and_then(Value::as_str) {
            return Ok(definition_id.to_owned());
        }
    }
    arguments
        .get("definition_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "`definition_id` is required (provide `definition_id` or `path.definition_id`)"
                .to_owned()
        })
}

fn extract_asset_id_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(asset_id) = path.get("asset_id").and_then(Value::as_str) {
            return Ok(asset_id.to_owned());
        }
    }
    arguments
        .get("asset_id")
        .or_else(|| arguments.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "`asset_id` is required (provide `asset_id`, `id`, or `path.asset_id`)".to_owned()
        })
}

fn extract_nft_id_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(nft_id) = path.get("nft_id").and_then(Value::as_str) {
            return Ok(nft_id.to_owned());
        }
    }
    arguments
        .get("nft_id")
        .or_else(|| arguments.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "`nft_id` is required (provide `nft_id`, `id`, or `path.nft_id`)".to_owned())
}

fn extract_rwa_id_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(rwa_id) = path.get("rwa_id").and_then(Value::as_str) {
            return Ok(rwa_id.to_owned());
        }
    }
    arguments
        .get("rwa_id")
        .or_else(|| arguments.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "`rwa_id` is required (provide `rwa_id`, `id`, or `path.rwa_id`)".to_owned())
}

fn extract_bundle_id_hex_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(bundle_id_hex) = path.get("bundle_id_hex").and_then(Value::as_str) {
            return Ok(bundle_id_hex.to_owned());
        }
    }
    arguments
        .get("bundle_id_hex")
        .or_else(|| arguments.get("bundle_id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "`bundle_id_hex` is required (provide `bundle_id_hex`, `bundle_id`, or `path.bundle_id_hex`)".to_owned()
        })
}

fn extract_certificate_id_hex_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(certificate_id_hex) = path.get("certificate_id_hex").and_then(Value::as_str) {
            return Ok(certificate_id_hex.to_owned());
        }
    }
    arguments
        .get("certificate_id_hex")
        .or_else(|| arguments.get("certificate_id"))
        .or_else(|| arguments.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "`certificate_id_hex` is required (provide `certificate_id_hex`, `certificate_id`, `id`, or `path.certificate_id_hex`)".to_owned()
        })
}

fn extract_transaction_hash_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(hash) = path.get("hash").and_then(Value::as_str) {
            return Ok(hash.to_owned());
        }
        if let Some(hash) = path.get("transaction_hash").and_then(Value::as_str) {
            return Ok(hash.to_owned());
        }
    }
    arguments
        .get("hash")
        .or_else(|| arguments.get("transaction_hash"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "`hash` is required (provide `hash`, `transaction_hash`, `path.hash`, or `path.transaction_hash`)".to_owned()
        })
}

fn extract_block_hash_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(block_hash) = path.get("block_hash").and_then(Value::as_str) {
            return Ok(block_hash.to_owned());
        }
    }
    arguments
        .get("block_hash")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "`block_hash` is required (provide `block_hash` or `path.block_hash`)".to_owned()
        })
}

fn extract_code_hash_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(code_hash) = path.get("code_hash").and_then(Value::as_str) {
            return Ok(code_hash.to_owned());
        }
    }
    arguments
        .get("code_hash")
        .or_else(|| arguments.get("hash"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "`code_hash` is required (provide `code_hash`, `hash`, or `path.code_hash`)".to_owned()
        })
}

fn extract_contract_address_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(contract_address) = path.get("contract_address").and_then(Value::as_str) {
            return Ok(contract_address.to_owned());
        }
    }
    arguments
        .get("contract_address")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "`contract_address` is required (provide `contract_address` or `path.contract_address`)"
                .to_owned()
        })
}

fn extract_instruction_index_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(index) = path.get("index").and_then(value_to_string) {
            return Ok(index);
        }
    }
    arguments
        .get("index")
        .or_else(|| arguments.get("instruction_index"))
        .and_then(value_to_string)
        .ok_or_else(|| {
            "`index` is required (provide `index`, `instruction_index`, or `path.index`)".to_owned()
        })
}

fn extract_block_identifier_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(identifier) = path.get("identifier").and_then(value_to_string) {
            return Ok(identifier);
        }
    }
    arguments
        .get("identifier")
        .or_else(|| arguments.get("block_identifier"))
        .or_else(|| arguments.get("block_height"))
        .or_else(|| arguments.get("block_hash"))
        .and_then(value_to_string)
        .ok_or_else(|| {
            "`identifier` is required (provide `identifier`, `block_identifier`, `block_height`, `block_hash`, or `path.identifier`)".to_owned()
        })
}

fn build_query_envelope_body(arguments: &Map) -> Result<Value, String> {
    if let Some(body) = arguments.get("body") {
        return body
            .as_object()
            .map(|_| body.clone())
            .ok_or_else(|| "`body` must be an object".to_owned());
    }

    let mut env = Map::new();
    for key in [
        "query",
        "filter",
        "select",
        "aggregate",
        "sort",
        "fetch_size",
    ] {
        if let Some(value) = arguments.get(key) {
            env.insert(key.to_owned(), value.clone());
        }
    }

    if let Some(pagination) = arguments.get("pagination") {
        let pagination_obj = pagination
            .as_object()
            .ok_or_else(|| "`pagination` must be an object".to_owned())?;
        env.insert(
            "pagination".to_owned(),
            Value::Object(pagination_obj.clone()),
        );
    } else {
        let mut pagination = Map::new();
        if let Some(limit) = arguments.get("limit") {
            pagination.insert("limit".to_owned(), limit.clone());
        }
        if let Some(offset) = arguments.get("offset") {
            pagination.insert("offset".to_owned(), offset.clone());
        }
        if !pagination.is_empty() {
            env.insert("pagination".to_owned(), Value::Object(pagination));
        }
    }

    Ok(Value::Object(env))
}

fn build_object_body_or_default(arguments: &Map) -> Result<Value, String> {
    if let Some(body) = arguments.get("body") {
        return body
            .as_object()
            .map(|_| body.clone())
            .ok_or_else(|| "`body` must be an object".to_owned());
    }
    Ok(Value::Object(Map::new()))
}

fn build_required_object_body(arguments: &Map) -> Result<Value, String> {
    arguments
        .get("body")
        .ok_or_else(|| "`body` is required".to_owned())?
        .as_object()
        .map(|body| Value::Object(body.clone()))
        .ok_or_else(|| "`body` must be an object".to_owned())
}

fn build_required_exact_object_body(
    arguments: &Map,
    allowed_fields: &[&str],
    required_fields: &[&str],
    context: &str,
) -> Result<Value, String> {
    let body = build_required_object_body(arguments)?;
    let body = body.as_object().expect("required object body");
    reject_unknown_arguments(body, allowed_fields, context)?;
    if let Some(field) = required_fields
        .iter()
        .find(|field| !body.contains_key(**field))
    {
        return Err(format!("`{field}` is required for {context}"));
    }
    Ok(Value::Object(body.clone()))
}

fn build_object_body_or_flat_shortcuts(
    arguments: &Map,
    ignored_keys: &[&str],
) -> Result<Value, String> {
    if let Some(body) = arguments.get("body") {
        return body
            .as_object()
            .map(|_| body.clone())
            .ok_or_else(|| "`body` must be an object".to_owned());
    }

    let mut payload = Map::new();
    for (key, value) in arguments {
        if ignored_keys.iter().any(|ignored| key == ignored) {
            continue;
        }
        if value.is_null() {
            continue;
        }
        payload.insert(key.clone(), value.clone());
    }

    if payload.is_empty() {
        return Err("`body` is required (or provide flat top-level fields)".to_owned());
    }

    Ok(Value::Object(payload))
}

fn build_accounts_onboard_exact_body(
    arguments: &Map,
    allowed_fields: &[&str],
    required_fields: &[&str],
) -> Result<Value, String> {
    let body = if let Some(body) = arguments.get("body") {
        body.as_object()
            .cloned()
            .ok_or_else(|| "`body` must be an object".to_owned())?
    } else {
        let mut payload = Map::new();
        for (key, value) in arguments {
            if matches!(key.as_str(), "headers" | "accept") || value.is_null() {
                continue;
            }
            payload.insert(key.clone(), value.clone());
        }
        payload
    };
    if let Some(field) = body
        .keys()
        .find(|field| !allowed_fields.contains(&field.as_str()))
    {
        return Err(format!(
            "unsupported account onboarding field `{field}`; tokens, keys, and legacy identity fields are forbidden"
        ));
    }
    if let Some(field) = required_fields
        .iter()
        .find(|field| !body.contains_key(**field))
    {
        return Err(format!("`{field}` is required"));
    }
    Ok(Value::Object(body))
}

fn build_accounts_onboard_plan_body(arguments: &Map) -> Result<Value, String> {
    build_accounts_onboard_exact_body(
        arguments,
        &["version", "alias", "account_id", "permissions"],
        &["version", "alias", "account_id"],
    )
}

fn build_accounts_onboard_apply_body(arguments: &Map) -> Result<Value, String> {
    build_accounts_onboard_exact_body(arguments, &["receipt"], &["receipt"])
}

fn build_accounts_faucet_body(arguments: &Map) -> Result<Value, String> {
    if let Some(body) = arguments.get("body") {
        return body
            .as_object()
            .map(|_| body.clone())
            .ok_or_else(|| "`body` must be an object".to_owned());
    }

    let account_id = arguments
        .get("account_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "`account_id` is required (or provide `body.account_id`)".to_owned())?;

    let mut payload = Map::new();
    payload.insert(
        "account_id".to_owned(),
        Value::String(account_id.to_owned()),
    );
    Ok(Value::Object(payload))
}

fn collect_query_arguments(
    arguments: &Map,
    ignored_keys: &[&str],
) -> Result<Option<Value>, String> {
    let query = collect_query_map(arguments, ignored_keys)?;
    if query.is_empty() {
        return Ok(None);
    }
    Ok(Some(Value::Object(query)))
}

fn collect_query_map(arguments: &Map, ignored_keys: &[&str]) -> Result<Map, String> {
    if let Some(query) = arguments.get("query") {
        return query
            .as_object()
            .cloned()
            .ok_or_else(|| "`query` must be an object".to_owned());
    }

    let mut query = Map::new();
    for (key, value) in arguments {
        if ignored_keys.iter().any(|ignored| key == ignored) {
            continue;
        }
        if value.is_null() {
            continue;
        }
        query.insert(key.clone(), value.clone());
    }
    Ok(query)
}

fn collect_musubi_query_arguments(
    arguments: &Map,
    allowed_flat_keys: &[&str],
    allow_query_string: bool,
) -> Result<Map, String> {
    let mut query = Map::new();

    if let Some(params) = arguments.get("params") {
        let params = params
            .as_object()
            .ok_or_else(|| "`params` must be an object".to_owned())?;
        query.extend(params.clone());
    }

    if let Some(value) = arguments.get("query") {
        if let Some(object) = value.as_object() {
            query.extend(object.clone());
        } else if allow_query_string {
            query.insert("query".to_owned(), value.clone());
        } else {
            return Err("`query` must be an object for this Musubi tool".to_owned());
        }
    }

    for key in allowed_flat_keys {
        if let Some(value) = arguments.get(*key)
            && !value.is_null()
        {
            query.insert((*key).to_owned(), value.clone());
        }
    }

    Ok(query)
}

fn extract_musubi_alias_argument(arguments: &Map) -> Result<String, String> {
    if let Some(path) = arguments.get("path") {
        let path = path
            .as_object()
            .ok_or_else(|| "`path` must be an object".to_owned())?;
        if let Some(alias) = path
            .get("alias")
            .or_else(|| path.get("name"))
            .and_then(Value::as_str)
            .filter(|alias| !alias.is_empty())
        {
            return Ok(alias.to_owned());
        }
    }

    arguments
        .get("alias")
        .or_else(|| arguments.get("name"))
        .and_then(Value::as_str)
        .filter(|alias| !alias.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "`alias` is required (provide `alias`, `name`, or `path.alias`)".to_owned())
}

async fn dispatch_get_route(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    path_and_query: &str,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_route(
        app,
        inbound_headers,
        Method::GET,
        path_and_query,
        arguments.get("headers"),
        Vec::new(),
        None,
        arguments
            .get("accept")
            .and_then(Value::as_str)
            .map(str::to_owned),
    )
    .await
}

async fn dispatch_json_route(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    method: Method,
    path_and_query: &str,
    body: Vec<u8>,
    arguments: &Map,
) -> Result<Value, String> {
    dispatch_route(
        app,
        inbound_headers,
        method,
        path_and_query,
        arguments.get("headers"),
        body,
        Some("application/json".to_owned()),
        arguments
            .get("accept")
            .and_then(Value::as_str)
            .map(str::to_owned),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn dispatch_route(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    method: Method,
    path_and_query: &str,
    extra_headers: Option<&Value>,
    body: Vec<u8>,
    content_type: Option<String>,
    accept: Option<String>,
) -> Result<Value, String> {
    dispatch_route_with_extra_header_policy(
        app,
        inbound_headers,
        method,
        path_and_query,
        extra_headers,
        body,
        content_type,
        accept,
        ExtraHeaderPolicy::Default,
    )
    .await
}

#[derive(Clone, Copy)]
enum ExtraHeaderPolicy {
    Default,
    ConnectManagement,
}

impl ExtraHeaderPolicy {
    fn allows_reserved_extra_header(self, lowered: &str) -> bool {
        matches!(self, Self::ConnectManagement) && lowered == "authorization"
    }
}

#[allow(clippy::too_many_arguments)]
async fn dispatch_route_with_extra_header_policy(
    app: &SharedAppState,
    inbound_headers: &HeaderMap,
    method: Method,
    path_and_query: &str,
    extra_headers: Option<&Value>,
    body: Vec<u8>,
    content_type: Option<String>,
    accept: Option<String>,
    extra_header_policy: ExtraHeaderPolicy,
) -> Result<Value, String> {
    let dispatched_remote_ip = dispatched_remote_ip(inbound_headers);
    let dispatched_connect_addr = dispatched_connect_addr(dispatched_remote_ip);
    let mut request = Request::builder()
        .method(method.clone())
        .uri(path_and_query)
        .body(Body::from(body))
        .map_err(|err| format!("build request: {err}"))?;

    {
        let headers = request.headers_mut();
        forward_dispatch_auth_headers(headers, inbound_headers, &method, path_and_query)?;
        apply_extra_headers_with_policy(headers, extra_headers, extra_header_policy)?;
        if let Some(accept_value) = accept {
            let value = HeaderValue::from_str(&accept_value)
                .map_err(|err| format!("invalid accept header: {err}"))?;
            headers.insert(header::ACCEPT, value);
        }
        if let Some(content_type_value) = content_type {
            let value = HeaderValue::from_str(&content_type_value)
                .map_err(|err| format!("invalid content_type header: {err}"))?;
            headers.insert(header::CONTENT_TYPE, value);
        }
        let remote_addr_header = HeaderName::from_static(limits::REMOTE_ADDR_HEADER);
        headers.remove(&remote_addr_header);
        if let Some(remote_ip) = dispatched_remote_ip {
            let value = HeaderValue::from_str(&remote_ip.to_string())
                .map_err(|err| format!("invalid remote addr header: {err}"))?;
            headers.insert(remote_addr_header, value);
        }
    }

    let router = {
        let guard = app
            .mcp_dispatch_router
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .clone()
            .ok_or_else(|| "mcp router unavailable".to_owned())?
    };

    let service = router
        .into_make_service_with_connect_info::<SocketAddr>()
        .oneshot(dispatched_connect_addr)
        .await
        .map_err(|err| format!("dispatch connect-info failed: {err}"))?;

    let response = service
        .oneshot(request)
        .await
        .map_err(|err| format!("dispatch failed: {err}"))?;
    response_to_value(response).await
}

fn dispatched_remote_ip(inbound_headers: &HeaderMap) -> Option<IpAddr> {
    inbound_headers
        .get(limits::REMOTE_ADDR_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok())
}

fn dispatched_connect_addr(remote_ip: Option<IpAddr>) -> SocketAddr {
    SocketAddr::new(remote_ip.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED)), 0)
}

fn build_request_body(arguments: &Map) -> Result<(Vec<u8>, Option<String>), String> {
    if let Some(encoded) = arguments.get("body_base64").and_then(Value::as_str) {
        let bytes = decode_base64_any(encoded)
            .ok_or_else(|| "body_base64 must be valid base64/base64url".to_owned())?;
        let content_type = arguments
            .get("content_type")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| Some(crate::utils::NORITO_MIME_TYPE.to_owned()));
        return Ok((bytes, content_type));
    }

    if let Some(body_value) = arguments.get("body") {
        let bytes = json::to_vec(body_value).map_err(|err| format!("encode body: {err}"))?;
        let content_type = arguments
            .get("content_type")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| Some("application/json".to_owned()));
        return Ok((bytes, content_type));
    }

    Ok((Vec::new(), None))
}

fn decode_base64_any(input: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(input)
        .ok()
        .or_else(|| base64::engine::general_purpose::URL_SAFE.decode(input).ok())
        .or_else(|| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(input)
                .ok()
        })
}

fn fill_path_template(path_template: &str, path_args: Option<&Value>) -> Result<String, String> {
    let args = path_args
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut out = String::with_capacity(path_template.len() + 16);
    let mut chars = path_template.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch != '{' {
            out.push(ch);
            continue;
        }
        let mut key = String::new();
        while let Some(next) = chars.next() {
            if next == '}' {
                break;
            }
            key.push(next);
        }
        if key.is_empty() {
            return Err("invalid path template placeholder".to_owned());
        }
        let value = args
            .get(&key)
            .and_then(value_to_string)
            .ok_or_else(|| format!("missing required path argument `{key}`"))?;
        out.push_str(&urlencoding::encode(&value));
    }

    Ok(out)
}

fn append_query(path: String, query: Option<&Value>) -> Result<String, String> {
    let Some(map) = query.and_then(Value::as_object) else {
        return Ok(path);
    };
    if map.is_empty() {
        return Ok(path);
    }
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in map {
        if value.is_null() {
            continue;
        }
        let value =
            value_to_string(value).ok_or_else(|| format!("invalid query value for `{key}`"))?;
        serializer.append_pair(key, &value);
    }
    let encoded = serializer.finish();
    if encoded.is_empty() {
        return Ok(path);
    }
    Ok(format!("{path}?{encoded}"))
}

fn value_to_string(value: &Value) -> Option<String> {
    if value.is_null() {
        return None;
    }
    if let Some(s) = value.as_str() {
        return Some(s.to_owned());
    }
    if let Some(i) = value.as_i64() {
        return Some(i.to_string());
    }
    if let Some(u) = value.as_u64() {
        return Some(u.to_string());
    }
    if let Some(f) = value.as_f64() {
        return Some(f.to_string());
    }
    if let Some(b) = value.as_bool() {
        return Some(b.to_string());
    }
    json::to_string(value).ok()
}

fn forward_auth_headers(out: &mut HeaderMap, inbound: &HeaderMap) -> Result<(), String> {
    for header_name in [
        header::AUTHORIZATION,
        HeaderName::from_static(HEADER_X_IROHA_ACCOUNT),
        HeaderName::from_static(HEADER_X_IROHA_SIGNATURE),
    ] {
        if let Some(value) = inbound.get(&header_name) {
            out.insert(header_name, value.clone());
        }
    }
    let api_token_header = HeaderName::from_static(HEADER_X_API_TOKEN);
    let mut api_tokens = inbound.get_all(&api_token_header).iter();
    if let Some(value) = api_tokens.next() {
        if api_tokens.next().is_some() {
            return Err(format!(
                "multiple {HEADER_X_API_TOKEN} headers are not allowed"
            ));
        }
        let mut value = value.clone();
        value.set_sensitive(true);
        out.insert(api_token_header, value);
    }
    Ok(())
}

fn forward_dispatch_auth_headers(
    out: &mut HeaderMap,
    inbound: &HeaderMap,
    method: &Method,
    path_and_query: &str,
) -> Result<(), String> {
    forward_auth_headers(out, inbound)?;
    if is_onboarding_dispatch_route(method, path_and_query) {
        forward_onboarding_auth_header(out, inbound)?;
    }
    Ok(())
}

fn is_onboarding_dispatch_route(method: &Method, path_and_query: &str) -> bool {
    let path = path_and_query
        .split_once('?')
        .map_or(path_and_query, |(path, _)| path);
    (method == Method::POST
        && (path == "/v1/accounts/onboard" || path == "/v1/accounts/onboard/plan"))
        || (method == Method::GET && path == "/v1/accounts/onboarding/readiness")
}

fn forward_onboarding_auth_header(out: &mut HeaderMap, inbound: &HeaderMap) -> Result<(), String> {
    let header_name = HeaderName::from_static(crate::HEADER_ONBOARDING_API_TOKEN);
    let mut supplied = inbound.get_all(&header_name).iter();
    let Some(value) = supplied.next() else {
        return Ok(());
    };
    if supplied.next().is_some() {
        return Err(format!(
            "multiple {} headers are not allowed",
            crate::HEADER_ONBOARDING_API_TOKEN
        ));
    }

    let mut value = value.clone();
    value.set_sensitive(true);
    out.insert(header_name, value);
    Ok(())
}

fn apply_extra_headers(out: &mut HeaderMap, value: Option<&Value>) -> Result<(), String> {
    apply_extra_headers_with_policy(out, value, ExtraHeaderPolicy::Default)
}

fn apply_extra_headers_with_policy(
    out: &mut HeaderMap,
    value: Option<&Value>,
    policy: ExtraHeaderPolicy,
) -> Result<(), String> {
    let Some(headers_obj) = value.and_then(Value::as_object) else {
        return Ok(());
    };

    for (raw_name, raw_value) in headers_obj {
        let lowered = raw_name.to_ascii_lowercase();
        if is_reserved_extra_header(&lowered) && !policy.allows_reserved_extra_header(&lowered) {
            continue;
        }
        let header_name: HeaderName = raw_name
            .parse()
            .map_err(|err| format!("invalid header name `{raw_name}`: {err}"))?;
        let header_value = value_to_string(raw_value)
            .ok_or_else(|| format!("invalid header value for `{raw_name}`"))?;
        let header_value = HeaderValue::from_str(&header_value)
            .map_err(|err| format!("invalid header value for `{raw_name}`: {err}"))?;
        out.insert(header_name, header_value);
    }
    Ok(())
}

fn is_reserved_extra_header(lowered: &str) -> bool {
    matches!(
        lowered,
        "authorization"
            | "content-length"
            | "host"
            | "connection"
            | limits::FORWARDED_FOR_HEADER
            | "x-forwarded-client-cert"
            | "x-iroha-timestamp-ms"
            | "x-iroha-nonce"
            | "x-iroha-witness"
    ) || lowered == HEADER_X_API_TOKEN
        || lowered == HEADER_X_IROHA_ACCOUNT
        || lowered == HEADER_X_IROHA_SIGNATURE
        || lowered == crate::HEADER_ONBOARDING_API_TOKEN
        || lowered == limits::REMOTE_ADDR_HEADER
        || lowered.starts_with("x-iroha-internal-")
}

async fn response_to_value(response: Response) -> Result<Value, String> {
    let status = response.status();
    let headers = response.headers().clone();
    let body_bytes = response
        .into_body()
        .collect()
        .await
        .map_err(|err| format!("read response body: {err}"))?
        .to_bytes();

    let headers_value = headers_to_value(&headers);
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let body_value = decode_response_body(&body_bytes, content_type.as_deref());

    let mut structured = Map::new();
    structured.insert("status".into(), Value::from(u64::from(status.as_u16())));
    structured.insert("headers".into(), headers_value);
    structured.insert(
        "content_type".into(),
        content_type.map(Value::String).unwrap_or(Value::Null),
    );
    structured.insert("body".into(), body_value);

    Ok(Value::Object(structured))
}

fn headers_to_value(headers: &HeaderMap) -> Value {
    let mut out = Map::new();
    for (name, value) in headers {
        if let Ok(as_str) = value.to_str() {
            out.insert(name.as_str().to_owned(), Value::String(as_str.to_owned()));
        }
    }
    Value::Object(out)
}

fn decode_response_body(bytes: &[u8], content_type: Option<&str>) -> Value {
    if bytes.is_empty() {
        return Value::Null;
    }
    // Reparse JSON into the typed value tree before it crosses the MCP
    // boundary. Malformed route output is carried as an escaped string below;
    // response bytes are never spliced into the outer JSON-RPC document.
    if content_type.is_some_and(|ct| ct.to_ascii_lowercase().contains("json"))
        && let Ok(value) = json::from_slice::<Value>(bytes)
    {
        return value;
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Value::String(text.to_owned());
    }
    Value::String(base64::engine::general_purpose::STANDARD.encode(bytes))
}

fn apply_body_projection(mut structured: Value, projection: Option<&Value>) -> Value {
    let Some(keys) = projection.and_then(parse_projection_keys) else {
        return structured;
    };
    if keys.is_empty() {
        return structured;
    }
    if let Some(body) = structured
        .as_object_mut()
        .and_then(|payload| payload.get_mut("body"))
    {
        project_value_keys(body, &keys);
    }
    structured
}

fn parse_projection_keys(value: &Value) -> Option<Vec<String>> {
    let keys = value
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    Some(keys)
}

fn project_value_keys(value: &mut Value, keys: &[String]) {
    match value {
        Value::Object(object) => {
            object.retain(|key, _| keys.iter().any(|needle| needle == key));
        }
        Value::Array(items) => {
            for item in items {
                if let Some(object) = item.as_object_mut() {
                    object.retain(|key, _| keys.iter().any(|needle| needle == key));
                }
            }
        }
        _ => {}
    }
}

fn build_connect_ws_ticket(arguments: &Map, inbound_headers: &HeaderMap) -> Result<Value, String> {
    let sid = extract_connect_sid_argument(arguments)?;
    let role = arguments
        .get("role")
        .and_then(Value::as_str)
        .ok_or_else(|| "`role` is required".to_owned())?;
    if role != "app" && role != "wallet" {
        return Err("`role` must be `app` or `wallet`".to_owned());
    }
    let token = arguments
        .get("token")
        .and_then(Value::as_str)
        .or_else(|| match role {
            "app" => arguments.get("token_app").and_then(Value::as_str),
            "wallet" => arguments.get("token_wallet").and_then(Value::as_str),
            _ => None,
        })
        .ok_or_else(|| {
            "`token` is required (or provide `token_app`/`token_wallet` matching `role`)".to_owned()
        })?;
    let node = arguments
        .get("node_url")
        .or_else(|| arguments.get("node"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| infer_node_url(inbound_headers));

    let mut url = parse_node_url(&node)?;
    url.set_path("/v1/connect/ws");
    {
        let mut query = url.query_pairs_mut();
        query.clear();
        query.append_pair("sid", sid);
        query.append_pair("role", role);
    }

    let protocol_token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(token.as_bytes());

    Ok(norito::json!({
        "ws_url": (url.to_string()),
        "authorization_header": (format!("Bearer {token}")),
        "sec_websocket_protocol": (format!("iroha-connect.token.v1.{protocol_token}"))
    }))
}

fn infer_node_url(inbound_headers: &HeaderMap) -> String {
    let host = inbound_headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("127.0.0.1:8080");
    let proto = inbound_headers
        .get(HEADER_X_FORWARDED_PROTO)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("http");
    format!("{proto}://{host}")
}

fn parse_node_url(raw: &str) -> Result<url::Url, String> {
    let parsed = if raw.contains("://") {
        url::Url::parse(raw)
    } else {
        let mut with_scheme = String::from("http://");
        with_scheme.push_str(raw);
        url::Url::parse(&with_scheme)
    }
    .map_err(|err| format!("invalid node url `{raw}`: {err}"))?;

    let mut url = parsed;
    match url.scheme() {
        "http" => {
            url.set_scheme("ws")
                .map_err(|_| "failed to convert http->ws".to_owned())?;
        }
        "https" => {
            url.set_scheme("wss")
                .map_err(|_| "failed to convert https->wss".to_owned())?;
        }
        "ws" | "wss" => {}
        other => {
            return Err(format!(
                "unsupported node URL scheme `{other}`; expected http/https/ws/wss"
            ));
        }
    }
    Ok(url)
}

/// Build the HTTP status + JSON-RPC error payload for oversized requests.
pub(crate) fn oversized_payload_response(max_request_bytes: usize) -> (StatusCode, Value) {
    (
        StatusCode::PAYLOAD_TOO_LARGE,
        jsonrpc_error_response(
            None,
            JSONRPC_INVALID_REQUEST,
            "mcp request body exceeds configured size limit",
            Some(norito::json!({
                "max_request_bytes": max_request_bytes
            })),
        ),
    )
}

/// Build the JSON-RPC payload for internal dispatch failures.
pub(crate) fn internal_error_payload(message: &str) -> Value {
    jsonrpc_error_response(
        None,
        MCP_TOOL_EXECUTION_ERROR,
        message,
        Some(norito::json!({
            "kind": "dispatch_error"
        })),
    )
}

pub(crate) fn method_not_allowed_payload() -> Value {
    jsonrpc_error_response(
        None,
        JSONRPC_METHOD_NOT_FOUND,
        "only JSON-RPC over POST is supported",
        None,
    )
}

pub(crate) fn invalid_json_payload(err: &json::Error) -> Value {
    let mut msg = String::from("invalid json payload: ");
    let _ = write!(msg, "{err}");
    jsonrpc_error_response(None, JSONRPC_PARSE_ERROR, &msg, None)
}

#[cfg(all(test, feature = "app_api"))]
#[path = "mcp/dispatch_security_tests.rs"]
mod dispatch_security_tests;

#[cfg(all(test, feature = "app_api"))]
#[path = "mcp/tests.rs"]
mod tests;
