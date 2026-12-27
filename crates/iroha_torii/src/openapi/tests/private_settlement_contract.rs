#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrivateSettlementAuthContract {
    Account,
    Identity(&'static str),
    Public,
}

#[test]
fn private_settlement_policy_extension_keeps_original_privacy_and_context_shapes() {
    use iroha_data_model::privacy::{
        PrivacyConsensusLimitsV1, PrivacyProtocolLimitsUpdateV1, PrivacyRuntimeProtocolIdV1,
        PrivacyRuntimeProtocolLimitsV1, PrivateSettlementPolicyUpdateV1, PrivateSettlementPolicyV1,
        PrivateSettlementProtocolClosureDrainV1,
    };
    let private = PrivateSettlementPolicyV1::protocol_default();
    let update = PrivateSettlementPolicyUpdateV1 {
        scheduled_at_height: 1,
        effective_at_height: 2,
        next_limits: private.current_limits,
    };
    let protocol_id = PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1;
    let protocol_update = PrivacyProtocolLimitsUpdateV1 {
        scheduled_at_height: 1,
        effective_at_height: 2,
        next_limits: PrivacyRuntimeProtocolLimitsV1::canonical_default_v1(protocol_id),
    };
    let drain = PrivateSettlementProtocolClosureDrainV1::capture(
        protocol_id,
        &protocol_update,
        private.current_limits.max_expiry_blocks,
    )
    .unwrap();
    let samples = [
        (
            "PrivacyConsensusLimitsV1",
            norito::json::to_value(&PrivacyConsensusLimitsV1::taira_default()).unwrap(),
        ),
        (
            "PrivacyProtocolLimitsUpdateV1",
            norito::json::to_value(&protocol_update).unwrap(),
        ),
        (
            "PrivateSettlementPolicyV1",
            norito::json::to_value(&private).unwrap(),
        ),
        (
            "PrivateSettlementPolicyUpdateV1",
            norito::json::to_value(&update).unwrap(),
        ),
        (
            "PrivateSettlementProtocolClosureDrainV1",
            norito::json::to_value(&drain).unwrap(),
        ),
        (
            "PrivateSettlementValidityLimitsV1",
            norito::json::to_value(&private.current_limits).unwrap(),
        ),
    ];
    for document in [canonical_document(), generate_spec()] {
        let schemas = component_schemas(&document);
        for (name, value) in &samples {
            let fields = value
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>();
            assert_strict_object_schema(schemas, name, &fields, &[]);
        }
        assert_strict_object_schema(
            schemas,
            "PrivateSettlementContextProofV1",
            &[
                "pool",
                "parameters",
                "protocol_policy",
                "lanes",
                "committee_keys",
            ],
            &[],
        );
        assert_eq!(schemas["PrivateSettlementContextProofV1"]["properties"]["parameters"]["x-iroha-norito-schema"].as_str(),
            Some("iroha_data_model::parameter::system::model::Parameters"));
        assert_eq!(
            schemas["PrivateSettlementPolicyV1"]["x-iroha-custom-parameter-id"].as_str(),
            Some(
                PrivateSettlementPolicyV1::parameter_id()
                    .to_string()
                    .as_str()
            )
        );
        assert_eq!(
            schemas["PrivateSettlementPolicyV1"]["x-iroha-max-json-bytes"].as_u64(),
            Some(PrivateSettlementPolicyV1::MAX_PAYLOAD_BYTES as u64)
        );
    }
}

#[derive(Clone, Copy, Debug)]
struct PrivateSettlementOperationContract {
    path: &'static str,
    method: &'static str,
    request: Option<&'static str>,
    success: &'static str,
    response: &'static str,
    auth: PrivateSettlementAuthContract,
}

