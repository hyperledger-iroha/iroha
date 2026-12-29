

#[test]
fn signed_submission_routes_document_dual_error_envelopes() {
    let doc = generate_spec();

    for path in [uri::TRANSACTION, uri::TRANSACTION_ENTRYPOINT, uri::QUERY] {
        let post = openapi_operation(&doc, path, "post");
        let request_media = request_content(post);
        assert!(request_media.contains_key("application/json"));
        assert!(request_media.contains_key("application/x-norito"));
        assert!(!request_media.contains_key("application/octet-stream"));

        for status in ["400", "406", "415"] {
            let content = response_content(post, status);
            assert!(content.contains_key("application/json"));
            assert!(content.contains_key("application/x-norito"));
            let schema_ref = schema_ref(response_media_schema(post, status, "application/json"));
            assert_eq!(schema_ref, Some("#/components/schemas/ErrorEnvelope"));
        }
    }
}

#[test]
fn signed_transaction_submission_documents_exact_preadmission_contract() {
    let document = generate_spec();
    let responses = operation_responses(openapi_operation(&document, uri::TRANSACTION, "post"));

    assert_eq!(
        documented_reject_codes(responses, "400"),
        transaction_submission_bad_request_reject_codes()
    );
    assert_eq!(
        documented_reject_codes(responses, "403"),
        TRANSACTION_SUBMISSION_FORBIDDEN_REJECT_CODES
    );
    assert_eq!(
        documented_reject_codes(responses, "409"),
        TRANSACTION_SUBMISSION_CONFLICT_REJECT_CODES
    );
    assert_eq!(
        documented_reject_codes(responses, "429"),
        TRANSACTION_SUBMISSION_RATE_LIMIT_REJECT_CODES
    );
    assert_eq!(
        documented_reject_codes(responses, "503"),
        TRANSACTION_SUBMISSION_UNAVAILABLE_REJECT_CODES
    );
    for status in ["413", "415", "500", "502", "504"] {
        assert!(
            !response_documents_reject_code(responses, status),
            "transaction submission HTTP {status} must not claim a canonical reject code"
        );
    }
    let conflict_description = responses
        .get("409")
        .and_then(Value::as_object)
        .and_then(|response| response.get("description"))
        .and_then(Value::as_str)
        .expect("transaction submission 409 description");
    assert!(
        conflict_description.contains("already committed")
            && conflict_description.contains("already present"),
        "a duplicate response must be documented as existing admission state"
    );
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



#[test]
fn multisig_proposal_schemas_document_status_filters_and_lifecycle_fields() {
    let doc = generate_spec();
    assert_eq!(doc.get("openapi").and_then(Value::as_str), Some("3.1.0"));
    let schemas = component_schemas(&doc);
    for retired_schema in [
        "MultisigProposalsListRequest",
        "MultisigProposalsListResponse",
        "MultisigProposalsGetRequest",
        "MultisigProposalGetResponse",
    ] {
        assert!(
            !schemas.contains_key(retired_schema),
            "retired multisig proposal schema leaked into first-release OpenAPI: {retired_schema}"
        );
    }

    let query_request = schemas
        .get("MultisigProposalsQueryRequest")
        .and_then(Value::as_object)
        .expect("multisig proposals query request schema");
    assert_eq!(
        query_request
            .get("additionalProperties")
            .and_then(Value::as_bool),
        Some(false)
    );
    let query_properties = query_request
        .get("properties")
        .and_then(Value::as_object)
        .expect("multisig proposals query request properties");
    let status_schema = query_properties
        .get("status")
        .and_then(Value::as_object)
        .expect("proposal status filter schema");
    assert_eq!(
        status_schema.get("maxItems").and_then(Value::as_u64),
        Some(4)
    );
    assert_eq!(
        status_schema.get("uniqueItems").and_then(Value::as_bool),
        Some(true)
    );
    let request_status = status_schema
        .get("items")
        .and_then(Value::as_object)
        .and_then(|items| items.get("enum"))
        .and_then(Value::as_array)
        .expect("proposal status filter enum");
    let expected_request_status =
        norito::json!(["COLLECTING_SIGNATURES", "FINALIZED", "CANCELED", "EXPIRED"]);
    assert_eq!(
        request_status,
        expected_request_status
            .as_array()
            .expect("expected proposal status enum array")
    );

    let non_null_option = |field: &str| {
        query_properties
            .get(field)
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("oneOf"))
            .and_then(Value::as_array)
            .and_then(|alternatives| {
                alternatives.iter().find_map(|alternative| {
                    alternative
                        .as_object()
                        .filter(|schema| schema.get("type").and_then(Value::as_str) != Some("null"))
                })
            })
            .unwrap_or_else(|| panic!("proposal query {field} non-null schema"))
    };
    let limit = non_null_option("limit");
    assert_eq!(limit.get("minimum").and_then(Value::as_u64), Some(1));
    assert_eq!(
        limit.get("maximum").and_then(Value::as_u64),
        Some(crate::routing::MULTISIG_PROPOSALS_MAX_PAGE_LIMIT)
    );
    let cursor = non_null_option("cursor");
    assert_eq!(cursor.get("maxLength").and_then(Value::as_u64), Some(512));
    for field in ["cursor", "limit"] {
        assert!(
            query_properties
                .get(field)
                .and_then(Value::as_object)
                .and_then(|schema| schema.get("oneOf"))
                .and_then(Value::as_array)
                .is_some_and(|alternatives| alternatives.iter().any(|alternative| {
                    alternative.get("type").and_then(Value::as_str) == Some("null")
                }))
        );
    }

    for request_name in [
        "MultisigSpecRequest",
        "MultisigProposalsQueryRequest",
        "MultisigProposalsResolveRequest",
    ] {
        let request = schemas
            .get(request_name)
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{request_name} schema"));
        assert_eq!(
            request.get("additionalProperties").and_then(Value::as_bool),
            Some(false),
            "{request_name} must reject unknown top-level fields"
        );
        let properties = request
            .get("properties")
            .and_then(Value::as_object)
            .expect("closed request properties");
        assert!(properties.contains_key("multisig_account_id"));
        assert!(properties.contains_key("multisig_account_alias"));
        assert!(
            properties
                .get("multisig_account_id")
                .and_then(Value::as_object)
                .is_some_and(|schema| !schema.contains_key("maxLength")),
            "{request_name} must allow native multisig AccountIds up to the request-body limit"
        );
    }

    let resolve_request = schemas
        .get("MultisigProposalsResolveRequest")
        .and_then(Value::as_object)
        .expect("multisig proposal resolve request schema");
    assert_eq!(
        resolve_request
            .get("allOf")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(2),
        "resolve must require one authority selector and one proposal selector"
    );

    let query_response = schemas
        .get("MultisigProposalsQueryResponse")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .expect("multisig proposal query response properties");
    assert_eq!(
        query_response
            .get("proposals")
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("maxItems"))
            .and_then(Value::as_u64),
        Some(crate::routing::MULTISIG_PROPOSALS_MAX_PAGE_LIMIT)
    );
    assert!(query_response.contains_key("next_cursor"));

    let nullable_intent_schema = norito::json!({ "$ref": "#/components/schemas/JsonValue" });
    let nullable_terminal_timestamp_schema = norito::json!({
        "oneOf": [
            { "type": "integer", "format": "uint64" },
            { "type": "null" }
        ]
    });
    for schema_name in ["MultisigProposalEntry", "MultisigProposalResolveResponse"] {
        let schema = schemas
            .get(schema_name)
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{schema_name} schema"));
        let required = schema
            .get("required")
            .and_then(Value::as_array)
            .expect("required fields");
        for field in ["operation_type", "proposal", "status"] {
            assert!(
                required.iter().any(|value| value.as_str() == Some(field)),
                "{schema_name} must require {field}"
            );
        }
        let properties = schema
            .get("properties")
            .and_then(Value::as_object)
            .expect("proposal properties");
        assert_eq!(
            properties.get("intent"),
            Some(&nullable_intent_schema),
            "{schema_name}.intent must use the null-capable JsonValue schema without the retired OpenAPI 3.0 nullable keyword"
        );
        assert_eq!(
            properties.get("terminal_at_ms"),
            Some(&nullable_terminal_timestamp_schema),
            "{schema_name}.terminal_at_ms must explicitly model integer-or-null under OpenAPI 3.1"
        );
        let status_values = properties
            .get("status")
            .and_then(Value::as_object)
            .and_then(|status| status.get("enum"))
            .and_then(Value::as_array)
            .expect("proposal response status enum");
        assert_eq!(status_values, request_status);
    }
}




