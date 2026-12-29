#[test]
fn soracloud_fhe_stark_native_envelope_preflight_rejects_text_placeholders() {
    for (label, bytes) in [
        ("blank", b" \n\t".as_slice()),
        (
            "uppercase not-production marker",
            b"release wrapper NOT_PRODUCTION_READY native STARK envelope".as_slice(),
        ),
        (
            "underscore replacement marker",
            b"operator must replace_before_production before launch".as_slice(),
        ),
        (
            "replace-me handoff marker",
            b"release wrapper replace-me native STARK envelope".as_slice(),
        ),
        (
            "changeme handoff marker",
            b"release wrapper changeme native STARK envelope".as_slice(),
        ),
        (
            "stub handoff marker",
            b"release wrapper stub native STARK envelope".as_slice(),
        ),
        (
            "test-only handoff marker",
            b"release wrapper test-only native STARK envelope".as_slice(),
        ),
        (
            "your-* handoff marker",
            b"release wrapper your-proof native STARK envelope".as_slice(),
        ),
        (
            "separator-normalized replacement marker",
            b"release wrapper replace.before.production native STARK envelope".as_slice(),
        ),
        (
            "separator-normalized your-proof marker",
            b"release wrapper your.proof native STARK envelope".as_slice(),
        ),
        (
            "sample marker",
            b"sample native STARK envelope bytes for integration fixture".as_slice(),
        ),
        (
            "template marker",
            b"template native STARK envelope bytes for release tooling".as_slice(),
        ),
        (
            "example marker",
            b"example native STARK envelope bytes for release tooling".as_slice(),
        ),
    ] {
        let Err(err) = validate_soracloud_fhe_stark_native_envelope_bytes(
            "FHE full-bootstrap execution",
            bytes,
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
        ) else {
            panic!("{label} native STARK envelope bytes must fail");
        };
        assert_invalid_parameter_contains(err, "STARK native envelope bytes");
    }
    let mut binary_decorated_placeholder = Vec::from([0xff]);
    binary_decorated_placeholder
        .extend_from_slice(b"TODO pending native STARK envelope placeholder");
    binary_decorated_placeholder.push(0xfe);
    let Err(err) = validate_soracloud_fhe_stark_native_envelope_bytes(
        "FHE full-bootstrap execution",
        &binary_decorated_placeholder,
        SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
    ) else {
        panic!("binary-decorated placeholder native STARK envelope bytes must fail");
    };
    assert_invalid_parameter_contains(err, "placeholder");

    let binary_fragmented_placeholder = b"native verifier metadata\xffoperator your.proof payload";
    for (label, max_bytes) in [
        (
            "FHE full-bootstrap material",
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
        ),
        (
            "FHE full-bootstrap execution",
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
        ),
    ] {
        let Err(err) = validate_soracloud_fhe_stark_native_envelope_bytes(
            label,
            binary_fragmented_placeholder,
            max_bytes,
        ) else {
            panic!("{label} binary-fragmented placeholder native STARK envelope bytes must fail");
        };
        assert_invalid_parameter_contains(err, "placeholder");
    }

    let marker_split_placeholder = b"native verifier metadata operator your\xffproof payload";
    for (label, max_bytes) in [
        (
            "FHE full-bootstrap material",
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
        ),
        (
            "FHE full-bootstrap execution",
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
        ),
    ] {
        let Err(err) = validate_soracloud_fhe_stark_native_envelope_bytes(
            label,
            marker_split_placeholder,
            max_bytes,
        ) else {
            panic!("{label} binary-split placeholder native STARK envelope bytes must fail");
        };
        assert_invalid_parameter_contains(err, "placeholder");
    }
}

#[test]
fn projected_binding_state_total_bytes_rejects_inconsistent_or_overflowing_totals() {
    let binding_name: Name = "vault".parse().expect_value();

    assert_eq!(
        projected_binding_state_total_bytes(binding_name.as_ref(), 128, 32, 64).expect_value(),
        160
    );

    let err = projected_binding_state_total_bytes(binding_name.as_ref(), 16, 32, 1).expect_error();
    assert_invariant_contains(err, "state accounting is inconsistent");

    let err =
        projected_binding_state_total_bytes(binding_name.as_ref(), u64::MAX, 0, 1).expect_error();
    assert_invariant_contains(err, "state byte accounting overflow");
}

