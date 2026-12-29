use std::collections::BTreeSet;

use super::*;

fn documented_reject_codes<'a>(responses: &'a Map, status: &str) -> Vec<&'a str> {
    responses
        .get(status)
        .and_then(Value::as_object)
        .and_then(|response| response.get("headers"))
        .and_then(Value::as_object)
        .and_then(|headers| headers.get("x-iroha-reject-code"))
        .and_then(Value::as_object)
        .and_then(|header| header.get("schema"))
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("enum"))
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("HTTP {status} x-iroha-reject-code enum"))
        .iter()
        .map(|code| code.as_str().expect("reject-code enum value"))
        .collect()
}

fn response_documents_reject_code(responses: &Map, status: &str) -> bool {
    responses
        .get(status)
        .and_then(Value::as_object)
        .and_then(|response| response.get("headers"))
        .and_then(Value::as_object)
        .is_some_and(|headers| headers.contains_key("x-iroha-reject-code"))
}

fn component_schemas(document: &Value) -> &Map {
    document
        .get("components")
        .and_then(Value::as_object)
        .and_then(|components| components.get("schemas"))
        .and_then(Value::as_object)
        .expect("component schemas")
}

fn openapi_paths(document: &Value) -> &Map {
    document
        .get("paths")
        .and_then(Value::as_object)
        .expect("paths section")
}

fn object_schema<'a>(schemas: &'a Map, name: &str) -> &'a Map {
    schemas
        .get(name)
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("missing object schema `{name}`"))
}

fn schema_required_fields<'a>(schema: &'a Map, context: &str) -> Vec<&'a str> {
    schema
        .get("required")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("missing required fields for `{context}`"))
        .iter()
        .map(|field| field.as_str().expect("required field name"))
        .collect()
}

fn schema_properties<'a>(schema: &'a Map, context: &str) -> &'a Map {
    schema
        .get("properties")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("missing properties for `{context}`"))
}

fn object_property<'a>(schema: &'a Map, name: &str, context: &str) -> &'a Map {
    schema_properties(schema, context)
        .get(name)
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("missing `{name}` property for `{context}`"))
}

fn schema_ref(schema: &Map) -> Option<&str> {
    schema.get("$ref").and_then(Value::as_str)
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

fn operation_responses(operation: &Map) -> &Map {
    operation
        .get("responses")
        .and_then(Value::as_object)
        .expect("operation responses")
}

fn operation_response<'a>(operation: &'a Map, status: &str) -> &'a Map {
    operation_responses(operation)
        .get(status)
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("HTTP {status} response"))
}

fn response_content<'a>(operation: &'a Map, status: &str) -> &'a Map {
    operation_response(operation, status)
        .get("content")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("HTTP {status} response content"))
}

fn response_headers<'a>(operation: &'a Map, status: &str) -> &'a Map {
    operation_response(operation, status)
        .get("headers")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("HTTP {status} response headers"))
}

fn response_header_schema<'a>(operation: &'a Map, status: &str, header: &str) -> &'a Map {
    response_headers(operation, status)
        .get(header)
        .and_then(Value::as_object)
        .and_then(|header| header.get("schema"))
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("HTTP {status} `{header}` response header schema"))
}

fn request_content(operation: &Map) -> &Map {
    operation
        .get("requestBody")
        .and_then(Value::as_object)
        .and_then(|body| body.get("content"))
        .and_then(Value::as_object)
        .expect("request content")
}

fn response_media_schema<'a>(operation: &'a Map, status: &str, media_type: &str) -> &'a Map {
    response_content(operation, status)
        .get(media_type)
        .and_then(Value::as_object)
        .and_then(|media| media.get("schema"))
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("HTTP {status} {media_type} response schema"))
}

fn request_media_schema<'a>(operation: &'a Map, media_type: &str) -> &'a Map {
    request_content(operation)
        .get(media_type)
        .and_then(Value::as_object)
        .and_then(|media| media.get("schema"))
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("{media_type} request schema"))
}

