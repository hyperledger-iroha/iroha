#[test]
fn generated_spec_documents_exact_authoritative_sumeragi_v2_status() {
    let doc = generate_spec();
    let status_schema_ref = document_response_schema_ref(
        &doc,
        "/v1/sumeragi/status",
        "get",
        "200",
        "application/json",
    );
    let status_enabled =
        catalog_openapi_route_enabled(CatalogHttpMethod::Get, "/v1/sumeragi/status");
    assert_eq!(
        status_schema_ref,
        status_enabled.then_some("#/components/schemas/SumeragiStatusResponse"),
        "authoritative status presence and schema must follow the enabled catalog OpenAPI projection"
    );

    let schemas = component_schemas(&doc);
    let max_validators =
        u64::try_from(iroha_data_model::block::consensus_v2::MAX_VALIDATORS_PER_HEIGHT)
            .expect("Sumeragi validator bound must fit in u64");
    let status_schema = object_schema(schemas, "SumeragiStatusResponse");
    assert_eq!(
        status_schema
            .get("additionalProperties")
            .and_then(Value::as_bool),
        Some(false)
    );
    let status_properties = component_properties(schemas, "SumeragiStatusResponse");
    assert_eq!(
        property_u64_keyword(
            schemas,
            "SumeragiStatusResponse",
            "protocol_version",
            "minimum"
        ),
        Some(4)
    );
    assert!(status_properties.contains_key("height_context_id"));
    assert!(status_properties.contains_key("restart_required"));
    assert!(status_properties.contains_key("pending_persistence_id"));
    assert!(status_properties.contains_key("last_committed_subject"));
    assert!(status_properties.contains_key("height_context"));
    assert!(status_properties.contains_key("last_commit_qc"));
    assert!(status_properties.contains_key("liveness"));
    assert!(!status_properties.contains_key("lane_settlement_commitments"));
    assert!(!status_properties.contains_key("lane_relay_envelopes"));
    assert!(!status_properties.contains_key("rbc_status"));
    assert!(!status_properties.contains_key("missing_qc_total"));
    for field in [
        "node_fingerprint",
        "build_fingerprint",
        "config_fingerprint",
    ] {
        assert_eq!(
            property_ref(schemas, "SumeragiStatusResponse", field),
            "#/components/schemas/Hash"
        );
    }
    let height_context = status_properties
        .get("height_context_id")
        .and_then(Value::as_object)
        .expect("height context id schema");
    assert_eq!(
        height_context.get("$ref").and_then(Value::as_str),
        Some("#/components/schemas/SumeragiV2HeightContextId")
    );
    for (field, schema_ref) in [
        ("phase", "#/components/schemas/SumeragiV2StatusPhase"),
        ("body_state", "#/components/schemas/SumeragiV2BodyState"),
        (
            "locked_prepare_qc",
            "#/components/schemas/SumeragiV2QuorumCertificateRef",
        ),
        (
            "highest_prepare_qc",
            "#/components/schemas/SumeragiV2QuorumCertificateRef",
        ),
        (
            "last_timeout_certificate",
            "#/components/schemas/SumeragiV2TimeoutCertificateRef",
        ),
        (
            "last_committed_subject",
            "#/components/schemas/SumeragiV2BlockSubject",
        ),
        (
            "height_context",
            "#/components/schemas/SumeragiV2HeightContextStatus",
        ),
        (
            "last_commit_qc",
            "#/components/schemas/SumeragiV2CommitQcStatus",
        ),
        ("liveness", "#/components/schemas/SumeragiV2LivenessStatus"),
    ] {
        assert_eq!(
            property_ref(schemas, "SumeragiStatusResponse", field),
            schema_ref,
            "status field {field} must retain its exact consensus type"
        );
    }
    let required = status_schema
        .get("required")
        .and_then(Value::as_array)
        .expect("status required fields");
    for field in ["restart_required", "height_context", "liveness"] {
        assert!(
            required.iter().any(|value| value.as_str() == Some(field)),
            "status must require {field}"
        );
    }
    assert!(
        !required
            .iter()
            .any(|value| value.as_str() == Some("last_commit_qc")),
        "last CommitQC must remain optional before an authenticated summary exists"
    );

    assert_eq!(
        property_ref(schemas, "SumeragiV2HeightContextStatus", "mode"),
        "#/components/schemas/SumeragiV2ConsensusMode"
    );
    assert_eq!(
        property_ref(schemas, "SumeragiV2HeightContextStatus", "quorum"),
        "#/components/schemas/SumeragiV2DualQuorum"
    );
    assert_eq!(
        property_u64_keyword(
            schemas,
            "SumeragiV2HeightContextStatus",
            "validator_count",
            "maximum",
        ),
        Some(max_validators)
    );

    assert_eq!(
        property_ref(schemas, "SumeragiV2CommitQcStatus", "certificate"),
        "#/components/schemas/SumeragiV2QuorumCertificateRef"
    );
    for field in ["validator_count", "signer_count", "min_signers"] {
        assert_eq!(
            property_u64_keyword(schemas, "SumeragiV2CommitQcStatus", field, "maximum"),
            Some(max_validators),
            "CommitQC status {field} must match the reducer validator bound"
        );
    }

    let diagnostics_schema_ref = document_response_schema_ref(
        &doc,
        "/v1/sumeragi/diagnostics",
        "get",
        "200",
        "application/json",
    );
    let diagnostics_enabled =
        catalog_openapi_route_enabled(CatalogHttpMethod::Get, "/v1/sumeragi/diagnostics");
    assert_eq!(
        diagnostics_schema_ref,
        diagnostics_enabled.then_some("#/components/schemas/SumeragiDiagnosticsResponse"),
        "operator diagnostics presence and schema must follow the enabled catalog OpenAPI projection"
    );
    let diagnostics_schema = schemas
        .get("SumeragiDiagnosticsResponse")
        .and_then(Value::as_object)
        .expect("diagnostics response schema");
    assert_eq!(
        diagnostics_schema
            .get("additionalProperties")
            .and_then(Value::as_bool),
        Some(false)
    );
    let diagnostics_properties = diagnostics_schema
        .get("properties")
        .and_then(Value::as_object)
        .expect("diagnostics response properties");
    assert!(diagnostics_properties.contains_key("npos"));
    for (field, schema_ref) in [
        (
            "lane_commitments",
            "#/components/schemas/SumeragiLaneCommitment",
        ),
        (
            "dataspace_commitments",
            "#/components/schemas/SumeragiDataspaceCommitment",
        ),
        (
            "lane_payload_ownerships",
            "#/components/schemas/SumeragiLanePayloadOwnership",
        ),
        (
            "committed_lane_blocks",
            "#/components/schemas/SumeragiCommittedLaneBlock",
        ),
        (
            "lane_block_sessions",
            "#/components/schemas/SumeragiLaneBlockSessionStatus",
        ),
        (
            "lane_governance",
            "#/components/schemas/SumeragiLaneGovernance",
        ),
    ] {
        assert_eq!(
            property_array_items_ref(schemas, "SumeragiDiagnosticsResponse", field),
            schema_ref,
            "diagnostics field {field} must retain its exact wire type"
        );
    }
    for canonical_field in ["height", "view", "phase", "leader", "locked_prepare_qc"] {
        assert!(
            !diagnostics_properties.contains_key(canonical_field),
            "diagnostics must not duplicate canonical field {canonical_field}"
        );
    }

    let commitment_properties = schemas
        .get("LaneSettlementCommitment")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .expect("lane settlement commitment properties");
    assert_eq!(
        property_array_items_ref(schemas, "LaneSettlementCommitment", "native_amx_receipts"),
        "#/components/schemas/NativeAmxReceipt"
    );
    assert_eq!(
        property_u64_keyword(
            schemas,
            "LaneSettlementCommitment",
            "native_amx_receipts",
            "maxItems",
        ),
        Some(4_096)
    );
    assert_eq!(
        property_array_items_ref(schemas, "LaneSettlementCommitment", "nexus_fee_receipts"),
        "#/components/schemas/NexusFeeReceipt"
    );
    assert_eq!(
        schemas
            .get("LaneSettlementCommitment")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("additionalProperties"))
            .and_then(Value::as_bool),
        Some(false)
    );
    assert!(
        schemas
            .get("LaneSettlementCommitment")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("required"))
            .and_then(Value::as_array)
            .is_some_and(|required| required
                .iter()
                .any(|field| field.as_str() == Some("lane_incarnation")))
    );

    let receipt_properties = schemas
        .get("NativeAmxReceipt")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .expect("native AMX receipt properties");
    let receipt_required = schemas
        .get("NativeAmxReceipt")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("required"))
        .and_then(Value::as_array)
        .expect("native AMX receipt required fields");
    for field in [
        "chain_id_hash",
        "lane_incarnation",
        "authority_context_height",
        "lane_block_height",
        "lane_block_view",
        "coordinator_proposal_hash",
    ] {
        assert!(
            receipt_required
                .iter()
                .any(|required| required.as_str() == Some(field)),
            "native AMX receipt must require {field}"
        );
    }
    assert_eq!(
        property_array_items_ref(schemas, "NativeAmxReceipt", "legs"),
        "#/components/schemas/NativeAmxLegRecord"
    );
    let legs_schema = receipt_properties
        .get("legs")
        .and_then(Value::as_object)
        .expect("native AMX legs schema");
    assert_eq!(legs_schema.get("minItems").and_then(Value::as_u64), Some(1));
    assert_eq!(
        legs_schema.get("maxItems").and_then(Value::as_u64),
        Some(255)
    );
    assert_eq!(
        legs_schema.get("uniqueItems").and_then(Value::as_bool),
        Some(true)
    );

    let leg_properties = schemas
        .get("NativeAmxLegRecord")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .expect("native AMX leg properties");
    assert!(
        !leg_properties.contains_key("lane_incarnation"),
        "native AMX v2 legs bind participant context through both QCs, not a duplicated top-level incarnation"
    );
    assert_eq!(
        component_required(schemas, "NativeAmxLegRecord"),
        [
            "lane_id",
            "dataspace_id",
            "participant_proposal",
            "participant_settlement",
            "participant_settlement_hash",
            "prepare_qc",
            "commit_qc",
        ]
    );
    for (field, schema_ref) in [
        (
            "participant_proposal",
            "#/components/schemas/NativeAmxParticipantLaneBlockProposal",
        ),
        (
            "participant_settlement",
            "#/components/schemas/NativeAmxParticipantSettlementCommitment",
        ),
        ("participant_settlement_hash", "#/components/schemas/Hash"),
    ] {
        assert_eq!(
            property_ref(schemas, "NativeAmxLegRecord", field),
            schema_ref,
            "{field} should reference its exact participant-finality schema"
        );
    }
    let participant_settlement = schemas
        .get("NativeAmxParticipantSettlementCommitment")
        .and_then(Value::as_object)
        .expect("Native AMX participant settlement schema");
    assert_eq!(
        participant_settlement
            .get("additionalProperties")
            .and_then(Value::as_bool),
        Some(false)
    );
    let participant_settlement_properties = participant_settlement
        .get("properties")
        .and_then(Value::as_object)
        .expect("Native AMX participant settlement properties");
    for field in [
        "total_local_amount",
        "total_xor_due",
        "total_xor_after_haircut",
        "total_xor_variance",
    ] {
        assert_eq!(
            participant_settlement_properties
                .get(field)
                .and_then(Value::as_object)
                .and_then(|schema| schema.get("const"))
                .and_then(Value::as_str),
            Some("0"),
            "participant settlement {field} must be zero"
        );
    }
    for field in ["nexus_fee_receipts", "native_amx_receipts"] {
        assert_eq!(
            property_u64_keyword(
                schemas,
                "NativeAmxParticipantSettlementCommitment",
                field,
                "maxItems",
            ),
            Some(0),
            "participant settlement {field} must be empty"
        );
    }
    let participant_receipts = participant_settlement_properties
        .get("receipts")
        .and_then(Value::as_object)
        .expect("Native AMX participant receipts schema");
    assert_eq!(
        participant_receipts.get("minItems").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        participant_receipts.get("maxItems").and_then(Value::as_u64),
        Some(4_096)
    );
    assert_eq!(
        participant_receipts
            .get("uniqueItems")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        property_array_items_ref(
            schemas,
            "NativeAmxParticipantSettlementCommitment",
            "receipts",
        ),
        "#/components/schemas/NativeAmxParticipantSettlementReceipt"
    );
    for qc_field in ["prepare_qc", "commit_qc"] {
        assert_eq!(
            property_ref(schemas, "NativeAmxLegRecord", qc_field),
            "#/components/schemas/NativeAmxAttestationQc",
            "{qc_field} should reference the QC schema"
        );
    }

    let qc_properties = schemas
        .get("NativeAmxAttestationQc")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .expect("native AMX QC properties");
    assert_eq!(
        property_ref(schemas, "NativeAmxAttestationQc", "body"),
        "#/components/schemas/NativeAmxAttestationBody"
    );
    let validator_set = qc_properties
        .get("validator_set")
        .and_then(Value::as_object)
        .expect("native AMX validator set schema");
    assert_eq!(
        validator_set.get("minItems").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        validator_set.get("maxItems").and_then(Value::as_u64),
        Some(128)
    );
    assert_eq!(
        validator_set.get("uniqueItems").and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        property_array_items_ref(schemas, "NativeAmxAttestationQc", "validator_set"),
        "#/components/schemas/SumeragiV2BlsValidatorId"
    );
    let validator_set_pops = qc_properties
        .get("validator_set_pops")
        .and_then(Value::as_object)
        .expect("native AMX validator proof-of-possession schema");
    assert_eq!(
        validator_set_pops.get("minItems").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        validator_set_pops.get("maxItems").and_then(Value::as_u64),
        Some(128)
    );
    assert_eq!(
        property_array_items_ref(schemas, "NativeAmxAttestationQc", "validator_set_pops",),
        "#/components/schemas/SumeragiV2BlsProof"
    );
    assert_eq!(
        property_u64_keyword(
            schemas,
            "NativeAmxAttestationQc",
            "signers_bitmap",
            "minItems",
        ),
        Some(1)
    );
    assert_eq!(
        property_u64_keyword(
            schemas,
            "NativeAmxAttestationQc",
            "signers_bitmap",
            "maxItems",
        ),
        Some(16)
    );
    assert_eq!(
        property_ref(schemas, "NativeAmxAttestationQc", "bls_aggregate_signature"),
        "#/components/schemas/SumeragiV2BlsProof"
    );

    let descriptor_properties = schemas
        .get("NativeAmxParticipantLaneBlockDescriptor")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .expect("Native AMX participant descriptor properties");
    for field in ["accepted_candidate_indices", "accepted_transaction_hashes"] {
        let accepted = descriptor_properties
            .get(field)
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("Native AMX descriptor {field} schema"));
        assert_eq!(accepted.get("minItems").and_then(Value::as_u64), Some(1));
        assert_eq!(
            accepted.get("maxItems").and_then(Value::as_u64),
            Some(4_096)
        );
        assert_eq!(
            accepted.get("uniqueItems").and_then(Value::as_bool),
            Some(true)
        );
    }

    let body_schema = schemas
        .get("NativeAmxAttestationBody")
        .and_then(Value::as_object)
        .expect("native AMX body schema");
    let body_required = body_schema
        .get("required")
        .and_then(Value::as_array)
        .expect("native AMX body required fields");
    for field in [
        "round",
        "epoch",
        "chain_id_hash",
        "coordinator_lane_incarnation",
        "participant_lane_incarnation",
        "participant_previous_block_height",
        "participant_previous_block_descriptor_hash",
        "participant_lane_block_height",
        "participant_lane_block_view",
        "participant_proposal_hash",
        "participant_settlement_commitment",
        "participant_validator_set_hash",
        "participant_validator_count",
        "participant_min_quorum",
        "authority_context_height",
        "coordinator_lane_block_view",
        "coordinator_proposal_hash",
        "planned_coordinator_block_height",
    ] {
        assert!(
            body_required
                .iter()
                .any(|required| required.as_str() == Some(field)),
            "native AMX body must require {field}"
        );
    }
    assert!(
        !body_required
            .iter()
            .any(|required| required.as_str() == Some("coordinator_lane_block_height"))
    );
    let body_properties = body_schema
        .get("properties")
        .and_then(Value::as_object)
        .expect("native AMX body properties");
    for field in ["participant_validator_count", "participant_min_quorum"] {
        assert_eq!(
            property_u64_keyword(schemas, "NativeAmxAttestationBody", field, "maximum"),
            Some(128),
            "native AMX body must cap {field}"
        );
    }
    let body_phase = body_properties
        .get("phase")
        .and_then(Value::as_object)
        .expect("native AMX phase schema");
    assert_eq!(
        body_phase.get("$ref").and_then(Value::as_str),
        Some("#/components/schemas/NativeAmxPhase")
    );
    let native_phase = schemas
        .get("NativeAmxPhase")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .expect("native AMX tagged phase properties");
    let phase_values = native_phase
        .get("phase")
        .and_then(Value::as_object)
        .and_then(|phase| phase.get("enum"))
        .and_then(Value::as_array)
        .expect("native AMX phase enum");
    assert!(
        phase_values
            .iter()
            .any(|value| value.as_str() == Some("prepare"))
    );
    assert!(
        phase_values
            .iter()
            .any(|value| value.as_str() == Some("commit"))
    );
    assert_eq!(
        native_phase
            .get("detail")
            .and_then(Value::as_object)
            .and_then(|detail| detail.get("type"))
            .and_then(Value::as_str),
        Some("null")
    );

    for (schema_name, tag, values) in [
        (
            "LaneLiquidityProfile",
            "profile",
            &["Tier1", "Tier2", "Tier3"][..],
        ),
        (
            "LaneVolatilityClass",
            "bucket",
            &["Stable", "Elevated", "Dislocated"][..],
        ),
    ] {
        let properties = schemas
            .get(schema_name)
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("properties"))
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{schema_name} tagged enum properties"));
        let actual = properties
            .get(tag)
            .and_then(Value::as_object)
            .and_then(|tag| tag.get("enum"))
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("{schema_name}.{tag} enum"));
        for expected in values {
            assert!(
                actual.iter().any(|value| value.as_str() == Some(*expected)),
                "{schema_name}.{tag} must include {expected}"
            );
        }
    }
    assert_eq!(
        property_ref(schemas, "LaneSwapMetadata", "liquidity_profile"),
        "#/components/schemas/LaneLiquidityProfile"
    );
    assert_eq!(
        property_ref(schemas, "LaneSwapMetadata", "volatility_class"),
        "#/components/schemas/LaneVolatilityClass"
    );

    for field in [
        "total_local_amount",
        "total_xor_due",
        "total_xor_after_haircut",
        "total_xor_variance",
    ] {
        assert_eq!(
            property_ref(schemas, "LaneSettlementCommitment", field),
            "#/components/schemas/Quantity"
        );
    }
    for retired in [
        "total_local_micro",
        "total_xor_due_micro",
        "total_xor_after_haircut_micro",
        "total_xor_variance_micro",
    ] {
        assert!(
            !commitment_properties.contains_key(retired),
            "retired fixed-unit field leaked into the settlement schema: {retired}"
        );
    }
    let settlement_receipt_properties = schemas
        .get("LaneSettlementReceipt")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .expect("lane settlement receipt properties");
    assert_eq!(
        settlement_receipt_properties
            .get("source_id")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("pattern"))
            .and_then(Value::as_str),
        Some("^[0-9A-F]{64}$")
    );
    for field in [
        "local_amount",
        "xor_due",
        "xor_after_haircut",
        "xor_variance",
    ] {
        assert_eq!(
            property_ref(schemas, "LaneSettlementReceipt", field),
            "#/components/schemas/Quantity",
            "lane settlement receipt {field} must use the canonical Quantity schema"
        );
    }
    for retired in [
        "local_amount_micro",
        "xor_due_micro",
        "xor_after_haircut_micro",
        "xor_variance_micro",
    ] {
        assert!(
            !settlement_receipt_properties.contains_key(retired),
            "retired fixed-unit field leaked into the settlement receipt schema: {retired}"
        );
    }

    for (schema_name, field_name) in [
        ("NexusFeeReceipt", "lane_id"),
        ("NativeAmxAttestationBody", "coordinator_lane_id"),
        ("NativeAmxAttestationBody", "participant_lane_id"),
        ("NativeAmxLegRecord", "lane_id"),
        ("NativeAmxReceipt", "lane_id"),
        ("LaneSettlementCommitment", "lane_id"),
        ("LaneRelayEnvelope", "lane_id"),
    ] {
        assert_eq!(
            property_u64_keyword(schemas, schema_name, field_name, "maximum"),
            Some(u64::from(u32::MAX)),
            "{schema_name}.{field_name} must retain an unsigned uint32 maximum"
        );
    }
}