const PRIVATE_SETTLEMENT_OPERATION_CONTRACTS: [PrivateSettlementOperationContract; 16] = [
    PrivateSettlementOperationContract {
        path: "/v1/nexus/private-settlements/context/{height}",
        method: "post",
        request: Some("iroha_data_model::nexus::PrivateSettlementContextRequestV1"),
        success: "200",
        response: "#/components/schemas/PrivateSettlementContextsProofV1",
        auth: PrivateSettlementAuthContract::Account,
    },
    PrivateSettlementOperationContract {
        path: "/v1/nexus/private-settlements/legs/availability-shares",
        method: "post",
        request: Some("#/components/schemas/PrivateSettlementAvailabilityShareRequestV1"),
        success: "200",
        response: "#/components/schemas/PrivateSettlementAvailabilityShareResponseV1",
        auth: PrivateSettlementAuthContract::Account,
    },
    PrivateSettlementOperationContract {
        path: "/v1/nexus/private-settlements/phases/prepare-votes",
        method: "post",
        request: Some("#/components/schemas/PrivateSettlementPrepareVoteRequestV1"),
        success: "200",
        response: "#/components/schemas/PrivateSettlementPhaseVoteResponseV1",
        auth: PrivateSettlementAuthContract::Account,
    },
    PrivateSettlementOperationContract {
        path: "/v1/nexus/private-settlements/phases/commit-votes",
        method: "post",
        request: Some("#/components/schemas/PrivateSettlementCommitVoteRequestV1"),
        success: "200",
        response: "#/components/schemas/PrivateSettlementPhaseVoteResponseV1",
        auth: PrivateSettlementAuthContract::Account,
    },
    PrivateSettlementOperationContract {
        path: "/v1/nexus/private-settlements/phases/certificates",
        method: "post",
        request: Some("#/components/schemas/PrivateSettlementPhaseCertificateRequestV1"),
        success: "200",
        response: "#/components/schemas/PrivateSettlementPhaseCertificateResponseV1",
        auth: PrivateSettlementAuthContract::Account,
    },
    PrivateSettlementOperationContract {
        path: "/v1/nexus/private-settlements/legs/{payload_digest}/phase-certificates",
        method: "get",
        request: None,
        success: "200",
        response: "#/components/schemas/PrivateSettlementPhaseCertificatesResponseV1",
        auth: PrivateSettlementAuthContract::Account,
    },
    PrivateSettlementOperationContract {
        path: "/v1/nexus/private-settlements/legs",
        method: "post",
        request: Some("#/components/schemas/PrivateSettlementLegUploadRequestV1"),
        success: "200",
        response: "#/components/schemas/PrivateSettlementLegUploadResponseV1",
        auth: PrivateSettlementAuthContract::Account,
    },
    PrivateSettlementOperationContract {
        path: "/v1/nexus/private-settlements/legs/{payload_digest}/status",
        method: "get",
        request: None,
        success: "200",
        response: "#/components/schemas/PrivateSettlementLegStatusResponseV1",
        auth: PrivateSettlementAuthContract::Account,
    },
    PrivateSettlementOperationContract {
        path: "/v1/nexus/private-settlements/legs/{payload_digest}/committee-proof",
        method: "get",
        request: None,
        success: "200",
        response: "#/components/schemas/PrivateSettlementCommitteeProofResponseV1",
        auth: PrivateSettlementAuthContract::Identity("participant_validator_roster_member"),
    },
    PrivateSettlementOperationContract {
        path: "/v1/nexus/private-settlements/legs/{payload_digest}/retained-proof",
        method: "post",
        request: Some("#/components/schemas/PrivateSettlementRetainedProofRequestV1"),
        success: "200",
        response: "#/components/schemas/PrivateSettlementRetainedProofResponseV1",
        auth: PrivateSettlementAuthContract::Identity("participant_validator_roster_member"),
    },
    PrivateSettlementOperationContract {
        path: "/v1/nexus/private-settlements/legs/{payload_digest}/audit-capsule",
        method: "post",
        request: Some("#/components/schemas/PrivateSettlementAuditorCapsuleRequestV1"),
        success: "200",
        response: "#/components/schemas/PrivateSettlementAuditorCapsuleResponseV1",
        auth: PrivateSettlementAuthContract::Identity("governed_local_auditor"),
    },
    PrivateSettlementOperationContract {
        path: "/v1/nexus/private-settlements/legs/{payload_digest}/retained-capsule",
        method: "post",
        request: Some("#/components/schemas/PrivateSettlementRetainedCapsuleRequestV1"),
        success: "200",
        response: "#/components/schemas/PrivateSettlementRetainedCapsuleResponseV1",
        auth: PrivateSettlementAuthContract::Identity("governed_local_auditor"),
    },
    PrivateSettlementOperationContract {
        path: "/v1/nexus/private-settlements/legs/{payload_digest}/audit-approvals",
        method: "post",
        request: Some("#/components/schemas/PrivateSettlementAuditApprovalRequestV1"),
        success: "200",
        response: "#/components/schemas/PrivateSettlementAuditApprovalResponseV1",
        auth: PrivateSettlementAuthContract::Identity("governed_local_auditor"),
    },
    PrivateSettlementOperationContract {
        path: "/v1/nexus/private-settlements/bundles",
        method: "post",
        request: Some("#/components/schemas/PrivateSettlementBundleSubmitRequestV1"),
        success: "202",
        response: "#/components/schemas/PrivateSettlementBundleSubmitResponseV1",
        auth: PrivateSettlementAuthContract::Account,
    },
    PrivateSettlementOperationContract {
        path: "/v1/nexus/private-settlements/bundles/{bundle_id}",
        method: "get",
        request: None,
        success: "200",
        response: "#/components/schemas/PrivateSettlementBundleStatusResponseV1",
        auth: PrivateSettlementAuthContract::Public,
    },
    PrivateSettlementOperationContract {
        path: "/v1/nexus/private-settlements/bundles/{bundle_id}/receipt",
        method: "get",
        request: None,
        success: "200",
        response: "#/components/schemas/PrivateSettlementBundleReceiptResponseV1",
        auth: PrivateSettlementAuthContract::Public,
    },
];

