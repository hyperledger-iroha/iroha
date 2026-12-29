#[test]
fn fhe_job_run_proof_preflight_rejects_full_bootstrap_multi_count_before_missing_proofs() {
    let artifacts = valid_full_bootstrap_circuit_artifacts();
    let evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&artifacts);
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let mut policy = fixture_fhe_execution_policy_for_evaluation_material(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
    );
    policy.max_bootstrap_count = 2;
    let mut job = fixture_full_bootstrap_job_spec();
    job.bootstrap_count = 2;
    let payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job,
        policy,
        param_set: fixture_fhe_param_set(),
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: None,
        full_bootstrap_circuit_artifacts: None,
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(b"governance-with-full-bootstrap-multi-count"),
    };
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed full-bootstrap multi-count payload still has a valid signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("full-bootstrap multi-count must fail before missing-proof checks");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message.contains("invalid FHE job spec")
            && err.message.contains("bootstrap_count exactly 1"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_full_bootstrap_policy_with_zero_refresh_statement() {
    let artifacts = valid_full_bootstrap_circuit_artifacts();
    let evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&artifacts);
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let mut policy = fixture_fhe_execution_policy_for_evaluation_material(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
    );
    policy.full_bootstrap_material_proof_statement_digest = None;
    policy.bootstrap_key_zero_refresh_proof_statement_digest = Some(Hash::new(
        b"stale-zero-refresh-statement-for-full-bootstrap",
    ));
    let payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy,
        param_set: fixture_fhe_param_set(),
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: None,
        full_bootstrap_circuit_artifacts: None,
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(b"governance-with-full-bootstrap-zero-refresh-statement"),
    };
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed full-bootstrap zero-refresh policy still has a valid signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("full-bootstrap keys must not accept zero-refresh statement policies");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message.contains("invalid FHE execution policy")
            && err
                .message
                .contains("must bind full-bootstrap material proof statement digest"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_full_bootstrap_statement_without_full_key_material() {
    let mut policy = fixture_fhe_execution_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest =
        Some(Hash::new(b"full-bootstrap-statement-with-refresh-only-key"));
    let payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy,
        param_set: fixture_fhe_param_set(),
        evaluation_keys: fixture_bfv_evaluation_key_bundle(),
        evaluation_key_refresh_transcript: fixture_bfv_evaluation_key_refresh_transcript(),
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: None,
        full_bootstrap_circuit_artifacts: None,
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(b"governance-with-full-bootstrap-statement-refresh-only-key"),
    };
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed refresh-only full-bootstrap policy still has a valid signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("full-bootstrap statement requires full-bootstrap key material");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message.contains("invalid FHE execution policy")
            && err.message.contains("requires full-bootstrap key material"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_missing_required_bootstrap_key_proof() {
    let payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy: fixture_fhe_execution_policy(),
        param_set: fixture_fhe_param_set(),
        evaluation_keys: fixture_bfv_evaluation_key_bundle(),
        evaluation_key_refresh_transcript: fixture_bfv_evaluation_key_refresh_transcript(),
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: None,
        full_bootstrap_circuit_artifacts: None,
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(b"governance-with-missing-bootstrap-key-proof"),
    };
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed missing-bootstrap-proof payload still has a valid provenance signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("policy-required bootstrap-key proof must fail when omitted");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message
            .contains("invalid bootstrap_key_zero_refresh_proof")
            && err.message.contains("requires bootstrap-key proof"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_bootstrap_key_proof_statement_mismatch() {
    let policy = fixture_fhe_execution_policy();
    let proof = sample_fhe_bootstrap_key_proof_with_statement(Hash::new(
        b"wrong-bootstrap-key-proof-statement",
    ));
    let payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy,
        param_set: fixture_fhe_param_set(),
        evaluation_keys: fixture_bfv_evaluation_key_bundle(),
        evaluation_key_refresh_transcript: fixture_bfv_evaluation_key_refresh_transcript(),
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: Some(proof),
        full_bootstrap_material_proof: None,
        full_bootstrap_circuit_artifacts: None,
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(b"governance-with-bootstrap-key-proof-statement-drift"),
    };
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed bootstrap-proof-drift payload still has a valid provenance signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("bootstrap-key proof statement drift must fail local Torii preflight");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message.contains("bootstrap_key_zero_refresh_proof")
            && err.message.contains("statement hash mismatch"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_missing_required_full_bootstrap_material_proof() {
    let artifacts = valid_full_bootstrap_circuit_artifacts();
    let evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&artifacts);
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let policy = fixture_fhe_execution_policy_for_evaluation_material(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
    );
    let payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy,
        param_set: fixture_fhe_param_set(),
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: None,
        full_bootstrap_circuit_artifacts: None,
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(b"governance-with-missing-full-bootstrap-material-proof"),
    };
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed missing-material-proof payload still has a valid provenance signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("policy-required full-bootstrap material proof must fail when omitted");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message
            .contains("invalid full_bootstrap_material_proof")
            && err
                .message
                .contains("requires full-bootstrap material proof"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_full_bootstrap_material_proof_statement_mismatch() {
    let artifacts = valid_full_bootstrap_circuit_artifacts();
    let evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&artifacts);
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let policy = fixture_fhe_execution_policy_for_evaluation_material(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
    );
    let proof = sample_fhe_full_bootstrap_material_proof_with_statement(Hash::new(
        b"wrong-full-bootstrap-material-proof-statement",
    ));
    let payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy,
        param_set: fixture_fhe_param_set(),
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: Some(proof),
        full_bootstrap_circuit_artifacts: None,
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(
            b"governance-with-full-bootstrap-material-proof-statement-drift",
        ),
    };
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed material-proof-drift payload still has a valid provenance signature");

    let err = validate_fhe_job_run_proof_attachments(&payload).expect_err(
        "full-bootstrap material proof statement drift must fail local Torii preflight",
    );
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message.contains("full_bootstrap_material_proof")
            && err.message.contains("statement hash mismatch"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_material_proof_without_full_bootstrap_context() {
    let proof = sample_fhe_full_bootstrap_material_proof();
    let payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_fhe_job_spec(),
        policy: fixture_fhe_execution_policy(),
        param_set: fixture_fhe_param_set(),
        evaluation_keys: fixture_bfv_evaluation_key_bundle(),
        evaluation_key_refresh_transcript: fixture_bfv_evaluation_key_refresh_transcript(),
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: Some(proof),
        full_bootstrap_circuit_artifacts: None,
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(b"governance-with-out-of-scope-material-proof"),
    };
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed out-of-scope material-proof payload still has a valid signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("out-of-scope full-bootstrap material proof must fail preflight");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message
            .contains("invalid full_bootstrap_material_proof"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_execution_proofs_without_full_bootstrap_context() {
    let proof = sample_fhe_full_bootstrap_execution_proof();
    let mut payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_fhe_job_spec(),
        policy: fixture_fhe_execution_policy(),
        param_set: fixture_fhe_param_set(),
        evaluation_keys: fixture_bfv_evaluation_key_bundle(),
        evaluation_key_refresh_transcript: fixture_bfv_evaluation_key_refresh_transcript(),
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: None,
        full_bootstrap_circuit_artifacts: None,
        full_bootstrap_execution_proofs: vec![proof],
        governance_tx_hash: Hash::new(b"governance-with-out-of-scope-execution-proof"),
    };
    attach_public_key_proof_for_policy(&mut payload);
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed out-of-scope execution-proof payload still has a valid signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("out-of-scope full-bootstrap execution proof must fail preflight");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message
            .contains("invalid full_bootstrap_execution_proofs"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_artifacts_without_full_bootstrap_context() {
    let artifacts = valid_full_bootstrap_circuit_artifacts();
    let mut payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_fhe_job_spec(),
        policy: fixture_fhe_execution_policy(),
        param_set: fixture_fhe_param_set(),
        evaluation_keys: fixture_bfv_evaluation_key_bundle(),
        evaluation_key_refresh_transcript: fixture_bfv_evaluation_key_refresh_transcript(),
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: None,
        full_bootstrap_circuit_artifacts: Some(artifacts),
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(b"governance-with-out-of-scope-artifacts"),
    };
    attach_public_key_proof_for_policy(&mut payload);
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed out-of-scope artifact payload still has a valid signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("out-of-scope full-bootstrap artifacts must fail preflight");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message
            .contains("invalid full_bootstrap_circuit_artifacts")
            && err
                .message
                .contains("only accepted for full-bootstrap operations"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_execution_proofs_without_artifacts() {
    let proof = sample_fhe_full_bootstrap_execution_proof();
    let artifacts = valid_full_bootstrap_circuit_artifacts();
    let evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&artifacts);
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let policy = fixture_fhe_execution_policy_for_evaluation_material(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
    );
    let material_proof = sample_fhe_full_bootstrap_material_proof_for_policy_and_evaluation_keys(
        &policy,
        &evaluation_keys,
    );
    let mut payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy,
        param_set: fixture_fhe_param_set(),
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: Some(material_proof),
        full_bootstrap_circuit_artifacts: None,
        full_bootstrap_execution_proofs: vec![proof],
        governance_tx_hash: Hash::new(b"governance-with-execution-proof-without-artifacts"),
    };
    attach_public_key_proof_for_policy(&mut payload);
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed missing-artifact execution-proof payload still has a valid signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("full-bootstrap execution proofs without artifacts must fail preflight");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message
            .contains("requires full_bootstrap_circuit_artifacts"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_missing_artifacts_for_full_bootstrap_job() {
    let artifacts = valid_full_bootstrap_circuit_artifacts();
    let evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&artifacts);
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let policy = fixture_fhe_execution_policy_for_evaluation_material(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
    );
    let material_proof = sample_fhe_full_bootstrap_material_proof_for_policy_and_evaluation_keys(
        &policy,
        &evaluation_keys,
    );
    let mut payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy,
        param_set: fixture_fhe_param_set(),
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: Some(material_proof),
        full_bootstrap_circuit_artifacts: None,
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(b"governance-with-missing-full-bootstrap-artifacts"),
    };
    attach_public_key_proof_for_policy(&mut payload);
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed missing-artifacts payload still has a valid signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("full-bootstrap jobs must carry signed circuit artifacts");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message
            .contains("invalid full_bootstrap_circuit_artifacts")
            && err
                .message
                .contains("requires full-bootstrap circuit artifacts"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_empty_execution_proofs_for_full_bootstrap_job() {
    let artifacts = valid_full_bootstrap_circuit_artifacts();
    let evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&artifacts);
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let policy = fixture_release_audited_full_bootstrap_policy(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
        &artifacts,
    );
    let material_proof = sample_fhe_full_bootstrap_material_proof_for_policy_and_evaluation_keys(
        &policy,
        &evaluation_keys,
    );
    let mut payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy,
        param_set: fixture_fhe_param_set(),
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: Some(material_proof),
        full_bootstrap_circuit_artifacts: Some(artifacts),
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(b"governance-with-empty-full-bootstrap-execution-proofs"),
    };
    attach_public_key_proof_for_policy(&mut payload);
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed empty-execution-proof payload still has a valid signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("full-bootstrap jobs must carry execution proofs");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message
            .contains("invalid full_bootstrap_execution_proofs")
            && err
                .message
                .contains("requires at least one full-bootstrap execution proof"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_placeholder_release_audit_package_digest() {
    let artifacts = valid_full_bootstrap_circuit_artifacts();
    let evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&artifacts);
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let policy = fixture_release_audited_full_bootstrap_policy(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
        &artifacts,
    );
    let material_proof = sample_fhe_full_bootstrap_material_proof_for_policy_and_evaluation_keys(
        &policy,
        &evaluation_keys,
    );

    for (label, placeholder_digest) in [
        ("direct", Hash::new(b"not production ready")),
        (
            "delayed",
            Hash::new(b"governed material digest before placeholder: template"),
        ),
        ("mock", Hash::new(b"mock")),
        (
            "delayed-fixture",
            Hash::new(b"full-bootstrap material before placeholder: fixture"),
        ),
    ] {
        let mut payload = FheJobRunPayload {
            service_name: "health_portal".to_owned(),
            binding_name: "private_state".to_owned(),
            job: fixture_full_bootstrap_job_spec(),
            policy: policy.clone(),
            param_set: fixture_fhe_param_set(),
            evaluation_keys: evaluation_keys.clone(),
            evaluation_key_refresh_transcript: evaluation_key_refresh_transcript.clone(),
            public_key_proof: None,
            bootstrap_key_zero_refresh_proof: None,
            full_bootstrap_material_proof: Some(material_proof.clone()),
            full_bootstrap_circuit_artifacts: Some(artifacts.clone()),
            full_bootstrap_execution_proofs: vec![sample_fhe_full_bootstrap_execution_proof()],
            governance_tx_hash: Hash::new(
                format!("governance-with-{label}-placeholder-release-audit-digest").as_bytes(),
            ),
        };
        payload.policy.full_bootstrap_release_audit_package_digest = Some(placeholder_digest);
        attach_public_key_proof_for_policy(&mut payload);
        let key_pair = checked_test_keypair(0x90);
        let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
        verify_fhe_job_run_signature(&request)
            .expect("signed placeholder release-audit digest payload still has a valid signature");

        let err = validate_fhe_job_run_proof_attachments(&payload)
            .expect_err("placeholder release-audit package digest must fail preflight");
        assert_eq!(err.status(), StatusCode::BAD_REQUEST);
        assert!(
            err.message.contains("invalid FHE execution policy")
                && err.message.contains("placeholder full-bootstrap digest"),
            "unexpected error for {label} placeholder digest: {err:?}"
        );
    }
}

#[test]
fn fhe_job_run_proof_preflight_rejects_missing_release_audit_policy_fields() {
    let cases: [(&str, fn(&mut FheExecutionPolicyV1), &str); 4] = [
        (
            "package",
            |policy: &mut FheExecutionPolicyV1| {
                policy.full_bootstrap_release_audit_package = None;
            },
            "requires release audit package",
        ),
        (
            "package digest",
            |policy: &mut FheExecutionPolicyV1| {
                policy.full_bootstrap_release_audit_package_digest = None;
            },
            "requires release audit package digest",
        ),
        (
            "trusted reviewer id",
            |policy: &mut FheExecutionPolicyV1| {
                policy.full_bootstrap_release_audit_trusted_reviewer_id = None;
            },
            "requires trusted release audit reviewer id",
        ),
        (
            "trusted reviewer public key",
            |policy: &mut FheExecutionPolicyV1| {
                policy.full_bootstrap_release_audit_trusted_reviewer_public_key = None;
            },
            "requires trusted release audit reviewer public key",
        ),
    ];
    for (label, mutate_policy, expected_message) in cases {
        let mut payload = fixture_release_audited_full_bootstrap_payload(Hash::new(
            format!("governance-with-missing-release-audit-{label}").as_bytes(),
        ));
        mutate_policy(&mut payload.policy);
        let key_pair = checked_test_keypair(0x90);
        let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
        verify_fhe_job_run_signature(&request)
            .expect("signed missing release-audit policy payload still has a valid signature");

        let err = validate_fhe_job_run_proof_attachments(&payload)
            .expect_err("missing release-audit policy field must fail Torii preflight");
        assert_eq!(err.status(), StatusCode::BAD_REQUEST);
        assert!(
            err.message.contains("invalid FHE execution policy")
                && err.message.contains(expected_message),
            "unexpected error for missing {label}: {err:?}"
        );
        assert!(
            !err.message
                .contains("release audit package failed validation"),
            "missing {label} should fail before package validation: {err:?}"
        );
    }
}

#[test]
fn fhe_job_run_proof_preflight_rejects_placeholder_release_audit_trusted_reviewer_id() {
    let mut payload = fixture_release_audited_full_bootstrap_payload(Hash::new(
        b"governance-with-placeholder-release-audit-reviewer-id",
    ));
    payload
        .policy
        .full_bootstrap_release_audit_trusted_reviewer_id =
        Some("not-production-ready-reviewer".to_owned());
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed placeholder reviewer-id payload still has a valid signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("placeholder release-audit trusted reviewer id must fail preflight");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message.contains("invalid FHE execution policy")
            && err
                .message
                .contains("full_bootstrap_release_audit_trusted_reviewer_id")
            && err.message.contains("placeholder"),
        "unexpected error: {err:?}"
    );
    assert!(
        !err.message
            .contains("release audit package failed validation"),
        "reviewer id policy validation should fail before package matching: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_non_ed25519_release_audit_trusted_reviewer_key() {
    let mut payload = fixture_release_audited_full_bootstrap_payload(Hash::new(
        b"governance-with-non-ed25519-release-audit-reviewer-key",
    ));
    payload
        .policy
        .full_bootstrap_release_audit_trusted_reviewer_public_key =
        Some(checked_test_bls_keypair(0x92).public_key().clone());
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed non-Ed25519 reviewer-key payload still has a valid signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("non-Ed25519 release-audit trusted reviewer key must fail preflight");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message.contains("invalid FHE execution policy")
            && err
                .message
                .contains("full_bootstrap_release_audit_trusted_reviewer_public_key")
            && err.message.contains("Ed25519"),
        "unexpected error: {err:?}"
    );
    assert!(
        !err.message
            .contains("release audit package failed validation"),
        "reviewer key policy validation should fail before package matching: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_execution_proof_count_above_slot_count() {
    let artifacts = valid_full_bootstrap_circuit_artifacts();
    let evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&artifacts);
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let policy = fixture_fhe_execution_policy_for_evaluation_material(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
    );
    let material_proof = sample_fhe_full_bootstrap_material_proof_for_policy(&policy);
    let param_set = fixture_fhe_param_set();
    let oversized_count =
        usize::try_from(param_set.slot_count.get()).expect("fixture slot count fits usize") + 1;
    let mut payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy,
        param_set,
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: Some(material_proof),
        full_bootstrap_circuit_artifacts: Some(artifacts),
        full_bootstrap_execution_proofs: vec![
            sample_fhe_full_bootstrap_execution_proof();
            oversized_count
        ],
        governance_tx_hash: Hash::new(b"governance-with-too-many-execution-proofs"),
    };
    attach_public_key_proof_for_policy(&mut payload);
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed oversized execution-proof payload still has a valid signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("execution proof count above slot count must fail preflight");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message
            .contains("proof count exceeds parameter-set slot count"),
        "unexpected error: {err:?}"
    );
    assert!(
        !err.message
            .contains("invalid full_bootstrap_circuit_artifacts"),
        "oversized proof count should fail before artifact validation: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_artifacts_with_param_set_drift_before_decode() {
    let artifacts = valid_full_bootstrap_circuit_artifacts();
    let evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&artifacts);
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let policy = fixture_fhe_execution_policy_for_evaluation_material(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
    );
    let mut param_set = fixture_fhe_param_set();
    param_set.parameter_digest = Hash::new(b"drifted-signed-fhe-param-set");
    let payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy,
        param_set,
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: None,
        full_bootstrap_circuit_artifacts: Some(artifacts),
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(b"governance-with-drifted-fhe-param-set-artifacts"),
    };
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed parameter-drift payload still has a valid provenance signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("parameter drift must fail before artifact decoding");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message.contains("invalid FHE parameter set")
            && err
                .message
                .contains("does not match the registered BFV profile"),
        "unexpected error: {err:?}"
    );
    assert!(
        !err.message
            .contains("invalid full_bootstrap_circuit_artifacts"),
        "parameter drift should fail before artifact validation: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_malformed_full_bootstrap_artifacts_locally() {
    let artifacts = sample_full_bootstrap_circuit_artifacts();
    let valid_artifacts = valid_full_bootstrap_circuit_artifacts();
    let evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&valid_artifacts);
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let policy = fixture_fhe_execution_policy_for_evaluation_material(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
    );
    let material_proof = sample_fhe_full_bootstrap_material_proof_for_policy(&policy);
    let mut payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy,
        param_set: fixture_fhe_param_set(),
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: Some(material_proof),
        full_bootstrap_circuit_artifacts: Some(artifacts),
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(b"governance-with-malformed-full-bootstrap-artifacts"),
    };
    attach_public_key_proof_for_policy(&mut payload);
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed malformed-artifact payload still has a valid provenance signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("malformed artifacts must fail local Torii preflight");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message
            .contains("invalid full_bootstrap_circuit_artifacts"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_role_swapped_full_bootstrap_artifacts_locally() {
    let params = ram_lfe_bfv_parameters_v1();
    let mut artifacts = valid_full_bootstrap_circuit_artifacts();
    artifacts.sample_extraction_key =
        iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_circuit_artifact_payload_v1(
            &params,
            1,
            iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
            b"torii-role-swapped-full-bootstrap-sample-extraction",
        )
        .expect("encode role-swapped full-bootstrap sample extraction artifact");
    let evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&artifacts);
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let policy = fixture_fhe_execution_policy_for_evaluation_material(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
    );
    let material_proof = sample_fhe_full_bootstrap_material_proof_for_policy(&policy);
    let mut payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy,
        param_set: fixture_fhe_param_set(),
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: Some(material_proof),
        full_bootstrap_circuit_artifacts: Some(artifacts),
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(b"governance-with-role-swapped-full-bootstrap-artifacts"),
    };
    attach_public_key_proof_for_policy(&mut payload);
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed role-swapped-artifact payload still has a valid provenance signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("role-swapped artifacts must fail local Torii preflight");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message
            .contains("invalid full_bootstrap_circuit_artifacts")
            && err.message.contains("role"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_material_proof_verifier_commitment_drift_locally() {
    let artifacts = valid_full_bootstrap_circuit_artifacts();
    let evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&artifacts);
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let policy = fixture_fhe_execution_policy_for_evaluation_material(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
    );
    let material = evaluation_keys
        .bootstrap_key
        .as_ref()
        .and_then(|bootstrap_key| bootstrap_key.full_bootstrap_material.as_ref())
        .expect("fixture carries full-bootstrap material");
    assert_ne!(
        material.verifier_key_material_commitment,
        Hash::prehashed([0x62; Hash::LENGTH]),
        "drift regression requires a forged verifier-key material commitment"
    );
    let material_proof = sample_fhe_full_bootstrap_material_proof_for_policy(&policy);
    let mut payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy,
        param_set: fixture_fhe_param_set(),
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: Some(material_proof),
        full_bootstrap_circuit_artifacts: Some(artifacts),
        full_bootstrap_execution_proofs: vec![sample_fhe_full_bootstrap_execution_proof()],
        governance_tx_hash: Hash::new(b"governance-with-material-proof-verifier-commitment-drift"),
    };
    attach_public_key_proof_for_policy(&mut payload);
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed verifier-commitment drift payload still has a valid signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("forged material-proof verifier commitment must fail local preflight");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message
            .contains("invalid full_bootstrap_material_proof")
            && err.message.contains("verifier-key material commitment"),
        "unexpected error: {err:?}"
    );
}

