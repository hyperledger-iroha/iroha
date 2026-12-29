fn assert_sorafs_reputation_schema_contracts(document: &Value) {
    let schemas = component_schemas(document);

    for schema_name in [
        "SorafsReputationApiErrorV1",
        "SorafsReputationWeightsV1",
        "SorafsReputationProviderMetricsV1",
        "SorafsReputationDegradationFlagV1",
        "SorafsReputationProviderV1",
        "SorafsReputationSnapshotSummaryV1",
        "SorafsReputationMerkleProofV1",
        "SorafsReputationProviderResponseV1",
        "SorafsReputationWeightsResponseV1",
        "SorafsReputationSnapshotEventV1",
        "SorafsReputationEventsResponseV1",
        "SorafsReputationSseSnapshotFrameV1",
        "SorafsReputationSseLaggedFrameV1",
        "SorafsReputationWebSocketSnapshotFrameV1",
        "SorafsReputationWebSocketLaggedFrameV1",
    ] {
        let schema = schemas
            .get(schema_name)
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("missing reputation schema `{schema_name}`"));
        assert_eq!(
            schema.get("additionalProperties").and_then(Value::as_bool),
            Some(false),
            "{schema_name} must reject unknown fields"
        );
    }
    for (schema_name, expected) in [
        ("SorafsReputationAlphaBpsV1", 8_500_u64),
        ("SorafsReputationCurrentScoreWeightBpsV1", 7_000_u64),
    ] {
        let schema = schemas
            .get(schema_name)
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("missing reputation constant schema `{schema_name}`"));
        assert_eq!(
            schema.get("const").and_then(Value::as_u64),
            Some(expected),
            "{schema_name} must freeze the exact V1 constant"
        );
    }
    let provider_id = schemas
        .get("SorafsReputationProviderIdV1")
        .and_then(Value::as_object)
        .expect("reputation provider identifier schema");
    assert_eq!(
        provider_id.get("not"),
        Some(&norito::json!({ "enum": [".", ".."] })),
        "provider identifiers must exclude whole URL dot segments"
    );
    let security_schemes = document
        .get("components")
        .and_then(Value::as_object)
        .and_then(|components| components.get("securitySchemes"))
        .and_then(Value::as_object)
        .expect("canonical request security schemes");
    for (scheme, header) in [
        ("IrohaCanonicalAccount", "X-Iroha-Account"),
        ("IrohaCanonicalSignature", "X-Iroha-Signature"),
        ("IrohaCanonicalTimestampMs", "X-Iroha-Timestamp-Ms"),
        ("IrohaCanonicalNonce", "X-Iroha-Nonce"),
        ("IrohaCanonicalWitness", "X-Iroha-Witness"),
    ] {
        let definition = security_schemes
            .get(scheme)
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("missing `{scheme}` security scheme"));
        assert_eq!(
            definition.get("type").and_then(Value::as_str),
            Some("apiKey")
        );
        assert_eq!(definition.get("in").and_then(Value::as_str), Some("header"));
        assert_eq!(definition.get("name").and_then(Value::as_str), Some(header));
    }
}

fn assert_sorafs_reputation_route_contracts(document: &Value) {
    let canonical_auth_headers = [
        "X-Iroha-Account",
        "X-Iroha-Signature",
        "X-Iroha-Timestamp-Ms",
        "X-Iroha-Nonce",
        "X-Iroha-Witness",
    ];
    let route_contracts = [
        (
            "/v1/sorafs/reputation/latest",
            sorafs_routes::REPUTATION_LATEST_GET.stable_route_id(),
            &["limit"][..],
        ),
        (
            "/v1/sorafs/reputation/snapshots/{snapshot_id_hex}",
            sorafs_routes::REPUTATION_SNAPSHOT.stable_route_id(),
            &["limit"][..],
        ),
        (
            "/v1/sorafs/reputation/providers/{provider_id}",
            sorafs_routes::REPUTATION_PROVIDER.stable_route_id(),
            &[][..],
        ),
        (
            "/v1/sorafs/reputation/weights",
            sorafs_routes::REPUTATION_WEIGHTS.stable_route_id(),
            &[][..],
        ),
        (
            "/v1/sorafs/reputation/events",
            sorafs_routes::REPUTATION_EVENTS.stable_route_id(),
            &["since", "limit"][..],
        ),
        (
            "/v1/sorafs/reputation/events/stream",
            sorafs_routes::REPUTATION_EVENTS_STREAM.stable_route_id(),
            &["since", "limit"][..],
        ),
        (
            "/v1/sorafs/reputation/events/ws",
            sorafs_routes::REPUTATION_EVENTS_WEBSOCKET.stable_route_id(),
            &["since", "limit"][..],
        ),
    ];
    let mut operation_ids = BTreeSet::new();

    for (path, expected_operation_id, allowed_query_parameters) in route_contracts {
        let operation = openapi_operation(document, path, "get");
        let operation_id = operation
            .get("operationId")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("GET {path} operationId"));
        assert_eq!(
            operation_id, expected_operation_id,
            "GET {path} must bind the route-catalog stable id"
        );
        assert!(
            operation_ids.insert(operation_id),
            "reputation operationId `{operation_id}` must be unique"
        );
        assert_eq!(
            operation.get("security"),
            Some(&norito::json!([
                {
                    "IrohaCanonicalAccount": [],
                    "IrohaCanonicalSignature": [],
                    "IrohaCanonicalTimestampMs": [],
                    "IrohaCanonicalNonce": []
                },
                {
                    "IrohaCanonicalWitness": []
                }
            ])),
            "GET {path} must document exactly the signature quartet or witness"
        );
        assert_eq!(
            operation.get("x-iroha-canonical-auth-v1"),
            Some(&norito::json!({
                "exact_request_target": true,
                "body_hash_bound": true,
                "modes": [
                    {
                        "kind": "single_signature",
                        "required_headers": [
                            "X-Iroha-Account",
                            "X-Iroha-Signature",
                            "X-Iroha-Timestamp-Ms",
                            "X-Iroha-Nonce"
                        ],
                        "forbidden_headers": ["X-Iroha-Witness"]
                    },
                    {
                        "kind": "multisig_witness",
                        "required_headers": ["X-Iroha-Witness"],
                        "optional_headers": ["X-Iroha-Account"],
                        "forbidden_headers": [
                            "X-Iroha-Signature",
                            "X-Iroha-Timestamp-Ms",
                            "X-Iroha-Nonce"
                        ]
                    }
                ]
            })),
            "GET {path} canonical authentication contract"
        );
        let query_contract = operation
            .get("x-iroha-query-contract-v1")
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("GET {path} strict query contract"));
        assert_eq!(
            query_contract
                .get("maximum_raw_query_bytes")
                .and_then(Value::as_u64),
            Some(1_024),
            "GET {path} raw query bound"
        );
        let actual_allowed_query_parameters = query_contract
            .get("allowed_parameters")
            .and_then(Value::as_array)
            .expect("allowed query parameters")
            .iter()
            .map(|name| name.as_str().expect("query parameter name"))
            .collect::<Vec<_>>();
        assert_eq!(
            actual_allowed_query_parameters.as_slice(),
            allowed_query_parameters,
            "GET {path} exact query allowlist"
        );
        for key in [
            "require_key_value_form",
            "allow_empty_query",
            "allow_empty_segments",
            "allow_unknown_parameters",
            "allow_duplicate_parameters",
            "allow_percent_encoded_aliases",
        ] {
            let expected = key == "require_key_value_form";
            assert_eq!(
                query_contract.get(key).and_then(Value::as_bool),
                Some(expected),
                "GET {path} query rule `{key}`"
            );
        }
        let headers = operation_header_requirements(operation);
        for expected in canonical_auth_headers {
            assert!(
                headers
                    .iter()
                    .any(|(name, required)| name == expected && !required),
                "GET {path} must document canonical auth header `{expected}`"
            );
        }
        let responses = operation_responses(operation);
        for status in ["400", "401", "404", "405", "413", "500", "503"] {
            assert!(
                responses.contains_key(status),
                "GET {path} must document HTTP {status}"
            );
        }
        for status in ["400", "404", "405", "413", "500", "503"] {
            assert_eq!(
                operation_response_schema_ref(operation, status, path),
                "#/components/schemas/SorafsReputationApiErrorV1",
                "GET {path} HTTP {status} error schema"
            );
            let response_headers = response_headers(operation, status);
            for (header, expected_value) in [
                ("Cache-Control", "private, no-store"),
                (
                    "Vary",
                    "X-Iroha-Account, X-Iroha-Signature, X-Iroha-Timestamp-Ms, X-Iroha-Nonce, X-Iroha-Witness",
                ),
            ] {
                assert_eq!(
                    response_headers
                        .get(header)
                        .and_then(Value::as_object)
                        .and_then(|header| header.get("schema"))
                        .and_then(Value::as_object)
                        .and_then(|schema| schema.get("const"))
                        .and_then(Value::as_str),
                    Some(expected_value),
                    "GET {path} HTTP {status} {header}"
                );
            }
        }
        let unauthorized = operation_response(operation, "401");
        assert!(
            !unauthorized.contains_key("content"),
            "GET {path} 401 must document its deliberately empty body"
        );
        assert_eq!(
            unauthorized
                .get("headers")
                .and_then(Value::as_object)
                .and_then(|headers| headers.get("Cache-Control"))
                .and_then(Value::as_object)
                .and_then(|header| header.get("schema"))
                .and_then(Value::as_object)
                .and_then(|schema| schema.get("const"))
                .and_then(Value::as_str),
            Some("private, no-store"),
            "GET {path} 401 cache policy"
        );
        assert_eq!(
            responses.contains_key("426"),
            path.ends_with("/ws"),
            "only the WebSocket route documents upgrade-required"
        );
        if path.ends_with("/ws") {
            let upgrade_required = response_headers(operation, "426");
            assert_eq!(
                upgrade_required
                    .get("Cache-Control")
                    .and_then(Value::as_object)
                    .and_then(|header| header.get("schema"))
                    .and_then(Value::as_object)
                    .and_then(|schema| schema.get("const"))
                    .and_then(Value::as_str),
                Some("private, no-store")
            );
        }
    }
    assert_eq!(operation_ids.len(), route_contracts.len());
}

