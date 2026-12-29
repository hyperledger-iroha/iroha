
#[cfg(feature = "app_api")]
#[test]
fn runtime_openapi_omits_offline_operations_when_capability_is_disabled() {
    use iroha_torii_shared::route_catalog::offline;

    let static_paths = generate_spec()
        .get("paths")
        .and_then(Value::as_object)
        .expect("static OpenAPI paths")
        .clone();
    let enabled_paths = generate_spec_for_runtime(true)
        .get("paths")
        .and_then(Value::as_object)
        .expect("offline-enabled runtime OpenAPI paths")
        .clone();
    let disabled_paths = generate_spec_for_runtime(false)
        .get("paths")
        .and_then(Value::as_object)
        .expect("offline-disabled runtime OpenAPI paths")
        .clone();

    for route in offline::ROUTES {
        let path = route.path().replace("{*", "{");
        assert!(
            static_paths.contains_key(&path),
            "static build-capability OpenAPI must retain {path}"
        );
        assert!(
            enabled_paths.contains_key(&path),
            "offline-enabled runtime OpenAPI must retain {path}"
        );
        assert!(
            !disabled_paths.contains_key(&path),
            "offline-disabled runtime OpenAPI must omit {path}"
        );
    }
    assert!(
        disabled_paths.contains_key("/v1/accounts"),
        "runtime filtering must preserve unrelated app-api operations"
    );
}



#[cfg(feature = "app_api")]
#[test]
fn converted_catalog_families_have_exact_openapi_operations() {
    use iroha_torii_shared::route_catalog::{self, HttpMethod};

    let spec = generate_spec();
    let paths = spec
        .get("paths")
        .and_then(Value::as_object)
        .expect("OpenAPI paths");
    let mut descriptors = route_catalog::aliases::ROUTES
        .iter()
        .chain(route_catalog::operator_authentication::ROUTES)
        .chain(route_catalog::iso20022::ROUTES)
        .chain(route_catalog::data_availability::ROUTES)
        .chain(route_catalog::musubi::ROUTES)
        .chain(route_catalog::mcp_transport::ROUTES)
        .copied()
        .collect::<Vec<_>>();
    descriptors.extend(
        route_catalog::sorafs::ROUTES
            .iter()
            .filter(|descriptor| descriptor.projections().openapi())
            .copied(),
    );
    #[cfg(feature = "connect")]
    descriptors.extend_from_slice(route_catalog::connect::ROUTES);
    for descriptor in descriptors {
        assert!(descriptor.projections().openapi());
        let method = match descriptor.method() {
            HttpMethod::Get => "get",
            HttpMethod::Post => "post",
            HttpMethod::Delete => "delete",
            other => panic!("unexpected converted route method: {other:?}"),
        };
        assert!(
            paths
                .get(descriptor.path())
                .and_then(Value::as_object)
                .is_some_and(|operation| operation.contains_key(method)),
            "missing {method} OpenAPI operation for {} ({})",
            descriptor.stable_route_id(),
            descriptor.path()
        );
    }

    for unsupported_path in [
        "/v1/aliases/resolve_index",
        "/v1/aliases/by_account",
        "/v1/da/proof_policies",
        "/v1/da/proof_policy_snapshot",
        "/v1/da/pin_intents",
        "/v1/iso20022/status/{msg_id}",
        "/ws/reputation",
        "/sorafs/cid/{cid}/",
    ] {
        assert!(
            !paths.contains_key(unsupported_path),
            "unsupported path leaked into OpenAPI: {unsupported_path}"
        );
    }
}