fn document_response_schema_ref<'a>(
    document: &'a Value,
    path: &str,
    method: &str,
    status: &str,
    media_type: &str,
) -> Option<&'a str> {
    schema_ref(response_media_schema(
        openapi_operation(document, path, method),
        status,
        media_type,
    ))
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

fn catalog_openapi_path_enabled(path: &str) -> bool {
    RouteCatalog::new(CATALOGED_ROUTES)
        .project(
            CatalogProjection::OpenApi,
            crate::router::builder::compiled_route_features(),
        )
        .into_iter()
        .any(|route| route.path().replace("{*", "{") == path)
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

fn get_parameter_names(document: &Value, path: &str) -> Vec<String> {
    openapi_operation(document, path, "get")
        .get("parameters")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|parameter| {
            parameter
                .as_object()
                .and_then(|object| object.get("name"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

fn operation_request_schema_ref<'a>(operation: &'a Map, path: &str) -> &'a str {
    schema_ref(request_media_schema(operation, "application/json"))
        .unwrap_or_else(|| panic!("request schema for {path}"))
}

fn operation_response_schema_ref<'a>(operation: &'a Map, status: &str, path: &str) -> &'a str {
    schema_ref(response_media_schema(operation, status, "application/json"))
        .unwrap_or_else(|| panic!("HTTP {status} response schema for {path}"))
}

fn component_properties<'a>(schemas: &'a Map, name: &str) -> &'a Map {
    schema_properties(object_schema(schemas, name), name)
}

fn component_required<'a>(schemas: &'a Map, name: &str) -> Vec<&'a str> {
    schema_required_fields(object_schema(schemas, name), name)
}

fn component_property_schema<'a>(schemas: &'a Map, owner: &str, property: &str) -> &'a Map {
    object_property(object_schema(schemas, owner), property, owner)
}

fn map_key_set(map: &Map) -> BTreeSet<&str> {
    map.keys().map(String::as_str).collect()
}

fn property_ref<'a>(schemas: &'a Map, owner: &str, property: &str) -> &'a str {
    schema_ref(component_property_schema(schemas, owner, property))
        .unwrap_or_else(|| panic!("{owner}.{property} schema reference"))
}

fn property_array_items_ref<'a>(schemas: &'a Map, owner: &str, property: &str) -> &'a str {
    component_property_schema(schemas, owner, property)
        .get("items")
        .and_then(Value::as_object)
        .and_then(schema_ref)
        .unwrap_or_else(|| panic!("{owner}.{property} schema reference"))
}

fn property_u64_keyword(schemas: &Map, owner: &str, property: &str, keyword: &str) -> Option<u64> {
    component_property_schema(schemas, owner, property)
        .get(keyword)
        .and_then(Value::as_u64)
}

fn property_integer_bounds(schemas: &Map, owner: &str, property: &str) -> (u64, u64) {
    let schema = component_property_schema(schemas, owner, property);
    assert_eq!(
        schema.get("type").and_then(Value::as_str),
        Some("integer"),
        "{owner}.{property} must be an integer"
    );
    (
        schema
            .get("minimum")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| panic!("{owner}.{property} minimum")),
        schema
            .get("maximum")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| panic!("{owner}.{property} maximum")),
    )
}

fn property_array_bounds(schemas: &Map, owner: &str, property: &str) -> (u64, u64) {
    let schema = component_property_schema(schemas, owner, property);
    assert_eq!(
        schema.get("type").and_then(Value::as_str),
        Some("array"),
        "{owner}.{property} must be an array"
    );
    (
        schema
            .get("minItems")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| panic!("{owner}.{property} minItems")),
        schema
            .get("maxItems")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| panic!("{owner}.{property} maxItems")),
    )
}