fn assert_sorafs_reputation_cache_contracts(document: &Value) {
    let typed_gets = [
        (
            "/v1/sorafs/reputation/latest",
            "#/components/schemas/SorafsReputationSnapshotSummaryV1",
        ),
        (
            "/v1/sorafs/reputation/snapshots/{snapshot_id_hex}",
            "#/components/schemas/SorafsReputationSnapshotSummaryV1",
        ),
        (
            "/v1/sorafs/reputation/providers/{provider_id}",
            "#/components/schemas/SorafsReputationProviderResponseV1",
        ),
        (
            "/v1/sorafs/reputation/weights",
            "#/components/schemas/SorafsReputationWeightsResponseV1",
        ),
        (
            "/v1/sorafs/reputation/events",
            "#/components/schemas/SorafsReputationEventsResponseV1",
        ),
    ];
    for (path, expected_schema) in typed_gets {
        let operation = openapi_operation(document, path, "get");
        assert_eq!(
            operation_response_schema_ref(operation, "200", path),
            expected_schema
        );
        let headers = operation_header_requirements(operation);
        assert!(
            headers
                .iter()
                .any(|(name, required)| name == "If-None-Match" && !required),
            "GET {path} must document the exact optional ETag validator"
        );
        let responses = operation_responses(operation);
        assert!(responses.contains_key("304"), "GET {path} conditional read");
        assert_eq!(
            response_header_schema(operation, "200", "Cache-Control")
                .get("const")
                .and_then(Value::as_str),
            Some("private, max-age=30, must-revalidate")
        );
        for status in ["200", "304"] {
            assert_eq!(
                response_header_schema(operation, status, "Vary")
                    .get("const")
                    .and_then(Value::as_str),
                Some(
                    "X-Iroha-Account, X-Iroha-Signature, X-Iroha-Timestamp-Ms, X-Iroha-Nonce, X-Iroha-Witness"
                ),
                "GET {path} HTTP {status} private representation variance"
            );
        }
    }
}