#[test]
fn bridge_finality_v2_schemas_are_exact_closed_and_bounded() {
    fn schema<'a>(schemas: &'a Map, name: &str) -> &'a Map {
        object_schema(schemas, name)
    }

    fn string_set(value: Option<&Value>, label: &str) -> Vec<String> {
        let mut values = value
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("{label} must be an array"))
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .unwrap_or_else(|| panic!("{label} entries must be strings"))
                    .to_owned()
            })
            .collect::<Vec<_>>();
        values.sort_unstable();
        values
    }

    fn assert_closed_shape(schemas: &Map, name: &str, required: &[&str], properties: &[&str]) {
        let schema = schema(schemas, name);
        assert_eq!(
            schema.get("additionalProperties"),
            Some(&Value::Bool(false)),
            "{name} must reject unknown fields"
        );
        let mut expected_required = required
            .iter()
            .map(|field| (*field).to_owned())
            .collect::<Vec<_>>();
        expected_required.sort_unstable();
        assert_eq!(
            string_set(schema.get("required"), &format!("{name}.required")),
            expected_required,
            "{name} required-field drift"
        );
        let mut actual_properties = schema
            .get("properties")
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{name}.properties must be an object"))
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        actual_properties.sort_unstable();
        let mut expected_properties = properties
            .iter()
            .map(|field| (*field).to_owned())
            .collect::<Vec<_>>();
        expected_properties.sort_unstable();
        assert_eq!(
            actual_properties, expected_properties,
            "{name} property-set drift"
        );
    }

    fn property<'a>(schemas: &'a Map, schema_name: &str, field: &str) -> &'a Map {
        schema_properties(schema(schemas, schema_name), schema_name)
            .get(field)
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("missing {schema_name}.{field} schema"))
    }

    fn assert_ref(schemas: &Map, schema_name: &str, field: &str, expected: &str) {
        assert_eq!(
            property(schemas, schema_name, field)
                .get("$ref")
                .and_then(Value::as_str),
            Some(expected),
            "{schema_name}.{field} reference drift"
        );
    }

    let schemas = openapi_schemas();
    let max_validators =
        u64::try_from(iroha_data_model::block::consensus_v2::MAX_VALIDATORS_PER_HEIGHT)
            .expect("Sumeragi validator bound must fit in u64");
    assert_closed_shape(
        &schemas,
        "BridgeFinalityProof",
        &["version", "block_header", "finality_artifact"],
        &["version", "block_header", "finality_artifact"],
    );
    assert_closed_shape(
        &schemas,
        "BridgeFinalityAttestationV1",
        &["body", "signature"],
        &["body", "signature"],
    );
    assert_closed_shape(
        &schemas,
        "SumeragiV2FinalityArtifact",
        &[
            "format_version",
            "protocol_version",
            "height",
            "height_context",
            "subject",
            "block_hash",
            "commit_qc",
            "validator_set_pops",
        ],
        &[
            "format_version",
            "protocol_version",
            "height",
            "height_context",
            "subject",
            "block_hash",
            "commit_qc",
            "validator_set_pops",
        ],
    );
    assert_closed_shape(
        &schemas,
        "SumeragiV2HeightContext",
        &[
            "chain_id",
            "protocol_version",
            "height",
            "epoch",
            "epoch_end_height",
            "mode",
            "roster",
            "quorum",
            "nexus_amx_context_hash",
            "execution_policy_hash",
            "da_layout",
            "leader_seed",
        ],
        &[
            "chain_id",
            "protocol_version",
            "height",
            "epoch",
            "epoch_end_height",
            "next_epoch_snapshot",
            "mode",
            "parent_commit_qc",
            "roster",
            "quorum",
            "nexus_amx_context_hash",
            "execution_policy_hash",
            "da_layout",
            "leader_seed",
        ],
    );
    assert_closed_shape(
        &schemas,
        "SumeragiV2ValidatorPower",
        &["validator", "power"],
        &["validator", "power"],
    );
    assert_closed_shape(
        &schemas,
        "SumeragiV2DualQuorum",
        &["min_signers", "total_power"],
        &["min_signers", "total_power"],
    );
    assert_closed_shape(
        &schemas,
        "SumeragiV2BlockSubject",
        &["block_hash", "payload_hash"],
        &["parent_block_hash", "block_hash", "payload_hash"],
    );
    assert_closed_shape(
        &schemas,
        "SumeragiV2MergeCarrierCommitment",
        &["version", "entry_hash"],
        &["version", "entry_hash"],
    );
    assert_closed_shape(
        &schemas,
        "SumeragiV2ExecutionCommitment",
        &[
            "parent_state_root",
            "post_state_root",
            "ordinary_writes_root",
            "topup_anchor_count",
            "native_amx_application_manifest_version",
            "native_amx_application_manifest_root",
            "native_amx_application_manifest_count",
            "merge_carrier",
            "executed_block_wire_len",
            "executed_block_wire_hash",
        ],
        &[
            "parent_state_root",
            "post_state_root",
            "ordinary_writes_root",
            "topup_anchor_root",
            "topup_anchor_count",
            "native_amx_application_manifest_version",
            "native_amx_application_manifest_root",
            "native_amx_application_manifest_count",
            "merge_carrier",
            "executed_block_wire_len",
            "executed_block_wire_hash",
        ],
    );
    for certificate in [
        "SumeragiV2QuorumCertificate",
        "SumeragiV2CommitQuorumCertificate",
    ] {
        assert_closed_shape(
            &schemas,
            certificate,
            &[
                "round",
                "phase",
                "subject",
                "execution_commitment",
                "signers",
                "aggregate_signature",
            ],
            &[
                "round",
                "phase",
                "subject",
                "execution_commitment",
                "signers",
                "aggregate_signature",
            ],
        );
    }
    assert_closed_shape(
        &schemas,
        "SumeragiV2FinalizedNextEpochSnapshot",
        &[
            "epoch",
            "epoch_end_height",
            "mode",
            "roster",
            "validator_set_pops",
            "quorum",
            "leader_seed",
        ],
        &[
            "epoch",
            "epoch_end_height",
            "mode",
            "roster",
            "validator_set_pops",
            "quorum",
            "leader_seed",
        ],
    );
    assert_closed_shape(
        &schemas,
        "BridgeCommitment",
        &[
            "chain_id",
            "height_context_id",
            "block_height",
            "block_hash",
        ],
        &[
            "chain_id",
            "height_context_id",
            "block_height",
            "block_hash",
        ],
    );
    assert_closed_shape(
        &schemas,
        "BridgeFinalityBundle",
        &["commitment", "finality_proof"],
        &["commitment", "finality_proof"],
    );
    assert_closed_shape(
        &schemas,
        "BlockHeader",
        &[
            "height",
            "prev_block_hash",
            "merkle_root",
            "result_merkle_root",
            "da_proof_policies_hash",
            "da_commitments_hash",
            "da_pin_intents_hash",
            "prev_roster_evidence_hash",
            "sccp_commitment_root",
            "creation_time_ms",
            "view_change_index",
            "confidential_features",
        ],
        &[
            "height",
            "prev_block_hash",
            "merkle_root",
            "result_merkle_root",
            "da_proof_policies_hash",
            "da_commitments_hash",
            "da_pin_intents_hash",
            "prev_roster_evidence_hash",
            "npos_effects_hash",
            "sccp_commitment_root",
            "creation_time_ms",
            "view_change_index",
            "confidential_features",
            "execution_context_hash",
        ],
    );

    assert_eq!(
        property(&schemas, "BridgeFinalityProof", "version")
            .get("enum")
            .and_then(Value::as_array),
        Some(&vec![Value::from(2_u64)])
    );
    for (schema_name, field, version) in [
        ("SumeragiV2FinalityArtifact", "format_version", 4_u64),
        ("SumeragiV2FinalityArtifact", "protocol_version", 4_u64),
        ("SumeragiV2HeightContext", "protocol_version", 4_u64),
    ] {
        assert_eq!(
            property(&schemas, schema_name, field)
                .get("enum")
                .and_then(Value::as_array),
            Some(&vec![Value::from(version)]),
            "{schema_name}.{field} must be version-exact"
        );
    }

    let roster = property(&schemas, "SumeragiV2HeightContext", "roster");
    assert_eq!(roster.get("minItems").and_then(Value::as_u64), Some(1));
    assert_eq!(
        roster.get("maxItems").and_then(Value::as_u64),
        Some(max_validators)
    );
    assert_eq!(
        roster.get("uniqueItems").and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        roster
            .get("items")
            .and_then(Value::as_object)
            .and_then(|items| items.get("$ref"))
            .and_then(Value::as_str),
        Some("#/components/schemas/SumeragiV2ValidatorPower")
    );
    assert_eq!(
        property(&schemas, "SumeragiV2ValidatorPower", "power")
            .get("minimum")
            .and_then(Value::as_u64),
        Some(1)
    );
    assert_ref(
        &schemas,
        "SumeragiV2ValidatorPower",
        "validator",
        "#/components/schemas/SumeragiV2BlsValidatorId",
    );
    assert_eq!(
        schema(&schemas, "SumeragiV2BlsValidatorId")
            .get("pattern")
            .and_then(Value::as_str),
        Some("^ea0130[0-9A-F]{96}$")
    );

    for owner in [
        "SumeragiV2FinalityArtifact",
        "SumeragiV2FinalizedNextEpochSnapshot",
    ] {
        let pops = property(&schemas, owner, "validator_set_pops");
        assert_eq!(pops.get("minItems").and_then(Value::as_u64), Some(1));
        assert_eq!(
            pops.get("maxItems").and_then(Value::as_u64),
            Some(max_validators)
        );
        assert_eq!(
            pops.get("items")
                .and_then(Value::as_object)
                .and_then(|items| items.get("$ref"))
                .and_then(Value::as_str),
            Some("#/components/schemas/SumeragiV2BlsProof")
        );
    }
    let bls_proof = schema(&schemas, "SumeragiV2BlsProof");
    assert_eq!(bls_proof.get("minItems").and_then(Value::as_u64), Some(96));
    assert_eq!(bls_proof.get("maxItems").and_then(Value::as_u64), Some(96));
    let bls_byte = bls_proof
        .get("items")
        .and_then(Value::as_object)
        .expect("BLS proof byte schema");
    assert_eq!(bls_byte.get("minimum").and_then(Value::as_u64), Some(0));
    assert_eq!(bls_byte.get("maximum").and_then(Value::as_u64), Some(255));

    for certificate in [
        "SumeragiV2QuorumCertificate",
        "SumeragiV2CommitQuorumCertificate",
    ] {
        let signers = property(&schemas, certificate, "signers");
        assert_eq!(signers.get("minItems").and_then(Value::as_u64), Some(1));
        assert_eq!(
            signers.get("maxItems").and_then(Value::as_u64),
            Some(max_validators)
        );
        assert_eq!(
            signers.get("uniqueItems").and_then(Value::as_bool),
            Some(true)
        );
    }
    assert_eq!(
        property(&schemas, "SumeragiV2FinalizedNextEpochSnapshot", "roster")
            .get("maxItems")
            .and_then(Value::as_u64),
        Some(max_validators)
    );
    assert_eq!(
        property(&schemas, "SumeragiV2DualQuorum", "min_signers")
            .get("maximum")
            .and_then(Value::as_u64),
        Some(max_validators)
    );
    assert_ref(
        &schemas,
        "SumeragiV2MergeCarrierCommitment",
        "entry_hash",
        "#/components/schemas/Hash",
    );
    assert_eq!(
        property(&schemas, "SumeragiV2MergeCarrierCommitment", "version")
            .get("const")
            .and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        property(&schemas, "SumeragiV2ExecutionCommitment", "merge_carrier")
            .get("oneOf")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(2),
        "merge_carrier must admit exactly null or the V1 tagged commitment"
    );
    let executed_wire_len = property(
        &schemas,
        "SumeragiV2ExecutionCommitment",
        "executed_block_wire_len",
    );
    assert_eq!(
        executed_wire_len.get("format").and_then(Value::as_str),
        Some("uint64")
    );
    assert_eq!(
        executed_wire_len.get("minimum").and_then(Value::as_u64),
        Some(1),
        "executed_block_wire_len must exclude zero"
    );
    assert_ref(
        &schemas,
        "SumeragiV2FinalityArtifact",
        "commit_qc",
        "#/components/schemas/SumeragiV2CommitQuorumCertificate",
    );
    for certificate in [
        "SumeragiV2QuorumCertificate",
        "SumeragiV2CommitQuorumCertificate",
    ] {
        assert_ref(
            &schemas,
            certificate,
            "execution_commitment",
            "#/components/schemas/SumeragiV2ExecutionCommitment",
        );
    }
    let topup_count = property(
        &schemas,
        "SumeragiV2ExecutionCommitment",
        "topup_anchor_count",
    );
    assert_eq!(topup_count.get("minimum").and_then(Value::as_u64), Some(0));
    assert_eq!(
        topup_count.get("maximum").and_then(Value::as_u64),
        Some(u64::from(
            iroha_data_model::block::consensus_v2::MAX_KAGEMUSHA_TOPUP_ANCHORS_PER_BLOCK,
        ))
    );
    assert_eq!(
        schema(&schemas, "SumeragiV2ExecutionCommitment")
            .get("oneOf")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(2),
        "top-up root/count presence must be encoded as an exact two-branch contract"
    );
    let native_manifest_version = property(
        &schemas,
        "SumeragiV2ExecutionCommitment",
        "native_amx_application_manifest_version",
    );
    assert_eq!(
        native_manifest_version.get("const").and_then(Value::as_u64),
        Some(u64::from(
            iroha_data_model::block::consensus_v2::NATIVE_AMX_APPLICATION_MANIFEST_VERSION,
        ))
    );
    let native_manifest_count = property(
        &schemas,
        "SumeragiV2ExecutionCommitment",
        "native_amx_application_manifest_count",
    );
    assert_eq!(
        native_manifest_count.get("minimum").and_then(Value::as_u64),
        Some(0)
    );
    assert_eq!(
        native_manifest_count.get("maximum").and_then(Value::as_u64),
        Some(u64::from(
            iroha_data_model::block::consensus_v2::MAX_NATIVE_AMX_APPLICATION_MANIFEST_LEAVES,
        ))
    );
    assert_eq!(
        schema(&schemas, "SumeragiV2ExecutionCommitment")
            .get("allOf")
            .and_then(Value::as_array)
            .and_then(|all_of| all_of.first())
            .and_then(Value::as_object)
            .and_then(|manifest_contract| manifest_contract.get("oneOf"))
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(2),
        "Native AMX manifest count/root emptiness must be encoded as an exact two-branch contract"
    );
    assert_eq!(
        property(&schemas, "SumeragiV2CommitPhase", "phase")
            .get("enum")
            .and_then(Value::as_array),
        Some(&vec![Value::from("commit")])
    );
    let context_id = schema(&schemas, "SumeragiV2HeightContextId");
    assert_eq!(context_id.get("minItems").and_then(Value::as_u64), Some(1));
    assert_eq!(context_id.get("maxItems").and_then(Value::as_u64), Some(1));

    let mut bridge_components = Map::new();
    for name in [
        "BridgeFinalityProof",
        "BridgeFinalityAttestationBodyV1",
        "BridgeFinalityAttestationV1",
        "BridgeCommitment",
        "BridgeFinalityBundle",
        "SumeragiV2FinalityArtifact",
        "SumeragiV2FinalizedNextEpochSnapshot",
        "SumeragiV2HeightContext",
        "SumeragiV2ValidatorPower",
        "SumeragiV2DualQuorum",
        "SumeragiV2BlockSubject",
        "SumeragiV2MergeCarrierCommitment",
        "SumeragiV2ExecutionCommitment",
        "SumeragiV2QuorumCertificate",
        "SumeragiV2CommitQuorumCertificate",
    ] {
        bridge_components.insert(
            name.to_owned(),
            schemas
                .get(name)
                .unwrap_or_else(|| panic!("missing bridge component {name}"))
                .clone(),
        );
    }
    let serialized = norito::json::to_string(&Value::Object(bridge_components))
        .expect("serialize bridge finality schemas");
    for retired in [
        "authority_set",
        "next_authority_set",
        "justification",
        "signatures",
        "validator_set_hash",
        "validator_set_hash_version",
        "validator_set",
        "subject_block_hash",
        "mode_tag",
        "highest_qc",
        "aggregate",
        "signers_bitmap",
        "bls_aggregate_signature",
        "mmr_root",
        "mmr_leaf_index",
        "mmr_peaks",
    ] {
        assert!(
            !serialized.contains(&format!("\"{retired}\"")),
            "retired v1 bridge-finality field `{retired}` reappeared"
        );
    }
}

