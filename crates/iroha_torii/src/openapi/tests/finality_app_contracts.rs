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
        Some(u64::from(
            iroha_data_model::block::consensus_v2::PROTOCOL_VERSION
        ))
    );
    let context = artifact
        .get("height_context")
        .and_then(Value::as_object)
        .expect("height context JSON object");
    assert_eq!(
        context.get("protocol_version").and_then(Value::as_u64),
        Some(u64::from(
            iroha_data_model::block::consensus_v2::PROTOCOL_VERSION
        ))
    );
    assert!(!context.contains_key("next_epoch_snapshot"));
    assert!(!context.contains_key("parent_commit_qc"));
    assert!(!context.contains_key("snapshot_bootstrap"));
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
        Some("reed_solomon16")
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
    assert_eq!(commit_qc.get("proposal_round"), commit_qc.get("round"));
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

#[test]
fn generated_spec_documents_soracloud_private_uploaded_model_routes() {
    let doc = generate_spec();
    let paths = doc
        .get("paths")
        .and_then(Value::as_object)
        .expect("paths section");
    assert!(paths.contains_key("/v1/soracloud/status"));
    assert!(paths.contains_key("/v1/soracloud/hf/deploy"));
    assert!(paths.contains_key("/v1/soracloud/model/upload/private/execute"));
    assert!(paths.contains_key("/v1/soracloud/model/upload/private/receipts"));
    let status_description = paths
        .get("/v1/soracloud/status")
        .and_then(Value::as_object)
        .and_then(|path| path.get("get"))
        .and_then(Value::as_object)
        .and_then(|get| get.get("description"))
        .and_then(Value::as_str)
        .expect("Soracloud status description");
    assert!(status_description.contains("configured_lane_count"));
    assert!(status_description.contains("declared_lane_count"));
    assert!(status_description.contains("active lane ids/count"));
    assert!(status_description.contains("autoscale-capacity lane ids/count"));

    let hf_deploy = paths
        .get("/v1/soracloud/hf/deploy")
        .and_then(Value::as_object)
        .and_then(|path| path.get("post"))
        .and_then(Value::as_object)
        .expect("Soracloud HF deploy POST operation");
    assert_eq!(
        hf_deploy
            .get(SORACLOUD_HF_DEPLOY_CONTRACT_EXTENSION)
            .and_then(Value::as_str),
        Some(SORACLOUD_HF_DEPLOY_CONTRACT_V1)
    );
    assert_eq!(
        hf_deploy
            .get("responses")
            .and_then(Value::as_object)
            .and_then(|responses| responses.get("200"))
            .and_then(Value::as_object)
            .and_then(|response| response.get("content"))
            .and_then(Value::as_object)
            .and_then(|content| content.get("application/json"))
            .and_then(Value::as_object)
            .and_then(|media| media.get("schema"))
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("$ref"))
            .and_then(Value::as_str),
        Some("#/components/schemas/SoracloudHfDeployDraftV1")
    );
    let documented_headers = hf_deploy
        .get("parameters")
        .and_then(Value::as_array)
        .expect("Soracloud HF deploy canonical request headers");
    for header in [
        "X-Iroha-Account",
        "X-Iroha-Signature",
        "X-Iroha-Timestamp-Ms",
        "X-Iroha-Nonce",
        "X-Iroha-Witness",
    ] {
        assert!(
            documented_headers.iter().any(|parameter| {
                parameter
                    .as_object()
                    .and_then(|parameter| parameter.get("name"))
                    .and_then(Value::as_str)
                    == Some(header)
            }),
            "Soracloud HF deploy header missing {header}"
        );
    }

    let schemas = doc
        .get("components")
        .and_then(|components| components.get("schemas"))
        .and_then(Value::as_object)
        .expect("schema section");
    let hf_draft = schemas
        .get("SoracloudHfDeployDraftV1")
        .and_then(Value::as_object)
        .expect("Soracloud HF deploy draft schema");
    assert_eq!(
        hf_draft
            .get(SORACLOUD_HF_DEPLOY_CONTRACT_EXTENSION)
            .and_then(Value::as_str),
        Some(SORACLOUD_HF_DEPLOY_CONTRACT_V1)
    );
    let tx_instructions = hf_draft
        .get("properties")
        .and_then(Value::as_object)
        .and_then(|properties| properties.get("tx_instructions"))
        .and_then(Value::as_object)
        .expect("Soracloud HF deploy draft tx_instructions schema");
    assert_eq!(
        tx_instructions.get("minItems").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        tx_instructions.get("maxItems").and_then(Value::as_u64),
        Some(3)
    );
    let payload_hex = schemas
        .get("SoracloudTxInstruction")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .and_then(|properties| properties.get("payload_hex"))
        .and_then(Value::as_object)
        .expect("Soracloud transaction instruction payload_hex schema");
    assert_eq!(
        payload_hex.get("pattern").and_then(Value::as_str),
        Some("^(?:[0-9a-f]{2})+$")
    );
    let response = schemas
        .get("PrivateUploadedModelReceiptListResponse")
        .and_then(Value::as_object)
        .expect("receipt-list schema");
    let properties = response
        .get("properties")
        .and_then(Value::as_object)
        .expect("receipt-list properties");
    for key in [
        "total",
        "returned_items",
        "remaining_items",
        "has_more",
        "count_mode",
        "continue_cursor",
    ] {
        assert!(properties.contains_key(key), "metadata field missing {key}");
    }
}