fn nullable_property_ref<'a>(schemas: &'a Map, owner: &str, property: &str) -> &'a str {
    let schema = component_property_schema(schemas, owner, property);
    let one_of = schema.get("oneOf").and_then(Value::as_array);
    let any_of = schema.get("anyOf").and_then(Value::as_array);
    assert!(
        one_of.is_some() ^ any_of.is_some(),
        "{owner}.{property} must use exactly one nullable union keyword"
    );
    let variants = one_of.or(any_of).expect("checked nullable union");
    assert_eq!(
        variants.len(),
        2,
        "{owner}.{property} nullable union must have exactly two variants"
    );
    assert_eq!(
        variants
            .get(1)
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("type"))
            .and_then(Value::as_str),
        Some("null"),
        "{owner}.{property} second variant must be null"
    );
    variants
        .first()
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("$ref"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{owner}.{property} typed nullable reference"))
}

#[test]
fn canonical_declaration_is_the_filtered_and_annotated_runtime_source() {
    let parsed: Value = norito::json::from_str(CANONICAL_OPENAPI_DECLARATION_JSON)
        .expect("parse checked-in canonical OpenAPI declaration");
    assert_eq!(canonical_openapi_document(), &parsed);

    let mut expected = parsed;
    let paths = expected
        .get_mut("paths")
        .and_then(Value::as_object_mut)
        .expect("canonical paths object");
    retain_catalog_openapi_operations(paths, crate::router::builder::compiled_route_features());
    annotate_tool_effects(paths);

    assert_eq!(generate_spec(), expected);
}