#[test]
fn fhe_input_admission_envelope_rejects_noncanonical_open_verify_shape() {
    let (service_name, binding_name) = portal_vault_names();
    let state_key = "/state/private/input-open-verify-shape";
    let payload = sample_fhe_payload(b"alice", b"seed-proof-open-verify-shape");
    let governance_tx_hash = Hash::new(b"gov-fhe-input-proof-open-verify-shape");
    let residual_bound =
        bfv_encrypted_zero_refresh_residual_multiple_bound(&ram_lfe_bfv_parameters_v1())
            .expect_value();
    let admission_proof = sample_fhe_input_admission_proof(
        &service_name,
        &binding_name,
        state_key,
        &payload,
        governance_tx_hash,
        residual_bound,
    );
    let envelope = proof_attachment_envelope(&admission_proof.proof).expect_value();
    let err = validate_soracloud_fhe_stark_native_envelope_bytes(
        "FHE input admission",
        b" \n\t",
        SORACLOUD_FHE_INPUT_ADMISSION_MAX_NATIVE_ENVELOPE_BYTES,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "blank");
    let err = validate_soracloud_fhe_stark_native_envelope_bytes(
        "FHE input admission",
        b"TODO pending native STARK envelope placeholder",
        SORACLOUD_FHE_INPUT_ADMISSION_MAX_NATIVE_ENVELOPE_BYTES,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "placeholder");

    let mut forged_helper_envelope_hash = admission_proof.proof.clone();
    forged_helper_envelope_hash.envelope_hash =
        Some(<[u8; Hash::LENGTH]>::from(Hash::new(b"forged-envelope")));
    let err = proof_attachment_envelope(&forged_helper_envelope_hash).expect_error();
    assert_invalid_parameter_contains(err, "envelope_hash must match proof bytes");

    let mut oversized_outer = admission_proof.proof.clone();
    oversized_outer.proof.bytes =
        vec![0xA5; SORACLOUD_FHE_INPUT_ADMISSION_MAX_OPEN_VERIFY_BYTES + 1];
    oversized_outer.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(
        &oversized_outer.proof.bytes,
    )));
    let err = proof_attachment_envelope(&oversized_outer).expect_error();
    assert_invalid_parameter_contains(err, "OpenVerifyEnvelope length");

    let mut missing_vk_commitment = admission_proof.proof.clone();
    missing_vk_commitment.vk_commitment = None;
    let err = validate_soracloud_fhe_input_admission_envelope(
        &missing_vk_commitment,
        &envelope,
        admission_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires vk_commitment");

    let mut forged_vk_commitment = admission_proof.proof.clone();
    forged_vk_commitment.vk_commitment = Some(<[u8; Hash::LENGTH]>::from(Hash::new(b"forged-vk")));
    let err = validate_soracloud_fhe_input_admission_envelope(
        &forged_vk_commitment,
        &envelope,
        admission_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "vk_commitment mismatch");

    let mut missing_envelope_hash = admission_proof.proof.clone();
    missing_envelope_hash.envelope_hash = None;
    let err = validate_soracloud_fhe_input_admission_envelope(
        &missing_envelope_hash,
        &envelope,
        admission_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires envelope_hash");

    let mut forged_envelope_hash = admission_proof.proof.clone();
    forged_envelope_hash.envelope_hash =
        Some(<[u8; Hash::LENGTH]>::from(Hash::new(b"forged-envelope")));
    let err = validate_soracloud_fhe_input_admission_envelope(
        &forged_envelope_hash,
        &envelope,
        admission_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "envelope_hash mismatch");

    let mut invalid_circuit_id = envelope.clone();
    invalid_circuit_id.circuit_id = "Soracloud/FHE/InputAdmission".to_owned();
    let err = validate_soracloud_fhe_input_admission_envelope(
        &admission_proof.proof,
        &invalid_circuit_id,
        admission_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "portable canonical identifier");

    let mut wrong_circuit_id = envelope.clone();
    wrong_circuit_id.circuit_id = "soracloud_fhe_input_admission_v2".to_owned();
    let err = validate_soracloud_fhe_input_admission_envelope(
        &admission_proof.proof,
        &wrong_circuit_id,
        admission_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "circuit id must be canonical v1");

    let mut oversized_circuit_id = envelope.clone();
    oversized_circuit_id.circuit_id = format!("{SORACLOUD_FHE_INPUT_ADMISSION_CIRCUIT_ID_V1}_x");
    let err = validate_soracloud_fhe_input_admission_envelope(
        &admission_proof.proof,
        &oversized_circuit_id,
        admission_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "circuit id length");

    let mut oversized_schema = envelope.clone();
    oversized_schema.public_inputs = SORACLOUD_FHE_INPUT_ADMISSION_PUBLIC_INPUTS_SCHEMA_V1.to_vec();
    oversized_schema.public_inputs.push(b'x');
    let err = validate_soracloud_fhe_input_admission_envelope(
        &admission_proof.proof,
        &oversized_schema,
        admission_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "public inputs length");

    let mut zero_vk_hash = envelope.clone();
    zero_vk_hash.vk_hash = [0; Hash::LENGTH];
    let err = validate_soracloud_fhe_input_admission_envelope(
        &admission_proof.proof,
        &zero_vk_hash,
        admission_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "verifier-key hash is zero");

    let mut empty_native_envelope = envelope.clone();
    let mut empty_native_open =
        norito::decode_from_bytes::<StarkFriOpenProofV1>(&empty_native_envelope.proof_bytes)
            .expect_value();
    empty_native_open.envelope_bytes.clear();
    empty_native_envelope.proof_bytes = norito::to_bytes(&empty_native_open).expect_value();
    let err = validate_soracloud_fhe_input_admission_envelope(
        &admission_proof.proof,
        &empty_native_envelope,
        admission_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "native envelope bytes");

    let mut all_zero_native_envelope = envelope.clone();
    let mut all_zero_native_open =
        norito::decode_from_bytes::<StarkFriOpenProofV1>(&all_zero_native_envelope.proof_bytes)
            .expect_value();
    all_zero_native_open.envelope_bytes = vec![0; 32];
    all_zero_native_envelope.proof_bytes = norito::to_bytes(&all_zero_native_open).expect_value();
    let err = validate_soracloud_fhe_input_admission_envelope(
        &admission_proof.proof,
        &all_zero_native_envelope,
        admission_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "all-zero");

    let mut oversized_wrapper = envelope.clone();
    oversized_wrapper.proof_bytes =
        vec![0xA5; SORACLOUD_FHE_INPUT_ADMISSION_MAX_STARK_WRAPPER_BYTES + 1];
    let err = validate_soracloud_fhe_input_admission_envelope(
        &admission_proof.proof,
        &oversized_wrapper,
        admission_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "proof bytes length");

    let mut oversized_native_envelope = envelope.clone();
    let mut oversized_native_open =
        norito::decode_from_bytes::<StarkFriOpenProofV1>(&oversized_native_envelope.proof_bytes)
            .expect_value();
    oversized_native_open.envelope_bytes =
        vec![0xA5; SORACLOUD_FHE_INPUT_ADMISSION_MAX_NATIVE_ENVELOPE_BYTES + 1];
    oversized_native_envelope.proof_bytes = norito::to_bytes(&oversized_native_open).expect_value();
    let err = validate_soracloud_fhe_input_admission_envelope(
        &admission_proof.proof,
        &oversized_native_envelope,
        admission_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "native envelope bytes length");

    let mut empty_inner_proof = envelope;
    empty_inner_proof.proof_bytes.clear();
    let err = validate_soracloud_fhe_input_admission_envelope(
        &admission_proof.proof,
        &empty_inner_proof,
        admission_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "proof bytes are empty");
}

#[test]
fn fhe_input_admission_envelope_rejects_public_input_shape_replay() {
    let (service_name, binding_name) = portal_vault_names();
    let state_key = "/state/private/input-public-input-shape-replay";
    let payload = sample_fhe_payload(b"alice", b"seed-proof-public-input-shape-replay");
    let governance_tx_hash = Hash::new(b"gov-fhe-input-proof-public-input-shape-replay");
    let residual_bound =
        bfv_encrypted_zero_refresh_residual_multiple_bound(&ram_lfe_bfv_parameters_v1())
            .expect_value();
    let admission_proof = sample_fhe_input_admission_proof(
        &service_name,
        &binding_name,
        state_key,
        &payload,
        governance_tx_hash,
        residual_bound,
    );
    let envelope = proof_attachment_envelope(&admission_proof.proof).expect_value();
    let statement = <[u8; Hash::LENGTH]>::from(admission_proof.statement_hash);
    let other_statement =
        <[u8; Hash::LENGTH]>::from(Hash::new(b"surplus-input-admission-public-input"));

    let assert_public_inputs_rejected =
        |label: &str, public_inputs: Vec<Vec<[u8; Hash::LENGTH]>>| {
            let mut replay_envelope = envelope.clone();
            let mut replay_open =
                norito::decode_from_bytes::<StarkFriOpenProofV1>(&replay_envelope.proof_bytes)
                    .expect_value();
            replay_open.public_inputs = public_inputs;
            replay_envelope.proof_bytes = norito::to_bytes(&replay_open).expect_value();
            let replay_attachment =
                sample_attachment_with_envelope(&admission_proof.proof, &replay_envelope);
            let err = validate_soracloud_fhe_input_admission_envelope(
                &replay_attachment,
                &replay_envelope,
                admission_proof.statement_hash,
            )
            .expect_err(label);
            assert_invalid_parameter_contains(err, "public inputs do not match statement hash");
        };
    assert_public_inputs_rejected(
        "input admission extra public-input row must fail before backend dispatch",
        vec![vec![statement], vec![other_statement]],
    );
    assert_public_inputs_rejected(
        "input admission extra public-input column must fail before backend dispatch",
        vec![vec![statement, other_statement]],
    );
    assert_public_inputs_rejected(
        "input admission duplicate public-input statement must fail before backend dispatch",
        vec![vec![statement], vec![statement]],
    );
}

#[test]
fn fhe_bootstrap_key_envelope_rejects_public_input_shape_replay() {
    let bootstrap_proof = sample_fhe_bootstrap_key_proof(
        Hash::new(b"bootstrap-public-input-shape-replay"),
        [0x52; Hash::LENGTH],
    );
    let envelope = bootstrap_key_proof_attachment_envelope(&bootstrap_proof.proof).expect_value();
    let statement = <[u8; Hash::LENGTH]>::from(bootstrap_proof.statement_hash);
    let other_statement =
        <[u8; Hash::LENGTH]>::from(Hash::new(b"surplus-bootstrap-key-public-input"));

    let assert_public_inputs_rejected =
        |label: &str, public_inputs: Vec<Vec<[u8; Hash::LENGTH]>>| {
            let mut replay_envelope = envelope.clone();
            let mut replay_open =
                norito::decode_from_bytes::<StarkFriOpenProofV1>(&replay_envelope.proof_bytes)
                    .expect_value();
            replay_open.public_inputs = public_inputs;
            replay_envelope.proof_bytes = norito::to_bytes(&replay_open).expect_value();
            let replay_attachment =
                sample_attachment_with_envelope(&bootstrap_proof.proof, &replay_envelope);
            let err = validate_soracloud_fhe_bootstrap_key_proof_envelope(
                &replay_attachment,
                &replay_envelope,
                bootstrap_proof.statement_hash,
            )
            .expect_err(label);
            assert_invalid_parameter_contains(err, "public inputs do not match statement hash");
        };
    assert_public_inputs_rejected(
        "bootstrap-key extra public-input row must fail before backend dispatch",
        vec![vec![statement], vec![other_statement]],
    );
    assert_public_inputs_rejected(
        "bootstrap-key extra public-input column must fail before backend dispatch",
        vec![vec![statement, other_statement]],
    );
    assert_public_inputs_rejected(
        "bootstrap-key duplicate public-input statement must fail before backend dispatch",
        vec![vec![statement], vec![statement]],
    );
}

#[test]
fn soracloud_fhe_proof_envelopes_reject_all_zero_native_stark_payloads() {
    fn envelope_with_native_bytes(
        mut envelope: OpenVerifyEnvelope,
        envelope_bytes: Vec<u8>,
    ) -> OpenVerifyEnvelope {
        let mut open =
            norito::decode_from_bytes::<StarkFriOpenProofV1>(&envelope.proof_bytes).expect_value();
        open.envelope_bytes = envelope_bytes;
        envelope.proof_bytes = norito::to_bytes(&open).expect_value();
        envelope
    }

    let (service_name, binding_name) = portal_vault_names();
    let state_key = "/state/private/all-zero-native-open-verify";
    let payload = sample_fhe_payload(b"alice", b"seed-proof-all-zero-native");
    let governance_tx_hash = Hash::new(b"gov-fhe-proof-all-zero-native");
    let residual_bound =
        bfv_encrypted_zero_refresh_residual_multiple_bound(&ram_lfe_bfv_parameters_v1())
            .expect_value();
    let input_proof = sample_fhe_input_admission_proof(
        &service_name,
        &binding_name,
        state_key,
        &payload,
        governance_tx_hash,
        residual_bound,
    );
    let input_envelope = proof_attachment_envelope(&input_proof.proof).expect_value();
    let input_zero_native = envelope_with_native_bytes(input_envelope, vec![0; 32]);
    let err = validate_soracloud_fhe_input_admission_envelope(
        &input_proof.proof,
        &input_zero_native,
        input_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "all-zero");

    let bootstrap_proof =
        sample_fhe_bootstrap_key_proof(Hash::new(b"bootstrap-all-zero-native"), [0x52; 32]);
    let bootstrap_envelope =
        bootstrap_key_proof_attachment_envelope(&bootstrap_proof.proof).expect_value();
    let bootstrap_zero_native = envelope_with_native_bytes(bootstrap_envelope, vec![0; 32]);
    let err = validate_soracloud_fhe_bootstrap_key_proof_envelope(
        &bootstrap_proof.proof,
        &bootstrap_zero_native,
        bootstrap_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "all-zero");

    let material_proof = sample_fhe_full_bootstrap_material_proof(
        Hash::new(b"material-all-zero-native"),
        [0x62; 32],
    );
    let material_envelope =
        full_bootstrap_material_proof_attachment_envelope(&material_proof.proof).expect_value();
    let material_zero_native = envelope_with_native_bytes(material_envelope, vec![0; 32]);
    let err = validate_soracloud_fhe_full_bootstrap_material_proof_envelope(
        &material_proof.proof,
        &material_zero_native,
        material_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "all-zero");

    let execution_proof = sample_fhe_full_bootstrap_execution_proof(
        Hash::new(b"execution-all-zero-native"),
        [0x63; 32],
    );
    let execution_envelope =
        full_bootstrap_execution_proof_attachment_envelope(&execution_proof.proof).expect_value();
    let execution_zero_native = envelope_with_native_bytes(execution_envelope, vec![0; 32]);
    let err = validate_soracloud_fhe_full_bootstrap_execution_proof_envelope(
        &execution_proof.proof,
        &execution_zero_native,
        execution_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "all-zero");
}

#[test]
fn soracloud_fhe_full_bootstrap_material_envelope_rejects_wrapper_drift() {
    let material_proof = sample_fhe_full_bootstrap_material_proof(
        Hash::new(b"material-wrapper-drift"),
        [0x62; Hash::LENGTH],
    );
    let envelope =
        full_bootstrap_material_proof_attachment_envelope(&material_proof.proof).expect_value();
    validate_soracloud_fhe_full_bootstrap_material_proof_envelope(
        &material_proof.proof,
        &envelope,
        material_proof.statement_hash,
    )
    .expect_value();

    let mut wrong_wrapper_version = envelope.clone();
    let mut wrong_version_open =
        norito::decode_from_bytes::<StarkFriOpenProofV1>(&wrong_wrapper_version.proof_bytes)
            .expect_value();
    wrong_version_open.version = wrong_version_open.version.saturating_add(1);
    wrong_wrapper_version.proof_bytes = norito::to_bytes(&wrong_version_open).expect_value();
    let wrong_wrapper_version_attachment =
        sample_attachment_with_envelope(&material_proof.proof, &wrong_wrapper_version);
    let err = validate_soracloud_fhe_full_bootstrap_material_proof_envelope(
        &wrong_wrapper_version_attachment,
        &wrong_wrapper_version,
        material_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "STARK public-input wrapper version");

    let statement = <[u8; Hash::LENGTH]>::from(material_proof.statement_hash);
    let other_statement = <[u8; Hash::LENGTH]>::from(Hash::new(b"surplus-material-public-input"));
    let assert_public_inputs_rejected =
        |label: &str, public_inputs: Vec<Vec<[u8; Hash::LENGTH]>>| {
            let mut wrong_public_inputs = envelope.clone();
            let mut wrong_inputs_open =
                norito::decode_from_bytes::<StarkFriOpenProofV1>(&wrong_public_inputs.proof_bytes)
                    .expect_value();
            wrong_inputs_open.public_inputs = public_inputs;
            wrong_public_inputs.proof_bytes = norito::to_bytes(&wrong_inputs_open).expect_value();
            let wrong_public_inputs_attachment =
                sample_attachment_with_envelope(&material_proof.proof, &wrong_public_inputs);
            let err = validate_soracloud_fhe_full_bootstrap_material_proof_envelope(
                &wrong_public_inputs_attachment,
                &wrong_public_inputs,
                material_proof.statement_hash,
            )
            .expect_err(label);
            assert_invalid_parameter_contains(err, "public inputs do not match statement hash");
        };
    assert_public_inputs_rejected(
        "material wrapper extra public-input row must fail before backend dispatch",
        vec![vec![statement], vec![other_statement]],
    );
    assert_public_inputs_rejected(
        "material wrapper extra public-input column must fail before backend dispatch",
        vec![vec![statement, other_statement]],
    );
    assert_public_inputs_rejected(
        "material wrapper duplicate public-input statement must fail before backend dispatch",
        vec![vec![statement], vec![statement]],
    );

    let mut wrong_outer_schema = envelope;
    wrong_outer_schema.public_inputs =
        b"soracloud:fhe-full-bootstrap-material:public-inputs:v2".to_vec();
    let wrong_outer_schema_attachment =
        sample_attachment_with_envelope(&material_proof.proof, &wrong_outer_schema);
    let err = validate_soracloud_fhe_full_bootstrap_material_proof_envelope(
        &wrong_outer_schema_attachment,
        &wrong_outer_schema,
        material_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "public-input schema mismatch");
}

#[test]
fn soracloud_fhe_full_bootstrap_execution_envelope_rejects_wrapper_drift() {
    let execution_proof = sample_fhe_full_bootstrap_execution_proof(
        Hash::new(b"execution-wrapper-drift"),
        [0x63; Hash::LENGTH],
    );
    let envelope =
        full_bootstrap_execution_proof_attachment_envelope(&execution_proof.proof).expect_value();
    validate_soracloud_fhe_full_bootstrap_execution_proof_envelope(
        &execution_proof.proof,
        &envelope,
        execution_proof.statement_hash,
    )
    .expect_value();

    let mut wrong_wrapper_version = envelope.clone();
    let mut wrong_version_open =
        norito::decode_from_bytes::<StarkFriOpenProofV1>(&wrong_wrapper_version.proof_bytes)
            .expect_value();
    wrong_version_open.version = wrong_version_open.version.saturating_add(1);
    wrong_wrapper_version.proof_bytes = norito::to_bytes(&wrong_version_open).expect_value();
    let wrong_wrapper_version_attachment =
        sample_attachment_with_envelope(&execution_proof.proof, &wrong_wrapper_version);
    let err = validate_soracloud_fhe_full_bootstrap_execution_proof_envelope(
        &wrong_wrapper_version_attachment,
        &wrong_wrapper_version,
        execution_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "STARK public-input wrapper version");

    let statement = <[u8; Hash::LENGTH]>::from(execution_proof.statement_hash);
    let other_statement = <[u8; Hash::LENGTH]>::from(Hash::new(b"surplus-execution-public-input"));
    let assert_public_inputs_rejected =
        |label: &str, public_inputs: Vec<Vec<[u8; Hash::LENGTH]>>| {
            let mut wrong_public_inputs = envelope.clone();
            let mut wrong_inputs_open =
                norito::decode_from_bytes::<StarkFriOpenProofV1>(&wrong_public_inputs.proof_bytes)
                    .expect_value();
            wrong_inputs_open.public_inputs = public_inputs;
            wrong_public_inputs.proof_bytes = norito::to_bytes(&wrong_inputs_open).expect_value();
            let wrong_public_inputs_attachment =
                sample_attachment_with_envelope(&execution_proof.proof, &wrong_public_inputs);
            let err = validate_soracloud_fhe_full_bootstrap_execution_proof_envelope(
                &wrong_public_inputs_attachment,
                &wrong_public_inputs,
                execution_proof.statement_hash,
            )
            .expect_err(label);
            assert_invalid_parameter_contains(err, "public inputs do not match statement hash");
        };
    assert_public_inputs_rejected(
        "execution wrapper extra public-input row must fail before backend dispatch",
        vec![vec![statement], vec![other_statement]],
    );
    assert_public_inputs_rejected(
        "execution wrapper extra public-input column must fail before backend dispatch",
        vec![vec![statement, other_statement]],
    );
    assert_public_inputs_rejected(
        "execution wrapper duplicate public-input statement must fail before backend dispatch",
        vec![vec![statement], vec![statement]],
    );

    let mut wrong_outer_schema = envelope;
    wrong_outer_schema.public_inputs =
        b"soracloud:fhe-full-bootstrap-execution:public-inputs:v2".to_vec();
    let wrong_outer_schema_attachment =
        sample_attachment_with_envelope(&execution_proof.proof, &wrong_outer_schema);
    let err = validate_soracloud_fhe_full_bootstrap_execution_proof_envelope(
        &wrong_outer_schema_attachment,
        &wrong_outer_schema,
        execution_proof.statement_hash,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "public-input schema mismatch");
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_execution_native_air_uses_crypto_domain_and_base_label() {
    let statement_hash = Hash::new(b"soracloud-full-bootstrap-execution-domain-contract");
    let params = soracloud_fhe_full_bootstrap_native_air_stark_params_v1(statement_hash);
    assert_eq!(
        params.domain_tag,
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_native_stark_air_domain_tag_v1(statement_hash,)
    );
    assert!(
        soracloud_fhe_full_bootstrap_native_air_transcript_label_is_allowed_v1(
            &soracloud_fhe_full_bootstrap_native_air_transcript_label_v1(0),
        )
    );
    for rejected_label in [
        soracloud_fhe_full_bootstrap_native_air_transcript_label_v1(1),
        soracloud_fhe_full_bootstrap_native_air_transcript_label_v1(
            FHE_FULL_BOOTSTRAP_NATIVE_AIR_QUERY_NONCE_LIMIT - 1,
        ),
        format!(
            "{}:0",
            iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_AIR_TRANSCRIPT_LABEL_V1
        ),
        "IROHA-BFV-FULL-BOOTSTRAP-AIR-V1:0".to_owned(),
        "IROHA-BFV-FULL-BOOTSTRAP-AIR-V1:01".to_owned(),
        "IROHA-BFV-FULL-BOOTSTRAP-AIR-V1:1024".to_owned(),
        "IROHA-BFV-FULL-BOOTSTRAP-AIR-V1:attempt".to_owned(),
        "IROHA-BFV-FULL-BOOTSTRAP-AIR-V0".to_owned(),
    ] {
        assert!(
            !soracloud_fhe_full_bootstrap_native_air_transcript_label_is_allowed_v1(
                &rejected_label,
            ),
            "noncanonical execution BFV-native AIR transcript label must be rejected: {rejected_label}"
        );
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_bfv_native_air_builder_binds_arithmetic_trace_rows() {
    let label = "FHE full-bootstrap execution proof";
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let prover_input_material = execution.prover_input_material();
    validate_bfv_full_bootstrap_arithmetic_trace_material_v1(
        &prover_input_material.arithmetic_trace_material,
    )
    .expect_value();
    validate_bfv_full_bootstrap_arithmetic_air_evaluation_material_for_trace_v1(
        &prover_input_material.arithmetic_trace_material,
        &prover_input_material.arithmetic_air_evaluation_material,
    )
    .expect_value();

    let statement_hash = prover_input_material.proof_input_material.statement_hash;
    let envelope_bytes =
        build_soracloud_fhe_full_bootstrap_execution_native_air_envelope_bytes_from_prover_input_material_v1(
            &prover_input_material,
        )
        .expect_value();
    let shared_envelope_bytes =
        crate::zk_stark::prove_stark_fri_bfv_full_bootstrap_air_envelope_bytes(
            &prover_input_material,
        )
        .expect_value();
    assert_eq!(
        envelope_bytes, shared_envelope_bytes,
        "Core release-prover path must use the shared BFV native AIR wrapper"
    );
    let native: crate::zk_stark::StarkVerifyEnvelopeV1 =
        norito::decode_from_bytes(&envelope_bytes).expect_value();
    let air = native.proof.air.as_ref().expect_value();
    assert!(
        soracloud_fhe_full_bootstrap_native_air_transcript_label_is_allowed_v1(
            &native.transcript_label,
        ),
        "BFV-native AIR envelope must use the canonical base transcript label"
    );
    assert_eq!(
        native.params.domain_tag,
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_native_stark_air_domain_tag_v1(statement_hash,),
        "BFV-native AIR envelope must use the canonical crypto statement-bound domain tag"
    );
    assert_eq!(
        air.public_digest,
        <[u8; Hash::LENGTH]>::from(statement_hash)
    );
    assert_eq!(
        native.proof.commits.roots.first().copied(),
        Some(air.composition_root),
        "FRI base root must commit the AIR evaluation composition vector"
    );
    assert_eq!(
        air.trace_width,
        prover_input_material.arithmetic_trace_material.row_width
    );
    for opening in &air.openings {
        let index = usize::try_from(opening.index).expect_value();
        assert_eq!(
            opening.row,
            prover_input_material.arithmetic_trace_material.rows[index]
        );
        assert_eq!(
            opening.next_row,
            prover_input_material.arithmetic_trace_material.rows[(index + 1)
                % usize::from(
                    prover_input_material
                        .arithmetic_trace_material
                        .padded_row_count,
                )]
        );
        assert_eq!(
            opening.composition_value,
            prover_input_material
                .arithmetic_air_evaluation_material
                .composition_values[index]
        );
    }

    let opening_indices = bfv_native_air_opening_indices(&native);
    let public_padding_context = Some(BfvFullBootstrapNativeAirPublicPaddingContext {
        slot_index: prover_input_material
            .proof_input_material
            .witness_material
            .slot_index,
        bound_mode: prover_input_material
            .proof_input_material
            .witness_material
            .bound_mode,
        trace_material_digest: prover_input_material.arithmetic_trace_material_digest,
        expected_trace_material_digest: Some(
            prover_input_material.arithmetic_trace_material_digest,
        ),
        expected_trace_rows: Some(prover_input_material.arithmetic_trace_material.rows.clone()),
        expected_composition_values: Some(
            prover_input_material
                .arithmetic_air_evaluation_material
                .composition_values
                .clone(),
        ),
    });
    let opened_rows = native
        .proof
        .air
        .as_ref()
        .expect_value()
        .openings
        .iter()
        .map(|opening| opening.row.clone())
        .collect::<Vec<_>>();
    let opened_next_rows = native
        .proof
        .air
        .as_ref()
        .expect_value()
        .openings
        .iter()
        .map(|opening| opening.next_row.clone())
        .collect::<Vec<_>>();
    iroha_crypto::fhe_bfv::validate_bfv_full_bootstrap_arithmetic_trace_transcript_public_padding_openings_v1(
        &opening_indices,
        &opened_rows,
        &opened_next_rows,
        statement_hash,
        prover_input_material.arithmetic_trace_material_digest,
        prover_input_material
            .proof_input_material
            .witness_material
            .slot_index,
        prover_input_material
            .proof_input_material
            .witness_material
            .bound_mode,
    )
    .expect_value();
    validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
        label,
        statement_hash,
        &native,
        public_padding_context.clone(),
    )
    .expect_value();
    validate_soracloud_fhe_full_bootstrap_execution_native_air_envelope_bytes_for_trace_material_v1(
        &envelope_bytes,
        &prover_input_material.arithmetic_trace_material,
        &prover_input_material.arithmetic_air_evaluation_material,
    )
    .expect_value();

    let mut trace_root_drift = native.clone();
    trace_root_drift
        .proof
        .air
        .as_mut()
        .expect_value()
        .trace_root = [0xBA; Hash::LENGTH];
    let trace_root_drift_bytes = norito::to_bytes(&trace_root_drift).expect_value();
    let err =
        validate_soracloud_fhe_full_bootstrap_execution_native_air_envelope_bytes_for_trace_material_v1(
            &trace_root_drift_bytes,
            &prover_input_material.arithmetic_trace_material,
            &prover_input_material.arithmetic_air_evaluation_material,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "trace root does not match governed arithmetic trace");

    let mut composition_root_drift = native.clone();
    let drifted_composition_root = [0xCB; Hash::LENGTH];
    composition_root_drift
        .proof
        .commits
        .roots
        .first_mut()
        .expect_value()
        .copy_from_slice(&drifted_composition_root);
    composition_root_drift
        .proof
        .air
        .as_mut()
        .expect_value()
        .composition_root = drifted_composition_root;
    let composition_root_drift_bytes = norito::to_bytes(&composition_root_drift).expect_value();
    let err =
        validate_soracloud_fhe_full_bootstrap_execution_native_air_envelope_bytes_for_trace_material_v1(
            &composition_root_drift_bytes,
            &prover_input_material.arithmetic_trace_material,
            &prover_input_material.arithmetic_air_evaluation_material,
        )
        .expect_error();
    assert_invalid_parameter_contains(
        err,
        "composition root does not match governed AIR evaluation",
    );

    let mut base_root_mismatch = native.clone();
    base_root_mismatch
        .proof
        .commits
        .roots
        .first_mut()
        .expect_value()
        .copy_from_slice(&[0xCC; Hash::LENGTH]);
    let base_root_mismatch_bytes = norito::to_bytes(&base_root_mismatch).expect_value();
    let err =
        validate_soracloud_fhe_full_bootstrap_execution_native_air_envelope_bytes_for_trace_material_v1(
            &base_root_mismatch_bytes,
            &prover_input_material.arithmetic_trace_material,
            &prover_input_material.arithmetic_air_evaluation_material,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "composition root mismatch");

    let mut auxiliary_composition_native = native.clone();
    attach_full_bootstrap_bfv_native_air_composition_values(&mut auxiliary_composition_native);
    let auxiliary_composition_envelope_bytes =
        norito::to_bytes(&auxiliary_composition_native).expect_value();
    let err =
        validate_soracloud_fhe_full_bootstrap_execution_native_air_envelope_bytes_for_trace_material_v1(
            &auxiliary_composition_envelope_bytes,
            &prover_input_material.arithmetic_trace_material,
            &prover_input_material.arithmetic_air_evaluation_material,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "auxiliary composition value commitments");

    let mut drifted_composition_native = native.clone();
    let drifted_composition_opening = drifted_composition_native
        .proof
        .air
        .as_mut()
        .expect_value()
        .openings
        .first_mut()
        .expect_value();
    drifted_composition_opening.composition_value =
        if drifted_composition_opening.composition_value == 0 {
            1
        } else {
            drifted_composition_opening.composition_value - 1
        };
    let drifted_composition_envelope_bytes =
        norito::to_bytes(&drifted_composition_native).expect_value();
    let err =
        validate_soracloud_fhe_full_bootstrap_execution_native_air_envelope_bytes_for_trace_material_v1(
            &drifted_composition_envelope_bytes,
            &prover_input_material.arithmetic_trace_material,
            &prover_input_material.arithmetic_air_evaluation_material,
        )
        .expect_error();
    assert_invalid_parameter_contains(
        err,
        "composition value does not match governed AIR evaluation",
    );

    let mut drifted_native = native.clone();
    let drifted_opening = drifted_native
        .proof
        .air
        .as_mut()
        .expect_value()
        .openings
        .first_mut()
        .expect_value();
    drifted_opening.row[9] = if drifted_opening.row[9] == 0 {
        1
    } else {
        drifted_opening.row[9] - 1
    };
    let drifted_envelope_bytes = norito::to_bytes(&drifted_native).expect_value();
    let err = validate_soracloud_fhe_full_bootstrap_execution_native_air_envelope_bytes_for_trace_material_v1(
        &drifted_envelope_bytes,
        &prover_input_material.arithmetic_trace_material,
        &prover_input_material.arithmetic_air_evaluation_material,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "public padding row does not match canonical row");

    let mut stale_row_path_native = native.clone();
    stale_row_path_native
        .proof
        .air
        .as_mut()
        .expect_value()
        .openings
        .first_mut()
        .expect_value()
        .row_path
        .siblings
        .first_mut()
        .expect_value()[0] ^= 1;
    let stale_row_path_envelope_bytes = norito::to_bytes(&stale_row_path_native).expect_value();
    let err =
        validate_soracloud_fhe_full_bootstrap_execution_native_air_envelope_bytes_for_trace_material_v1(
            &stale_row_path_envelope_bytes,
            &prover_input_material.arithmetic_trace_material,
            &prover_input_material.arithmetic_air_evaluation_material,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "Merkle commitment failed validation");

    let mut stale_first_fri_native = native.clone();
    let first_opening_index = stale_first_fri_native
        .proof
        .air
        .as_ref()
        .and_then(|air| air.openings.first())
        .map(|opening| opening.index)
        .expect_value();
    let first_decommit = stale_first_fri_native
        .proof
        .queries
        .first_mut()
        .and_then(|chain| chain.first_mut())
        .expect_value();
    if first_opening_index.is_multiple_of(2) {
        first_decommit.y0 = if first_decommit.y0 == 0 {
            1
        } else {
            first_decommit.y0 - 1
        };
    } else {
        first_decommit.y1 = if first_decommit.y1 == 0 {
            1
        } else {
            first_decommit.y1 - 1
        };
    }
    let stale_first_fri_envelope_bytes = norito::to_bytes(&stale_first_fri_native).expect_value();
    let err =
        validate_soracloud_fhe_full_bootstrap_execution_native_air_envelope_bytes_for_trace_material_v1(
            &stale_first_fri_envelope_bytes,
            &prover_input_material.arithmetic_trace_material,
            &prover_input_material.arithmetic_air_evaluation_material,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "FRI query shape failed validation");
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_bfv_native_air_boundary_rejects_private_row_openings() {
    let label = "FHE full-bootstrap execution proof";
    let (statement_hash, native) =
        sample_safe_full_bootstrap_bfv_native_air_envelope(b"full-bootstrap-bfv-air-boundary");
    let public_padding_context = Some(
        sample_full_bootstrap_bfv_native_air_public_padding_context_for_statement(
            statement_hash,
            &native,
        ),
    );
    validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
        label,
        statement_hash,
        &native,
        public_padding_context.clone(),
    )
    .expect_value();

    let assert_native_rejected = |mutate: fn(&mut crate::zk_stark::StarkVerifyEnvelopeV1),
                                  expected: &str| {
        let mut candidate = native.clone();
        mutate(&mut candidate);
        let err = validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
            label,
            statement_hash,
            &candidate,
            public_padding_context.clone(),
        )
        .expect_error();
        assert_invalid_parameter_contains(err, expected);
    };
    let assert_trace_digest_rejected = |digest: Hash, expected: &str| {
        let mut context = public_padding_context.clone().expect_value();
        context.trace_material_digest = digest;
        context.expected_trace_material_digest = Some(digest);
        let err = validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
            label,
            statement_hash,
            &native,
            Some(context),
        )
        .expect_error();
        assert_invalid_parameter_contains(err, expected);
    };

    let mut missing_trace_digest_context = public_padding_context.clone().expect_value();
    missing_trace_digest_context.expected_trace_material_digest = None;
    let err = validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
        label,
        statement_hash,
        &native,
        Some(missing_trace_digest_context),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "governed trace material digest is required");

    let err = validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
        label,
        Hash::prehashed([0_u8; Hash::LENGTH]),
        &native,
        public_padding_context.clone(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "statement hash must not be zero");

    assert_trace_digest_rejected(
        Hash::prehashed([0_u8; Hash::LENGTH]),
        "transcript public-padding openings",
    );
    for preimage in [
        b"pending BFV full-bootstrap execution witness digest".to_vec(),
        [
            b" \n\t".as_slice(),
            b"full-bootstrap material before placeholder: ".as_slice(),
            b"pending BFV full-bootstrap execution witness digest".as_slice(),
        ]
        .concat(),
    ] {
        assert_trace_digest_rejected(Hash::new(preimage), "transcript public-padding openings");
    }
    let binary_placeholder = [
        b"\xff".as_slice(),
        b"pending BFV full-bootstrap execution witness digest".as_slice(),
    ]
    .concat();
    let delayed_binary_placeholder = [
        b"full-bootstrap material before placeholder: ".as_slice(),
        binary_placeholder.as_slice(),
    ]
    .concat();
    let leading_delayed_binary_placeholder =
        [b" \n\t".as_slice(), delayed_binary_placeholder.as_slice()].concat();
    for preimage in [
        binary_placeholder,
        delayed_binary_placeholder,
        leading_delayed_binary_placeholder,
    ] {
        assert_trace_digest_rejected(Hash::new(preimage), "placeholder");
    }
    for separator_spelled in [
        b"p-e-n-d-i-n-g BFV full-bootstrap execution witness digest".as_slice(),
        b"p.e.n.d.i.n.g BFV full-bootstrap execution witness digest".as_slice(),
        b"p_e_n_d_i_n_g BFV full-bootstrap execution witness digest".as_slice(),
    ] {
        for preimage in [
            separator_spelled.to_vec(),
            [
                b" \n\t".as_slice(),
                b"full-bootstrap material before placeholder: ".as_slice(),
                separator_spelled,
            ]
            .concat(),
        ] {
            assert_trace_digest_rejected(Hash::new(preimage), "placeholder");
        }
    }

    assert_native_rejected(
        |candidate| candidate.proof.air = None,
        "requires native BFV AIR section",
    );
    assert_native_rejected(
        |candidate| {
            let air = candidate.proof.air.as_mut().expect_value();
            air.circuit_id = "iroha_unrelated_air_v1".to_owned();
            air.trace_width = air.trace_width.saturating_add(1);
        },
        "native BFV AIR circuit id mismatch",
    );

    let (private_statement_hash, private_native) =
        sample_private_full_bootstrap_bfv_native_air_envelope(
            b"full-bootstrap-bfv-air-private-boundary",
        );
    let private_public_padding_context = Some(
        sample_full_bootstrap_bfv_native_air_public_padding_context_for_statement(
            private_statement_hash,
            &private_native,
        ),
    );
    let err = validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
        label,
        private_statement_hash,
        &private_native,
        private_public_padding_context,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "transcript public-padding openings");

    assert_native_rejected(
        |candidate| {
            let openings = &mut candidate.proof.air.as_mut().expect_value().openings;
            let replay_index = openings.first().expect_value().index;
            openings.get_mut(1).expect_value().index = replay_index;
        },
        "duplicated",
    );

    let (duplicate_statement_hash, duplicate_native) =
        sample_duplicate_public_full_bootstrap_bfv_native_air_envelope(
            b"full-bootstrap-bfv-air-duplicate-public-boundary",
        );
    let duplicate_public_padding_context = Some(
        sample_full_bootstrap_bfv_native_air_public_padding_context_for_statement(
            duplicate_statement_hash,
            &duplicate_native,
        ),
    );
    let err = validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
        label,
        duplicate_statement_hash,
        &duplicate_native,
        duplicate_public_padding_context,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "duplicated");

    assert_native_rejected(
        |candidate| {
            retarget_full_bootstrap_bfv_native_air_opening(
                candidate
                    .proof
                    .air
                    .as_mut()
                    .expect_value()
                    .openings
                    .first_mut()
                    .expect_value(),
                0,
            );
        },
        "transcript public-padding openings",
    );
    assert_native_rejected(
        |candidate| {
            retarget_full_bootstrap_bfv_native_air_opening(
                candidate
                    .proof
                    .air
                    .as_mut()
                    .expect_value()
                    .openings
                    .first_mut()
                    .expect_value(),
                (1_u32
                    << u32::from(
                        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_N_LOG2_V1,
                    ))
                    - 1,
            );
        },
        "transcript public-padding openings",
    );

    let mut public_index_replay = native.clone();
    let sampled_first_index = public_index_replay
        .proof
        .air
        .as_ref()
        .expect_value()
        .openings
        .first()
        .expect_value()
        .index;
    let mut replay_index =
        u32::from(iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_PRIVATE_ROW_COUNT_V1)
            + 8;
    if replay_index == sampled_first_index {
        replay_index += 1;
    }
    retarget_full_bootstrap_bfv_native_air_opening(
        public_index_replay
            .proof
            .air
            .as_mut()
            .expect_value()
            .openings
            .first_mut()
            .expect_value(),
        replay_index,
    );
    let err = validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
        label,
        statement_hash,
        &public_index_replay,
        public_padding_context.clone(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "transcript public-padding openings");

    assert_native_rejected(
        |candidate| candidate.params.queries = candidate.params.queries.saturating_sub(1),
        "query count mismatch",
    );
    let version_mutations: [fn(&mut crate::zk_stark::StarkVerifyEnvelopeV1); 4] = [
        |candidate| {
            candidate.params.version = 0;
        },
        |candidate| candidate.proof.version = 0,
        |candidate| candidate.proof.commits.version = 0,
        |candidate| candidate.proof.air.as_mut().expect_value().version = 0,
    ];
    for mutate in version_mutations {
        assert_native_rejected(mutate, "must use STARK/FRI v1");
    }
    let transcript_mutations: [fn(&mut crate::zk_stark::StarkVerifyEnvelopeV1); 2] = [
        |candidate| {
            candidate.transcript_label = "IROHA-BFV-FULL-BOOTSTRAP-AIR-V0".to_owned();
        },
        |candidate| {
            candidate.transcript_label =
                soracloud_fhe_full_bootstrap_native_air_transcript_label_v1(1);
        },
    ];
    for mutate in transcript_mutations {
        assert_native_rejected(mutate, "transcript label mismatch");
    }
    assert_native_rejected(
        |candidate| {
            candidate.params.domain_tag =
                iroha_crypto::fhe_bfv::bfv_full_bootstrap_native_stark_air_domain_tag_v1(
                    Hash::new(b"stale-full-bootstrap-bfv-air-domain-tag"),
                );
        },
        "domain tag mismatch",
    );
    assert_native_rejected(
        |candidate| {
            candidate.proof.air.as_mut().expect_value().public_digest = [0xA8; Hash::LENGTH];
        },
        "public digest mismatch",
    );
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_bfv_native_air_boundary_rejects_governed_trace_opening_drift() {
    let label = "FHE full-bootstrap execution proof";
    let (statement_hash, native) = sample_safe_full_bootstrap_bfv_native_air_envelope(
        b"full-bootstrap-bfv-air-governed-trace",
    );
    let public_padding_context = Some(
        sample_full_bootstrap_bfv_native_air_public_padding_context_for_statement(
            statement_hash,
            &native,
        ),
    );
    validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
        label,
        statement_hash,
        &native,
        public_padding_context.clone(),
    )
    .expect_value();

    let mut missing_trace_rows_context = public_padding_context.clone().expect_value();
    missing_trace_rows_context.expected_trace_rows = None;
    let err = validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
        label,
        statement_hash,
        &native,
        Some(missing_trace_rows_context),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "governed trace rows are required");

    let mut missing_composition_values_context = public_padding_context.clone().expect_value();
    missing_composition_values_context.expected_composition_values = None;
    let err = validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
        label,
        statement_hash,
        &native,
        Some(missing_composition_values_context),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "governed composition values are required");

    let mut stale_row = native.clone();
    stale_row
        .proof
        .air
        .as_mut()
        .expect_value()
        .openings
        .first_mut()
        .expect_value()
        .row[1] += 1;
    let err = validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
        label,
        statement_hash,
        &stale_row,
        public_padding_context.clone(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "transcript public-padding openings");

    let mut stale_composition = native;
    stale_composition
        .proof
        .air
        .as_mut()
        .expect_value()
        .openings
        .first_mut()
        .expect_value()
        .composition_value = 1;
    let err = validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
        label,
        statement_hash,
        &stale_composition,
        public_padding_context,
    )
    .expect_error();
    assert_invalid_parameter_contains(
        err,
        "composition value does not match governed AIR evaluation",
    );
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_bfv_native_air_boundary_rejects_malformed_opening_shapes() {
    let label = "FHE full-bootstrap execution proof";
    let (statement_hash, native) =
        sample_safe_full_bootstrap_bfv_native_air_envelope(b"full-bootstrap-bfv-air-opening-shape");
    let (expected_trace_rows, expected_composition_values) =
        expected_full_bootstrap_bfv_native_air_material(statement_hash, &native.params);
    let public_padding_context = Some(BfvFullBootstrapNativeAirPublicPaddingContext {
        slot_index: 0,
        bound_mode: BfvFullBootstrapExecutionProofBoundModeV1::ExactResidualMultiple,
        trace_material_digest: sample_full_bootstrap_bfv_native_air_trace_material_digest(),
        expected_trace_material_digest: Some(
            sample_full_bootstrap_bfv_native_air_trace_material_digest(),
        ),
        expected_trace_rows: Some(expected_trace_rows),
        expected_composition_values: Some(expected_composition_values),
    });
    validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
        label,
        statement_hash,
        &native,
        public_padding_context.clone(),
    )
    .expect_value();

    let assert_native_rejected = |mutate: fn(&mut crate::zk_stark::StarkVerifyEnvelopeV1),
                                  expected: &str| {
        let mut candidate = native.clone();
        mutate(&mut candidate);
        let err = validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
            label,
            statement_hash,
            &candidate,
            public_padding_context.clone(),
        )
        .expect_error();
        assert_invalid_parameter_contains(err, expected);
    };
    let assert_opening_rejected = |mutate: fn(&mut crate::zk_stark::StarkAirOpeningV1),
                                   expected: &str| {
        let mut candidate = native.clone();
        mutate(
            candidate
                .proof
                .air
                .as_mut()
                .expect_value()
                .openings
                .first_mut()
                .expect_value(),
        );
        let err = validate_soracloud_fhe_full_bootstrap_bfv_native_air_boundary(
            label,
            statement_hash,
            &candidate,
            public_padding_context.clone(),
        )
        .expect_error();
        assert_invalid_parameter_contains(err, expected);
    };

    assert_opening_rejected(
        |opening| {
            opening.row.pop();
        },
        "transcript public-padding openings",
    );
    assert_opening_rejected(
        |opening| opening.next_row.push(0),
        "transcript public-padding openings",
    );
    assert_opening_rejected(
        |opening| {
            opening.row[0] =
                iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_GOLDILOCKS_MODULUS_V1;
        },
        "transcript public-padding openings",
    );
    assert_opening_rejected(
        |opening| {
            opening.composition_value =
                iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_GOLDILOCKS_MODULUS_V1;
        },
        "composition field element",
    );
    assert_opening_rejected(
        |opening| opening.composition_value = 1,
        "composition value does not match governed AIR",
    );

    assert_native_rejected(
        |candidate| candidate.proof.commits.roots.clear(),
        "commitment root count mismatch",
    );
    assert_native_rejected(
        |candidate| candidate.proof.commits.roots[0] = [0; Hash::LENGTH],
        "commitment roots must not be all-zero",
    );
    assert_native_rejected(
        |candidate| candidate.proof.commits.roots.push([0xC8; Hash::LENGTH]),
        "FRI query shape failed validation",
    );
    assert_native_rejected(
        |candidate| {
            candidate
                .proof
                .queries
                .first_mut()
                .expect_value()
                .pop()
                .expect_value();
        },
        "FRI query chain length mismatch",
    );
    assert_native_rejected(
        |candidate| {
            candidate.proof.queries[0][0].path_y0.dirs[0] ^= 1;
        },
        "FRI query Merkle path index mismatch",
    );
    assert_native_rejected(
        |candidate| {
            candidate.proof.queries[0][0]
                .path_y0
                .siblings
                .first_mut()
                .expect_value()[0] ^= 1;
        },
        "FRI query Merkle root mismatch",
    );
    assert_native_rejected(
        |candidate| {
            candidate.proof.queries[0][0]
                .path_z
                .siblings
                .first_mut()
                .expect_value()[0] ^= 1;
        },
        "FRI query folded Merkle root mismatch",
    );
    assert_native_rejected(
        |candidate| {
            candidate.proof.queries[0][0].z = candidate.proof.queries[0][0].z.saturating_add(1);
        },
        "FRI query fold relation mismatch",
    );
    assert_native_rejected(
        |candidate| {
            candidate.proof.air.as_mut().expect_value().trace_root = [0; Hash::LENGTH];
        },
        "trace root must not be all-zero",
    );
    assert_native_rejected(
        |candidate| {
            candidate.proof.air.as_mut().expect_value().composition_root = [0; Hash::LENGTH];
        },
        "composition root must not be all-zero",
    );
    assert_native_rejected(
        attach_full_bootstrap_bfv_native_air_composition_values,
        "auxiliary composition value commitments",
    );

    assert_opening_rejected(
        |opening| opening.row[3] = opening.row[3].saturating_add(1),
        "transcript public-padding openings",
    );
    assert_opening_rejected(
        |opening| opening.next_row[5] = opening.next_row[5].saturating_add(1),
        "transcript public-padding openings",
    );
    assert_opening_rejected(
        |opening| {
            opening.row_path.siblings.pop();
        },
        "row Merkle path depth mismatch",
    );
    assert_opening_rejected(
        |opening| opening.next_row_path.dirs.clear(),
        "next-row Merkle path direction byte count mismatch",
    );
    assert_opening_rejected(
        |opening| *opening.composition_path.dirs.last_mut().expect_value() |= 0b0000_0100,
        "direction padding bits",
    );
    assert_opening_rejected(
        |opening| opening.row_path.siblings.first_mut().expect_value()[0] ^= 1,
        "row Merkle root mismatch",
    );
    assert_opening_rejected(
        |opening| {
            opening.next_row_path.siblings.first_mut().expect_value()[0] ^= 1;
        },
        "next-row Merkle root mismatch",
    );
    assert_opening_rejected(
        |opening| {
            opening.composition_path.siblings.first_mut().expect_value()[0] ^= 1;
        },
        "composition Merkle root mismatch",
    );
    assert_opening_rejected(
        |opening| opening.row_path.dirs[0] ^= 1,
        "row Merkle path index mismatch",
    );
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_execution_bfv_native_air_rejects_wrapper_statement_retarget() {
    let label = "FHE full-bootstrap execution proof";
    let (statement_hash, native) = sample_safe_full_bootstrap_bfv_native_air_envelope(
        b"full-bootstrap-execution-bfv-wrapper-retarget-source",
    );
    let (retargeted_statement_hash, retargeted_native) =
        sample_safe_full_bootstrap_bfv_native_air_envelope(
            b"full-bootstrap-execution-bfv-wrapper-retarget-target",
        );
    assert_ne!(
        statement_hash, retargeted_statement_hash,
        "sample statements must exercise a real retarget"
    );

    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let guardrails = crate::zk::ZkVerifyGuardrails {
        halo2_enabled: true,
        halo2_max_envelope_bytes: usize::MAX,
        halo2_max_proof_bytes: usize::MAX,
        stark_enabled: true,
        stark_max_envelope_bytes: usize::MAX,
        stark_max_proof_bytes: usize::MAX,
    };
    let proof_bytes_len =
        |envelope: &OpenVerifyEnvelope| norito::to_bytes(envelope).expect_value().len();

    let source_proof =
        sample_full_bootstrap_execution_bfv_native_air_proof(statement_hash, &native, &vk_box);
    let source_envelope =
        full_bootstrap_execution_proof_attachment_envelope(&source_proof.proof).expect_value();
    let source_public_padding_context = Some(
        sample_full_bootstrap_bfv_native_air_public_padding_context_for_statement(
            statement_hash,
            &native,
        ),
    );
    let source_verified = verify_soracloud_fhe_full_bootstrap_arithmetic_stark_air(
        label,
        FHE_INPUT_ADMISSION_BACKEND,
        &source_envelope,
        statement_hash,
        source_public_padding_context,
        guardrails,
        proof_bytes_len(&source_envelope),
    )
    .expect_value();
    assert!(source_verified);

    let retargeted_proof = sample_full_bootstrap_execution_bfv_native_air_proof(
        retargeted_statement_hash,
        &native,
        &vk_box,
    );
    let retargeted_envelope =
        full_bootstrap_execution_proof_attachment_envelope(&retargeted_proof.proof).expect_value();
    validate_soracloud_fhe_full_bootstrap_execution_proof_envelope(
        &retargeted_proof.proof,
        &retargeted_envelope,
        retargeted_statement_hash,
    )
    .expect_value();
    let retargeted_public_padding_context = Some(
        sample_full_bootstrap_bfv_native_air_public_padding_context_for_statement(
            retargeted_statement_hash,
            &retargeted_native,
        ),
    );
    let err = verify_soracloud_fhe_full_bootstrap_arithmetic_stark_air(
        label,
        FHE_INPUT_ADMISSION_BACKEND,
        &retargeted_envelope,
        retargeted_statement_hash,
        retargeted_public_padding_context,
        guardrails,
        proof_bytes_len(&retargeted_envelope),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "domain tag mismatch");
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_bfv_native_air_boundary_runs_before_dedicated_verifier_error() {
    let label = "FHE full-bootstrap execution proof";
    let (statement_hash, safe_native) = sample_safe_full_bootstrap_bfv_native_air_envelope(
        b"full-bootstrap-bfv-air-rejection-boundary",
    );

    let envelope_from_native = |native: &crate::zk_stark::StarkVerifyEnvelopeV1| {
        let open = StarkFriOpenProofV1 {
            version: 1,
            public_inputs: vec![vec![<[u8; Hash::LENGTH]>::from(statement_hash)]],
            envelope_bytes: norito::to_bytes(native).expect_value(),
        };
        OpenVerifyEnvelope::new(
            BackendTag::Stark,
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            [0xD8; Hash::LENGTH],
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_PUBLIC_INPUTS_SCHEMA_V1.to_vec(),
            norito::to_bytes(&open).expect_value(),
        )
    };

    let public_padding_context = Some(
        sample_full_bootstrap_bfv_native_air_public_padding_context_for_statement(
            statement_hash,
            &safe_native,
        ),
    );
    let test_guardrails = crate::zk::ZkVerifyGuardrails {
        halo2_enabled: true,
        halo2_max_envelope_bytes: usize::MAX,
        halo2_max_proof_bytes: usize::MAX,
        stark_enabled: true,
        stark_max_envelope_bytes: usize::MAX,
        stark_max_proof_bytes: usize::MAX,
    };
    let proof_bytes_len =
        |envelope: &OpenVerifyEnvelope| norito::to_bytes(envelope).expect_value().len();
    let safe_envelope = envelope_from_native(&safe_native);
    let bfv_native_verified = verify_soracloud_fhe_full_bootstrap_arithmetic_stark_air(
        label,
        FHE_INPUT_ADMISSION_BACKEND,
        &safe_envelope,
        statement_hash,
        public_padding_context.clone(),
        test_guardrails,
        proof_bytes_len(&safe_envelope),
    )
    .expect_value();
    assert!(bfv_native_verified);

    let mut non_stark_envelope = safe_envelope.clone();
    non_stark_envelope.backend = BackendTag::Halo2IpaPasta;
    let err = verify_soracloud_fhe_full_bootstrap_arithmetic_stark_air(
        label,
        FHE_INPUT_ADMISSION_BACKEND,
        &non_stark_envelope,
        statement_hash,
        public_padding_context.clone(),
        test_guardrails,
        proof_bytes_len(&non_stark_envelope),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "must declare STARK backend");

    let mut stale_trace_digest_context = public_padding_context.clone().expect_value();
    stale_trace_digest_context.expected_trace_material_digest = Some(Hash::new(
        b"stale governed BFV native AIR trace material digest",
    ));
    let err = verify_soracloud_fhe_full_bootstrap_arithmetic_stark_air(
        label,
        FHE_INPUT_ADMISSION_BACKEND,
        &safe_envelope,
        statement_hash,
        Some(stale_trace_digest_context),
        test_guardrails,
        proof_bytes_len(&safe_envelope),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "trace material digest mismatch");

    let mut private_native = safe_native;
    let opening = private_native
        .proof
        .air
        .as_mut()
        .expect_value()
        .openings
        .first_mut()
        .expect_value();
    retarget_full_bootstrap_bfv_native_air_opening(opening, 0);
    let private_envelope = envelope_from_native(&private_native);
    let err = verify_soracloud_fhe_full_bootstrap_arithmetic_stark_air(
        label,
        FHE_INPUT_ADMISSION_BACKEND,
        &private_envelope,
        statement_hash,
        public_padding_context.clone(),
        test_guardrails,
        proof_bytes_len(&private_envelope),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "transcript public-padding openings");
}

#[test]
fn fhe_input_admission_proof_binds_actual_payload_metadata() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let (service_name, binding_name) = portal_vault_names();
    let state_key = "/state/private/input-payload-binding";
    let payload = sample_fhe_payload(b"alice", b"seed-proof-payload-binding");
    let payload_size = u64::try_from(payload.len()).expect_value();
    let payload_commitment = Hash::new(&payload);
    let governance_tx_hash = Hash::new(b"gov-fhe-input-proof-payload-binding");
    let residual_bound =
        bfv_encrypted_zero_refresh_residual_multiple_bound(&ram_lfe_bfv_parameters_v1())
            .expect_value();
    let admission_proof = sample_fhe_input_admission_proof(
        &service_name,
        &binding_name,
        state_key,
        &payload,
        governance_tx_hash,
        residual_bound,
    );

    let err = verify_soracloud_fhe_input_admission_proof(
        &mut stx,
        &service_name,
        &binding_name,
        state_key,
        SoraStateMutationOperationV1::Upsert,
        Some(payload_size + 1),
        Some(&payload),
        Some(payload_commitment),
        SoraStateEncryptionV1::FheCiphertext,
        governance_tx_hash,
        Some(&admission_proof),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "value_size_bytes");

    let err = verify_soracloud_fhe_input_admission_proof(
        &mut stx,
        &service_name,
        &binding_name,
        state_key,
        SoraStateMutationOperationV1::Upsert,
        Some(payload_size),
        Some(&payload),
        Some(Hash::new(b"forged-payload-commitment")),
        SoraStateEncryptionV1::FheCiphertext,
        governance_tx_hash,
        Some(&admission_proof),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "payload commitment mismatch");

    let mut bound_value_replay = admission_proof.clone();
    bound_value_replay.residual_multiple_bound = bound_value_replay
        .residual_multiple_bound
        .checked_add(1)
        .expect_value();
    let err = verify_soracloud_fhe_input_admission_proof(
        &mut stx,
        &service_name,
        &binding_name,
        state_key,
        SoraStateMutationOperationV1::Upsert,
        Some(payload_size),
        Some(&payload),
        Some(payload_commitment),
        SoraStateEncryptionV1::FheCiphertext,
        governance_tx_hash,
        Some(&bound_value_replay),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "ciphertext proof statement digest mismatch");

    let mut bound_mode_replay = admission_proof.clone();
    bound_mode_replay.bound_mode = BfvCiphertextBoundModeV1::BoundedNoise;
    let err = verify_soracloud_fhe_input_admission_proof(
        &mut stx,
        &service_name,
        &binding_name,
        state_key,
        SoraStateMutationOperationV1::Upsert,
        Some(payload_size),
        Some(&payload),
        Some(payload_commitment),
        SoraStateEncryptionV1::FheCiphertext,
        governance_tx_hash,
        Some(&bound_mode_replay),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "ciphertext proof statement digest mismatch");

    let mut ciphertext_statement_replay = admission_proof.clone();
    ciphertext_statement_replay.ciphertext_proof_statement_digests[0] =
        Hash::new(b"forged-ciphertext-statement-digest");
    let err = verify_soracloud_fhe_input_admission_proof(
        &mut stx,
        &service_name,
        &binding_name,
        state_key,
        SoraStateMutationOperationV1::Upsert,
        Some(payload_size),
        Some(&payload),
        Some(payload_commitment),
        SoraStateEncryptionV1::FheCiphertext,
        governance_tx_hash,
        Some(&ciphertext_statement_replay),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "ciphertext proof statement digest mismatch");

    let (_, forged_public_key, _) = keygen_from_seed(
        &ram_lfe_bfv_parameters_v1(),
        b"forged-input-admission-public-key",
    )
    .expect_value();
    let mut public_key_replay = admission_proof.clone();
    public_key_replay.public_key = Some(forged_public_key);
    let err = verify_soracloud_fhe_input_admission_proof(
        &mut stx,
        &service_name,
        &binding_name,
        state_key,
        SoraStateMutationOperationV1::Upsert,
        Some(payload_size),
        Some(&payload),
        Some(payload_commitment),
        SoraStateEncryptionV1::FheCiphertext,
        governance_tx_hash,
        Some(&public_key_replay),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "ciphertext proof statement digest mismatch");

    let mut malformed_proof = admission_proof.clone();
    malformed_proof.proof.proof.bytes = vec![0xA5];
    malformed_proof.proof.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(
        &malformed_proof.proof.proof.bytes,
    )));

    let err = verify_soracloud_fhe_input_admission_proof(
        &mut stx,
        &service_name,
        &binding_name,
        state_key,
        SoraStateMutationOperationV1::Upsert,
        Some(payload_size + 1),
        Some(&payload),
        Some(payload_commitment),
        SoraStateEncryptionV1::FheCiphertext,
        governance_tx_hash,
        Some(&malformed_proof),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "value_size_bytes");

    let err = verify_soracloud_fhe_input_admission_proof(
        &mut stx,
        &service_name,
        &binding_name,
        state_key,
        SoraStateMutationOperationV1::Upsert,
        Some(payload_size),
        Some(&payload),
        Some(Hash::new(b"forged-payload-commitment")),
        SoraStateEncryptionV1::FheCiphertext,
        governance_tx_hash,
        Some(&malformed_proof),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "payload commitment mismatch");

    Ok(())
}

