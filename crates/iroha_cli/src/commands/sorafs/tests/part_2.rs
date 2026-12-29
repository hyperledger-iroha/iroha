#[test]
fn transparency_privacy_aggregate_publish_due_reads_json_payload() {
    let mut file = NamedTempFile::new().expect("privacy aggregate publish-due file");
    file.write_all(
        &norito::json::to_vec(&norito::json!({
            "now_unix": 1_800_000_800_u64,
            "previous_block_hash_hex": ("d4".repeat(32)),
        }))
        .expect("serialize privacy aggregate publish-due JSON"),
    )
    .expect("write privacy aggregate publish-due JSON");
    let args = TransparencyPrivacyAggregatePublishDueArgs {
        payload: file.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, payload| {
        let value: Value = norito::json::from_slice(payload).expect("payload is json");
        assert_eq!(
            value.get("previous_block_hash_hex").and_then(Value::as_str),
            Some("d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4")
        );
        assert!(value.get("cycle_prf_output_hex").is_none());
        json_response(StatusCode::OK, &norito::json!({ "status": "published" }))
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"published\"");
}

#[test]
fn transparency_privacy_aggregate_commands_reject_empty_payloads() {
    let file = NamedTempFile::new().expect("empty privacy aggregate file");
    let mut ctx = TestContext::new();

    let source_args = TransparencyPrivacyAggregateSourceEventArgs {
        payload: file.path().to_path_buf(),
    };
    let err = source_args
        .run_with(&mut ctx, |_client, _| unreachable!("submit must not run"))
        .expect_err("empty source-event payload must be rejected");
    assert!(err.to_string().contains("source-event payload"));

    let publish_args = TransparencyPrivacyAggregatePublishDueArgs {
        payload: file.path().to_path_buf(),
    };
    let err = publish_args
        .run_with(&mut ctx, |_client, _| unreachable!("submit must not run"))
        .expect_err("empty publish-due payload must be rejected");
    assert!(err.to_string().contains("publish-due payload"));
    assert!(ctx.printed.is_empty());
}

#[test]
fn transparency_privacy_aggregate_canary_writes_payload_free_evidence() {
    let source_file = write_json_file(&norito::json!({
        "event_id": "privacy-event-1",
        "occurred_at_unix": 1_800_000_500_u64,
        "population_label": "moderation.global",
        "subject_digest_hex": ("b2".repeat(32)),
        "metrics": [
            { "key": "quarantined", "value": 3_u64, "unit": "count" }
        ],
        "policy_digest_hex": ("a1".repeat(32)),
    }));
    let publish_file = write_json_file(&norito::json!({
        "now_unix": 1_800_000_800_u64,
        "previous_block_hash_hex": ("d4".repeat(32)),
    }));
    let out_dir = TempDir::new().expect("privacy aggregate canary evidence dir");
    let out = out_dir.path().join("nested/evidence.json");
    let args = TransparencyPrivacyAggregateCanaryArgs {
        source_events: vec![source_file.path().to_path_buf()],
        publish_due: vec![publish_file.path().to_path_buf()],
        out: Some(out.clone()),
    };
    let mut ctx = TestContext::new();
    let mut submitted_source = 0_usize;
    let mut submitted_publish = 0_usize;

    args.run_with(
        &mut ctx,
        |_client, payload| {
            submitted_source += 1;
            let value: Value = norito::json::from_slice(payload).expect("source payload JSON");
            assert_eq!(
                value.get("event_id").and_then(Value::as_str),
                Some("privacy-event-1")
            );
            json_response(
                StatusCode::ACCEPTED,
                &norito::json!({
                    "status": "accepted",
                    "event_id": "privacy-event-1"
                }),
            )
        },
        |_client, payload| {
            submitted_publish += 1;
            let value: Value = norito::json::from_slice(payload).expect("publish payload JSON");
            assert_eq!(
                value.get("previous_block_hash_hex").and_then(Value::as_str),
                Some("d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4")
            );
            assert!(value.get("cycle_prf_output_hex").is_none());
            json_response(
                StatusCode::OK,
                &norito::json!({
                    "status": "published",
                    "cycle_id_hex": "aa"
                }),
            )
        },
    )
    .expect("privacy aggregate canary should succeed");

    assert_eq!(submitted_source, 1);
    assert_eq!(submitted_publish, 1);
    assert!(out.exists(), "canary evidence should be written");
    assert_eq!(ctx.printed.len(), 1);
    let evidence: Value = norito::json::from_str(&ctx.printed[0]).expect("canary evidence JSON");
    assert_eq!(
        evidence.get("schema").and_then(Value::as_str),
        Some("sorafs.transparency.privacy_aggregate.canary.v1")
    );
    assert_eq!(
        evidence.get("status").and_then(Value::as_str),
        Some("passed")
    );
    assert_eq!(evidence.get("probe_count").and_then(Value::as_u64), Some(2));
    assert_eq!(
        evidence.get("passed_probe_count").and_then(Value::as_u64),
        Some(2)
    );
    assert_eq!(
        evidence
            .get("payload_bytes_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        evidence
            .get("raw_metric_values_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert!(
        !ctx.printed[0].contains("\"metrics\""),
        "canary evidence must not include raw metric arrays"
    );
    assert!(
        !ctx.printed[0].contains("\"quarantined\""),
        "canary evidence must not include raw metric names"
    );
}

#[test]
fn transparency_privacy_aggregate_canary_records_failed_probe_without_body() {
    let publish_file = write_json_file(&norito::json!({
        "now_unix": 1_800_000_800_u64,
        "aggregate_id_prefix": "moderation",
        "privacy_mode": "suppression",
        "suppression_threshold": 4_u64,
    }));
    let args = TransparencyPrivacyAggregateCanaryArgs {
        source_events: Vec::new(),
        publish_due: vec![publish_file.path().to_path_buf()],
        out: None,
    };
    let mut ctx = TestContext::new();

    args.run_with(
        &mut ctx,
        |_client, _payload| unreachable!("source-event submit must not run"),
        |_client, _payload| {
            json_response(
                StatusCode::BAD_GATEWAY,
                &norito::json!({
                    "error": "scheduler unavailable"
                }),
            )
        },
    )
    .expect("failed probe should still emit canary evidence");

    assert_eq!(ctx.printed.len(), 1);
    let evidence: Value = norito::json::from_str(&ctx.printed[0]).expect("canary evidence JSON");
    assert_eq!(
        evidence.get("status").and_then(Value::as_str),
        Some("failed")
    );
    assert_eq!(
        evidence.get("passed_probe_count").and_then(Value::as_u64),
        Some(0)
    );
    assert!(
        !ctx.printed[0].contains("scheduler unavailable"),
        "canary evidence must not archive response bodies"
    );
}

#[test]
fn transparency_source_entry_submit_reads_json_payload() {
    let mut file = NamedTempFile::new().expect("source entry file");
    file.write_all(
        &norito::json::to_vec(&norito::json!({
            "event_id": "legal-hold-1",
            "occurred_at_unix": 1_800_000_500_u64,
            "subject": "case-401",
            "payload_digest_hex": ("a1".repeat(32)),
        }))
        .expect("serialize source entry JSON"),
    )
    .expect("write source entry JSON");
    let args = TransparencySourceEntrySubmitArgs {
        source_kind: " legal-hold-notice ".to_string(),
        payload: file.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, source_kind, payload| {
        assert_eq!(source_kind, "legal-hold-notice");
        let value: Value = norito::json::from_slice(payload).expect("payload is json");
        assert_eq!(
            value.get("event_id").and_then(Value::as_str),
            Some("legal-hold-1")
        );
        json_response(
            StatusCode::ACCEPTED,
            &norito::json!({ "status": "accepted" }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"accepted\"");
}

#[test]
fn transparency_source_entry_submit_rejects_empty_payload() {
    let file = NamedTempFile::new().expect("source entry file");
    let args = TransparencySourceEntrySubmitArgs {
        source_kind: "legal-hold-notice".to_string(),
        payload: file.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with(&mut ctx, |_client, _, _| {
            unreachable!("submit must not run")
        })
        .expect_err("empty payload must be rejected");
    assert!(err.to_string().contains("source-entry payload"));
    assert!(ctx.printed.is_empty());
}

#[test]
fn transparency_source_entry_canary_writes_payload_free_evidence() {
    let legal_hold_file = write_json_file(&norito::json!({
        "event_id": "legal-hold-1",
        "occurred_at_unix": 1_800_000_500_u64,
        "subject": "case-401",
        "payload_digest_hex": ("a1".repeat(32)),
    }));
    let redaction_file = write_json_file(&norito::json!({
        "event_id": "redaction-1",
        "occurred_at_unix": 1_800_000_600_u64,
        "target": "manifest:alpha",
        "payload_digest_hex": ("b2".repeat(32)),
    }));
    let out_dir = TempDir::new().expect("source-entry canary evidence dir");
    let out = out_dir.path().join("nested/evidence.json");
    let args = TransparencySourceEntryCanaryArgs {
        source_entries: vec![
            format!(" legal-hold-notice = {} ", legal_hold_file.path().display()),
            format!("redaction-notice={}", redaction_file.path().display()),
        ],
        out: Some(out.clone()),
    };
    let mut ctx = TestContext::new();
    let mut submitted = Vec::new();

    args.run_with(&mut ctx, |_client, source_kind, payload| {
        submitted.push(source_kind.to_string());
        let value: Value = norito::json::from_slice(payload).expect("source payload JSON");
        assert!(value.get("event_id").is_some());
        json_response(
            StatusCode::ACCEPTED,
            &norito::json!({
                "status": "accepted",
                "entry_id_hex": "must-not-leak"
            }),
        )
    })
    .expect("source-entry canary should succeed");

    assert_eq!(
        submitted,
        vec![
            "legal-hold-notice".to_string(),
            "redaction-notice".to_string()
        ]
    );
    assert!(out.exists(), "canary evidence should be written");
    assert_eq!(ctx.printed.len(), 1);
    let evidence: Value = norito::json::from_str(&ctx.printed[0]).expect("canary evidence JSON");
    assert_eq!(
        evidence.get("schema").and_then(Value::as_str),
        Some("sorafs.transparency.source_entry.canary.v1")
    );
    assert_eq!(
        evidence.get("status").and_then(Value::as_str),
        Some("passed")
    );
    assert_eq!(evidence.get("probe_count").and_then(Value::as_u64), Some(2));
    assert_eq!(
        evidence.get("passed_probe_count").and_then(Value::as_u64),
        Some(2)
    );
    assert_eq!(
        evidence
            .get("source_entry_probe_count")
            .and_then(Value::as_u64),
        Some(2)
    );
    assert_eq!(
        evidence
            .get("payload_bytes_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        evidence
            .get("response_bodies_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert!(
        !ctx.printed[0].contains("case-401"),
        "canary evidence must not include source payload fields"
    );
    assert!(
        !ctx.printed[0].contains("must-not-leak"),
        "canary evidence must not archive response bodies"
    );
}

#[test]
fn transparency_source_entry_canary_records_failed_probe_without_body() {
    let source_file = write_json_file(&norito::json!({
        "event_id": "evidence-access-1",
        "occurred_at_unix": 1_800_000_500_u64,
        "subject": "case-401",
        "payload_digest_hex": ("a1".repeat(32)),
    }));
    let args = TransparencySourceEntryCanaryArgs {
        source_entries: vec![format!(
            "evidence-access-summary={}",
            source_file.path().display()
        )],
        out: None,
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, source_kind, _payload| {
        assert_eq!(source_kind, "evidence-access-summary");
        json_response(
            StatusCode::BAD_GATEWAY,
            &norito::json!({
                "error": "producer unavailable"
            }),
        )
    })
    .expect("failed probe should still emit canary evidence");

    assert_eq!(ctx.printed.len(), 1);
    let evidence: Value = norito::json::from_str(&ctx.printed[0]).expect("canary evidence JSON");
    assert_eq!(
        evidence.get("status").and_then(Value::as_str),
        Some("failed")
    );
    assert_eq!(
        evidence.get("passed_probe_count").and_then(Value::as_u64),
        Some(0)
    );
    assert!(
        !ctx.printed[0].contains("producer unavailable"),
        "canary evidence must not archive response bodies"
    );
}

#[test]
fn transparency_source_entry_canary_rejects_malformed_specs() {
    let mut ctx = TestContext::new();
    let empty_args = TransparencySourceEntryCanaryArgs {
        source_entries: Vec::new(),
        out: None,
    };
    let err = empty_args
        .run_with(&mut ctx, |_client, _, _| {
            unreachable!("submit must not run")
        })
        .expect_err("missing probes must be rejected");
    assert!(err.to_string().contains("at least one --source-entry"));

    let malformed_args = TransparencySourceEntryCanaryArgs {
        source_entries: vec!["legal-hold-notice".to_string()],
        out: None,
    };
    let err = malformed_args
        .run_with(&mut ctx, |_client, _, _| {
            unreachable!("submit must not run")
        })
        .expect_err("malformed probe must be rejected");
    assert!(err.to_string().contains("KIND=PATH"));
    assert!(ctx.printed.is_empty());
}

fn write_json_file(value: &Value) -> NamedTempFile {
    let mut file = NamedTempFile::new().expect("json file");
    file.write_all(&norito::json::to_vec(value).expect("serialize json"))
        .expect("write json file");
    file
}

#[test]
fn appeals_pricing_quote_reads_json_payload() {
    let file = write_json_file(&norito::json!({
        "class": "content",
        "backlog": 4_u64,
        "evidence_size_mb": 12_u64,
        "urgency": "normal"
    }));
    let args = AppealsPricingQuoteArgs {
        input: file.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, payload| {
        let value: Value = norito::json::from_slice(payload).expect("payload is json");
        assert_eq!(value.get("class").and_then(Value::as_str), Some("content"));
        json_response(StatusCode::OK, &norito::json!({ "deposit_xor": "123" }))
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"123\"");
}

#[test]
fn appeals_finance_deposit_create_reads_json_payload() {
    let file = write_json_file(&norito::json!({
        "case_id": "case-401",
        "payer_account": "payer",
        "destination_account": "treasury",
        "asset_definition_id": "xor#wonderland",
        "deposit_xor": "100",
        "idempotency_key": "case-401-round-7"
    }));
    let args = AppealsFinanceDepositCreateArgs {
        input: file.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, payload| {
        let value: Value = norito::json::from_slice(payload).expect("payload is json");
        assert_eq!(
            value.get("case_id").and_then(Value::as_str),
            Some("case-401")
        );
        json_response(
            StatusCode::OK,
            &norito::json!({ "status": "deposit_instruction" }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("deposit_instruction");
}

#[test]
fn appeals_finance_deposit_get_trims_escrow_id() {
    let args = AppealsFinanceDepositGetArgs {
        escrow_id: " 0xAAAA ".to_string(),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, escrow_id| {
        assert_eq!(escrow_id, "0xAAAA");
        json_response(StatusCode::OK, &norito::json!({ "escrow_id_hex": "aa" }))
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("escrow_id_hex");
}

#[test]
fn appeals_finance_deposit_submit_settlement_accepts_accepted_status() {
    let file = write_json_file(&norito::json!({
        "deposit_confirmation": {
            "escrow_id_hex": ("11".repeat(32)),
            "case_id": "case-401",
            "payer_account": "payer",
            "destination_account": "treasury",
            "asset_definition_id": "xor#wonderland",
            "deposit_xor": "100",
            "idempotency_key": "case-401-round-7"
        },
        "outcome": "uphold"
    }));
    let args = AppealsFinanceDepositSubmitSettlementArgs {
        input: file.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, payload| {
        let value: Value = norito::json::from_slice(payload).expect("payload is json");
        assert_eq!(value.get("outcome").and_then(Value::as_str), Some("uphold"));
        json_response(StatusCode::ACCEPTED, &norito::json!({ "status": "queued" }))
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("queued");
}

#[test]
fn appeals_finance_reports_list_prints_payload() {
    let args = AppealsFinanceReportsArgs { limit: Some(5) };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, filter| {
        assert_eq!(filter.limit, Some(5));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "entries": [
                    { "payload_kind": "appeal_finance_report" }
                ]
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("appeal_finance_report");
}

#[test]
fn appeals_finance_deposit_create_rejects_empty_payload() {
    let file = NamedTempFile::new().expect("empty payload");
    let args = AppealsFinanceDepositCreateArgs {
        input: file.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with(&mut ctx, |_client, _| unreachable!("submit must not run"))
        .expect_err("empty payload must be rejected");
    assert!(err.to_string().contains("appeal finance deposit payload"));
    assert!(ctx.printed.is_empty());
}

fn signed_moderation_repro_manifest_fixture() -> ModerationReproManifestV1 {
    use iroha_data_model::sorafs::moderation::{
        MODERATION_REPRO_MANIFEST_VERSION_V1, ModerationModelFingerprintV1, ModerationReproBodyV1,
        ModerationReproSignatureV1, ModerationSeedMaterialV1, ModerationThresholdsV1,
    };

    let mut body = ModerationReproBodyV1 {
        schema_version: MODERATION_REPRO_MANIFEST_VERSION_V1,
        manifest_id: [0xA1; 16],
        manifest_digest: [0xB2; 32],
        runner_hash: [0xC3; 32],
        runtime_version: "sorafs-ai-runner cli-test".to_string(),
        issued_at_unix: 1_800_000_000,
        seed_material: ModerationSeedMaterialV1 {
            domain_tag: "sfm4a:cli-test".to_string(),
            seed_version: 1,
            run_nonce: [0xD4; 32],
        },
        thresholds: ModerationThresholdsV1 {
            quarantine: 6_000,
            escalate: 8_500,
        },
        models: vec![ModerationModelFingerprintV1 {
            model_id: [0x11; 16],
            artifact_path: "models/model-11.norito".to_string(),
            artifact_bytes: 1,
            artifact_digest: [0x22; 32],
            weights_digest: [0x33; 32],
            engine: iroha_data_model::sorafs::moderation::ModerationModelEngineV1::DeterministicLinearV1,
            feature_profile: iroha_data_model::sorafs::moderation::ModerationFeatureProfileV1::ByteHistogramAndBigramV1,
            calibration_knot_count: 2,
            max_input_bytes: 1024,
            max_operations: 3073,
            working_memory_bytes: 4096,
            weight: Some(10_000),
        }],
        notes: Some("cli registry fixture".to_string()),
    };
    body.refresh_manifest_digest()
        .expect("refresh moderation fixture digest");
    let keypair = KeyPair::try_from_seed(vec![0xE5; 32], Algorithm::Ed25519)
        .expect("derive moderation fixture keypair");
    let signature = iroha_crypto::SignatureOf::try_new(keypair.private_key(), &body)
        .expect("sign moderation fixture body");
    ModerationReproManifestV1 {
        body,
        signatures: vec![ModerationReproSignatureV1 {
            role: "council".to_string(),
            public_key: keypair.public_key().clone(),
            signature,
        }],
    }
}

fn adversarial_corpus_manifest_fixture() -> AdversarialCorpusManifestV1 {
    use iroha_data_model::sorafs::moderation::{
        ADVERSARIAL_CORPUS_VERSION_V1, AdversarialPerceptualFamilyV1,
        AdversarialPerceptualVariantV1,
    };

    AdversarialCorpusManifestV1 {
        schema_version: ADVERSARIAL_CORPUS_VERSION_V1,
        issued_at_unix: 1_800_000_100,
        cohort_label: Some("cli-registry-fixture".to_string()),
        families: vec![AdversarialPerceptualFamilyV1 {
            family_id: [0x44; 16],
            description: "jpeg jitter corpus".to_string(),
            variants: vec![AdversarialPerceptualVariantV1 {
                variant_id: [0x55; 16],
                attack_vector: "jpeg_jitter".to_string(),
                reference_cid_b64: None,
                perceptual_hash: Some([0x66; 32]),
                hamming_radius: 8,
                embedding_digest: None,
                notes: Some("cli registry variant".to_string()),
            }],
        }],
    }
}

fn moderation_ballot_reveal_fixture() -> SoraFsModerationBallotRevealV1 {
    use iroha_data_model::sorafs::moderation::{
        SORAFS_MODERATION_BALLOT_CONTEXT_VERSION_V1, SORAFS_MODERATION_BALLOT_REVEAL_VERSION_V1,
        SoraFsModerationBallotContextV1, SoraFsModerationVoteChoice,
    };

    SoraFsModerationBallotRevealV1 {
        version: SORAFS_MODERATION_BALLOT_REVEAL_VERSION_V1,
        context: SoraFsModerationBallotContextV1 {
            version: SORAFS_MODERATION_BALLOT_CONTEXT_VERSION_V1,
            case_id: "case-401".to_string(),
            evidence_bundle_digest: [0xA1; 32],
            appeal_finance_config_version: "appeal-fee-v1".to_string(),
            panel_roster_hash: [0xB2; 32],
            policy_reference: "moderation-policy-v1".to_string(),
            evidence_uri: Some("dag://evidence/case-401".to_string()),
        },
        round_id: "round-7".to_string(),
        juror_id: "juror-1@moderation".to_string(),
        choice: SoraFsModerationVoteChoice::Overturn,
        nonce: vec![0xC3; 32],
        revealed_at_unix_ms: 0,
    }
}

fn moderation_ballot_reveal_fixture_for_juror(juror_id: &str) -> SoraFsModerationBallotRevealV1 {
    let mut reveal = moderation_ballot_reveal_fixture();
    reveal.juror_id = juror_id.to_string();
    reveal
}

fn moderation_ballot_commit_fixture_for_juror(juror_id: &str) -> SoraFsModerationBallotCommitV1 {
    use iroha_data_model::sorafs::moderation::SORAFS_MODERATION_BALLOT_COMMIT_VERSION_V1;

    let reveal = moderation_ballot_reveal_fixture_for_juror(juror_id);
    SoraFsModerationBallotCommitV1 {
        version: SORAFS_MODERATION_BALLOT_COMMIT_VERSION_V1,
        context: reveal.context.clone(),
        round_id: reveal.round_id.clone(),
        juror_id: reveal.juror_id.clone(),
        commitment_blake2b_256: reveal.compute_commitment(),
        committed_at_unix_ms: 0,
    }
}

fn moderation_commit_from_transaction(
    transaction: &SignedTransaction,
) -> SoraFsModerationBallotCommitV1 {
    let iroha_data_model::transaction::Executable::Instructions(instructions) =
        transaction.instructions()
    else {
        panic!("moderation commit transaction must contain instructions");
    };
    assert_eq!(instructions.len(), 1);
    let instruction = instructions[0]
        .as_any()
        .downcast_ref::<SubmitSorafsModerationCommit>()
        .expect("native moderation commit instruction");
    decode_from_bytes(instruction.commit_payload()).expect("decode embedded moderation commit")
}

fn moderation_reveal_from_transaction(
    transaction: &SignedTransaction,
) -> SoraFsModerationBallotRevealV1 {
    let iroha_data_model::transaction::Executable::Instructions(instructions) =
        transaction.instructions()
    else {
        panic!("moderation reveal transaction must contain instructions");
    };
    assert_eq!(instructions.len(), 1);
    let instruction = instructions[0]
        .as_any()
        .downcast_ref::<SubmitSorafsModerationReveal>()
        .expect("native moderation reveal instruction");
    decode_from_bytes(instruction.reveal_payload()).expect("decode embedded moderation reveal")
}

fn moderation_finalization_from_transaction(
    transaction: &SignedTransaction,
) -> &FinalizeSorafsModerationCase {
    let iroha_data_model::transaction::Executable::Instructions(instructions) =
        transaction.instructions()
    else {
        panic!("moderation finalization transaction must contain instructions");
    };
    assert_eq!(instructions.len(), 1);
    instructions[0]
        .as_any()
        .downcast_ref::<FinalizeSorafsModerationCase>()
        .expect("native moderation finalization instruction")
}

fn write_commit_reveal_status_file(
    missing_commit_jurors: &[&str],
    missing_reveal_jurors: &[&str],
    ready_to_tally: bool,
) -> NamedTempFile {
    let status = norito::json!({
        "schema": "sorafs.moderation.quarantine.commit_reveal_status.v1",
        "status": "coordinated",
        "payload_bytes_included": false,
        "private_payloads_included": false,
        "ballots": [{
            "case_id": "case-401",
            "round_id": "round-7",
            "missing_commit_jurors": (
                missing_commit_jurors
                    .iter()
                    .copied()
                    .map(Value::from)
                    .collect::<Vec<_>>()
            ),
            "missing_reveal_jurors": (
                missing_reveal_jurors
                    .iter()
                    .copied()
                    .map(Value::from)
                    .collect::<Vec<_>>()
            ),
            "ready_to_tally": (ready_to_tally)
        }]
    });
    write_json_file(&status)
}

fn juror_notifications_manifest_fixture(private_payload_included: bool) -> Value {
    norito::json!({
        "schema": "sorafs.moderation.quarantine.juror_notifications.v1",
        "source": "juror-plan",
        "status": "ready",
        "quarantine_id_hex": "abababababababababababababababab",
        "planned_juror_count": 1_u64,
        "notification_count": 1_u64,
        "skipped_complete_count": 0_u64,
        "pending_commit_count": 1_u64,
        "pending_reveal_count": 0_u64,
        "delivery_transport": "operator-managed",
        "delivery_semantics": "at-least-once-with-dedup-key",
        "payload_bytes_included": false,
        "private_payloads_included": false,
        "notifications": [{
            "schema": "sorafs.moderation.juror_notification.v1",
            "delivery_id": "notify-1",
            "dedup_key": "sorafs-moderation-juror:notify-1",
            "delivery_status": "ready_for_delivery",
            "delivery_transport": "operator-managed",
            "quarantine_id_hex": "abababababababababababababababab",
            "case_id": "case-401",
            "round_id": "round-7",
            "juror_id": "juror-1@moderation",
            "signed_by": "juror-1@moderation",
            "action": "submit_commit",
            "notification_status": "commit_required",
            "route": "/v1/sorafs/moderation/ballots/commits",
            "cli": ["iroha", "sorafs", "moderation", "ballots", "commit"],
            "subject": "SoraFS moderation commit required",
            "body": "Build the private commit payload locally.",
            "deadline_unix_ms": 1_800_000_200_000_u64,
            "evidence_uri": "dag://evidence/case-401",
            "payload_bytes_included": false,
            "private_payload_included": (private_payload_included),
            "private_payload_source": "juror-local"
        }]
    })
}

#[test]
fn moderation_ballots_list_prints_payload() {
    let args = ModerationBallotsListArgs { limit: Some(8) };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, filter| {
        assert_eq!(filter.limit, Some(8));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "ballots": [
                    { "case_id": "case-401", "round_id": "round-7" }
                ]
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"ballots\"");
}

#[test]
fn moderation_ballots_get_trims_identifiers() {
    let args = ModerationBallotsGetArgs {
        case_id: " case-401 ".to_string(),
        round_id: " round-7 ".to_string(),
        limit: Some(3),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, case_id, round_id, filter| {
        assert_eq!(case_id, "case-401");
        assert_eq!(round_id, "round-7");
        assert_eq!(filter.limit, Some(3));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "case_id": "case-401",
                "round_id": "round-7"
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"case-401\"");
}

#[test]
fn moderation_ballots_no_show_plan_trims_identifiers_and_prints_payload() {
    let args = ModerationBallotsNoShowPlanArgs {
        case_id: " case-401 ".to_string(),
        round_id: " round-7 ".to_string(),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, case_id, round_id| {
        assert_eq!(case_id, "case-401");
        assert_eq!(round_id, "round-7");
        json_response(StatusCode::OK, &norito::json!({
                "schema": "sorafs.moderation.ballot.no_show_plan.v1",
                "case_id": "case-401",
                "round_id": "round-7",
                "no_show_count": 2,
                "penalty_plan_digest_hex": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            }))
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"no_show_count\"");
    assert!(ctx.printed[0].contains("\"penalty_plan_digest_hex\""));
}

#[test]
fn moderation_ballots_events_prints_payload() {
    let args = ModerationBallotsEventsArgs {
        since: Some(12),
        limit: Some(4),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, filter| {
        assert_eq!(filter.since, Some(12));
        assert_eq!(filter.limit, Some(4));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "events": [
                    { "sequence": 13, "kind": "commit_accepted" }
                ]
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"events\"");
}

#[test]
fn moderation_ballots_commit_reads_json_payload() {
    let mut ctx = TestContext::new();
    let commit = moderation_ballot_commit_fixture_for_juror(&ctx.cfg.account.to_string());
    let mut file = NamedTempFile::new().expect("commit file");
    file.write_all(
        norito::json::to_json_pretty(&commit)
            .expect("render commit json")
            .as_bytes(),
    )
    .expect("write commit json");
    let args = ModerationBallotsCommitArgs {
        payload: file.path().to_path_buf(),
        format: "json".to_string(),
    };
    args.run_with(&mut ctx, |_client, transaction| {
        assert_eq!(moderation_commit_from_transaction(transaction), commit);
        Ok(transaction.hash())
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"transaction_hash_hex\"");
}

#[test]
fn moderation_ballots_reveal_reads_norito_payload() {
    let mut ctx = TestContext::new();
    let reveal = moderation_ballot_reveal_fixture_for_juror(&ctx.cfg.account.to_string());
    let encoded = to_bytes(&reveal).expect("encode reveal");
    let mut file = NamedTempFile::new().expect("reveal file");
    file.write_all(&encoded).expect("write reveal norito");
    let args = ModerationBallotsRevealArgs {
        payload: file.path().to_path_buf(),
        format: "norito".to_string(),
    };
    args.run_with(&mut ctx, |_client, transaction| {
        assert_eq!(moderation_reveal_from_transaction(transaction), reveal);
        Ok(transaction.hash())
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"transaction_hash_hex\"");
}

#[test]
fn moderation_ballots_tally_builds_request() {
    let args = ModerationBallotsTallyArgs {
        case_id: " case-401 ".to_string(),
        round_id: " round-7 ".to_string(),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, transaction| {
        let instruction = moderation_finalization_from_transaction(transaction);
        assert_eq!(instruction.case_id(), "case-401");
        assert_eq!(instruction.round_id(), "round-7");
        Ok(transaction.hash())
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"transaction_hash_hex\"");
}

#[test]
fn moderation_ballots_commit_rejects_invalid_format() {
    let file = NamedTempFile::new().expect("commit file");
    let args = ModerationBallotsCommitArgs {
        payload: file.path().to_path_buf(),
        format: "yaml".to_string(),
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with(&mut ctx, |_client, _| unreachable!("submit must not run"))
        .expect_err("invalid format must be rejected");
    assert!(err.to_string().contains("--format"));
    assert!(ctx.printed.is_empty());
}

#[test]
fn moderation_native_action_and_coordination_inputs_are_bounded() {
    let action = NamedTempFile::new().expect("action payload file");
    action
        .as_file()
        .set_len((MODERATION_NATIVE_ACTION_INPUT_MAX_BYTES_V1 + 1) as u64)
        .expect("extend action payload");
    let action_err = read_moderation_ballot_payload_file(action.path())
        .expect_err("oversized native action input must be rejected");
    assert!(action_err.to_string().contains("between 1 and"));

    let status = NamedTempFile::new().expect("coordination status file");
    status
        .as_file()
        .set_len((MODERATION_COORDINATION_STATUS_MAX_BYTES_V1 + 1) as u64)
        .expect("extend coordination status");
    let status_err = load_moderation_commit_reveal_status_payload(status.path())
        .expect_err("oversized coordination input must be rejected");
    assert!(status_err.to_string().contains("between 1 and"));
}

#[test]
fn moderation_native_juror_actions_reject_caller_timestamps() {
    let ctx = TestContext::new();
    let client = ctx.client_from_config();
    let juror_id = client.account.to_string();
    let mut commit = moderation_ballot_commit_fixture_for_juror(&juror_id);
    commit.committed_at_unix_ms = 1;
    let commit_err = build_moderation_commit_transaction(&client, &commit)
        .expect_err("caller-supplied commit timestamp must be rejected");
    assert!(commit_err.to_string().contains("must be zero"));

    let mut reveal = moderation_ballot_reveal_fixture_for_juror(&juror_id);
    reveal.revealed_at_unix_ms = 1;
    let reveal_err = build_moderation_reveal_transaction(&client, &reveal)
        .expect_err("caller-supplied reveal timestamp must be rejected");
    assert!(reveal_err.to_string().contains("must be zero"));
}

#[test]
fn moderation_native_juror_actions_require_transaction_authority() {
    let ctx = TestContext::new();
    let client = ctx.client_from_config();
    let commit = moderation_ballot_commit_fixture_for_juror("other-juror@moderation");
    let commit_err = build_moderation_commit_transaction(&client, &commit)
        .expect_err("substituted commit juror must be rejected");
    assert!(commit_err.to_string().contains("transaction authority"));

    let reveal = moderation_ballot_reveal_fixture_for_juror("other-juror@moderation");
    let reveal_err = build_moderation_reveal_transaction(&client, &reveal)
        .expect_err("substituted reveal juror must be rejected");
    assert!(reveal_err.to_string().contains("transaction authority"));
}

#[test]
fn moderation_ballots_execute_submits_pending_actions_payload_free() {
    let mut ctx = TestContext::new();
    let juror_id = ctx.cfg.account.to_string();
    let commit = moderation_ballot_commit_fixture_for_juror(&juror_id);
    let reveal = moderation_ballot_reveal_fixture_for_juror(&juror_id);
    let mut commit_file = NamedTempFile::new().expect("commit file");
    commit_file
        .write_all(
            norito::json::to_json_pretty(&commit)
                .expect("render commit json")
                .as_bytes(),
        )
        .expect("write commit json");
    let mut reveal_file = NamedTempFile::new().expect("reveal file");
    reveal_file
        .write_all(&to_bytes(&reveal).expect("encode reveal"))
        .expect("write reveal norito");
    let status_file =
        write_commit_reveal_status_file(&[juror_id.as_str()], &[juror_id.as_str()], true);
    let args = ModerationBallotsExecuteArgs {
        status: status_file.path().to_path_buf(),
        commit_payloads: vec![commit_file.path().to_path_buf()],
        reveal_payloads: vec![reveal_file.path().to_path_buf()],
        commit_format: "json".to_string(),
        reveal_format: "norito".to_string(),
        submit_tally: true,
    };
    let mut committed = Vec::new();
    let mut revealed = Vec::new();
    let mut tallied = Vec::new();

    args.run_with(
        &mut ctx,
        |_client, transaction| {
            committed.push(moderation_commit_from_transaction(transaction).juror_id);
            Ok(transaction.hash())
        },
        |_client, transaction| {
            revealed.push(moderation_reveal_from_transaction(transaction).juror_id);
            Ok(transaction.hash())
        },
        |_client, transaction| {
            let instruction = moderation_finalization_from_transaction(transaction);
            tallied.push((
                instruction.case_id().to_string(),
                instruction.round_id().to_string(),
            ));
            Ok(transaction.hash())
        },
    )
    .expect("execution should succeed");

    assert_eq!(committed, vec![juror_id.clone()]);
    assert_eq!(revealed, vec![juror_id]);
    assert_eq!(
        tallied,
        vec![("case-401".to_string(), "round-7".to_string())]
    );
    assert_eq!(ctx.printed.len(), 1);
    let summary: Value = norito::json::from_str(&ctx.printed[0]).expect("execution summary JSON");
    assert_eq!(
        summary.get("schema").and_then(Value::as_str),
        Some("sorafs.moderation.ballots.execution.v1")
    );
    assert_eq!(summary.get("action_count").and_then(Value::as_u64), Some(3));
    assert_eq!(
        summary
            .get("payload_bytes_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        summary
            .get("private_payloads_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert!(
        !ctx.printed[0].contains("nonce"),
        "execution summary must not print reveal payload internals"
    );
}

#[test]
fn moderation_ballots_execute_rejects_non_pending_commit() {
    let commit = moderation_ballot_commit_fixture_for_juror("juror-1@moderation");
    let mut commit_file = NamedTempFile::new().expect("commit file");
    commit_file
        .write_all(
            norito::json::to_json_pretty(&commit)
                .expect("render commit json")
                .as_bytes(),
        )
        .expect("write commit json");
    let status_file = write_commit_reveal_status_file(&["juror-other@moderation"], &[], false);
    let args = ModerationBallotsExecuteArgs {
        status: status_file.path().to_path_buf(),
        commit_payloads: vec![commit_file.path().to_path_buf()],
        reveal_payloads: Vec::new(),
        commit_format: "json".to_string(),
        reveal_format: "json".to_string(),
        submit_tally: false,
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with(
            &mut ctx,
            |_client, _| unreachable!("commit submit must not run"),
            |_client, _| unreachable!("reveal submit must not run"),
            |_client, _| unreachable!("tally submit must not run"),
        )
        .expect_err("non-pending commit must be rejected");

    assert!(err.to_string().contains("not pending in --status"));
    assert!(ctx.printed.is_empty());
}

#[test]
fn moderation_ballots_executor_bundle_writes_supervised_job_payload_free() {
    let temp = TempDir::new().expect("executor bundle temp dir");
    let bundle_dir = temp.path().join("executor-bundle");
    let status_path = temp.path().join("runtime/commit-reveal-status.json");
    let commit_path = temp.path().join("private/commit.json");
    let reveal_path = temp.path().join("private/reveal.to");
    let args = ModerationBallotsExecutorBundleArgs {
        status: status_path.clone(),
        bundle_out: bundle_dir.clone(),
        commit_payloads: vec![commit_path.clone()],
        reveal_payloads: vec![reveal_path.clone()],
        commit_format: "json".to_string(),
        reveal_format: "norito".to_string(),
        submit_tally: true,
        iroha_bin: "/usr/local/bin/iroha".to_string(),
        service_name: "org.sora.sorafs.ballots-executor-test".to_string(),
        service_user: "sorafs-exec".to_string(),
        service_group: "sorafs-exec".to_string(),
        interval_secs: 30,
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx)
        .expect("executor bundle should be written");

    assert_eq!(ctx.printed.len(), 1);
    let summary: Value =
        norito::json::from_str(&ctx.printed[0]).expect("executor bundle summary JSON");
    assert_eq!(
        summary.get("schema").and_then(Value::as_str),
        Some("sorafs.moderation.ballots.executor_bundle.v1")
    );
    assert_eq!(
        summary.get("commit_payload_count").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        summary.get("reveal_payload_count").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        summary.get("submit_tally").and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        summary
            .get("payload_bytes_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        summary
            .get("private_payloads_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        summary
            .get("private_payload_files_copied")
            .and_then(Value::as_bool),
        Some(false)
    );

    let run_script = fs::read_to_string(bundle_dir.join("run.sh")).expect("read run script");
    assert!(run_script.contains("sorafs moderation ballots execute"));
    assert!(run_script.contains("--submit-tally"));
    assert!(run_script.contains(&format!("--commit-payload='{}'", commit_path.display())));
    assert!(run_script.contains(&format!("--reveal-payload='{}'", reveal_path.display())));
    assert!(!run_script.contains("nonce"));

    let env = fs::read_to_string(bundle_dir.join("executor.env")).expect("read env");
    assert!(env.contains("IROHA_BIN='/usr/local/bin/iroha'"));
    assert!(env.contains(&format!(
        "SORAFS_BALLOTS_EXECUTOR_STATUS_PATH='{}'",
        status_path.display()
    )));
    assert!(!env.contains("commitment_blake2b_256"));

    let systemd =
        fs::read_to_string(bundle_dir.join("org.sora.sorafs.ballots-executor-test.service"))
            .expect("read systemd unit");
    assert!(systemd.contains("Type=oneshot"));
    assert!(systemd.contains("NoNewPrivileges=true"));
    let timer = fs::read_to_string(bundle_dir.join("org.sora.sorafs.ballots-executor-test.timer"))
        .expect("read systemd timer");
    assert!(timer.contains("OnUnitActiveSec=30s"));
    let launchd =
        fs::read_to_string(bundle_dir.join("org.sora.sorafs.ballots-executor-test.plist"))
            .expect("read launchd plist");
    assert!(launchd.contains("<key>StartInterval</key>"));
    assert!(launchd.contains("<integer>30</integer>"));
    let metadata: Value =
        norito::json::from_slice(&fs::read(bundle_dir.join("bundle.json")).expect("metadata"))
            .expect("metadata JSON");
    assert_eq!(
        metadata.get("schema").and_then(Value::as_str),
        Some("sorafs.moderation.ballots.executor_bundle.v1")
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        let mode = fs::metadata(bundle_dir.join("run.sh"))
            .expect("run script metadata")
            .permissions()
            .mode();
        assert_ne!(mode & 0o111, 0, "run.sh should be executable");
    }
}

#[test]
fn moderation_ballots_executor_bundle_rejects_empty_action_set() {
    let temp = TempDir::new().expect("executor bundle temp dir");
    let args = ModerationBallotsExecutorBundleArgs {
        status: temp.path().join("status.json"),
        bundle_out: temp.path().join("executor-bundle"),
        commit_payloads: Vec::new(),
        reveal_payloads: Vec::new(),
        commit_format: "json".to_string(),
        reveal_format: "json".to_string(),
        submit_tally: false,
        iroha_bin: "iroha".to_string(),
        service_name: "org.sora.sorafs.ballots-executor-test".to_string(),
        service_user: "sorafs-exec".to_string(),
        service_group: "sorafs-exec".to_string(),
        interval_secs: 60,
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with(&mut ctx)
        .expect_err("empty executor bundle action set must be rejected");

    assert!(err.to_string().contains("at least one --commit-payload"));
    assert!(ctx.printed.is_empty());
    assert!(
        !temp.path().join("executor-bundle").exists(),
        "bundle directory must not be created on validation failure"
    );
}

#[test]
fn moderation_ballots_executor_canary_writes_payload_free_evidence() {
    let temp = TempDir::new().expect("executor canary temp dir");
    let bundle_dir = temp.path().join("executor-bundle");
    let bundle_args = ModerationBallotsExecutorBundleArgs {
        status: temp.path().join("runtime/commit-reveal-status.json"),
        bundle_out: bundle_dir.clone(),
        commit_payloads: vec![temp.path().join("private/commit.json")],
        reveal_payloads: vec![temp.path().join("private/reveal.to")],
        commit_format: "json".to_string(),
        reveal_format: "norito".to_string(),
        submit_tally: true,
        iroha_bin: "/usr/local/bin/iroha".to_string(),
        service_name: "org.sora.sorafs.ballots-executor-test".to_string(),
        service_user: "sorafs-exec".to_string(),
        service_group: "sorafs-exec".to_string(),
        interval_secs: 30,
    };
    let mut setup_ctx = TestContext::new();
    bundle_args
        .run_with(&mut setup_ctx)
        .expect("executor bundle should be written");
    let execution_summary = write_json_file(&norito::json!({
        "schema": "sorafs.moderation.ballots.execution.v1",
        "source": "commit-reveal-status",
        "status": "executed",
        "action_count": 2_u64,
        "commit_action_count": 1_u64,
        "reveal_action_count": 0_u64,
        "tally_action_count": 1_u64,
        "payload_bytes_included": false,
        "private_payloads_included": false,
        "actions": [{
            "action": "commit",
            "case_id": "case-401",
            "round_id": "round-7",
            "juror_id": "juror-1@moderation",
            "transaction_hash_hex": ("ab".repeat(32)),
            "payload_bytes_included": false,
            "private_payloads_included": false
        }, {
            "action": "tally",
            "case_id": "case-401",
            "round_id": "round-7",
            "juror_id": null,
            "transaction_hash_hex": ("cd".repeat(32)),
            "payload_bytes_included": false,
            "private_payloads_included": false
        }]
    }));
    let out = temp.path().join("nested/executor-canary.json");
    let args = ModerationBallotsExecutorCanaryArgs {
        bundle: bundle_dir.clone(),
        execution_summary: Some(execution_summary.path().to_path_buf()),
        out: Some(out.clone()),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx)
        .expect("executor canary should emit evidence");

    assert_eq!(ctx.printed.len(), 1);
    assert!(out.exists(), "executor canary evidence should be written");
    let evidence: Value =
        norito::json::from_str(&ctx.printed[0]).expect("executor canary evidence JSON");
    assert_eq!(
        evidence.get("schema").and_then(Value::as_str),
        Some("sorafs.moderation.ballots.executor_canary.v1")
    );
    assert_eq!(
        evidence.get("status").and_then(Value::as_str),
        Some("passed")
    );
    assert_eq!(
        evidence.get("artifact_count").and_then(Value::as_u64),
        Some(7)
    );
    assert_eq!(
        evidence
            .get("passed_artifact_count")
            .and_then(Value::as_u64),
        Some(7)
    );
    assert_eq!(
        evidence
            .get("execution_summary_present")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        evidence
            .get("payload_bytes_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        evidence
            .get("private_payloads_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert!(
        !ctx.printed[0].contains("payload_b64"),
        "canary evidence must not include payload bytes"
    );
    assert!(
        !ctx.printed[0].contains("nonce"),
        "canary evidence must not include reveal internals"
    );
    let artifacts = evidence
        .get("artifacts")
        .and_then(Value::as_array)
        .expect("artifact probes");
    assert!(
        artifacts
            .iter()
            .any(|artifact| artifact.get("kind").and_then(Value::as_str) == Some("run_script"))
    );
}

#[test]
fn moderation_ballots_executor_canary_rejects_payload_bearing_summary() {
    let temp = TempDir::new().expect("executor canary temp dir");
    let bundle_dir = temp.path().join("executor-bundle");
    let bundle_args = ModerationBallotsExecutorBundleArgs {
        status: temp.path().join("runtime/commit-reveal-status.json"),
        bundle_out: bundle_dir.clone(),
        commit_payloads: vec![temp.path().join("private/commit.json")],
        reveal_payloads: Vec::new(),
        commit_format: "json".to_string(),
        reveal_format: "json".to_string(),
        submit_tally: false,
        iroha_bin: "iroha".to_string(),
        service_name: "org.sora.sorafs.ballots-executor-test".to_string(),
        service_user: "sorafs-exec".to_string(),
        service_group: "sorafs-exec".to_string(),
        interval_secs: 60,
    };
    let mut setup_ctx = TestContext::new();
    bundle_args
        .run_with(&mut setup_ctx)
        .expect("executor bundle should be written");
    let execution_summary = write_json_file(&norito::json!({
        "schema": "sorafs.moderation.ballots.execution.v1",
        "payload_bytes_included": false,
        "private_payloads_included": false,
        "payload_b64": "AAAA",
        "actions": []
    }));
    let args = ModerationBallotsExecutorCanaryArgs {
        bundle: bundle_dir,
        execution_summary: Some(execution_summary.path().to_path_buf()),
        out: None,
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with(&mut ctx)
        .expect_err("payload-bearing execution summary must be rejected");

    assert!(err.to_string().contains("payload bytes"));
    assert!(ctx.printed.is_empty());
}

#[test]
fn moderation_quarantine_notifications_deliver_writes_outbox_and_webhook_summary() {
    let manifest = juror_notifications_manifest_fixture(false);
    let manifest_file = write_json_file(&manifest);
    let out_dir = TempDir::new().expect("notification outbox");
    let args = ModerationQuarantineNotificationsDeliverArgs {
        manifest: manifest_file.path().to_path_buf(),
        out_dir: Some(out_dir.path().to_path_buf()),
        webhook_url: Some("https://moderation.example.test/webhook".to_string()),
        timeout_secs: 5,
    };
    let mut ctx = TestContext::new();
    let mut posts = Vec::new();

    args.run_with(&mut ctx, |url, body| {
        assert_eq!(url, "https://moderation.example.test/webhook");
        posts.push(body.to_vec());
        json_response(
            StatusCode::ACCEPTED,
            &norito::json!({
                "status": "accepted"
            }),
        )
    })
    .expect("notification delivery should succeed");

    assert_eq!(posts.len(), 1);
    let posted: Value = norito::json::from_slice(&posts[0]).expect("posted notification JSON");
    assert_eq!(
        posted.get("delivery_id").and_then(Value::as_str),
        Some("notify-1")
    );
    let outbox_file = out_dir.path().join("notify-1.json");
    assert!(outbox_file.exists(), "outbox file should be written");
    let outbox_body = fs::read_to_string(outbox_file).expect("read outbox file");
    assert!(!outbox_body.contains("payload_b64"));

    assert_eq!(ctx.printed.len(), 1);
    let summary: Value = norito::json::from_str(&ctx.printed[0]).expect("delivery summary JSON");
    assert_eq!(
        summary.get("schema").and_then(Value::as_str),
        Some("sorafs.moderation.juror_notifications.delivery.v1")
    );
    assert_eq!(
        summary.get("delivery_count").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        summary
            .get("payload_bytes_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        summary
            .get("private_payloads_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert!(
        !ctx.printed[0].contains("Build the private commit payload locally."),
        "delivery summary must not repeat notification body text"
    );
}

#[test]
fn moderation_quarantine_notifications_deliver_rejects_private_payload_flags() {
    let manifest = juror_notifications_manifest_fixture(true);
    let manifest_file = write_json_file(&manifest);
    let out_dir = TempDir::new().expect("notification outbox");
    let args = ModerationQuarantineNotificationsDeliverArgs {
        manifest: manifest_file.path().to_path_buf(),
        out_dir: Some(out_dir.path().to_path_buf()),
        webhook_url: None,
        timeout_secs: 5,
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with(&mut ctx, |_url, _body| {
            unreachable!("webhook delivery must not run")
        })
        .expect_err("private payload flag must be rejected");

    assert!(err.to_string().contains("private_payload_included"));
    assert!(ctx.printed.is_empty());
    assert!(
        fs::read_dir(out_dir.path())
            .expect("read outbox dir")
            .next()
            .is_none(),
        "outbox must stay empty on validation failure"
    );
}

#[test]
fn moderation_quarantine_notifications_canary_writes_payload_free_evidence() {
    let manifest = juror_notifications_manifest_fixture(false);
    let manifest_file = write_json_file(&manifest);
    let out_dir = TempDir::new().expect("canary evidence dir");
    let out = out_dir.path().join("nested/evidence.json");
    let args = ModerationQuarantineNotificationsCanaryArgs {
        manifest: manifest_file.path().to_path_buf(),
        webhook_url: "https://moderation.example.test/webhook".to_string(),
        out: Some(out.clone()),
        timeout_secs: 5,
    };
    let mut ctx = TestContext::new();
    let mut posts = Vec::new();

    args.run_with(&mut ctx, |url, body| {
        assert_eq!(url, "https://moderation.example.test/webhook");
        posts.push(body.to_vec());
        json_response(
            StatusCode::ACCEPTED,
            &norito::json!({
                "status": "accepted"
            }),
        )
    })
    .expect("canary should succeed");

    assert_eq!(posts.len(), 1);
    assert!(out.exists(), "canary evidence file should be written");
    assert_eq!(ctx.printed.len(), 1);
    let evidence: Value = norito::json::from_str(&ctx.printed[0]).expect("canary evidence JSON");
    assert_eq!(
        evidence.get("schema").and_then(Value::as_str),
        Some("sorafs.moderation.juror_notifications.transport_canary.v1")
    );
    assert_eq!(
        evidence.get("status").and_then(Value::as_str),
        Some("passed")
    );
    assert_eq!(evidence.get("probe_count").and_then(Value::as_u64), Some(1));
    assert_eq!(
        evidence.get("accepted_count").and_then(Value::as_u64),
        Some(1)
    );
    assert!(
        evidence
            .get("manifest_body_blake3_hex")
            .and_then(Value::as_str)
            .is_some(),
        "canary evidence should expose the typed manifest digest key"
    );
    assert!(
        evidence.get("manifest_body_blake3").is_none(),
        "canary evidence must not emit the ambiguous manifest digest key"
    );
    assert_eq!(
        evidence
            .get("payload_bytes_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        evidence
            .get("private_payloads_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert!(
        !ctx.printed[0].contains("Build the private commit payload locally."),
        "canary evidence must not repeat notification body text"
    );
}

#[test]
fn moderation_quarantine_notifications_canary_records_failed_probe_without_body() {
    let manifest = juror_notifications_manifest_fixture(false);
    let manifest_file = write_json_file(&manifest);
    let args = ModerationQuarantineNotificationsCanaryArgs {
        manifest: manifest_file.path().to_path_buf(),
        webhook_url: "https://moderation.example.test/webhook".to_string(),
        out: None,
        timeout_secs: 5,
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_url, _body| {
        json_response(
            StatusCode::BAD_GATEWAY,
            &norito::json!({
                "error": "transport unavailable"
            }),
        )
    })
    .expect("canary should emit failed evidence instead of hiding probe failure");

    let evidence: Value = norito::json::from_str(&ctx.printed[0]).expect("canary evidence JSON");
    assert_eq!(
        evidence.get("status").and_then(Value::as_str),
        Some("failed")
    );
    assert_eq!(
        evidence.get("accepted_count").and_then(Value::as_u64),
        Some(0)
    );
    assert!(
        !ctx.printed[0].contains("transport unavailable"),
        "canary evidence must hash response bodies instead of archiving them"
    );
}

#[test]
fn moderation_registry_list_with_prints_payload() {
    let args = ModerationRegistryListArgs { limit: Some(5) };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, filter| {
        assert_eq!(filter.limit, Some(5));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "repro_manifests": [
                    { "manifest_id_hex": "aa", "model_count": 1 }
                ],
                "adversarial_corpora": []
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"repro_manifests\"");
}

#[test]
fn moderation_registry_submit_repro_reads_json_manifest() {
    let manifest = signed_moderation_repro_manifest_fixture();
    let expected_bytes = to_bytes(&manifest).expect("encode canonical repro manifest");
    let mut file = NamedTempFile::new().expect("repro manifest file");
    file.write_all(
        norito::json::to_json_pretty(&manifest)
            .expect("render repro json")
            .as_bytes(),
    )
    .expect("write repro json");
    let args = ModerationRegistrySubmitReproArgs {
        manifest: file.path().to_path_buf(),
        format: "json".to_string(),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, manifest_bytes| {
        assert_eq!(manifest_bytes, expected_bytes.as_slice());
        json_response(
            StatusCode::ACCEPTED,
            &norito::json!({ "status": "admitted" }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"admitted\"");
}

#[test]
fn moderation_registry_submit_corpus_reads_norito_manifest() {
    let manifest = adversarial_corpus_manifest_fixture();
    let expected_bytes = to_bytes(&manifest).expect("encode canonical corpus manifest");
    let mut file = NamedTempFile::new().expect("corpus manifest file");
    file.write_all(&expected_bytes)
        .expect("write corpus norito");
    let args = ModerationRegistrySubmitCorpusArgs {
        manifest: file.path().to_path_buf(),
        format: "norito".to_string(),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, manifest_bytes| {
        assert_eq!(manifest_bytes, expected_bytes.as_slice());
        json_response(
            StatusCode::ACCEPTED,
            &norito::json!({ "status": "admitted" }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"admitted\"");
}

#[test]
fn moderation_registry_submit_repro_rejects_invalid_format() {
    let file = NamedTempFile::new().expect("manifest file");
    let args = ModerationRegistrySubmitReproArgs {
        manifest: file.path().to_path_buf(),
        format: "yaml".to_string(),
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with(&mut ctx, |_client, _| unreachable!("submit must not run"))
        .expect_err("invalid format must be rejected");
    assert!(err.to_string().contains("--format"));
    assert!(ctx.printed.is_empty());
}

#[test]
fn moderation_screening_list_with_prints_payload() {
    let args = ModerationScreeningListArgs { limit: Some(6) };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, filter| {
        assert_eq!(filter.limit, Some(6));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "screening_records": [
                    { "record_id_hex": "aa", "verdict": "quarantine" }
                ]
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"screening_records\"");
}

#[test]
fn moderation_screening_submit_reads_authenticated_authority_json() {
    let idempotency_key = [0xA1_u8; 32];
    let expected_idempotency_key = encode(idempotency_key);
    let uppercase_idempotency_key = format!("0x{}", encode(idempotency_key).to_ascii_uppercase());
    let authority_b64 = STANDARD.encode(b"canonical committee aggregate");
    let member_one_b64 = STANDARD.encode(b"canonical signed member one");
    let member_two_b64 = STANDARD.encode(b"canonical signed member two");
    let mut file = NamedTempFile::new().expect("screening result file");
    let mut screening_result = Map::new();
    screening_result.insert(
        "idempotency_key_hex".to_owned(),
        Value::String(uppercase_idempotency_key),
    );
    screening_result.insert(
        "evidence_kind".to_owned(),
        Value::String("committee_aggregate".to_owned()),
    );
    screening_result.insert(
        "authority_b64".to_owned(),
        Value::String(authority_b64.clone()),
    );
    screening_result.insert(
        "committee_member_results_b64".to_owned(),
        Value::Array(vec![
            Value::String(member_one_b64.clone()),
            Value::String(member_two_b64.clone()),
        ]),
    );
    file.write_all(
        &norito::json::to_vec(&Value::Object(screening_result)).expect("serialize screening JSON"),
    )
    .expect("write screening JSON");
    let args = ModerationScreeningSubmitArgs {
        input: file.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, request| {
        assert_eq!(request.idempotency_key_hex, expected_idempotency_key);
        assert_eq!(request.evidence_kind, "committee_aggregate");
        assert_eq!(request.authority_b64, authority_b64);
        assert_eq!(
            request.committee_member_results_b64,
            [member_one_b64.clone(), member_two_b64.clone()]
        );
        json_response(
            StatusCode::ACCEPTED,
            &norito::json!({ "status": "accepted" }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"accepted\"");
}

#[test]
fn moderation_screening_submit_rejects_missing_field() {
    let mut file = NamedTempFile::new().expect("screening result file");
    file.write_all(
        &norito::json::to_vec(&norito::json!({
            "idempotency_key_hex": (encode([0x11_u8; 32])),
            "evidence_kind": "signed_result",
            "committee_member_results_b64": [],
        }))
        .expect("serialize screening JSON"),
    )
    .expect("write screening JSON");
    let args = ModerationScreeningSubmitArgs {
        input: file.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with(&mut ctx, |_client, _| unreachable!("submit must not run"))
        .expect_err("missing authority must be rejected");
    assert!(err.to_string().contains("authority_b64"));
    assert!(ctx.printed.is_empty());
}

#[test]
fn moderation_quarantine_list_with_prints_payload() {
    let args = ModerationQuarantineListArgs { limit: Some(4) };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, filter| {
        assert_eq!(filter.limit, Some(4));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "quarantine_records": [
                    { "quarantine_id_hex": "aa", "state": "pending_review" }
                ]
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"quarantine_records\"");
}

#[test]
fn moderation_quarantine_object_store_reads_payload_file() {
    let quarantine_id = [0xA7_u8; 16];
    let mut file = NamedTempFile::new().expect("temp payload");
    file.write_all(b"quarantine payload bytes")
        .expect("write payload");
    let args = ModerationQuarantineObjectStoreArgs {
        quarantine_id: format!("0x{}", encode(quarantine_id).to_ascii_uppercase()),
        payload_file: file.path().to_path_buf(),
        captured_at: Some("@1800000310".to_string()),
        content_type: Some(" application/octet-stream ".to_string()),
        notes: Some(" sealed via cli ".to_string()),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, id, request| {
        assert_eq!(id, encode(quarantine_id));
        assert_eq!(request.payload, b"quarantine payload bytes");
        assert_eq!(request.captured_at_unix, Some(1_800_000_310));
        assert_eq!(request.content_type, Some("application/octet-stream"));
        assert_eq!(request.notes, Some("sealed via cli"));
        json_response(StatusCode::ACCEPTED, &norito::json!({ "status": "stored" }))
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"stored\"");
}

#[test]
fn moderation_quarantine_object_read_prints_payload_json() {
    let quarantine_id = [0xB8_u8; 16];
    let args = ModerationQuarantineObjectReadArgs {
        quarantine_id: encode(quarantine_id),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, id| {
        assert_eq!(id, encode(quarantine_id));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "status": "read",
                "payload_b64": "cGF5bG9hZA=="
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"payload_b64\"");
}

#[test]
fn moderation_quarantine_object_store_rejects_empty_payload_file() {
    let file = NamedTempFile::new().expect("empty payload");
    let args = ModerationQuarantineObjectStoreArgs {
        quarantine_id: encode([0xC9_u8; 16]),
        payload_file: file.path().to_path_buf(),
        captured_at: Some("@1800000310".to_string()),
        content_type: None,
        notes: None,
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with(&mut ctx, |_client, _, _| {
            unreachable!("submit must not run")
        })
        .expect_err("empty payload must be rejected");
    assert!(err.to_string().contains("--payload-file"));
    assert!(ctx.printed.is_empty());
}

#[test]
fn moderation_quarantine_review_builds_request() {
    let quarantine_id = [0xAB_u8; 16];
    let args = ModerationQuarantineReviewArgs {
        quarantine_id: format!("0x{}", encode(quarantine_id).to_ascii_uppercase()),
        reviewed_by: Some(" operator@moderation ".to_string()),
        reviewed_at: Some("@1800000210".to_string()),
        notes: Some(" reviewed locally ".to_string()),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, id, request| {
        assert_eq!(id, encode(quarantine_id));
        assert_eq!(request.reviewed_by, "operator@moderation");
        assert_eq!(request.reviewed_at_unix, Some(1_800_000_210));
        assert_eq!(request.notes, Some("reviewed locally"));
        json_response(
            StatusCode::ACCEPTED,
            &norito::json!({ "state": "reviewed" }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"reviewed\"");
}

#[test]
fn moderation_quarantine_release_defaults_authority_to_cli_account() {
    let quarantine_id = [0xCD_u8; 16];
    let args = ModerationQuarantineReleaseArgs {
        quarantine_id: encode(quarantine_id),
        release_authority: None,
        released_at: Some("@1800000220".to_string()),
        notes: None,
    };
    let mut ctx = TestContext::new();
    let expected_authority = ctx.config().account.to_string();

    args.run_with(&mut ctx, |_client, id, request| {
        assert_eq!(id, encode(quarantine_id));
        assert_eq!(request.release_authority, expected_authority);
        assert_eq!(request.released_at_unix, Some(1_800_000_220));
        assert_eq!(request.notes, None);
        json_response(
            StatusCode::ACCEPTED,
            &norito::json!({ "state": "released" }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"released\"");
}

#[test]
fn moderation_quarantine_appeal_handoff_reads_json_payload() {
    let quarantine_id = [0xA4_u8; 16];
    let input = write_json_file(&norito::json!({
        "class": "content",
        "backlog": 2_u64,
        "evidence_size_mb": 8_u64,
        "payer_account": "payer",
        "destination_account": "treasury",
        "asset_definition_id": "xor#wonderland"
    }));
    let args = ModerationQuarantineAppealHandoffArgs {
        quarantine_id: format!("0x{}", encode(quarantine_id).to_ascii_uppercase()),
        input: input.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, id, payload| {
        assert_eq!(id, encode(quarantine_id));
        let value: Value = norito::json::from_slice(payload)?;
        assert_eq!(value.get("class").and_then(Value::as_str), Some("content"));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "schema": "sorafs.moderation.quarantine.appeal_handoff.v1",
                "status": "ready_for_deposit"
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("ready_for_deposit");
}

#[test]
fn moderation_quarantine_appeal_handoff_rejects_empty_payload() {
    let input = NamedTempFile::new().expect("empty appeal handoff payload");
    let args = ModerationQuarantineAppealHandoffArgs {
        quarantine_id: encode([0xA5_u8; 16]),
        input: input.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with(&mut ctx, |_client, _, _| {
            unreachable!("submit must not run")
        })
        .expect_err("empty appeal handoff payload must be rejected");
    assert!(
        err.to_string()
            .contains("moderation quarantine appeal handoff payload")
    );
    assert!(ctx.printed.is_empty());
}

#[test]
fn moderation_quarantine_operator_panel_reads_workflow_view() {
    let quarantine_id = [0xA8_u8; 16];
    let args = ModerationQuarantineOperatorPanelArgs {
        quarantine_id: format!("0x{}", encode(quarantine_id).to_ascii_uppercase()),
        limit: Some(4),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, id, filter| {
        assert_eq!(id, encode(quarantine_id));
        assert_eq!(filter.limit, Some(4));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "schema": "sorafs.moderation.quarantine.operator_panel.v1",
                "status": "ready"
            }),
        )
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("operator_panel");
}

#[test]
fn moderation_quarantine_operator_panel_rejects_bad_quarantine_id() {
    let args = ModerationQuarantineOperatorPanelArgs {
        quarantine_id: "abcd".to_owned(),
        limit: None,
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with(&mut ctx, |_client, _, _| unreachable!("get must not run"))
        .expect_err("bad quarantine id must be rejected");
    assert!(err.to_string().contains("--quarantine-id"));
    assert!(ctx.printed.is_empty());
}

#[test]
fn moderation_quarantine_bridge_plan_derives_workflow_actions() {
    let quarantine_id = [0xA9_u8; 16];
    let args = ModerationQuarantineBridgePlanArgs {
        quarantine_id: format!("0x{}", encode(quarantine_id).to_ascii_uppercase()),
        limit: Some(5),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, id, filter| {
        assert_eq!(id, encode(quarantine_id));
        assert_eq!(filter.limit, Some(5));
        json_response(
            StatusCode::OK,
            &norito::json!({
                "schema": "sorafs.moderation.quarantine.operator_panel.v1",
                "status": "ready",
                "record": {
                    "quarantine_id_hex": (encode(quarantine_id)),
                    "state": "reviewed"
                },
                "object_status": "stored",
                "case_count": 1_u64,
                "returned_case_count": 1_u64,
                "cases": [(fixture_finalized_moderation_case(&[], &[], &[]))],
                "operator_routes": {
                    "object": "/v1/sorafs/moderation/quarantine/object"
                },
                "next_actions": [
                    {
                        "action": "read_object",
                        "route": "/v1/sorafs/moderation/quarantine/object",
                        "required": false
                    },
                    {
                        "action": "submit_native_case_actions",
                        "route": "/v1/sorafs/moderation/ballots",
                        "required": true
                    }
                ]
            }),
        )
    })
    .expect("bridge plan should render");

    assert_eq!(ctx.printed.len(), 1);
    let value: Value = norito::json::from_str(&ctx.printed[0]).expect("bridge plan json");
    assert_eq!(
        value.get("schema").and_then(Value::as_str),
        Some("sorafs.moderation.quarantine.bridge_plan.v1")
    );
    assert_eq!(
        value.get("payload_bytes_included").and_then(Value::as_bool),
        Some(false)
    );
    let actions = value
        .get("actions")
        .and_then(Value::as_array)
        .expect("actions");
    assert_eq!(actions.len(), 2);
    assert_eq!(
        actions[1].get("automation_status").and_then(Value::as_str),
        Some("waiting_for_native_commit_reveal_finalization")
    );
    let cli = actions[1]
        .get("cli")
        .and_then(Value::as_array)
        .expect("cli");
    assert!(
        cli.iter()
            .any(|part| part.as_str() == Some("quarantine-case"))
    );
    assert!(!ctx.printed[0].contains("payload_b64"));
}

#[test]
fn moderation_quarantine_bridge_plan_rejects_payload_bytes() {
    let quarantine_id = [0xAA_u8; 16];
    let args = ModerationQuarantineBridgePlanArgs {
        quarantine_id: encode(quarantine_id),
        limit: None,
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with(&mut ctx, |_client, _id, _filter| {
            json_response(
                StatusCode::OK,
                &norito::json!({
                    "schema": "sorafs.moderation.quarantine.operator_panel.v1",
                    "record": {
                        "state": "reviewed"
                    },
                    "object_status": "stored",
                    "payload_b64": "c2hvdWxkLW5vdC1iZS1oZXJl",
                    "next_actions": []
                }),
            )
        })
        .expect_err("payload bytes must be rejected");
    assert!(err.to_string().contains("payload bytes"));
    assert!(ctx.printed.is_empty());
}

#[test]
fn moderation_quarantine_bridge_plan_rejects_bad_quarantine_id() {
    let args = ModerationQuarantineBridgePlanArgs {
        quarantine_id: "abcd".to_owned(),
        limit: None,
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with(&mut ctx, |_client, _, _| unreachable!("get must not run"))
        .expect_err("bad quarantine id must be rejected");
    assert!(err.to_string().contains("--quarantine-id"));
    assert!(ctx.printed.is_empty());
}

fn moderation_operator_canary_fixture_json(
    value: Value,
) -> Result<ModerationOperatorCanaryHttpResponse> {
    Ok(ModerationOperatorCanaryHttpResponse {
        status: StatusCode::OK,
        content_type: Some("application/json".to_string()),
        body: norito::json::to_vec(&value)?,
    })
}

fn moderation_operator_canary_fixture_response(
    url: &str,
    quarantine_id_hex: &str,
    include_payload_b64: bool,
    bridge_schema: &str,
) -> Result<ModerationOperatorCanaryHttpResponse> {
    let parsed = Url::parse(url).expect("canary URL should parse");
    let path = parsed.path();
    if path.contains("/quarantine/") {
        assert!(
            path.contains(&format!("/quarantine/{quarantine_id_hex}/")),
            "unexpected canary quarantine route: {path}"
        );
    }
    if path.ends_with("/healthz") || path.ends_with("/v1/sorafs/moderation/operator-panel/status") {
        return moderation_operator_canary_fixture_json(norito::json!({
            "schema": "sorafs.moderation.quarantine.operator_service.status.v1",
            "status": "ready"
        }));
    }
    if path.ends_with("/v1/sorafs/moderation/operator-panel/ui") {
        return Ok(ModerationOperatorCanaryHttpResponse {
            status: StatusCode::OK,
            content_type: Some("text/html; charset=utf-8".to_string()),
            body: b"<main><h1>SoraFS Moderation Operator</h1></main>".to_vec(),
        });
    }
    if path.ends_with("/operator-panel") {
        let value = if include_payload_b64 {
            norito::json!({
                "schema": "sorafs.moderation.quarantine.operator_panel.v1",
                "status": "ready",
                "payload_b64": "c2hvdWxkLW5vdC1iZS1oZXJl",
                "payload_bytes_included": false,
                "record": {
                    "quarantine_id_hex": (quarantine_id_hex),
                    "state": "reviewed"
                },
                "object_status": "stored",
                "next_actions": []
            })
        } else {
            norito::json!({
                "schema": "sorafs.moderation.quarantine.operator_panel.v1",
                "status": "ready",
                "payload_bytes_included": false,
                "record": {
                    "quarantine_id_hex": (quarantine_id_hex),
                    "state": "reviewed"
                },
                "object_status": "stored",
                "next_actions": []
            })
        };
        return moderation_operator_canary_fixture_json(value);
    }
    if path.ends_with("/bridge-plan") {
        return moderation_operator_canary_fixture_json(norito::json!({
            "schema": (bridge_schema),
            "payload_bytes_included": false,
            "private_payloads_included": false,
            "actions": []
        }));
    }
    if path.ends_with("/juror-plan") {
        return moderation_operator_canary_fixture_json(norito::json!({
            "schema": "sorafs.moderation.quarantine.juror_plan.v1",
            "payload_bytes_included": false,
            "private_payloads_included": false,
            "ballots": []
        }));
    }
    if path.ends_with("/juror-notifications") {
        return moderation_operator_canary_fixture_json(norito::json!({
            "schema": "sorafs.moderation.quarantine.juror_notifications.v1",
            "payload_bytes_included": false,
            "private_payloads_included": false,
            "notifications": []
        }));
    }
    if path.ends_with("/commit-reveal-status") {
        return moderation_operator_canary_fixture_json(norito::json!({
            "schema": "sorafs.moderation.quarantine.commit_reveal_status.v1",
            "payload_bytes_included": false,
            "private_payloads_included": false,
            "ballots": []
        }));
    }
    panic!("unexpected canary route: {url}");
}

#[test]
fn moderation_quarantine_operator_canary_builds_payload_free_evidence() {
    let quarantine_id = [0xBA_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let out_dir = TempDir::new().expect("canary evidence dir");
    let out = out_dir.path().join("nested/evidence.json");
    let args = ModerationQuarantineOperatorCanaryArgs {
        operator_url: " https://operator.test/root ".to_string(),
        quarantine_id: format!("0x{}", quarantine_id_hex.to_ascii_uppercase()),
        limit: Some(4),
        timeout_secs: 1,
        out: Some(out.clone()),
    };
    let mut ctx = TestContext::new();
    let mut requested = Vec::new();

    args.run_with_fetch(&mut ctx, |url| {
        requested.push(url.to_string());
        moderation_operator_canary_fixture_response(
            url,
            &quarantine_id_hex,
            false,
            "sorafs.moderation.quarantine.bridge_plan.v1",
        )
    })
    .expect("operator canary should render evidence");

    assert_eq!(requested.len(), 8);
    assert_eq!(ctx.printed.len(), 1);
    assert!(!ctx.printed[0].contains("payload_b64"));
    let value: Value = norito::json::from_str(&ctx.printed[0]).expect("canary evidence JSON");
    assert_eq!(
        value.get("schema").and_then(Value::as_str),
        Some("sorafs.moderation.quarantine.operator_canary.v1")
    );
    assert_eq!(value.get("status").and_then(Value::as_str), Some("passed"));
    assert_eq!(value.get("limit").and_then(Value::as_u64), Some(4));
    assert_eq!(value.get("route_count").and_then(Value::as_u64), Some(8));
    assert_eq!(
        value.get("payload_bytes_included").and_then(Value::as_bool),
        Some(false)
    );
    let routes = value
        .get("routes")
        .and_then(Value::as_array)
        .expect("canary routes");
    assert_eq!(routes.len(), 8);
    assert!(
        routes
            .iter()
            .any(|route| route.get("name").and_then(Value::as_str) == Some("commit_reveal_status"))
    );
    let operator_panel = routes
        .iter()
        .find(|route| route.get("name").and_then(Value::as_str) == Some("operator_panel"))
        .expect("operator-panel route evidence");
    let operator_panel_url = operator_panel
        .get("url")
        .and_then(Value::as_str)
        .expect("operator-panel URL");
    assert!(operator_panel_url.contains("/root/v1/sorafs/moderation/quarantine/"));
    assert!(operator_panel_url.contains("limit=4"));
    assert!(routes.iter().all(|route| {
        route.get("payload_bytes_included").and_then(Value::as_bool) == Some(false)
    }));

    let written: Value = norito::json::from_slice(&fs::read(out).expect("written canary evidence"))
        .expect("written evidence JSON");
    assert_eq!(
        written.get("schema").and_then(Value::as_str),
        Some("sorafs.moderation.quarantine.operator_canary.v1")
    );
}

#[test]
fn moderation_quarantine_operator_canary_rejects_payload_bytes() {
    let quarantine_id = [0xBB_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let args = ModerationQuarantineOperatorCanaryArgs {
        operator_url: "https://operator.test/root".to_string(),
        quarantine_id: quarantine_id_hex.clone(),
        limit: Some(4),
        timeout_secs: 1,
        out: None,
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with_fetch(&mut ctx, |url| {
            moderation_operator_canary_fixture_response(
                url,
                &quarantine_id_hex,
                true,
                "sorafs.moderation.quarantine.bridge_plan.v1",
            )
        })
        .expect_err("operator canary must reject payload bytes");

    assert!(err.to_string().contains("payload bytes"));
    assert!(ctx.printed.is_empty());
}

#[test]
fn moderation_quarantine_operator_canary_rejects_schema_drift() {
    let quarantine_id = [0xBC_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let args = ModerationQuarantineOperatorCanaryArgs {
        operator_url: "https://operator.test/root".to_string(),
        quarantine_id: quarantine_id_hex.clone(),
        limit: None,
        timeout_secs: 1,
        out: None,
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with_fetch(&mut ctx, |url| {
            moderation_operator_canary_fixture_response(
                url,
                &quarantine_id_hex,
                false,
                "sorafs.moderation.quarantine.unexpected_bridge_plan.v1",
            )
        })
        .expect_err("operator canary must reject schema drift");

    assert!(err.to_string().contains("schema"));
    assert!(ctx.printed.is_empty());
}

struct FixtureModerationOperatorPanelSource {
    expected_quarantine_id_hex: String,
    expected_limit: Option<u32>,
    status: StatusCode,
    body: Vec<u8>,
}

impl ModerationOperatorWorkflowSource for FixtureModerationOperatorPanelSource {
    fn get_operator_panel(
        &self,
        quarantine_id_hex: &str,
        filter: SorafsModerationQuarantineFilter,
    ) -> Result<Response<Vec<u8>>> {
        assert_eq!(quarantine_id_hex, self.expected_quarantine_id_hex);
        assert_eq!(filter.limit, self.expected_limit);
        Ok(Response::builder()
            .status(self.status)
            .header("Content-Type", "application/json")
            .body(self.body.clone())
            .unwrap())
    }
}

fn fixture_moderation_operator_service(
    quarantine_id: [u8; 16],
    expected_limit: Option<u32>,
    body: Value,
) -> ModerationOperatorService {
    let args = ModerationQuarantineOperatorServeArgs {
        listen: "127.0.0.1:0".to_string(),
        limit: expected_limit,
        max_body_bytes: 1024,
    };
    args.service(
        Arc::new(FixtureModerationOperatorPanelSource {
            expected_quarantine_id_hex: encode(quarantine_id),
            expected_limit,
            status: StatusCode::OK,
            body: norito::json::to_vec(&body).expect("fixture operator-panel JSON"),
        }),
        "http://torii.test/".to_string(),
        "operator@moderation".to_string(),
    )
    .expect("operator service")
}

fn fixture_finalized_moderation_case(
    jurors: &[&str],
    committed_jurors: &[&str],
    revealed_jurors: &[&str],
) -> Value {
    let jurors = jurors.iter().copied().map(Value::from).collect::<Vec<_>>();
    let commits = committed_jurors
        .iter()
        .map(|juror| norito::json!({ "juror": (*juror) }))
        .collect::<Vec<_>>();
    let reveals = revealed_jurors
        .iter()
        .map(|juror| norito::json!({ "juror": (*juror) }))
        .collect::<Vec<_>>();
    norito::json!({
        "case": {
            "spec": {
                "context": {
                    "case_id": "quarantine-case",
                    "evidence_uri": "sorafs://moderation/quarantine"
                },
                "round_id": "round-7",
                "jurors": (jurors),
                "quorum": 2_u64,
                "commit_deadline_unix_ms": 1_800_000_200_000_u64,
                "challenge_deadline_unix_ms": 1_800_000_300_000_u64,
                "reveal_deadline_unix_ms": 1_800_000_400_000_u64
            },
            "opened_at_unix_ms": 1_800_000_100_000_u64
        },
        "commits": (commits),
        "reveals": (reveals),
        "challenges": [],
        "outcome": null,
        "no_shows": []
    })
}

fn fixture_payload_bearing_finalized_moderation_case() -> Value {
    let mut case = fixture_finalized_moderation_case(&["juror-a@moderation"], &[], &[]);
    case.as_object_mut()
        .expect("finalized case fixture object")
        .insert(
            "payload_b64".to_owned(),
            Value::from("c2hvdWxkLW5vdC1sZWFr"),
        );
    case
}

struct FixtureModerationOperatorMutationSource {
    expected_quarantine_id_hex: String,
    expected_kind: &'static str,
    status: StatusCode,
    body: Vec<u8>,
}

impl FixtureModerationOperatorMutationSource {
    fn response(&self) -> Result<Response<Vec<u8>>> {
        Ok(Response::builder()
            .status(self.status)
            .header("Content-Type", "application/json")
            .body(self.body.clone())
            .unwrap())
    }
}

impl ModerationOperatorWorkflowSource for FixtureModerationOperatorMutationSource {
    fn get_operator_panel(
        &self,
        _quarantine_id_hex: &str,
        _filter: SorafsModerationQuarantineFilter,
    ) -> Result<Response<Vec<u8>>> {
        unreachable!("mutation fixture does not serve operator-panel reads")
    }

    fn post_review(
        &self,
        quarantine_id_hex: &str,
        request: &SorafsModerationQuarantineReviewRequest<'_>,
    ) -> Result<Response<Vec<u8>>> {
        assert_eq!(self.expected_kind, "review");
        assert_eq!(quarantine_id_hex, self.expected_quarantine_id_hex);
        assert_eq!(request.reviewed_by, "operator@moderation");
        assert_eq!(request.reviewed_at_unix, Some(1_800_000_310));
        assert_eq!(request.notes, Some("reviewed through service"));
        self.response()
    }

    fn post_release(
        &self,
        quarantine_id_hex: &str,
        request: &SorafsModerationQuarantineReleaseRequest<'_>,
    ) -> Result<Response<Vec<u8>>> {
        assert_eq!(self.expected_kind, "release");
        assert_eq!(quarantine_id_hex, self.expected_quarantine_id_hex);
        assert_eq!(request.release_authority, "release@moderation");
        assert_eq!(request.released_at_unix, Some(1_800_000_320));
        assert_eq!(request.notes, Some("released through service"));
        self.response()
    }

    fn post_appeal_handoff(
        &self,
        quarantine_id_hex: &str,
        payload: &[u8],
    ) -> Result<Response<Vec<u8>>> {
        assert_eq!(self.expected_kind, "appeal-handoff");
        assert_eq!(quarantine_id_hex, self.expected_quarantine_id_hex);
        let value: Value = norito::json::from_slice(payload).expect("handoff payload JSON");
        assert_eq!(value.get("class").and_then(Value::as_str), Some("content"));
        assert!(!String::from_utf8_lossy(payload).contains("payload_b64"));
        self.response()
    }
}

fn fixture_moderation_operator_mutation_service(
    quarantine_id: [u8; 16],
    expected_kind: &'static str,
    status: StatusCode,
    body: Value,
) -> ModerationOperatorService {
    let args = ModerationQuarantineOperatorServeArgs {
        listen: "127.0.0.1:0".to_string(),
        limit: None,
        max_body_bytes: 2048,
    };
    args.service(
        Arc::new(FixtureModerationOperatorMutationSource {
            expected_quarantine_id_hex: encode(quarantine_id),
            expected_kind,
            status,
            body: norito::json::to_vec(&body).expect("fixture mutation response JSON"),
        }),
        "http://torii.test/".to_string(),
        "operator@moderation".to_string(),
    )
    .expect("operator mutation service")
}

fn handle_moderation_operator_raw_request(
    service: &ModerationOperatorService,
    raw: String,
) -> ModerationOperatorHttpResponse {
    handle_moderation_operator_raw_request_with_csrf(service, raw, true)
}

fn handle_moderation_operator_raw_request_without_csrf(
    service: &ModerationOperatorService,
    raw: String,
) -> ModerationOperatorHttpResponse {
    handle_moderation_operator_raw_request_with_csrf(service, raw, false)
}

fn handle_moderation_operator_raw_request_with_csrf(
    service: &ModerationOperatorService,
    mut raw: String,
    include_csrf: bool,
) -> ModerationOperatorHttpResponse {
    if include_csrf && raw.starts_with("POST ") {
        raw = raw.replacen(
            "\r\n\r\n",
            &format!(
                "\r\n{MODERATION_OPERATOR_CSRF_HEADER}: {}\r\n\r\n",
                service.csrf_token
            ),
            1,
        );
    }
    let raw = raw.into_bytes();
    let request = moderation_operator_parse_http_request(&raw, 1024).expect("HTTP request");
    service.handle_request(&request)
}