#[test]
fn canonical_stream_operations_publish_fail_closed_contract() {
    let document = generate_spec();
    let paths = openapi_paths(&document);

    for path in ["/v1/events/sse", "/v1/contracts/events/sse"] {
        let get = paths[path]["get"].as_object().expect("SSE GET operation");
        assert_eq!(
            get.get("x-iroha-replay-supported").and_then(Value::as_bool),
            Some(false),
            "{path} must not advertise replay"
        );
        assert_eq!(
            get.get("x-iroha-lag-behavior").and_then(Value::as_str),
            Some("terminal_stream_error")
        );
        let responses = get["responses"].as_object().expect("SSE responses");
        assert!(responses.contains_key("200"));
        assert!(responses.contains_key("400"));
    }

    for path in [uri::SUBSCRIPTION, uri::BLOCKS_STREAM] {
        let get = paths[path]["get"]
            .as_object()
            .expect("WebSocket GET operation");
        assert_eq!(
            get.get("x-iroha-websocket-subprotocol")
                .and_then(Value::as_str),
            Some(iroha_torii_shared::NORITO_V1_WEBSOCKET_SUBPROTOCOL)
        );
        assert_eq!(
            get.get("x-iroha-max-subscription-message-bytes")
                .and_then(Value::as_u64),
            Some(256 * 1024)
        );
        let responses = get["responses"].as_object().expect("WebSocket responses");
        assert!(responses.contains_key("101"));
        assert!(!responses.contains_key("200"));
        assert!(responses.contains_key("400"));
        assert!(responses.contains_key("401"));
    }
}






