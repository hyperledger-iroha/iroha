//! Static authority for Torii's OpenAPI description.
//!
//! The package-local document is an exact mirror of the canonical release
//! artifact. Torii parses it once with Norito JSON, then removes only operations
//! disabled by the compiled route catalog. This keeps every feature profile
//! aligned with the mounted router without compiling a second schema builder.

use std::{collections::BTreeSet, sync::LazyLock};

use iroha_torii_shared::route_catalog::{
    CATALOGED_ROUTES, CatalogProjection, EnabledFeatures, HttpMethod as CatalogHttpMethod,
    RouteCatalog,
};
use norito::json::{Map, Value};

/// OpenAPI operation extension consumed by the MCP policy bridge.
pub(crate) const TOOL_EFFECT_EXTENSION: &str = "x-iroha-tool-effect";

/// Package-local, release-provenance-bound mirror of `artifacts/openapi/torii.json`.
const CANONICAL_OPENAPI_JSON: &str = include_str!("../assets/openapi/torii.json");

static COMPILED_OPENAPI_SPEC: LazyLock<Value> = LazyLock::new(|| {
    let mut document: Value = norito::json::from_str(CANONICAL_OPENAPI_JSON)
        .expect("package-local Torii OpenAPI authority must be valid Norito JSON");
    let paths = document
        .as_object_mut()
        .and_then(|document| document.get_mut("paths"))
        .and_then(Value::as_object_mut)
        .expect("package-local Torii OpenAPI authority must contain a paths object");
    retain_catalog_openapi_operations(paths, crate::router::builder::compiled_route_features());
    document
});

#[cfg(not(all(
    feature = "app_api",
    feature = "telemetry",
    feature = "profiling",
    feature = "schema",
    feature = "p2p_ws",
    feature = "connect",
    feature = "zk-verify-batch",
    feature = "push"
)))]
static COMPILED_OPENAPI_JSON: LazyLock<String> = LazyLock::new(|| {
    norito::json::to_string_pretty(compiled_spec())
        .expect("compiled Torii OpenAPI authority must serialize as Norito JSON")
});

fn retain_catalog_openapi_operations(paths: &mut Map, enabled_features: EnabledFeatures<'_>) {
    const OPERATION_METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

    let enabled: BTreeSet<(String, &'static str)> = RouteCatalog::new(CATALOGED_ROUTES)
        .project(CatalogProjection::OpenApi, enabled_features)
        .into_iter()
        .filter_map(|route| {
            let method = match route.method() {
                CatalogHttpMethod::Get => "get",
                CatalogHttpMethod::Post => "post",
                CatalogHttpMethod::Put => "put",
                CatalogHttpMethod::Patch => "patch",
                CatalogHttpMethod::Delete => "delete",
                CatalogHttpMethod::Any => return None,
            };
            Some((route.path().replace("{*", "{"), method))
        })
        .collect();

    for (path, path_item) in paths.iter_mut() {
        let Some(methods) = path_item.as_object_mut() else {
            continue;
        };
        for method in OPERATION_METHODS {
            if !enabled.contains(&(path.clone(), method)) {
                methods.remove(method);
            }
        }
    }
    paths.retain(|_, path_item| {
        path_item.as_object().is_some_and(|methods| {
            OPERATION_METHODS
                .iter()
                .any(|method| methods.contains_key(*method))
        })
    });
}

/// Borrow the feature-pruned OpenAPI document cached for this binary.
#[must_use]
pub(crate) fn compiled_spec() -> &'static Value {
    LazyLock::force(&COMPILED_OPENAPI_SPEC)
}

/// Borrow the exact JSON response cached for this binary.
///
/// The complete release profile serves the checked-in authority bytes directly.
/// Reduced profiles serialize their catalog-pruned document exactly once.
#[cfg(all(
    feature = "app_api",
    feature = "telemetry",
    feature = "profiling",
    feature = "schema",
    feature = "p2p_ws",
    feature = "connect",
    feature = "zk-verify-batch",
    feature = "push"
))]
#[must_use]
pub(crate) fn compiled_spec_json() -> &'static str {
    let _ = compiled_spec();
    CANONICAL_OPENAPI_JSON
}

/// Borrow the exact JSON response cached for this binary.
#[cfg(not(all(
    feature = "app_api",
    feature = "telemetry",
    feature = "profiling",
    feature = "schema",
    feature = "p2p_ws",
    feature = "connect",
    feature = "zk-verify-batch",
    feature = "push"
)))]
#[must_use]
pub(crate) fn compiled_spec_json() -> &'static str {
    LazyLock::force(&COMPILED_OPENAPI_JSON).as_str()
}

