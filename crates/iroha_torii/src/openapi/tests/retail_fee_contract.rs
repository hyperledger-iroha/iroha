#[test]
fn retail_validation_fee_api_contract_has_calendar_rates_and_authenticated_reads() {
    for (label, document) in [
        ("package authority", canonical_document()),
        ("generated spec", generate_spec()),
    ] {
        let paths = document["paths"].as_object().unwrap();
        assert!(!paths.contains_key("/v1/validation-fee/hijiri/quote"));
        for (path, method, route_id, summary) in [
            (
                "/v1/validation-fee/quote",
                "post",
                "validation_fee.retail.quote",
                "Evaluate a native retail validation-fee quote.",
            ),
            (
                "/v1/validation-fee/accounts/{account_id}/status",
                "get",
                "validation_fee.retail.status",
                "Read a wallet's current monthly retail validation-fee status.",
            ),
            (
                "/v1/validation-fee/accounts/{account_id}/receipts",
                "get",
                "validation_fee.retail.receipts",
                "Read immutable native retail validation-fee receipts.",
            ),
            (
                "/v1/validation-fee/accounts/{account_id}/statement",
                "post",
                "validation_fee.retail.statement",
                "Read a private wallet retail validation-fee statement page.",
            ),
            (
                "/v1/validation-fee/accounts/{account_id}/statement/head",
                "get",
                "validation_fee.retail.statement_head",
                "Read the current cumulative wallet retail validation-fee statement head.",
            ),
        ] {
            let operation = openapi_operation(&document, path, method);
            assert_eq!(
                operation["x-iroha-operation"].as_str(),
                Some(route_id),
                "{label}: {path} operation identity"
            );
            assert_eq!(
                operation["x-iroha-route-auth"]["stableRouteId"].as_str(),
                Some(route_id),
                "{label}: {path} authenticated route identity"
            );
            assert_eq!(
                operation["summary"].as_str(),
                Some(summary),
                "{label}: {path} summary"
            );
        }
        for (path, method, response) in [
            (
                "/v1/validation-fee/quote",
                "post",
                "RetailFeeQuoteResponseV1",
            ),
            (
                "/v1/validation-fee/accounts/{account_id}/status",
                "get",
                "RetailFeeStatusResponseV1",
            ),
            (
                "/v1/validation-fee/accounts/{account_id}/receipts",
                "get",
                "RetailFeeReceiptsResponseV1",
            ),
        ] {
            let operation = openapi_operation(&document, path, method);
            assert!(
                operation.contains_key("security"),
                "{label}: {path} authentication"
            );
            assert!(operation.contains_key("x-iroha-canonical-auth-v1"));
            assert_eq!(
                operation["responses"]["200"]["content"]["application/json"]["schema"]["$ref"]
                    .as_str(),
                Some(format!("#/components/schemas/{response}").as_str())
            );
            assert_canonical_auth_required_response(
                operation,
                path,
                "canonical_authentication_required",
            );
            assert_eq!(
                documented_reject_codes(operation["responses"].as_object().unwrap(), "403"),
                vec!["retail_fee_account_mismatch"]
            );
        }
        let schemas = component_schemas(&document);
        assert_eq!(
            schemas["RetailFeeCurrentHeadResponseV1"]["properties"]["finality_proof"]["$ref"]
                .as_str(),
            Some("#/components/schemas/SumeragiFinalityProof"),
            "{label}: statement head uses the native finality owner",
        );
        assert!(!schemas.contains_key("ValidationFeeHijiriQuoteRequestV1"));
        assert!(
            !schemas
                .contains_key("GovernanceParliamentProposalPayloadValidationFeePayoutRecipientV1")
        );
        assert_eq!(
            schemas["RetailFeeReceiptsResponseV1"]["properties"]["finality_proofs"]["items"]["$ref"]
                .as_str(),
            Some("#/components/schemas/SumeragiFinalityProof"),
            "{label}: receipt proofs use the native finality owner",
        );
        let policy =
            &schemas["GovernanceParliamentProposalPayloadValidationFeePolicyV1"]["properties"];
        assert!(policy.get("effective_from_height").is_none());
        assert!(policy.get("expires_after_height").is_none());
        assert!(policy.get("treasury_payout_binding").is_none());
        assert!(policy.get("reward_custody").is_some());
        for field in [
            "effective_from_ms",
            "notice_published_at_ms",
            "retail_schedule",
        ] {
            assert!(policy.get(field).is_some(), "{label}: {field}");
        }
        let conversion = schemas["GovernanceParliamentProposalPayloadValidationFeePayoutBindingV1"]
            ["properties"]
            .as_object()
            .unwrap();
        assert!(!conversion.contains_key("recipients"));
        for field in [
            "reward_pool_account_id",
            "reference_provider_accounts",
            "max_sbd_per_attempt_minor",
            "max_sbd_per_day_minor",
        ] {
            assert!(conversion.contains_key(field));
        }
        let assessment = &schemas["RetailFeeAssessmentV1"]["properties"];
        for field in ["state_commitment", "intent_hash"] {
            assert_eq!(
                assessment[field]["pattern"].as_str(),
                Some("^[0-9A-F]{64}$")
            );
        }
    }
}