#[test]
fn generated_spec_sccp_submit_and_governance_contracts_are_closed() {
    let doc = generate_spec();
    let schemas = component_schemas(&doc);

    for (path, request_schema) in [
        (
            "/v1/bridge/proofs/submit",
            "#/components/schemas/SccpBridgeProofSubmitRequest",
        ),
        (
            "/v1/bridge/messages",
            "#/components/schemas/SccpBridgeMessageSubmitRequest",
        ),
    ] {
        let post = openapi_operation(&doc, path, "post");
        let request_media = request_content(post);
        assert_eq!(request_media.len(), 1, "{path} must be JSON-only");
        assert!(!request_media.contains_key("application/x-norito"));
        assert_eq!(
            schema_ref(request_media_schema(post, "application/json")),
            Some(request_schema)
        );
        let response_media = response_content(post, "200");
        assert_eq!(response_media.len(), 1, "{path} response is JSON-only");
        assert_eq!(
            schema_ref(response_media_schema(post, "200", "application/json")),
            Some("#/components/schemas/SccpBridgeSubmitResponseV1")
        );
        assert!(
            post.get("responses")
                .and_then(Value::as_object)
                .is_some_and(|responses| responses.contains_key("415")),
            "{path} documents JSON-only rejection"
        );
    }

    let governance = openapi_operation(
        &doc,
        iroha_torii_shared::uri::GOV_PROPOSE_SCCP_ROUTE_GOVERNANCE,
        "post",
    );
    let governance_content = request_content(governance);
    assert!(governance_content.contains_key("application/json"));
    assert!(governance_content.contains_key("application/x-norito"));
    assert_eq!(
        governance_content
            .get("application/x-norito")
            .and_then(Value::as_object)
            .and_then(|media| media.get("schema"))
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("format"))
            .and_then(Value::as_str),
        Some("binary")
    );

    for name in [
        "SccpTairaI105Account",
        "SccpTairaNetworkV1",
        "SccpExternalNetworkV1",
        "SccpInboundLaneIdV1",
        "SccpOutboundLaneIdV1",
        "SccpCapabilitiesV1",
        "SccpRegistryLimitsV1",
        "SccpResourceLimitsV1",
        "SccpRegistryV1",
        "SccpMessageBundleV1",
        "SccpProofRequestV1",
        "SccpRecentCursorV1",
        "SccpRecentMessagesV1",
        "SccpBridgeProofSubmitRequest",
        "SccpBridgeMessageSubmitRequest",
        "SccpBridgeSubmitResponseV1",
        "SccpRouteGovernanceDraftRequestV1",
        "SccpRouteGovernanceDraftResponseV1",
    ] {
        assert!(schemas.contains_key(name), "missing SCCP schema `{name}`");
    }

    let capabilities = object_schema(schemas, "SccpCapabilitiesV1");
    let capability_required = schema_required_fields(capabilities, "SCCP submit/governance");
    assert!(capability_required.contains(&"registry_limits"));
    assert!(capability_required.contains(&"resource_limits"));
    let capability_properties = schema_properties(capabilities, "SCCP capabilities");
    assert_eq!(
        capability_properties
            .get("registry_limits")
            .and_then(Value::as_object)
            .and_then(|value| value.get("$ref"))
            .and_then(Value::as_str),
        Some("#/components/schemas/SccpRegistryLimitsV1")
    );
    assert_eq!(
        capability_properties
            .get("resource_limits")
            .and_then(Value::as_object)
            .and_then(|value| value.get("$ref"))
            .and_then(Value::as_str),
        Some("#/components/schemas/SccpResourceLimitsV1")
    );
    let resource_limits = object_schema(schemas, "SccpResourceLimitsV1");
    assert_eq!(
        schema_required_fields(resource_limits, "SCCP submit/governance").len(),
        23
    );
    let resource_limit_properties = schema_properties(resource_limits, "SCCP resource limits");
    for (field, expected) in [
        ("max_outbound_messages_per_block", 512_u64),
        ("max_outbound_message_payload_bytes", 4_096),
    ] {
        assert_eq!(
            resource_limit_properties
                .get(field)
                .and_then(Value::as_object)
                .and_then(|value| value.get("const"))
                .and_then(Value::as_u64),
            Some(expected),
            "wrong fixed SCCP outbox capability for {field}"
        );
    }
    for field in [
        "max_pending_outbound_messages",
        "max_pending_outbound_payload_bytes",
    ] {
        let bounds = resource_limit_properties
            .get(field)
            .and_then(Value::as_object)
            .expect("pending SCCP resource-limit schema");
        assert_eq!(bounds.get("minimum").and_then(Value::as_u64), Some(1));
        assert_eq!(
            bounds.get("maximum").and_then(Value::as_u64),
            Some(iroha_data_model::bridge::SCCP_V1_JSON_SAFE_INTEGER_MAX),
            "wrong JSON-safe SCCP pending limit bound for {field}"
        );
    }
    let registry_limits = schema_properties(
        object_schema(schemas, "SccpRegistryLimitsV1"),
        "SCCP registry limits",
    );
    for (field, expected) in [
        ("max_governed_lanes", 16_u64),
        ("max_live_governed_routes", 64),
        ("max_live_routes_per_lane", 8),
        ("max_retained_routes_per_lane", 64),
        ("max_retained_native_trust_anchors_per_lane", 4_096),
    ] {
        assert_eq!(
            registry_limits
                .get(field)
                .and_then(Value::as_object)
                .and_then(|value| value.get("const"))
                .and_then(Value::as_u64),
            Some(expected),
            "wrong SCCP registry capability limit for {field}"
        );
    }

    assert_eq!(
        object_schema(schemas, "SccpTairaI105Account")
            .get("pattern")
            .and_then(Value::as_str),
        Some("^test")
    );
    for request in [
        "SccpBridgeProofPrepareRequest",
        "SccpBridgeProofSignedRequest",
        "SccpBridgeMessagePrepareRequest",
        "SccpBridgeMessageSignedRequest",
    ] {
        assert_eq!(
            schema_ref(object_property(
                object_schema(schemas, request),
                "authority",
                request,
            )),
            Some("#/components/schemas/SccpTairaI105Account"),
            "{request} must expose only Taira-discriminant authorities"
        );
    }

    for (prepare, signed, proof_field) in [
        (
            "SccpBridgeProofPrepareRequest",
            "SccpBridgeProofSignedRequest",
            "destination_proof_b64",
        ),
        (
            "SccpBridgeMessagePrepareRequest",
            "SccpBridgeMessageSignedRequest",
            "native_proof_b64",
        ),
    ] {
        let prepare = object_schema(schemas, prepare);
        let signed = object_schema(schemas, signed);
        assert_eq!(
            prepare.get("additionalProperties"),
            Some(&Value::Bool(false))
        );
        assert_eq!(
            signed.get("additionalProperties"),
            Some(&Value::Bool(false))
        );
        let prepare_properties = schema_properties(prepare, "prepare request");
        assert_eq!(
            schema_required_fields(prepare, "SCCP submit/governance"),
            ["authority", "fee_payment", proof_field]
        );
        assert_eq!(
            map_key_set(prepare_properties),
            BTreeSet::from([
                "authority",
                "fee_payment",
                "signature_b64",
                "transaction_payload_b64",
                proof_field,
                "creation_time_ms",
            ])
        );
        for field in ["signature_b64", "transaction_payload_b64"] {
            assert_eq!(
                prepare_properties
                    .get(field)
                    .and_then(Value::as_object)
                    .and_then(|field| field.get("type"))
                    .and_then(Value::as_str),
                Some("null"),
                "preparation `{field}` may only carry the DTO's explicit null representation"
            );
        }
        let preparation_creation_time = prepare_properties
            .get("creation_time_ms")
            .and_then(Value::as_object)
            .expect("prepare creation_time_ms schema");
        assert_eq!(
            preparation_creation_time
                .get("type")
                .and_then(Value::as_array)
                .map(|types| {
                    types
                        .iter()
                        .map(|value| value.as_str().expect("creation-time JSON type"))
                        .collect::<Vec<_>>()
                }),
            Some(vec!["integer", "null"])
        );
        assert_eq!(
            preparation_creation_time
                .get("minimum")
                .and_then(Value::as_u64),
            Some(1)
        );
        let signed_required = schema_required_fields(signed, "SCCP submit/governance");
        assert_eq!(
            signed_required,
            [
                "authority",
                "fee_payment",
                "signature_b64",
                "transaction_payload_b64",
                proof_field,
                "creation_time_ms",
            ]
        );
        let signed_properties = schema_properties(signed, "signed request");
        assert_eq!(
            map_key_set(signed_properties),
            BTreeSet::from([
                "authority",
                "fee_payment",
                "signature_b64",
                "transaction_payload_b64",
                proof_field,
                "creation_time_ms",
            ])
        );
        for (field, bound, expected) in [
            ("signature_b64", "maxLength", 21_848),
            ("transaction_payload_b64", "maxLength", 22_369_624),
            ("creation_time_ms", "minimum", 1),
        ] {
            assert_eq!(
                signed_properties
                    .get(field)
                    .and_then(Value::as_object)
                    .and_then(|field| field.get(bound))
                    .and_then(Value::as_u64),
                Some(expected)
            );
        }
    }
    for (request, prepare, signed) in [
        (
            "SccpBridgeProofSubmitRequest",
            "SccpBridgeProofPrepareRequest",
            "SccpBridgeProofSignedRequest",
        ),
        (
            "SccpBridgeMessageSubmitRequest",
            "SccpBridgeMessagePrepareRequest",
            "SccpBridgeMessageSignedRequest",
        ),
    ] {
        let variants = object_schema(schemas, request)
            .get("oneOf")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("{request} oneOf variants"));
        assert_eq!(
            variants
                .iter()
                .filter_map(Value::as_object)
                .filter_map(|variant| variant.get("$ref"))
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>(),
            vec![
                format!("#/components/schemas/{prepare}"),
                format!("#/components/schemas/{signed}"),
            ]
        );
    }

    let response = object_schema(schemas, "SccpBridgeSubmitResponseV1");
    assert_eq!(
        response.get("additionalProperties"),
        Some(&Value::Bool(false))
    );
    let response_required = schema_required_fields(response, "SCCP submit/governance");
    assert_eq!(
        response_required,
        [
            "submitted",
            "payload_kind",
            "message_id_hex",
            "backend",
            "counterparty_domain",
            "counterparty_chain",
            "route_configuration_hash_hex",
            "range_start_height",
            "range_end_height",
            "creation_time_ms",
            "tx_hash_hex",
            "transaction_payload_b64",
            "signing_message_b64",
        ]
    );
    let response_properties = schema_properties(response, "SCCP response");
    assert_eq!(
        map_key_set(response_properties),
        response_required.into_iter().collect::<BTreeSet<_>>()
    );
    assert!(!response_properties.contains_key("manifest_hash_hex"));
    assert_eq!(
        response
            .get("oneOf")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(2)
    );

    let registry = object_schema(schemas, "SccpRegistryV1");
    assert_eq!(
        object_property(registry, "lanes", "SCCP registry")
            .get("maxItems")
            .and_then(Value::as_u64),
        Some(16)
    );
    let governed_lane = object_schema(schemas, "SccpGovernedLaneV1");
    let anchors = object_property(governed_lane, "native_trust_anchors", "SCCP governed lane");
    assert_eq!(anchors.get("maxItems").and_then(Value::as_u64), Some(4096));
    let routes = object_property(governed_lane, "routes", "SCCP governed lane");
    assert_eq!(routes.get("minItems").and_then(Value::as_u64), Some(1));
    assert_eq!(routes.get("maxItems").and_then(Value::as_u64), Some(64));
    let recent = object_schema(schemas, "SccpRecentMessagesV1");
    assert_eq!(
        recent.get("additionalProperties"),
        Some(&Value::Bool(false))
    );
    assert_eq!(
        object_property(recent, "items", "SCCP recent messages")
            .get("maxItems")
            .and_then(Value::as_u64),
        Some(50)
    );
    assert_eq!(
        schema_required_fields(recent, "SCCP submit/governance"),
        ["items"]
    );
    assert_eq!(
        schema_properties(recent, "recent-message response")
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["items", "next"]
    );
    let recent_cursor = object_schema(schemas, "SccpRecentCursorV1");
    assert_eq!(
        schema_required_fields(recent_cursor, "SCCP submit/governance"),
        ["from", "after_index"]
    );
    assert_eq!(
        recent_cursor.get("additionalProperties"),
        Some(&Value::Bool(false))
    );
    let recent_message = object_schema(schemas, "SccpRecentMessageV1");
    assert_eq!(
        recent_message.get("additionalProperties"),
        Some(&Value::Bool(false))
    );
    let recent_message_required = schema_required_fields(recent_message, "SCCP submit/governance");
    assert_eq!(
        recent_message_required,
        [
            "height",
            "commitment_index",
            "message_id_hex",
            "kind",
            "source_profile",
            "target_profile",
            "destination_binding_hash",
            "route_configuration_hash",
            "target_domain",
            "amount",
            "payload_projection",
            "links",
        ]
    );
    assert_eq!(
        map_key_set(schema_properties(recent_message, "recent message")),
        BTreeSet::from([
            "height",
            "commitment_index",
            "message_id_hex",
            "kind",
            "source_profile",
            "target_profile",
            "destination_binding_hash",
            "route_configuration_hash",
            "target_domain",
            "asset_id",
            "route_id",
            "recipient",
            "amount",
            "payload_projection",
            "links",
        ])
    );
    let recent_links = object_schema(schemas, "SccpRecentMessageLinksV1");
    assert_eq!(
        recent_links.get("additionalProperties"),
        Some(&Value::Bool(false))
    );
    assert_eq!(
        schema_required_fields(recent_links, "SCCP submit/governance"),
        ["bundle_path", "proof_request_path"]
    );
    assert_eq!(
        recent_links
            .get("properties")
            .and_then(Value::as_object)
            .expect("recent-message link properties")
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["bundle_path", "proof_request_path"])
    );

    let raw_transfer = object_schema(schemas, "SccpRawTransferPayloadV1");
    let raw_properties = raw_transfer
        .get("properties")
        .and_then(Value::as_object)
        .expect("raw SCCP transfer properties");
    for (field, expected) in [
        ("source_domain", 0_u64),
        ("asset_home_domain", 0),
        ("asset_id_codec", 1),
        ("sender_codec", 1),
        ("route_id_codec", 1),
    ] {
        assert_eq!(
            raw_properties
                .get(field)
                .and_then(Value::as_object)
                .and_then(|schema| schema.get("const"))
                .and_then(Value::as_u64),
            Some(expected),
            "raw SCCP transfer `{field}` must be exact"
        );
    }
    assert_eq!(
        raw_transfer
            .get("oneOf")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(3),
        "raw SCCP transfer must bind each destination to its codec and route"
    );

    let governance_action = object_schema(schemas, "SccpRouteGovernanceActionV1");
    let actions = governance_action
        .get("oneOf")
        .and_then(Value::as_array)
        .expect("closed SCCP governance actions");
    assert_eq!(actions.len(), 6);
    let action_names = actions
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|action| action.get("properties"))
        .filter_map(Value::as_object)
        .filter_map(|properties| properties.get("action"))
        .filter_map(Value::as_object)
        .filter_map(|action| action.get("const"))
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    assert_eq!(
        action_names,
        [
            "Register",
            "SetActivation",
            "SwitchRevision",
            "InitializeTrustAnchor",
            "AdvanceTrustAnchor",
            "Remove",
        ]
    );
    let governance_request = object_schema(schemas, "SccpRouteGovernanceDraftRequestV1");
    let modes = governance_request
        .get("properties")
        .and_then(Value::as_object)
        .and_then(|properties| properties.get("mode"))
        .and_then(Value::as_object)
        .and_then(|mode| mode.get("oneOf"))
        .and_then(Value::as_array)
        .and_then(|modes| modes.first())
        .and_then(Value::as_object)
        .and_then(|mode| mode.get("enum"))
        .and_then(Value::as_array)
        .expect("SCCP voting mode enum")
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    assert_eq!(modes, ["Zk", "Plain"]);

    let serialized_sccp_schemas =
        norito::json::to_string(&Value::Object(sccp_schemas())).expect("serialize SCCP schemas");
    for retired in [
        "manifest_hash_hex",
        "client_signature_b64",
        "public_key_hex",
        "private_key",
        "allow_unready",
    ] {
        assert!(
            !serialized_sccp_schemas.contains(retired),
            "retired SCCP field `{retired}` reappeared"
        );
    }
    assert!(
        !serialized_sccp_schemas.contains("sora_nexus"),
        "Sora Nexus must not re-enter the first-release Taira OpenAPI surface"
    );
}

