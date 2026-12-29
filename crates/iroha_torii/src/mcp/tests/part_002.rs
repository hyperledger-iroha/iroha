#[test]
fn extract_nft_id_argument_accepts_top_level_shortcut() {
    let args = norito::json!({
        "nft_id": "nft-001"
    });
    let nft_id = extract_nft_id_argument(args.as_object().expect("object")).expect("nft id");
    assert_eq!(nft_id, "nft-001");
}

#[test]
fn extract_rwa_id_argument_accepts_top_level_shortcut() {
    let args = norito::json!({
        "rwa_id": "rwa-001"
    });
    let rwa_id = extract_rwa_id_argument(args.as_object().expect("object")).expect("rwa id");
    assert_eq!(rwa_id, "rwa-001");
}

#[test]
fn extract_bundle_id_hex_argument_accepts_alias_shortcut() {
    let args = norito::json!({
        "bundle_id": "deadbeef"
    });
    let bundle_id =
        extract_bundle_id_hex_argument(args.as_object().expect("object")).expect("bundle id");
    assert_eq!(bundle_id, "deadbeef");
}

#[test]
fn extract_certificate_id_hex_argument_accepts_id_alias_shortcut() {
    let args = norito::json!({
        "id": "cafe1234"
    });
    let certificate_id = extract_certificate_id_hex_argument(args.as_object().expect("object"))
        .expect("certificate id");
    assert_eq!(certificate_id, "cafe1234");
}

#[test]
fn extract_transaction_hash_argument_accepts_top_level_shortcut() {
    let args = norito::json!({
        "hash": "deadbeef"
    });
    let hash = extract_transaction_hash_argument(args.as_object().expect("object")).expect("hash");
    assert_eq!(hash, "deadbeef");
}

#[test]
fn extract_transaction_hash_argument_accepts_path_alias_shortcut() {
    let args = norito::json!({
        "path": {
            "transaction_hash": "deadbeef"
        }
    });
    let hash = extract_transaction_hash_argument(args.as_object().expect("object")).expect("hash");
    assert_eq!(hash, "deadbeef");
}

#[test]
fn extract_block_hash_argument_uses_only_the_canonical_name() {
    for args in [
        norito::json!({ "block_hash": "deadbeef" }),
        norito::json!({ "path": { "block_hash": "deadbeef" } }),
    ] {
        let block_hash = extract_block_hash_argument(args.as_object().expect("object"))
            .expect("canonical block hash");
        assert_eq!(block_hash, "deadbeef");
    }

    for retired in [
        norito::json!({ "hash": "deadbeef" }),
        norito::json!({ "path": { "hash": "deadbeef" } }),
    ] {
        assert!(
            extract_block_hash_argument(retired.as_object().expect("object")).is_err(),
            "retired hash aliases must not survive the first-release cutover"
        );
    }
}

#[test]
fn extract_optional_transaction_hash_argument_accepts_alias_shortcut() {
    let args = norito::json!({
        "transaction_hash": "deadbeef"
    });
    let hash = extract_optional_transaction_hash_argument(args.as_object().expect("object"))
        .expect("hash");
    assert_eq!(hash, "deadbeef");
}

#[test]
fn extract_optional_transaction_hash_argument_accepts_query_alias_shortcut() {
    let args = norito::json!({
        "query": {
            "transaction_hash": "deadbeef"
        }
    });
    let hash = extract_optional_transaction_hash_argument(args.as_object().expect("object"))
        .expect("hash");
    assert_eq!(hash, "deadbeef");
}