fn assert_sorafs_reputation_selector_and_stream_contracts(document: &Value) {
    let schemas = component_schemas(document);
    for path in [
        "/v1/sorafs/reputation/latest",
        "/v1/sorafs/reputation/snapshots/{snapshot_id_hex}",
        "/v1/sorafs/reputation/events",
        "/v1/sorafs/reputation/events/stream",
        "/v1/sorafs/reputation/events/ws",
    ] {
        let operation = openapi_operation(document, path, "get");
        let limit_parameter = operation
            .get("parameters")
            .and_then(Value::as_array)
            .and_then(|parameters| {
                parameters.iter().find(|parameter| {
                    parameter.get("name").and_then(Value::as_str) == Some("limit")
                })
            })
            .unwrap_or_else(|| panic!("GET {path} bounded limit parameter"));
        let limit = limit_parameter
            .get("schema")
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("GET {path} bounded limit parameter"));
        assert_eq!(limit.get("minimum").and_then(Value::as_u64), Some(1));
        assert_eq!(limit.get("maximum").and_then(Value::as_u64), Some(500));
        assert_eq!(
            limit_parameter.get("x-iroha-canonical-unsigned-decimal-v1"),
            Some(&norito::json!({
                "allow_zero": false,
                "allow_sign": false,
                "allow_leading_zero": false,
                "allow_percent_encoding": false
            })),
            "GET {path} canonical limit encoding"
        );
    }
    for path in [
        "/v1/sorafs/reputation/events",
        "/v1/sorafs/reputation/events/stream",
        "/v1/sorafs/reputation/events/ws",
    ] {
        let operation = openapi_operation(document, path, "get");
        let since_parameter = operation
            .get("parameters")
            .and_then(Value::as_array)
            .and_then(|parameters| {
                parameters.iter().find(|parameter| {
                    parameter.get("name").and_then(Value::as_str) == Some("since")
                })
            })
            .unwrap_or_else(|| panic!("GET {path} bounded since parameter"));
        let since = since_parameter
            .get("schema")
            .and_then(Value::as_object)
            .expect("since schema");
        assert_eq!(since.get("minimum").and_then(Value::as_u64), Some(0));
        assert_eq!(since.get("maximum").and_then(Value::as_u64), Some(u64::MAX));
        assert_eq!(
            since_parameter.get("x-iroha-canonical-unsigned-decimal-v1"),
            Some(&norito::json!({
                "allow_zero": true,
                "allow_sign": false,
                "allow_leading_zero": false,
                "allow_percent_encoding": false
            })),
            "GET {path} canonical since encoding"
        );
    }

    let proof = schemas
        .get("SorafsReputationMerkleProofV1")
        .and_then(Value::as_object)
        .expect("reputation proof schema");
    assert!(
        proof
            .get("required")
            .and_then(Value::as_array)
            .is_some_and(|required| required
                .iter()
                .any(|name| name.as_str() == Some("leaf_count")))
    );
    assert_eq!(
        proof
            .get("properties")
            .and_then(Value::as_object)
            .and_then(|properties| properties.get("siblings_hex"))
            .and_then(Value::as_object)
            .and_then(|siblings| siblings.get("maxItems"))
            .and_then(Value::as_u64),
        Some(16)
    );
    let provider_degradation_flags = schemas
        .get("SorafsReputationProviderV1")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .and_then(|properties| properties.get("degradation_flags"))
        .and_then(Value::as_object)
        .expect("provider degradation flag array");
    assert_eq!(
        provider_degradation_flags
            .get("maxItems")
            .and_then(Value::as_u64),
        Some(sorafs_manifest::MAX_REPUTATION_DEGRADATION_FLAGS as u64)
    );
    assert_eq!(
        provider_degradation_flags
            .get("uniqueItems")
            .and_then(Value::as_bool),
        Some(true)
    );
    for schema_name in [
        "SorafsReputationSnapshotSummaryV1",
        "SorafsReputationWeightsResponseV1",
    ] {
        let properties = schemas
            .get(schema_name)
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("properties"))
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{schema_name} properties"));
        assert_eq!(
            properties
                .get("alpha_bps")
                .and_then(Value::as_object)
                .and_then(|schema| schema.get("$ref"))
                .and_then(Value::as_str),
            Some("#/components/schemas/SorafsReputationAlphaBpsV1")
        );
        assert_eq!(
            properties
                .get("current_score_weight_bps")
                .and_then(Value::as_object)
                .and_then(|schema| schema.get("$ref"))
                .and_then(Value::as_str),
            Some("#/components/schemas/SorafsReputationCurrentScoreWeightBpsV1")
        );
    }

    let sse = openapi_operation(document, "/v1/sorafs/reputation/events/stream", "get");
    assert!(
        openapi_operation(document, "/v1/sorafs/reputation/events", "get")
            .get("description")
            .and_then(Value::as_str)
            .is_some_and(|description| description.contains("must resynchronize")),
        "event-page retention gaps must require snapshot resynchronization"
    );
    assert!(
        sse.get("description")
            .and_then(Value::as_str)
            .is_some_and(|description| {
                description.contains("before returning HTTP 200")
                    && description.contains("`Last-Event-ID`")
                    && description.contains("terminates the SSE connection")
            }),
        "SSE must document initial prevalidation and live failure termination"
    );
    assert_eq!(
        sse.get("x-iroha-forbidden-request-headers-v1"),
        Some(&norito::json!(["Last-Event-ID"])),
        "SSE resume aliases must remain rejected by the public contract"
    );
    assert_eq!(
        sse.get("responses")
            .and_then(Value::as_object)
            .and_then(|responses| responses.get("200"))
            .and_then(Value::as_object)
            .and_then(|response| response.get("content"))
            .and_then(Value::as_object)
            .and_then(|content| content.get("text/event-stream"))
            .and_then(Value::as_object)
            .and_then(|media| media.get("x-iroha-sse-frame-schema"))
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("$ref"))
            .and_then(Value::as_str),
        Some("#/components/schemas/SorafsReputationSseFrameV1")
    );
    let websocket = openapi_operation(document, "/v1/sorafs/reputation/events/ws", "get");
    assert!(
        websocket
            .get("description")
            .and_then(Value::as_str)
            .is_some_and(|description| {
                description.contains("before accepting the upgrade")
                    && description.contains("status 1011")
            }),
        "WebSocket must document initial prevalidation and live failure closure"
    );
    assert_eq!(
        websocket
            .get("x-iroha-websocket-text-frame-schema")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("$ref"))
            .and_then(Value::as_str),
        Some("#/components/schemas/SorafsReputationWebSocketFrameV1")
    );
    assert_eq!(
        operation_response_schema_ref(websocket, "426", "reputation WebSocket"),
        "#/components/schemas/SorafsReputationApiErrorV1"
    );
}

