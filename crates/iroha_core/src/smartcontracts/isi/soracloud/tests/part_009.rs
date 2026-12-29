#[test]
fn soracloud_rotate_left_uses_rotation_key_refresh() {
    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, public_key, relinearization_key) =
        keygen_from_seed(&params, b"soracloud-rotate-refresh-keygen").expect_value();
    let public_parameters = BfvIdentifierPublicParameters {
        parameters: params,
        public_key: public_key.clone(),
        max_input_bytes: 4,
    };
    let input = encrypt_identifier_from_seed(&public_parameters, b"ab", b"soracloud-rotate-input")
        .expect_value();
    let mut plain_rotated = input.slots.clone();
    plain_rotated.rotate_left(1);
    let evaluation_keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: vec![
            rotation_key_from_seed(&params, &public_key, 1, b"soracloud-rotate-refresh-zero")
                .expect_value(),
        ],
        galois_keys: Vec::new(),
        bootstrap_key: None,
    };
    let job = FheJobSpecV1 {
        schema_version: iroha_data_model::soracloud::FHE_JOB_SPEC_VERSION_V1,
        job_id: "rotate-job".to_string(),
        policy_name: "analytics".parse().expect_value(),
        param_set: "bfv-default".parse().expect_value(),
        param_set_version: NonZeroU32::new(1).expect_value(),
        operation: FheJobOperationV1::RotateLeft,
        inputs: vec![sample_fhe_input_ref(
            "/state/private/input",
            &norito::to_bytes(&input).expect_value(),
        )],
        output_state_key: "/state/private/rotate-output".to_string(),
        requested_multiplication_depth: 0,
        rotation_steps: 1,
        bootstrap_count: 0,
    };

    let output =
        execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[input]).expect_value();
    assert_ne!(output.slots, plain_rotated);
    let plaintext_slots = output
        .slots
        .iter()
        .map(|slot| decrypt(&params, &secret_key, slot).expect_value()[0])
        .collect::<Vec<_>>();
    assert_eq!(plaintext_slots, vec![97, 98, 0, 0, 2]);
}

#[test]
fn soracloud_rotate_left_rejects_outer_slot_full_cycle_noop() {
    let params = ram_lfe_bfv_parameters_v1();
    let (_, public_key, relinearization_key) =
        keygen_from_seed(&params, b"soracloud-rotate-full-cycle-keygen").expect_value();
    let public_parameters = BfvIdentifierPublicParameters {
        parameters: params,
        public_key: public_key.clone(),
        max_input_bytes: 4,
    };
    let input = encrypt_identifier_from_seed(
        &public_parameters,
        b"ab",
        b"soracloud-rotate-full-cycle-input",
    )
    .expect_value();
    let full_cycle_steps = u32::try_from(input.slots.len()).expect_value();
    let evaluation_keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: vec![
            rotation_key_from_seed(
                &params,
                &public_key,
                full_cycle_steps,
                b"soracloud-rotate-full-cycle-refresh",
            )
            .expect_value(),
        ],
        galois_keys: Vec::new(),
        bootstrap_key: None,
    };
    let mut job = sample_fhe_job(vec![sample_fhe_input_ref(
        "/state/private/input",
        &norito::to_bytes(&input).expect_value(),
    )]);
    job.operation = FheJobOperationV1::RotateLeft;
    job.rotation_steps = full_cycle_steps;

    let err = execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[input]).expect_error();
    assert_invalid_parameter_contains(err, "full slot cycle");
}

#[test]
fn soracloud_packed_rotate_left_uses_galois_key_switch() {
    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, public_key, relinearization_key) =
        keygen_from_seed(&params, b"soracloud-packed-rotate-keygen").expect_value();
    let half_rotation = u32::from(params.polynomial_degree) / 2;
    let degree = usize::from(params.polynomial_degree);
    let automorphism_power =
        packed_left_rotation_galois_automorphism_power(&params, half_rotation).expect_value();
    let input_slots = (0..degree)
        .map(|index| u64::try_from(index + 1).expect_value())
        .collect::<Vec<_>>();
    let packed_plaintext = encode_packed_plaintext_slots(&params, &input_slots).expect_value();
    let packed_ciphertext = encrypt_from_seed(
        &params,
        &public_key,
        &packed_plaintext,
        b"soracloud-packed-rotate-input",
    )
    .expect_value();
    let input = BfvIdentifierCiphertext {
        slots: vec![packed_ciphertext],
    };
    let evaluation_keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: Vec::new(),
        galois_keys: vec![
            galois_key_from_seed(
                &params,
                &secret_key,
                automorphism_power,
                b"soracloud-packed-rotate-galois-key",
            )
            .expect_value(),
        ],
        bootstrap_key: None,
    };
    let mut job = sample_fhe_job(vec![sample_fhe_input_ref(
        "/state/private/packed-input",
        &norito::to_bytes(&input).expect_value(),
    )]);
    job.operation = FheJobOperationV1::RotateLeft;
    job.rotation_steps = half_rotation;

    let output =
        execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[input]).expect_value();
    assert_eq!(output.slots.len(), 1);
    let plaintext = decrypt(&params, &secret_key, &output.slots[0]).expect_value();
    let output_slots = decode_packed_plaintext_slots(&params, &plaintext).expect_value();
    let mut expected_slots = input_slots;
    expected_slots.rotate_left(usize::try_from(half_rotation).expect_value());
    assert_eq!(output_slots, expected_slots);
}

#[test]
fn soracloud_packed_rotate_left_supports_galois_mask_schedule() {
    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, public_key, relinearization_key) =
        keygen_from_seed(&params, b"soracloud-packed-rotate-schedule-keygen").expect_value();
    let degree = usize::from(params.polynomial_degree);
    let input_slots = (0..degree)
        .map(|index| u64::try_from(index + 1).expect_value())
        .collect::<Vec<_>>();
    let packed_plaintext = encode_packed_plaintext_slots(&params, &input_slots).expect_value();
    let input = BfvIdentifierCiphertext {
        slots: vec![
            encrypt_from_seed(
                &params,
                &public_key,
                &packed_plaintext,
                b"soracloud-packed-rotate-schedule-input",
            )
            .expect_value(),
        ],
    };
    let powers = packed_left_rotation_galois_automorphism_powers(&params, 1).expect_value();
    assert!(powers.len() > 1);
    let evaluation_keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: Vec::new(),
        galois_keys: powers
            .into_iter()
            .map(|power| {
                galois_key_from_seed(
                    &params,
                    &secret_key,
                    power,
                    b"soracloud-packed-rotate-schedule-galois-key",
                )
                .expect_value()
            })
            .collect(),
        bootstrap_key: None,
    };
    let mut job = sample_fhe_job(vec![sample_fhe_input_ref(
        "/state/private/packed-input",
        &norito::to_bytes(&input).expect_value(),
    )]);
    job.operation = FheJobOperationV1::RotateLeft;
    job.rotation_steps = 1;

    let output =
        execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[input]).expect_value();
    assert_eq!(output.slots.len(), 1);
    let plaintext = decrypt(&params, &secret_key, &output.slots[0]).expect_value();
    let output_slots = decode_packed_plaintext_slots(&params, &plaintext).expect_value();
    let mut expected_slots = input_slots;
    expected_slots.rotate_left(1);
    assert_eq!(output_slots, expected_slots);
}

#[test]
fn soracloud_packed_rotate_left_rejects_missing_galois_key_without_outer_fallback() {
    let params = ram_lfe_bfv_parameters_v1();
    let (_secret_key, public_key, relinearization_key) =
        keygen_from_seed(&params, b"soracloud-packed-rotate-missing-keygen").expect_value();
    let half_rotation = u32::from(params.polynomial_degree) / 2;
    let degree = usize::from(params.polynomial_degree);
    let packed_plaintext = encode_packed_plaintext_slots(&params, &vec![0; degree]).expect_value();
    let input = BfvIdentifierCiphertext {
        slots: vec![
            encrypt_from_seed(
                &params,
                &public_key,
                &packed_plaintext,
                b"soracloud-packed-rotate-missing-input",
            )
            .expect_value(),
        ],
    };
    let evaluation_keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: vec![
            rotation_key_from_seed(
                &params,
                &public_key,
                half_rotation,
                b"soracloud-packed-rotate-outer-fallback-key",
            )
            .expect_value(),
        ],
        galois_keys: Vec::new(),
        bootstrap_key: None,
    };
    let mut job = sample_fhe_job(vec![sample_fhe_input_ref(
        "/state/private/packed-input",
        &norito::to_bytes(&input).expect_value(),
    )]);
    job.operation = FheJobOperationV1::RotateLeft;
    job.rotation_steps = half_rotation;

    let err = execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[input]).expect_error();
    assert_invalid_parameter_contains(err, "missing BFV Galois key");
}

#[test]
fn soracloud_rotate_left_rejects_missing_rotation_key() {
    let params = ram_lfe_bfv_parameters_v1();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::RotateLeft;
    job.rotation_steps = 2;
    let input = sample_fhe_envelope(b"ab", b"soracloud-rotate-missing-key");

    let err = execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[input]).expect_error();
    assert_invalid_parameter_contains(err, "missing BFV rotation key for 2 steps");
}

#[test]
fn soracloud_fhe_job_rejects_mismatched_ciphertext_slot_counts() {
    let params = ram_lfe_bfv_parameters_v1();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let lhs = sample_fhe_envelope(b"alice", b"soracloud-fhe-slot-count-left");
    let mut rhs = sample_fhe_envelope(b"bob", b"soracloud-fhe-slot-count-right");
    rhs.slots.pop().expect_value();
    let job = sample_fhe_job(Vec::new());

    let err =
        execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[lhs, rhs]).expect_error();
    assert_invalid_parameter_contains(err, "matching slot counts");
}

#[test]
fn soracloud_fhe_job_rejects_empty_ciphertext_envelope() {
    let params = ram_lfe_bfv_parameters_v1();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let job = sample_fhe_job(Vec::new());
    let input = BfvIdentifierCiphertext { slots: Vec::new() };

    let err = execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[input]).expect_error();
    assert_invalid_parameter_contains(err, "at least one slot");
}

#[test]
fn soracloud_fhe_job_rejects_missing_input_envelopes() {
    let params = ram_lfe_bfv_parameters_v1();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let job = sample_fhe_job(Vec::new());

    let err = execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[]).expect_error();
    assert_invalid_parameter_contains(err, "at least one input envelope");

    let err = execute_soracloud_fhe_job_bounded_noise(&params, &evaluation_keys, &job, &[])
        .expect_error();
    assert_invalid_parameter_contains(err, "at least one input envelope");

    let err =
        execute_soracloud_fhe_job_with_residual_bounds(&params, &evaluation_keys, &job, &[], &[])
            .expect_error();
    assert_invalid_parameter_contains(err, "at least one input envelope");

    let err = execute_soracloud_fhe_job_with_bounded_noise_bounds(
        &params,
        &evaluation_keys,
        &job,
        &[],
        &[],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "at least one input envelope");
}