#[test]
fn bridge_finality_schema_matches_norito_json_and_decoder_rejects_v1_fields() {
    let fixture = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let proof = iroha_sccp::decode_taira_bridge_finality_proof(&fixture.bundle.finality_proof)
        .expect("decode exact SCCP v2 finality fixture");
    let value = norito::json::to_value(&proof).expect("serialize exact finality proof");
    let proof_object = value.as_object().expect("proof JSON object");
    let mut proof_fields = proof_object.keys().map(String::as_str).collect::<Vec<_>>();
    proof_fields.sort_unstable();
    assert_eq!(
        proof_fields,
        ["block_header", "finality_artifact", "version"]
    );

    let header = proof_object
        .get("block_header")
        .and_then(Value::as_object)
        .expect("block header JSON object");
    for required in [
        "height",
        "prev_block_hash",
        "merkle_root",
        "result_merkle_root",
        "da_proof_policies_hash",
        "da_commitments_hash",
        "da_pin_intents_hash",
        "prev_roster_evidence_hash",
        "sccp_commitment_root",
        "creation_time_ms",
        "view_change_index",
        "confidential_features",
    ] {
        assert!(
            header.contains_key(required),
            "serialized block header omitted required JSON field {required}"
        );
    }
    assert!(!header.contains_key("npos_effects_hash"));
    assert!(!header.contains_key("execution_context_hash"));
    let expected_commitment_root = hex::encode_upper(fixture.bundle.commitment_root);
    assert_eq!(
        header.get("sccp_commitment_root").and_then(Value::as_str),
        Some(expected_commitment_root.as_str())
    );

    let document = generate_spec();
    let schemas = component_schemas(&document);
    let bytes32 = schemas
        .get("SumeragiV2Bytes32")
        .and_then(Value::as_object)
        .expect("Sumeragi v2 bytes32 schema");
    assert_eq!(bytes32.get("type").and_then(Value::as_str), Some("string"));
    assert_eq!(bytes32.get("minLength").and_then(Value::as_u64), Some(64));
    assert_eq!(bytes32.get("maxLength").and_then(Value::as_u64), Some(64));
    assert_eq!(
        bytes32.get("pattern").and_then(Value::as_str),
        Some("^[0-9A-F]{64}$")
    );
    let fixed_bytes32 = schemas
        .get("SumeragiV2Fixed32ByteArray")
        .and_then(Value::as_object)
        .expect("Sumeragi v2 fixed bytes32 adapter schema");
    assert_eq!(
        fixed_bytes32.get("type").and_then(Value::as_str),
        Some("array")
    );
    assert_eq!(
        fixed_bytes32.get("minItems").and_then(Value::as_u64),
        Some(32)
    );
    assert_eq!(
        fixed_bytes32.get("maxItems").and_then(Value::as_u64),
        Some(32)
    );

    let artifact = proof_object
        .get("finality_artifact")
        .and_then(Value::as_object)
        .expect("v2 artifact JSON object");
    let mut artifact_fields = artifact.keys().map(String::as_str).collect::<Vec<_>>();
    artifact_fields.sort_unstable();
    assert_eq!(
        artifact_fields,
        [
            "block_hash",
            "commit_qc",
            "format_version",
            "height",
            "height_context",
            "protocol_version",
            "subject",
            "validator_set_pops",
        ]
    );
    assert_eq!(
        artifact.get("format_version").and_then(Value::as_u64),
        Some(4)
    );
    assert_eq!(
        artifact.get("protocol_version").and_then(Value::as_u64),
        Some(4)
    );
    let context = artifact
        .get("height_context")
        .and_then(Value::as_object)
        .expect("height context JSON object");
    assert_eq!(
        context.get("protocol_version").and_then(Value::as_u64),
        Some(4)
    );
    assert!(!context.contains_key("next_epoch_snapshot"));
    assert!(!context.contains_key("parent_commit_qc"));
    let mode = context
        .get("mode")
        .and_then(Value::as_object)
        .expect("adjacently tagged consensus mode");
    assert_eq!(mode.get("mode").and_then(Value::as_str), Some("npos"));
    assert_eq!(mode.get("details"), Some(&Value::Null));
    let encoding = context
        .get("da_layout")
        .and_then(Value::as_object)
        .and_then(|layout| layout.get("encoding"))
        .and_then(Value::as_object)
        .expect("adjacently tagged payload encoding");
    assert_eq!(
        encoding.get("encoding").and_then(Value::as_str),
        Some("plain")
    );
    assert_eq!(encoding.get("details"), Some(&Value::Null));

    let roster = context
        .get("roster")
        .and_then(Value::as_array)
        .expect("powered roster array");
    assert_eq!(roster.len(), 4);
    for validator in roster {
        let validator = validator.as_object().expect("validator-power object");
        let public_key = validator
            .get("validator")
            .and_then(Value::as_str)
            .expect("validator id string");
        assert_eq!(public_key.len(), 102);
        assert!(public_key.starts_with("ea0130"));
        assert!(
            public_key[6..]
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'A'..=b'F').contains(&byte))
        );
        assert!(validator.get("power").and_then(Value::as_u64).is_some());
    }
    let quorum = context
        .get("quorum")
        .and_then(Value::as_object)
        .expect("dual quorum object");
    assert_eq!(quorum.len(), 2);
    assert!(quorum.get("min_signers").and_then(Value::as_u64).is_some());
    assert!(quorum.get("total_power").and_then(Value::as_u64).is_some());

    let subject = artifact
        .get("subject")
        .and_then(Value::as_object)
        .expect("block subject object");
    assert!(!subject.contains_key("parent_block_hash"));
    for hash_field in ["block_hash", "payload_hash"] {
        let hash = subject
            .get(hash_field)
            .and_then(Value::as_str)
            .expect("canonical hash literal");
        assert!(hash.starts_with("hash:"));
        assert_eq!(hash.len(), 74);
    }

    let commit_qc = artifact
        .get("commit_qc")
        .and_then(Value::as_object)
        .expect("commit QC object");
    let phase = commit_qc
        .get("phase")
        .and_then(Value::as_object)
        .expect("adjacently tagged commit phase");
    assert_eq!(phase.get("phase").and_then(Value::as_str), Some("commit"));
    assert_eq!(phase.get("details"), Some(&Value::Null));
    assert!(
        commit_qc
            .get("round")
            .and_then(Value::as_object)
            .and_then(|round| round.get("context_id"))
            .and_then(Value::as_array)
            .is_some_and(|context_id| context_id.len() == 1)
    );
    let execution_commitment = commit_qc
        .get("execution_commitment")
        .and_then(Value::as_object)
        .expect("mandatory execution commitment object");
    let mut execution_fields = execution_commitment
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    execution_fields.sort_unstable();
    assert_eq!(
        execution_fields,
        [
            "executed_block_wire_hash",
            "executed_block_wire_len",
            "native_amx_application_manifest_count",
            "native_amx_application_manifest_root",
            "native_amx_application_manifest_version",
            "merge_carrier",
            "ordinary_writes_root",
            "parent_state_root",
            "post_state_root",
            "topup_anchor_count",
        ],
        "zero-top-up commitment must omit only its optional top-up root"
    );
    for root in [
        "parent_state_root",
        "post_state_root",
        "ordinary_writes_root",
        "native_amx_application_manifest_root",
    ] {
        assert!(
            execution_commitment
                .get(root)
                .and_then(Value::as_str)
                .is_some_and(|hash| hash.starts_with("hash:") && hash.len() == 74),
            "execution commitment omitted canonical {root}"
        );
    }
    assert_eq!(
        execution_commitment.get("merge_carrier"),
        Some(&Value::Null),
        "ordinary finality commitment must serialize an explicit null merge carrier"
    );
    assert!(
        execution_commitment
            .get("executed_block_wire_len")
            .and_then(Value::as_u64)
            .is_some_and(|len| len > 0),
        "execution commitment must serialize the exact non-zero block wire length"
    );
    assert_eq!(
        execution_commitment
            .get("topup_anchor_count")
            .and_then(Value::as_u64),
        Some(0)
    );
    assert_eq!(
        execution_commitment
            .get("native_amx_application_manifest_version")
            .and_then(Value::as_u64),
        Some(u64::from(
            iroha_data_model::block::consensus_v2::NATIVE_AMX_APPLICATION_MANIFEST_VERSION,
        ))
    );
    assert_eq!(
        execution_commitment
            .get("native_amx_application_manifest_count")
            .and_then(Value::as_u64),
        Some(0)
    );
    let expected_native_manifest_empty_root = norito::json::to_value(
        &iroha_data_model::block::consensus_v2::native_amx_application_manifest_empty_root(),
    )
    .expect("serialize canonical Native AMX application manifest empty root");
    assert_eq!(
        execution_commitment.get("native_amx_application_manifest_root"),
        Some(&expected_native_manifest_empty_root)
    );
    assert!(
        commit_qc
            .get("aggregate_signature")
            .and_then(Value::as_array)
            .is_some_and(|signature| signature.len() == 96)
    );

    let pops = artifact
        .get("validator_set_pops")
        .and_then(Value::as_array)
        .expect("validator PoP array");
    assert_eq!(pops.len(), roster.len());
    assert!(pops.iter().all(|pop| {
        pop.as_array().is_some_and(|bytes| {
            bytes.len() == 96
                && bytes
                    .iter()
                    .all(|byte| byte.as_u64().is_some_and(|byte| byte <= 255))
        })
    }));

    let mut missing_execution = value.clone();
    let removed = missing_execution
        .as_object_mut()
        .and_then(|proof| proof.get_mut("finality_artifact"))
        .and_then(Value::as_object_mut)
        .and_then(|artifact| artifact.get_mut("commit_qc"))
        .and_then(Value::as_object_mut)
        .expect("mutable commit QC object")
        .remove("execution_commitment");
    assert!(
        removed.is_some(),
        "fixture commit QC must carry execution commitment"
    );
    assert!(
        norito::json::from_value::<iroha_data_model::bridge::BridgeFinalityProof>(
            missing_execution,
        )
        .is_err(),
        "BridgeFinalityProof JSON decoder accepted a CommitQC without its execution commitment"
    );

    for retired in [
        "height",
        "chain_id",
        "block_hash",
        "commit_qc",
        "validator_set_pops",
        "authority_set",
        "next_authority_set",
        "justification",
        "signatures",
        "validator_set_hash",
        "validator_set_hash_version",
        "validator_set",
        "subject_block_hash",
        "parent_state_root",
        "post_state_root",
        "mode_tag",
        "highest_qc",
        "aggregate",
        "signers_bitmap",
        "bls_aggregate_signature",
    ] {
        let mut hostile = value.clone();
        hostile
            .as_object_mut()
            .expect("proof JSON object")
            .insert(retired.to_owned(), Value::Null);
        assert!(
            norito::json::from_value::<iroha_data_model::bridge::BridgeFinalityProof>(hostile)
                .is_err(),
            "BridgeFinalityProof JSON decoder accepted retired v1 field {retired}"
        );
    }
}