#[test]
fn fhe_input_admission_bounded_proof_rejects_exact_mode_replay() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let (service_name, binding_name) = portal_vault_names();
    let state_key = "/state/private/input-bounded-mode-replay";
    let governance_tx_hash = Hash::new(b"gov-fhe-input-proof-bounded-mode-replay");
    let params = ram_lfe_bfv_parameters_v1();
    let (_secret_key, public_key, _evaluation_keys, _transcript, _refresh_digest) =
        sample_registered_bounded_noise_bfv_material();
    let payload = sample_bounded_noise_fhe_payload(&public_key, &[23, 29], "bounded-mode-replay");
    let payload_size = u64::try_from(payload.len()).expect_value();
    let payload_commitment = Hash::new(&payload);
    let residual_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).expect_value();
    let admission_proof = sample_fhe_input_admission_proof_with_public_key_and_bound_mode(
        &service_name,
        &binding_name,
        state_key,
        &payload,
        governance_tx_hash,
        residual_bound,
        &public_key,
        BfvCiphertextBoundModeV1::BoundedNoise,
    );

    let mut exact_mode_replay = admission_proof.clone();
    exact_mode_replay.bound_mode = BfvCiphertextBoundModeV1::ExactResidualMultiple;
    let err = verify_soracloud_fhe_input_admission_proof(
        &mut stx,
        &service_name,
        &binding_name,
        state_key,
        SoraStateMutationOperationV1::Upsert,
        Some(payload_size),
        Some(&payload),
        Some(payload_commitment),
        SoraStateEncryptionV1::FheCiphertext,
        governance_tx_hash,
        Some(&exact_mode_replay),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "ciphertext proof statement digest mismatch");

    Ok(())
}