#[test]
fn soracloud_fhe_job_rejects_operation_shape_bypasses_before_evaluation() {
    let params = ram_lfe_bfv_parameters_v1();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let lhs = sample_fhe_envelope(b"alice", b"soracloud-fhe-shape-left");
    let rhs = sample_fhe_envelope(b"bob", b"soracloud-fhe-shape-right");

    let add_job = sample_fhe_job(Vec::new());
    let err = execute_soracloud_fhe_job(
        &params,
        &evaluation_keys,
        &add_job,
        std::slice::from_ref(&lhs),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "invalid FHE add plan");

    let mut add_depth_job = sample_fhe_job(Vec::new());
    add_depth_job.requested_multiplication_depth = 1;
    let err = execute_soracloud_fhe_job(
        &params,
        &evaluation_keys,
        &add_depth_job,
        std::slice::from_ref(&lhs),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "add operation must use depth 0");

    let mut multiply_zero_depth_job = sample_fhe_job(Vec::new());
    multiply_zero_depth_job.operation = FheJobOperationV1::Multiply;
    let err = execute_soracloud_fhe_job(
        &params,
        &evaluation_keys,
        &multiply_zero_depth_job,
        std::slice::from_ref(&lhs),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "multiply operation requires non-zero depth");

    let mut rotate_job = sample_fhe_job(Vec::new());
    rotate_job.operation = FheJobOperationV1::RotateLeft;
    rotate_job.rotation_steps = 1;
    let err = execute_soracloud_fhe_job(
        &params,
        &evaluation_keys,
        &rotate_job,
        &[lhs.clone(), rhs.clone()],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "invalid FHE rotate plan");

    let mut rotate_zero_steps_job = sample_fhe_job(Vec::new());
    rotate_zero_steps_job.operation = FheJobOperationV1::RotateLeft;
    let err = execute_soracloud_fhe_job(
        &params,
        &evaluation_keys,
        &rotate_zero_steps_job,
        &[lhs.clone(), rhs.clone()],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "rotate operation requires non-zero rotation_steps");

    let mut multi_input_bootstrap_job = sample_fhe_job(Vec::new());
    multi_input_bootstrap_job.operation = FheJobOperationV1::Bootstrap;
    multi_input_bootstrap_job.bootstrap_count = 1;
    let err = execute_soracloud_fhe_job(
        &params,
        &evaluation_keys,
        &multi_input_bootstrap_job,
        &[lhs.clone(), rhs.clone()],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "invalid FHE bootstrap plan");

    let mut bootstrap_depth_job = sample_fhe_job(Vec::new());
    bootstrap_depth_job.operation = FheJobOperationV1::Bootstrap;
    bootstrap_depth_job.bootstrap_count = 1;
    bootstrap_depth_job.requested_multiplication_depth = 1;
    let err = execute_soracloud_fhe_job(
        &params,
        &evaluation_keys,
        &bootstrap_depth_job,
        &[lhs.clone(), rhs.clone()],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "bootstrap operation cannot request depth/rotation");

    let mut zero_round_multi_input_bootstrap_job = sample_fhe_job(Vec::new());
    zero_round_multi_input_bootstrap_job.operation = FheJobOperationV1::Bootstrap;
    zero_round_multi_input_bootstrap_job.bootstrap_count = 0;
    let err = execute_soracloud_fhe_job(
        &params,
        &evaluation_keys,
        &zero_round_multi_input_bootstrap_job,
        &[lhs.clone(), rhs],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "bootstrap operation requires non-zero bootstrap_count");

    let mut bootstrap_job = sample_fhe_job(Vec::new());
    bootstrap_job.operation = FheJobOperationV1::Bootstrap;
    bootstrap_job.bootstrap_count = 0;
    let err =
        execute_soracloud_fhe_job(&params, &evaluation_keys, &bootstrap_job, &[lhs]).expect_error();
    assert_invalid_parameter_contains(err, "bootstrap operation requires non-zero bootstrap_count");
}

#[test]
fn soracloud_fhe_job_rejects_malformed_ciphertext_slot_coefficients() {
    let params = ram_lfe_bfv_parameters_v1();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let mut lhs = sample_fhe_envelope(b"alice", b"soracloud-fhe-malformed-left");
    let rhs = sample_fhe_envelope(b"bob", b"soracloud-fhe-malformed-right");
    lhs.slots[0].c0[0] = params.ciphertext_modulus;
    let job = sample_fhe_job(Vec::new());

    let err =
        execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[lhs, rhs]).expect_error();
    assert_invalid_parameter_contains(err, "FHE add failed");
}

#[test]
fn soracloud_multiply_rejects_malformed_relinearization_key() {
    let params = ram_lfe_bfv_parameters_v1();
    let mut evaluation_keys = sample_bfv_evaluation_key_bundle();
    evaluation_keys
        .relinearization_key
        .entries
        .pop()
        .expect_value();
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Multiply;
    job.requested_multiplication_depth = 1;
    let lhs = sample_fhe_envelope(b"alice", b"soracloud-fhe-bad-relin-left");
    let rhs = sample_fhe_envelope(b"bob", b"soracloud-fhe-bad-relin-right");

    let err =
        execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[lhs, rhs]).expect_error();
    assert_invalid_parameter_contains(err, "FHE multiply failed");
}

#[test]
fn soracloud_rotate_left_rejects_malformed_rotation_refresh_key() {
    let params = ram_lfe_bfv_parameters_v1();
    let mut evaluation_keys = sample_bfv_evaluation_key_bundle();
    evaluation_keys.rotation_keys[0].zero_refresh.c1[0] = params.ciphertext_modulus;
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::RotateLeft;
    job.rotation_steps = 1;
    let input = sample_fhe_envelope(b"ab", b"soracloud-rotate-malformed-key");

    let err = execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[input]).expect_error();
    assert_invalid_parameter_contains(err, "FHE rotate failed");
}

#[test]
fn soracloud_bootstrap_rejects_malformed_refresh_key() {
    let params = ram_lfe_bfv_parameters_v1();
    let mut evaluation_keys = sample_bfv_evaluation_key_bundle();
    evaluation_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .zero_refresh
        .c0
        .pop();
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 1;
    let input = sample_fhe_envelope(b"abc", b"soracloud-bootstrap-malformed-key");

    let err = execute_soracloud_fhe_job(&params, &evaluation_keys, &job, &[input]).expect_error();
    assert_invalid_parameter_contains(err, "FHE bootstrap failed");
}

#[test]
fn soracloud_registered_bfv_parameters_reject_digest_mismatch() {
    let mut param_set = sample_fhe_param_set();
    param_set.parameter_digest = Hash::new(b"tampered-bfv-parameters");

    let err = registered_soracloud_bfv_parameters(&param_set).expect_error();
    assert_invalid_parameter_contains(err, "registered BFV profile");
}

#[test]
fn soracloud_registered_bfv_parameters_accept_shared_governance_fixture() {
    let bundle = shared_fhe_governance_bundle_fixture();
    bundle.validate_for_admission().expect_value();

    let params = registered_soracloud_bfv_parameters(&bundle.param_set).expect_value();

    assert_eq!(params, ram_lfe_bfv_parameters_v1());
}