#[test]
fn generated_spec_documents_strict_typed_offline_request_schemas_and_states() {
    let doc = generate_spec();
    let schemas = component_schemas(&doc);
    for (schema_name, norito_schema_name, expected_properties) in [
        (
            "OfflineTopUpRequest",
            iroha_torii_shared::offline_api::OFFLINE_TOP_UP_REQUEST_SCHEMA_NAME,
            BTreeSet::from([
                "amount",
                "artifact_binding",
                "asset",
                "authorization",
                "current_note",
                "operation_id",
                "shield_evidence",
                "version",
            ]),
        ),
        (
            "OfflineRedeemRequest",
            iroha_torii_shared::offline_api::OFFLINE_REDEEM_REQUEST_SCHEMA_NAME,
            BTreeSet::from([
                "amount",
                "authorization",
                "block_height",
                "bundle",
                "offline_change",
                "operation_id",
                "recipient",
                "redeem_proof",
                "redemption",
                "version",
            ]),
        ),
    ] {
        let schema = schemas
            .get(schema_name)
            .and_then(Value::as_object)
            .expect("direct offline request schema");
        assert_eq!(
            schema.get("additionalProperties").and_then(Value::as_bool),
            Some(false),
            "typed request JSON must reject unknown fields"
        );
        assert_eq!(schema.get("type").and_then(Value::as_str), Some("object"));
        assert!(
            !schema.contains_key("oneOf") && !schema.contains_key("anyOf"),
            "a direct typed request must not become an alternate union"
        );
        assert!(!schema.contains_key("x-iroha-norito-type"));
        assert_eq!(
            schema.get("x-iroha-norito-schema").and_then(Value::as_str),
            Some(norito_schema_name)
        );
        let properties = schema
            .get("properties")
            .and_then(Value::as_object)
            .expect("typed offline request properties");
        assert_eq!(
            map_key_set(properties),
            expected_properties,
            "typed request properties must match the exact first-release inventory"
        );
    }
    assert_eq!(
        component_required(schemas, "OfflineTopUpRequest"),
        [
            "version",
            "asset",
            "amount",
            "current_note",
            "shield_evidence",
            "artifact_binding",
            "operation_id",
            "authorization",
        ],
        "top-up transport fields must exactly match the authoritative V4 request"
    );
    assert_eq!(
        component_required(schemas, "OfflineRedeemRequest"),
        [
            "version",
            "bundle",
            "recipient",
            "amount",
            "redeem_proof",
            "redemption",
            "block_height",
            "operation_id",
            "authorization",
        ],
        "redeem transport fields must exactly match the authoritative V4 request"
    );
    assert_eq!(
        nullable_property_ref(schemas, "OfflineRedeemRequest", "offline_change"),
        "#/components/schemas/OfflineRedeemChangeBranch"
    );
    assert_eq!(
        component_required(schemas, "OfflinePeerSplitTransition"),
        [
            "binding_digest",
            "branch",
            "recipient_request_digest",
            "operation_id",
            "parent_max_proof_step_count",
            "parent_max_peer_hop_count",
        ],
        "each recursive output statement must select its split branch"
    );
    assert_eq!(
        component_required(schemas, "OfflineRedemptionChangeTransition"),
        [
            "binding_digest",
            "parent_bundle_digest",
            "operation_id",
            "parent_proof_step_count",
            "parent_peer_hop_count",
        ]
    );
    assert_eq!(
        component_required(schemas, "OfflineSpendStatement"),
        [
            "chain_id",
            "asset",
            "asset_scale",
            "final_root",
            "next_zero_leaf_index",
            "topup_anchor_refs",
            "proof_step_count",
            "peer_hop_count",
            "current_note",
            "branch_claims",
            "artifact_binding",
            "verifier_key_id",
        ],
        "the proof statement must contain the complete spendable public state"
    );
    assert_eq!(
        component_required(schemas, "OfflineSpendBundle"),
        ["statement", "operation", "recursive_proof"],
        "an ABI-21 spendable bundle must carry its statement and exact operation row"
    );
    for (owner, forbidden) in [
        ("OfflinePeerSplitTransition", "parent_branch_claim_digest"),
        (
            "OfflineRedemptionChangeTransition",
            "parent_branch_claim_digest",
        ),
        ("OfflineSpendStatement", "input_root"),
        ("OfflineSpendBundle", "branch"),
        ("OfflineSpendBundle", "current_note"),
        ("OfflineSpendBundle", "branch_claims"),
    ] {
        assert!(
            !schemas[owner]["properties"]
                .as_object()
                .is_some_and(|properties| properties.contains_key(forbidden)),
            "{owner}.{forbidden} is not part of the first-release wire contract"
        );
    }
    for (owner, property, expected) in [
        (
            "OfflinePeerSplitTransition",
            "parent_max_proof_step_count",
            (1, 127),
        ),
        (
            "OfflinePeerSplitTransition",
            "parent_max_peer_hop_count",
            (0, 7),
        ),
        (
            "OfflineRedemptionChangeTransition",
            "parent_proof_step_count",
            (1, 127),
        ),
        (
            "OfflineRedemptionChangeTransition",
            "parent_peer_hop_count",
            (0, 8),
        ),
        ("OfflineSpendStatement", "proof_step_count", (1, 128)),
        ("OfflineSpendStatement", "peer_hop_count", (0, 8)),
        (
            "OfflineSpendStatement",
            "next_zero_leaf_index",
            (
                0,
                iroha_data_model::offline::KAGEMUSHA_TOPUP_SHIELD_TREE_CAPACITY_V2 as u64 - 1,
            ),
        ),
        (
            "OfflineRedemptionIntent",
            "parent_proof_step_count",
            (1, 128),
        ),
        ("OfflineRedemptionIntent", "parent_peer_hop_count", (0, 8)),
        ("OfflineBranchPath", "depth", (0, 64)),
        ("OfflineReadiness", "required_bridge_abi_version", (21, 21)),
        ("OfflineReadiness", "max_hops", (8, 8)),
        (
            "OfflineAuthenticatedArtifactSet",
            "max_proof_bytes",
            (1, 16 * 1024 * 1024),
        ),
        ("OfflineAuthenticatedArtifactSet", "asset_scale", (0, 28)),
    ] {
        assert_eq!(
            property_integer_bounds(schemas, owner, property),
            expected,
            "{owner}.{property} must expose the exact recursive-spend bound"
        );
    }
    for (owner, property) in [
        ("OfflineSpendStatement", "topup_anchor_refs"),
        ("OfflineSpendStatement", "branch_claims"),
        ("OfflineRedemptionIntent", "parent_topup_anchor_refs"),
        ("OfflineRedemptionIntent", "parent_branch_claims"),
        ("OfflineRedeemChangeBranch", "branch_claims"),
    ] {
        assert_eq!(
            property_array_bounds(schemas, owner, property),
            (1, 2),
            "{owner}.{property} must expose the one-or-two-input bound"
        );
    }
    let readiness = schemas
        .get("OfflineReadiness")
        .and_then(Value::as_object)
        .expect("offline readiness schema");
    assert_eq!(
        readiness
            .get("additionalProperties")
            .and_then(Value::as_bool),
        Some(false),
        "readiness rejects unknown members"
    );
    assert_eq!(
        component_required(schemas, "OfflineReadiness"),
        [
            "cash_handoff_capability",
            "required_bridge_abi_version",
            "max_hops",
            "asset_definition_id",
            "asset_scale",
            "evaluated_block_height",
            "evaluated_block_hash",
            "active_transfer_verifier",
            "active_topup_shield_verifier",
            "active_unshield_verifier",
            "active_recursive_step_eq_verifier",
            "active_recursive_step_ep_verifier",
            "artifact_set",
            "proof_backend_available",
            "recursive_lineage_supported",
            "ready",
            "blockers",
        ]
    );
    assert_eq!(
        nullable_property_ref(schemas, "OfflineReadiness", "active_transfer_verifier"),
        "#/components/schemas/OfflineActiveTransferVerifier"
    );
    assert_eq!(
        nullable_property_ref(schemas, "OfflineReadiness", "active_topup_shield_verifier"),
        "#/components/schemas/OfflineActiveTopUpShieldVerifier"
    );
    for field in [
        "active_unshield_verifier",
        "active_recursive_step_eq_verifier",
        "active_recursive_step_ep_verifier",
    ] {
        assert_eq!(
            nullable_property_ref(schemas, "OfflineReadiness", field),
            "#/components/schemas/OfflineActiveTransferVerifier"
        );
    }
    assert_eq!(
        nullable_property_ref(schemas, "OfflineReadiness", "artifact_set"),
        "#/components/schemas/OfflineAuthenticatedArtifactSet"
    );
    assert_eq!(
        component_required(schemas, "OfflineAuthenticatedArtifactSet"),
        [
            "generation",
            "manifest_sha256",
            "release_policy_sha256",
            "release_attestation_sha256",
            "activation_height",
            "withdrawal_height",
            "max_proof_bytes",
            "asset_scale",
        ]
    );
    let artifact_set = schemas
        .get("OfflineAuthenticatedArtifactSet")
        .and_then(Value::as_object)
        .expect("authenticated artifact-set schema");
    assert_eq!(
        artifact_set
            .get("additionalProperties")
            .and_then(Value::as_bool),
        Some(false)
    );
    let artifact_properties = component_properties(schemas, "OfflineAuthenticatedArtifactSet");
    let generation = artifact_properties
        .get("generation")
        .and_then(Value::as_object)
        .expect("artifact generation schema");
    assert_eq!(generation.get("minLength").and_then(Value::as_u64), Some(1));
    assert_eq!(
        generation.get("maxLength").and_then(Value::as_u64),
        Some(128)
    );
    assert_eq!(
        generation.get("pattern").and_then(Value::as_str),
        Some(
            "^(?!(?:[Cc][Oo][Nn]|[Pp][Rr][Nn]|[Aa][Uu][Xx]|[Nn][Uu][Ll]|[Cc][Oo][Mm][1-9]|[Ll][Pp][Tt][1-9])(?:\\.|$))[A-Za-z0-9](?:[A-Za-z0-9._-]{0,126}[A-Za-z0-9])?$"
        )
    );
    for digest in [
        "manifest_sha256",
        "release_policy_sha256",
        "release_attestation_sha256",
    ] {
        let digest_schema = artifact_properties
            .get(digest)
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{digest} schema"));
        assert_eq!(
            digest_schema.get("minLength").and_then(Value::as_u64),
            Some(64)
        );
        assert_eq!(
            digest_schema.get("maxLength").and_then(Value::as_u64),
            Some(64)
        );
        assert_eq!(
            digest_schema.get("pattern").and_then(Value::as_str),
            Some("^[0-9a-f]{64}$")
        );
        assert_eq!(
            digest_schema["not"]["const"].as_str(),
            Some("0000000000000000000000000000000000000000000000000000000000000000")
        );
    }
    assert!(
        artifact_set["description"]
            .as_str()
            .is_some_and(|description| description.contains("distinct artifacts"))
    );
    for (height, minimum) in [("activation_height", 1), ("withdrawal_height", 2)] {
        let height_schema = artifact_properties
            .get(height)
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{height} schema"));
        assert_eq!(
            height_schema.get("format").and_then(Value::as_str),
            Some("uint64")
        );
        assert_eq!(
            height_schema.get("minimum").and_then(Value::as_u64),
            Some(minimum)
        );
    }
    assert!(
        artifact_properties["withdrawal_height"]["description"]
            .as_str()
            .is_some_and(|description| description.contains("strictly greater"))
    );
    let readiness_properties = component_properties(schemas, "OfflineReadiness");
    for property in ["recursive_lineage_supported", "ready"] {
        assert_eq!(
            readiness_properties[property]["type"].as_str(),
            Some("boolean"),
            "{property} must expose the evaluated exact-release result"
        );
        assert!(
            readiness_properties[property].get("const").is_none(),
            "{property} must not be frozen independently of exact-release blockers"
        );
    }
    assert!(
        readiness_properties["blockers"].get("minItems").is_none(),
        "ready responses must admit an empty blocker list"
    );
    for property in [
        "required_bridge_abi_version",
        "active_recursive_step_eq_verifier",
        "active_recursive_step_ep_verifier",
        "artifact_set",
        "proof_backend_available",
    ] {
        assert!(
            readiness_properties[property]["description"]
                .as_str()
                .is_some_and(|description| description.contains("ABI-21 V4")),
            "{property} must describe the active ABI-21 V4 readiness contract"
        );
    }
    let readiness_scale = readiness
        .get("properties")
        .and_then(Value::as_object)
        .and_then(|properties| properties.get("asset_scale"))
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("anyOf"))
        .and_then(Value::as_array)
        .and_then(|variants| variants.first())
        .and_then(Value::as_object)
        .expect("nullable readiness asset scale");
    assert_eq!(
        readiness_scale.get("format").and_then(Value::as_str),
        Some("uint32")
    );
    assert!(
        !readiness_scale.contains_key("maximum"),
        "an unsupported live scale must remain decodable with its blocker"
    );
    assert_eq!(
        component_required(schemas, "OfflineActiveTransferVerifier"),
        [
            "id",
            "version",
            "circuit_id",
            "commitment",
            "public_inputs_schema_hash",
            "max_proof_bytes",
            "activation_height",
            "withdrawal_height",
        ]
    );
    assert_eq!(
        property_ref(schemas, "OfflineActiveTransferVerifier", "id"),
        "#/components/schemas/OfflineVerifyingKeyId"
    );
    let verifier_properties = component_properties(schemas, "OfflineActiveTransferVerifier");
    assert_eq!(
        verifier_properties["version"]["minimum"].as_u64(),
        Some(1),
        "active verifier versions must be positive"
    );
    for field in ["commitment", "public_inputs_schema_hash"] {
        assert_eq!(
            verifier_properties[field]["pattern"].as_str(),
            Some("^[0-9a-f]{64}$")
        );
        assert_eq!(
            verifier_properties[field]["not"]["const"].as_str(),
            Some("0000000000000000000000000000000000000000000000000000000000000000"),
            "{field} must exclude the all-zero binding"
        );
    }
    let blocker_code = schemas
        .get("OfflineReadinessBlocker")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .and_then(|properties| properties.get("code"))
        .and_then(Value::as_object)
        .expect("offline readiness blocker code schema");
    assert_eq!(
        blocker_code.get("minLength").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        blocker_code.get("maxLength").and_then(Value::as_u64),
        Some(64)
    );
    assert_eq!(
        blocker_code.get("pattern").and_then(Value::as_str),
        Some("^[a-z0-9][a-z0-9_]{0,63}$")
    );
    let blocker_message = schemas
        .get("OfflineReadinessBlocker")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .and_then(|properties| properties.get("message"))
        .and_then(Value::as_object)
        .expect("offline readiness blocker message schema");
    assert_eq!(
        blocker_message.get("maxLength").and_then(Value::as_u64),
        Some(1024)
    );
    let readiness_asset = readiness
        .get("properties")
        .and_then(Value::as_object)
        .and_then(|properties| properties.get("asset_definition_id"))
        .and_then(Value::as_object)
        .expect("offline readiness canonical asset schema");
    assert_eq!(
        readiness_asset.get("pattern").and_then(Value::as_str),
        Some("^[1-9A-HJ-NP-Za-km-z]{28}$")
    );
    assert!(schemas.contains_key("OfflineOperationReference"));
    let status = schemas
        .get("OfflineOperationStatus")
        .and_then(Value::as_object)
        .expect("offline operation status schema");
    assert_eq!(
        status.get("oneOf").and_then(Value::as_array).map(Vec::len),
        Some(3)
    );
}