#[test]
fn evidence_openapi_matches_authenticated_protocol_contract() {
    use iroha_torii_shared::route_catalog::AuthenticationPolicy;

    fn method_name(method: CatalogHttpMethod) -> &'static str {
        match method {
            CatalogHttpMethod::Get => "get",
            CatalogHttpMethod::Post => "post",
            CatalogHttpMethod::Put => "put",
            CatalogHttpMethod::Patch => "patch",
            CatalogHttpMethod::Delete => "delete",
            CatalogHttpMethod::Any => {
                panic!("ANY protocol gateways cannot enter the evidence OpenAPI contract")
            }
        }
    }

    fn assert_string_bounds(schema: &Map, context: &str, minimum: u64, maximum: u64) {
        assert_eq!(
            schema.get("type").and_then(Value::as_str),
            Some("string"),
            "{context} type"
        );
        assert_eq!(
            schema.get("minLength").and_then(Value::as_u64),
            Some(minimum),
            "{context} minimum length"
        );
        assert_eq!(
            schema.get("maxLength").and_then(Value::as_u64),
            Some(maximum),
            "{context} maximum length"
        );
    }

    fn assert_opaque_token_schema(schema: &Map, context: &str) {
        assert_string_bounds(
            schema,
            context,
            1,
            EVIDENCE_VIEWER_MAX_OPAQUE_TOKEN_BYTES_V1 as u64,
        );
        assert_eq!(
            schema.get("pattern").and_then(Value::as_str),
            Some("^[!-~]+$"),
            "{context} printable-ASCII pattern"
        );
    }

    fn assert_nonzero_digest_schema(schema: &Map, context: &str) {
        assert_string_bounds(schema, context, 64, 64);
        assert_eq!(
            schema.get("pattern").and_then(Value::as_str),
            Some("^(?!0{64}$)[0-9a-f]{64}$"),
            "{context} canonical non-zero digest pattern"
        );
    }

    let document = generate_spec();
    let evidence_routes = RouteCatalog::new(CATALOGED_ROUTES)
        .project(
            CatalogProjection::OpenApi,
            crate::router::builder::compiled_route_features(),
        )
        .into_iter()
        .filter(|route| route.path().starts_with("/v1/evidence/"))
        .collect::<Vec<_>>();
    assert_eq!(
        evidence_routes.len(),
        12,
        "the evidence protocol must expose exactly twelve authenticated operations"
    );

    let expected_auth_headers = BTreeSet::from([
        ("X-Iroha-Account".to_owned(), false),
        ("X-Iroha-Signature".to_owned(), false),
        ("X-Iroha-Timestamp-Ms".to_owned(), false),
        ("X-Iroha-Nonce".to_owned(), false),
        ("X-Iroha-Witness".to_owned(), false),
    ]);

    for route in evidence_routes {
        assert_eq!(
            route.authentication(),
            AuthenticationPolicy::CanonicalAccountSignature,
            "{} {} catalog authentication policy",
            method_name(route.method()),
            route.path()
        );
        let method = method_name(route.method());
        let operation = openapi_operation(&document, route.path(), method);
        let auth_headers = operation_header_requirements(operation)
            .into_iter()
            .filter(|(name, _)| name.starts_with("X-Iroha-"))
            .collect::<BTreeSet<_>>();
        assert_eq!(
            auth_headers,
            expected_auth_headers,
            "{method} {} canonical authentication headers",
            route.path()
        );

        let expected_secret_headers: BTreeSet<&str> = match (route.path(), method) {
            ("/v1/evidence/session", "post") => BTreeSet::from(["X-SoraFS-Evidence-Challenge"]),
            ("/v1/evidence/manifest/{session_id_hex}", "get")
            | ("/v1/evidence/segment/{session_id_hex}", "get")
            | ("/v1/evidence/log/{session_id_hex}", "post") => {
                BTreeSet::from(["X-SoraFS-Evidence-Grant"])
            }
            _ => BTreeSet::new(),
        };
        let parameters = operation
            .get("parameters")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("{method} {} parameters", route.path()));
        let actual_secret_headers = parameters
            .iter()
            .filter(|parameter| parameter.get("in").and_then(Value::as_str) == Some("header"))
            .filter_map(|parameter| parameter.get("name").and_then(Value::as_str))
            .filter(|name| name.starts_with("X-SoraFS-Evidence-"))
            .collect::<BTreeSet<_>>();
        assert_eq!(
            actual_secret_headers,
            expected_secret_headers,
            "{method} {} evidence request headers",
            route.path()
        );
        for name in expected_secret_headers {
            let parameter = parameters
                .iter()
                .find(|parameter| {
                    parameter.get("name").and_then(Value::as_str) == Some(name)
                        && parameter.get("in").and_then(Value::as_str) == Some("header")
                })
                .unwrap_or_else(|| panic!("{method} {} {name} request header", route.path()));
            assert_eq!(
                parameter.get("required").and_then(Value::as_bool),
                Some(true),
                "{method} {} {name} request requirement",
                route.path()
            );
            assert_opaque_token_schema(
                parameter
                    .get("schema")
                    .and_then(Value::as_object)
                    .unwrap_or_else(|| panic!("{method} {} {name} request schema", route.path())),
                &format!("{method} {} {name} request", route.path()),
            );
        }

        let (success_status, expected_response_headers): (&str, BTreeSet<&str>) =
            match (route.path(), method) {
                ("/v1/evidence/session/challenge", "post") => {
                    ("201", BTreeSet::from(["X-SoraFS-Evidence-Challenge"]))
                }
                ("/v1/evidence/session", "post") => {
                    ("201", BTreeSet::from(["X-SoraFS-Evidence-Grant"]))
                }
                ("/v1/evidence/manifest/{session_id_hex}", "get") => {
                    ("200", BTreeSet::from(["X-SoraFS-Evidence-Grant"]))
                }
                ("/v1/evidence/segment/{session_id_hex}", "get") => (
                    "206",
                    BTreeSet::from([
                        "X-SoraFS-Evidence-Grant",
                        "X-SoraFS-Evidence-Receipt-Digest",
                        "X-SoraFS-Evidence-Watermark-Digest",
                    ]),
                ),
                ("/v1/evidence/log/{session_id_hex}", "post") => {
                    ("202", BTreeSet::from(["X-SoraFS-Evidence-Grant"]))
                }
                ("/v1/evidence/legal-hold", "post") => ("201", BTreeSet::new()),
                _ => ("200", BTreeSet::new()),
            };
        let success_response = operation_response(operation, success_status);
        let response_headers = success_response.get("headers").and_then(Value::as_object);
        let actual_response_headers = response_headers
            .into_iter()
            .flat_map(|headers| headers.keys())
            .map(String::as_str)
            .filter(|name| name.starts_with("X-SoraFS-Evidence-"))
            .collect::<BTreeSet<_>>();
        assert_eq!(
            actual_response_headers,
            expected_response_headers,
            "{method} {} evidence success response headers",
            route.path()
        );
        for name in expected_response_headers {
            let header = response_headers
                .and_then(|headers| headers.get(name))
                .and_then(Value::as_object)
                .unwrap_or_else(|| {
                    panic!(
                        "{method} {} {success_status} {name} response header",
                        route.path()
                    )
                });
            assert_eq!(
                header.get("required").and_then(Value::as_bool),
                Some(true),
                "{method} {} {name} response requirement",
                route.path()
            );
            let schema = header
                .get("schema")
                .and_then(Value::as_object)
                .unwrap_or_else(|| panic!("{method} {} {name} response schema", route.path()));
            match name {
                "X-SoraFS-Evidence-Challenge" | "X-SoraFS-Evidence-Grant" => {
                    assert_opaque_token_schema(
                        schema,
                        &format!("{method} {} {name} response", route.path()),
                    );
                }
                "X-SoraFS-Evidence-Receipt-Digest" => {
                    assert_eq!(
                        schema.get("$ref").and_then(Value::as_str),
                        Some("#/components/schemas/SorafsEvidenceNonzeroHex32V1")
                    );
                }
                "X-SoraFS-Evidence-Watermark-Digest" => {
                    assert_eq!(
                        schema.get("$ref").and_then(Value::as_str),
                        Some("#/components/schemas/SorafsEvidenceNonzeroHex32V1")
                    );
                }
                _ => panic!("unexpected evidence response header {name}"),
            }
        }
    }

    let manifest = openapi_operation(&document, "/v1/evidence/manifest/{session_id_hex}", "get");
    let manifest_queries = manifest
        .get("parameters")
        .and_then(Value::as_array)
        .expect("evidence manifest parameters")
        .iter()
        .filter(|parameter| parameter.get("in").and_then(Value::as_str) == Some("query"))
        .collect::<Vec<_>>();
    assert_eq!(manifest_queries.len(), 1);
    let idempotency_key = manifest_queries[0];
    assert_eq!(
        idempotency_key.get("name").and_then(Value::as_str),
        Some("idempotency_key_hex")
    );
    assert_eq!(
        idempotency_key.get("required").and_then(Value::as_bool),
        Some(true)
    );
    assert_nonzero_digest_schema(
        idempotency_key
            .get("schema")
            .and_then(Value::as_object)
            .expect("evidence manifest idempotency key schema"),
        "evidence manifest idempotency key",
    );

    let segment = openapi_operation(&document, "/v1/evidence/segment/{session_id_hex}", "get");
    let segment_queries = segment
        .get("parameters")
        .and_then(Value::as_array)
        .expect("evidence segment parameters")
        .iter()
        .filter(|parameter| parameter.get("in").and_then(Value::as_str) == Some("query"))
        .collect::<Vec<_>>();
    assert_eq!(
        segment_queries
            .iter()
            .filter_map(|parameter| parameter.get("name").and_then(Value::as_str))
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["start", "end", "idempotency_key_hex"])
    );
    let segment_query = |name: &str| {
        segment_queries
            .iter()
            .copied()
            .find(|parameter| parameter.get("name").and_then(Value::as_str) == Some(name))
            .unwrap_or_else(|| panic!("evidence segment {name} query"))
    };
    for name in ["start", "end", "idempotency_key_hex"] {
        assert_eq!(
            segment_query(name).get("required").and_then(Value::as_bool),
            Some(true),
            "evidence segment {name} requirement"
        );
    }
    let start_schema = segment_query("start")
        .get("schema")
        .and_then(Value::as_object)
        .expect("evidence segment start schema");
    assert_eq!(
        start_schema.get("type").and_then(Value::as_str),
        Some("integer")
    );
    assert_eq!(
        start_schema.get("format").and_then(Value::as_str),
        Some("uint64")
    );
    assert_eq!(start_schema.get("minimum").and_then(Value::as_u64), Some(0));
    let end = segment_query("end");
    let end_schema = end
        .get("schema")
        .and_then(Value::as_object)
        .expect("evidence segment end schema");
    assert_eq!(
        end_schema.get("type").and_then(Value::as_str),
        Some("integer")
    );
    assert_eq!(
        end_schema.get("format").and_then(Value::as_str),
        Some("uint64")
    );
    assert_eq!(end_schema.get("minimum").and_then(Value::as_u64), Some(1));
    assert!(
        end.get("description")
            .and_then(Value::as_str)
            .is_some_and(|description| description.contains("greater than start"))
    );
    assert_nonzero_digest_schema(
        segment_query("idempotency_key_hex")
            .get("schema")
            .and_then(Value::as_object)
            .expect("evidence segment idempotency key schema"),
        "evidence segment idempotency key",
    );
}