fn stale_full_bootstrap_key_commitment_payload(
    role: iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactRoleV1,
    stale_material_commitment: &[u8],
    governance_label: &[u8],
) -> FheJobRunPayload {
    use iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactRoleV1;

    let params = ram_lfe_bfv_parameters_v1();
    let mut artifacts = valid_full_bootstrap_circuit_artifacts();
    let current_key = match &role {
        BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey => &artifacts.verifier_key,
        BfvFullBootstrapCircuitArtifactRoleV1::ProverKey => &artifacts.prover_key,
        other => panic!("unsupported stale proof-key fixture role: {other:?}"),
    };
    let (stale_key, proof_key_pair_commitment) =
        full_bootstrap_proof_key_artifact_with_stale_material_commitment(
            &params,
            role.clone(),
            current_key,
            stale_material_commitment,
        );
    match role {
        BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey => {
            artifacts.verifier_key = stale_key;
        }
        BfvFullBootstrapCircuitArtifactRoleV1::ProverKey => {
            artifacts.prover_key = stale_key;
        }
        _ => unreachable!("fixture role was checked above"),
    }

    let mut evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&artifacts);
    evaluation_keys
        .bootstrap_key
        .as_mut()
        .expect("fixture carries bootstrap key")
        .full_bootstrap_material
        .as_mut()
        .expect("full-bootstrap material")
        .proof_key_pair_commitment = proof_key_pair_commitment;
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let policy = fixture_fhe_execution_policy_for_evaluation_material(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
    );
    let material_proof = sample_fhe_full_bootstrap_material_proof_for_policy(&policy);
    let mut payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy,
        param_set: fixture_fhe_param_set(),
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: Some(material_proof),
        full_bootstrap_circuit_artifacts: Some(artifacts),
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(governance_label),
    };
    attach_public_key_proof_for_policy(&mut payload);
    payload
}