#[test]
fn retired_alias_voprf_surface_does_not_reappear() {
    fn assert_absent(surface: &str, source: &str, forbidden: &[&str]) {
        for needle in forbidden {
            assert!(
                !source.contains(needle),
                "retired alias VOPRF surface `{needle}` reappeared in {surface}"
            );
        }
    }

    assert_absent(
        "Torii runtime",
        include_str!("../../../lib.rs"),
        &["/v1/aliases/voprf/evaluate", "handler_alias_voprf_evaluate"],
    );
    assert_absent(
        "Torii request DTOs",
        include_str!("../../../routing.rs"),
        &[
            "AliasVoprfBackendDto",
            "AliasVoprfEvaluateRequestDto",
            "AliasVoprfEvaluateResponseDto",
        ],
    );
}


#[test]
#[allow(clippy::similar_names)]
fn helper_builders_emit_expected_shapes() {
    let document = generate_spec();
    let transaction = openapi_operation(&document, uri::TRANSACTION, "post");
    let request_content = transaction
        .get("requestBody")
        .and_then(Value::as_object)
        .and_then(|body| body.get("content"))
        .and_then(Value::as_object)
        .expect("signed transaction request content");
    assert!(request_content.contains_key("application/json"));
    assert!(request_content.contains_key("application/x-norito"));
    assert!(!request_content.contains_key("application/octet-stream"));

    assert_eq!(
        get_parameter_names(&document, "/v1/content/{bundle}/{path}"),
        ["bundle", "path"]
    );

    for (path, content_type) in [
        ("/v1/content/{bundle}/{path}", "application/octet-stream"),
        ("/health", "text/plain"),
        ("/v1/contracts/events/sse", "text/event-stream"),
    ] {
        let content = openapi_operation(&document, path, "get")
            .get("responses")
            .and_then(Value::as_object)
            .and_then(|responses| responses.get("200"))
            .and_then(Value::as_object)
            .and_then(|response| response.get("content"))
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{path} success content"));
        assert!(
            content.contains_key(content_type),
            "{path} must emit {content_type}"
        );
    }
}