/// Return the feature-pruned OpenAPI document for compatibility with callers
/// that need an owned Norito JSON value.
#[must_use]
pub fn generate_spec() -> Value {
    compiled_spec().clone()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use iroha_torii_shared::{
        route_catalog::ApiSurface,
        sorafs_hedging_billing_api::{
            BILLING_ACKNOWLEDGEMENT_PROOF_SCHEMA_HASH_HEX_V1,
            BILLING_ACKNOWLEDGEMENT_PROOF_SCHEMA_NAME_V1,
        },
        uri,
    };
    use sorafs_node::evidence_viewer::EVIDENCE_VIEWER_MAX_OPAQUE_TOKEN_BYTES_V1;

    use super::*;
    use crate::utils;

    const SORACLOUD_HF_DEPLOY_CONTRACT_EXTENSION: &str = "x-iroha-soracloud-hf-deploy-contract";
    const SORACLOUD_HF_DEPLOY_CONTRACT_V1: &str = "cap-bound-local-signing-v1";

    const TRANSACTION_ACCEPTANCE_BAD_REQUEST_REJECT_CODES: &[&str] = &[
        "transaction_rejected",
        "PRTRY:NTS_UNHEALTHY",
        "PRTRY:TX_UNSUPPORTED_AUTHORITY",
        "PRTRY:TX_SIGNATURE_ALGO_DENIED",
        "PRTRY:TX_SIGNATURE_INVALID",
        "PRTRY:TX_SIGNATURE_MALFORMED",
        "PRTRY:TX_SIGNATURE_MISSING",
        "PRTRY:TX_SIGNATURE_UNKNOWN_SIGNER",
        "PRTRY:TX_SIGNATURE_INSUFFICIENT",
        "ED07",
        "PRTRY:ROUTE_UNRESOLVED",
    ];
    const TRANSACTION_SUBMISSION_FORBIDDEN_REJECT_CODES: &[&str] = &[
        "PRTRY:QUEUE_GOVERNANCE_REJECTED",
        "PRTRY:QUEUE_LANE_COMPLIANCE_DENIED",
        "PRTRY:QUEUE_LANE_PRIVACY_PROOF_REJECTED",
        "PRTRY:NEXUS_FEE_ADMISSION_REJECTED",
        "PRTRY:CONFIDENTIAL_POLICY_REJECTED",
    ];
    const TRANSACTION_SUBMISSION_CONFLICT_REJECT_CODES: &[&str] =
        &["PRTRY:ALREADY_COMMITTED", "PRTRY:ALREADY_ENQUEUED"];
    const TRANSACTION_SUBMISSION_RATE_LIMIT_REJECT_CODES: &[&str] = &[
        "PRTRY:QUEUE_FULL",
        "PRTRY:QUEUE_LATENCY",
        "PRTRY:QUEUE_RATE",
    ];
    const OFFLINE_COMMAND_FORBIDDEN_REJECT_CODES: &[&str] = &[
        "offline_auth_header_unsupported",
        "PRTRY:QUEUE_GOVERNANCE_REJECTED",
        "PRTRY:QUEUE_LANE_COMPLIANCE_DENIED",
        "PRTRY:QUEUE_LANE_PRIVACY_PROOF_REJECTED",
        "PRTRY:NEXUS_FEE_ADMISSION_REJECTED",
        "PRTRY:CONFIDENTIAL_POLICY_REJECTED",
    ];
    const OFFLINE_COMMAND_CONFLICT_REJECT_CODES: &[&str] = &[
        "idempotency_key_conflict",
        "operation_id_conflict",
        "PRTRY:ALREADY_COMMITTED",
        "PRTRY:ALREADY_ENQUEUED",
    ];
    const OFFLINE_COMMAND_RATE_LIMIT_REJECT_CODES: &[&str] = &[
        "PRTRY:QUEUE_FULL",
        "PRTRY:QUEUE_LATENCY",
        "PRTRY:QUEUE_RATE",
    ];

    fn canonical_document() -> Value {
        norito::json::from_str(CANONICAL_OPENAPI_JSON)
            .expect("package-local OpenAPI authority must parse")
    }

    fn openapi_schemas() -> Map {
        component_schemas(&canonical_document()).clone()
    }

    fn sccp_schemas() -> Map {
        openapi_schemas()
            .into_iter()
            .filter(|(name, _)| name.starts_with("Sccp"))
            .collect()
    }

    fn schema_ref(name: &str) -> Value {
        norito::json!({ "$ref": (format!("#/components/schemas/{name}")) })
    }

    const COMPONENT_SCHEMA_REF_PREFIX: &str = "#/components/schemas/";

    fn component_schemas(document: &Value) -> &Map {
        document
            .get("components")
            .and_then(Value::as_object)
            .and_then(|components| components.get("schemas"))
            .and_then(Value::as_object)
            .expect("component schemas")
    }

    fn openapi_operation<'a>(document: &'a Value, path: &str, method: &str) -> &'a Map {
        document
            .get("paths")
            .and_then(Value::as_object)
            .and_then(|paths| paths.get(path))
            .and_then(Value::as_object)
            .and_then(|path_item| path_item.get(method))
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{method} {path} operation"))
    }

    fn operation_request_schema_ref<'a>(operation: &'a Map, path: &str) -> &'a str {
        operation
            .get("requestBody")
            .and_then(Value::as_object)
            .and_then(|body| body.get("content"))
            .and_then(Value::as_object)
            .and_then(|content| content.get("application/json"))
            .and_then(Value::as_object)
            .and_then(|media| media.get("schema"))
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("$ref"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("request schema for {path}"))
    }

    fn operation_response_schema_ref<'a>(operation: &'a Map, status: &str, path: &str) -> &'a str {
        operation
            .get("responses")
            .and_then(Value::as_object)
            .and_then(|responses| responses.get(status))
            .and_then(Value::as_object)
            .and_then(|response| response.get("content"))
            .and_then(Value::as_object)
            .and_then(|content| content.get("application/json"))
            .and_then(Value::as_object)
            .and_then(|media| media.get("schema"))
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("$ref"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("HTTP {status} response schema for {path}"))
    }

    fn assert_strict_object_schema(
        schemas: &Map,
        name: &str,
        required_fields: &[&str],
        optional_fields: &[&str],
    ) {
        let schema = schemas
            .get(name)
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{name} schema"));
        assert_eq!(
            schema.get("additionalProperties"),
            Some(&Value::Bool(false)),
            "{name} must reject unknown fields"
        );
        let actual_required = schema
            .get("required")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("{name} required fields"))
            .iter()
            .map(|field| field.as_str().expect("required field name"))
            .collect::<BTreeSet<_>>();
        let expected_required = required_fields.iter().copied().collect::<BTreeSet<_>>();
        assert_eq!(actual_required, expected_required, "{name} required fields");

        let actual_properties = schema
            .get("properties")
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{name} properties"))
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        let expected_properties = required_fields
            .iter()
            .chain(optional_fields)
            .copied()
            .collect::<BTreeSet<_>>();
        assert_eq!(actual_properties, expected_properties, "{name} properties");
    }

    fn catalog_openapi_route_enabled(method: CatalogHttpMethod, path: &str) -> bool {
        RouteCatalog::new(CATALOGED_ROUTES)
            .project(
                CatalogProjection::OpenApi,
                crate::router::builder::compiled_route_features(),
            )
            .into_iter()
            .any(|route| route.method() == method && route.path() == path)
    }

    fn expected_operation_effect(method: &str, path: &str) -> &'static str {
        if expected_operator_operation(method, path) {
            return "operator";
        }
        if method == "post" && path.starts_with("/v1/musubi/instructions/") {
            return "build_instruction";
        }
        if expected_read_operation(method, path) {
            return "read";
        }
        "write"
    }

    fn expected_operator_operation(method: &str, path: &str) -> bool {
        let catalog_method = match method {
            "get" => Some(CatalogHttpMethod::Get),
            "post" => Some(CatalogHttpMethod::Post),
            "put" => Some(CatalogHttpMethod::Put),
            "patch" => Some(CatalogHttpMethod::Patch),
            "delete" => Some(CatalogHttpMethod::Delete),
            _ => None,
        };
        if catalog_method.is_some_and(|method| {
            RouteCatalog::new(CATALOGED_ROUTES)
                .routes()
                .iter()
                .any(|route| {
                    route.method() == method
                        && route.path() == path
                        && route.surface() == ApiSurface::Operator
                })
        }) {
            return true;
        }
        if method == "get" {
            return false;
        }
        path.starts_with("/v1/operator/")
            || matches!(
                path,
                uri::CONFIGURATION
                    | "/v1/internal/torii/proxy"
                    | "/v1/nexus/lifecycle"
                    | "/v1/nexus/lane-lifecycle"
                    | "/v1/gov/protected-namespaces"
            )
    }

    fn expected_read_operation(method: &str, path: &str) -> bool {
        matches!(method, "get" | "head" | "options")
            || (method == "post" && path.starts_with("/v1/musubi/queries/"))
            || (method == "post"
                && matches!(
                    path,
                    uri::QUERY
                        | "/v1/accounts/query"
                        | "/v1/aliases/by-account"
                        | "/v1/aliases/setup/plan"
                        | "/v1/aliases/lease/renew/plan"
                        | "/v1/aliases/auto-renew/plan"
                        | "/v1/aliases/resolve"
                        | "/v1/aliases/resolve-index"
                        | "/v1/retail/recipients/lookup"
                        | "/v1/retail/recipients/route"
                        | "/v1/fee-sponsor-programs/by-id"
                        | "/v1/fees/quote"
                        | "/v1/assets/aliases/resolve"
                        | "/v1/assets/definitions/query"
                        | "/v1/assets/holders/query"
                        | "/v1/assets/query"
                        | "/v1/contracts/aliases/resolve"
                        | "/v1/contracts/deployment-state"
                        | "/v1/contracts/view"
                        | "/v1/contracts/view/batch"
                        | "/v1/controls/asset-transfer/query"
                        | "/v1/da/commitments"
                        | "/v1/da/commitments/prove"
                        | "/v1/da/commitments/verify"
                        | "/v1/da/pin-intents"
                        | "/v1/da/pin-intents/prove"
                        | "/v1/da/pin-intents/verify"
                        | "/v1/domains/query"
                        | "/v1/accounts/recovery/status"
                        | "/v1/multisig/proposals/query"
                        | "/v1/multisig/proposals/resolve"
                        | "/v1/multisig/spec"
                        | "/v1/nfts/query"
                        | "/v1/proofs/query"
                        | "/v1/rwas/query"
                        | "/v1/pipeline/transactions/status"
                        | "/v1/pipeline/transactions/details"
                        | "/v1/zk/merkle-path"
                        | "/v1/zk/roots"
                        | "/v1/zk/verify-batch"
                        | "/v1/zk/vote/tally"
                ))
    }

    fn operation_header_requirements(operation: &Map) -> Vec<(String, bool)> {
        operation
            .get("parameters")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|parameter| parameter.get("in").and_then(Value::as_str) == Some("header"))
            .map(|parameter| {
                (
                    parameter
                        .get("name")
                        .and_then(Value::as_str)
                        .expect("header parameter name")
                        .to_owned(),
                    parameter
                        .get("required")
                        .and_then(Value::as_bool)
                        .expect("header required flag"),
                )
            })
            .collect()
    }

    fn assert_component_schema_refs_resolve(
        value: &Value,
        schemas: &Map,
        location: &str,
        reference_count: &mut usize,
    ) {
        match value {
            Value::Array(values) => {
                for (index, value) in values.iter().enumerate() {
                    assert_component_schema_refs_resolve(
                        value,
                        schemas,
                        &format!("{location}[{index}]"),
                        reference_count,
                    );
                }
            }
            Value::Object(object) => {
                for (key, value) in object {
                    let child_location = format!("{location}.{key}");
                    if key == "$ref" {
                        *reference_count += 1;
                        let reference = value.as_str().unwrap_or_else(|| {
                            panic!("OpenAPI $ref at {child_location} must be a string")
                        });
                        let schema_name = reference
                            .strip_prefix(COMPONENT_SCHEMA_REF_PREFIX)
                            .unwrap_or_else(|| {
                                panic!(
                                    "OpenAPI $ref at {child_location} must target a local component schema: {reference}"
                                )
                            });
                        assert!(
                            !schema_name.is_empty(),
                            "OpenAPI $ref at {child_location} has no component schema name"
                        );
                        assert!(
                            !schema_name.contains('/'),
                            "OpenAPI $ref at {child_location} must not target a nested schema path: {reference}"
                        );
                        assert!(
                            schemas.contains_key(schema_name),
                            "OpenAPI $ref at {child_location} targets missing component schema {schema_name}"
                        );
                    }
                    assert_component_schema_refs_resolve(
                        value,
                        schemas,
                        &child_location,
                        reference_count,
                    );
                }
            }
            _ => {}
        }
    }

    fn component_properties<'a>(schemas: &'a Map, name: &str) -> &'a Map {
        schemas
            .get(name)
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("properties"))
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{name} properties"))
    }

    fn component_required<'a>(schemas: &'a Map, name: &str) -> Vec<&'a str> {
        schemas
            .get(name)
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("required"))
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("{name} required fields"))
            .iter()
            .map(|field| field.as_str().expect("required field name"))
            .collect()
    }

    fn property_ref<'a>(schemas: &'a Map, owner: &str, property: &str) -> &'a str {
        component_properties(schemas, owner)
            .get(property)
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("$ref"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("{owner}.{property} schema reference"))
    }

    #[test]
    fn generated_openapi_has_only_resolvable_component_schema_refs() {
        let document = generate_spec();
        let schemas = component_schemas(&document);
        let mut reference_count = 0;

        assert_component_schema_refs_resolve(&document, schemas, "$", &mut reference_count);

        assert!(
            reference_count > 0,
            "generated OpenAPI document unexpectedly contains no schema references"
        );
    }

    #[test]
    fn package_openapi_authority_is_canonical_norito_json() {
        let parsed = canonical_document();
        let rendered = norito::json::to_string_pretty(&parsed)
            .expect("serialize package-local Torii OpenAPI authority");
        assert_eq!(
            rendered.as_bytes(),
            CANONICAL_OPENAPI_JSON.as_bytes(),
            "package-local OpenAPI authority must use canonical pretty Norito JSON bytes"
        );
    }

    #[cfg(all(
        feature = "node-api",
        feature = "ws_integration_tests",
        feature = "telemetry",
        feature = "profiling",
        feature = "schema",
        feature = "p2p_ws",
        feature = "zk-verify-batch"
    ))]
    #[test]
    fn release_openapi_authorities_match_served_bytes_byte_for_byte() {
        let generated = norito::json::to_string_pretty(&generate_spec())
            .expect("serialize compiled release Torii OpenAPI");
        let latest = include_str!("../../../artifacts/openapi/torii.json");
        let current = include_str!("../../../artifacts/openapi/versions/current/torii.json");
        let package = CANONICAL_OPENAPI_JSON;
        let served = compiled_spec_json();

        assert_eq!(
            latest.as_bytes(),
            current.as_bytes(),
            "latest/current artifact drift"
        );
        assert_eq!(
            latest.as_bytes(),
            package.as_bytes(),
            "release/package authority drift"
        );
        assert_eq!(
            package.as_bytes(),
            generated.as_bytes(),
            "package/compiled document drift"
        );
        assert_eq!(
            generated.as_bytes(),
            served.as_bytes(),
            "compiled/served document drift"
        );
    }

    #[test]
    fn incoming_static_openapi_contracts_remain_bound_to_runtime_routes() {
        let document = canonical_document();
        let schemas = component_schemas(&document);

        for (name, network_property, retired_property, target) in [
            (
                "OfflineTransitionProofBundle",
                "network_id",
                "chain_id",
                "NetworkId",
            ),
            (
                "OfflineSpendableNoteDescriptor",
                "network_id",
                "chain_id",
                "NetworkId",
            ),
            ("OfflineTopUpAnchor", "network_id", "chain_id", "NetworkId"),
            (
                "OfflineTopUpFinalityHeightContext",
                "network_id",
                "chain_id",
                "Hash",
            ),
            (
                "OfflineSpendStatement",
                "network_id",
                "chain_id",
                "NetworkId",
            ),
            (
                "OfflineRedemptionIntent",
                "network_id",
                "chain_id",
                "NetworkId",
            ),
            ("SumeragiV2HeightContext", "network_id", "chain_id", "Hash"),
            (
                "BridgeFinalityAttestationBodyV1",
                "network_id",
                "chain_id",
                "Hash",
            ),
            ("BridgeCommitment", "network_id", "chain_id", "Hash"),
            (
                "NativeAmxAttestationBody",
                "network_id",
                "chain_id_hash",
                "NetworkId",
            ),
            (
                "NativeAmxReceipt",
                "network_id",
                "chain_id_hash",
                "NetworkId",
            ),
            ("HedgeIntentV1", "network_id", "chain_id", "NetworkId"),
        ] {
            let properties = schemas[name]["properties"]
                .as_object()
                .unwrap_or_else(|| panic!("{name} properties"));
            assert!(!properties.contains_key(retired_property), "{name}");
            assert_eq!(
                property_ref(schemas, name, network_property),
                format!("{COMPONENT_SCHEMA_REF_PREFIX}{target}"),
                "{name}.{network_property} reference drift"
            );
        }
        assert_eq!(
            property_ref(schemas, "OfflineUnshieldPublicInputs", "network_tag"),
            "#/components/schemas/OfflineFixed32Bytes"
        );
        assert!(
            !schemas["OfflineUnshieldPublicInputs"]["properties"]
                .as_object()
                .expect("OfflineUnshieldPublicInputs properties")
                .contains_key("chain_tag")
        );

        for name in [
            "ConnectSessionCreateRequest",
            "ConnectSessionCreateResponse",
            "GovernanceCapabilitiesV1",
            "GovernancePlainBallotRequestV1",
            "GovernanceParliamentBallotRequestV1",
            "GovernanceZkBallotEnvelopeRequestV1",
            "GovernanceZkBallotProofRequestV1",
            "PipelineTransactionDetailsResponse",
            "PinManifestPageV1",
            "PrivacyExact12CapabilityManifestV1",
        ] {
            assert!(schemas.contains_key(name), "missing static schema {name}");
        }
        assert!(!schemas.contains_key("PrivacyCapabilityRowV1"));
        assert!(!schemas.contains_key("PrivacyCapabilitySnapshotV1"));
        let protocols = schemas["PrivacyExact12CapabilityManifestV1"]["properties"]["protocols"]
            .as_object()
            .expect("Exact12 protocols schema");
        assert_eq!(protocols["minItems"].as_u64(), Some(12));
        assert_eq!(protocols["maxItems"].as_u64(), Some(12));
        assert_eq!(
            protocols["prefixItems"]
                .as_array()
                .expect("Exact12 positional schemas")
                .len(),
            12
        );
        assert_eq!(protocols["items"].as_bool(), Some(false));

        let details = openapi_operation(&document, "/v1/pipeline/transactions/details", "post");
        assert_eq!(
            operation_request_schema_ref(details, "transaction details"),
            "#/components/schemas/VersionedSignedQueryJson"
        );
        assert_eq!(
            operation_response_schema_ref(details, "200", "transaction details"),
            "#/components/schemas/PipelineTransactionDetailsResponse"
        );
        assert_eq!(
            details.get(TOOL_EFFECT_EXTENSION).and_then(Value::as_str),
            Some("read")
        );

        let connect = openapi_operation(&document, "/v1/connect/session", "post");
        assert_eq!(
            operation_request_schema_ref(connect, "Connect session"),
            "#/components/schemas/ConnectSessionCreateRequest"
        );
        assert_eq!(
            operation_response_schema_ref(connect, "200", "Connect session"),
            "#/components/schemas/ConnectSessionCreateResponse"
        );

        for (path, request_schema) in [
            (
                "/v1/gov/ballots/zk-v1",
                "GovernanceZkBallotEnvelopeRequestV1",
            ),
            (
                "/v1/gov/ballots/zk-v1/ballot-proof",
                "GovernanceZkBallotProofRequestV1",
            ),
            ("/v1/gov/ballots/plain", "GovernancePlainBallotRequestV1"),
            (
                "/v1/gov/parliament/ballots",
                "GovernanceParliamentBallotRequestV1",
            ),
        ] {
            let operation = openapi_operation(&document, path, "post");
            assert_eq!(
                operation_request_schema_ref(operation, path),
                format!("{COMPONENT_SCHEMA_REF_PREFIX}{request_schema}")
            );
            assert!(operation.contains_key("security"), "POST {path}");
            assert!(
                operation_header_requirements(operation)
                    .iter()
                    .any(|(name, _)| name == "X-Iroha-Account"),
                "POST {path} must publish account authentication"
            );
        }

        let pin = openapi_operation(&document, "/v1/sorafs/pin", "get");
        let pin_parameters = pin["parameters"]
            .as_array()
            .expect("pin list parameters")
            .iter()
            .filter_map(|parameter| parameter.get("name").and_then(Value::as_str))
            .collect::<Vec<_>>();
        assert_eq!(
            pin_parameters,
            [
                "expected_finalized_height",
                "expected_finalized_block_hash_hex",
                "limit",
                "max_bytes",
                "after_digest_hex",
                "status",
            ]
        );
        assert_eq!(
            operation_response_schema_ref(pin, "200", "pin list"),
            "#/components/schemas/PinManifestPageV1"
        );

        let axt_properties = schemas["AxtErrorDetails"]["properties"]
            .as_object()
            .expect("AXT error details properties");
        assert!(axt_properties.contains_key("active_handle_era"));
        assert!(axt_properties.contains_key("next_handle_counter"));
        assert!(!axt_properties.contains_key("next_min_handle_era"));
        assert!(!axt_properties.contains_key("next_min_sub_nonce"));
    }

    #[test]
    fn musubi_provider_bundle_attestation_and_exact_release_contract_is_static() {
        const PROVIDER_ATTESTATION_WIRE_ID: &str =
            "iroha.musubi.v1.provider_bundle_attestation.register";
        const PROVIDER_QUERY_PATH: &str = "/v1/musubi/queries/provider-bundle-attestation";
        const PROVIDER_REGISTER_PATH: &str =
            "/v1/musubi/instructions/provider-bundle-attestation-register";

        let document = canonical_document();
        let schemas = component_schemas(&document);
        for (name, required, properties) in [
            (
                "MusubiProviderBundleAttestationKeyV1",
                vec!["archive_id", "replication_order", "provider_id"],
                vec![
                    ("archive_id", "MusubiDigest32V1"),
                    ("replication_order", "MusubiDigest32V1"),
                    ("provider_id", "MusubiProviderIdV1"),
                ],
            ),
            (
                "MusubiProviderBundleAttestationRecordV1",
                vec![
                    "key",
                    "attestation_digest",
                    "attestation",
                    "registered_by",
                    "registered_at_height",
                ],
                vec![
                    ("key", "MusubiProviderBundleAttestationKeyV1"),
                    ("attestation_digest", "MusubiDigest32V1"),
                    (
                        "attestation",
                        "MusubiProviderBundleVerificationAttestationV1",
                    ),
                    ("registered_by", "MusubiAccountIdV1"),
                    ("registered_at_height", "MusubiPositiveU64V1"),
                ],
            ),
            (
                "RegisterMusubiProviderBundleAttestationV1",
                vec!["attestation", "expected_location_revision"],
                vec![
                    (
                        "attestation",
                        "MusubiProviderBundleVerificationAttestationV1",
                    ),
                    ("expected_location_revision", "MusubiPositiveU64V1"),
                ],
            ),
            (
                "MusubiExactReleaseSnapshotV1",
                vec![
                    "network_id",
                    "snapshot",
                    "home_release",
                    "universal_release",
                ],
                vec![
                    ("network_id", "NetworkId"),
                    ("snapshot", "MusubiRegistrySnapshotV1"),
                    ("home_release", "MusubiReleaseRecordV1"),
                    ("universal_release", "MusubiResolverReleaseRowV1"),
                ],
            ),
        ] {
            let schema = schemas
                .get(name)
                .and_then(Value::as_object)
                .unwrap_or_else(|| panic!("missing {name} schema"));
            assert_eq!(
                schema.get("additionalProperties").and_then(Value::as_bool),
                Some(false),
                "{name} must remain closed"
            );
            assert_eq!(component_required(schemas, name), required);
            for (property, target) in properties {
                assert_eq!(
                    property_ref(schemas, name, property),
                    format!("{COMPONENT_SCHEMA_REF_PREFIX}{target}"),
                    "{name}.{property} reference drift"
                );
            }
        }

        for (path, request_type, response_type, effect) in [
            (
                PROVIDER_REGISTER_PATH,
                "RegisterMusubiProviderBundleAttestationV1",
                "MusubiInstructionEnvelopeV1",
                "build_instruction",
            ),
            (
                PROVIDER_QUERY_PATH,
                "MusubiProviderBundleAttestationKeyV1",
                "MusubiProviderBundleAttestationRecordV1",
                "read",
            ),
            (
                "/v1/musubi/queries/exact-release",
                "MusubiExactReleaseQueryV1",
                "MusubiExactReleaseSnapshotV1",
                "read",
            ),
        ] {
            let path_item = document
                .get("paths")
                .and_then(Value::as_object)
                .and_then(|paths| paths.get(path))
                .and_then(Value::as_object)
                .unwrap_or_else(|| panic!("missing static Musubi path {path}"));
            assert_eq!(
                path_item.keys().map(String::as_str).collect::<Vec<_>>(),
                vec!["post"],
                "{path} must expose only POST"
            );
            let operation = openapi_operation(&document, path, "post");
            assert_eq!(
                operation
                    .get("x-iroha-norito-request-type")
                    .and_then(Value::as_str),
                Some(request_type)
            );
            assert_eq!(
                operation
                    .get("x-iroha-norito-response-type")
                    .and_then(Value::as_str),
                Some(response_type)
            );
            assert_eq!(
                operation.get(TOOL_EFFECT_EXTENSION).and_then(Value::as_str),
                Some(effect)
            );
            assert_eq!(
                operation
                    .get("requestBody")
                    .and_then(|body| body.get("content"))
                    .and_then(|content| content.get("application/json"))
                    .and_then(|media| media.get("schema"))
                    .and_then(|schema| schema.get("$ref"))
                    .and_then(Value::as_str),
                Some(format!("{COMPONENT_SCHEMA_REF_PREFIX}{request_type}").as_str())
            );
            assert_eq!(
                operation
                    .get("responses")
                    .and_then(|responses| responses.get("200"))
                    .and_then(|response| response.get("content"))
                    .and_then(|content| content.get("application/json"))
                    .and_then(|media| media.get("schema"))
                    .and_then(|schema| schema.get("$ref"))
                    .and_then(Value::as_str),
                Some(format!("{COMPONENT_SCHEMA_REF_PREFIX}{response_type}").as_str())
            );
        }

        let wire_ids = component_properties(schemas, "MusubiInstructionEnvelopeV1")
            .get("wire_id")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("enum"))
            .and_then(Value::as_array)
            .expect("Musubi instruction wire-id enum")
            .iter()
            .map(|wire_id| wire_id.as_str().expect("Musubi wire id"))
            .collect::<Vec<_>>();
        let provider_index = wire_ids
            .iter()
            .position(|wire_id| *wire_id == PROVIDER_ATTESTATION_WIRE_ID)
            .expect("provider bundle-attestation wire id");
        assert_eq!(
            wire_ids
                .iter()
                .filter(|wire_id| **wire_id == PROVIDER_ATTESTATION_WIRE_ID)
                .count(),
            1
        );
        assert_eq!(
            wire_ids.get(provider_index.wrapping_sub(1)),
            Some(&"iroha.musubi.v1.archive.register")
        );
        assert_eq!(
            wire_ids.get(provider_index + 1),
            Some(&"iroha.musubi.v1.archive_location.add")
        );

        let preview_variants = schemas
            .get("MusubiInstructionPreviewV1")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("oneOf"))
            .and_then(Value::as_array)
            .expect("Musubi instruction preview variants");
        let provider_variants = preview_variants
            .iter()
            .filter(|variant| {
                variant
                    .get("properties")
                    .and_then(|properties| properties.get("wire_id"))
                    .and_then(|wire_id| wire_id.get("const"))
                    .and_then(Value::as_str)
                    == Some(PROVIDER_ATTESTATION_WIRE_ID)
            })
            .collect::<Vec<_>>();
        assert_eq!(provider_variants.len(), 1);
        assert_eq!(
            provider_variants[0]
                .get("properties")
                .and_then(|properties| properties.get("payload"))
                .and_then(|payload| payload.get("$ref"))
                .and_then(Value::as_str),
            Some("#/components/schemas/RegisterMusubiProviderBundleAttestationV1")
        );
    }

    #[test]
    fn static_authority_is_the_complete_catalog_projection_with_exact_effects() {
        fn method_name(method: CatalogHttpMethod) -> &'static str {
            match method {
                CatalogHttpMethod::Get => "get",
                CatalogHttpMethod::Post => "post",
                CatalogHttpMethod::Put => "put",
                CatalogHttpMethod::Patch => "patch",
                CatalogHttpMethod::Delete => "delete",
                CatalogHttpMethod::Any => {
                    panic!("ANY protocol gateways cannot enter the OpenAPI projection")
                }
            }
        }

        let document = canonical_document();
        let paths = document
            .get("paths")
            .and_then(Value::as_object)
            .expect("static OpenAPI authority paths");
        let expected: BTreeSet<_> = RouteCatalog::new(CATALOGED_ROUTES)
            .routes()
            .iter()
            .filter(|route| route.projections().openapi())
            .map(|route| {
                (
                    route.path().replace("{*", "{"),
                    method_name(route.method()).to_owned(),
                )
            })
            .collect();
        let actual: BTreeSet<_> = paths
            .iter()
            .flat_map(|(path, item)| {
                let methods = item.as_object().expect("static OpenAPI path item");
                ["get", "post", "put", "patch", "delete"]
                    .into_iter()
                    .filter_map(move |method| {
                        methods
                            .contains_key(method)
                            .then(|| (path.clone(), method.to_owned()))
                    })
            })
            .collect();
        assert_eq!(
            actual, expected,
            "static OpenAPI authority must be the feature-independent catalog superset"
        );

        for (path, method) in actual {
            let operation = paths
                .get(&path)
                .and_then(Value::as_object)
                .and_then(|path_item| path_item.get(&method))
                .and_then(Value::as_object)
                .unwrap_or_else(|| panic!("missing static operation {method} {path}"));
            assert_eq!(
                operation.get(TOOL_EFFECT_EXTENSION).and_then(Value::as_str),
                Some(expected_operation_effect(&method, &path)),
                "static tool effect drift for {method} {path}"
            );
        }
    }

    #[test]
    fn sccp_schema_serialization_excludes_retired_and_secret_fields() {
        assert_eq!(
            iroha_data_model::bridge::SCCP_V1_JSON_SAFE_INTEGER_MAX,
            9_007_199_254_740_991
        );
        let schemas = sccp_schemas();
        let material_properties = schemas
            .get("SccpSoraOutboundMaterialV1")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("properties"))
            .and_then(Value::as_object)
            .expect("SCCP outbound material properties");
        for forbidden in ["private_key", "secret", "signer", "seed", "mnemonic"] {
            assert!(
                !material_properties.contains_key(forbidden),
                "outbound material must not advertise `{forbidden}`"
            );
        }

        let serialized =
            norito::json::to_string(&Value::Object(schemas)).expect("serialize SCCP schemas");
        for forbidden in [
            "manifest_hash_hex",
            "client_signature_b64",
            "public_key_hex",
            "private_key",
            "allow_unready",
            "sora_nexus",
        ] {
            assert!(
                !serialized.contains(forbidden),
                "retired or secret SCCP field `{forbidden}` reappeared"
            );
        }
    }

    #[test]
    fn production_constants_embedded_in_openapi_remain_frozen() {
        fn at<'a>(mut value: &'a Value, path: &[&str]) -> &'a Value {
            for component in path {
                value = value
                    .get(*component)
                    .unwrap_or_else(|| panic!("missing OpenAPI authority path {path:?}"));
            }
            value
        }

        fn u64_at(value: &Value, path: &[&str]) -> u64 {
            at(value, path)
                .as_u64()
                .unwrap_or_else(|| panic!("OpenAPI authority path {path:?} is not a u64"))
        }

        let document = canonical_document();
        let schema_length = |name: &str| {
            u64_at(
                &document,
                &["components", "schemas", name, "x-iroha-exact-byte-length"],
            )
        };
        assert_eq!(
            (
                schema_length("BootleLanternIssuanceAuthorizeRequestV1"),
                schema_length("BootleLanternIssuanceAuthorizationWireV1"),
                schema_length("BootleLanternIssuanceIssueRequestV1"),
                schema_length("BootleLanternIssuanceResponseWireV1"),
            ),
            (0, 320, 71_896, 3_176)
        );
        assert_eq!(
            u64_at(
                &document,
                &[
                    "paths",
                    "/v1/ledger/block/{height}",
                    "get",
                    "responses",
                    "200",
                    "content",
                    "application/x-norito",
                    "schema",
                    "x-iroha-max-bytes",
                ],
            ),
            u64::try_from(
                iroha_data_model::block::proofs::AUTHENTICATED_BLOCK_PROOFS_MAX_BLOCK_WIRE_BYTES_V1,
            )
            .expect("authenticated block proof byte limit fits u64")
        );
        assert_eq!(
            (
                u64_at(
                    &document,
                    &[
                        "components",
                        "schemas",
                        "OfflineRecursiveOperationVector",
                        "properties",
                        "limbs",
                        "maxItems",
                    ],
                ),
                u64_at(
                    &document,
                    &[
                        "components",
                        "schemas",
                        "OfflineRecursiveStateBoundary",
                        "properties",
                        "state_limbs",
                        "maxItems",
                    ],
                ),
                u64_at(
                    &document,
                    &[
                        "components",
                        "schemas",
                        "OfflineRecursiveStateBoundary",
                        "properties",
                        "layout_version",
                        "minimum",
                    ],
                ),
            ),
            (
                u64::try_from(
                    iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_OPERATION_LIMBS_V4,
                )
                .expect("operation limb bound"),
                u64::try_from(
                    iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_STATE_VECTOR_LIMBS_V5,
                )
                .expect("state limb bound"),
                u64::from(
                    iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_STATE_BOUNDARY_VERSION_V5,
                ),
            )
        );
        assert_eq!(
            (
                u64_at(
                    &document,
                    &[
                        "components",
                        "schemas",
                        "ErrorEnvelope",
                        "properties",
                        "message",
                        "maxLength",
                    ],
                ),
                u64_at(
                    &document,
                    &[
                        "components",
                        "schemas",
                        "ErrorDetails",
                        "properties",
                        "hint",
                        "maxLength",
                    ],
                ),
                u64_at(
                    &document,
                    &[
                        "components",
                        "schemas",
                        "ErrorDetails",
                        "properties",
                        "reject_code",
                        "maxLength",
                    ],
                ),
            ),
            (
                u64::try_from(utils::MAX_ERROR_MESSAGE_CHARACTERS).expect("message bound"),
                u64::try_from(utils::MAX_ERROR_DETAIL_CHARACTERS).expect("detail bound"),
                u64::try_from(utils::MAX_REJECT_CODE_BYTES).expect("reject-code bound"),
            )
        );
        let multisig_limit = at(
            &document,
            &[
                "components",
                "schemas",
                "MultisigProposalsQueryRequest",
                "properties",
                "limit",
                "oneOf",
            ],
        )
        .as_array()
        .and_then(|variants| variants.first())
        .and_then(|variant| variant.get("maximum"))
        .and_then(Value::as_u64)
        .expect("multisig proposal query maximum");
        assert_eq!(
            multisig_limit,
            crate::routing::MULTISIG_PROPOSALS_MAX_PAGE_LIMIT
        );
    }

    // Textual inclusion preserves the original OpenAPI test-module paths.
    include!("openapi/tests/sorafs_contracts.rs");

    #[test]
    fn openapi_operations_equal_the_enabled_catalog_projection() {
        use iroha_torii_shared::route_catalog::{
            CATALOGED_ROUTES, CatalogProjection, HttpMethod, RouteCatalog,
        };

        fn openapi_path(path: &str) -> String {
            // Axum marks a wildcard parameter with `*`; OpenAPI path templates
            // use the same parameter name without the router-specific marker.
            path.replace("{*", "{")
        }

        fn method_name(method: HttpMethod) -> &'static str {
            match method {
                HttpMethod::Get => "get",
                HttpMethod::Post => "post",
                HttpMethod::Put => "put",
                HttpMethod::Patch => "patch",
                HttpMethod::Delete => "delete",
                HttpMethod::Any => {
                    panic!("ANY protocol gateways cannot enter the OpenAPI projection")
                }
            }
        }

        let expected: BTreeSet<_> = RouteCatalog::new(CATALOGED_ROUTES)
            .project(
                CatalogProjection::OpenApi,
                crate::router::builder::compiled_route_features(),
            )
            .into_iter()
            .map(|route| {
                (
                    openapi_path(route.path()),
                    method_name(route.method()).to_owned(),
                )
            })
            .collect();

        #[cfg(all(
            feature = "app_api",
            feature = "telemetry",
            feature = "profiling",
            feature = "schema",
            feature = "p2p_ws",
            feature = "connect",
            feature = "zk-verify-batch",
            feature = "push"
        ))]
        assert_eq!(
            expected.len(),
            442,
            "the supported full Torii documentation profile must remain exactly 442 cataloged operations"
        );

        let spec = generate_spec();
        let paths = spec
            .get("paths")
            .and_then(Value::as_object)
            .expect("OpenAPI paths");
        let operation_methods = ["get", "post", "delete", "put", "patch"];
        let actual: BTreeSet<_> = paths
            .iter()
            .flat_map(|(path, item)| {
                let item = item.as_object().expect("OpenAPI path item");
                operation_methods.into_iter().filter_map(move |method| {
                    item.contains_key(method)
                        .then(|| (path.clone(), method.to_owned()))
                })
            })
            .collect();

        let missing: Vec<_> = expected.difference(&actual).cloned().collect();
        let undocumented_catalog_extras: Vec<_> = actual.difference(&expected).cloned().collect();
        assert!(
            missing.is_empty() && undocumented_catalog_extras.is_empty(),
            "OpenAPI/catalog projection mismatch; missing from OpenAPI: {missing:#?}; absent from enabled catalog projection: {undocumented_catalog_extras:#?}"
        );
    }

    #[test]
    fn ledger_executed_block_wire_cached_loading_is_safe_from_256_kib_callers() {
        const SMALL_CALLER_STACK_BYTES: usize = 256 * 1024;

        let caller = std::thread::Builder::new()
            .name("openapi-small-stack-regression".to_owned())
            .stack_size(SMALL_CALLER_STACK_BYTES)
            .spawn(|| {
                let compiled = generate_spec();
                let rendered = compiled_spec_json();
                let reparsed: Value =
                    norito::json::from_str(rendered).expect("cached OpenAPI JSON must parse");

                assert_eq!(reparsed, compiled);
                for (variant, document) in [("owned", &compiled), ("borrowed", compiled_spec())] {
                    let operation = openapi_operation(document, "/v1/ledger/block/{height}", "get");
                    assert_eq!(
                        operation.get("operationId").and_then(Value::as_str),
                        Some("ledgerExecutedBlockWire"),
                        "missing canonical executed-block operation in {variant} OpenAPI",
                    );
                }

                #[cfg(feature = "app_api")]
                {
                    for (variant, document) in [("owned", &compiled), ("borrowed", compiled_spec())]
                    {
                        let paths = document
                            .get("paths")
                            .and_then(Value::as_object)
                            .unwrap_or_else(|| panic!("{variant} OpenAPI paths"));
                        assert!(
                            paths.contains_key("/v1/offline/readiness"),
                            "universal offline capability route missing from {variant} OpenAPI",
                        );
                    }
                }
            })
            .expect("spawn adversarial small-stack OpenAPI caller");
        if let Err(payload) = caller.join() {
            std::panic::resume_unwind(payload);
        }
    }

    #[test]
    fn generated_spec_includes_documented_paths() {
        let doc = generate_spec();
        if std::env::var("PRINT_TORII_SPEC").is_ok() {
            if let Ok(json) = norito::json::to_string_pretty(&doc) {
                println!("{json}");
            }
        }
        let paths = doc
            .get("paths")
            .and_then(Value::as_object)
            .expect("paths section");
        assert!(!paths.contains_key("/v1/aliases/voprf/evaluate"));
        let schemas = doc
            .get("components")
            .and_then(Value::as_object)
            .and_then(|components| components.get("schemas"))
            .and_then(Value::as_object)
            .expect("schemas section");
        for retired_schema in ["AliasVoprfEvaluateRequest", "AliasVoprfEvaluateResponse"] {
            assert!(
                !schemas.contains_key(retired_schema),
                "retired alias VOPRF schema {retired_schema} reappeared"
            );
        }
        assert!(paths.contains_key("/v1/aliases/resolve"));
        assert!(paths.contains_key("/v1/aliases/resolve-index"));
        assert!(paths.contains_key("/v1/aliases/by-account"));
        assert!(paths.contains_key("/v1/aliases/setup/plan"));
        assert!(paths.contains_key("/v1/aliases/lease/renew/plan"));
        assert!(paths.contains_key("/v1/aliases/auto-renew/plan"));
        assert!(paths.contains_key("/v1/retail/recipients/lookup"));
        assert!(paths.contains_key("/v1/retail/recipients/route"));
        assert!(paths.contains_key("/v1/fee-sponsor-programs/by-id"));
        assert!(paths.contains_key("/v1/fees/quote"));
        assert!(!paths.contains_key("/v1/fee-sponsor-policies/by-id"));
        assert!(paths.contains_key("/v1/assets/aliases/resolve"));
        assert!(paths.contains_key("/v1/contracts/aliases"));
        assert!(paths.contains_key("/v1/contracts/aliases/resolve"));
        assert!(paths.contains_key("/v1/time/now"));
        assert!(paths.contains_key("/v1/time/status"));
        assert!(paths.contains_key("/v1/ledger/headers"));
        assert!(paths.contains_key("/v1/ledger/state/{height}"));
        assert!(paths.contains_key("/v1/ledger/state-proof/{height}"));
        assert!(paths.contains_key("/v1/ledger/block/{height}"));
        assert!(paths.contains_key("/v1/ledger/block/{height}/proof/{entry_hash}"));
        assert!(paths.contains_key("/v1/da/commitments"));
        assert!(paths.contains_key("/v1/da/commitments/prove"));
        assert!(paths.contains_key("/v1/da/commitments/verify"));
        for path in [
            "/v1/sumeragi/commit-certificates",
            "/v1/sumeragi/validator-sets",
            "/v1/sumeragi/validator-sets/{height}",
            "/v1/telemetry/live",
        ] {
            assert_eq!(
                paths.contains_key(path),
                catalog_openapi_route_enabled(CatalogHttpMethod::Get, path),
                "{path} presence must follow the enabled catalog OpenAPI projection"
            );
        }
        assert!(paths.contains_key("/v1/bridge/finality/{height}"));
        assert!(paths.contains_key("/v1/bridge/finality/attestation/{height}"));
        assert!(paths.contains_key("/v1/bridge/finality/bundle/{height}"));
        assert!(paths.contains_key("/v1/sccp/proofs/message/{message_id}"));
        assert!(paths.contains_key("/v1/sccp/capabilities"));
        assert!(paths.contains_key("/v1/sccp/registry"));
        assert!(paths.contains_key("/v1/sccp/proof-requests/{message_id}"));
        assert!(paths.contains_key("/v1/sccp/messages/recent"));
        assert!(paths.contains_key(
            "/v1/sccp/routes/{source_profile}/{route_id}/{asset_key}/{revision}/sora-outbound-material"
        ));
        assert!(paths.contains_key("/v1/bridge/proofs/submit"));
        assert!(paths.contains_key("/v1/bridge/messages"));
        assert!(!paths.contains_key("/v1/sccp/manifests"));
        assert!(!paths.contains_key("/v1/sccp/artifacts/message/{message_id}"));
        assert!(!paths.contains_key("/v1/sccp/jobs/message/{message_id}"));
        assert!(!paths.contains_key("/v1/sccp/proofs/burn/{message_id}"));
        for retired in [
            "/v1/sumeragi/rbc",
            "/v1/sumeragi/rbc/delivered/{height}/{view}",
            "/v1/sumeragi/rbc/sessions",
            "/v1/sumeragi/rbc/sample",
            "/v1/sumeragi/collectors",
        ] {
            assert!(
                !paths.contains_key(retired),
                "retired path {retired} leaked"
            );
        }
        assert!(paths.contains_key("/v1/contracts/view/batch"));
        assert!(paths.contains_key("/v1/contracts/rollups/swaps/fills"));
        assert!(paths.contains_key("/v1/contracts/rollups/swaps/candles"));
        assert!(paths.contains_key("/v1/contracts/rollups/uranai/markets/history"));
        assert!(paths.contains_key("/v1/contracts/rollups/trader/activity"));
        assert!(paths.contains_key("/v1/contracts/rollups/trader/account"));
        assert!(paths.contains_key("/health"));
        assert!(paths.contains_key("/v1/operator/auth/login/verify"));
        assert!(paths.contains_key("/v1/kaigi/relays"));
        assert!(paths.contains_key("/v1/kaigi/relays/{relay_id}"));
        assert!(paths.contains_key("/v1/kaigi/relays/health"));
        assert!(paths.contains_key("/v1/kaigi/relays/events"));
        assert!(paths.contains_key("/v1/nexus/public-lanes/{lane_id}/validators"));
        assert!(paths.contains_key("/v1/nexus/public-lanes/{lane_id}/stake"));
        assert!(paths.contains_key("/v1/repo/agreements"));
        assert!(paths.contains_key("/v1/repo/agreements/query"));
        assert!(paths.contains_key("/v1/pipeline/preflight"));
        assert!(paths.contains_key(uri::TRANSACTION));
        assert!(paths.contains_key(uri::TRANSACTION_ENTRYPOINT));
        assert!(paths.contains_key(uri::TRANSACTIONS_BATCH));
        assert!(paths.contains_key(uri::QUERY));
        assert!(paths.contains_key(uri::SUBSCRIPTION));
        #[cfg(feature = "schema")]
        assert!(paths.contains_key(uri::SCHEMA));
        #[cfg(not(feature = "schema"))]
        assert!(!paths.contains_key(uri::SCHEMA));
        #[cfg(feature = "profiling")]
        assert!(paths.contains_key(uri::PROFILE));
        #[cfg(not(feature = "profiling"))]
        assert!(!paths.contains_key(uri::PROFILE));
        assert!(!paths.contains_key("/transaction"));
        assert!(!paths.contains_key("/transaction/entrypoint"));
        assert!(!paths.contains_key("/transactions/batch"));
        assert!(!paths.contains_key("/query"));
        assert!(!paths.contains_key("/events"));
        let da_ingest_responses = paths
            .get("/v1/da/ingest")
            .and_then(Value::as_object)
            .and_then(|path| path.get("post"))
            .and_then(Value::as_object)
            .and_then(|post| post.get("responses"))
            .and_then(Value::as_object)
            .expect("DA ingest response map");
        assert!(da_ingest_responses.contains_key("202"));
        assert!(!da_ingest_responses.contains_key("200"));
        #[cfg(feature = "connect")]
        assert!(paths.contains_key("/v1/connect/session"));
        #[cfg(not(feature = "connect"))]
        assert!(!paths.contains_key("/v1/connect/session"));
        assert!(paths.contains_key("/v1/vpn/profile"));
        assert!(paths.contains_key("/v1/vpn/quotes"));
        let vpn_quotes_post_description = paths
            .get("/v1/vpn/quotes")
            .and_then(Value::as_object)
            .and_then(|path| path.get("post"))
            .and_then(Value::as_object)
            .and_then(|post| post.get("description"))
            .and_then(Value::as_str)
            .expect("vpn quote create description");
        assert!(vpn_quotes_post_description.contains("metering_public_key_hex"));
        assert!(vpn_quotes_post_description.contains("OpenVpnLeaseEscrow"));
        assert!(paths.contains_key("/v1/vpn/sessions"));
        assert!(paths.contains_key("/v1/vpn/sessions/{session_id}"));
        assert!(paths.contains_key("/v1/vpn/receipts"));
        let vpn_receipts_post_description = paths
            .get("/v1/vpn/receipts")
            .and_then(Value::as_object)
            .and_then(|path| path.get("post"))
            .and_then(Value::as_object)
            .and_then(|post| post.get("description"))
            .and_then(Value::as_str)
            .expect("vpn receipt submit description");
        assert!(vpn_receipts_post_description.contains("settle_lease_instruction"));
        assert!(vpn_receipts_post_description.contains("SettleVpnLease"));
        assert!(paths.contains_key("/v1/mcp"));
        assert!(paths.contains_key("/v1/zk/attachments"));
        let verifying_key_get_description = paths
            .get("/v1/zk/vk/{backend}/{name}")
            .and_then(Value::as_object)
            .and_then(|path| path.get("get"))
            .and_then(Value::as_object)
            .and_then(|get| get.get("description"))
            .and_then(Value::as_str)
            .expect("verifying-key detail description");
        assert!(verifying_key_get_description.contains("record_norito_base64"));
        assert!(verifying_key_get_description.contains("namespace"));
        assert!(verifying_key_get_description.contains("owner_manifest_id"));
        assert!(paths.contains_key("/v1/multisig/propose"));
        assert!(paths.contains_key("/v1/multisig/approve"));
        assert!(paths.contains_key("/v1/contracts/call/multisig/propose"));
        assert!(paths.contains_key("/v1/contracts/call/multisig/approve"));
        assert!(paths.contains_key("/v1/multisig/cancel"));
        assert!(paths.contains_key("/v1/multisig/spec"));
        assert!(paths.contains_key("/v1/multisig/proposals/query"));
        assert!(paths.contains_key("/v1/multisig/proposals/resolve"));
        assert!(!paths.contains_key("/v1/multisig/proposals/lookup"));
        assert!(!paths.contains_key("/v1/multisig/approvals/query"));
        assert!(!paths.contains_key("/v1/multisig/approvals/lookup"));
        assert!(!paths.contains_key("/v1/multisig/approvals/query-for-authority"));
        assert!(!paths.contains_key("/v1/multisig/approvals/lookup-for-authority"));
        assert!(!paths.contains_key("/v1/multisig/proposals/list"));
        assert!(!paths.contains_key("/v1/multisig/proposals/get"));
        assert!(!paths.contains_key("/v1/multisig/proposals/search"));
        assert!(paths.contains_key("/v1/controls/asset-transfer/query"));
        assert!(paths.contains_key("/v1/ministry/agenda/proposals/draft"));
        assert!(paths.contains_key("/v1/ministry/agenda/proposals/{proposal_id}"));
        assert!(paths.contains_key("/v1/gov/proposals/deploy-contract"));
        assert!(paths.contains_key(iroha_torii_shared::uri::GOV_PROPOSE_SCCP_ROUTE_GOVERNANCE));
        assert!(paths.contains_key(iroha_torii_shared::uri::GOV_CAPABILITIES));
        assert!(paths.contains_key(iroha_torii_shared::uri::GOV_CITIZEN_DRAFT));
        assert!(paths.contains_key("/v1/gov/citizens"));
        assert!(paths.contains_key("/v1/gov/stream"));
        assert!(!paths.contains_key("/v1/gov/council/audit"));
        assert!(!paths.contains_key("/v1/gov/council/persist"));
        assert!(!paths.contains_key("/v1/gov/council/replace"));
        assert!(!paths.contains_key("/v1/gov/council/derive-vrf"));
        assert!(paths.contains_key("/v1/node/query/projection/checkpoint"));
        assert!(paths.contains_key("/v1/node/query/projection/checkpoint/plan"));
        assert!(paths.contains_key("/v1/node/query/projection/checkpoint/publish"));
        assert!(paths.contains_key("/v1/node/query/projection/catalog/{resource}"));
        assert!(paths.contains_key("/v1/node/query/projection/shards/{resource}/{partition_id}"));
        assert!(paths.contains_key("/v1/runtime/abi/active"));
        assert!(paths.contains_key("/v1/accounts"));
        assert!(paths.contains_key("/v1/transactions/history"));
        assert!(paths.contains_key("/v1/transactions/query"));
        assert!(paths.contains_key("/v1/transactions/visible/query"));
        assert!(paths.contains_key("/v1/contracts/activity"));
        assert!(paths.contains_key("/v1/contracts/events"));
        assert!(paths.contains_key("/v1/contracts/events/sse"));
        assert!(paths.contains_key("/v1/offline/readiness"));
        assert!(paths.contains_key("/v1/offline/receiver-lineage"));
        assert!(paths.contains_key("/v1/ram-lfe/program-policies"));
        assert!(paths.contains_key("/v1/ram-lfe/programs/{program_id}/execute"));
        assert!(paths.contains_key("/v1/ram-lfe/receipts/verify"));
        assert!(paths.contains_key("/v1/assets/definitions"));
        assert!(paths.contains_key("/v1/explorer/accounts"));
        assert!(paths.contains_key("/v1/sorafs/providers"));
        assert!(paths.contains_key("/v1/sorafs/reputation/latest"));
        let reputation_latest = paths
            .get("/v1/sorafs/reputation/latest")
            .and_then(Value::as_object)
            .expect("reputation latest OpenAPI operation");
        assert!(reputation_latest.contains_key("get"));
        assert!(!reputation_latest.contains_key("post"));
        assert!(paths.contains_key("/v1/sorafs/reputation/providers/{provider_id}"));
        assert!(paths.contains_key("/v1/sorafs/reputation/snapshots/{snapshot_id_hex}"));
        assert!(paths.contains_key("/v1/sorafs/reputation/weights"));
        assert!(paths.contains_key("/v1/sorafs/reputation/events"));
        assert!(paths.contains_key("/v1/sorafs/reputation/events/stream"));
        assert!(paths.contains_key("/v1/sorafs/reputation/events/ws"));
        assert!(!paths.contains_key("/v1/sorafs/denylist/catalog"));
        assert!(!paths.contains_key("/v1/sorafs/denylist/packs/{pack_id}"));
        assert!(!paths.contains_key("/ws/reputation"));
        for repair_command_path in [
            "/v1/sorafs/audit/repair/report",
            "/v1/sorafs/audit/repair/slash",
            "/v1/sorafs/audit/repair/claim",
            "/v1/sorafs/audit/repair/heartbeat",
            "/v1/sorafs/audit/repair/complete",
            "/v1/sorafs/audit/repair/fail",
            "/v1/sorafs/audit/repair/appeal",
        ] {
            assert!(paths.contains_key(repair_command_path));
        }
        assert!(paths.contains_key("/v1/sorafs/audit/repair/status"));
        assert!(paths.contains_key("/v1/sorafs/audit/repair/tasks"));
        assert!(paths.contains_key("/v1/sorafs/audit/repair/tasks/{ticket_id}"));
        assert!(paths.contains_key("/v1/sorafs/audit/repair/events"));
        assert!(!paths.contains_key("/v1/sorafs/audit/repair/status/{manifest_hex}"));
        assert!(!paths.contains_key("/v1/sorafs/audit/repair/events/stream"));
        assert!(!paths.contains_key("/v1/sorafs/audit/repair/events/ws"));
        for unsupported_path in [
            "/v1/sorafs/capacity/por-challenge",
            "/v1/sorafs/capacity/por",
            "/v1/sorafs/por/trigger",
            "/v1/sorafs/storage/por-challenge",
            "/v1/sorafs/storage/por-proof",
            "/v1/sorafs/storage/por-verdict",
        ] {
            assert!(
                !paths.contains_key(unsupported_path),
                "unsupported path leaked into OpenAPI: {unsupported_path}"
            );
        }
        for live_path in [
            "/v1/sorafs/capacity/por-proof",
            "/v1/sorafs/capacity/por-verdict",
            "/v1/sorafs/por/status",
            "/v1/sorafs/por/export",
            "/v1/sorafs/por/report/{iso_week}",
            "/v1/sorafs/por/ingestion/{manifest_digest_hex}",
        ] {
            assert!(
                paths.contains_key(live_path),
                "live PoR route missing from OpenAPI: {live_path}"
            );
        }
        assert!(paths.contains_key("/v1/sorafs/appeals/pricing/config"));
        assert!(paths.contains_key("/v1/sorafs/appeals/pricing/status"));
        let appeal_pricing_status_description = paths
            .get("/v1/sorafs/appeals/pricing/status")
            .and_then(Value::as_object)
            .and_then(|path| path.get("get"))
            .and_then(Value::as_object)
            .and_then(|get| get.get("description"))
            .and_then(Value::as_str)
            .expect("appeal pricing status description");
        assert!(appeal_pricing_status_description.contains("native deposit lifecycle"));
        assert!(
            appeal_pricing_status_description
                .contains("durable finalized-ledger transaction forwarder")
        );
        assert!(appeal_pricing_status_description.contains("runtime-only signer providers"));
        assert!(
            appeal_pricing_status_description.contains(
                "hosted dashboard, and four-peer rollout evidence remain promotion gates"
            )
        );
        let stale_pending_runtime_phrase =
            ["still pending runtime escrow", " and ledger integration"].concat();
        assert!(!appeal_pricing_status_description.contains(&stale_pending_runtime_phrase));
        assert!(paths.contains_key("/v1/sorafs/appeals/pricing/quote"));
        assert!(paths.contains_key("/v1/sorafs/appeals/finance/settle"));
        assert!(paths.contains_key("/v1/sorafs/appeals/finance/disburse"));
        assert!(paths.contains_key("/v1/sorafs/appeals/finance/deposits"));
        assert!(paths.contains_key("/v1/sorafs/appeals/finance/deposits/confirm"));
        assert!(paths.contains_key("/v1/sorafs/appeals/finance/deposits/settle"));
        assert!(paths.contains_key("/v1/sorafs/appeals/finance/deposits/submit-settlement"));
        assert!(paths.contains_key("/v1/sorafs/appeals/finance/deposits/reconcile"));
        assert!(paths.contains_key("/v1/sorafs/appeals/finance/deposits/{escrow_id_hex}"));
        assert!(paths.contains_key("/v1/sorafs/appeals/finance/settlement-receipts"));
        assert!(paths.contains_key("/v1/sorafs/appeals/finance/reports"));
        assert!(paths.contains_key("/v1/sorafs/appeals/finance/weekly-rollups"));
        for publication_path in [
            "/v1/sorafs/appeals/finance/reports",
            "/v1/sorafs/appeals/finance/weekly-rollups",
        ] {
            let operation = paths
                .get(publication_path)
                .and_then(Value::as_object)
                .expect("appeal-finance publication readback path item");
            assert!(operation.contains_key("get"), "{publication_path}");
            let post = operation
                .get("post")
                .and_then(Value::as_object)
                .expect("authenticated appeal-finance publication operation");
            assert!(
                post.get("security")
                    .and_then(Value::as_array)
                    .is_some_and(|requirements| !requirements.is_empty()),
                "appeal-finance publication must require canonical authentication: {publication_path}"
            );
            let responses = post
                .get("responses")
                .and_then(Value::as_object)
                .expect("appeal-finance publication responses");
            assert!(responses.contains_key("202"), "{publication_path}");
            assert!(!responses.contains_key("200"), "{publication_path}");
        }
        assert!(paths.contains_key("/v1/sorafs/transparency/cycles"));
        assert!(paths.contains_key("/v1/sorafs/transparency/cycles/{cycle_id_hex}"));
        assert!(
            paths.contains_key(
                "/v1/sorafs/transparency/cycles/{cycle_id_hex}/entries/{entry_id_hex}"
            )
        );
        assert!(paths.contains_key("/v1/sorafs/transparency/explorer"));
        assert!(paths.contains_key("/v1/sorafs/transparency/explorer/ui"));
        assert!(!paths.contains_key("/v1/sorafs/transparency/source-entries/{source_kind}"));
        assert!(paths.contains_key("/v1/sorafs/transparency/privacy-aggregates/source-events"));
        assert!(paths.contains_key("/v1/sorafs/transparency/privacy-aggregates/publish-due"));
        assert!(paths.contains_key("/v1/sorafs/transparency/tokens"));
        assert!(paths.contains_key("/v1/sorafs/transparency/tokens/issuances"));
        assert!(paths.contains_key("/v1/sorafs/transparency/tokens/verify"));
        assert!(paths.contains_key("/v1/sorafs/moderation/dead-letters/prepare"));
        assert!(paths.contains_key("/v1/sorafs/moderation/dead-letters/apply"));
        assert!(paths.contains_key("/v1/sorafs/moderation/ballots"));
        assert!(paths.contains_key("/v1/sorafs/moderation/ballots/{case_id}/{round_id}"));
        assert!(
            paths.contains_key("/v1/sorafs/moderation/ballots/{case_id}/{round_id}/no-show-plan")
        );
        assert!(paths.contains_key("/v1/sorafs/moderation/ballots/eligibility"));
        assert!(paths.contains_key("/v1/sorafs/moderation/ballots/sortition"));
        assert!(paths.contains_key("/v1/sorafs/moderation/ballots/assignments/accept"));
        assert!(paths.contains_key("/v1/sorafs/moderation/ballots/activate"));
        assert!(paths.contains_key("/v1/sorafs/moderation/ballots/commits"));
        assert!(paths.contains_key("/v1/sorafs/moderation/ballots/challenges"));
        assert!(paths.contains_key("/v1/sorafs/moderation/ballots/challenges/resolve"));
        assert!(paths.contains_key("/v1/sorafs/moderation/ballots/reveals"));
        assert!(paths.contains_key("/v1/sorafs/moderation/ballots/tally"));
        assert!(paths.contains_key("/v1/sorafs/moderation/ballots/events"));
        assert!(paths.contains_key("/v1/sorafs/moderation/model-registry"));
        assert!(paths.contains_key("/v1/sorafs/moderation/model-registry/repro-manifests"));
        assert!(paths.contains_key("/v1/sorafs/moderation/model-registry/corpora"));
        assert!(paths.contains_key("/v1/sorafs/moderation/screening-results"));
        assert!(paths.contains_key("/v1/sorafs/moderation/quarantine"));
        assert!(paths.contains_key("/v1/sorafs/moderation/quarantine/{quarantine_id_hex}/review"));
        assert!(paths.contains_key("/v1/sorafs/moderation/quarantine/{quarantine_id_hex}/release"));
        assert!(
            paths.contains_key(
                "/v1/sorafs/moderation/quarantine/{quarantine_id_hex}/appeal-handoff"
            )
        );
        assert!(
            paths.contains_key(
                "/v1/sorafs/moderation/quarantine/{quarantine_id_hex}/operator-panel"
            )
        );
        assert!(paths.contains_key("/v1/sorafs/moderation/quarantine/{quarantine_id_hex}/object"));
        for evidence_path in [
            "/v1/evidence/session/challenge",
            "/v1/evidence/session",
            "/v1/evidence/manifest/{session_id_hex}",
            "/v1/evidence/segment/{session_id_hex}",
            "/v1/evidence/log/{session_id_hex}",
            "/v1/evidence/audit",
            "/v1/evidence/status",
            "/v1/evidence/legal-hold",
            "/v1/evidence/legal-hold/{hold_id_hex}/release",
            "/v1/evidence/retention",
            "/v1/evidence/erasure",
        ] {
            assert!(
                paths.contains_key(evidence_path),
                "missing production evidence-viewer route {evidence_path}"
            );
        }
        assert!(
            !paths.contains_key(
                "/v1/sorafs/moderation/quarantine/{quarantine_id_hex}/viewer-sessions"
            )
        );
        assert!(
            !paths
                .contains_key("/v1/sorafs/moderation/quarantine/{quarantine_id_hex}/viewer-access")
        );
        for retired_path in [
            "/v1/sorafs/moderation/viewer-audit-reports",
            "/v1/sorafs/moderation/viewer-audit-reports/publish-due",
        ] {
            assert!(
                !paths.contains_key(retired_path),
                "retired evidence-viewer audit route leaked into OpenAPI: {retired_path}"
            );
        }
        assert!(paths.contains_key("/v1/soradns/directory/latest"));
        assert!(paths.contains_key("/v1/content/{bundle}/{path}"));
        assert!(paths.contains_key("/v1/sns/names/{namespace}/{literal}"));
        assert!(!paths.contains_key("/v1/sns/names"));
        assert!(!paths.contains_key("/v1/sns/names/{namespace}/{literal}/renew"));
        assert!(paths.contains_key("/v1/soranet/privacy/event"));
        assert!(paths.contains_key("/v1/webhooks"));
        assert!(paths.contains_key("/v1/notify/devices"));
        for path in [
            "/v1/offline/readiness",
            "/v1/offline/receiver-lineage",
            "/v1/offline/top-up",
            "/v1/offline/redeem",
            "/v1/offline/operations/{operation_id}",
        ] {
            assert!(
                paths.contains_key(path),
                "missing final offline route {path}"
            );
        }
        assert!(!paths.contains_key("/v1/attestation/issue"));
        let topup_post = paths
            .get("/v1/offline/top-up")
            .and_then(Value::as_object)
            .and_then(|path| path.get("post"))
            .and_then(Value::as_object)
            .expect("offline top-up post operation");
        let topup_description = topup_post
            .get("description")
            .and_then(Value::as_str)
            .expect("offline top-up description");
        assert!(topup_description.contains("Norito-encoded Kagemusha OfflineTopUpRequest"));
        let redeem_post = paths
            .get("/v1/offline/redeem")
            .and_then(Value::as_object)
            .and_then(|path| path.get("post"))
            .and_then(Value::as_object)
            .expect("offline redeem post operation");
        let redeem_description = redeem_post
            .get("description")
            .and_then(Value::as_str)
            .expect("offline redeem description");
        assert!(redeem_description.contains("Norito-encoded Kagemusha OfflineRedeemRequest"));
        let topup_request_content = topup_post
            .get("requestBody")
            .and_then(Value::as_object)
            .and_then(|body| body.get("content"))
            .and_then(Value::as_object)
            .expect("Kagemusha top-up request content");
        assert_eq!(
            topup_request_content
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec!["application/x-norito"]
        );
        let topup_norito_schema = topup_request_content
            .get("application/x-norito")
            .and_then(Value::as_object)
            .and_then(|media| media.get("schema"))
            .and_then(Value::as_object)
            .expect("typed top-up Norito schema");
        assert_eq!(
            topup_norito_schema
                .get("x-iroha-norito-schema")
                .and_then(Value::as_str),
            Some(iroha_torii_shared::offline_api::OFFLINE_TOP_UP_REQUEST_SCHEMA_NAME)
        );
        assert_eq!(
            topup_norito_schema
                .get("x-iroha-max-bytes")
                .and_then(Value::as_u64),
            Some(
                iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_TOPUP_REQUEST_MAX_BYTES_V4
                    as u64
            )
        );
        let redeem_request_content = redeem_post
            .get("requestBody")
            .and_then(Value::as_object)
            .and_then(|body| body.get("content"))
            .and_then(Value::as_object)
            .expect("Kagemusha redeem request content");
        assert_eq!(
            redeem_request_content
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec!["application/x-norito"]
        );
        let redeem_norito_schema = redeem_request_content
            .get("application/x-norito")
            .and_then(Value::as_object)
            .and_then(|media| media.get("schema"))
            .and_then(Value::as_object)
            .expect("typed redeem Norito schema");
        assert_eq!(
            redeem_norito_schema
                .get("x-iroha-norito-schema")
                .and_then(Value::as_str),
            Some(iroha_torii_shared::offline_api::OFFLINE_REDEEM_REQUEST_SCHEMA_NAME)
        );
        assert_eq!(
            redeem_norito_schema
                .get("x-iroha-max-bytes")
                .and_then(Value::as_u64),
            Some(
                iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_REDEEM_REQUEST_MAX_BYTES_V4
                    as u64
            )
        );
        let accepted = topup_post
            .get("responses")
            .and_then(Value::as_object)
            .and_then(|responses| responses.get("202"))
            .and_then(Value::as_object)
            .expect("offline top-up accepted response");
        let accepted_headers = accepted
            .get("headers")
            .and_then(Value::as_object)
            .expect("offline top-up accepted headers");
        assert!(accepted_headers.contains_key("Location"));
        assert!(accepted_headers.contains_key("Retry-After"));
    }

    #[test]
    fn offline_json_adapter_schemas_match_actual_norito_serializers() {
        use iroha_crypto::{MerkleProof, privacy::LaneCommitmentId};
        use iroha_data_model::{
            nexus::{LanePrivacyMerkleWitness, LanePrivacyWitness},
            offline::{
                KagemushaRecursiveSpendBranchClaimV2, KagemushaRecursiveSpendBranchPathV2,
                KagemushaRecursiveSpendBranchV2,
            },
            proof::{ProofAttachment, ProofBox, VerifyingKeyId},
        };

        assert_eq!(
            norito::json::to_value(&KagemushaRecursiveSpendBranchV2::Recipient)
                .expect("serialize spend branch"),
            norito::json!({ "branch": "recipient", "value": null })
        );
        assert_eq!(
            norito::json::to_value(&LaneCommitmentId::new(7))
                .expect("serialize lane commitment id"),
            norito::json!([7])
        );

        let branch_claim = KagemushaRecursiveSpendBranchClaimV2 {
            path: KagemushaRecursiveSpendBranchPathV2 {
                lineage_root: [7; 32],
                depth: 1,
                path_bits: [0; 8],
            },
            transition_tags: vec![0, 1, 2],
        };
        let branch_claim = norito::json::to_value(&branch_claim)
            .expect("serialize branch claim")
            .as_object()
            .expect("branch claim object")
            .clone();
        assert_eq!(
            branch_claim.get("transition_tags").and_then(Value::as_str),
            Some("AAEC")
        );
        let path = branch_claim
            .get("path")
            .and_then(Value::as_object)
            .expect("branch path object");
        assert_eq!(
            path.get("lineage_root")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(32)
        );
        assert_eq!(
            path.get("path_bits")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(8)
        );

        let lane_witness = LanePrivacyWitness::Merkle(LanePrivacyMerkleWitness {
            leaf: [7; 32],
            proof: MerkleProof::from_audit_path_bytes(0, vec![[9; 32]]),
        });
        let lane_witness =
            norito::json::to_value(&lane_witness).expect("serialize lane privacy witness");
        assert_eq!(
            lane_witness
                .as_object()
                .and_then(|value| value.get("kind"))
                .and_then(Value::as_str),
            Some("merkle")
        );
        assert_eq!(
            lane_witness
                .as_object()
                .and_then(|value| value.get("payload"))
                .and_then(Value::as_object)
                .and_then(|value| value.get("leaf"))
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(32)
        );

        let attachment = ProofAttachment::new_ref(
            "halo2/ipa".into(),
            ProofBox::new("halo2/ipa".into(), vec![1, 2, 3]),
            VerifyingKeyId::new("halo2/ipa", "offline-vk"),
        );
        let attachment = norito::json::to_value(&attachment)
            .expect("serialize proof attachment")
            .as_object()
            .expect("proof attachment object")
            .clone();
        let proof = attachment
            .get("proof")
            .and_then(Value::as_object)
            .expect("proof object");
        assert_eq!(proof.get("bytes"), Some(&norito::json!([1, 2, 3])));
        assert!(
            !proof.contains_key("bytes_b64"),
            "canonical ProofBox JSON must remain a byte array"
        );
    }

    #[test]
    fn musubi_instruction_previews_discriminate_equal_payload_shapes_by_wire_id() {
        use iroha_data_model::isi::musubi::{
            AcceptMusubiPackageMaintainerV1, RevokeMusubiPackageMaintainerInvitationV1,
        };

        let document = generate_spec();
        let schemas = component_schemas(&document);
        let variants = schemas
            .get("MusubiInstructionPreviewV1")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("oneOf"))
            .and_then(Value::as_array)
            .expect("Musubi instruction preview variants");
        assert_eq!(variants.len(), 19);

        let mut bindings = BTreeSet::new();
        let mut wire_ids = BTreeSet::new();
        for variant in variants {
            let variant = variant.as_object().expect("closed preview variant");
            assert_eq!(
                variant.get("additionalProperties").and_then(Value::as_bool),
                Some(false)
            );
            let properties = variant
                .get("properties")
                .and_then(Value::as_object)
                .expect("preview variant properties");
            let wire_id = properties
                .get("wire_id")
                .and_then(Value::as_object)
                .and_then(|schema| schema.get("const"))
                .and_then(Value::as_str)
                .expect("preview variant wire id");
            let payload = properties
                .get("payload")
                .and_then(Value::as_object)
                .and_then(|schema| schema.get("$ref"))
                .and_then(Value::as_str)
                .expect("preview variant payload reference");
            assert!(
                bindings.insert((wire_id.to_owned(), payload.to_owned())),
                "preview variants must not repeat a wire-id/payload binding"
            );
            assert!(
                wire_ids.insert(wire_id.to_owned()),
                "preview variants must use distinct wire ids"
            );
        }

        assert!(bindings.contains(&(
            AcceptMusubiPackageMaintainerV1::WIRE_ID.to_owned(),
            format!("{COMPONENT_SCHEMA_REF_PREFIX}AcceptMusubiPackageMaintainerV1"),
        )));
        assert!(bindings.contains(&(
            RevokeMusubiPackageMaintainerInvitationV1::WIRE_ID.to_owned(),
            format!("{COMPONENT_SCHEMA_REF_PREFIX}RevokeMusubiPackageMaintainerInvitationV1"),
        )));
        assert_ne!(
            AcceptMusubiPackageMaintainerV1::WIRE_ID,
            RevokeMusubiPackageMaintainerInvitationV1::WIRE_ID
        );
        let envelope_wire_ids = schemas
            .get("MusubiInstructionEnvelopeV1")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("properties"))
            .and_then(Value::as_object)
            .and_then(|properties| properties.get("wire_id"))
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("enum"))
            .and_then(Value::as_array)
            .expect("Musubi instruction envelope wire ids")
            .iter()
            .map(|wire_id| wire_id.as_str().expect("wire id").to_owned())
            .collect::<BTreeSet<_>>();
        assert_eq!(envelope_wire_ids, wire_ids);
    }

    #[test]
    fn generated_operations_declare_tool_effects() {
        let doc = generate_spec();
        let paths = doc
            .get("paths")
            .and_then(Value::as_object)
            .expect("paths section");
        for (path, path_item) in paths {
            let path_map = path_item.as_object().expect("path item object");
            for method in ["get", "post", "put", "patch", "delete", "head", "options"] {
                let Some(operation) = path_map.get(method).and_then(Value::as_object) else {
                    continue;
                };
                let effect = operation
                    .get(TOOL_EFFECT_EXTENSION)
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        panic!("{method} {path} must declare {TOOL_EFFECT_EXTENSION}")
                    });
                assert!(
                    matches!(effect, "read" | "write" | "operator" | "build_instruction"),
                    "{method} {path} declared invalid effect {effect}"
                );
            }
        }

        let query = paths
            .get(uri::QUERY)
            .and_then(Value::as_object)
            .and_then(|path| path.get("post"))
            .and_then(Value::as_object)
            .expect("query post operation");
        assert_eq!(
            query.get(TOOL_EFFECT_EXTENSION).and_then(Value::as_str),
            Some("read")
        );

        for path in [
            "/v1/multisig/proposals/query",
            "/v1/multisig/proposals/resolve",
        ] {
            let operation = paths
                .get(path)
                .and_then(Value::as_object)
                .and_then(|path| path.get("post"))
                .and_then(Value::as_object)
                .unwrap_or_else(|| panic!("missing multisig proposal read operation: {path}"));
            assert_eq!(
                operation.get(TOOL_EFFECT_EXTENSION).and_then(Value::as_str),
                Some("read"),
                "{path} must retain unsigned/read semantics"
            );
        }
        assert!(!paths.contains_key("/v1/multisig/proposals/list"));
        assert!(!paths.contains_key("/v1/multisig/proposals/get"));
        assert!(!paths.contains_key("/v1/multisig/proposals/search"));

        let protected_namespaces = paths
            .get("/v1/gov/protected-namespaces")
            .and_then(Value::as_object)
            .and_then(|path| path.get("post"))
            .and_then(Value::as_object)
            .expect("protected namespaces post operation");
        assert_eq!(
            protected_namespaces
                .get(TOOL_EFFECT_EXTENSION)
                .and_then(Value::as_str),
            Some("operator")
        );

        for path in ["/v1/sumeragi/pacemaker", "/v1/sumeragi/phases"] {
            let operation = paths
                .get(path)
                .and_then(Value::as_object)
                .and_then(|path| path.get("get"))
                .and_then(Value::as_object);
            let expected = catalog_openapi_route_enabled(CatalogHttpMethod::Get, path);
            assert_eq!(
                operation.is_some(),
                expected,
                "{path} presence must follow the enabled catalog OpenAPI projection"
            );
            if let Some(operation) = operation {
                assert_eq!(
                    operation.get(TOOL_EFFECT_EXTENSION).and_then(Value::as_str),
                    Some("operator"),
                    "{path} must remain operator-only"
                );
            }
        }

        for route in RouteCatalog::new(CATALOGED_ROUTES)
            .project(
                iroha_torii_shared::route_catalog::CatalogProjection::OpenApi,
                crate::router::builder::compiled_route_features(),
            )
            .into_iter()
            .filter(|route| {
                route.method() == CatalogHttpMethod::Get && route.surface() == ApiSurface::Operator
            })
        {
            let operation = paths
                .get(route.path())
                .and_then(Value::as_object)
                .and_then(|path| path.get("get"))
                .and_then(Value::as_object)
                .unwrap_or_else(|| panic!("missing operator GET operation: {}", route.path()));
            assert_eq!(
                operation.get(TOOL_EFFECT_EXTENSION).and_then(Value::as_str),
                Some("operator"),
                "operator GET must retain operator-only effect: {}",
                route.path()
            );
        }

        let musubi_publish = paths
            .get("/v1/musubi/instructions/release-publish")
            .and_then(Value::as_object)
            .and_then(|path| path.get("post"))
            .and_then(Value::as_object)
            .expect("Musubi publish instruction operation");
        assert_eq!(
            musubi_publish
                .get(TOOL_EFFECT_EXTENSION)
                .and_then(Value::as_str),
            Some("build_instruction")
        );
        let musubi_resolver = paths
            .get("/v1/musubi/queries/resolver-index")
            .and_then(Value::as_object)
            .and_then(|path| path.get("post"))
            .and_then(Value::as_object)
            .expect("Musubi resolver-index query operation");
        assert_eq!(
            musubi_resolver
                .get(TOOL_EFFECT_EXTENSION)
                .and_then(Value::as_str),
            Some("read")
        );
        for legacy_path in [
            "/v1/musubi/packages",
            "/v1/musubi/release",
            "/v1/musubi/releases",
            "/v1/musubi/versions",
            "/v1/musubi/aliases/{alias}",
            "/v1/musubi/instructions/publish-release",
            "/v1/musubi/instructions/yank-release",
            "/v1/musubi/instructions/set-alias",
            "/v1/musubi/instructions/assert-release-exists",
        ] {
            assert!(
                !paths.contains_key(legacy_path),
                "legacy path survived: {legacy_path}"
            );
        }
    }

    #[test]
    fn signed_transaction_reject_code_inventory_matches_runtime_metadata() {
        use iroha_core::{queue::Error as QueueError, tx::SignatureRejectionCode};
        use iroha_data_model::{ValidationFail, transaction::error::TransactionRejectionReason};

        let mut acceptance_codes = vec!["transaction_rejected", "PRTRY:NTS_UNHEALTHY"];
        acceptance_codes.extend(
            [
                SignatureRejectionCode::UnsupportedAuthority,
                SignatureRejectionCode::AlgorithmNotPermitted,
                SignatureRejectionCode::InvalidSignature,
                SignatureRejectionCode::MalformedSignature,
                SignatureRejectionCode::MissingSignatures,
                SignatureRejectionCode::UnknownSigner,
                SignatureRejectionCode::InsufficientWeight,
            ]
            .map(SignatureRejectionCode::as_str),
        );
        acceptance_codes.extend(["ED07", "PRTRY:ROUTE_UNRESOLVED"]);
        assert_eq!(
            acceptance_codes,
            TRANSACTION_ACCEPTANCE_BAD_REQUEST_REJECT_CODES
        );
        assert_eq!(
            &OFFLINE_COMMAND_FORBIDDEN_REJECT_CODES[1..],
            TRANSACTION_SUBMISSION_FORBIDDEN_REJECT_CODES
        );
        assert_eq!(
            &OFFLINE_COMMAND_CONFLICT_REJECT_CODES[2..],
            TRANSACTION_SUBMISSION_CONFLICT_REJECT_CODES
        );
        assert_eq!(
            OFFLINE_COMMAND_RATE_LIMIT_REJECT_CODES,
            TRANSACTION_SUBMISSION_RATE_LIMIT_REJECT_CODES
        );

        let forbidden = [
            QueueError::GovernanceNotPermitted {
                alias: "lane".to_owned(),
                reason: "policy".to_owned(),
            },
            QueueError::LaneComplianceDenied {
                alias: "lane".to_owned(),
                reason: "compliance".to_owned(),
            },
            QueueError::LanePrivacyProofRejected {
                alias: "lane".to_owned(),
                reason: "privacy".to_owned(),
            },
            QueueError::NexusFeeAdmissionRejected {
                code: iroha_data_model::nexus::FeeRejectionCode::BeneficiaryNotEligible,
                reason: "fee".to_owned(),
            },
            QueueError::ConfidentialPolicyAdmissionRejected {
                reason: TransactionRejectionReason::Validation(ValidationFail::TooComplex),
                detail: "confidential".to_owned(),
            },
        ];
        assert_eq!(
            forbidden
                .iter()
                .map(|error| crate::queue_rejection_metadata(error).0)
                .collect::<Vec<_>>(),
            TRANSACTION_SUBMISSION_FORBIDDEN_REJECT_CODES
        );

        for (errors, expected) in [
            (
                vec![QueueError::InBlockchain, QueueError::IsInQueue],
                TRANSACTION_SUBMISSION_CONFLICT_REJECT_CODES,
            ),
            (
                vec![
                    QueueError::Full,
                    QueueError::LatencySaturated,
                    QueueError::MaximumTransactionsPerUser,
                ],
                TRANSACTION_SUBMISSION_RATE_LIMIT_REJECT_CODES,
            ),
        ] {
            assert_eq!(
                errors
                    .iter()
                    .map(|error| crate::queue_rejection_metadata(error).0)
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }

    include!("openapi/tests/finality_app_contracts.rs");

    const OPENAPI_LOGICAL_CASE_INVENTORY: &str = include_str!("openapi/logical_case_inventory.tsv");

    #[test]
    fn canonical_openapi_asset_and_logical_case_inventory_are_pinned() {
        use sha2::{Digest as _, Sha256};

        assert_eq!(CANONICAL_OPENAPI_JSON.len(), 2396936);
        assert_eq!(
            hex::encode(Sha256::digest(CANONICAL_OPENAPI_JSON.as_bytes())),
            "bedcf2319a4f2fd861ded70907631c2b71a922d05fddbbf42bd56e46235f9345"
        );
        assert_eq!(
            CANONICAL_OPENAPI_JSON,
            include_str!("../../../artifacts/openapi/torii.json")
        );
        assert_eq!(
            CANONICAL_OPENAPI_JSON,
            include_str!("../../../artifacts/openapi/versions/current/torii.json")
        );
        assert_eq!(OPENAPI_LOGICAL_CASE_INVENTORY.len(), 13480);
        assert_eq!(OPENAPI_LOGICAL_CASE_INVENTORY.lines().count(), 69);
        assert_eq!(
            hex::encode(Sha256::digest(OPENAPI_LOGICAL_CASE_INVENTORY.as_bytes())),
            "2110981fe2959433753e1771d7c43215f8a01df88f754e3d81098569ec145590"
        );
        let mut ids = BTreeSet::new();
        let mut canonical_asset_cases = 0;
        let mut executable_cases = 0;
        for line in OPENAPI_LOGICAL_CASE_INVENTORY.lines() {
            let fields = line.split('\t').collect::<Vec<_>>();
            assert_eq!(fields.len(), 6, "typed logical-case row");
            assert!(
                ids.insert(fields[1]),
                "duplicate logical case {}",
                fields[1]
            );
            assert!(
                !fields[2].is_empty(),
                "missing attributes for {}",
                fields[1]
            );
            assert!(
                fields[3].parse::<usize>().is_ok_and(|count| count > 0),
                "missing assertion inventory for {}",
                fields[1]
            );
            assert_eq!(fields[4].len(), 64, "assertion hash for {}", fields[1]);
            match fields[5] {
                "canonical_asset" => canonical_asset_cases += 1,
                "executable" => executable_cases += 1,
                other => panic!("unknown logical-case coverage {other}"),
            }
        }
        assert_eq!(ids.len(), 69);
        assert_eq!(canonical_asset_cases, 48);
        assert_eq!(executable_cases, 21);
    }
}