#[test]
fn extract_transaction_hash_from_submit_result_accepts_encoded_submission_receipt() {
    let key_pair = checked_submission_receipt_signer_fixture();
    let tx_hash =
        iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0xAB; 32]));
    let payload = iroha_data_model::transaction::TransactionSubmissionReceiptPayload {
        tx_hash: tx_hash.clone(),
        entrypoint_hash: iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::from(
            tx_hash.clone(),
        )),
        signed_transaction_hash: Some(tx_hash.clone()),
        submitted_at_ms: 1,
        submitted_at_height: 1,
        signer: key_pair.public_key().clone(),
    };
    let receipt =
        iroha_data_model::transaction::TransactionSubmissionReceipt::sign(payload, &key_pair);
    let receipt_bytes = norito::to_bytes(&receipt).expect("receipt bytes");
    let encoded = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, receipt_bytes);
    let submit_result = norito::json!({
        "status": 202,
        "body": encoded
    });

    let hash = extract_transaction_hash_from_submit_result(&submit_result).expect("hash");
    assert_eq!(hash, tx_hash.to_string());
}

#[test]
fn extract_transaction_hash_from_submit_result_accepts_tx_hash_hex_field() {
    let submit_result = norito::json!({
        "status": 202,
        "body": {
            "ok": true,
            "tx_hash_hex": "deadbeef"
        }
    });
    let hash = extract_transaction_hash_from_submit_result(&submit_result).expect("hash");
    assert_eq!(hash, "deadbeef");
}

#[test]
fn extract_transaction_hash_from_submit_result_accepts_json_receipt_payload() {
    let submit_result = norito::json!({
        "status": 202,
        "body": {
            "payload": {
                "tx_hash": "feedface"
            },
            "signature": "ignored"
        }
    });

    let hash = extract_transaction_hash_from_submit_result(&submit_result).expect("hash");
    assert_eq!(hash, "feedface");
}

#[test]
fn extract_transaction_hash_from_submit_result_normalizes_json_receipt_literal_hash() {
    let hash_body = "AB".repeat(iroha_crypto::Hash::LENGTH);
    let hash_literal = norito::literal::format("hash", &hash_body);
    let submit_result = norito::json!({
        "status": 202,
        "body": {
            "payload": {
                "tx_hash": hash_literal
            },
            "signature": "ignored"
        }
    });

    let hash = extract_transaction_hash_from_submit_result(&submit_result).expect("hash");
    assert_eq!(hash, hash_body.to_ascii_lowercase());
}

#[test]
fn normalize_submission_receipt_hash_preserves_bare_hash() {
    let hash = normalize_submission_receipt_hash("deadbeef").expect("hash");
    assert_eq!(hash, "deadbeef");
}

#[test]
fn extract_pipeline_status_kind_reads_top_level_status() {
    let status_result = norito::json!({
        "status": 200,
        "body": {
            "hash": "deadbeef",
            "status": {
                "kind": "Committed"
            }
        }
    });
    assert_eq!(
        extract_pipeline_status_kind(&status_result),
        Some("Committed")
    );
}

#[test]
fn resolve_submit_wait_terminal_statuses_accepts_custom_values() {
    let args = norito::json!({
        "terminal_statuses": ["Applied", "Rejected"]
    });
    let statuses =
        resolve_submit_wait_terminal_statuses(args.as_object().expect("object")).expect("ok");
    assert_eq!(statuses, vec!["Applied", "Rejected"]);
}

#[test]
fn resolve_submit_wait_terminal_statuses_defaults_to_applied_only() {
    let args = norito::json!({});
    let statuses =
        resolve_submit_wait_terminal_statuses(args.as_object().expect("object")).expect("ok");
    assert_eq!(statuses, vec!["Applied"]);
}

#[test]
fn resolve_submit_wait_terminal_statuses_rejects_unsupported_values() {
    let args = norito::json!({
        "terminal_statuses": ["Unknown"]
    });
    let err = resolve_submit_wait_terminal_statuses(args.as_object().expect("object"))
        .expect_err("unsupported terminal status should fail");
    assert!(err.contains("unsupported terminal status"));
}