#[test]
fn fhe_job_run_proof_preflight_rejects_stale_full_bootstrap_verifier_key_commitment_locally() {
    let payload = stale_full_bootstrap_key_commitment_payload(
        iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
        b"stale-torii-full-bootstrap-verifier-key-material-commitment",
        b"governance-with-stale-full-bootstrap-verifier-key-commitment",
    );
    assert_fhe_job_run_preflight_rejected(
        payload,
        "stale verifier-key commitment must fail local Torii preflight",
        &[
            "invalid full_bootstrap_circuit_artifacts",
            "key material commitment",
        ],
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_stale_full_bootstrap_prover_key_commitment_locally() {
    let payload = stale_full_bootstrap_key_commitment_payload(
        iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactRoleV1::ProverKey,
        b"stale-torii-full-bootstrap-prover-key-material-commitment",
        b"governance-with-stale-full-bootstrap-prover-key-commitment",
    );
    assert_fhe_job_run_preflight_rejected(
        payload,
        "stale prover-key commitment must fail local Torii preflight",
        &[
            "invalid full_bootstrap_circuit_artifacts",
            "key material commitment",
        ],
    );
}

#[test]
fn decryption_request_signature_payload_layout_is_canonical_tuple() {
    let policy = fixture_decryption_authority_policy();
    let request = fixture_decryption_request();
    let payload = DecryptionRequestPayload {
        service_name: "health_portal".to_owned(),
        policy: policy.clone(),
        request: request.clone(),
    };
    let encoded =
        encode_decryption_request_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(payload.service_name.as_str(), policy, request))
        .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn ciphertext_query_signature_payload_layout_is_canonical_layout() {
    let query = fixture_ciphertext_query_spec();
    let encoded =
        encode_ciphertext_query_signature_payload(&query).expect("encode signature payload");
    let expected = norito::to_bytes(&query).expect("encode canonical layout");
    assert_eq!(encoded, expected);
}

#[test]
fn rollback_signature_payload_layout_is_canonical_tuple() {
    let payload = RollbackPayload {
        service_name: "web_portal".to_owned(),
        target_version: Some("1.0.0".to_owned()),
    };
    let encoded = encode_rollback_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        payload.service_name.as_str(),
        payload.target_version.as_deref(),
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn rollout_signature_payload_layout_is_canonical_tuple() {
    let governance_tx_hash = Hash::new(b"governance");
    let payload = RolloutAdvancePayload {
        service_name: "web_portal".to_owned(),
        rollout_handle: "web_portal:rollout:2".to_owned(),
        healthy: true,
        promote_to_percent: Some(100),
        governance_tx_hash: governance_tx_hash.clone(),
    };
    let encoded = encode_rollout_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        payload.service_name.as_str(),
        payload.rollout_handle.as_str(),
        payload.healthy,
        payload.promote_to_percent,
        governance_tx_hash,
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_deploy_signature_payload_layout_is_canonical_tuple() {
    let manifest = fixture_agent_manifest();
    let payload = AgentDeployPayload {
        manifest: manifest.clone(),
        lease_ticks: 120,
        autonomy_budget_units: Some(500),
    };
    let encoded =
        encode_agent_deploy_signature_payload(&payload).expect("encode signature payload");
    let expected =
        norito::to_bytes(&(manifest, 120u64, Some(500u64))).expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_lease_renew_signature_payload_layout_is_canonical_tuple() {
    let payload = AgentLeaseRenewPayload {
        apartment_name: "ops_agent".to_owned(),
        lease_ticks: 120,
    };
    let encoded =
        encode_agent_lease_renew_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(payload.apartment_name.as_str(), payload.lease_ticks))
        .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_restart_signature_payload_layout_is_canonical_tuple() {
    let payload = AgentRestartPayload {
        apartment_name: "ops_agent".to_owned(),
        reason: "manual-restart".to_owned(),
    };
    let encoded =
        encode_agent_restart_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(payload.apartment_name.as_str(), payload.reason.as_str()))
        .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_policy_revoke_signature_payload_layout_is_canonical_tuple() {
    let payload = AgentPolicyRevokePayload {
        apartment_name: "ops_agent".to_owned(),
        capability: "agent.autonomy.run".to_owned(),
        reason: Some("manual-review".to_owned()),
    };
    let encoded =
        encode_agent_policy_revoke_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        payload.apartment_name.as_str(),
        payload.capability.as_str(),
        payload.reason.as_deref(),
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_wallet_spend_signature_payload_layout_is_canonical_tuple() {
    let payload = AgentWalletSpendPayload {
        apartment_name: "ops_agent".to_owned(),
        asset_definition: "61CtjvNd9T3THAR65GsMVHr82Bjc".to_owned(),
        amount: "0.001".parse().expect("canonical quantity"),
    };
    let encoded =
        encode_agent_wallet_spend_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        payload.apartment_name.as_str(),
        payload.asset_definition.as_str(),
        payload.amount.clone(),
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

// Exact-quantity boundary coverage is kept in an included child so this
// production route module remains within the repository source budget.

#[test]
fn control_plane_snapshot_exposes_canonical_quantities_without_nano_aliases() {
    let snapshot = ControlPlaneServiceSnapshot {
        service_name: "web_portal".to_owned(),
        current_version: "1.0.0".to_owned(),
        revision_count: 1,
        config_generation: 0,
        secret_generation: 0,
        config_entry_count: 0,
        secret_entry_count: 0,
        quota_class: Some("taira-open".to_owned()),
        service_lease_status: Some(SoraServiceLeaseStatusV1::Active),
        lease_expires_sequence: Some(100),
        prepaid_runtime_balance: Some(
            "340282366920938463463374607431768211456.0000000001"
                .parse()
                .expect("wide exact prepaid quantity"),
        ),
        remaining_runtime_balance: Some(
            "0.0000000000000000000000000001"
                .parse()
                .expect("scale-28 remaining quantity"),
        ),
        public_discovery_content_cid: None,
        public_discovery_url: None,
        public_discovery_cid_host_url: None,
        latest_revision: None,
        active_rollout: None,
        last_rollout: None,
    };

    let value = norito::json::to_value(&snapshot).expect("serialize control-plane snapshot");
    let object = value.as_object().expect("control-plane snapshot object");
    assert_eq!(
        object
            .get("prepaid_runtime_balance")
            .and_then(norito::json::Value::as_str),
        Some("340282366920938463463374607431768211456.0000000001")
    );
    assert_eq!(
        object
            .get("remaining_runtime_balance")
            .and_then(norito::json::Value::as_str),
        Some("0.0000000000000000000000000001")
    );
    for retired in [
        "prepaid_runtime_balance_nanos",
        "remaining_runtime_balance_nanos",
    ] {
        assert!(
            !object.contains_key(retired),
            "retired fixed-nano field {retired} must not be exposed"
        );
    }
}

#[test]
fn agent_wallet_approve_signature_payload_layout_is_canonical_tuple() {
    let payload = AgentWalletApprovePayload {
        apartment_name: "ops_agent".to_owned(),
        request_id: "ops_agent:wallet:7".to_owned(),
    };
    let encoded =
        encode_agent_wallet_approve_signature_payload(&payload).expect("encode signature payload");
    let expected =
        norito::to_bytes(&(payload.apartment_name.as_str(), payload.request_id.as_str()))
            .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_message_send_signature_payload_layout_is_canonical_tuple() {
    let payload = AgentMessageSendPayload {
        from_apartment: "ops_agent".to_owned(),
        to_apartment: "worker_agent".to_owned(),
        channel: "ops.sync".to_owned(),
        payload: "rotate-key-42".to_owned(),
    };
    let encoded =
        encode_agent_message_send_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        payload.from_apartment.as_str(),
        payload.to_apartment.as_str(),
        payload.channel.as_str(),
        payload.payload.as_str(),
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_message_ack_signature_payload_layout_is_canonical_tuple() {
    let payload = AgentMessageAckPayload {
        apartment_name: "worker_agent".to_owned(),
        message_id: "worker_agent:mail:3".to_owned(),
    };
    let encoded =
        encode_agent_message_ack_signature_payload(&payload).expect("encode signature payload");
    let expected =
        norito::to_bytes(&(payload.apartment_name.as_str(), payload.message_id.as_str()))
            .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_artifact_allow_signature_payload_layout_is_canonical_tuple() {
    let payload = AgentArtifactAllowPayload {
        apartment_name: "ops_agent".to_owned(),
        artifact_hash: "hash:ABCD0123#01".to_owned(),
        provenance_hash: Some("hash:PROV0001#01".to_owned()),
    };
    let encoded =
        encode_agent_artifact_allow_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        payload.apartment_name.as_str(),
        payload.artifact_hash.as_str(),
        payload.provenance_hash.as_deref(),
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_autonomy_run_signature_payload_layout_is_canonical_tuple() {
    let payload = AgentAutonomyRunPayload {
        apartment_name: "ops_agent".to_owned(),
        artifact_hash: "hash:ABCD0123#01".to_owned(),
        provenance_hash: Some("hash:PROV0001#01".to_owned()),
        budget_units: 120,
        run_label: "nightly-train-step-1".to_owned(),
        workflow_input_json: Some("{\"inputs\":\"nightly\"}".to_owned()),
    };
    let encoded =
        encode_agent_autonomy_run_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        payload.apartment_name.as_str(),
        payload.artifact_hash.as_str(),
        payload.provenance_hash.as_deref(),
        payload.budget_units,
        payload.run_label.as_str(),
        payload.workflow_input_json.as_deref(),
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn training_job_start_signature_payload_layout_is_canonical_tuple() {
    let payload = TrainingJobStartPayload {
        service_name: "web_portal".to_owned(),
        model_name: "model-1".to_owned(),
        job_id: "job-1".to_owned(),
        worker_group_size: 4,
        target_steps: 100,
        checkpoint_interval_steps: 20,
        max_retries: 3,
        step_compute_units: 500,
        compute_budget_units: 50_000,
        storage_budget_bytes: 4_096,
    };
    let encoded =
        encode_training_job_start_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        payload.service_name.as_str(),
        payload.model_name.as_str(),
        payload.job_id.as_str(),
        payload.worker_group_size,
        payload.target_steps,
        payload.checkpoint_interval_steps,
        payload.max_retries,
        payload.step_compute_units,
        payload.compute_budget_units,
        payload.storage_budget_bytes,
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn training_job_checkpoint_signature_payload_layout_is_canonical_tuple() {
    let metrics_hash = Hash::new(b"metrics");
    let payload = TrainingJobCheckpointPayload {
        service_name: "web_portal".to_owned(),
        job_id: "job-1".to_owned(),
        completed_step: 20,
        checkpoint_size_bytes: 1_024,
        metrics_hash: metrics_hash.clone(),
    };
    let encoded = encode_training_job_checkpoint_signature_payload(&payload)
        .expect("encode signature payload");
    let expected = norito::to_bytes(&(
        payload.service_name.as_str(),
        payload.job_id.as_str(),
        payload.completed_step,
        payload.checkpoint_size_bytes,
        metrics_hash,
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn training_job_retry_signature_payload_layout_is_canonical_tuple() {
    let payload = TrainingJobRetryPayload {
        service_name: "web_portal".to_owned(),
        job_id: "job-1".to_owned(),
        reason: "worker unavailable".to_owned(),
    };
    let encoded =
        encode_training_job_retry_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        payload.service_name.as_str(),
        payload.job_id.as_str(),
        payload.reason.as_str(),
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn model_artifact_register_signature_payload_layout_is_canonical_tuple() {
    let weight_artifact_hash = Hash::new(b"weight-artifact");
    let training_config_hash = Hash::new(b"train-config");
    let reproducibility_hash = Hash::new(b"repro");
    let provenance_attestation_hash = Hash::new(b"attestation");
    let payload = ModelArtifactRegisterPayload {
        service_name: "web_portal".to_owned(),
        model_name: "model-1".to_owned(),
        training_job_id: "job-1".to_owned(),
        weight_artifact_hash: weight_artifact_hash.clone(),
        dataset_ref: "dataset://synthetic/v2".to_owned(),
        training_config_hash: training_config_hash.clone(),
        reproducibility_hash: reproducibility_hash.clone(),
        provenance_attestation_hash: provenance_attestation_hash.clone(),
    };
    let encoded = encode_model_artifact_register_signature_payload(&payload)
        .expect("encode signature payload");
    let expected = norito::to_bytes(&(
        payload.service_name.as_str(),
        payload.model_name.as_str(),
        payload.training_job_id.as_str(),
        weight_artifact_hash,
        payload.dataset_ref.as_str(),
        training_config_hash,
        reproducibility_hash,
        provenance_attestation_hash,
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn model_weight_register_signature_payload_layout_is_canonical_tuple() {
    let weight_artifact_hash = Hash::new(b"weight-artifact");
    let training_config_hash = Hash::new(b"train-config");
    let reproducibility_hash = Hash::new(b"repro");
    let provenance_attestation_hash = Hash::new(b"attestation");
    let payload = ModelWeightRegisterPayload {
        service_name: "web_portal".to_owned(),
        model_name: "model-1".to_owned(),
        weight_version: "1.0.0".to_owned(),
        training_job_id: "job-1".to_owned(),
        parent_version: Some("0.9.0".to_owned()),
        weight_artifact_hash: weight_artifact_hash.clone(),
        dataset_ref: "dataset://synthetic/v2".to_owned(),
        training_config_hash: training_config_hash.clone(),
        reproducibility_hash: reproducibility_hash.clone(),
        provenance_attestation_hash: provenance_attestation_hash.clone(),
    };
    let encoded =
        encode_model_weight_register_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        payload.service_name.as_str(),
        payload.model_name.as_str(),
        payload.weight_version.as_str(),
        payload.training_job_id.as_str(),
        payload.parent_version.as_deref(),
        weight_artifact_hash,
        payload.dataset_ref.as_str(),
        training_config_hash,
        reproducibility_hash,
        provenance_attestation_hash,
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn model_weight_promote_signature_payload_layout_is_canonical_tuple() {
    let gate_report_hash = Hash::new(b"gate-report");
    let payload = ModelWeightPromotePayload {
        service_name: "web_portal".to_owned(),
        model_name: "model-1".to_owned(),
        weight_version: "1.0.0".to_owned(),
        gate_approved: true,
        gate_report_hash: gate_report_hash.clone(),
    };
    let encoded =
        encode_model_weight_promote_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        payload.service_name.as_str(),
        payload.model_name.as_str(),
        payload.weight_version.as_str(),
        payload.gate_approved,
        gate_report_hash,
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn model_weight_rollback_signature_payload_layout_is_canonical_tuple() {
    let payload = ModelWeightRollbackPayload {
        service_name: "web_portal".to_owned(),
        model_name: "model-1".to_owned(),
        target_version: "0.9.0".to_owned(),
        reason: "gate regression".to_owned(),
    };
    let encoded =
        encode_model_weight_rollback_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        payload.service_name.as_str(),
        payload.model_name.as_str(),
        payload.target_version.as_str(),
        payload.reason.as_str(),
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn hf_deploy_signature_payload_layout_is_canonical_tuple() {
    let payload = HfDeployPayload {
        repo_id: "openai/gpt-oss".to_owned(),
        revision: None,
        model_name: "gpt_oss_20b".to_owned(),
        service_name: "vision_portal".to_owned(),
        apartment_name: Some("ops_agent".to_owned()),
        storage_class: StorageClass::Warm,
        lease_term_ms: 604_800_000,
        lease_asset_definition_id: hf_shared_lease_asset_definition(),
        base_fee: "0.0000000001".parse().expect("sub-nano quantity"),
    };
    let encoded = encode_hf_deploy_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        "openai/gpt-oss",
        "main",
        "gpt_oss_20b",
        "vision_portal",
        Some("ops_agent"),
        StorageClass::Warm,
        604_800_000_u64,
        hf_shared_lease_asset_definition(),
        payload.base_fee.clone(),
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);

    let canonical_json = String::from_utf8(
        norito::json::to_vec(&payload).expect("serialize exact HF deploy payload"),
    )
    .expect("HF deploy JSON is UTF-8");
    assert!(canonical_json.contains(r#""base_fee":"0.0000000001""#));
    assert!(!canonical_json.contains("base_fee_nanos"));
    for hostile in [
        canonical_json.replace(r#""base_fee":"0.0000000001""#, r#""base_fee":1"#),
        canonical_json.replace(r#""base_fee":"0.0000000001""#, r#""base_fee_nanos":1"#),
    ] {
        assert!(
            norito::json::from_str::<HfDeployPayload>(&hostile).is_err(),
            "accepted noncanonical or retired HF base-fee payload `{hostile}`"
        );
    }
}

#[test]
fn hf_lease_leave_signature_payload_layout_is_canonical_tuple() {
    let payload = HfLeaseLeavePayload {
        repo_id: "openai/gpt-oss".to_owned(),
        revision: Some("refs/pr/7".to_owned()),
        storage_class: StorageClass::Warm,
        lease_term_ms: 604_800_000,
        service_name: Some("vision_portal".to_owned()),
        apartment_name: Some("ops_agent".to_owned()),
    };
    let encoded =
        encode_hf_lease_leave_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        "openai/gpt-oss",
        "refs/pr/7",
        StorageClass::Warm,
        604_800_000_u64,
        Some("vision_portal"),
        Some("ops_agent"),
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn hf_lease_renew_signature_payload_layout_is_canonical_tuple() {
    let payload = HfLeaseRenewPayload {
        repo_id: "openai/gpt-oss".to_owned(),
        revision: Some("0123456789abcdef".to_owned()),
        model_name: "gpt_oss_20b".to_owned(),
        service_name: "vision_portal".to_owned(),
        apartment_name: Some("ops_agent".to_owned()),
        storage_class: StorageClass::Warm,
        lease_term_ms: 604_800_000,
        lease_asset_definition_id: hf_shared_lease_asset_definition(),
        base_fee: "340282366920938463463374607431768211456.0000000001"
            .parse()
            .expect("wide exact quantity"),
    };
    let encoded =
        encode_hf_lease_renew_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        "openai/gpt-oss",
        "0123456789abcdef",
        "gpt_oss_20b",
        "vision_portal",
        Some("ops_agent"),
        StorageClass::Warm,
        604_800_000_u64,
        hf_shared_lease_asset_definition(),
        payload.base_fee.clone(),
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn ensure_hf_generated_service_instruction_reuses_matching_existing_service()
-> Result<(), eyre::Report> {
    use iroha_core::state::World;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let source_id = hf_source_id("openai/gpt-oss", "main")
            .map_err(|err| eyre::eyre!("hf source id failed: {}", err.message))?;
        let bundle = build_soracloud_hf_generated_service_bundle(
            "hf_generated_service".parse().expect("valid service name"),
            &source_id.to_string(),
            "openai/gpt-oss",
            "main",
            "gpt_oss_20b",
        );
        let mut world = World::default();
        insert_default_service_fixture(&mut world, &bundle);
        let app = mk_app_state_for_tests_with_world(world);
        let signer = SoracloudMutationSigner {
            authority: ALICE_ID.clone(),
            request_signer: ALICE_ID.expect_single_signatory().clone(),
        };

        let instruction = ensure_hf_generated_service_instruction(
            &app,
            &signer,
            &bundle,
            &source_id,
            "openai/gpt-oss",
            "main",
            "gpt_oss_20b",
            None,
        )
        .map_err(|err| eyre::eyre!("ensure service instruction failed: {}", err.message))?;
        assert!(instruction.is_none());
        Ok(())
    })
}

#[test]
fn ensure_hf_generated_service_instruction_requires_generated_provenance() {
    use iroha_core::state::World;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");

    runtime.block_on(async move {
        let source_id = hf_source_id("openai/gpt-oss", "main").expect("source id");
        let bundle = build_soracloud_hf_generated_service_bundle(
            "hf_generated_service".parse().expect("valid service name"),
            &source_id.to_string(),
            "openai/gpt-oss",
            "main",
            "gpt_oss_20b",
        );
        let app = mk_app_state_for_tests_with_world(World::default());
        let signer = test_soracloud_mutation_signer(&checked_test_keypair(0xA0));

        let error = ensure_hf_generated_service_instruction(
            &app,
            &signer,
            &bundle,
            &source_id,
            "openai/gpt-oss",
            "main",
            "gpt_oss_20b",
            None,
        )
        .expect_err("new HF-generated service must require auxiliary provenance");

        assert_eq!(error.status(), StatusCode::BAD_REQUEST);
        assert!(
            error
                .message
                .contains("generated_service_provenance is required")
        );
    });
}

#[test]
fn ensure_hf_generated_service_instruction_accepts_valid_generated_provenance() {
    use iroha_core::state::World;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");

    runtime.block_on(async move {
        let key_pair = checked_test_keypair(0xA1);
        let signer = test_soracloud_mutation_signer(&key_pair);
        let source_id = hf_source_id("openai/gpt-oss", "main").expect("source id");
        let bundle = build_soracloud_hf_generated_service_bundle(
            "hf_generated_service".parse().expect("valid service name"),
            &source_id.to_string(),
            "openai/gpt-oss",
            "main",
            "gpt_oss_20b",
        );
        let provenance = signed_generated_service_provenance(&bundle, &key_pair);
        let app = mk_app_state_for_tests_with_world(World::default());

        let instruction = ensure_hf_generated_service_instruction(
            &app,
            &signer,
            &bundle,
            &source_id,
            "openai/gpt-oss",
            "main",
            "gpt_oss_20b",
            Some(&provenance),
        )
        .expect("valid generated provenance should be accepted");

        assert!(instruction.is_some());
    });
}

#[test]
fn ensure_hf_generated_service_instruction_rejects_signer_mismatch() {
    use iroha_core::state::World;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");

    runtime.block_on(async move {
        let signer_keypair = checked_test_keypair(0xA2);
        let provenance_keypair = checked_test_keypair(0xA3);
        let signer = test_soracloud_mutation_signer(&signer_keypair);
        let source_id = hf_source_id("openai/gpt-oss", "main").expect("source id");
        let bundle = build_soracloud_hf_generated_service_bundle(
            "hf_generated_service".parse().expect("valid service name"),
            &source_id.to_string(),
            "openai/gpt-oss",
            "main",
            "gpt_oss_20b",
        );
        let provenance = signed_generated_service_provenance(&bundle, &provenance_keypair);
        let app = mk_app_state_for_tests_with_world(World::default());

        let error = ensure_hf_generated_service_instruction(
            &app,
            &signer,
            &bundle,
            &source_id,
            "openai/gpt-oss",
            "main",
            "gpt_oss_20b",
            Some(&provenance),
        )
        .expect_err("mismatched generated service signer must be rejected");

        assert_eq!(error.status(), StatusCode::UNAUTHORIZED);
        assert!(
            error
                .message
                .contains("generated service provenance signer must match")
        );
    });
}

#[test]
fn ensure_hf_generated_service_instruction_rejects_unrelated_existing_service() {
    use iroha_core::state::World;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async move {
        let source_id = hf_source_id("openai/gpt-oss", "main").expect("source id");
        let expected_bundle = build_soracloud_hf_generated_service_bundle(
            "web_portal".parse().expect("valid service name"),
            &source_id.to_string(),
            "openai/gpt-oss",
            "main",
            "gpt_oss_20b",
        );
        let mut existing_bundle = fixture_bundle("1.0.0");
        existing_bundle.service.service_name = "web_portal".parse().expect("valid service name");
        existing_bundle.service.container.manifest_hash = existing_bundle.container_manifest_hash();

        let mut world = World::default();
        insert_default_service_fixture(&mut world, &existing_bundle);
        let app = mk_app_state_for_tests_with_world(world);
        let signer = SoracloudMutationSigner {
            authority: ALICE_ID.clone(),
            request_signer: ALICE_ID.expect_single_signatory().clone(),
        };

        let error = ensure_hf_generated_service_instruction(
            &app,
            &signer,
            &expected_bundle,
            &source_id,
            "openai/gpt-oss",
            "main",
            "gpt_oss_20b",
            None,
        )
        .expect_err("unrelated existing service should be rejected");
        assert!(
            error
                .message
                .contains("not an auto-generated HF inference service")
        );
    });
}

#[test]
fn ensure_hf_generated_agent_instruction_reuses_matching_existing_apartment()
-> Result<(), eyre::Report> {
    use iroha_core::state::World;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let source_id = hf_source_id("openai/gpt-oss", "main")
            .map_err(|err| eyre::eyre!("hf source id failed: {}", err.message))?;
        let bundle = build_soracloud_hf_generated_service_bundle(
            "hf_generated_service".parse().expect("valid service name"),
            &source_id.to_string(),
            "openai/gpt-oss",
            "main",
            "gpt_oss_20b",
        );
        let manifest = build_soracloud_hf_generated_agent_manifest(
            "hf_generated_agent".parse().expect("valid apartment name"),
            &bundle,
        );
        let mut world = World::default();
        world.soracloud_agent_apartments_mut_for_testing().insert(
            manifest.apartment_name.to_string(),
            SoraAgentApartmentRecordV1 {
                schema_version: iroha_data_model::soracloud::SORA_AGENT_APARTMENT_RECORD_VERSION_V1,
                manifest_hash: Hash::new(Encode::encode(&manifest)),
                manifest: manifest.clone(),
                status: SoraAgentRuntimeStatusV1::Running,
                deployed_sequence: 1,
                lease_started_sequence: 1,
                lease_expires_sequence: 100,
                last_renewed_sequence: 1,
                restart_count: 0,
                last_restart_sequence: None,
                last_restart_reason: None,
                process_generation: 1,
                process_started_sequence: 1,
                last_active_sequence: 1,
                last_checkpoint_sequence: None,
                checkpoint_count: 0,
                persistent_state: iroha_data_model::soracloud::SoraAgentPersistentStateV1 {
                    total_bytes: 0,
                    key_sizes: BTreeMap::new(),
                },
                revoked_policy_capabilities: BTreeSet::new(),
                pending_wallet_requests: BTreeMap::new(),
                wallet_daily_spend: BTreeMap::new(),
                mailbox_queue: Vec::new(),
                autonomy_budget_ceiling_units: AGENT_AUTONOMY_DEFAULT_BUDGET_UNITS,
                autonomy_budget_remaining_units: AGENT_AUTONOMY_DEFAULT_BUDGET_UNITS,
                artifact_allowlist: BTreeMap::new(),
                autonomy_run_history: Vec::new(),
            },
        );
        let app = mk_app_state_for_tests_with_world(world);
        let signer = SoracloudMutationSigner {
            authority: ALICE_ID.clone(),
            request_signer: ALICE_ID.expect_single_signatory().clone(),
        };

        let instruction = ensure_hf_generated_agent_instruction(&app, &signer, &manifest, None)
            .map_err(|err| eyre::eyre!("ensure apartment instruction failed: {}", err.message))?;
        assert!(instruction.is_none());
        Ok(())
    })
}

#[test]
fn ensure_hf_generated_agent_instruction_requires_generated_provenance() {
    use iroha_core::state::World;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");

    runtime.block_on(async move {
        let source_id = hf_source_id("openai/gpt-oss", "main").expect("source id");
        let bundle = build_soracloud_hf_generated_service_bundle(
            "hf_generated_service".parse().expect("valid service name"),
            &source_id.to_string(),
            "openai/gpt-oss",
            "main",
            "gpt_oss_20b",
        );
        let manifest = build_soracloud_hf_generated_agent_manifest(
            "hf_generated_agent".parse().expect("valid apartment name"),
            &bundle,
        );
        let app = mk_app_state_for_tests_with_world(World::default());
        let signer = test_soracloud_mutation_signer(&checked_test_keypair(0xA4));

        let error = ensure_hf_generated_agent_instruction(&app, &signer, &manifest, None)
            .expect_err("new HF-generated apartment must require auxiliary provenance");

        assert_eq!(error.status(), StatusCode::BAD_REQUEST);
        assert!(
            error
                .message
                .contains("generated_apartment_provenance is required")
        );
    });
}

#[test]
fn ensure_hf_generated_agent_instruction_accepts_valid_generated_provenance() {
    use iroha_core::state::World;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");

    runtime.block_on(async move {
        let key_pair = checked_test_keypair(0xA5);
        let signer = test_soracloud_mutation_signer(&key_pair);
        let source_id = hf_source_id("openai/gpt-oss", "main").expect("source id");
        let bundle = build_soracloud_hf_generated_service_bundle(
            "hf_generated_service".parse().expect("valid service name"),
            &source_id.to_string(),
            "openai/gpt-oss",
            "main",
            "gpt_oss_20b",
        );
        let manifest = build_soracloud_hf_generated_agent_manifest(
            "hf_generated_agent".parse().expect("valid apartment name"),
            &bundle,
        );
        let provenance = signed_generated_apartment_provenance(&manifest, &key_pair);
        let app = mk_app_state_for_tests_with_world(World::default());

        let instruction =
            ensure_hf_generated_agent_instruction(&app, &signer, &manifest, Some(&provenance))
                .expect("valid generated provenance should be accepted");

        assert!(instruction.is_some());
    });
}

#[test]
fn ensure_hf_generated_agent_instruction_rejects_signer_mismatch() {
    use iroha_core::state::World;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");

    runtime.block_on(async move {
        let signer_keypair = checked_test_keypair(0xA6);
        let provenance_keypair = checked_test_keypair(0xA7);
        let signer = test_soracloud_mutation_signer(&signer_keypair);
        let source_id = hf_source_id("openai/gpt-oss", "main").expect("source id");
        let bundle = build_soracloud_hf_generated_service_bundle(
            "hf_generated_service".parse().expect("valid service name"),
            &source_id.to_string(),
            "openai/gpt-oss",
            "main",
            "gpt_oss_20b",
        );
        let manifest = build_soracloud_hf_generated_agent_manifest(
            "hf_generated_agent".parse().expect("valid apartment name"),
            &bundle,
        );
        let provenance = signed_generated_apartment_provenance(&manifest, &provenance_keypair);
        let app = mk_app_state_for_tests_with_world(World::default());

        let error =
            ensure_hf_generated_agent_instruction(&app, &signer, &manifest, Some(&provenance))
                .expect_err("mismatched generated apartment signer must be rejected");

        assert_eq!(error.status(), StatusCode::UNAUTHORIZED);
        assert!(
            error
                .message
                .contains("generated apartment provenance signer must match")
        );
    });
}

#[test]
fn admit_scr_host_bundle_exposes_model_inference_capability() {
    let mut bundle = fixture_bundle("2026.04.0");
    bundle.container.capabilities.allow_model_inference = true;
    bundle.service.container.manifest_hash = bundle.container_manifest_hash();

    let admission = admit_scr_host_bundle(&bundle).expect("SCR admission should succeed");
    assert!(admission.allow_model_inference);

    let deployment = service_deployment_fixture(&bundle, None);
    let revision = deployment_bundle_to_control_plane_revision(&deployment, &bundle, None, None);
    assert!(revision.allow_model_inference);
}

#[test]
fn parse_storage_class_query_accepts_case_insensitive_labels() {
    assert_eq!(
        parse_storage_class_query("warm").expect("warm should parse"),
        StorageClass::Warm
    );
    assert_eq!(
        parse_storage_class_query("Hot").expect("Hot should parse"),
        StorageClass::Hot
    );
    assert!(parse_storage_class_query("archive").is_err());
}

#[test]
fn authoritative_hf_shared_lease_status_reads_world_state() -> Result<(), eyre::Report> {
    use iroha_core::state::World;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move {
        let repo_id = "openai/gpt-oss";
        let resolved_revision = "0123456789abcdef";
        let model_name = "gpt_oss_20b";
        let storage_class = StorageClass::Warm;
        let lease_term_ms = 604_800_000_u64;
        let source_id = hf_source_id(repo_id, resolved_revision)
            .map_err(|err| eyre::eyre!("failed to derive hf source id: {err:?}"))?;
        let pool_id = hf_shared_lease_pool_id(source_id, storage_class, lease_term_ms)
            .map_err(|err| eyre::eyre!("failed to derive hf pool id: {err:?}"))?;
        let asset_definition = hf_shared_lease_asset_definition();
        let mut world = World::default();

        world.soracloud_hf_sources_mut_for_testing().insert(
            source_id,
            SoraHfSourceRecordV1 {
                schema_version: SORA_HF_SOURCE_RECORD_VERSION_V1,
                source_id,
                repo_id: repo_id.to_owned(),
                resolved_revision: resolved_revision.to_owned(),
                model_name: model_name.to_owned(),
                adapter_id: "hf.shared.v1".to_owned(),
                normalized_runtime_hash: Hash::new(b"hf-runtime"),
                resource_profile: None,
                status: SoraHfSourceStatusV1::PendingImport,
                created_at_ms: 10,
                updated_at_ms: 20,
                last_error: None,
            },
        );
        world
            .soracloud_hf_shared_lease_pools_mut_for_testing()
            .insert(
                pool_id,
                SoraHfSharedLeasePoolV1 {
                    schema_version: SORA_HF_SHARED_LEASE_POOL_VERSION_V1,
                    pool_id,
                    source_id,
                    storage_class,
                    lease_asset_definition_id: asset_definition.clone(),
                    base_fee: "0.00001".parse().expect("base fee"),
                    lease_term_ms,
                    window_started_at_ms: 10,
                    window_expires_at_ms: lease_term_ms + 10,
                    active_member_count: 1,
                    status: SoraHfSharedLeaseStatusV1::Active,
                    queued_next_window: Some(
                        iroha_data_model::soracloud::SoraHfSharedLeaseQueuedWindowV1 {
                            sponsor_account_id: ALICE_ID.clone(),
                            model_name: "gpt_oss_20b_v2".to_owned(),
                            lease_asset_definition_id: asset_definition.clone(),
                            base_fee: "0.00002".parse().expect("base fee"),
                            compute_reservation_fee: "0.000008"
                                .parse()
                                .expect("compute reservation fee"),
                            planned_placement:
                                iroha_data_model::soracloud::SoraHfPlacementRecordV1 {
                                    schema_version:
                                        iroha_data_model::soracloud::SORA_HF_PLACEMENT_RECORD_VERSION_V1,
                                    placement_id: Hash::new(b"queued-placement"),
                                    source_id,
                                    pool_id,
                                    status:
                                        iroha_data_model::soracloud::SoraHfPlacementStatusV1::Selecting,
                                    selection_seed_hash: Hash::new(b"queued-seed"),
                                    resource_profile:
                                        iroha_data_model::soracloud::SoraHfResourceProfileV1 {
                                            required_model_bytes: 4_096,
                                            backend_family:
                                                iroha_data_model::soracloud::SoraHfBackendFamilyV1::Transformers,
                                            model_format:
                                                iroha_data_model::soracloud::SoraHfModelFormatV1::Safetensors,
                                            disk_cache_bytes_floor: 8_192,
                                            ram_bytes_floor: 8_192,
                                            vram_bytes_floor: 0,
                                        },
                                    eligible_validator_count: 0,
                                    adaptive_target_host_count: 1,
                                    assigned_hosts: Vec::new(),
                                    total_reservation_fee: "0.000008"
                                        .parse()
                                        .expect("total reservation fee"),
                                    last_rebalance_at_ms: 15,
                                    last_error: None,
                                },
                            sponsored_at_ms: 15,
                            window_started_at_ms: lease_term_ms + 10,
                            window_expires_at_ms: (lease_term_ms * 2) + 10,
                            service_name: "vision_portal_v2".parse().expect("service"),
                            apartment_name: Some("ops_agent_v2".parse().expect("apartment")),
                        },
                    ),
                },
            );
        world
            .soracloud_hf_shared_lease_members_mut_for_testing()
            .insert(
                (pool_id.to_string(), ALICE_ID.to_string()),
                SoraHfSharedLeaseMemberV1 {
                    schema_version: SORA_HF_SHARED_LEASE_MEMBER_VERSION_V1,
                    pool_id,
                    source_id,
                    account_id: ALICE_ID.clone(),
                    status: SoraHfSharedLeaseMemberStatusV1::Active,
                    joined_at_ms: 10,
                    updated_at_ms: 20,
                    total_paid: "0.00001".parse().expect("total paid"),
                    total_refunded: Quantity::zero(),
                    last_charge: "0.00001".parse().expect("last charge"),
                    total_compute_paid: Quantity::zero(),
                    total_compute_refunded: Quantity::zero(),
                    last_compute_charge: Quantity::zero(),
                    service_bindings: std::collections::BTreeSet::from([
                        "vision_portal".to_owned()
                    ]),
                    apartment_bindings: std::collections::BTreeSet::from([
                        "ops_agent".to_owned()
                    ]),
                },
            );
        world
            .soracloud_hf_shared_lease_audit_events_mut_for_testing()
            .insert(
                7,
                SoraHfSharedLeaseAuditEventV1 {
                    schema_version: SORA_HF_SHARED_LEASE_AUDIT_EVENT_VERSION_V1,
                    sequence: 7,
                    action: SoraHfSharedLeaseActionV1::CreateWindow,
                    pool_id,
                    source_id,
                    account_id: ALICE_ID.clone(),
                    occurred_at_ms: 10,
                    active_member_count: 1,
                    charged: "0.00001".parse().expect("charged amount"),
                    refunded: Quantity::zero(),
                    lease_expires_at_ms: lease_term_ms + 10,
                    service_name: Some("vision_portal".to_owned()),
                    apartment_name: Some("ops_agent".to_owned()),
                },
            );
        world
            .soracloud_hf_shared_lease_audit_events_mut_for_testing()
            .insert(
                8,
                SoraHfSharedLeaseAuditEventV1 {
                    schema_version: SORA_HF_SHARED_LEASE_AUDIT_EVENT_VERSION_V1,
                    sequence: 8,
                    action: SoraHfSharedLeaseActionV1::Join,
                    pool_id,
                    source_id,
                    account_id: BOB_ID.clone(),
                    occurred_at_ms: 11,
                    active_member_count: 2,
                    charged: "0.000005".parse().expect("charged amount"),
                    refunded: Quantity::zero(),
                    lease_expires_at_ms: lease_term_ms + 10,
                    service_name: Some("concurrent_portal".to_owned()),
                    apartment_name: None,
                },
            );

        let app = mk_app_state_for_tests_with_world(world);
        let response = authoritative_hf_shared_lease_status_response(
            &app,
            repo_id,
            resolved_revision,
            storage_class,
            lease_term_ms,
            Some(&ALICE_ID),
        )
        .map_err(|err| eyre::eyre!("authoritative hf status failed: {err:?}"))?;

        assert_eq!(
            response.schema_version,
            HF_SHARED_LEASE_STATUS_SCHEMA_VERSION_V1
        );
        assert_eq!(response.source.source_id, source_id);
        assert_eq!(response.pool.as_ref().expect("pool").pool_id, pool_id);
        assert_eq!(
            response.member.as_ref().expect("member").account_id,
            ALICE_ID.clone()
        );
        assert_eq!(response.audit_event_count, 2);
        assert!(response.importer_pending);
        assert!(response.runtime_projection.is_none());
        assert_eq!(
            response
                .latest_audit_event
                .as_ref()
                .expect("audit event")
                .account_id,
            ALICE_ID.clone()
        );
        assert_eq!(
            response
                .latest_audit_event
                .as_ref()
                .expect("audit event")
                .sequence,
            7
        );
        let unscoped_response = authoritative_hf_shared_lease_status_response(
            &app,
            repo_id,
            resolved_revision,
            storage_class,
            lease_term_ms,
            None,
        )
        .map_err(|err| eyre::eyre!("unscoped authoritative hf status failed: {err:?}"))?;
        assert_eq!(
            unscoped_response
                .latest_audit_event
                .as_ref()
                .expect("unscoped latest audit event")
                .account_id,
            BOB_ID.clone()
        );
        assert_eq!(
            unscoped_response
                .latest_audit_event
                .as_ref()
                .expect("unscoped latest audit event")
                .sequence,
            8
        );
        assert_eq!(
            response
                .pool
                .as_ref()
                .expect("pool")
                .queued_next_window
                .as_ref()
                .expect("queued next window")
                .service_name
                .as_ref(),
            "vision_portal_v2"
        );
        Ok(())
    })
}

#[test]
fn authoritative_hf_shared_lease_mutation_reads_world_state() -> Result<(), eyre::Report> {
    use iroha_core::state::World;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move {
        let repo_id = "openai/gpt-oss";
        let resolved_revision = "0123456789abcdef";
        let model_name = "gpt_oss_20b";
        let storage_class = StorageClass::Warm;
        let lease_term_ms = 604_800_000_u64;
        let source_id = hf_source_id(repo_id, resolved_revision)
            .map_err(|err| eyre::eyre!("failed to derive hf source id: {err:?}"))?;
        let pool_id = hf_shared_lease_pool_id(source_id, storage_class, lease_term_ms)
            .map_err(|err| eyre::eyre!("failed to derive hf pool id: {err:?}"))?;
        let asset_definition = hf_shared_lease_asset_definition();
        let mut world = World::default();

        world.soracloud_hf_sources_mut_for_testing().insert(
            source_id,
            SoraHfSourceRecordV1 {
                schema_version: SORA_HF_SOURCE_RECORD_VERSION_V1,
                source_id,
                repo_id: repo_id.to_owned(),
                resolved_revision: resolved_revision.to_owned(),
                model_name: model_name.to_owned(),
                adapter_id: "hf.shared.v1".to_owned(),
                normalized_runtime_hash: Hash::new(b"hf-runtime"),
                resource_profile: None,
                status: SoraHfSourceStatusV1::Ready,
                created_at_ms: 10,
                updated_at_ms: 30,
                last_error: None,
            },
        );
        world
            .soracloud_hf_shared_lease_pools_mut_for_testing()
            .insert(
                pool_id,
                SoraHfSharedLeasePoolV1 {
                    schema_version: SORA_HF_SHARED_LEASE_POOL_VERSION_V1,
                    pool_id,
                    source_id,
                    storage_class,
                    lease_asset_definition_id: asset_definition.clone(),
                    base_fee: "0.00001".parse().expect("base fee"),
                    lease_term_ms,
                    window_started_at_ms: 10,
                    window_expires_at_ms: lease_term_ms + 10,
                    active_member_count: 2,
                    status: SoraHfSharedLeaseStatusV1::Active,
                    queued_next_window: None,
                },
            );
        world
            .soracloud_hf_shared_lease_members_mut_for_testing()
            .insert(
                (pool_id.to_string(), ALICE_ID.to_string()),
                SoraHfSharedLeaseMemberV1 {
                    schema_version: SORA_HF_SHARED_LEASE_MEMBER_VERSION_V1,
                    pool_id,
                    source_id,
                    account_id: ALICE_ID.clone(),
                    status: SoraHfSharedLeaseMemberStatusV1::Active,
                    joined_at_ms: 30,
                    updated_at_ms: 30,
                    total_paid: "0.000013333".parse().expect("total paid"),
                    total_refunded: Quantity::zero(),
                    last_charge: "0.000003333".parse().expect("last charge"),
                    total_compute_paid: Quantity::zero(),
                    total_compute_refunded: Quantity::zero(),
                    last_compute_charge: Quantity::zero(),
                    service_bindings: std::collections::BTreeSet::from(
                        ["vision_portal".to_owned()],
                    ),
                    apartment_bindings: std::collections::BTreeSet::from(["ops_agent".to_owned()]),
                },
            );
        world
            .soracloud_hf_shared_lease_audit_events_mut_for_testing()
            .insert(
                5,
                SoraHfSharedLeaseAuditEventV1 {
                    schema_version: SORA_HF_SHARED_LEASE_AUDIT_EVENT_VERSION_V1,
                    sequence: 5,
                    action: SoraHfSharedLeaseActionV1::Join,
                    pool_id,
                    source_id,
                    account_id: ALICE_ID.clone(),
                    occurred_at_ms: 30,
                    active_member_count: 2,
                    charged: "0.000003333".parse().expect("charged amount"),
                    refunded: Quantity::zero(),
                    lease_expires_at_ms: lease_term_ms + 10,
                    service_name: Some("vision_portal".to_owned()),
                    apartment_name: Some("ops_agent".to_owned()),
                },
            );

        let app = mk_app_state_for_tests_with_world(world);
        let response = authoritative_hf_shared_lease_mutation_response(
            &app,
            &SoracloudAuditBaseline {
                hf_shared_lease_max: 4,
                ..SoracloudAuditBaseline::default()
            },
            repo_id,
            resolved_revision,
            storage_class,
            lease_term_ms,
            &ALICE_ID,
            Some("vision_portal"),
            Some("ops_agent"),
        )
        .map_err(|err| eyre::eyre!("authoritative hf mutation failed: {err:?}"))?;

        assert_eq!(response.action, SoraHfSharedLeaseActionV1::Join);
        assert_eq!(response.source.status, SoraHfSourceStatusV1::Ready);
        assert_eq!(response.pool.pool_id, pool_id);
        assert_eq!(response.member.account_id, ALICE_ID.clone());
        assert_eq!(
            response
                .latest_audit_event
                .as_ref()
                .expect("audit event")
                .sequence,
            5
        );
        assert!(!response.importer_pending);
        assert!(response.runtime_projection.is_none());
        Ok(())
    })
}

#[test]
fn authoritative_hf_shared_lease_status_uses_runtime_projection_when_available()
-> Result<(), eyre::Report> {
    use iroha_core::state::World;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move {
        let repo_id = "openai/gpt-oss";
        let resolved_revision = "0123456789abcdef";
        let source_id = hf_source_id(repo_id, resolved_revision)
            .map_err(|err| eyre::eyre!("failed to derive hf source id: {err:?}"))?;
        let mut world = World::default();
        world.soracloud_hf_sources_mut_for_testing().insert(
            source_id,
            SoraHfSourceRecordV1 {
                schema_version: SORA_HF_SOURCE_RECORD_VERSION_V1,
                source_id,
                repo_id: repo_id.to_owned(),
                resolved_revision: resolved_revision.to_owned(),
                model_name: "gpt_oss_20b".to_owned(),
                adapter_id: "hf.shared.v1".to_owned(),
                normalized_runtime_hash: Hash::new(b"hf-runtime"),
                resource_profile: None,
                status: SoraHfSourceStatusV1::PendingImport,
                created_at_ms: 10,
                updated_at_ms: 20,
                last_error: None,
            },
        );

        let mut app = mk_app_state_for_tests_with_world(world);
        let runtime_snapshot = SoracloudRuntimeSnapshot {
            hf_sources: std::collections::BTreeMap::from([(
                source_id.to_string(),
                SoracloudRuntimeHfSourcePlan {
                    source_id: source_id.to_string(),
                    repo_id: repo_id.to_owned(),
                    resolved_revision: resolved_revision.to_owned(),
                    model_name: "gpt_oss_20b".to_owned(),
                    adapter_id: "hf.shared.v1".to_owned(),
                    authoritative_status: SoraHfSourceStatusV1::PendingImport,
                    runtime_status: SoracloudRuntimeHfSourceStatus::Ready,
                    pool_count: 1,
                    active_pool_count: 1,
                    active_member_count: 1,
                    queued_window_count: 0,
                    bound_service_count: 1,
                    bound_service_names: vec!["vision_portal".to_owned()],
                    materialized_service_count: 1,
                    materialized_service_names: vec!["vision_portal".to_owned()],
                    hydrating_service_count: 0,
                    bound_apartment_count: 0,
                    bound_apartment_names: Vec::new(),
                    materialized_apartment_count: 0,
                    materialized_apartment_names: Vec::new(),
                    bundle_cache_miss_count: 0,
                    artifact_cache_miss_count: 0,
                    last_error: None,
                },
            )]),
            ..SoracloudRuntimeSnapshot::default()
        };
        Arc::get_mut(&mut app)
            .expect("unique app state")
            .soracloud_runtime = Some(Arc::new(TestHfRuntimeHandle {
            snapshot: runtime_snapshot,
            state_dir: PathBuf::from("/tmp/soracloud/hf-runtime"),
        }));

        let response = authoritative_hf_shared_lease_status_response(
            &app,
            repo_id,
            resolved_revision,
            StorageClass::Warm,
            60_000,
            None,
        )
        .map_err(|err| eyre::eyre!("authoritative hf status failed: {err:?}"))?;

        assert_eq!(response.source.status, SoraHfSourceStatusV1::PendingImport);
        assert!(!response.importer_pending);
        assert_eq!(
            response
                .runtime_projection
                .as_ref()
                .expect("runtime projection")
                .runtime_status,
            SoracloudRuntimeHfSourceStatus::Ready
        );
        Ok(())
    })
}

#[test]
fn hf_importer_pending_false_for_failed_sources_without_runtime() {
    let source = SoraHfSourceRecordV1 {
        schema_version: SORA_HF_SOURCE_RECORD_VERSION_V1,
        source_id: Hash::new(b"hf-source"),
        repo_id: "openai/gpt-oss".to_owned(),
        resolved_revision: "main".to_owned(),
        model_name: "gpt_oss_20b".to_owned(),
        adapter_id: "hf.shared.v1".to_owned(),
        normalized_runtime_hash: Hash::new(b"hf-runtime"),
        resource_profile: None,
        status: SoraHfSourceStatusV1::Failed,
        created_at_ms: 10,
        updated_at_ms: 20,
        last_error: Some("download failed".to_owned()),
    };

    assert!(!hf_importer_pending(&source, None));
}

#[test]
fn authoritative_agent_runtime_receipt_for_run_prefers_latest_receipt() {
    use iroha_core::state::World;

    let request_commitment = Hash::new(b"ops-agent-request");
    let run = SoraAgentAutonomyRunRecordV1 {
        run_id: "ops_agent:autonomy:9".to_owned(),
        artifact_hash: "hash:artifact#1".to_owned(),
        provenance_hash: Some("hash:prov#1".to_owned()),
        budget_units: 25,
        run_label: "nightly".to_owned(),
        workflow_input_json: Some("{\"inputs\":\"nightly\"}".to_owned()),
        approved_process_generation: 1,
        request_commitment,
        approved_sequence: 9,
    };
    let service_name: Name = "hf_agent_service".parse().expect("valid service name");
    let handler_name: Name = "infer".parse().expect("valid handler name");
    let mut world = World::default();
    world.soracloud_runtime_receipts_mut_for_testing().insert(
        Hash::new(b"ops-agent-receipt-older"),
        SoraRuntimeReceiptV1 {
            schema_version: iroha_data_model::soracloud::SORA_RUNTIME_RECEIPT_VERSION_V1,
            receipt_id: Hash::new(b"ops-agent-receipt-older"),
            service_name: service_name.clone(),
            service_version: "hf.generated.v1".to_owned(),
            handler_name: handler_name.clone(),
            handler_class: SoraServiceHandlerClassV1::Query,
            request_commitment,
            result_commitment: Hash::new(b"ops-agent-result-older"),
            certified_by: SoraCertifiedResponsePolicyV1::AuditReceipt,
            emitted_sequence: 40,
            mailbox_message_id: None,
            journal_artifact_hash: None,
            checkpoint_artifact_hash: None,
            placement_id: None,
            selected_validator_account_id: None,
            selected_peer_id: None,
        },
    );
    world.soracloud_runtime_receipts_mut_for_testing().insert(
        Hash::new(b"ops-agent-receipt-newer"),
        SoraRuntimeReceiptV1 {
            schema_version: iroha_data_model::soracloud::SORA_RUNTIME_RECEIPT_VERSION_V1,
            receipt_id: Hash::new(b"ops-agent-receipt-newer"),
            service_name,
            service_version: "hf.generated.v1".to_owned(),
            handler_name,
            handler_class: SoraServiceHandlerClassV1::Query,
            request_commitment,
            result_commitment: Hash::new(b"ops-agent-result-newer"),
            certified_by: SoraCertifiedResponsePolicyV1::AuditReceipt,
            emitted_sequence: 41,
            mailbox_message_id: None,
            journal_artifact_hash: None,
            checkpoint_artifact_hash: None,
            placement_id: None,
            selected_validator_account_id: None,
            selected_peer_id: None,
        },
    );

    let world_view = world.view();
    let receipt = authoritative_agent_runtime_receipt_for_run(&world_view, &run)
        .expect("matching receipt should be resolved");
    assert_eq!(receipt.receipt_id, Hash::new(b"ops-agent-receipt-newer"));
    assert_eq!(receipt.emitted_sequence, 41);
    assert_eq!(
        receipt.result_commitment,
        Hash::new(b"ops-agent-result-newer")
    );
}