#[test]
fn institutional_quote_contract_requires_native_v2_finality_and_exact_operation() {
    for document in [canonical_document(), generate_spec()] {
        let operation = openapi_operation(
            &document,
            "/v1/validation-fee/institutional-payment/quote",
            "post",
        );
        assert_eq!(
            operation["x-iroha-operation"].as_str(),
            Some("validation_fee.institutional.quote")
        );
        assert_eq!(operation["x-iroha-tool-effect"].as_str(), Some("expensive"));
        assert_canonical_auth_required_response(
            operation,
            "/v1/validation-fee/institutional-payment/quote",
            "canonical_authentication_required",
        );
        assert_eq!(
            documented_reject_codes(operation["responses"].as_object().unwrap(), "403"),
            vec!["institutional_fee_account_mismatch"]
        );
        let response = &operation["responses"]["200"]["content"];
        assert!(response.get("application/json").is_none());
        assert_eq!(
            response["application/x-norito"]["schema"]["x-iroha-max-bytes"].as_u64(),
            Some(4 * 1024 * 1024)
        );
        assert_eq!(
            openapi_operation(&document, "/v1/validation-fee/policy/current/proof", "post")
                ["x-iroha-tool-effect"].as_str(),
            Some("expensive")
        );
        let schemas = component_schemas(&document);
        assert!(!schemas.contains_key("ValidationFeeCurrentPolicyProofV1"));
        assert!(!schemas.contains_key("ValidationFeeCurrentPolicyProofRequestV1"));
        let proof = &schemas["ValidationFeeCurrentPolicyProofV2"];
        assert_eq!(proof["properties"]["version"]["const"].as_u64(), Some(2));
        assert!(
            proof["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|field| field.as_str() == Some("runtime_witness"))
        );
        let request = &schemas["InstitutionalPaymentQuoteRequestV1"];
        assert_eq!(request["additionalProperties"].as_bool(), Some(false));
        assert_eq!(
            request["properties"]["operation"]["const"].as_str(),
            Some("institutional_payment")
        );
        for field in ["trusted_checkpoint_height", "principal_minor_units"] {
            assert_eq!(
                request["properties"][field]["type"].as_str(),
                Some("string")
            );
        }
    }
}

#[test]
fn institutional_operational_reads_are_json_only_bounded_and_not_finality() {
    for document in [canonical_document(), generate_spec()] {
        for (suffix, route, response) in [
            (
                "query",
                "validation_fee.institutional.proposals.query",
                "InstitutionalProposalsPageV1",
            ),
            (
                "resolve",
                "validation_fee.institutional.proposals.resolve",
                "InstitutionalProposalResolvedV1",
            ),
        ] {
            let path = format!("/v1/validation-fee/institutional-payment/proposals/{suffix}");
            let operation = openapi_operation(&document, &path, "post");
            assert_eq!(operation["x-iroha-operation"].as_str(), Some(route));
            assert_eq!(operation["x-iroha-tool-effect"].as_str(), Some("read"));
            assert_canonical_auth_required_response(
                operation,
                &path,
                "canonical_authentication_required",
            );
            assert_eq!(
                documented_reject_codes(operation["responses"].as_object().unwrap(), "403"),
                vec!["institutional_fee_account_mismatch"]
            );
            assert!(
                operation["requestBody"]["content"]
                    .get("application/x-norito")
                    .is_none()
            );
            assert!(
                operation["responses"]["200"]["content"]
                    .get("application/x-norito")
                    .is_none()
            );
            assert_eq!(
                operation["responses"]["200"]["content"]["application/json"]["schema"]["$ref"]
                    .as_str(),
                Some(format!("#/components/schemas/{response}").as_str())
            );
            assert_eq!(
                operation["responses"]["200"]["x-iroha-max-bytes"].as_u64(),
                Some(256 * 1024)
            );
        }
        let schemas = component_schemas(&document);
        assert_eq!(
            schemas["InstitutionalProposalsQueryV1"]["properties"]["limit"]["maximum"].as_u64(),
            Some(32)
        );
        assert_eq!(
            schemas["InstitutionalOperationalOriginalV1"]["additionalProperties"].as_bool(),
            Some(false)
        );
        for (schema, field) in [
            ("InstitutionalProposalResolveV1", "cancellation_proposal_id"),
            ("InstitutionalProposalResolvedV1", "cancellation"),
        ] {
            assert!(
                schemas[schema]["required"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|value| value.as_str() == Some(field))
            );
        }
        assert_eq!(
            schemas["InstitutionalCancellationOriginalV1"]["additionalProperties"].as_bool(),
            Some(false)
        );
        assert_eq!(schemas["InstitutionalCancellationOriginalV1"]["properties"]["native_base64"]["maxLength"].as_u64(), Some(87384));
    }
}