#[test]
fn soracloud_registered_bfv_parameters_reject_descriptor_drift() {
    let bundle = shared_fhe_governance_bundle_fixture();

    let mut wrong_backend = bundle.param_set.clone();
    wrong_backend.backend = "fhe/bfv-rns/v2".to_string();
    let err = registered_soracloud_bfv_parameters(&wrong_backend).expect_error();
    assert_invalid_parameter_contains(err, "backend");

    let mut wrong_degree = bundle.param_set.clone();
    wrong_degree.polynomial_modulus_degree = NonZeroU32::new(8_192).expect_value();
    let err = registered_soracloud_bfv_parameters(&wrong_degree).expect_error();
    assert_invalid_parameter_contains(err, "polynomial degree");

    let mut wrong_plaintext = bundle.param_set.clone();
    wrong_plaintext.plaintext_modulus_bits = NonZeroU16::new(20).expect_value();
    let err = registered_soracloud_bfv_parameters(&wrong_plaintext).expect_error();
    assert_invalid_parameter_contains(err, "plaintext modulus bits");

    let mut empty_ciphertext_chain = bundle.param_set.clone();
    empty_ciphertext_chain.ciphertext_modulus_bits.clear();
    let err = validate_registered_soracloud_bfv_descriptor(
        &empty_ciphertext_chain,
        &ram_lfe_bfv_parameters_v1(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "ciphertext modulus bits");

    let mut wrong_rns_digest = bundle.param_set.clone();
    wrong_rns_digest.rns_modulus_chain_digest = Hash::new(b"wrong-bfv-rns-chain");
    let err = registered_soracloud_bfv_parameters(&wrong_rns_digest).expect_error();
    assert_invalid_parameter_contains(err, "RNS modulus-chain digest");

    let mut wrong_key_switch_digest = bundle.param_set.clone();
    wrong_key_switch_digest.key_switch_decomposition_chain_digest =
        Hash::new(b"wrong-bfv-key-switch-decomposition-chain");
    let err = registered_soracloud_bfv_parameters(&wrong_key_switch_digest).expect_error();
    assert_invalid_parameter_contains(err, "key-switch decomposition-chain digest");

    let mut excessive_ciphertext_limb = bundle.param_set.clone();
    excessive_ciphertext_limb.ciphertext_modulus_bits = vec![
        NonZeroU16::new(60).expect_value(),
        NonZeroU16::new(50).expect_value(),
    ];
    let err = registered_soracloud_bfv_parameters(&excessive_ciphertext_limb).expect_error();
    assert_invalid_parameter_contains(err, "ciphertext modulus bits");

    let mut underdeclared_ciphertext_chain = bundle.param_set;
    underdeclared_ciphertext_chain.ciphertext_modulus_bits = vec![
        NonZeroU16::new(30).expect_value(),
        NonZeroU16::new(26).expect_value(),
    ];
    let err = registered_soracloud_bfv_parameters(&underdeclared_ciphertext_chain).expect_error();
    assert_invalid_parameter_contains(err, "under-declares");
}

fn fhe_job_provenance(
    service_name: &iroha_data_model::name::Name,
    binding_name: &iroha_data_model::name::Name,
    job: FheJobSpecV1,
    policy: FheExecutionPolicyV1,
    param_set: FheParamSetV1,
    evaluation_keys: BfvEvaluationKeyBundle,
    evaluation_key_refresh_transcript: BfvEvaluationKeyRefreshTranscriptV1,
    public_key_proof: Option<SoracloudFhePublicKeyProofV1>,
    bootstrap_key_zero_refresh_proof: Option<SoracloudFheBootstrapKeyProofV1>,
    full_bootstrap_material_proof: Option<SoracloudFheFullBootstrapMaterialProofV1>,
    governance_tx_hash: Hash,
) -> ManifestProvenance {
    let payload = encode_fhe_job_run_provenance_payload(
        service_name.as_ref(),
        binding_name.as_ref(),
        job,
        policy,
        param_set,
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof,
        bootstrap_key_zero_refresh_proof,
        full_bootstrap_material_proof,
        None,
        Vec::new(),
        governance_tx_hash,
    )
    .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

#[test]
fn fhe_job_provenance_binds_optional_proof_material() {
    let (service_name, binding_name) = portal_vault_names();
    let job = sample_fhe_job(vec![
        sample_fhe_input_ref("/state/private/input-1", b"input-1"),
        sample_fhe_input_ref("/state/private/input-2", b"input-2"),
    ]);
    let param_set = sample_fhe_param_set();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let evaluation_key_refresh_transcript = sample_bfv_refresh_transcript();

    let mut public_key_policy = sample_fhe_policy();
    public_key_policy.public_key_proof_statement_digest =
        Some(sample_bfv_public_key_proof_statement_digest());
    let public_key_proof = sample_fhe_public_key_proof(
        public_key_policy
            .public_key_proof_statement_digest
            .expect_value(),
        [0x51; Hash::LENGTH],
    );
    let bootstrap_policy = sample_fhe_policy();
    let bootstrap_key_proof = sample_fhe_bootstrap_key_proof(
        bootstrap_policy
            .bootstrap_key_zero_refresh_proof_statement_digest
            .expect_value(),
        [0x52; Hash::LENGTH],
    );
    let mut material_policy = sample_fhe_policy();
    material_policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    material_policy.full_bootstrap_material_proof_statement_digest = Some(Hash::new(
        b"full-bootstrap-material-proof-provenance-statement",
    ));
    let material_proof = sample_fhe_full_bootstrap_material_proof(
        material_policy
            .full_bootstrap_material_proof_statement_digest
            .expect_value(),
        [0x62; Hash::LENGTH],
    );

    let cases = vec![
        (
            "public key proof",
            public_key_policy,
            Some(public_key_proof),
            None,
            None,
            None,
            Hash::new(b"gov-fhe-public-key-proof-provenance"),
        ),
        (
            "bootstrap key proof",
            bootstrap_policy,
            None,
            Some(bootstrap_key_proof),
            None,
            None,
            Hash::new(b"gov-fhe-bootstrap-proof-provenance"),
        ),
        (
            "full bootstrap material proof",
            material_policy,
            None,
            None,
            Some(material_proof),
            None,
            Hash::new(b"gov-fhe-full-bootstrap-proof-provenance"),
        ),
        (
            "full bootstrap artifact bundle",
            sample_fhe_policy(),
            None,
            None,
            None,
            Some(sample_full_bootstrap_circuit_artifacts(
                &ram_lfe_bfv_parameters_v1(),
            )),
            Hash::new(b"gov-fhe-full-bootstrap-artifact-provenance"),
        ),
    ];

    for (
        label,
        policy,
        public_key_proof,
        bootstrap_key_proof,
        material_proof,
        artifacts,
        governance_tx_hash,
    ) in cases
    {
        let payload_with_material = encode_fhe_job_run_provenance_payload(
            service_name.as_ref(),
            binding_name.as_ref(),
            job.clone(),
            policy.clone(),
            param_set.clone(),
            evaluation_keys.clone(),
            evaluation_key_refresh_transcript.clone(),
            public_key_proof.clone(),
            bootstrap_key_proof.clone(),
            material_proof.clone(),
            artifacts.clone(),
            Vec::new(),
            governance_tx_hash,
        )
        .expect_value();
        let signed_with_material = ManifestProvenance {
            signer: ALICE_KEYPAIR.public_key().clone(),
            signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload_with_material),
        };
        let err = verify_fhe_job_run_provenance(
            &ALICE_ID,
            &service_name,
            &binding_name,
            job.clone(),
            policy.clone(),
            param_set.clone(),
            evaluation_keys.clone(),
            evaluation_key_refresh_transcript.clone(),
            None,
            None,
            None,
            None,
            Vec::new(),
            governance_tx_hash,
            &signed_with_material,
        )
        .expect_error();
        assert!(
            err.to_string().contains("signature verification failed"),
            "{label} omission produced unexpected error: {err}"
        );

        let signed_without_material = fhe_job_provenance(
            &service_name,
            &binding_name,
            job.clone(),
            policy.clone(),
            param_set.clone(),
            evaluation_keys.clone(),
            evaluation_key_refresh_transcript.clone(),
            None,
            None,
            None,
            governance_tx_hash,
        );
        let err = verify_fhe_job_run_provenance(
            &ALICE_ID,
            &service_name,
            &binding_name,
            job.clone(),
            policy,
            param_set.clone(),
            evaluation_keys.clone(),
            evaluation_key_refresh_transcript.clone(),
            public_key_proof,
            bootstrap_key_proof,
            material_proof,
            artifacts,
            Vec::new(),
            governance_tx_hash,
            &signed_without_material,
        )
        .expect_error();
        assert!(
            err.to_string().contains("signature verification failed"),
            "{label} insertion produced unexpected error: {err}"
        );
    }
}

fn sample_decryption_policy() -> DecryptionAuthorityPolicyV1 {
    DecryptionAuthorityPolicyV1 {
        schema_version: iroha_data_model::soracloud::DECRYPTION_AUTHORITY_POLICY_VERSION_V1,
        policy_name: "phi_policy".parse().expect_value(),
        mode: DecryptionAuthorityModeV1::ThresholdService,
        approver_quorum: NonZeroU16::new(2).expect_value(),
        approver_ids: vec![
            "approver-a".parse().expect_value(),
            "approver-b".parse().expect_value(),
        ],
        allow_break_glass: true,
        jurisdiction_tag: "us_hipaa".to_string(),
        require_consent_evidence: false,
        max_ttl_blocks: NonZeroU32::new(128).expect_value(),
        audit_tag: "phi.access".to_string(),
    }
}

fn sample_decryption_request() -> DecryptionRequestV1 {
    DecryptionRequestV1 {
        schema_version: iroha_data_model::soracloud::DECRYPTION_REQUEST_VERSION_V1,
        request_id: "decrypt-1".to_string(),
        policy_name: "phi_policy".parse().expect_value(),
        binding_name: "vault".parse().expect_value(),
        state_key: "/state/private/patient-1".to_string(),
        ciphertext_commitment: Hash::new(b"ciphertext"),
        justification: "care review".to_string(),
        jurisdiction_tag: "us_hipaa".to_string(),
        consent_evidence_hash: None,
        requested_ttl_blocks: NonZeroU32::new(64).expect_value(),
        break_glass: false,
        break_glass_reason: None,
        governance_tx_hash: Hash::new(b"gov"),
    }
}

fn sample_service_secret_envelope() -> SecretEnvelopeV1 {
    SecretEnvelopeV1 {
        schema_version: SECRET_ENVELOPE_VERSION_V1,
        encryption: SecretEnvelopeEncryptionV1::ClientCiphertext,
        key_id: "kms://soracloud/db".to_string(),
        key_version: NonZeroU32::new(1).expect_value(),
        nonce: vec![1, 2, 3, 4],
        ciphertext: vec![5, 6, 7, 8],
        commitment: Hash::new(b"soracloud-secret"),
        aad_digest: None,
    }
}

fn decryption_request_provenance(
    service_name: &iroha_data_model::name::Name,
    policy: DecryptionAuthorityPolicyV1,
    request: DecryptionRequestV1,
) -> ManifestProvenance {
    let payload =
        encode_decryption_request_provenance_payload(service_name.as_ref(), policy, request)
            .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

fn sample_training_bundle(service_name: &str, service_version: &str) -> SoraDeploymentBundleV1 {
    let mut bundle = sample_bundle(service_name, service_version, 0);
    bundle.container.capabilities.allow_model_training = true;
    bundle.service.container.manifest_hash = bundle.container_manifest_hash();
    bundle
}

fn sample_uploaded_model_bundle(
    service_name: &str,
    digest: ManifestDigest,
) -> SoraUploadedModelBundleV1 {
    SoraUploadedModelBundleV1 {
        schema_version: SORA_UPLOADED_MODEL_BUNDLE_VERSION_V1,
        service_name: service_name.parse().expect_value(),
        model_id: "vision_model".to_string(),
        weight_version: "v1".to_string(),
        family: "decoder-only".to_string(),
        modalities: vec!["text".to_string()],
        plaintext_root: Hash::new(b"plaintext-root"),
        runtime_format:
            iroha_data_model::soracloud::SoraUploadedModelRuntimeFormatV1::HuggingFaceSafetensors,
        bundle_root: Hash::new(b"bundle-root"),
        sorafs_manifest_digest: digest,
        chunk_count: 1,
        plaintext_bytes: 4_096,
        ciphertext_bytes: 4_352,
        chunk_manifest_root: Hash::new(b"chunk-manifest-root"),
        upload_recipient: iroha_data_model::soracloud::SoraUploadedModelEncryptionRecipientV1 {
            schema_version:
                iroha_data_model::soracloud::SORA_UPLOADED_MODEL_ENCRYPTION_RECIPIENT_VERSION_V1,
            key_id: "soracloud-upload".to_string(),
            key_version: NonZeroU32::new(1).expect_value(),
            kem: iroha_data_model::soracloud::SoraUploadedModelKeyEncapsulationV1::X25519HkdfSha256,
            aead: iroha_data_model::soracloud::SoraUploadedModelKeyWrapAeadV1::Aes256Gcm,
            public_key_bytes: vec![3u8; 32],
            public_key_fingerprint: Hash::new([3u8; 32]),
        },
        wrapped_bundle_key: iroha_data_model::soracloud::SoraUploadedModelWrappedKeyV1 {
            schema_version: iroha_data_model::soracloud::SORA_UPLOADED_MODEL_WRAPPED_KEY_VERSION_V1,
            recipient_key_id: "soracloud-upload".to_string(),
            recipient_key_version: NonZeroU32::new(1).expect_value(),
            kem: iroha_data_model::soracloud::SoraUploadedModelKeyEncapsulationV1::X25519HkdfSha256,
            aead: iroha_data_model::soracloud::SoraUploadedModelKeyWrapAeadV1::Aes256Gcm,
            ephemeral_public_key: vec![4u8; 32],
            nonce: vec![5u8; 12],
            wrapped_key_ciphertext: vec![6u8; 48],
            ciphertext_hash: Hash::new([6u8; 48]),
            aad_digest: Hash::new(b"wrapped-aad"),
        },
        pricing_policy: iroha_data_model::soracloud::SoraUploadedModelPricingPolicyV1 {
            storage_price: Quantity::zero(),
        },
        decryption_policy_ref: "policy/private-release".to_string(),
    }
}

fn uploaded_model_bundle_provenance(bundle: &SoraUploadedModelBundleV1) -> ManifestProvenance {
    uploaded_model_bundle_provenance_for(bundle, &ALICE_KEYPAIR)
}

fn uploaded_model_bundle_registration(
    bundle: &SoraUploadedModelBundleV1,
) -> isi::RegisterSoracloudUploadedModelBundle {
    isi::RegisterSoracloudUploadedModelBundle {
        bundle: bundle.clone(),
        provenance: uploaded_model_bundle_provenance(bundle),
    }
}

fn uploaded_model_bundle_provenance_for(
    bundle: &SoraUploadedModelBundleV1,
    key_pair: &KeyPair,
) -> ManifestProvenance {
    let payload =
        encode_uploaded_model_bundle_register_provenance_payload(bundle.clone()).expect_value();
    ManifestProvenance {
        signer: key_pair.public_key().clone(),
        signature: checked_signature(key_pair.private_key(), &payload),
    }
}

fn uploaded_model_finalize_provenance(
    service_name: &iroha_data_model::name::Name,
    model_name: &str,
    model_id: &str,
    artifact_id: &str,
    weight_version: &str,
    bundle_root: Hash,
    weight_artifact_hash: Hash,
    dataset_ref: &str,
    training_config_hash: Hash,
    reproducibility_hash: Hash,
    provenance_attestation_hash: Hash,
) -> ManifestProvenance {
    uploaded_model_finalize_provenance_for(
        service_name,
        model_name,
        model_id,
        artifact_id,
        weight_version,
        bundle_root,
        weight_artifact_hash,
        dataset_ref,
        training_config_hash,
        reproducibility_hash,
        provenance_attestation_hash,
        &ALICE_KEYPAIR,
    )
}

#[allow(clippy::too_many_arguments)]
fn uploaded_model_finalize_provenance_for(
    service_name: &iroha_data_model::name::Name,
    model_name: &str,
    model_id: &str,
    artifact_id: &str,
    weight_version: &str,
    bundle_root: Hash,
    weight_artifact_hash: Hash,
    dataset_ref: &str,
    training_config_hash: Hash,
    reproducibility_hash: Hash,
    provenance_attestation_hash: Hash,
    key_pair: &KeyPair,
) -> ManifestProvenance {
    let payload = encode_uploaded_model_finalize_provenance_payload(
        service_name.as_ref(),
        model_name,
        model_id,
        artifact_id,
        weight_version,
        bundle_root,
        weight_artifact_hash,
        dataset_ref,
        training_config_hash,
        reproducibility_hash,
        provenance_attestation_hash,
    )
    .expect_value();
    ManifestProvenance {
        signer: key_pair.public_key().clone(),
        signature: checked_signature(key_pair.private_key(), &payload),
    }
}

fn insert_uploaded_model_pin(
    state_transaction: &mut StateTransaction<'_, '_>,
    digest: ManifestDigest,
    status: PinStatus,
) {
    insert_uploaded_model_pin_record(state_transaction, digest, digest, 4_352, status);
}

fn insert_uploaded_model_pin_with_content_length(
    state_transaction: &mut StateTransaction<'_, '_>,
    digest: ManifestDigest,
    content_length: u64,
    status: PinStatus,
) {
    insert_uploaded_model_pin_record(state_transaction, digest, digest, content_length, status);
}

fn assert_uploaded_model_mutations_rejected(
    state_transaction: &mut StateTransaction<'_, '_>,
    first_digest_byte: u8,
    mutations: &[fn(&mut SoraUploadedModelBundleV1)],
) {
    for (index, mutate) in mutations.iter().copied().enumerate() {
        let digest = ManifestDigest::new([first_digest_byte.wrapping_add(index as u8); 32]);
        let mut bundle = sample_uploaded_model_bundle("portal", digest);
        mutate(&mut bundle);
        insert_uploaded_model_pin_with_content_length(
            state_transaction,
            digest,
            bundle.ciphertext_bytes,
            PinStatus::Approved(1),
        );
        let result =
            uploaded_model_bundle_registration(&bundle).execute(&ALICE_ID, state_transaction);
        assert!(
            result.is_err(),
            "mutation {index} was unexpectedly admitted"
        );
    }
    assert_eq!(
        state_transaction
            .world
            .soracloud_uploaded_model_bundles
            .iter()
            .filter(|((service, _, _), _)| service == "portal")
            .count(),
        0
    );
}

fn insert_uploaded_model_pin_record(
    state_transaction: &mut StateTransaction<'_, '_>,
    storage_key_digest: ManifestDigest,
    record_digest: ManifestDigest,
    content_length: u64,
    status: PinStatus,
) {
    let chunker = iroha_data_model::sorafs::pin_registry::ChunkerProfileHandle {
        profile_id: 1,
        namespace: "sorafs".to_string(),
        name: "sf1".to_string(),
        semver: "1.0.0".to_string(),
        multihash_code: 0x1f,
    };
    let policy = iroha_data_model::sorafs::pin_registry::PinPolicy {
        min_replicas: 1,
        storage_class: StorageClass::Warm,
        retention_epoch: u64::MAX,
    };
    let mut record = iroha_data_model::sorafs::pin_registry::PinManifestRecord::new(
        record_digest,
        iroha_data_model::sorafs::pin_registry::ManifestRootCid::try_from(
            sorafs_manifest::canonical_manifest_root_cid([0xA8; 32]),
        )
        .expect_value(),
        chunker,
        [0xA7; 32],
        [0xA6; 32],
        content_length,
        policy,
        ALICE_ID.clone(),
        1,
        None,
        None,
        Metadata::default(),
    );
    match status {
        PinStatus::Pending => {}
        PinStatus::Approved(epoch) => {
            let amount = state_transaction
                .world
                .sorafs_pricing
                .get()
                .public_pin_fee(
                    policy.storage_class,
                    content_length,
                    policy.min_replicas,
                    1,
                    policy.retention_epoch,
                )
                .expect_value();
            record.record_pin_fee_payment(iroha_data_model::sorafs::pin_registry::PinFeePayment {
                paid_by: ALICE_ID.clone(),
                fee_asset_id: state_transaction.gov.sorafs_pin_fee_asset_id.clone(),
                treasury_account_id: state_transaction
                    .gov
                    .sorafs_pin_fee_treasury_account
                    .clone(),
                amount,
            });
            record.approve(epoch, None);
        }
        PinStatus::Retired(epoch) => record.retire(epoch, None),
    }
    state_transaction
        .world
        .pin_manifests
        .insert(storage_key_digest, record);
}

fn deploy_uploaded_model_service(
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<(), InstructionExecutionError> {
    let service_bundle = sample_training_bundle("portal", "1.0.0");
    isi::DeploySoracloudService {
        bundle: service_bundle.clone(),
        initial_service_configs: BTreeMap::new(),
        initial_service_secrets: BTreeMap::new(),
        provenance: bundle_provenance(&service_bundle),
    }
    .execute(&ALICE_ID, state_transaction)
}

fn prepare_uploaded_model_bundle(
    state_transaction: &mut StateTransaction<'_, '_>,
    digest_byte: u8,
) -> Result<SoraUploadedModelBundleV1, InstructionExecutionError> {
    deploy_uploaded_model_service(state_transaction)?;
    let digest = ManifestDigest::new([digest_byte; 32]);
    insert_uploaded_model_pin(state_transaction, digest, PinStatus::Approved(1));
    Ok(sample_uploaded_model_bundle("portal", digest))
}

fn register_uploaded_model_bundle(
    state_transaction: &mut StateTransaction<'_, '_>,
    digest_byte: u8,
) -> Result<SoraUploadedModelBundleV1, InstructionExecutionError> {
    let bundle = prepare_uploaded_model_bundle(state_transaction, digest_byte)?;
    uploaded_model_bundle_registration(&bundle).execute(&ALICE_ID, state_transaction)?;
    Ok(bundle)
}

fn sample_uploaded_model_finalize_instruction(
    bundle: &SoraUploadedModelBundleV1,
    artifact_id: &str,
    bundle_root: Hash,
) -> isi::FinalizeSoracloudUploadedModelBundle {
    let service_name = bundle.service_name.clone();
    let weight_artifact_hash = Hash::new(b"weights");
    let training_config_hash = Hash::new(b"training-config");
    let reproducibility_hash = Hash::new(b"reproducibility");
    let provenance_attestation_hash = Hash::new(b"provenance-attestation");
    isi::FinalizeSoracloudUploadedModelBundle {
        service_name: service_name.clone(),
        model_name: "vision_model".to_string(),
        model_id: bundle.model_id.clone(),
        artifact_id: artifact_id.to_string(),
        weight_version: bundle.weight_version.clone(),
        bundle_root,
        weight_artifact_hash,
        dataset_ref: "dataset://upload".to_string(),
        training_config_hash,
        reproducibility_hash,
        provenance_attestation_hash,
        provenance: uploaded_model_finalize_provenance(
            &service_name,
            "vision_model",
            &bundle.model_id,
            artifact_id,
            &bundle.weight_version,
            bundle_root,
            weight_artifact_hash,
            "dataset://upload",
            training_config_hash,
            reproducibility_hash,
            provenance_attestation_hash,
        ),
    }
}

fn assert_uploaded_model_bundle_absent(
    state_transaction: &StateTransaction<'_, '_>,
    model_id: &str,
) {
    assert!(
        state_transaction
            .world
            .soracloud_uploaded_model_bundles
            .get(&("portal".to_string(), model_id.to_string(), "v1".to_string(),))
            .is_none()
    );
}

fn assert_uploaded_model_artifact_absent(
    state_transaction: &StateTransaction<'_, '_>,
    artifact_id: &str,
) {
    assert!(
        state_transaction
            .world
            .soracloud_model_artifacts
            .get(&("portal".to_string(), artifact_id.to_string()))
            .is_none()
    );
}

fn assert_uploaded_model_registry_absent(state_transaction: &StateTransaction<'_, '_>) {
    assert!(
        state_transaction
            .world
            .soracloud_model_registries
            .get(&("portal".to_string(), "vision_model".to_string()))
            .is_none()
    );
}

fn sample_agent_manifest_with_capabilities(
    apartment_name: &str,
    extra_capabilities: &[&str],
) -> AgentApartmentManifestV1 {
    let fixture_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/soracloud/agent_apartment_manifest_v1.json");
    let fixture = std::fs::read_to_string(&fixture_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", fixture_path.display()));
    let mut manifest: AgentApartmentManifestV1 = norito::json::from_str(&fixture).expect_value();
    manifest.apartment_name = apartment_name.parse().expect_value();
    for capability in extra_capabilities {
        let capability = capability.parse().expect_value();
        if !manifest.policy_capabilities.contains(&capability) {
            manifest.policy_capabilities.push(capability);
        }
    }
    manifest.validate().expect_value();
    manifest
}

fn agent_deploy_provenance(
    manifest: AgentApartmentManifestV1,
    lease_ticks: u64,
    autonomy_budget_units: u64,
) -> ManifestProvenance {
    let payload =
        encode_agent_deploy_provenance_payload(manifest, lease_ticks, Some(autonomy_budget_units))
            .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

#[allow(clippy::too_many_arguments)]
fn training_start_provenance(
    service_name: &iroha_data_model::name::Name,
    model_name: &str,
    job_id: &str,
    worker_group_size: u16,
    target_steps: u32,
    checkpoint_interval_steps: u32,
    max_retries: u8,
    step_compute_units: u64,
    compute_budget_units: u64,
    storage_budget_bytes: u64,
) -> ManifestProvenance {
    let payload = encode_training_job_start_provenance_payload(
        service_name.as_ref(),
        model_name,
        job_id,
        worker_group_size,
        target_steps,
        checkpoint_interval_steps,
        max_retries,
        step_compute_units,
        compute_budget_units,
        storage_budget_bytes,
    )
    .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

fn training_checkpoint_provenance(
    service_name: &iroha_data_model::name::Name,
    job_id: &str,
    completed_step: u32,
    checkpoint_size_bytes: u64,
    metrics_hash: Hash,
) -> ManifestProvenance {
    let payload = encode_training_job_checkpoint_provenance_payload(
        service_name.as_ref(),
        job_id,
        completed_step,
        checkpoint_size_bytes,
        metrics_hash,
    )
    .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

fn training_retry_provenance(
    service_name: &iroha_data_model::name::Name,
    job_id: &str,
    reason: &str,
) -> ManifestProvenance {
    let payload =
        encode_training_job_retry_provenance_payload(service_name.as_ref(), job_id, reason)
            .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

#[allow(clippy::too_many_arguments)]
fn model_artifact_provenance(
    service_name: &iroha_data_model::name::Name,
    model_name: &str,
    training_job_id: &str,
    weight_artifact_hash: Hash,
    dataset_ref: &str,
    training_config_hash: Hash,
    reproducibility_hash: Hash,
    provenance_attestation_hash: Hash,
) -> ManifestProvenance {
    let payload = encode_model_artifact_register_provenance_payload(
        service_name.as_ref(),
        model_name,
        training_job_id,
        weight_artifact_hash,
        dataset_ref,
        training_config_hash,
        reproducibility_hash,
        provenance_attestation_hash,
    )
    .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

#[allow(clippy::too_many_arguments)]
fn model_weight_register_provenance(
    service_name: &iroha_data_model::name::Name,
    model_name: &str,
    weight_version: &str,
    training_job_id: &str,
    parent_version: Option<&str>,
    weight_artifact_hash: Hash,
    dataset_ref: &str,
    training_config_hash: Hash,
    reproducibility_hash: Hash,
    provenance_attestation_hash: Hash,
) -> ManifestProvenance {
    let payload = encode_model_weight_register_provenance_payload(
        service_name.as_ref(),
        model_name,
        weight_version,
        training_job_id,
        parent_version,
        weight_artifact_hash,
        dataset_ref,
        training_config_hash,
        reproducibility_hash,
        provenance_attestation_hash,
    )
    .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

fn model_weight_promote_provenance(
    service_name: &iroha_data_model::name::Name,
    model_name: &str,
    weight_version: &str,
    gate_approved: bool,
    gate_report_hash: Hash,
) -> ManifestProvenance {
    let payload = encode_model_weight_promote_provenance_payload(
        service_name.as_ref(),
        model_name,
        weight_version,
        gate_approved,
        gate_report_hash,
    )
    .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

fn model_weight_rollback_provenance(
    service_name: &iroha_data_model::name::Name,
    model_name: &str,
    target_version: &str,
    reason: &str,
) -> ManifestProvenance {
    let payload = encode_model_weight_rollback_provenance_payload(
        service_name.as_ref(),
        model_name,
        target_version,
        reason,
    )
    .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

#[allow(clippy::too_many_arguments)]
fn hf_shared_lease_join_provenance(
    repo_id: &str,
    resolved_revision: &str,
    model_name: &str,
    service_name: &iroha_data_model::name::Name,
    apartment_name: Option<&iroha_data_model::name::Name>,
    storage_class: StorageClass,
    lease_term_ms: u64,
    lease_asset_definition_id: &AssetDefinitionId,
    base_fee: &Quantity,
) -> ManifestProvenance {
    hf_shared_lease_join_provenance_for(
        &ALICE_KEYPAIR,
        repo_id,
        resolved_revision,
        model_name,
        service_name,
        apartment_name,
        storage_class,
        lease_term_ms,
        lease_asset_definition_id,
        base_fee,
    )
}

#[allow(clippy::too_many_arguments)]
fn hf_shared_lease_join_provenance_for(
    key_pair: &KeyPair,
    repo_id: &str,
    resolved_revision: &str,
    model_name: &str,
    service_name: &iroha_data_model::name::Name,
    apartment_name: Option<&iroha_data_model::name::Name>,
    storage_class: StorageClass,
    lease_term_ms: u64,
    lease_asset_definition_id: &AssetDefinitionId,
    base_fee: &Quantity,
) -> ManifestProvenance {
    let payload = encode_hf_shared_lease_join_provenance_payload(
        repo_id,
        resolved_revision,
        model_name,
        service_name.as_ref(),
        apartment_name.map(iroha_data_model::name::Name::as_ref),
        storage_class,
        lease_term_ms,
        lease_asset_definition_id,
        base_fee,
    )
    .expect_value();
    ManifestProvenance {
        signer: key_pair.public_key().clone(),
        signature: checked_signature(key_pair.private_key(), &payload),
    }
}

#[allow(clippy::too_many_arguments)]
fn hf_shared_lease_renew_provenance(
    repo_id: &str,
    resolved_revision: &str,
    model_name: &str,
    service_name: &iroha_data_model::name::Name,
    apartment_name: Option<&iroha_data_model::name::Name>,
    storage_class: StorageClass,
    lease_term_ms: u64,
    lease_asset_definition_id: &AssetDefinitionId,
    base_fee: &Quantity,
) -> ManifestProvenance {
    let payload = encode_hf_shared_lease_renew_provenance_payload(
        repo_id,
        resolved_revision,
        model_name,
        service_name.as_ref(),
        apartment_name.map(iroha_data_model::name::Name::as_ref),
        storage_class,
        lease_term_ms,
        lease_asset_definition_id,
        base_fee,
    )
    .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

#[allow(clippy::too_many_arguments)]
fn standard_hf_shared_lease_join(
    repo_id: &str,
    resolved_revision: &str,
    model_name: &str,
    service_name: &iroha_data_model::name::Name,
    storage_class: StorageClass,
    lease_term_ms: u64,
    lease_asset_definition_id: &AssetDefinitionId,
    base_fee: &Quantity,
) -> isi::JoinSoracloudHfSharedLease {
    isi::JoinSoracloudHfSharedLease {
        repo_id: repo_id.to_owned(),
        resolved_revision: resolved_revision.to_owned(),
        model_name: model_name.to_owned(),
        service_name: service_name.clone(),
        apartment_name: None,
        storage_class,
        lease_term_ms,
        lease_asset_definition_id: lease_asset_definition_id.clone(),
        base_fee: base_fee.clone(),
        resource_profile: Some(sample_hf_resource_profile()),
        max_compute_reservation_fee: sample_hf_compute_reservation_cap(lease_term_ms),
        provenance: hf_shared_lease_join_provenance(
            repo_id,
            resolved_revision,
            model_name,
            service_name,
            None,
            storage_class,
            lease_term_ms,
            lease_asset_definition_id,
            base_fee,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn standard_hf_shared_lease_renewal(
    repo_id: &str,
    resolved_revision: &str,
    model_name: &str,
    service_name: &iroha_data_model::name::Name,
    storage_class: StorageClass,
    lease_term_ms: u64,
    lease_asset_definition_id: &AssetDefinitionId,
    base_fee: &Quantity,
) -> isi::RenewSoracloudHfSharedLease {
    isi::RenewSoracloudHfSharedLease {
        repo_id: repo_id.to_owned(),
        resolved_revision: resolved_revision.to_owned(),
        model_name: model_name.to_owned(),
        service_name: service_name.clone(),
        apartment_name: None,
        storage_class,
        lease_term_ms,
        lease_asset_definition_id: lease_asset_definition_id.clone(),
        base_fee: base_fee.clone(),
        resource_profile: Some(sample_hf_resource_profile()),
        provenance: hf_shared_lease_renew_provenance(
            repo_id,
            resolved_revision,
            model_name,
            service_name,
            None,
            storage_class,
            lease_term_ms,
            lease_asset_definition_id,
            base_fee,
        ),
    }
}

fn hf_shared_lease_leave_provenance(
    repo_id: &str,
    resolved_revision: &str,
    storage_class: StorageClass,
    lease_term_ms: u64,
    service_name: Option<&iroha_data_model::name::Name>,
    apartment_name: Option<&iroha_data_model::name::Name>,
) -> ManifestProvenance {
    let payload = encode_hf_shared_lease_leave_provenance_payload(
        repo_id,
        resolved_revision,
        storage_class,
        lease_term_ms,
        service_name.map(iroha_data_model::name::Name::as_ref),
        apartment_name.map(iroha_data_model::name::Name::as_ref),
    )
    .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

fn sample_hf_resource_profile() -> SoraHfResourceProfileV1 {
    SoraHfResourceProfileV1 {
        required_model_bytes: 1024 * 1024 * 1024,
        backend_family: SoraHfBackendFamilyV1::Transformers,
        model_format: SoraHfModelFormatV1::Safetensors,
        disk_cache_bytes_floor: 1024 * 1024 * 1024,
        ram_bytes_floor: 2 * 1024 * 1024 * 1024,
        vram_bytes_floor: 0,
    }
}

fn sample_hf_compute_reservation_cap(lease_term_ms: u64) -> Quantity {
    hf_shared_lease_max_compute_reservation_fee_v1(&sample_hf_resource_profile(), lease_term_ms)
        .expect_value()
}

#[test]
fn hf_compute_reservation_cap_covers_every_v1_host_tariff_and_size_bucket() {
    let gib = 1024_u64 * 1024 * 1024;
    let profiles = [
        SoraHfResourceProfileV1 {
            required_model_bytes: 2 * gib,
            backend_family: SoraHfBackendFamilyV1::Transformers,
            model_format: SoraHfModelFormatV1::Safetensors,
            disk_cache_bytes_floor: 2 * gib,
            ram_bytes_floor: 4 * gib,
            vram_bytes_floor: 0,
        },
        SoraHfResourceProfileV1 {
            required_model_bytes: 3 * gib,
            backend_family: SoraHfBackendFamilyV1::Transformers,
            model_format: SoraHfModelFormatV1::Safetensors,
            disk_cache_bytes_floor: 4 * gib,
            ram_bytes_floor: 4 * gib,
            vram_bytes_floor: 0,
        },
        SoraHfResourceProfileV1 {
            required_model_bytes: 9 * gib,
            backend_family: SoraHfBackendFamilyV1::Transformers,
            model_format: SoraHfModelFormatV1::Safetensors,
            disk_cache_bytes_floor: 12 * gib,
            ram_bytes_floor: 16 * gib,
            vram_bytes_floor: 0,
        },
    ];

    for profile in profiles {
        let cap = hf_shared_lease_max_compute_reservation_fee_v1(&profile, u64::MAX).expect_value();
        for policy in hf_host_class_policies() {
            let per_host =
                hf_host_class_reservation_fee(policy.host_class, &profile).expect_value();
            let total = (0..hf_adaptive_target_host_count(&profile))
                .try_fold(Quantity::zero(), |total, _| total.checked_add(&per_host))
                .expect_value();
            assert!(
                total <= cap,
                "{total} for {} exceeds canonical cap {cap}",
                policy.host_class
            );
        }
    }
}

fn sample_hf_placement_record(pool_id: Hash, placement_id: Hash) -> SoraHfPlacementRecordV1 {
    SoraHfPlacementRecordV1 {
        schema_version: SORA_HF_PLACEMENT_RECORD_VERSION_V1,
        placement_id,
        source_id: Hash::new(b"sample-placement-source"),
        pool_id,
        status: SoraHfPlacementStatusV1::Ready,
        selection_seed_hash: Hash::new(b"sample-placement-seed"),
        resource_profile: sample_hf_resource_profile(),
        eligible_validator_count: 1,
        adaptive_target_host_count: 1,
        assigned_hosts: vec![SoraHfPlacementHostAssignmentV1 {
            validator_account_id: ALICE_ID.clone(),
            peer_id: "12D3KooWPlacementTestPeer".to_string(),
            role: SoraHfPlacementHostRoleV1::Primary,
            status: SoraHfPlacementHostStatusV1::Warm,
            host_class: "cpu.large".to_string(),
        }],
        total_reservation_fee: "0.000001".parse().expect_value(),
        last_rebalance_at_ms: 100,
        last_error: None,
    }
}

fn sample_model_host_capability(
    validator_account_id: AccountId,
    advertised_at_ms: u64,
    heartbeat_expires_at_ms: u64,
) -> SoraModelHostCapabilityRecordV1 {
    SoraModelHostCapabilityRecordV1 {
        schema_version: SORA_MODEL_HOST_CAPABILITY_RECORD_VERSION_V1,
        validator_account_id,
        peer_id: "12D3KooWCoreTestPeer".to_string(),
        supported_backends: std::collections::BTreeSet::from([SoraHfBackendFamilyV1::Transformers]),
        supported_formats: std::collections::BTreeSet::from([SoraHfModelFormatV1::Safetensors]),
        max_model_bytes: 8 * 1024 * 1024 * 1024,
        max_disk_cache_bytes: 32 * 1024 * 1024 * 1024,
        max_ram_bytes: 32 * 1024 * 1024 * 1024,
        max_vram_bytes: 0,
        max_concurrent_resident_models: 2,
        host_class: "cpu.large".to_string(),
        advertised_at_ms,
        heartbeat_expires_at_ms,
    }
}

fn seed_model_host_reconciliation_scenario(
    state_transaction: &mut StateTransaction<'_, '_>,
    charlie_id: &AccountId,
    pool_id: Hash,
) -> Result<(), InstructionExecutionError> {
    insert_active_public_lane_validator(state_transaction, BOB_ID.clone(), 900);
    insert_active_public_lane_validator(state_transaction, charlie_id.clone(), 800);

    let alice_capability = sample_model_host_capability(ALICE_ID.clone(), 10, 110);
    let mut bob_capability = sample_model_host_capability(BOB_ID.clone(), 10, 500);
    bob_capability.peer_id = "12D3KooWBobHostTestPeer".to_owned();
    let mut charlie_capability = sample_model_host_capability(charlie_id.clone(), 10, 500);
    charlie_capability.peer_id = "12D3KooWCharlieHostTestPeer".to_owned();
    record_model_host_capability(state_transaction, alice_capability.clone())?;
    record_model_host_capability(state_transaction, bob_capability.clone())?;
    record_model_host_capability(state_transaction, charlie_capability)?;
    let source_id = Hash::new(b"source");
    record_hf_shared_lease_pool(
        state_transaction,
        sample_hf_shared_lease_pool_record(pool_id, source_id, 100),
    )?;
    let mut placement = sample_hf_placement_record(pool_id, Hash::new(b"placement"));
    placement.source_id = source_id;
    placement.selection_seed_hash = Hash::new(b"seed");
    placement.eligible_validator_count = 3;
    placement.adaptive_target_host_count = 2;
    placement.assigned_hosts = vec![
        SoraHfPlacementHostAssignmentV1 {
            validator_account_id: ALICE_ID.clone(),
            peer_id: alice_capability.peer_id,
            role: SoraHfPlacementHostRoleV1::Primary,
            status: SoraHfPlacementHostStatusV1::Warm,
            host_class: alice_capability.host_class,
        },
        SoraHfPlacementHostAssignmentV1 {
            validator_account_id: BOB_ID.clone(),
            peer_id: bob_capability.peer_id,
            role: SoraHfPlacementHostRoleV1::Replica,
            status: SoraHfPlacementHostStatusV1::Warm,
            host_class: bob_capability.host_class,
        },
    ];
    placement.total_reservation_fee = "0.000003".parse().expect_value();
    record_hf_placement(state_transaction, placement)
}

fn model_host_advertise_provenance(
    capability: &SoraModelHostCapabilityRecordV1,
) -> ManifestProvenance {
    model_host_advertise_provenance_for(&ALICE_KEYPAIR, capability)
}

fn model_host_advertise_provenance_for(
    key_pair: &KeyPair,
    capability: &SoraModelHostCapabilityRecordV1,
) -> ManifestProvenance {
    let payload = encode_model_host_advertise_provenance_payload(capability).expect_value();
    ManifestProvenance {
        signer: key_pair.public_key().clone(),
        signature: checked_signature(key_pair.private_key(), &payload),
    }
}

fn model_host_heartbeat_provenance(
    validator_account_id: &AccountId,
    heartbeat_expires_at_ms: u64,
) -> ManifestProvenance {
    let payload = encode_model_host_heartbeat_provenance_payload(
        validator_account_id,
        heartbeat_expires_at_ms,
    )
    .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

#[test]
fn model_host_heartbeat_verifier_rejects_cross_purpose_replay() {
    let heartbeat_expires_at_ms = 160_000;
    let valid = model_host_heartbeat_provenance(&ALICE_ID, heartbeat_expires_at_ms);
    verify_model_host_heartbeat_provenance(&ALICE_ID, &ALICE_ID, heartbeat_expires_at_ms, &valid)
        .expect_value();

    let semantic_payload =
        norito::encode_canonical(&(ALICE_ID.clone(), heartbeat_expires_at_ms)).expect_value();
    let wrong_purpose_preimage = encode_soracloud_runtime_provenance_preimage_v1(
        SoracloudRuntimeProvenancePurposeV1::InrouHostAdvert,
        &semantic_payload,
    )
    .expect_value();
    let replay = ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &wrong_purpose_preimage),
    };

    let error = verify_model_host_heartbeat_provenance(
        &ALICE_ID,
        &ALICE_ID,
        heartbeat_expires_at_ms,
        &replay,
    )
    .expect_error();
    assert_invalid_parameter_contains(
        error,
        "model host heartbeat provenance signature verification failed",
    );
}

fn model_host_withdraw_provenance(validator_account_id: &AccountId) -> ManifestProvenance {
    let payload =
        encode_model_host_withdraw_provenance_payload(validator_account_id).expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

#[test]
fn prorated_window_fee_preserves_subnano_decimal_scale() {
    let fee = "0.000000000002".parse::<Quantity>().expect_value();

    let prorated = prorated_window_fee(&fee, 1, 2).expect_value();

    assert_eq!(
        prorated,
        "0.000000000001".parse::<Quantity>().expect_value()
    );
}

#[test]
fn prorated_window_fee_rejects_zero_lease_term() {
    let error = prorated_window_fee(&Quantity::one(), 1, 0).expect_error();

    assert_invalid_parameter_contains(error, "zero lease term");
}

#[test]
fn prorated_window_fee_rejects_decimal_domain_overflow() {
    let maximum = "6703903964971298549787012499102923063739682910296196688861780721860882015036773488400937149083451713845015929093243025426876941405973284973216824503042047"
        .parse::<Quantity>()
        .expect_value();

    let error = prorated_window_fee(&maximum, u64::MAX, 1).expect_error();

    assert_invalid_parameter_contains(error, "prorated fee calculation failed");
}

#[test]
fn divide_quantity_by_member_count_rejects_zero_members() {
    let error =
        divide_quantity_by_member_count(&Quantity::one(), 0, "adversarial shared-lease division")
            .expect_error();

    assert_invalid_parameter_contains(error, "must be greater than zero");
}

#[test]
fn next_soracloud_audit_sequence_includes_hf_shared_lease_events() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    stx.world.soracloud_hf_shared_lease_audit_events.insert(
        9,
        SoraHfSharedLeaseAuditEventV1 {
            schema_version: SORA_HF_SHARED_LEASE_AUDIT_EVENT_VERSION_V1,
            sequence: 9,
            action: SoraHfSharedLeaseActionV1::CreateWindow,
            pool_id: Hash::new(b"hf-pool"),
            source_id: Hash::new(b"hf-source"),
            account_id: ALICE_ID.clone(),
            occurred_at_ms: 10,
            active_member_count: 1,
            charged: "0.00001".parse().expect_value(),
            refunded: Quantity::zero(),
            lease_expires_at_ms: 20,
            service_name: Some("vision_portal".to_owned()),
            apartment_name: Some("ops_agent".to_owned()),
        },
    );

    assert_eq!(next_soracloud_audit_sequence(&stx), 10);
    Ok(())
}

#[test]
fn model_host_advertise_and_withdraw_updates_authoritative_state() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;

    let advertise_header = sample_block_header();
    let mut advertise_block = state.block(advertise_header);
    let mut advertise_tx = advertise_block.transaction();
    let capability = sample_model_host_capability(ALICE_ID.clone(), 10, 110);
    isi::AdvertiseSoracloudModelHost {
        capability: capability.clone(),
        provenance: model_host_advertise_provenance(&capability),
    }
    .execute(&ALICE_ID, &mut advertise_tx)?;
    advertise_tx.apply();
    advertise_block.commit()?;

    let view = state.view();
    let advertised = view
        .world()
        .soracloud_model_host_capabilities()
        .get(&ALICE_ID)
        .expect_value();
    assert_eq!(advertised.peer_id, capability.peer_id);

    let withdraw_header = sample_block_header();
    let mut withdraw_block = state.block(withdraw_header);
    let mut withdraw_tx = withdraw_block.transaction();
    isi::WithdrawSoracloudModelHost {
        validator_account_id: ALICE_ID.clone(),
        provenance: model_host_withdraw_provenance(&ALICE_ID),
    }
    .execute(&ALICE_ID, &mut withdraw_tx)?;
    withdraw_tx.apply();
    withdraw_block.commit()?;

    let view = state.view();
    assert!(
        view.world()
            .soracloud_model_host_capabilities()
            .get(&ALICE_ID)
            .is_none()
    );
    Ok(())
}

#[test]
fn load_hf_placement_by_placement_id_rejects_duplicate_authoritative_state()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;

    let header = sample_block_header();
    let mut state_block = state.block(header);
    let mut state_transaction = state_block.transaction();
    let placement_id = Hash::new(b"duplicate-placement");
    let first = sample_hf_placement_record(Hash::new(b"duplicate-pool-a"), placement_id);
    let second = sample_hf_placement_record(Hash::new(b"duplicate-pool-b"), placement_id);
    state_transaction
        .world
        .soracloud_hf_placements
        .insert(first.pool_id, first);
    state_transaction
        .world
        .soracloud_hf_placements
        .insert(second.pool_id, second);

    let err = load_hf_placement_by_placement_id(&state_transaction, &placement_id).expect_error();
    assert_invariant_contains(err, "duplicated in authoritative state");
    Ok(())
}

#[test]
fn hf_ranked_validator_score_uses_digest_prefix_entropy() -> Result<(), eyre::Report> {
    let seed_hash = Hash::new(b"placement-ranking-seed");
    let stake_weight = 7_u128;
    let payload = norito::to_bytes(&(seed_hash, ALICE_ID.clone()))?;
    let expected_digest = *Hash::new(payload).as_ref();
    let mut expected_entropy_bytes = [0_u8; 16];
    expected_entropy_bytes.copy_from_slice(&expected_digest[..16]);
    let expected_entropy = u128::from_be_bytes(expected_entropy_bytes).saturating_add(1);

    let (score, digest) = hf_ranked_validator_score(&seed_hash, &ALICE_ID, stake_weight)?;

    assert_eq!(digest, expected_digest);
    assert_eq!(score, expected_entropy.saturating_mul(stake_weight));
    Ok(())
}

#[test]
fn u64_bit_width_reports_zero_and_boundary_widths() {
    assert_eq!(u64_bit_width(0), 0);
    assert_eq!(u64_bit_width(1), 1);
    assert_eq!(u64_bit_width(0xff), 8);
    assert_eq!(u64_bit_width(u64::MAX), 64);
}

#[test]
fn model_host_heartbeat_marks_assigned_placement_warm() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;

    let advertise_header = sample_block_header();
    let mut advertise_block = state.block(advertise_header);
    let mut advertise_tx = advertise_block.transaction();
    let capability = sample_model_host_capability(ALICE_ID.clone(), 10, 110);
    isi::AdvertiseSoracloudModelHost {
        capability: capability.clone(),
        provenance: model_host_advertise_provenance(&capability),
    }
    .execute(&ALICE_ID, &mut advertise_tx)?;
    let mut placement = sample_hf_placement_record(Hash::new(b"pool"), Hash::new(b"placement"));
    placement.source_id = Hash::new(b"source");
    placement.status = SoraHfPlacementStatusV1::Warming;
    placement.selection_seed_hash = Hash::new(b"seed");
    placement.resource_profile = SoraHfResourceProfileV1 {
        required_model_bytes: 1_024,
        backend_family: SoraHfBackendFamilyV1::Transformers,
        model_format: SoraHfModelFormatV1::Safetensors,
        disk_cache_bytes_floor: 2_048,
        ram_bytes_floor: 2_048,
        vram_bytes_floor: 0,
    };
    placement.assigned_hosts[0]
        .peer_id
        .clone_from(&capability.peer_id);
    placement.assigned_hosts[0].status = SoraHfPlacementHostStatusV1::Warming;
    placement.assigned_hosts[0]
        .host_class
        .clone_from(&capability.host_class);
    placement.last_rebalance_at_ms = 10;
    record_hf_placement(&mut advertise_tx, placement)?;
    advertise_tx.apply();
    advertise_block.commit()?;

    let heartbeat_header = sample_block_header();
    let mut heartbeat_block = state.block(heartbeat_header);
    let mut heartbeat_tx = heartbeat_block.transaction();
    isi::HeartbeatSoracloudModelHost {
        validator_account_id: ALICE_ID.clone(),
        heartbeat_expires_at_ms: 510,
        provenance: model_host_heartbeat_provenance(&ALICE_ID, 510),
    }
    .execute(&ALICE_ID, &mut heartbeat_tx)?;
    heartbeat_tx.apply();
    heartbeat_block.commit()?;

    let view = state.view();
    let placement = view
        .world()
        .soracloud_hf_placements()
        .get(&Hash::new(b"pool"))
        .expect_value();
    assert_eq!(placement.status, SoraHfPlacementStatusV1::Ready);
    assert_eq!(
        placement.assigned_hosts[0].status,
        SoraHfPlacementHostStatusV1::Warm
    );
    Ok(())
}

#[test]
fn model_host_readvertise_updates_assigned_placement_metadata() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let pool_id = Hash::new(b"placement-pool");

    let initial_header = sample_block_header_at(100);
    let mut initial_block = state.block(initial_header);
    let mut initial_tx = initial_block.transaction();
    let capability = sample_model_host_capability(ALICE_ID.clone(), 100, 1_000);
    isi::AdvertiseSoracloudModelHost {
        capability: capability.clone(),
        provenance: model_host_advertise_provenance(&capability),
    }
    .execute(&ALICE_ID, &mut initial_tx)?;
    record_hf_shared_lease_pool(
        &mut initial_tx,
        sample_hf_shared_lease_pool_record(pool_id, Hash::new(b"metadata-source"), 100),
    )?;
    let mut placement = sample_hf_placement_record(pool_id, Hash::new(b"metadata-placement"));
    placement.source_id = Hash::new(b"metadata-source");
    placement.selection_seed_hash = Hash::new(b"metadata-seed");
    placement.assigned_hosts[0]
        .peer_id
        .clone_from(&capability.peer_id);
    placement.assigned_hosts[0]
        .host_class
        .clone_from(&capability.host_class);
    record_hf_placement(&mut initial_tx, placement)?;
    initial_tx.apply();
    initial_block.commit()?;

    let updated_header = sample_block_header_at(200);
    let mut updated_block = state.block(updated_header);
    let mut updated_tx = updated_block.transaction();
    let mut updated_capability = capability.clone();
    updated_capability.advertised_at_ms = 200;
    updated_capability.heartbeat_expires_at_ms = 1_200;
    updated_capability.peer_id = "12D3KooWUpdatedMetadataPeer".to_string();
    updated_capability.host_class = "cpu.small".to_string();
    isi::AdvertiseSoracloudModelHost {
        capability: updated_capability.clone(),
        provenance: model_host_advertise_provenance(&updated_capability),
    }
    .execute(&ALICE_ID, &mut updated_tx)?;
    updated_tx.apply();
    updated_block.commit()?;

    let view = state.view();
    let advertised = view
        .world()
        .soracloud_model_host_capabilities()
        .get(&ALICE_ID)
        .expect_value();
    assert_eq!(advertised.peer_id, updated_capability.peer_id);
    assert_eq!(advertised.host_class, updated_capability.host_class);
    let placement = view
        .world()
        .soracloud_hf_placements()
        .get(&pool_id)
        .expect_value();
    assert_eq!(placement.last_rebalance_at_ms, 200);
    assert_eq!(
        placement.total_reservation_fee,
        "0.0000005".parse::<Quantity>().expect_value()
    );
    assert_eq!(placement.assigned_hosts.len(), 1);
    assert_eq!(
        placement.assigned_hosts[0].peer_id,
        updated_capability.peer_id
    );
    assert_eq!(
        placement.assigned_hosts[0].host_class,
        updated_capability.host_class
    );
    Ok(())
}

#[test]
fn reconcile_soracloud_model_hosts_promotes_warm_replica_after_primary_expiry()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let charlie_id = AccountId::new(checked_keypair().public_key().clone());
    let pool_id = Hash::new(b"pool");

    let initial_header = sample_block_header_at(100);
    let mut initial_block = state.block(initial_header);
    let mut initial_tx = initial_block.transaction();
    seed_model_host_reconciliation_scenario(&mut initial_tx, &charlie_id, pool_id)?;
    initial_tx.apply();
    initial_block.commit()?;

    let reconcile_header = sample_block_header_at(111);
    let mut reconcile_block = state.block(reconcile_header);
    let mut reconcile_tx = reconcile_block.transaction();
    isi::ReconcileSoracloudModelHosts.execute(&ALICE_ID, &mut reconcile_tx)?;
    reconcile_tx.apply();
    reconcile_block.commit()?;

    let view = state.view();
    let host_violation_evidence = view
        .world()
        .soracloud_model_host_violation_evidence()
        .iter()
        .map(|(_evidence_id, record)| record.clone())
        .collect::<Vec<_>>();
    let placement = view
        .world()
        .soracloud_hf_placements()
        .get(&pool_id)
        .expect_value();
    assert_eq!(placement.status, SoraHfPlacementStatusV1::Degraded);
    assert_eq!(placement.eligible_validator_count, 2);
    assert_eq!(placement.last_rebalance_at_ms, 111);
    assert_eq!(
        placement.last_error.as_deref(),
        Some("assigned host heartbeat expired")
    );
    assert_eq!(placement.assigned_hosts.len(), 2);
    assert_eq!(
        placement.assigned_hosts[0].validator_account_id,
        BOB_ID.clone()
    );
    assert_eq!(
        placement.assigned_hosts[0].role,
        SoraHfPlacementHostRoleV1::Primary
    );
    assert_eq!(
        placement.assigned_hosts[0].status,
        SoraHfPlacementHostStatusV1::Warm
    );
    assert_eq!(placement.assigned_hosts[1].validator_account_id, charlie_id);
    assert_eq!(
        placement.assigned_hosts[1].role,
        SoraHfPlacementHostRoleV1::Replica
    );
    assert_eq!(
        placement.assigned_hosts[1].status,
        SoraHfPlacementHostStatusV1::Warming
    );
    assert!(
        placement
            .assigned_hosts
            .iter()
            .all(|assignment| assignment.validator_account_id != ALICE_ID.clone())
    );
    assert_eq!(host_violation_evidence.len(), 1);
    assert_eq!(
        host_violation_evidence[0].kind,
        SoraModelHostViolationKindV1::AssignedHeartbeatMiss
    );
    assert_eq!(host_violation_evidence[0].strike_count, 1);
    assert!(!host_violation_evidence[0].penalty_applied);
    Ok(())
}

#[test]
fn reconcile_soracloud_model_hosts_is_idempotent_after_primary_eviction() -> Result<(), eyre::Report>
{
    let state = sample_soracloud_state()?;
    let charlie_id = AccountId::new(checked_keypair().public_key().clone());
    let pool_id = Hash::new(b"pool");

    let initial_header = sample_block_header_at(100);
    let mut initial_block = state.block(initial_header);
    let mut initial_tx = initial_block.transaction();
    seed_model_host_reconciliation_scenario(&mut initial_tx, &charlie_id, pool_id)?;
    initial_tx.apply();
    initial_block.commit()?;

    let first_reconcile_header = sample_block_header_at(111);
    let mut first_reconcile_block = state.block(first_reconcile_header);
    let mut first_reconcile_tx = first_reconcile_block.transaction();
    isi::ReconcileSoracloudModelHosts.execute(&ALICE_ID, &mut first_reconcile_tx)?;
    first_reconcile_tx.apply();
    first_reconcile_block.commit()?;

    let placement_after_first = state
        .view()
        .world()
        .soracloud_hf_placements()
        .get(&pool_id)
        .expect_value()
        .clone();

    let second_reconcile_header = sample_block_header_at(222);
    let mut second_reconcile_block = state.block(second_reconcile_header);
    let mut second_reconcile_tx = second_reconcile_block.transaction();
    isi::ReconcileSoracloudModelHosts.execute(&ALICE_ID, &mut second_reconcile_tx)?;
    second_reconcile_tx.apply();
    second_reconcile_block.commit()?;

    let view = state.view();
    let placement_after_second = view
        .world()
        .soracloud_hf_placements()
        .get(&pool_id)
        .expect_value();
    assert_eq!(*placement_after_second, placement_after_first);
    Ok(())
}

#[test]
fn report_model_host_violation_slashes_and_evicts_warmup_no_show() -> Result<(), eyre::Report> {
    let mut state = sample_soracloud_state()?;
    let placement_id = Hash::new(b"warmup-placement");
    let pool_id = Hash::new(b"warmup-pool");
    let source_id = Hash::new(b"warmup-source");
    let stake_asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect_value(),
        "stake".parse().expect_value(),
    );
    state.nexus.get_mut().staking.stake_asset_id = stake_asset_definition_id.to_string();
    state.nexus.get_mut().staking.stake_escrow_account_id = ALICE_ID.to_string();
    state.nexus.get_mut().staking.slash_sink_account_id = ALICE_ID.to_string();

    let setup_header = sample_block_header_at(100);
    let mut setup_block = state.block(setup_header);
    let mut setup_tx = setup_block.transaction();
    configure_staking_assets_for_validator_slash_test(&mut setup_tx, &BOB_ID, 1_000)?;
    insert_active_public_lane_validator(&mut setup_tx, BOB_ID.clone(), 1_000);
    let mut bob_capability = sample_model_host_capability(BOB_ID.clone(), 10, 1_000);
    bob_capability.peer_id = "12D3KooWBobWarmupHost".to_string();
    record_model_host_capability(&mut setup_tx, bob_capability.clone())?;
    record_hf_shared_lease_pool(
        &mut setup_tx,
        sample_hf_shared_lease_pool_record(pool_id, source_id, 100),
    )?;
    let mut placement = sample_hf_placement_record(pool_id, placement_id);
    placement.source_id = source_id;
    placement.status = SoraHfPlacementStatusV1::Warming;
    placement.selection_seed_hash = Hash::new(b"warmup-seed");
    placement.assigned_hosts[0].validator_account_id = BOB_ID.clone();
    placement.assigned_hosts[0]
        .peer_id
        .clone_from(&bob_capability.peer_id);
    placement.assigned_hosts[0].status = SoraHfPlacementHostStatusV1::Warming;
    placement.assigned_hosts[0]
        .host_class
        .clone_from(&bob_capability.host_class);
    record_hf_placement(&mut setup_tx, placement)?;
    setup_tx.apply();
    setup_block.commit()?;

    let report_header = sample_block_header_at(200);
    let mut report_block = state.block(report_header);
    let mut report_tx = report_block.transaction();
    isi::ReportSoracloudModelHostViolation {
        validator_account_id: BOB_ID.clone(),
        kind: SoraModelHostViolationKindV1::WarmupNoShow,
        placement_id: Some(placement_id),
        detail: Some("warmup deadline exceeded".to_string()),
    }
    .execute(&ALICE_ID, &mut report_tx)?;
    report_tx.apply();
    report_block.commit()?;

    let view = state.view();
    let evidence = view
        .world()
        .soracloud_model_host_violation_evidence()
        .iter()
        .map(|(_evidence_id, record)| record.clone())
        .collect::<Vec<_>>();
    assert_eq!(evidence.len(), 1);
    assert_eq!(evidence[0].kind, SoraModelHostViolationKindV1::WarmupNoShow);
    assert_eq!(evidence[0].strike_count, 1);
    assert!(evidence[0].penalty_applied);
    assert!(evidence[0].host_evicted);
    assert!(evidence[0].slash_id.is_some());
    assert_eq!(evidence[0].pool_id, Some(pool_id));
    assert_eq!(evidence[0].source_id, Some(source_id));
    assert_eq!(evidence[0].window_started_at_ms, Some(100));
    assert!(
        view.world()
            .soracloud_model_host_capabilities()
            .get(&BOB_ID)
            .is_none()
    );
    let bob_validator = view
        .world()
        .public_lane_validators()
        .get(&(LaneId::SINGLE, BOB_ID.clone()))
        .expect_value();
    assert_eq!(bob_validator.total_stake, Quantity::from(950_u64));
    assert_eq!(bob_validator.self_stake, Quantity::from(950_u64));
    assert!(matches!(
        bob_validator.status,
        PublicLaneValidatorStatus::Slashed(_)
    ));
    Ok(())
}

#[test]
fn report_model_host_violation_applies_slash_when_heartbeat_miss_reaches_threshold()
-> Result<(), eyre::Report> {
    let mut state = sample_soracloud_state()?;
    let placement_id = Hash::new(b"heartbeat-placement");
    let pool_id = Hash::new(b"heartbeat-pool");
    let source_id = Hash::new(b"heartbeat-source");
    let stake_asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect_value(),
        "stake".parse().expect_value(),
    );
    state.nexus.get_mut().staking.stake_asset_id = stake_asset_definition_id.to_string();
    state.nexus.get_mut().staking.stake_escrow_account_id = ALICE_ID.to_string();
    state.nexus.get_mut().staking.slash_sink_account_id = ALICE_ID.to_string();
    state
        .nexus
        .get_mut()
        .hf_shared_leases
        .assigned_heartbeat_miss_strike_threshold = 2;

    let setup_header = sample_block_header_at(100);
    let mut setup_block = state.block(setup_header);
    let mut setup_tx = setup_block.transaction();
    configure_staking_assets_for_validator_slash_test(&mut setup_tx, &BOB_ID, 1_000)?;
    insert_active_public_lane_validator(&mut setup_tx, BOB_ID.clone(), 1_000);
    let mut bob_capability = sample_model_host_capability(BOB_ID.clone(), 10, 1_000);
    bob_capability.peer_id = "12D3KooWBobHeartbeatHost".to_string();
    record_model_host_capability(&mut setup_tx, bob_capability.clone())?;
    record_hf_shared_lease_pool(
        &mut setup_tx,
        sample_hf_shared_lease_pool_record(pool_id, source_id, 100),
    )?;
    let mut placement = sample_hf_placement_record(pool_id, placement_id);
    placement.source_id = source_id;
    placement.selection_seed_hash = Hash::new(b"heartbeat-seed");
    placement.assigned_hosts[0].validator_account_id = BOB_ID.clone();
    placement.assigned_hosts[0]
        .peer_id
        .clone_from(&bob_capability.peer_id);
    placement.assigned_hosts[0]
        .host_class
        .clone_from(&bob_capability.host_class);
    record_hf_placement(&mut setup_tx, placement)?;
    record_model_host_violation_evidence(
        &mut setup_tx,
        SoraModelHostViolationEvidenceRecordV1 {
            schema_version: SORA_MODEL_HOST_VIOLATION_EVIDENCE_RECORD_VERSION_V1,
            evidence_id: Hash::new(b"prior-heartbeat-evidence"),
            sequence: 1,
            validator_account_id: BOB_ID.clone(),
            kind: SoraModelHostViolationKindV1::AssignedHeartbeatMiss,
            placement_id: Some(placement_id),
            pool_id: Some(pool_id),
            source_id: Some(source_id),
            window_started_at_ms: Some(100),
            observed_at_ms: 150,
            detail: Some("first missed heartbeat".to_string()),
            strike_count: 1,
            penalty_applied: false,
            host_evicted: false,
            slash_id: None,
        },
    )?;
    setup_tx.apply();
    setup_block.commit()?;

    let report_header = sample_block_header_at(200);
    let mut report_block = state.block(report_header);
    let mut report_tx = report_block.transaction();
    isi::ReportSoracloudModelHostViolation {
        validator_account_id: BOB_ID.clone(),
        kind: SoraModelHostViolationKindV1::AssignedHeartbeatMiss,
        placement_id: Some(placement_id),
        detail: Some("second missed heartbeat".to_string()),
    }
    .execute(&ALICE_ID, &mut report_tx)?;
    report_tx.apply();
    report_block.commit()?;

    let view = state.view();
    let evidence = view
        .world()
        .soracloud_model_host_violation_evidence()
        .iter()
        .map(|(_evidence_id, record)| record.clone())
        .collect::<Vec<_>>();
    assert_eq!(evidence.len(), 2);
    let latest = evidence
        .into_iter()
        .max_by_key(|record| record.sequence)
        .expect_value();
    assert_eq!(
        latest.kind,
        SoraModelHostViolationKindV1::AssignedHeartbeatMiss
    );
    assert_eq!(latest.strike_count, 2);
    assert!(latest.penalty_applied);
    assert!(latest.host_evicted);
    assert!(latest.slash_id.is_some());
    assert!(
        view.world()
            .soracloud_model_host_capabilities()
            .get(&BOB_ID)
            .is_none()
    );
    let bob_validator = view
        .world()
        .public_lane_validators()
        .get(&(LaneId::SINGLE, BOB_ID.clone()))
        .expect_value();
    assert_eq!(bob_validator.total_stake, Quantity::from(975_u64));
    assert_eq!(bob_validator.self_stake, Quantity::from(975_u64));
    assert!(matches!(
        bob_validator.status,
        PublicLaneValidatorStatus::Slashed(_)
    ));
    Ok(())
}

#[test]
fn model_host_advertise_contradiction_emits_evidence_and_slashes_validator()
-> Result<(), eyre::Report> {
    let mut state = sample_soracloud_state()?;
    let pool_id = Hash::new(b"advert-contradiction-pool");
    let source_id = Hash::new(b"advert-contradiction-source");
    let stake_asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect_value(),
        "stake".parse().expect_value(),
    );
    state.nexus.get_mut().staking.stake_asset_id = stake_asset_definition_id.to_string();
    state.nexus.get_mut().staking.stake_escrow_account_id = ALICE_ID.to_string();
    state.nexus.get_mut().staking.slash_sink_account_id = ALICE_ID.to_string();

    let setup_header = sample_block_header_at(100);
    let mut setup_block = state.block(setup_header);
    let mut setup_tx = setup_block.transaction();
    configure_staking_assets_for_validator_slash_test(&mut setup_tx, &BOB_ID, 1_000)?;
    Grant::account_permission(
        Permission::new(CAN_MANAGE_SORACLOUD_PERMISSION.into(), Json::new(())),
        BOB_ID.clone(),
    )
    .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut setup_tx)?;
    insert_active_public_lane_validator(&mut setup_tx, BOB_ID.clone(), 1_000);
    let mut bob_capability = sample_model_host_capability(BOB_ID.clone(), 10, 1_000);
    bob_capability.peer_id = "12D3KooWBobContradictionPeer".to_string();
    record_model_host_capability(&mut setup_tx, bob_capability.clone())?;
    record_hf_shared_lease_pool(
        &mut setup_tx,
        sample_hf_shared_lease_pool_record(pool_id, source_id, 100),
    )?;
    let mut placement =
        sample_hf_placement_record(pool_id, Hash::new(b"advert-contradiction-placement"));
    placement.source_id = source_id;
    placement.selection_seed_hash = Hash::new(b"advert-contradiction-seed");
    placement.assigned_hosts[0].validator_account_id = BOB_ID.clone();
    placement.assigned_hosts[0]
        .peer_id
        .clone_from(&bob_capability.peer_id);
    placement.assigned_hosts[0]
        .host_class
        .clone_from(&bob_capability.host_class);
    record_hf_placement(&mut setup_tx, placement)?;
    setup_tx.apply();
    setup_block.commit()?;

    let advertise_header =
        ValidBlock::new_dummy_and_modify_header(&BOB_KEYPAIR.clone().into_parts().1, |header| {
            header.creation_time_ms = 200;
        })
        .as_ref()
        .header();
    let mut advertise_block = state.block(advertise_header);
    let mut advertise_tx = advertise_block.transaction();
    let mut contradictory_capability = bob_capability.clone();
    contradictory_capability.advertised_at_ms = 200;
    contradictory_capability.heartbeat_expires_at_ms = 1_200;
    contradictory_capability.supported_formats =
        std::collections::BTreeSet::from([SoraHfModelFormatV1::Gguf]);
    isi::AdvertiseSoracloudModelHost {
        capability: contradictory_capability.clone(),
        provenance: model_host_advertise_provenance_for(&BOB_KEYPAIR, &contradictory_capability),
    }
    .execute(&BOB_ID, &mut advertise_tx)?;
    advertise_tx.apply();
    advertise_block.commit()?;

    let view = state.view();
    assert!(
        view.world()
            .soracloud_model_host_capabilities()
            .get(&BOB_ID)
            .is_none()
    );
    let evidence = view
        .world()
        .soracloud_model_host_violation_evidence()
        .iter()
        .map(|(_evidence_id, record)| record.clone())
        .collect::<Vec<_>>();
    assert_eq!(evidence.len(), 1);
    assert_eq!(
        evidence[0].kind,
        SoraModelHostViolationKindV1::AdvertContradiction
    );
    assert!(evidence[0].penalty_applied);
    assert!(evidence[0].host_evicted);
    assert!(evidence[0].placement_id.is_none());
    assert!(
        evidence[0]
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("model format"))
    );
    let placement = view
        .world()
        .soracloud_hf_placements()
        .get(&pool_id)
        .expect_value();
    assert!(
        placement
            .assigned_hosts
            .iter()
            .all(|assignment| assignment.validator_account_id != BOB_ID.clone())
    );
    assert_eq!(
        placement.last_error.as_deref(),
        evidence[0].detail.as_deref()
    );
    let bob_validator = view
        .world()
        .public_lane_validators()
        .get(&(LaneId::SINGLE, BOB_ID.clone()))
        .expect_value();
    assert_eq!(bob_validator.total_stake, Quantity::from(900_u64));
    assert_eq!(bob_validator.self_stake, Quantity::from(900_u64));
    assert!(matches!(
        bob_validator.status,
        PublicLaneValidatorStatus::Slashed(_)
    ));
    Ok(())
}

fn advertise_sample_model_host(
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<(), InstructionExecutionError> {
    let capability = sample_model_host_capability(ALICE_ID.clone(), 1, 1_000_000);
    isi::AdvertiseSoracloudModelHost {
        provenance: model_host_advertise_provenance(&capability),
        capability,
    }
    .execute(&ALICE_ID, state_transaction)
}

#[test]
fn leave_hf_shared_lease_last_member_uses_configured_drain_grace() -> Result<(), eyre::Report> {
    let mut state = sample_soracloud_state()?;
    state.nexus.get_mut().fees.fee_sink_account_id = ALICE_ID.to_string();
    state.nexus.get_mut().hf_shared_leases.drain_grace = Duration::from_secs(30);

    let repo_id = "openai/gpt-oss";
    let resolved_revision = "main";
    let model_name = "gpt-oss";
    let service_name: iroha_data_model::name::Name = "vision_portal".parse().expect_value();
    let storage_class = StorageClass::Warm;
    let lease_term_ms = 60_000_u64;
    let base_fee: Quantity = "0.00001".parse().expect_value();
    let lease_asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect_value(),
        "xor".parse().expect_value(),
    );
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    advertise_sample_model_host(&mut stx)?;

    standard_hf_shared_lease_join(
        repo_id,
        resolved_revision,
        model_name,
        &service_name,
        storage_class,
        lease_term_ms,
        &lease_asset_definition_id,
        &base_fee,
    )
    .execute(&ALICE_ID, &mut stx)?;

    isi::LeaveSoracloudHfSharedLease {
        repo_id: repo_id.to_string(),
        resolved_revision: resolved_revision.to_string(),
        storage_class,
        lease_term_ms,
        service_name: Some(service_name.clone()),
        apartment_name: None,
        provenance: hf_shared_lease_leave_provenance(
            repo_id,
            resolved_revision,
            storage_class,
            lease_term_ms,
            Some(&service_name),
            None,
        ),
    }
    .execute(&ALICE_ID, &mut stx)?;

    stx.apply();
    state_block.commit()?;

    let source_id = hf_source_id(repo_id, resolved_revision)?;
    let pool_id = hf_shared_lease_pool_id(source_id, storage_class, lease_term_ms)?;
    let member_key = (pool_id.to_string(), ALICE_ID.to_string());
    let view = state.view();
    let world = view.world();
    let pool = world
        .soracloud_hf_shared_lease_pools()
        .get(&pool_id)
        .expect_value();
    let member = world
        .soracloud_hf_shared_lease_members()
        .get(&member_key)
        .expect_value();
    let latest_audit_event = world
        .soracloud_hf_shared_lease_audit_events()
        .iter()
        .max_by_key(|(sequence, _event)| *sequence)
        .map(|(_sequence, event)| event)
        .expect_value();

    assert_eq!(pool.status, SoraHfSharedLeaseStatusV1::Draining);
    assert_eq!(pool.active_member_count, 0);
    assert_eq!(member.status, SoraHfSharedLeaseMemberStatusV1::Left);
    assert_eq!(pool.window_expires_at_ms, member.updated_at_ms + 30_000);
    assert_eq!(latest_audit_event.action, SoraHfSharedLeaseActionV1::Leave);
    assert_eq!(
        latest_audit_event.lease_expires_at_ms,
        pool.window_expires_at_ms
    );
    Ok(())
}
