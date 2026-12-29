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

    fn assert_opaque_token_schema(schema: &Map, context: &str) {
        assert_eq!(
            schema.get("type").and_then(Value::as_str),
            Some("string"),
            "{context} type"
        );
        assert_eq!(
            schema.get("minLength").and_then(Value::as_u64),
            Some(1),
            "{context} minimum length"
        );
        assert_eq!(
            schema.get("maxLength").and_then(Value::as_u64),
            Some(EVIDENCE_VIEWER_MAX_OPAQUE_TOKEN_BYTES_V1 as u64),
            "{context} maximum length"
        );
        assert_eq!(
            schema.get("pattern").and_then(Value::as_str),
            Some("^[!-~]+$"),
            "{context} printable-ASCII pattern"
        );
    }

    fn assert_nonzero_digest_schema(schema: &Map, context: &str) {
        assert_eq!(
            schema.get("type").and_then(Value::as_str),
            Some("string"),
            "{context} type"
        );
        assert_eq!(
            schema.get("minLength").and_then(Value::as_u64),
            Some(64),
            "{context} minimum length"
        );
        assert_eq!(
            schema.get("maxLength").and_then(Value::as_u64),
            Some(64),
            "{context} maximum length"
        );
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
        let success_response = operation
            .get("responses")
            .and_then(Value::as_object)
            .and_then(|responses| responses.get(success_status))
            .and_then(Value::as_object)
            .unwrap_or_else(|| {
                panic!(
                    "{method} {} {success_status} success response",
                    route.path()
                )
            });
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
fn sorafs_pin_register_openapi_is_caller_signed_transaction_transport() {
    let document = generate_spec();
    let operation = openapi_operation(&document, "/v1/sorafs/pin/register", "post");
    assert_eq!(
        operation_request_schema_ref(operation, "/v1/sorafs/pin/register"),
        "#/components/schemas/VersionedSignedTransactionJson"
    );
    assert_eq!(
        operation_response_schema_ref(operation, "202", "/v1/sorafs/pin/register"),
        "#/components/schemas/SorafsPinRegisterResponseV1"
    );
    let request_content = operation
        .get("requestBody")
        .and_then(Value::as_object)
        .and_then(|body| body.get("content"))
        .and_then(Value::as_object)
        .expect("pin-register request content");
    assert_eq!(
        request_content
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["application/json", "application/x-norito"])
    );
    assert_eq!(
        request_content
            .get("application/x-norito")
            .and_then(Value::as_object)
            .and_then(|media| media.get("schema"))
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("x-iroha-norito-schema"))
            .and_then(Value::as_str),
        Some("SignedTransaction")
    );
    let success_content = operation
        .get("responses")
        .and_then(Value::as_object)
        .and_then(|responses| responses.get("202"))
        .and_then(Value::as_object)
        .and_then(|response| response.get("content"))
        .and_then(Value::as_object)
        .expect("pin-register success content");
    assert_eq!(
        success_content
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["application/json"]
    );
    let description = operation
        .get("description")
        .and_then(Value::as_str)
        .expect("pin-register operation description");
    assert!(
        description.contains("caller-signed")
            && description.contains("exactly one native `RegisterPinManifest`")
            && description.contains("queues the original transaction unchanged")
            && description.contains("Submitted never means committed or finalized")
            && description.contains("not a finality, fee, custody, or pin-status receipt")
            && description.contains("never accepts or handles a private key"),
        "pin-register operation must document the signature-bound transport contract"
    );

    let schemas = component_schemas(&document);
    assert!(
        !schemas.contains_key("SorafsPinRegisterRequestV1"),
        "the secret-bearing pin-register request DTO must not remain in OpenAPI"
    );
    assert_strict_object_schema(
        schemas,
        "SorafsPinRegisterResponseV1",
        &["status", "tx_hash_hex", "manifest_digest_hex"],
        &[],
    );
    assert!(!schemas.contains_key("SorafsPinAliasV1"));
    assert!(!schemas.contains_key("SorafsPinSuccessorDigestV1"));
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
        let responses = operation
            .get("responses")
            .and_then(Value::as_object)
            .expect("hedging/billing responses");
        for (status, response) in responses {
            let headers = response
                .get("headers")
                .and_then(Value::as_object)
                .unwrap_or_else(|| panic!("{method} {path} HTTP {status} private headers"));
            assert_eq!(
                headers
                    .get("Cache-Control")
                    .and_then(Value::as_object)
                    .and_then(|header| header.get("schema"))
                    .and_then(Value::as_object)
                    .and_then(|schema| schema.get("const"))
                    .and_then(Value::as_str),
                Some("private, no-store")
            );
            assert_eq!(
                headers
                    .get("Vary")
                    .and_then(Value::as_object)
                    .and_then(|header| header.get("schema"))
                    .and_then(Value::as_object)
                    .and_then(|schema| schema.get("const"))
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

    let statement_content = openapi_operation(
        &document,
        "/v1/sorafs/billing/statements/{statement_id}",
        "get",
    )
    .get("responses")
    .and_then(Value::as_object)
    .and_then(|responses| responses.get("200"))
    .and_then(Value::as_object)
    .and_then(|response| response.get("content"))
    .and_then(Value::as_object)
    .expect("exact statement response content");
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
    let hedge_intent = schemas
        .get("HedgeIntentV1")
        .and_then(Value::as_object)
        .expect("hedge-intent schema");
    let required = hedge_intent
        .get("required")
        .and_then(Value::as_array)
        .expect("hedge-intent required fields");
    assert!(
        required
            .iter()
            .any(|field| field.as_str() == Some("network_id"))
    );
    assert!(
        !required
            .iter()
            .any(|field| field.as_str() == Some("chain_id"))
    );
    assert_eq!(
        hedge_intent
            .get("properties")
            .and_then(Value::as_object)
            .and_then(|properties| properties.get("network_id"))
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("$ref"))
            .and_then(Value::as_str),
        Some("#/components/schemas/NetworkId")
    );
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