#[test]
fn sorafs_storage_token_openapi_requires_the_credential_and_diagnostic_headers() {
    use iroha_torii_shared::route_catalog::AuthenticationPolicy;

    assert_eq!(
        iroha_torii_shared::route_catalog::sorafs::STORAGE_TOKEN.authentication(),
        AuthenticationPolicy::RequiredApiToken
    );
    let document = generate_spec();
    let operation = openapi_operation(&document, "/v1/sorafs/storage/token", "post");
    assert_eq!(
        operation_header_requirements(operation)
            .into_iter()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            ("X-API-Token".to_owned(), true),
            ("X-SoraFS-Client".to_owned(), true),
            ("X-SoraFS-Nonce".to_owned(), true),
        ])
    );
    assert!(
        operation
            .get("description")
            .and_then(Value::as_str)
            .is_some_and(|description| {
                description.contains("listener-wide API-token enforcement is disabled")
                    && description.contains("client label is diagnostic")
            })
    );
}

#[test]
fn hedging_billing_openapi_is_authenticated_bounded_and_private() {
    let document = generate_spec();
    let expected_auth_headers = BTreeSet::from([
        "X-Iroha-Account",
        "X-Iroha-Signature",
        "X-Iroha-Timestamp-Ms",
        "X-Iroha-Nonce",
        "X-Iroha-Witness",
    ]);
    for (path, method, catalog_method) in [
        ("/v1/sorafs/billing/status", "get", CatalogHttpMethod::Get),
        (
            "/v1/sorafs/billing/statements",
            "get",
            CatalogHttpMethod::Get,
        ),
        (
            "/v1/sorafs/billing/statements/{statement_id}",
            "get",
            CatalogHttpMethod::Get,
        ),
        (
            "/v1/sorafs/billing/statements/{statement_id}/acknowledgements",
            "post",
            CatalogHttpMethod::Post,
        ),
        (
            "/v1/sorafs/billing/reconciliation",
            "get",
            CatalogHttpMethod::Get,
        ),
        ("/v1/sorafs/hedging/exposure", "get", CatalogHttpMethod::Get),
        ("/v1/sorafs/hedging/intents", "get", CatalogHttpMethod::Get),
    ] {
        assert!(
            catalog_openapi_route_enabled(catalog_method, path),
            "{method} {path} must be projected by the canonical route catalog"
        );
        let operation = openapi_operation(&document, path, method);
        let auth_headers = operation_header_requirements(operation)
            .into_iter()
            .map(|(name, required)| {
                assert!(
                    !required,
                    "{method} {path} canonical auth headers are alternative proof sets"
                );
                name
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(
            auth_headers,
            expected_auth_headers
                .iter()
                .map(ToString::to_string)
                .collect::<BTreeSet<_>>(),
            "{method} {path} canonical auth inventory"
        );
        let responses = operation_responses(operation);
        for status in responses.keys() {
            assert_eq!(
                response_header_schema(operation, status, "Cache-Control")
                    .get("const")
                    .and_then(Value::as_str),
                Some("private, no-store")
            );
            assert_eq!(
                response_header_schema(operation, status, "Vary")
                    .get("const")
                    .and_then(Value::as_str),
                Some(
                    "X-Iroha-Account, X-Iroha-Signature, X-Iroha-Timestamp-Ms, X-Iroha-Nonce, X-Iroha-Witness"
                )
            );
        }
    }

    for path in [
        "/v1/sorafs/billing/statements",
        "/v1/sorafs/hedging/exposure",
        "/v1/sorafs/hedging/intents",
    ] {
        let parameters = openapi_operation(&document, path, "get")
            .get("parameters")
            .and_then(Value::as_array)
            .expect("bounded page parameters");
        let limit = parameters
            .iter()
            .find(|parameter| parameter.get("name").and_then(Value::as_str) == Some("limit"))
            .expect("required page limit");
        assert_eq!(limit.get("required").and_then(Value::as_bool), Some(true));
        assert_eq!(
            limit
                .get("schema")
                .and_then(Value::as_object)
                .and_then(|schema| schema.get("maximum"))
                .and_then(Value::as_u64),
            Some(100)
        );
        let checkpoint = parameters
            .iter()
            .find(|parameter| {
                parameter.get("name").and_then(Value::as_str)
                    == Some("expected_checkpoint_fingerprint")
            })
            .expect("required checkpoint fingerprint");
        assert_eq!(
            checkpoint.get("required").and_then(Value::as_bool),
            Some(true)
        );
    }

    let statement_content = response_content(
        openapi_operation(
            &document,
            "/v1/sorafs/billing/statements/{statement_id}",
            "get",
        ),
        "200",
    );
    assert_eq!(
        statement_content
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["application/x-norito"]
    );
    assert_eq!(
        statement_content
            .get("application/x-norito")
            .and_then(Value::as_object)
            .and_then(|media| media.get("schema"))
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("x-iroha-norito-schema"))
            .and_then(Value::as_str),
        Some("BillingPublishedStatementV1")
    );

    let acknowledgement_content = openapi_operation(
        &document,
        "/v1/sorafs/billing/statements/{statement_id}/acknowledgements",
        "post",
    )
    .get("requestBody")
    .and_then(Value::as_object)
    .and_then(|body| body.get("content"))
    .and_then(Value::as_object)
    .expect("acknowledgement request content");
    assert_eq!(
        acknowledgement_content
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["application/x-norito"]
    );
    let acknowledgement_schema = acknowledgement_content
        .get("application/x-norito")
        .and_then(Value::as_object)
        .and_then(|media| media.get("schema"))
        .and_then(Value::as_object)
        .expect("acknowledgement Norito schema");
    assert_eq!(
        acknowledgement_schema
            .get("x-iroha-norito-schema")
            .and_then(Value::as_str),
        Some(BILLING_ACKNOWLEDGEMENT_PROOF_SCHEMA_NAME_V1)
    );
    assert_eq!(
        acknowledgement_schema
            .get("x-iroha-norito-schema-hash")
            .and_then(Value::as_str),
        Some(BILLING_ACKNOWLEDGEMENT_PROOF_SCHEMA_HASH_HEX_V1)
    );
    assert_eq!(
        acknowledgement_schema
            .get("maxLength")
            .and_then(Value::as_u64),
        Some(69_632)
    );

    let schemas = component_schemas(&document);
    for (schema_name, tag, variants) in [
        (
            "HedgingBillingRetentionScopeV1",
            "scope",
            &["active_epoch_only"][..],
        ),
        (
            "BillingStatementOwnerStatusV1",
            "status",
            &["published", "acknowledged"][..],
        ),
        ("HedgeIntentDirectionV1", "direction", &["sell_xor"][..]),
        (
            "HedgeIntentDispositionV1",
            "disposition",
            &["executable", "governed_overflow"][..],
        ),
    ] {
        let actual = schemas
            .get(schema_name)
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("oneOf"))
            .and_then(Value::as_array)
            .expect("tagged hedging/billing enum")
            .iter()
            .filter_map(|variant| {
                variant
                    .get("properties")
                    .and_then(Value::as_object)
                    .and_then(|properties| properties.get(tag))
                    .and_then(Value::as_object)
                    .and_then(|tag_schema| tag_schema.get("const"))
                    .and_then(Value::as_str)
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(actual, variants.iter().copied().collect::<BTreeSet<_>>());
    }
}

#[cfg(feature = "app_api")]
#[test]
fn account_onboarding_openapi_exposes_plan_and_receipt_apply_only() {
    use iroha_torii_shared::route_catalog::application_api::{
        ACCOUNTS_ONBOARD_PLAN_POST, ACCOUNTS_ONBOARD_POST,
    };

    let document = generate_spec();
    let paths = openapi_paths(&document);
    for (descriptor, path, request_schema) in [
        (
            ACCOUNTS_ONBOARD_PLAN_POST,
            "/v1/accounts/onboard/plan",
            "#/components/schemas/AccountOnboardingPlanRequest",
        ),
        (
            ACCOUNTS_ONBOARD_POST,
            "/v1/accounts/onboard",
            "#/components/schemas/AccountOnboardingApplyRequest",
        ),
    ] {
        assert!(descriptor.projections().openapi());
        let operation = openapi_operation(&document, path, "post");
        assert_eq!(
            operation_request_schema_ref(operation, path),
            request_schema
        );
        assert!(
            operation_header_requirements(operation)
                .iter()
                .any(|(name, required)| name == "X-Iroha-Onboarding-Token" && *required)
        );
    }
    assert!(!paths.contains_key("/v1/accounts/onboard/multisig"));
    for removed in [
        "AccountOnboardingRequest",
        "MultisigAccountOnboardingRequest",
        "AccountAliasRenewRequest",
        "AccountAliasAutoRenewRequest",
    ] {
        assert!(
            !component_schemas(&document).contains_key(removed),
            "removed schema {removed} must not be published"
        );
    }
    for required in [
        "AccountOnboardingPlanRequest",
        "AccountOnboardingPlanReceipt",
        "AccountOnboardingApplyRequest",
        "AccountOnboardingResponse",
    ] {
        assert!(component_schemas(&document).contains_key(required));
    }
}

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
        440,
        "the supported full Torii documentation profile must remain exactly 440 cataloged operations"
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
fn every_operation_uses_one_declared_top_level_tag() {
    let document = generate_spec();
    let declared: BTreeSet<_> = document
        .get("tags")
        .and_then(Value::as_array)
        .expect("top-level tags")
        .iter()
        .map(|tag| {
            tag.get("name")
                .and_then(Value::as_str)
                .expect("top-level tag name")
        })
        .collect();
    assert_eq!(
        declared.len(),
        document
            .get("tags")
            .and_then(Value::as_array)
            .expect("top-level tags")
            .len(),
        "top-level tag names must be unique"
    );

    let paths = openapi_paths(&document);
    for (path, path_item) in paths {
        let methods = path_item.as_object().expect("path item");
        for method in ["get", "post", "put", "patch", "delete"] {
            let Some(operation) = methods.get(method).and_then(Value::as_object) else {
                continue;
            };
            let tags = operation
                .get("tags")
                .and_then(Value::as_array)
                .unwrap_or_else(|| panic!("{method} {path} tags"));
            assert_eq!(tags.len(), 1, "{method} {path} must use exactly one tag");
            let tag = tags[0]
                .as_str()
                .unwrap_or_else(|| panic!("{method} {path} tag name"));
            assert!(
                declared.contains(tag),
                "{method} {path} uses undeclared tag {tag}"
            );
        }
    }
}