#[test]
fn generated_spec_offline_roots_and_json_adapters_are_exact() {
    let doc = generate_spec();
    let schemas = component_schemas(&doc);

    assert_eq!(
        component_required(schemas, "OfflineTopUpRequest"),
        [
            "version",
            "asset",
            "amount",
            "current_note",
            "shield_evidence",
            "artifact_binding",
            "operation_id",
            "authorization",
        ]
    );
    assert_eq!(
        property_ref(schemas, "OfflineTopUpRequest", "current_note"),
        "#/components/schemas/OfflineSpendableNoteDescriptor"
    );
    assert_eq!(
        property_ref(schemas, "OfflineTopUpRequest", "shield_evidence"),
        "#/components/schemas/OfflineTopUpShieldEvidence"
    );
    assert_eq!(
        property_ref(schemas, "OfflineTopUpRequest", "artifact_binding"),
        "#/components/schemas/OfflineArtifactBinding"
    );
    assert_eq!(
        property_ref(schemas, "OfflineTopUpRequest", "authorization"),
        "#/components/schemas/OfflineRequestAuthorization"
    );

    assert_eq!(
        component_required(schemas, "OfflineRedeemRequest"),
        [
            "version",
            "bundle",
            "recipient",
            "amount",
            "redeem_proof",
            "redemption",
            "block_height",
            "operation_id",
            "authorization",
        ]
    );
    assert_eq!(
        property_integer_bounds(schemas, "OfflineTopUpRequest", "version"),
        (4, 4)
    );
    assert_eq!(
        property_integer_bounds(schemas, "OfflineRedeemRequest", "version"),
        (4, 4)
    );
    assert_eq!(
        component_required(schemas, "OfflineArtifactBinding"),
        ["version", "generation", "manifest_sha256"]
    );
    assert_eq!(
        property_integer_bounds(schemas, "OfflineArtifactBinding", "version"),
        (4, 4)
    );
    assert_eq!(
        component_required(schemas, "OfflineSpendBundle"),
        ["statement", "operation", "recursive_proof"]
    );
    assert_eq!(
        property_ref(schemas, "OfflineSpendBundle", "operation"),
        "#/components/schemas/OfflineRecursiveOperationVector"
    );
    assert_eq!(
        component_required(schemas, "OfflineSpendProof"),
        [
            "verifier_key_id",
            "public_statement_digest",
            "proof_envelope",
        ]
    );
    assert_eq!(
        property_ref(schemas, "OfflineSpendProof", "proof_envelope"),
        "#/components/schemas/OfflinePastaCycleProofEnvelope"
    );
    assert_eq!(
        property_array_bounds(schemas, "OfflineRecursiveOperationVector", "limbs"),
        (
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_OPERATION_LIMBS_V4 as u64,
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_OPERATION_LIMBS_V4 as u64,
        )
    );
    assert_eq!(
        property_array_bounds(schemas, "OfflineRecursiveStateBoundary", "state_limbs"),
        (
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_STATE_VECTOR_LIMBS_V2 as u64,
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_STATE_VECTOR_LIMBS_V2 as u64,
        )
    );
    assert_eq!(
        property_integer_bounds(schemas, "OfflineRecursiveStateBoundary", "layout_version",),
        (
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_STATE_BOUNDARY_VERSION_V2 as u64,
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_STATE_BOUNDARY_VERSION_V2 as u64,
        )
    );
    for (property, component) in [
        ("bundle", "OfflineSpendBundle"),
        ("redeem_proof", "OfflineProofAttachment"),
        ("redemption", "OfflineRedemptionIntent"),
        ("authorization", "OfflineRequestAuthorization"),
    ] {
        let expected = format!("#/components/schemas/{component}");
        assert_eq!(
            property_ref(schemas, "OfflineRedeemRequest", property),
            expected.as_str()
        );
    }
    assert_eq!(
        nullable_property_ref(schemas, "OfflineRedeemRequest", "offline_change"),
        "#/components/schemas/OfflineRedeemChangeBranch"
    );
    assert_eq!(
        property_ref(schemas, "OfflineTopUpResult", "anchor"),
        "#/components/schemas/OfflineTopUpAnchor"
    );
    assert_eq!(
        component_required(schemas, "OfflineTopUpResult"),
        [
            "transaction_hash",
            "finalized_block_height",
            "server_time_ms",
            "anchor",
            "finality_proof",
        ]
    );
    assert_eq!(
        property_ref(schemas, "OfflineTopUpResult", "finality_proof"),
        "#/components/schemas/OfflineTopUpFinalityProof"
    );
    assert_eq!(
        property_ref(schemas, "OfflineTopUpFinalityProof", "anchor"),
        "#/components/schemas/OfflineTopUpAnchorRef"
    );
    assert_eq!(
        property_ref(schemas, "OfflineTopUpFinalityProof", "commit_qc"),
        "#/components/schemas/OfflineTopUpFinalityCompactQc"
    );
    assert_eq!(
        property_ref(schemas, "OfflineTopUpFinalityProof", "anchor_path"),
        "#/components/schemas/OfflineTopUpAnchorMerkleProof"
    );
    assert_eq!(
        component_properties(schemas, "OfflineTopUpFinalityProof")
            .get("version")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("enum"))
            .and_then(Value::as_array)
            .and_then(|values| values.first())
            .and_then(Value::as_u64),
        Some(u64::from(
            iroha_data_model::offline::KAGEMUSHA_TOPUP_FINALITY_PROOF_VERSION_V2
        ))
    );

    assert_eq!(
        property_integer_bounds(schemas, "OfflineTopUpAnchor", "version"),
        (4, 4)
    );
    let top_up_anchor = component_properties(schemas, "OfflineTopUpAnchor");
    assert_eq!(
        property_ref(schemas, "OfflineTopUpAnchor", "artifact_binding"),
        "#/components/schemas/OfflineArtifactBinding"
    );
    assert_eq!(
        top_up_anchor
            .get("finalized_height")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("minimum"))
            .and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        top_up_anchor
            .get("asset_scale")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("maximum"))
            .and_then(Value::as_u64),
        Some(28)
    );
    assert_eq!(
        component_required(schemas, "OfflineTopUpAnchor"),
        [
            "version",
            "chain_id",
            "payer",
            "asset",
            "asset_scale",
            "amount",
            "initial_root",
            "finalized_root",
            "shield_leaf_index",
            "current_note",
            "topup_operation_id",
            "shield_verifier_id",
            "shield_verifier_commitment",
            "artifact_binding",
            "finalized_height",
            "finalized_tx_hash",
            "anchor_digest",
        ],
        "top-up anchor must expose the authoritative shield-bound V4 shape"
    );
    assert!(
        !top_up_anchor.contains_key("topup_anchor_nullifiers"),
        "the retired aggregate nullifier list must not reappear beside the typed current note"
    );
    assert_eq!(
        top_up_anchor
            .get("shield_leaf_index")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("maximum"))
            .and_then(Value::as_u64),
        Some(65_535)
    );
    assert_eq!(
        property_ref(schemas, "OfflineTopUpAnchor", "shield_verifier_id"),
        "#/components/schemas/OfflineVerifyingKeyId"
    );
    assert_eq!(
        property_ref(schemas, "OfflineTopUpAnchor", "shield_verifier_commitment"),
        "#/components/schemas/OfflineFixed32Bytes"
    );
    assert_eq!(
        component_properties(schemas, "OfflineScaledAmount")
            .get("scale")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("maximum"))
            .and_then(Value::as_u64),
        Some(28)
    );
    for component in ["OfflineTopUpResult", "OfflineRedeemResult"] {
        let properties = component_properties(schemas, component);
        for field in ["finalized_block_height", "server_time_ms"] {
            assert_eq!(
                properties
                    .get(field)
                    .and_then(Value::as_object)
                    .and_then(|schema| schema.get("minimum"))
                    .and_then(Value::as_u64),
                Some(1),
                "{component}.{field} must exclude fabricated zero finality metadata"
            );
        }
    }

    assert_eq!(
        property_ref(schemas, "OfflineOpaqueProof", "bytes"),
        "#/components/schemas/OfflineByteArray"
    );
    assert_eq!(
        schemas
            .get("OfflineBase64Bytes")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("pattern"))
            .and_then(Value::as_str),
        Some("^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$")
    );
    assert_eq!(
        property_ref(schemas, "OfflineBranchClaim", "transition_tags"),
        "#/components/schemas/OfflineBase64Bytes"
    );
    let audit_path = component_properties(schemas, "OfflineMerkleProof")
        .get("audit_path")
        .and_then(Value::as_object)
        .expect("lane merkle audit_path schema");
    assert_eq!(audit_path.get("minItems").and_then(Value::as_u64), Some(1));
    assert_eq!(
        audit_path.get("maxItems").and_then(Value::as_u64),
        Some(255)
    );
    assert_eq!(
        schemas
            .get("OfflineFixed8Bytes")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("minItems"))
            .and_then(Value::as_u64),
        Some(8)
    );
    assert_eq!(
        schemas
            .get("OfflineFixed8Bytes")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("maxItems"))
            .and_then(Value::as_u64),
        Some(8)
    );
    assert_eq!(
        schemas
            .get("OfflineLaneCommitmentId")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("minItems"))
            .and_then(Value::as_u64),
        Some(1),
        "one-field tuple IDs must remain one-element JSON arrays"
    );

    for (component, tag, variants) in
        [("OfflineSpendBranch", "branch", vec!["recipient", "change"])]
    {
        assert_eq!(component_required(schemas, component), [tag]);
        let properties = component_properties(schemas, component);
        assert_eq!(
            properties
                .get(tag)
                .and_then(Value::as_object)
                .and_then(|schema| schema.get("enum"))
                .and_then(Value::as_array)
                .map(|values| values
                    .iter()
                    .map(|value| value.as_str().expect("tag value"))
                    .collect::<Vec<_>>()),
            Some(variants)
        );
        assert_eq!(
            properties
                .get("value")
                .and_then(Value::as_object)
                .and_then(|schema| schema.get("type"))
                .and_then(Value::as_str),
            Some("null")
        );
    }

    for (component, tag, content, expected_variants) in [
        (
            "OfflineSpendTransition",
            "transition",
            "value",
            vec!["peer_split", "redemption_change"],
        ),
        (
            "OfflineLanePrivacyWitness",
            "kind",
            "payload",
            vec!["merkle"],
        ),
    ] {
        let schema = schemas
            .get(component)
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{component} schema"));
        assert_eq!(
            schema
                .get("discriminator")
                .and_then(Value::as_object)
                .and_then(|value| value.get("propertyName"))
                .and_then(Value::as_str),
            Some(tag)
        );
        let envelopes = schema
            .get("oneOf")
            .and_then(Value::as_array)
            .expect("tagged enum envelopes");
        assert_eq!(envelopes.len(), expected_variants.len());
        for (envelope, expected_variant) in envelopes.iter().zip(expected_variants) {
            let envelope = envelope.as_object().expect("tagged enum envelope");
            assert_eq!(
                envelope
                    .get("required")
                    .and_then(Value::as_array)
                    .map(|fields| fields
                        .iter()
                        .map(|field| field.as_str().expect("required field"))
                        .collect::<Vec<_>>()),
                Some(vec![tag, content])
            );
            assert_eq!(
                envelope
                    .get("properties")
                    .and_then(Value::as_object)
                    .and_then(|properties| properties.get(tag))
                    .and_then(Value::as_object)
                    .and_then(|tag_schema| tag_schema.get("enum"))
                    .and_then(Value::as_array)
                    .and_then(|values| values.first())
                    .and_then(Value::as_str),
                Some(expected_variant)
            );
        }
    }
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
        norito::json::to_value(&LaneCommitmentId::new(7)).expect("serialize lane commitment id"),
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
fn generated_spec_matches_offline_negotiation_and_operation_lifecycle() {
    let doc = generate_spec();
    let paths = openapi_paths(&doc);
    for (path, method) in [
        ("/v1/offline/readiness", "get"),
        ("/v1/offline/receiver-lineage", "post"),
        ("/v1/offline/top-up", "post"),
        ("/v1/offline/redeem", "post"),
        ("/v1/offline/operations/{operation_id}", "get"),
    ] {
        let operation = openapi_operation(&doc, path, method);
        let responses = operation_responses(operation);
        let unauthorized = operation_response(operation, "401");
        let challenge = unauthorized
            .get("headers")
            .and_then(Value::as_object)
            .and_then(|headers| headers.get("WWW-Authenticate"))
            .and_then(Value::as_object)
            .and_then(|header| header.get("schema"))
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("example"))
            .and_then(Value::as_str);
        assert_eq!(challenge, Some("IrohaApiToken realm=\"torii\""));
        let schema_ref = schema_ref(response_media_schema(operation, "406", "application/json"));
        assert_eq!(schema_ref, Some("#/components/schemas/ErrorEnvelope"));

        for status in ["429", "503"] {
            let headers = responses
                .get(status)
                .and_then(Value::as_object)
                .and_then(|response| response.get("headers"))
                .and_then(Value::as_object)
                .unwrap_or_else(|| panic!("offline {status} response headers: {path}"));
            for header in ["Retry-After", "Cache-Control", "Vary"] {
                assert!(
                    headers.contains_key(header),
                    "offline {status} must document {header}: {path}"
                );
            }
        }
    }

    let readiness_responses = paths
        .get("/v1/offline/readiness")
        .and_then(Value::as_object)
        .and_then(|item| item.get("get"))
        .and_then(Value::as_object)
        .and_then(|operation| operation.get("responses"))
        .and_then(Value::as_object)
        .expect("offline readiness responses");
    assert_eq!(
        documented_reject_codes(readiness_responses, "400"),
        ["asset_definition_id_invalid"]
    );
    assert_eq!(
        documented_reject_codes(readiness_responses, "404"),
        ["asset_definition_not_found"]
    );
    assert_eq!(
        documented_reject_codes(readiness_responses, "503"),
        ["readiness_unavailable"]
    );
    assert!(
        !response_documents_reject_code(readiness_responses, "429"),
        "generic readiness ingress throttling must not advertise an application reject code"
    );

    let status_responses = paths
        .get("/v1/offline/operations/{operation_id}")
        .and_then(Value::as_object)
        .and_then(|item| item.get("get"))
        .and_then(Value::as_object)
        .and_then(|operation| operation.get("responses"))
        .and_then(Value::as_object)
        .expect("offline operation status responses");
    assert!(status_responses.contains_key("503"));
    assert_eq!(
        documented_reject_codes(status_responses, "400"),
        ["operation_id_invalid"]
    );
    assert_eq!(
        documented_reject_codes(status_responses, "404"),
        ["offline_operation_not_found"]
    );
    assert_eq!(
        documented_reject_codes(status_responses, "503"),
        OFFLINE_OPERATION_STATUS_UNAVAILABLE_REJECT_CODES
    );
    for status in ["429", "500"] {
        assert!(
            !response_documents_reject_code(status_responses, status),
            "offline operation {status} must not claim a canonical application reject code"
        );
    }

    for path in ["/v1/offline/top-up", "/v1/offline/redeem"] {
        let responses = paths
            .get(path)
            .and_then(Value::as_object)
            .and_then(|item| item.get("post"))
            .and_then(Value::as_object)
            .and_then(|operation| operation.get("responses"))
            .and_then(Value::as_object)
            .expect("offline command responses");
        let operation_id = if path.ends_with("top-up") {
            "offlineTopUp"
        } else {
            "offlineRedeem"
        };
        assert_eq!(
            documented_reject_codes(responses, "400"),
            offline_command_bad_request_reject_codes(operation_id),
            "command HTTP 400 reject-code contract: {path}"
        );
        assert_eq!(
            documented_reject_codes(responses, "403"),
            OFFLINE_COMMAND_FORBIDDEN_REJECT_CODES,
            "command HTTP 403 reject-code contract: {path}"
        );
        assert_eq!(
            documented_reject_codes(responses, "409"),
            OFFLINE_COMMAND_CONFLICT_REJECT_CODES,
            "command HTTP 409 reject-code contract: {path}"
        );
        assert_eq!(
            documented_reject_codes(responses, "429"),
            OFFLINE_COMMAND_RATE_LIMIT_REJECT_CODES,
            "command HTTP 429 reject-code contract: {path}"
        );
        assert_eq!(
            documented_reject_codes(responses, "503"),
            OFFLINE_COMMAND_UNAVAILABLE_REJECT_CODES,
            "command HTTP 503 reject-code contract: {path}"
        );
        assert!(
            responses.contains_key("403"),
            "signed-body command must document rejection of canonical auth headers: {path}"
        );
        assert!(
            responses.contains_key("413"),
            "offline command must document its configured body limit: {path}"
        );
        assert!(
            !responses.contains_key("422"),
            "offline command has no unprocessable-entity response path: {path}"
        );
        for status in ["413", "415", "500"] {
            assert!(
                !response_documents_reject_code(responses, status),
                "offline command {status} has no canonical reject-code header: {path}"
            );
        }
    }
    for path in [
        "/v1/offline/readiness",
        "/v1/offline/operations/{operation_id}",
    ] {
        let responses = paths
            .get(path)
            .and_then(Value::as_object)
            .and_then(|item| item.get("get"))
            .and_then(Value::as_object)
            .and_then(|operation| operation.get("responses"))
            .and_then(Value::as_object)
            .expect("offline read responses");
        assert!(
            !responses.contains_key("403"),
            "offline read has no authenticated authorization-denial path: {path}"
        );
    }

    let schemas = component_schemas(&doc);
    let reference_properties = schemas
        .get("OfflineOperationReference")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .expect("offline operation reference properties");
    assert_eq!(
        reference_properties
            .get("transaction_hash")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("$ref"))
            .and_then(Value::as_str),
        Some("#/components/schemas/OfflineTransactionHash")
    );
    assert_eq!(
        reference_properties
            .get("status_uri")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("pattern"))
            .and_then(Value::as_str),
        Some("^/v1/offline/operations/(?!0{64}$)[0-9a-f]{64}$")
    );
    assert_eq!(
        schemas
            .get("OfflineOperationId")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("pattern"))
            .and_then(Value::as_str),
        Some("^(?!0{64}$)[0-9a-f]{64}$")
    );
    assert!(
        schemas
            .get("OfflineOperationIdBytes")
            .and_then(Value::as_object)
            .is_some_and(|schema| schema.contains_key("not"))
    );
}