fn private_settlement_response_is_private_no_store(operation: &Map, status: &str) -> bool {
    operation
        .get("responses")
        .and_then(Value::as_object)
        .and_then(|responses| responses.get(status))
        .and_then(Value::as_object)
        .and_then(|response| response.get("headers"))
        .and_then(Value::as_object)
        .and_then(|headers| headers.get("Cache-Control"))
        .and_then(Value::as_object)
        .and_then(|header| header.get("schema"))
        .and_then(Value::as_object)
        .and_then(|schema| schema.get("const"))
        .and_then(Value::as_str)
        == Some("private, no-store")
}

#[test]
fn private_settlement_openapi_covers_the_exact_catalog_family() {
    use iroha_torii_shared::route_catalog::{
        CatalogProjection, EnabledFeatures, HttpMethod, RouteCatalog, private_settlement,
    };

    let documented = PRIVATE_SETTLEMENT_OPERATION_CONTRACTS
        .iter()
        .map(|contract| (contract.path, contract.method))
        .collect::<BTreeSet<_>>();
    let catalog = RouteCatalog::new(private_settlement::ROUTES)
        .project(
            CatalogProjection::OpenApi,
            EnabledFeatures::new(&["app_api"]),
        )
        .into_iter()
        .map(|descriptor| {
            let method = match descriptor.method() {
                HttpMethod::Get => "get",
                HttpMethod::Post => "post",
                other => panic!("unexpected private-settlement method: {other:?}"),
            };
            (descriptor.path(), method)
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(catalog.len(), 16);
    assert_eq!(documented, catalog);
    assert!(
        !private_settlement::TEST_NETWORK_STATE_COMMITMENT
            .projections()
            .openapi()
    );

    let document = canonical_document();
    let actual = document["paths"]
        .as_object()
        .expect("OpenAPI paths")
        .iter()
        .filter(|(path, _)| path.starts_with("/v1/nexus/private-settlements/"))
        .flat_map(|(path, item)| {
            item.as_object()
                .expect("private-settlement path item")
                .keys()
                .filter(|method| matches!(method.as_str(), "get" | "post"))
                .map(move |method| (path.as_str(), method.as_str()))
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(actual, documented);
}

#[test]
fn private_settlement_operations_are_typed_authenticated_and_redacted() {
    let document = canonical_document();
    let account_headers = BTreeSet::from([
        "X-Iroha-Account".to_owned(),
        "X-Iroha-Signature".to_owned(),
        "X-Iroha-Timestamp-Ms".to_owned(),
        "X-Iroha-Nonce".to_owned(),
        "X-Iroha-Witness".to_owned(),
        "X-Iroha-Public-Key".to_owned(),
    ]);
    let operator_headers = BTreeSet::from([
        "X-Iroha-Operator-Public-Key".to_owned(),
        "X-Iroha-Operator-Timestamp-Ms".to_owned(),
        "X-Iroha-Operator-Nonce".to_owned(),
        "X-Iroha-Operator-Signature".to_owned(),
    ]);
    for contract in PRIVATE_SETTLEMENT_OPERATION_CONTRACTS {
        let operation = openapi_operation(&document, contract.path, contract.method);
        assert_eq!(operation["tags"][0].as_str(), Some("Nexus"));
        assert_eq!(
            operation["x-iroha-tool-effect"].as_str(),
            Some(
                if contract.method == "get"
                    || contract.path.ends_with("/audit-capsule")
                    || contract.path.ends_with("/retained-proof")
                    || contract.path.ends_with("/retained-capsule")
                    || contract.path.ends_with("/context/{height}")
                {
                    "read"
                } else {
                    "write"
                }
            )
        );
        match contract.request {
            Some(request) => {
                if contract.path.ends_with("/context/{height}") {
                    let schema =
                        &operation["requestBody"]["content"]["application/x-norito"]["schema"];
                    assert_eq!(schema["x-iroha-norito-schema"].as_str(), Some(request));
                    assert_eq!(schema["maxLength"].as_u64(), Some(65_536));
                    assert_eq!(
                        operation["x-iroha-max-response-bytes"].as_u64(),
                        Some(33_554_432)
                    );
                } else {
                    assert_eq!(
                        operation_request_schema_ref(operation, contract.path),
                        request
                    );
                }
                assert_eq!(operation["requestBody"]["required"].as_bool(), Some(true));
            }
            None => assert!(operation.get("requestBody").is_none()),
        }
        assert_eq!(
            operation_response_schema_ref(operation, contract.success, contract.path),
            contract.response
        );
        let redaction = operation
            .get("x-iroha-redaction-v1")
            .and_then(Value::as_object)
            .expect("private-settlement redaction contract");
        assert_eq!(
            redaction.get("plaintext_transaction_contents"),
            Some(&Value::String("forbidden".to_owned())),
            "{} {}",
            contract.method,
            contract.path
        );

        let headers = operation_header_requirements(operation);
        let names = headers
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<BTreeSet<_>>();
        match contract.auth {
            PrivateSettlementAuthContract::Account => {
                assert_eq!(names, account_headers, "{}", contract.path);
                assert!(headers.iter().all(|(_, required)| !required));
                let canonical = operation["x-iroha-canonical-auth-v1"]
                    .as_object()
                    .expect("canonical account auth extension");
                assert_eq!(canonical["body_hash_bound"].as_bool(), Some(true));
                assert_eq!(canonical["exact_request_target"].as_bool(), Some(true));
                let modes = canonical["modes"]
                    .as_array()
                    .expect("canonical account auth modes");
                assert_eq!(modes.len(), 2);
                let single = modes
                    .iter()
                    .find(|mode| mode["kind"].as_str() == Some("single_signature"))
                    .expect("single-signature auth mode");
                assert_eq!(
                    single["required_headers"]
                        .as_array()
                        .expect("single-signature required headers")
                        .iter()
                        .map(|header| header.as_str().expect("header name"))
                        .collect::<BTreeSet<_>>(),
                    BTreeSet::from([
                        "X-Iroha-Account",
                        "X-Iroha-Signature",
                        "X-Iroha-Timestamp-Ms",
                        "X-Iroha-Nonce",
                        "X-Iroha-Public-Key",
                    ])
                );
                assert_eq!(
                    single["forbidden_headers"][0].as_str(),
                    Some("X-Iroha-Witness")
                );
                assert_eq!(single["optional_headers"].as_array().map(Vec::len), Some(0));
                let witness = modes
                    .iter()
                    .find(|mode| mode["kind"].as_str() == Some("multisig_witness"))
                    .expect("multisig-witness auth mode");
                assert_eq!(
                    witness["required_headers"][0].as_str(),
                    Some("X-Iroha-Witness")
                );
                assert_eq!(
                    witness["optional_headers"][0].as_str(),
                    Some("X-Iroha-Account")
                );
                assert_eq!(
                    witness["forbidden_headers"]
                        .as_array()
                        .expect("witness-forbidden headers")
                        .iter()
                        .map(|header| header.as_str().expect("header name"))
                        .collect::<BTreeSet<_>>(),
                    BTreeSet::from([
                        "X-Iroha-Signature",
                        "X-Iroha-Timestamp-Ms",
                        "X-Iroha-Nonce",
                        "X-Iroha-Public-Key",
                    ])
                );
                let security = operation["security"]
                    .as_array()
                    .expect("canonical account security alternatives");
                assert_eq!(security.len(), 2);
                assert_eq!(
                    security[0]
                        .as_object()
                        .expect("single-signature security requirement")
                        .keys()
                        .map(String::as_str)
                        .collect::<BTreeSet<_>>(),
                    BTreeSet::from([
                        "IrohaCanonicalAccount",
                        "IrohaCanonicalNonce",
                        "IrohaCanonicalPublicKey",
                        "IrohaCanonicalSignature",
                        "IrohaCanonicalTimestampMs",
                    ])
                );
                assert_eq!(
                    security[1]
                        .as_object()
                        .expect("witness security requirement")
                        .keys()
                        .map(String::as_str)
                        .collect::<BTreeSet<_>>(),
                    BTreeSet::from(["IrohaCanonicalWitness"])
                );
                assert!(private_settlement_response_is_private_no_store(
                    operation,
                    contract.success
                ));
            }
            PrivateSettlementAuthContract::Identity(principal) => {
                assert_eq!(names, operator_headers, "{}", contract.path);
                assert!(headers.iter().all(|(_, required)| *required));
                let identity = operation["x-iroha-identity-bound-auth-v1"]
                    .as_object()
                    .expect("identity-bound auth extension");
                assert_eq!(identity["principal"].as_str(), Some(principal));
                assert_eq!(identity["body_hash_bound"].as_bool(), Some(true));
                assert_eq!(identity["exact_request_target"].as_bool(), Some(true));
                assert_eq!(
                    identity["replay_domain"].as_str(),
                    Some("private_settlement_identity_bound_v1")
                );
                assert!(operation.get("security").is_none());
                assert!(private_settlement_response_is_private_no_store(
                    operation,
                    contract.success
                ));
            }
            PrivateSettlementAuthContract::Public => {
                assert!(headers.is_empty(), "{}", contract.path);
                assert_eq!(
                    operation["security"],
                    norito::json!([{}, {"IrohaApiToken": []}])
                );
                assert!(operation.get("x-iroha-canonical-auth-v1").is_none());
                assert!(operation.get("x-iroha-identity-bound-auth-v1").is_none());
                assert!(!private_settlement_response_is_private_no_store(
                    operation,
                    contract.success
                ));
            }
        }

        if let Some(parameter_name) = contract
            .path
            .contains("{payload_digest}")
            .then_some("payload_digest")
            .or_else(|| contract.path.contains("{bundle_id}").then_some("bundle_id"))
        {
            let parameter = operation["parameters"]
                .as_array()
                .expect("operation parameters")
                .iter()
                .find(|parameter| {
                    parameter["in"].as_str() == Some("path")
                        && parameter["name"].as_str() == Some(parameter_name)
                })
                .expect("private-settlement path parameter");
            assert_eq!(parameter["required"].as_bool(), Some(true));
            assert_eq!(
                parameter["schema"]["$ref"].as_str(),
                Some("#/components/schemas/Hash")
            );
        }
    }
}

#[test]
fn private_settlement_proof_responses_require_bounded_canonical_base64() {
    use iroha_data_model::nexus::PRIVATE_SETTLEMENT_MAX_PROOF_BYTES_V1 as MAX_BYTES;

    // Spelling out the quartet avoids a nested repetition that exhausts
    // the JavaScript regex stack on a maximum-length proof.
    let pattern = format!(
        "^(?:{})*(?:[A-Za-z0-9+/][AQgw]==|[A-Za-z0-9+/]{{2}}[AEIMQUYcgkosw048]=)?$",
        "[A-Za-z0-9+/]".repeat(4)
    );
    for document in [canonical_document(), generate_spec()] {
        let schemas = component_schemas(&document);
        for response in [
            "PrivateSettlementCommitteeProofResponseV1",
            "PrivateSettlementRetainedProofResponseV1",
        ] {
            assert_eq!(
                property_ref(schemas, response, "proof"),
                "#/components/schemas/PrivateSettlementProofBase64V1"
            );
        }
        let proof = &schemas["PrivateSettlementProofBase64V1"];
        assert_eq!(proof["type"].as_str(), Some("string"));
        assert_eq!(proof["contentEncoding"].as_str(), Some("base64"));
        assert_eq!(proof["pattern"].as_str(), Some(pattern.as_str()));
        assert_eq!(proof["minLength"].as_u64(), Some(4));
        assert_eq!(
            proof["x-iroha-max-decoded-bytes"].as_u64(),
            Some(MAX_BYTES as u64)
        );
        let max_length = (MAX_BYTES.div_ceil(3) * 4) as u64;
        assert_eq!(proof["maxLength"].as_u64(), Some(max_length));
        // MAX_BYTES and MAX_BYTES + 1 both fill the last quartet. Only
        // the latter is unpadded, so it must fail the second constraint.
        assert_eq!(max_length / 4 * 3, MAX_BYTES as u64 + 1);
        assert_eq!(
            proof["anyOf"],
            norito::json!([{"maxLength": (max_length - 4)}, {"pattern": "=$"}])
        );
    }
}

#[test]
fn private_settlement_top_level_v1_dtos_are_strict() {
    let document = canonical_document();
    let schemas = component_schemas(&document);
    for (name, fields) in [
        (
            "PrivateSettlementLegUploadRequestV1",
            &["manifest", "audit_policy", "committee_authority", "payload"][..],
        ),
        (
            "PrivateSettlementAvailabilityShareRequestV1",
            &["material"][..],
        ),
        (
            "PrivateSettlementAvailabilityShareResponseV1",
            &[
                "bundle_id",
                "payload_digest",
                "leg_ordinal",
                "disposition",
                "share",
            ][..],
        ),
        (
            "PrivateSettlementPrepareVoteRequestV1",
            &["manifest", "payload_digest"][..],
        ),
        (
            "PrivateSettlementCommitVoteRequestV1",
            &["payload_digest", "barrier"][..],
        ),
        (
            "PrivateSettlementPhaseVoteResponseV1",
            &["bundle_id", "payload_digest", "leg_ordinal", "vote"][..],
        ),
        (
            "PrivateSettlementPhaseCertificateRequestV1",
            &["manifest", "payload_digest", "certificate"][..],
        ),
        (
            "PrivateSettlementPhaseCertificateResponseV1",
            &[
                "bundle_id",
                "payload_digest",
                "leg_ordinal",
                "phase",
                "lifecycle",
            ][..],
        ),
        (
            "PrivateSettlementPhaseCertificatesResponseV1",
            &[
                "bundle_id",
                "payload_digest",
                "leg_ordinal",
                "lifecycle",
                "prepare_certificate",
                "commit_certificate",
            ][..],
        ),
        (
            "PrivateSettlementLegUploadResponseV1",
            &[
                "bundle_id",
                "payload_digest",
                "leg_ordinal",
                "disposition",
                "lifecycle",
            ][..],
        ),
        (
            "PrivateSettlementLegStatusResponseV1",
            &[
                "bundle_id",
                "payload_digest",
                "leg_ordinal",
                "route",
                "stored_at_height",
                "lifecycle_height",
                "expiry_height",
                "lifecycle",
            ][..],
        ),
        (
            "PrivateSettlementCommitteeProofResponseV1",
            &[
                "manifest",
                "audit_policy",
                "committee_authority",
                "statement",
                "proof",
                "delta",
                "audit_approvals",
                "audit_capsule_digest",
                "availability",
                "lifecycle",
            ][..],
        ),
        (
            "PrivateSettlementAuditorCapsuleResponseV1",
            &[
                "authoritative_height",
                "manifest",
                "audit_policy",
                "access_audit_policy",
                "committee_authority",
                "statement",
                "delta",
                "audit_capsule",
                "availability",
                "lifecycle",
                "responder_attestation",
            ][..],
        ),
        (
            "PrivateSettlementAuditorCapsuleRequestV1",
            &["audit_policy"][..],
        ),
        (
            "PrivateSettlementRetainedProofRequestV1",
            &["manifest", "availability"][..],
        ),
        (
            "PrivateSettlementRetainedCapsuleRequestV1",
            &["manifest", "availability", "audit_policy"][..],
        ),
        (
            "PrivateSettlementRetainedProofResponseV1",
            &[
                "authoritative_height",
                "manifest",
                "audit_policy",
                "committee_authority",
                "statement",
                "proof",
                "delta",
                "audit_capsule_digest",
                "availability",
            ][..],
        ),
        (
            "PrivateSettlementRetainedCapsuleResponseV1",
            &[
                "authoritative_height",
                "manifest",
                "audit_policy",
                "access_audit_policy",
                "committee_authority",
                "statement",
                "delta",
                "audit_capsule",
                "availability",
            ][..],
        ),
        (
            "PrivateSettlementAuditApprovalRequestV1",
            &["audit_policy", "approval"][..],
        ),
        (
            "PrivateSettlementAuditApprovalResponseV1",
            &[
                "authoritative_height",
                "bundle_id",
                "payload_digest",
                "leg_ordinal",
                "committee_authority",
                "collected",
                "required",
                "newly_recorded",
                "lifecycle",
                "responder_attestation",
            ][..],
        ),
        (
            "PrivateSettlementBundleSubmitRequestV1",
            &["transaction"][..],
        ),
        (
            "PrivateSettlementBundleSubmitResponseV1",
            &["bundle_id", "accepted_at_height", "carrier_id"][..],
        ),
        (
            "PrivateSettlementBundleStatusResponseV1",
            &["manifest", "lifecycle", "finalized_height"][..],
        ),
    ] {
        assert_strict_object_schema(schemas, name, fields, &[]);
    }

    for field in ["manifest", "finalized_height"] {
        let choices =
            schemas["PrivateSettlementBundleStatusResponseV1"]["properties"][field]["oneOf"]
                .as_array()
                .expect("explicit nullable bundle-status field");
        assert!(
            choices
                .iter()
                .any(|choice| choice["type"].as_str() == Some("null"))
        );
    }
    for field in ["prepare_certificate", "commit_certificate"] {
        let choices = schemas["PrivateSettlementPhaseCertificatesResponseV1"]["properties"][field]
            ["oneOf"]
            .as_array()
            .expect("explicit nullable phase-certificate field");
        assert!(
            choices
                .iter()
                .any(|choice| choice["type"].as_str() == Some("null"))
        );
    }
}

#[test]
fn private_settlement_tagged_v1_dtos_have_exact_closed_variants() {
    let document = canonical_document();
    let schemas = component_schemas(&document);
    for (schema_name, tag, variants) in [
        (
            "PrivateSettlementLifecycleDtoV1",
            "status",
            &[
                "collecting",
                "audited",
                "prepared",
                "commit_certified",
                "finalized",
                "aborted",
                "expired",
            ][..],
        ),
        (
            "PrivateSettlementLegUploadDispositionV1",
            "result",
            &["stored", "already_stored"][..],
        ),
    ] {
        let choices = schemas[schema_name]["oneOf"]
            .as_array()
            .expect("tagged DTO choices");
        let actual = choices
            .iter()
            .map(|choice| {
                assert_eq!(choice["additionalProperties"].as_bool(), Some(false));
                assert_eq!(
                    choice["required"].as_array().map(Vec::len),
                    Some(2),
                    "{schema_name} requires tag and explicit value"
                );
                assert_eq!(choice["properties"]["value"]["type"].as_str(), Some("null"));
                choice["properties"][tag]["const"]
                    .as_str()
                    .expect("tagged DTO variant")
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(actual, variants.iter().copied().collect::<BTreeSet<_>>());
    }

    let receipt = schemas["PrivateSettlementBundleReceiptResponseV1"]["oneOf"]
        .as_array()
        .expect("receipt variants");
    assert_eq!(receipt.len(), 3);
    let pending = receipt
        .iter()
        .find(|choice| choice["properties"]["status"]["const"].as_str() == Some("pending"))
        .expect("pending receipt variant");
    let pending_value = &pending["properties"]["value"];
    assert_eq!(pending_value["additionalProperties"].as_bool(), Some(false));
    assert_eq!(
        pending_value["properties"]
            .as_object()
            .expect("pending properties")
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["bundle_id"])
    );
    assert_eq!(
        pending_value["required"]
            .as_array()
            .expect("pending required")
            .iter()
            .map(|field| field.as_str().expect("required name"))
            .collect::<Vec<_>>(),
        vec!["bundle_id"]
    );
    let typed_pending = iroha_torii_shared::private_settlement_api::PrivateSettlementBundleReceiptResponseV1::Pending {
        bundle_id: iroha_crypto::Hash::new(b"public terminal absence"),
    };
    let typed_pending = norito::json::to_value(&typed_pending).expect("typed pending JSON");
    assert_eq!(typed_pending["status"].as_str(), Some("pending"));
    assert_eq!(
        typed_pending["value"]
            .as_object()
            .expect("typed pending value")
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["bundle_id"])
    );
    let statuses = receipt
        .iter()
        .map(|choice| {
            assert_eq!(choice["additionalProperties"].as_bool(), Some(false));
            choice["properties"]["status"]["const"]
                .as_str()
                .expect("receipt status")
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(
        statuses,
        BTreeSet::from(["pending", "finalized", "aborted"])
    );
}

#[test]
fn priced_swap_routes_require_exact_account_signatures_and_bounded_norito_frames() {
    use iroha_torii_shared::{
        private_swap::{PRICED_RESPONSE_MAX_BYTES_V1, PrivateSwapRouteV1::*},
        route_catalog::private_settlement,
    };

    const VOTE: &str = "iroha_data_model::nexus::private_swap::PricedPhaseVoteV1";
    let document = canonical_document();
    let paths = document["paths"].as_object().unwrap();
    let routes = [
        (
            Availability,
            "PricedUploadV1",
            "iroha_core::private_swap::PricedAvailabilityShareV1",
        ),
        (Prepare, "PricedPrepareV1", VOTE),
        (Commit, "PricedCommitV1", VOTE),
        (
            Pool,
            "PricedPoolQueryV1",
            "iroha_core::private_swap::transport::PricedPoolViewV1",
        ),
        (
            Bundle,
            "PricedBundleQueryV1",
            "iroha_core::private_swap::transport::PricedBundleViewV1",
        ),
    ];
    assert_eq!(routes.len(), private_settlement::PRICED_ROUTES.len());
    assert_eq!(
        paths
            .keys()
            .filter(|path| path.starts_with("/v1/nexus/private-swaps/"))
            .count(),
        routes.len()
    );
    for (route, request, response) in routes {
        let descriptor = private_settlement::PRICED_ROUTES
            .iter()
            .find(|r| r.path() == route.path())
            .unwrap();
        let operation = openapi_operation(&document, route.path(), "post");
        assert_eq!(
            operation["x-iroha-route-auth"]["stableRouteId"].as_str(),
            Some(descriptor.stable_route_id())
        );
        assert_eq!(
            operation["x-iroha-route-auth"]["authentication"].as_str(),
            Some("canonical_account_signature")
        );
        assert_eq!(
            operation["x-iroha-canonical-auth-v1"]["body_hash_bound"].as_bool(),
            Some(true)
        );
        assert_eq!(
            operation["x-iroha-canonical-auth-v1"]["exact_request_target"].as_bool(),
            Some(true)
        );
        assert_eq!(
            operation["x-iroha-redaction-v1"]["request_body_must_not_be_logged"].as_bool(),
            Some(true)
        );
        assert_eq!(operation["requestBody"]["required"].as_bool(), Some(true));
        let request_name = format!("iroha_core::private_swap::transport::{request}");
        for (content, name, limit) in [
            (
                &operation["requestBody"]["content"],
                request_name.as_str(),
                route.request_limit(),
            ),
            (
                &operation["responses"]["200"]["content"],
                response,
                PRICED_RESPONSE_MAX_BYTES_V1,
            ),
        ] {
            assert_eq!(content.as_object().unwrap().len(), 1);
            let schema = &content["application/x-norito"]["schema"];
            assert_eq!(schema["format"].as_str(), Some("binary"));
            assert_eq!(schema["x-iroha-norito-schema"].as_str(), Some(name));
            assert_eq!(schema["x-iroha-norito-frame"].as_str(), Some(name));
            assert_eq!(schema["maxLength"].as_u64(), Some(limit as u64));
        }
        for status in [
            "200", "400", "401", "403", "404", "406", "413", "415", "429", "503",
        ] {
            assert!(private_settlement_response_is_private_no_store(
                operation, status
            ));
        }
    }
}