#[test]
fn fhe_input_admission_backend_requires_attachment_bindings_before_verifier_lookup()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let (service_name, binding_name) = portal_vault_names();
    let state_key = "/state/private/input-backend-vk-commitment";
    let payload = sample_fhe_payload(b"alice", b"seed-proof-backend-vk-commitment");
    let governance_tx_hash = Hash::new(b"gov-fhe-input-proof-backend-vk-commitment");
    let residual_bound =
        bfv_encrypted_zero_refresh_residual_multiple_bound(&ram_lfe_bfv_parameters_v1())
            .expect_value();
    let admission_proof = sample_fhe_input_admission_proof(
        &service_name,
        &binding_name,
        state_key,
        &payload,
        governance_tx_hash,
        residual_bound,
    );
    let envelope = proof_attachment_envelope(&admission_proof.proof).expect_value();

    let mut unsupported_backend = admission_proof.proof.clone();
    unsupported_backend.backend = "stark/fri/debug-proof".into();
    unsupported_backend.proof.backend = unsupported_backend.backend.clone();
    unsupported_backend.vk_ref = iroha_data_model::proof::VerifyingKeyId::new(
        unsupported_backend.backend.as_str(),
        FHE_INPUT_ADMISSION_CIRCUIT_ID,
    );
    let err = verify_soracloud_fhe_input_admission_backend(
        &unsupported_backend,
        admission_proof.statement_hash,
        &mut stx,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "canonical BFV STARK/FRI backend");

    let mut missing_vk_commitment = admission_proof.proof.clone();
    missing_vk_commitment.vk_commitment = None;
    let err = verify_soracloud_fhe_input_admission_backend(
        &missing_vk_commitment,
        admission_proof.statement_hash,
        &mut stx,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires vk_commitment");

    let mut missing_envelope_hash = admission_proof.proof.clone();
    missing_envelope_hash.envelope_hash = None;
    let err = verify_soracloud_fhe_input_admission_backend(
        &missing_envelope_hash,
        admission_proof.statement_hash,
        &mut stx,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "requires envelope_hash");

    let mut forged_envelope_hash = admission_proof.proof.clone();
    forged_envelope_hash.envelope_hash =
        Some(<[u8; Hash::LENGTH]>::from(Hash::new(b"forged-envelope")));
    let err = verify_soracloud_fhe_input_admission_backend(
        &forged_envelope_hash,
        admission_proof.statement_hash,
        &mut stx,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "envelope_hash mismatch");

    let mut wrong_vk_ref_name = admission_proof.proof.clone();
    wrong_vk_ref_name.vk_ref = iroha_data_model::proof::VerifyingKeyId::new(
        FHE_INPUT_ADMISSION_BACKEND,
        "soracloud_fhe_input_admission_alias_v1",
    );
    let err = verify_soracloud_fhe_input_admission_backend(
        &wrong_vk_ref_name,
        admission_proof.statement_hash,
        &mut stx,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "canonical v1 circuit id");

    let mut wrong_schema = envelope.clone();
    wrong_schema.public_inputs = b"soracloud:fhe-input-admission:public-inputs:v2".to_vec();
    let wrong_schema_attachment =
        sample_attachment_with_envelope(&admission_proof.proof, &wrong_schema);
    let err = verify_soracloud_fhe_input_admission_backend(
        &wrong_schema_attachment,
        admission_proof.statement_hash,
        &mut stx,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "public-input schema mismatch");

    let mut wrong_circuit = envelope.clone();
    wrong_circuit.circuit_id = "soracloud_fhe_input_admission_v2".to_owned();
    let wrong_circuit_attachment =
        sample_attachment_with_envelope(&admission_proof.proof, &wrong_circuit);
    let err = verify_soracloud_fhe_input_admission_backend(
        &wrong_circuit_attachment,
        admission_proof.statement_hash,
        &mut stx,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "circuit id must be canonical v1");

    let mut wrong_open_proof = envelope.clone();
    let wrong_open = StarkFriOpenProofV1 {
        version: 1,
        public_inputs: vec![vec![<[u8; Hash::LENGTH]>::from(Hash::new(
            b"wrong-fhe-input-admission-statement",
        ))]],
        envelope_bytes: vec![0xA5; 32],
    };
    wrong_open_proof.proof_bytes = norito::to_bytes(&wrong_open).expect_value();
    let wrong_open_attachment =
        sample_attachment_with_envelope(&admission_proof.proof, &wrong_open_proof);
    let err = verify_soracloud_fhe_input_admission_backend(
        &wrong_open_attachment,
        admission_proof.statement_hash,
        &mut stx,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "public inputs do not match statement hash");

    let mut empty_native_open_proof = envelope.clone();
    let empty_native_open = StarkFriOpenProofV1 {
        version: 1,
        public_inputs: vec![vec![<[u8; Hash::LENGTH]>::from(
            admission_proof.statement_hash,
        )]],
        envelope_bytes: Vec::new(),
    };
    empty_native_open_proof.proof_bytes = norito::to_bytes(&empty_native_open).expect_value();
    let empty_native_attachment =
        sample_attachment_with_envelope(&admission_proof.proof, &empty_native_open_proof);
    let err = verify_soracloud_fhe_input_admission_backend(
        &empty_native_attachment,
        admission_proof.statement_hash,
        &mut stx,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "native envelope bytes");

    let mut nonempty_aux = envelope;
    nonempty_aux.aux = vec![0xA5];
    let nonempty_aux_attachment =
        sample_attachment_with_envelope(&admission_proof.proof, &nonempty_aux);
    let err = verify_soracloud_fhe_input_admission_backend(
        &nonempty_aux_attachment,
        admission_proof.statement_hash,
        &mut stx,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "aux must be empty");
    Ok(())
}