#[test]
fn unrequested_terminal_failure_errors_only_when_not_configured() {
    let default_terminal = vec!["Applied".to_owned()];
    assert!(should_error_on_unrequested_terminal_failure(
        "Rejected",
        &default_terminal
    ));
    assert!(should_error_on_unrequested_terminal_failure(
        "Expired",
        &default_terminal
    ));

    let rejected_terminal = vec!["Rejected".to_owned()];
    assert!(!should_error_on_unrequested_terminal_failure(
        "Rejected",
        &rejected_terminal
    ));

    let expired_terminal = vec!["Expired".to_owned()];
    assert!(!should_error_on_unrequested_terminal_failure(
        "Expired",
        &expired_terminal
    ));
}

#[test]
fn extract_code_hash_argument_accepts_alias_shortcut() {
    let args = norito::json!({
        "hash": "cafebabe"
    });
    let hash = extract_code_hash_argument(args.as_object().expect("object")).expect("hash");
    assert_eq!(hash, "cafebabe");
}

#[test]
fn extract_contract_address_argument_accepts_top_level_shortcut() {
    let args = norito::json!({
        "contract_address": "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7"
    });
    let contract_address = extract_contract_address_argument(args.as_object().expect("object"))
        .expect("contract address");
    assert_eq!(
        contract_address,
        "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7"
    );
}

#[test]
fn extract_instruction_index_argument_accepts_top_level_shortcut() {
    let args = norito::json!({
        "index": 3
    });
    let index =
        extract_instruction_index_argument(args.as_object().expect("object")).expect("index");
    assert_eq!(index, "3");
}

#[test]
fn extract_instruction_index_argument_accepts_alias_shortcut() {
    let args = norito::json!({
        "instruction_index": 7
    });
    let index =
        extract_instruction_index_argument(args.as_object().expect("object")).expect("index");
    assert_eq!(index, "7");
}

#[test]
fn extract_block_identifier_argument_accepts_height_alias() {
    let args = norito::json!({
        "block_height": 7
    });
    let identifier =
        extract_block_identifier_argument(args.as_object().expect("object")).expect("id");
    assert_eq!(identifier, "7");
}

#[test]
fn build_query_envelope_body_collects_shortcut_fields() {
    let args = norito::json!({
        "filter": { "op": "eq", "args": ["authority", TEST_ACCOUNT_I105] },
        "aggregate": {
            "group_by": ["primary_alias_domain"],
            "metrics": [
                { "alias": "holder_count", "fn": "count" }
            ]
        },
        "limit": 25,
        "offset": 5,
        "fetch_size": 10
    });
    let body = build_query_envelope_body(args.as_object().expect("object")).expect("body");
    let body = body.as_object().expect("body object");
    assert!(body.contains_key("filter"));
    assert!(body.contains_key("aggregate"));
    let pagination = body
        .get("pagination")
        .and_then(Value::as_object)
        .expect("pagination");
    assert_eq!(pagination.get("limit").and_then(Value::as_u64), Some(25));
    assert_eq!(pagination.get("offset").and_then(Value::as_u64), Some(5));
    assert_eq!(body.get("fetch_size").and_then(Value::as_u64), Some(10));
}

#[test]
fn build_query_envelope_body_rejects_non_object_body() {
    let args = norito::json!({
        "body": "invalid"
    });
    let err = build_query_envelope_body(args.as_object().expect("object")).expect_err("error");
    assert!(err.contains("`body` must be an object"));
}
#[test]
fn build_accounts_onboard_plan_body_accepts_only_secret_free_intent() {
    let args = norito::json!({
        "version": 1,
        "alias": "alice@universal",
        "account_id": TEST_ACCOUNT_I105
    });
    let body =
        build_accounts_onboard_plan_body(args.as_object().expect("object")).expect("plan body");
    let body = body.as_object().expect("object");
    assert_eq!(body.get("version").and_then(Value::as_u64), Some(1));
    assert_eq!(
        body.get("alias").and_then(Value::as_str),
        Some("alice@universal")
    );
    assert_eq!(
        body.get("account_id").and_then(Value::as_str),
        Some(TEST_ACCOUNT_I105)
    );
}