#[test]
fn generated_spec_documents_app_query_page_metadata() {
    let doc = generate_spec();
    let paths = doc
        .get("paths")
        .and_then(Value::as_object)
        .expect("paths section");
    for (path, method, expected_ref) in [
        (
            "/v1/accounts",
            "get",
            "#/components/schemas/AccountListResponse",
        ),
        (
            "/v1/accounts/query",
            "post",
            "#/components/schemas/AccountQueryResponse",
        ),
        (
            "/v1/domains",
            "get",
            "#/components/schemas/DomainListResponse",
        ),
        (
            "/v1/domains/query",
            "post",
            "#/components/schemas/DomainQueryResponse",
        ),
        (
            "/v1/accounts/{account_id}/assets",
            "get",
            "#/components/schemas/AccountAssetListResponse",
        ),
        (
            "/v1/accounts/{account_id}/assets/query",
            "post",
            "#/components/schemas/AccountAssetQueryResponse",
        ),
        (
            "/v1/assets/definitions",
            "get",
            "#/components/schemas/AssetDefinitionListResponse",
        ),
        (
            "/v1/assets/definitions/query",
            "post",
            "#/components/schemas/AssetDefinitionQueryResponse",
        ),
        (
            "/v1/assets/{definition_id}/holders",
            "get",
            "#/components/schemas/AssetHolderListResponse",
        ),
        (
            "/v1/assets/{definition_id}/holders/query",
            "post",
            "#/components/schemas/AssetHolderQueryResponse",
        ),
        ("/v1/nfts", "get", "#/components/schemas/NftListResponse"),
        (
            "/v1/nfts/query",
            "post",
            "#/components/schemas/NftQueryResponse",
        ),
        ("/v1/rwas", "get", "#/components/schemas/RwaListResponse"),
        (
            "/v1/rwas/query",
            "post",
            "#/components/schemas/RwaQueryResponse",
        ),
        (
            "/v1/repo/agreements",
            "get",
            "#/components/schemas/RepoAgreementListResponse",
        ),
        (
            "/v1/repo/agreements/query",
            "post",
            "#/components/schemas/RepoAgreementListResponse",
        ),
    ] {
        let schema_ref = paths
            .get(path)
            .and_then(Value::as_object)
            .and_then(|path_item| path_item.get(method))
            .and_then(Value::as_object)
            .and_then(|operation| operation.get("responses"))
            .and_then(Value::as_object)
            .and_then(|responses| responses.get("200"))
            .and_then(Value::as_object)
            .and_then(|response| response.get("content"))
            .and_then(Value::as_object)
            .and_then(|content| content.get("application/json"))
            .and_then(Value::as_object)
            .and_then(|media| media.get("schema"))
            .and_then(Value::as_object)
            .and_then(|schema| schema.get("$ref"))
            .and_then(Value::as_str)
            .expect("path response schema ref");
        assert_eq!(schema_ref, expected_ref, "{method} {path}");
    }

    let schemas = doc
        .get("components")
        .and_then(|components| components.get("schemas"))
        .and_then(Value::as_object)
        .expect("schema section");
    let metadata = schemas
        .get("AppPageMetadata")
        .and_then(Value::as_object)
        .expect("app page metadata schema");
    let required = metadata
        .get("required")
        .and_then(Value::as_array)
        .expect("metadata required fields");
    for field in ["items", "has_more", "count_mode"] {
        assert!(
            required.iter().any(|value| value.as_str() == Some(field)),
            "metadata required fields should include {field}"
        );
    }
    assert!(
        !required.iter().any(|value| value.as_str() == Some("total")),
        "bounded count responses must not require total"
    );
    let properties = metadata
        .get("properties")
        .and_then(Value::as_object)
        .expect("metadata properties");
    for field in [
        "total",
        "has_more",
        "count_mode",
        "indexed_height",
        "indexed_block_hash",
        "query_source",
    ] {
        assert!(
            properties.contains_key(field),
            "metadata properties should include {field}"
        );
    }

    let repo_agreement = schemas
        .get("RepoAgreement")
        .and_then(Value::as_object)
        .expect("repo agreement schema");
    let repo_required = repo_agreement
        .get("required")
        .and_then(Value::as_array)
        .expect("repo agreement required fields");
    let repo_properties = repo_agreement
        .get("properties")
        .and_then(Value::as_object)
        .expect("repo agreement properties");
    for field in [
        "cash_source",
        "collateral_custody_asset",
        "settlement_timestamp_ms",
        "status",
    ] {
        assert!(
            repo_required
                .iter()
                .any(|value| value.as_str() == Some(field)),
            "repo agreement should require {field}"
        );
        assert!(
            repo_properties.contains_key(field),
            "repo agreement should document {field}"
        );
    }

    let repo_request_properties = schemas
        .get("RepoAgreementsQueryRequest")
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .expect("repo query request properties");
    for field in ["filter", "select", "aggregate", "fetch_size", "count_mode"] {
        assert!(
            repo_request_properties.contains_key(field),
            "repo query request should document {field}"
        );
    }
}