#[test]
fn path_group_builders_expose_expected_routes() {
    let document = generate_spec();
    let paths = openapi_paths(&document);

    for path in [
        "/v1/aliases/resolve",
        "/v1/time/now",
        "/v1/ledger/headers",
        "/v1/da/ingest",
        "/v1/musubi/packages",
        "/v1/offline/readiness",
        "/health",
        "/v1/operator/auth/login/options",
        uri::TRANSACTION,
        uri::QUERY,
        uri::SUBSCRIPTION,
        "/v1/connect/session",
        "/v1/mcp",
        "/v1/proofs/retention",
        "/v1/contracts/call",
        "/v1/zk/roots",
        "/v1/gov/proposals/deploy-contract",
        "/v1/node/query/projection/checkpoint",
        "/v1/accounts",
        "/v1/domains",
        "/v1/assets/definitions",
        "/v1/nfts",
        "/v1/rwas",
        "/v1/parameters",
        "/v1/space-directory/uaids/{uaid}",
        "/v1/explorer/accounts",
        "/v1/sorafs/providers",
        "/v1/soracloud/status",
        "/v1/soradns/directory/latest",
        "/v1/content/{bundle}/{path}",
        "/v1/sns/names/{namespace}/{literal}",
        "/v1/soranet/privacy/event",
        "/v1/notify/devices",
        "/v1/webhooks",
        "/v1/kaigi/relays",
        "/v1/nexus/lifecycle",
        "/v1/sumeragi/status",
        "/v1/repo/agreements",
    ] {
        assert_eq!(
            paths.contains_key(path),
            catalog_openapi_path_enabled(path),
            "{path} presence must follow the enabled catalog OpenAPI projection"
        );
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
    let paths = openapi_paths(&doc);
    assert!(!paths.contains_key("/v1/aliases/voprf/evaluate"));
    let schemas = component_schemas(&doc);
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
    assert!(vpn_receipts_post_description.contains("tx_instructions"));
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
        appeal_pricing_status_description
            .contains("hosted dashboard, and four-peer rollout evidence remain promotion gates")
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
    assert!(paths.contains_key("/v1/sorafs/transparency/cycles"));
    assert!(paths.contains_key("/v1/sorafs/transparency/cycles/{cycle_id_hex}"));
    assert!(
        paths.contains_key("/v1/sorafs/transparency/cycles/{cycle_id_hex}/entries/{entry_id_hex}")
    );
    assert!(paths.contains_key("/v1/sorafs/transparency/explorer"));
    assert!(paths.contains_key("/v1/sorafs/transparency/explorer/ui"));
    assert!(paths.contains_key("/v1/sorafs/transparency/source-entries/{source_kind}"));
    assert!(paths.contains_key("/v1/sorafs/transparency/privacy-aggregates/source-events"));
    assert!(paths.contains_key("/v1/sorafs/transparency/privacy-aggregates/publish-due"));
    assert!(paths.contains_key("/v1/sorafs/transparency/tokens"));
    assert!(paths.contains_key("/v1/sorafs/transparency/tokens/issuances"));
    assert!(paths.contains_key("/v1/sorafs/transparency/tokens/verify"));
    assert!(paths.contains_key("/v1/sorafs/moderation/ballots"));
    assert!(paths.contains_key("/v1/sorafs/moderation/ballots/{case_id}/{round_id}"));
    assert!(paths.contains_key("/v1/sorafs/moderation/ballots/{case_id}/{round_id}/no-show-plan"));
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
        paths.contains_key("/v1/sorafs/moderation/quarantine/{quarantine_id_hex}/appeal-handoff")
    );
    assert!(
        paths.contains_key("/v1/sorafs/moderation/quarantine/{quarantine_id_hex}/operator-panel")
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
        !paths.contains_key("/v1/sorafs/moderation/quarantine/{quarantine_id_hex}/viewer-sessions")
    );
    assert!(
        !paths.contains_key("/v1/sorafs/moderation/quarantine/{quarantine_id_hex}/viewer-access")
    );
    for retired_path in [
        "/v1/sorafs/moderation/viewer-audit-reports",
        "/v1/sorafs/moderation/viewer-audit-reports/publish-due",
    ] {
        let operation = paths
            .get(retired_path)
            .and_then(Value::as_object)
            .and_then(|methods| methods.get("post"))
            .and_then(Value::as_object)
            .expect("retired evidence-viewer audit tombstone");
        let responses = operation
            .get("responses")
            .and_then(Value::as_object)
            .expect("retired evidence-viewer audit responses");
        assert_eq!(responses.len(), 1);
        assert!(responses.contains_key("410"));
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
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_TOPUP_REQUEST_MAX_BYTES_V4 as u64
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
            iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_REDEEM_REQUEST_MAX_BYTES_V4 as u64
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
fn sorafs_reputation_openapi_is_typed_authenticated_and_schema_closed() {
    let document = generate_spec();
    assert_sorafs_reputation_schema_contracts(&document);
    assert_sorafs_reputation_route_contracts(&document);
    assert_sorafs_reputation_cache_contracts(&document);
    assert_sorafs_reputation_selector_and_stream_contracts(&document);
}