#[test]
fn build_accounts_onboard_plan_body_rejects_secret_and_legacy_fields() {
    for forbidden in ["private_key", "token", "uaid", "identity_commitment_hex"] {
        let mut args = norito::json!({
            "version": 1,
            "alias": "alice@universal",
            "account_id": TEST_ACCOUNT_I105
        });
        args.as_object_mut()
            .expect("object")
            .insert(forbidden.to_owned(), Value::String("secret".to_owned()));
        let error = build_accounts_onboard_plan_body(args.as_object().expect("object"))
            .expect_err("forbidden field");
        assert!(error.contains(forbidden));
    }
}

#[test]
fn build_accounts_onboard_plan_body_requires_version_alias_and_account() {
    let args = norito::json!({
        "version": 1,
        "alias": "alice@universal"
    });
    let error = build_accounts_onboard_plan_body(args.as_object().expect("object"))
        .expect_err("missing account");
    assert!(error.contains("account_id"));
}

#[test]
fn build_accounts_onboard_apply_body_accepts_only_receipt() {
    let args = norito::json!({ "receipt": { "body": {}, "plan_hash": "hash", "signature": {} } });
    let body =
        build_accounts_onboard_apply_body(args.as_object().expect("object")).expect("apply body");
    assert!(
        body.as_object()
            .is_some_and(|body| body.contains_key("receipt"))
    );

    let forbidden = norito::json!({ "receipt": {}, "private_key": "secret" });
    let error = build_accounts_onboard_apply_body(forbidden.as_object().expect("object"))
        .expect_err("forbidden key");
    assert!(error.contains("private_key"));
}

#[test]
fn build_accounts_faucet_body_collects_shortcut_field() {
    let args = norito::json!({
        "account_id": TEST_ACCOUNT_I105
    });
    let body = build_accounts_faucet_body(args.as_object().expect("object")).expect("body");
    let body = body.as_object().expect("object");
    assert_eq!(
        body.get("account_id").and_then(Value::as_str),
        Some(TEST_ACCOUNT_I105)
    );
}

#[test]
fn build_accounts_faucet_body_rejects_missing_account_id() {
    let args = norito::json!({
        "headers": { "x-test": "1" }
    });
    let err = build_accounts_faucet_body(args.as_object().expect("object")).expect_err("error");
    assert!(err.contains("`account_id` is required"));
}

#[test]
fn build_object_body_or_default_uses_empty_object_when_missing() {
    let args = norito::json!({
        "headers": { "x-test": "1" }
    });
    let body = build_object_body_or_default(args.as_object().expect("object")).expect("body");
    assert_eq!(
        body,
        Value::Object(Map::new()),
        "missing body should default to empty object"
    );
}

#[test]
fn build_object_body_or_default_rejects_non_object_body() {
    let args = norito::json!({
        "body": "invalid"
    });
    let err = build_object_body_or_default(args.as_object().expect("object"))
        .expect_err("should reject non-object body");
    assert!(err.contains("`body` must be an object"));
}

#[test]
fn build_object_body_or_flat_shortcuts_collects_top_level_fields() {
    let args = norito::json!({
        "authority": TEST_ACCOUNT_I105,
        "namespace": "nexus",
        "headers": { "x-test": "1" }
    });
    let body = build_object_body_or_flat_shortcuts(
        args.as_object().expect("object"),
        &["body", "headers", "accept"],
    )
    .expect("body");
    let body = body.as_object().expect("object");
    assert_eq!(
        body.get("authority").and_then(Value::as_str),
        Some(TEST_ACCOUNT_I105)
    );
    assert_eq!(body.get("namespace").and_then(Value::as_str), Some("nexus"));
    assert!(body.get("headers").is_none());
}

#[test]
fn build_object_body_or_flat_shortcuts_rejects_missing_body_and_shortcuts() {
    let args = norito::json!({
        "headers": { "x-test": "1" }
    });
    let err = build_object_body_or_flat_shortcuts(
        args.as_object().expect("object"),
        &["body", "headers", "accept"],
    )
    .expect_err("should reject empty payload");
    assert!(err.contains("`body` is required"));
}