#[test]
fn generated_spec_documents_structured_error_details() {
    let doc = generate_spec();
    let schemas = component_schemas(&doc);
    let error_response = schemas
        .get("ErrorEnvelope")
        .and_then(Value::as_object)
        .expect("ErrorEnvelope schema");
    assert_eq!(
        error_response.get("additionalProperties"),
        Some(&Value::Bool(false)),
        "ErrorEnvelope must not regenerate an untyped top-level escape hatch"
    );
    assert_eq!(
        error_response
            .get("properties")
            .and_then(Value::as_object)
            .and_then(|properties| properties.get("code"))
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("pattern"))
            .and_then(Value::as_str),
        Some("^[a-z0-9][a-z0-9_]{0,63}$")
    );
    assert_eq!(
        error_response
            .get("properties")
            .and_then(Value::as_object)
            .and_then(|properties| properties.get("message"))
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("maxLength"))
            .and_then(Value::as_u64),
        Some(utils::MAX_ERROR_MESSAGE_CHARACTERS as u64)
    );
    let details = error_response
        .get("properties")
        .and_then(Value::as_object)
        .and_then(|properties| properties.get("details"))
        .and_then(Value::as_object)
        .expect("ErrorEnvelope details property");
    let detail_refs = details
        .get("anyOf")
        .and_then(Value::as_array)
        .expect("details anyOf");
    assert!(detail_refs.iter().any(|entry| {
        entry
            .as_object()
            .and_then(|schema| schema.get("$ref"))
            .and_then(Value::as_str)
            == Some("#/components/schemas/ErrorDetails")
    }));
    for schema_name in [
        "ErrorDetails",
        "QueueErrorSnapshot",
        "AxtErrorDetails",
        "FeeErrorDetails",
    ] {
        let schema = schemas
            .get(schema_name)
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{schema_name} schema"));
        assert_eq!(
            schema.get("additionalProperties"),
            Some(&Value::Bool(false)),
            "{schema_name} must remain a closed typed record"
        );
    }
    let error_details = schemas
        .get("ErrorDetails")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .expect("ErrorDetails properties");
    assert!(error_details.contains_key("reject_code"));
    assert!(error_details.contains_key("retry_after_seconds"));
    assert!(error_details.contains_key("queue"));
    assert!(error_details.contains_key("layer"));
    assert!(error_details.contains_key("endpoint"));
    assert!(error_details.contains_key("field"));
    assert!(error_details.contains_key("expected"));
    assert!(error_details.contains_key("actual"));
    assert!(error_details.contains_key("profile"));
    assert!(error_details.contains_key("chain_discriminant"));
    assert!(error_details.contains_key("tx_hash"));
    assert!(error_details.contains_key("last_status"));
    assert!(error_details.contains_key("hint"));
    assert!(error_details.contains_key("axt"));
    assert!(error_details.contains_key("fee"));
    for field in [
        "layer",
        "endpoint",
        "field",
        "expected",
        "actual",
        "profile",
        "tx_hash",
        "last_status",
        "hint",
    ] {
        assert_eq!(
            error_details
                .get(field)
                .and_then(Value::as_object)
                .and_then(|schema| schema.get("maxLength"))
                .and_then(Value::as_u64),
            Some(utils::MAX_ERROR_DETAIL_CHARACTERS as u64),
            "ErrorDetails.{field} must retain the public scalar bound"
        );
    }
    let reject_code = error_details
        .get("reject_code")
        .and_then(Value::as_object)
        .expect("reject_code schema");
    assert_eq!(
        reject_code.get("maxLength").and_then(Value::as_u64),
        Some(utils::MAX_REJECT_CODE_BYTES as u64)
    );
    assert_eq!(
        reject_code.get("pattern").and_then(Value::as_str),
        Some("^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$")
    );
    assert!(schemas.contains_key("QueueErrorSnapshot"));
    assert!(schemas.contains_key("AxtErrorDetails"));
    let fee_codes = schemas
        .get("FeeErrorDetails")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .and_then(|properties| properties.get("code"))
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("enum"))
        .and_then(Value::as_array)
        .expect("FeeErrorDetails.code enum")
        .iter()
        .map(|value| value.as_str().expect("fee rejection code"))
        .collect::<Vec<_>>();
    assert_eq!(
        fee_codes,
        iroha_data_model::nexus::FeeRejectionCode::ALL
            .iter()
            .map(|code| code.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn generated_operations_declare_tool_effects() {
    let doc = generate_spec();
    let paths = openapi_paths(&doc);
    for (path, path_item) in paths {
        let path_map = path_item.as_object().expect("path item object");
        for method in ["get", "post", "put", "patch", "delete", "head", "options"] {
            let Some(operation) = path_map.get(method).and_then(Value::as_object) else {
                continue;
            };
            let effect = operation
                .get(TOOL_EFFECT_EXTENSION)
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("{method} {path} must declare {TOOL_EFFECT_EXTENSION}"));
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
        .get("/v1/musubi/instructions/publish-release")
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
}
