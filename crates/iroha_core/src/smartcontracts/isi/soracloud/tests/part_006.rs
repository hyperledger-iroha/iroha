#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_input_metadata_shape_drift()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let fixture = FullBootstrapExecutionFixture::new();
    let proofs = fixture.proofs([0x63; Hash::LENGTH]);

    let err = verify_soracloud_fhe_full_bootstrap_execution_proofs(
        &mut stx,
        &fixture.params,
        &fixture.evaluation_keys,
        &fixture.transcript,
        &fixture.job,
        std::slice::from_ref(&fixture.input),
        &[fixture.input_bound, fixture.input_bound],
        &fixture.output,
        Some(fixture.output_bound),
        BfvCiphertextBoundModeV1::ExactResidualMultiple,
        Some(&fixture.artifacts),
        &proofs,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "input bound metadata must match input envelope count");

    let mut rotation_drift_job = fixture.job.clone();
    rotation_drift_job.rotation_steps = 1;
    let err = verify_soracloud_fhe_full_bootstrap_execution_proofs(
        &mut stx,
        &fixture.params,
        &fixture.evaluation_keys,
        &fixture.transcript,
        &rotation_drift_job,
        std::slice::from_ref(&fixture.input),
        &[fixture.input_bound],
        &fixture.output,
        Some(fixture.output_bound),
        BfvCiphertextBoundModeV1::ExactResidualMultiple,
        Some(&fixture.artifacts),
        &proofs,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "bootstrap operation cannot request depth/rotation");

    let input_envelopes = [fixture.input.clone(), fixture.input.clone()];
    let err = verify_soracloud_fhe_full_bootstrap_execution_proofs(
        &mut stx,
        &fixture.params,
        &fixture.evaluation_keys,
        &fixture.transcript,
        &fixture.job,
        &input_envelopes,
        &[fixture.input_bound, fixture.input_bound],
        &fixture.output,
        Some(fixture.output_bound),
        BfvCiphertextBoundModeV1::ExactResidualMultiple,
        Some(&fixture.artifacts),
        &proofs,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "invalid FHE bootstrap plan");
    Ok(())
}

#[test]
fn governed_full_bootstrap_execution_verifier_key_rejects_artifact_bundle_drift() {
    let mut fixture = FullBootstrapExecutionFixture::new();
    fixture.artifacts.accumulator = b"drifted-soracloud-full-bootstrap-accumulator".to_vec();

    let Err(err) = fixture.governed_verifier_key() else {
        panic!("governed verifier-key derivation must reject drifted artifact bundles");
    };
    assert_invalid_parameter_contains(err, "artifact bundle failed validation");
}

#[cfg(feature = "zk-stark")]
#[test]
fn governed_full_bootstrap_execution_verifier_key_canonicalizes_native_metadata_payload() {
    let expected_vk = sample_fhe_full_bootstrap_execution_vk_box();
    let fixture = FullBootstrapExecutionFixture::new();
    let artifact: iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactPayloadV1 =
        norito::decode_from_bytes(&fixture.artifacts.verifier_key).expect_value();
    let key: iroha_crypto::fhe_bfv::BfvFullBootstrapProofKeyV1 =
        norito::decode_from_bytes(&artifact.payload).expect_value();
    let material_envelope: iroha_crypto::fhe_bfv::BfvFullBootstrapProofKeyMaterialEnvelopeV1 =
        norito::decode_from_bytes(&key.key_material).expect_value();
    let native_material = decode_bfv_full_bootstrap_native_proof_key_material_v1(
        &material_envelope.native_key_material,
    )
    .expect_value();
    let native_payload: iroha_crypto::fhe_bfv::BfvFullBootstrapNativeStarkFriVerifyingKeyPayloadV1 =
        norito::decode_from_bytes(&native_material.native_payload).expect_value();
    assert_eq!(
        native_payload.circuit_id,
        SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1
    );

    let governed_vk = fixture.governed_verifier_key().expect_value();
    assert_eq!(governed_vk, expected_vk);
    assert_ne!(
        native_material.native_payload, governed_vk.bytes,
        "governed verifier-key derivation must canonicalize native metadata into Core STARK VK bytes"
    );
}

#[cfg(feature = "zk-stark")]
#[test]
fn governed_full_bootstrap_execution_verifier_key_rejects_opaque_stark_payload() {
    let Err(err) =
        iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_native_stark_fri_verifier_key_material_from_payload_v1(
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            b"opaque-full-bootstrap-execution-verifier-key",
        )
    else {
        panic!(
            "opaque governed verifier-key STARK payload must fail before artifact admission"
        );
    };
    assert!(
        err.to_string()
            .contains("native verifier payload is invalid"),
        "unexpected error: {err}"
    );
}

#[cfg(feature = "zk-stark")]
#[test]
fn governed_full_bootstrap_execution_verifier_key_rejects_below_floor_stark_payload() {
    let mut weak_vk = sample_fhe_input_admission_vk_box_for_circuit(
        SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
    );
    let mut weak_payload: crate::zk_stark::StarkFriVerifyingKeyV1 =
        norito::decode_from_bytes(&weak_vk.bytes).expect_value();
    weak_payload.n_log2 = crate::zk_stark::STARK_FRI_CONSENSUS_MIN_N_LOG2.saturating_sub(1);
    let canonical_native_payload: iroha_crypto::fhe_bfv::BfvFullBootstrapNativeStarkFriVerifyingKeyPayloadV1 =
        norito::decode_from_bytes(
            &iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_native_stark_fri_verifier_key_payload_v1(
                SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            )
            .expect_value(),
        )
        .expect_value();
    let native_weak_payload =
        iroha_crypto::fhe_bfv::BfvFullBootstrapNativeStarkFriVerifyingKeyPayloadV1 {
            version: weak_payload.version,
            field_count:
                iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_VERIFIER_PAYLOAD_FIELD_COUNT_V1,
            circuit_id: weak_payload.circuit_id,
            backend: iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_PROOF_BACKEND_V1.to_owned(),
            key_format: iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_PROOF_KEY_FORMAT_V1
                .to_owned(),
            proof_system:
                iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_PROOF_SYSTEM_V1
                    .to_owned(),
            field: iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_FIELD_V1.to_owned(),
            centered_scale_round_source_chain_digest: canonical_native_payload
                .centered_scale_round_source_chain_digest,
            arithmetic_trace_profile_digest:
                iroha_crypto::fhe_bfv::bfv_full_bootstrap_arithmetic_trace_profile_digest_v1()
                    .expect_value(),
            arithmetic_air_constraint_system_digest:
                iroha_crypto::fhe_bfv::bfv_full_bootstrap_arithmetic_air_constraint_system_digest_v1()
                    .expect_value(),
            generated_circuit_body_digest: canonical_native_payload
                .generated_circuit_body_digest,
            generated_circuit_body: canonical_native_payload.generated_circuit_body,
            n_log2: weak_payload.n_log2,
            blowup_log2: weak_payload.blowup_log2,
            fold_arity: weak_payload.fold_arity,
            queries: weak_payload.queries,
            merkle_arity: weak_payload.merkle_arity,
            hash_fn: weak_payload.hash_fn,
        };
    weak_vk.bytes = norito::to_bytes(&native_weak_payload).expect_value();
    let Err(err) =
        iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_native_stark_fri_verifier_key_material_from_payload_v1(
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            &weak_vk.bytes,
        )
    else {
        panic!(
            "below-floor governed verifier-key STARK payload must fail before artifact admission"
        );
    };
    assert!(
        err.to_string().contains("n_log2"),
        "unexpected error: {err}"
    );
}

#[cfg(feature = "zk-stark")]
#[test]
fn governed_full_bootstrap_execution_verifier_key_rejects_native_backend_drift() {
    let mut drifted_payload: iroha_crypto::fhe_bfv::BfvFullBootstrapNativeStarkFriVerifyingKeyPayloadV1 =
        norito::decode_from_bytes(
            &iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_native_stark_fri_verifier_key_payload_v1(
                SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            )
            .expect_value(),
        )
        .expect_value();
    drifted_payload.backend = "stark/fri/sha256-wrong-field".to_owned();
    let drifted_payload = norito::to_bytes(&drifted_payload).expect_value();

    let Err(err) =
        iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_native_stark_fri_verifier_key_material_from_payload_v1(
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            &drifted_payload,
        )
    else {
        panic!("native backend drift must fail before governed verifier-key admission");
    };
    assert!(
        err.to_string().contains("does not match canonical"),
        "unexpected error: {err}"
    );
}

#[cfg(feature = "zk-stark")]
#[test]
fn governed_full_bootstrap_execution_verifier_key_rejects_native_metadata_and_profile_drift() {
    type NativeVerifierPayload =
        iroha_crypto::fhe_bfv::BfvFullBootstrapNativeStarkFriVerifyingKeyPayloadV1;
    let cases: [(fn(&mut NativeVerifierPayload), &str); 8] = [
        (
            |payload| payload.field_count = payload.field_count.saturating_add(1),
            "native field count mismatch",
        ),
        (
            |payload| {
                payload.arithmetic_trace_profile_digest =
                    Hash::new(b"wrong-soracloud-full-bootstrap-arithmetic-trace-profile");
            },
            "native arithmetic trace profile digest mismatch",
        ),
        (
            |payload| {
                payload.arithmetic_air_constraint_system_digest =
                    Hash::new(b"wrong-soracloud-full-bootstrap-arithmetic-air-constraint-system");
            },
            "native arithmetic AIR constraint-system digest mismatch",
        ),
        (
            |payload| {
                payload
                    .generated_circuit_body
                    .extend_from_slice(b"wrong-soracloud-generated-circuit-body");
            },
            "generated circuit body",
        ),
        (
            |payload| payload.backend = "stark/fri/sha256-wrong-field".to_owned(),
            "native backend mismatch",
        ),
        (
            |payload| {
                payload.key_format =
                    "bfv-full-bootstrap/stark-fri/verifier-key/wrong-format".to_owned();
            },
            "native key format mismatch",
        ),
        (
            |payload| payload.proof_system = "stark-fri-wrong-system".to_owned(),
            "native proof system mismatch",
        ),
        (
            |payload| payload.field = "wrong-field".to_owned(),
            "native field mismatch",
        ),
    ];
    let canonical =
        iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_native_stark_fri_verifier_key_payload_v1(
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
        )
        .expect_value();
    for (mutate, expected) in cases {
        let mut payload: NativeVerifierPayload =
            norito::decode_from_bytes(&canonical).expect_value();
        mutate(&mut payload);
        let mut verifier_key = iroha_data_model::proof::VerifyingKeyBox::new(
            iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_PROOF_BACKEND_V1.to_owned(),
            norito::to_bytes(&payload).expect_value(),
        );
        let error = validate_governed_full_bootstrap_execution_stark_verifier_key_payload(
            &mut verifier_key,
        )
        .expect_error();
        assert_invalid_parameter_contains(error, expected);
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn governed_full_bootstrap_execution_verifier_key_rejects_wrong_circuit_stark_payload() {
    let mut wrong_circuit_vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let mut wrong_circuit_payload: crate::zk_stark::StarkFriVerifyingKeyV1 =
        norito::decode_from_bytes(&wrong_circuit_vk_box.bytes).expect_value();
    wrong_circuit_payload.circuit_id =
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1.to_owned();
    wrong_circuit_vk_box.bytes = norito::to_bytes(&wrong_circuit_payload).expect_value();

    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&wrong_circuit_vk_box);
    let err = execution.governed_verifier_key().expect_error();
    assert_invalid_parameter_contains(err, "circuit id mismatch");
}

#[cfg(feature = "zk-stark")]
#[test]
fn governed_full_bootstrap_execution_verifier_key_rejects_material_metadata_before_wrong_circuit_diagnostic()
 {
    let mut wrong_circuit_vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let mut wrong_circuit_payload: crate::zk_stark::StarkFriVerifyingKeyV1 =
        norito::decode_from_bytes(&wrong_circuit_vk_box.bytes).expect_value();
    wrong_circuit_payload.circuit_id =
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1.to_owned();
    wrong_circuit_vk_box.bytes = norito::to_bytes(&wrong_circuit_payload).expect_value();

    let mut execution = FullBootstrapExecutionFixture::new_with_verifier_key(&wrong_circuit_vk_box);
    let mut artifact: iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactPayloadV1 =
        norito::decode_from_bytes(&execution.artifacts.verifier_key).expect_value();
    let mut key: iroha_crypto::fhe_bfv::BfvFullBootstrapProofKeyV1 =
        norito::decode_from_bytes(&artifact.payload).expect_value();
    let mut material_envelope: iroha_crypto::fhe_bfv::BfvFullBootstrapProofKeyMaterialEnvelopeV1 =
        norito::decode_from_bytes(&key.key_material).expect_value();
    material_envelope.statement_material_field_count = material_envelope
        .statement_material_field_count
        .checked_add(1)
        .expect_value();
    key.key_material = norito::to_bytes(&material_envelope).expect_value();
    artifact.payload = norito::to_bytes(&key).expect_value();
    execution.artifacts.verifier_key = norito::to_bytes(&artifact).expect_value();

    let err = execution.governed_verifier_key().expect_error();
    assert_invalid_parameter_contains(err, "statement material field count");
}

#[cfg(feature = "zk-stark")]
#[test]
fn governed_full_bootstrap_execution_verifier_key_rejects_wrong_circuit_native_payload() {
    let mut wrong_circuit_vk_box = sample_fhe_full_bootstrap_execution_native_vk_box();
    let mut wrong_circuit_payload: iroha_crypto::fhe_bfv::BfvFullBootstrapNativeStarkFriVerifyingKeyPayloadV1 =
        norito::decode_from_bytes(&wrong_circuit_vk_box.bytes)
            .expect_value();
    wrong_circuit_payload.circuit_id =
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1.to_owned();
    wrong_circuit_vk_box.bytes = norito::to_bytes(&wrong_circuit_payload).expect_value();

    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&wrong_circuit_vk_box);
    let err = execution.governed_verifier_key().expect_error();
    assert_invalid_parameter_contains(err, "circuit id mismatch");
}

#[test]
fn governed_full_bootstrap_execution_verifier_key_rejects_inert_key_material() {
    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, _public_key, _relinearization_key) =
        keygen_from_seed(&params, b"soracloud-fhe-inert-verifier-key-artifact").expect_value();
    let artifacts = sample_full_bootstrap_circuit_artifacts_for_secret(&params, &secret_key);
    let schema_digest = Hash::new(&artifacts.proof_public_input_schema);
    let evaluator_artifact_set_digest = bfv_full_bootstrap_evaluator_artifact_set_digest_v1(
        &params,
        1,
        &artifacts.coefficient_to_slot_key,
        &artifacts.slot_to_coefficient_key,
        &artifacts.blind_rotation_key,
        &artifacts.sample_extraction_key,
        &artifacts.accumulator,
        &artifacts.proof_public_input_schema,
        &artifacts.arithmetic_air_constraint_system,
    )
    .expect_value();
    let proof_key_pair_commitment = bfv_full_bootstrap_proof_key_pair_commitment_from_artifacts_v1(
        &params,
        1,
        &artifacts.prover_key,
        &artifacts.verifier_key,
    )
    .expect_value();

    for (context, key_material, expected_message) in [
        ("empty", Vec::new(), "must not be empty"),
        ("all-zero", vec![0_u8; 32], "all-zero"),
    ] {
        let key = BfvFullBootstrapProofKeyV1 {
            key_role: BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
            backend: BFV_FULL_BOOTSTRAP_PROOF_BACKEND_V1.to_owned(),
            key_format: BFV_FULL_BOOTSTRAP_PROOF_KEY_FORMAT_V1.to_owned(),
            circuit_id: BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1.to_owned(),
            parameter_digest: registered_bfv_parameter_digest(&params).expect_value(),
            rns_modulus_chain_digest: registered_bfv_rns_modulus_chain_digest(&params)
                .expect_value(),
            key_switch_decomposition_chain_digest:
                registered_bfv_key_switch_decomposition_chain_digest(&params).expect_value(),
            centered_scale_round_source_chain_digest:
                registered_bfv_centered_scale_round_source_chain_digest(&params).expect_value(),
            max_bootstrap_depth: 1,
            public_input_schema_digest: schema_digest,
            evaluator_artifact_set_digest,
            proof_key_pair_commitment,
            statement_material_version:
                BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_STATEMENT_MATERIAL_VERSION_V1,
            statement_material_field_count:
                BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_STATEMENT_MATERIAL_FIELD_COUNT_V1,
            claim_version: BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_CLAIM_VERSION_V1,
            claim_field_count: BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_CLAIM_FIELD_COUNT_V1,
            witness_digest_domain: BFV_FULL_BOOTSTRAP_EXECUTION_WITNESS_DIGEST_DOMAIN.to_vec(),
            witness_digest_material_version:
                BFV_FULL_BOOTSTRAP_EXECUTION_WITNESS_DIGEST_MATERIAL_VERSION_V1,
            witness_digest_material_field_count:
                BFV_FULL_BOOTSTRAP_EXECUTION_WITNESS_DIGEST_MATERIAL_FIELD_COUNT_V1,
            witness_trace_field_count: BFV_FULL_BOOTSTRAP_EXECUTION_PREFIX_TRACE_FIELD_COUNT_V1,
            witness_trace_bounds_field_count:
                BFV_FULL_BOOTSTRAP_EXECUTION_PREFIX_TRACE_BOUNDS_FIELD_COUNT_V1,
            public_input_hash_count: BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_PUBLIC_INPUT_HASH_COUNT_V1,
            public_input_hash_bytes: BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_PUBLIC_INPUT_HASH_BYTES_V1,
            supports_exact_residual_multiple: true,
            supports_bounded_noise: true,
            derives_opening_schedule_from_statement_hash: true,
            derives_opening_schedule_from_trace_material_digest: true,
            bounds_opening_schedule_rejection_sampling: true,
            validates_transcript_public_padding_openings: true,
            validates_transcript_public_opening_material: true,
            requires_verifier_owned_trace_material_digest: true,
            validates_merkle_path_shape: true,
            validates_merkle_path_roots: true,
            validates_fri_query_chain: true,
            binds_first_fri_values_to_opened_air_values: true,
            binds_fri_queries_to_air_commitment_roots: true,
            requires_canonical_base_transcript_label: true,
            rejects_suffixed_transcript_label_aliases: true,
            validates_artifact_bound_prover_input: true,
            rejects_stale_galois_key_set_replay: true,
            rejects_stale_proof_key_artifacts: true,
            key_material_commitment: Hash::new(b"soracloud-invalid-inert-verifier-key-commitment"),
            key_material,
        };
        let key_payload = norito::to_bytes(&key).expect_value();
        let mut forged_artifacts = artifacts.clone();
        forged_artifacts.verifier_key = encode_bfv_full_bootstrap_circuit_artifact_payload_v1(
            &params,
            1,
            BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
            &key_payload,
        )
        .expect_value();
        let mut material = sample_full_bootstrap_material_for_artifacts(&params, &artifacts);
        material.verifier_key_digest = Hash::new(&forged_artifacts.verifier_key);
        material.verifier_key_material_commitment = key.key_material_commitment;
        let mut evaluation_keys = sample_bfv_evaluation_key_bundle();
        let transcript = sample_full_bootstrap_bfv_refresh_transcript();
        install_full_bootstrap_material(
            &mut evaluation_keys,
            &params,
            &transcript.public_key,
            material,
        );

        let Err(err) = governed_full_bootstrap_execution_verifier_key(
            &params,
            &evaluation_keys,
            &forged_artifacts,
        ) else {
            panic!("{context} verifier-key material must fail before governed verifier lookup");
        };
        assert_invalid_parameter_contains(err, expected_message);
    }
}

#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_requires_governed_verifier_record()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let fixture = FullBootstrapExecutionFixture::new();
    let governed_verifier_key = fixture.governed_verifier_key().expect_value();
    let vk_commitment = crate::zk::hash_vk(&governed_verifier_key);
    let proofs = fixture.proofs(vk_commitment);

    let err = fixture.verify(&mut stx, &proofs).expect_error();
    assert_invariant_contains(err, "verifying key not found");
    Ok(())
}

#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_inactive_governed_verifier_record()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let fixture = FullBootstrapExecutionFixture::new();
    let (vk_id, vk_commitment) = fixture.install_governed_verifier_record(&mut stx);
    stx.world
        .verifying_keys
        .get_mut(&vk_id)
        .expect_value()
        .status = ConfidentialStatus::Withdrawn;
    let proofs = fixture.proofs(vk_commitment);

    let err = fixture.verify(&mut stx, &proofs).expect_error();
    assert_invariant_contains(err, "verifying key is not active");
    Ok(())
}

#[test]
#[allow(clippy::too_many_lines)]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_verifier_record_metadata_drift()
-> Result<(), eyre::Report> {
    type VerifierTamper = VerifierRecordTamper;

    for (tamper, expected_error) in [
        (VerifierTamper::Namespace, "soracloud namespace"),
        (VerifierTamper::Backend, "must use STARK backend"),
        (VerifierTamper::Curve, "goldilocks STARK field"),
        (VerifierTamper::PublicInputs, "public-input schema mismatch"),
        (VerifierTamper::CircuitId, "canonical v1 circuit"),
        (VerifierTamper::Version, "canonical v1 circuit version"),
        (VerifierTamper::GasSchedule, "gas_schedule_id mismatch"),
        (
            VerifierTamper::InactiveCircuitMapping,
            "circuit/version not active",
        ),
        (VerifierTamper::MaxProofBytes, "max_proof_bytes"),
        (VerifierTamper::MissingKey, "verifying key bytes missing"),
        (VerifierTamper::VkLen, "vk_len mismatch"),
        (
            VerifierTamper::Commitment,
            "commitment must match governed artifact",
        ),
        (
            VerifierTamper::KeyBytes,
            "bytes must match governed artifact",
        ),
    ] {
        let state = sample_soracloud_state()?;
        let mut state_block = state.block(sample_block_header());
        let mut stx = state_block.transaction();
        let fixture = FullBootstrapExecutionFixture::new();
        let governed_verifier_key = fixture.governed_verifier_key().expect_value();
        let (vk_id, vk_commitment) = install_fhe_full_bootstrap_execution_verifier_record(
            &mut stx,
            governed_verifier_key.clone(),
        );

        tamper_verifier_record(
            &mut stx,
            &vk_id,
            &governed_verifier_key,
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            u32::from(SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_VERSION_V1),
            tamper,
        );

        let proofs = fixture.proofs(vk_commitment);
        let err = fixture.verify(&mut stx, &proofs).expect_error();
        match tamper {
            VerifierTamper::MaxProofBytes => {
                assert_invalid_parameter_contains(err, expected_error);
            }
            _ => {
                assert_invariant_contains(err, expected_error);
            }
        }
    }
    Ok(())
}

#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_unverified_fake_proof()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let fixture = FullBootstrapExecutionFixture::new();
    let (_vk_id, vk_commitment) = fixture.install_governed_verifier_record(&mut stx);
    let proofs = fixture.proofs(vk_commitment);
    #[cfg(feature = "zk-stark")]
    {
        let proof_lengths = proofs
            .iter()
            .map(|proof| proof.proof.proof.bytes.len())
            .collect::<Vec<_>>();
        enable_stark_sample_proof_quotas(&mut stx, &proof_lengths);
    }

    let err = fixture.verify(&mut stx, &proofs).expect_error();
    #[cfg(feature = "zk-stark")]
    assert_invalid_parameter_contains(err, "native AIR envelope");
    #[cfg(not(feature = "zk-stark"))]
    assert_invalid_parameter_contains(err, "requires the zk-stark feature");
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_helper_rejects_empty_input_slots() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let mut execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    execution.input.slots.clear();
    execution.output.slots.clear();

    let err = execution.try_release_proofs(&vk_box).expect_error();
    assert_invalid_parameter_contains(err, "must contain at least one slot");
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_helper_rejects_output_slot_count_drift() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let mut missing_output = execution.output.clone();
    missing_output.slots.pop().expect_value();
    let mut surplus_output = execution.output.clone();
    surplus_output.slots.push(execution.input.slots[0].clone());

    for (context, output) in [
        ("missing output slot", missing_output),
        ("surplus output slot", surplus_output),
    ] {
        let err = execution
            .try_release_proofs_with(
                &execution.evaluation_keys,
                &execution.artifacts,
                &output,
                &vk_box,
            )
            .expect_err(context);
        assert_invalid_parameter_contains(err, "output slot count does not match input slot count");
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_helper_rejects_wrong_governed_verifier_key() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let wrong_vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();

    let err = execution.try_release_proofs(&wrong_vk_box).expect_error();
    assert_invalid_parameter_contains(err, "verifier key must match governed artifact");
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_helper_rejects_role_spliced_artifacts() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);

    let mut role_spliced_artifacts = execution.artifacts.clone();
    role_spliced_artifacts.sample_extraction_key =
        encode_bfv_full_bootstrap_circuit_artifact_payload_v1(
            &execution.params,
            1,
            BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
            b"role-spliced-soracloud-execution-proof-helper-sample-extraction",
        )
        .expect_value();
    let mut role_spliced_evaluation_keys = execution.evaluation_keys.clone();
    role_spliced_evaluation_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material
        .as_mut()
        .expect_value()
        .sample_extraction_key_digest = Hash::new(&role_spliced_artifacts.sample_extraction_key);

    let err = execution
        .try_release_proofs_with(
            &role_spliced_evaluation_keys,
            &role_spliced_artifacts,
            &execution.output,
            &vk_box,
        )
        .expect_error();
    assert_invalid_parameter_contains(err.clone(), "artifact bundle failed validation");
    assert_invalid_parameter_contains(err, "role");
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_helper_rejects_stale_proof_key_artifacts() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let full_bootstrap_material = execution
        .evaluation_keys
        .bootstrap_key
        .as_ref()
        .and_then(|bootstrap_key| bootstrap_key.full_bootstrap_material.as_ref())
        .expect_value();
    let evaluator_artifact_set_digest = bfv_full_bootstrap_evaluator_artifact_set_digest_v1(
        &execution.params,
        1,
        &execution.artifacts.coefficient_to_slot_key,
        &execution.artifacts.slot_to_coefficient_key,
        &execution.artifacts.blind_rotation_key,
        &execution.artifacts.sample_extraction_key,
        &execution.artifacts.accumulator,
        &execution.artifacts.proof_public_input_schema,
        &execution.artifacts.arithmetic_air_constraint_system,
    )
    .expect_value();
    let stale_evaluator_artifact_set_digest = Hash::new(
        b"retargeted Core proof-helper full-bootstrap proof-key evaluator artifact set digest v1",
    );
    assert_ne!(
        stale_evaluator_artifact_set_digest, evaluator_artifact_set_digest,
        "stale proof-key artifacts must target a different evaluator artifact set"
    );
    let stale_prover_key_material =
        encode_bfv_full_bootstrap_native_stark_fri_prover_key_material_v1(
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
        )
        .expect_value();
    let stale_verifier_key_material =
        sample_full_bootstrap_native_verifier_material_for_core_vk(&vk_box);
    let (stale_prover_key_artifact, stale_verifier_key_artifact) =
        sample_full_bootstrap_proof_key_artifact_payloads(
            &execution.params,
            full_bootstrap_material.proof_public_input_schema_digest,
            stale_evaluator_artifact_set_digest,
            &stale_prover_key_material,
            &stale_verifier_key_material,
        );

    let mut stale_prover_artifacts = execution.artifacts.clone();
    stale_prover_artifacts.prover_key = stale_prover_key_artifact;
    let err = execution
        .try_release_proofs_with(
            &execution.evaluation_keys,
            &stale_prover_artifacts,
            &execution.output,
            &vk_box,
        )
        .expect_error();
    assert_invalid_parameter_contains(err.clone(), "artifact bundle failed validation");
    assert_invalid_parameter_contains(
        err,
        "artifact digest does not match governed full-bootstrap material",
    );

    let mut stale_verifier_artifacts = execution.artifacts.clone();
    stale_verifier_artifacts.verifier_key = stale_verifier_key_artifact;
    let err = execution
        .try_release_proofs_with(
            &execution.evaluation_keys,
            &stale_verifier_artifacts,
            &execution.output,
            &vk_box,
        )
        .expect_error();
    assert_invalid_parameter_contains(err.clone(), "artifact bundle failed validation");
    assert_invalid_parameter_contains(
        err,
        "artifact digest does not match governed full-bootstrap material",
    );
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_helper_rejects_stale_transcript_public_key() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let mut execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let (_other_secret_key, other_public_key, _other_relinearization_key) = keygen_from_seed(
        &execution.params,
        b"soracloud-fhe-full-bootstrap-stale-transcript-keygen",
    )
    .expect_value();
    execution.transcript.public_key = other_public_key;

    let err = execution.try_release_proofs(&vk_box).expect_error();
    assert_invalid_parameter_contains(err, "public-key digest");
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_execution_hash_only_prover_rejects_invalid_and_unavailable_cases() {
    let cases = [
        (
            Hash::new(b"full-bootstrap-execution-prover-wrong-circuit-vk"),
            sample_fhe_full_bootstrap_material_stark_vk_box(),
            "circuit id mismatch",
        ),
        (
            Hash::prehashed([0_u8; Hash::LENGTH]),
            sample_fhe_full_bootstrap_execution_vk_box(),
            "statement hash must not be zero",
        ),
        (
            Hash::new(b"full-bootstrap-execution-hash-only-valid-shape"),
            sample_fhe_full_bootstrap_execution_vk_box(),
            FHE_FULL_BOOTSTRAP_DEDICATED_PROVER_UNAVAILABLE,
        ),
    ];
    for (statement_hash, verifier_key, expected_error) in cases {
        let error =
            prove_soracloud_fhe_full_bootstrap_execution_proof_v1(statement_hash, &verifier_key)
                .expect_error();
        assert_invalid_parameter_contains(error, expected_error);
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_prover_emits_valid_input_material_native_air_proof() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let input_material = execution.proof_input_material();

    let envelope_bytes =
        build_soracloud_fhe_full_bootstrap_execution_native_air_envelope_bytes_from_input_material_v1(
            &input_material,
        )
        .expect_value();
    let native: crate::zk_stark::StarkVerifyEnvelopeV1 =
        norito::decode_from_bytes(&envelope_bytes).expect_value();
    let air = native.proof.air.as_ref().expect_value();
    assert!(
        soracloud_fhe_full_bootstrap_native_air_transcript_label_is_allowed_v1(
            &native.transcript_label,
        ),
        "typed input material must use the canonical base BFV-native AIR transcript label"
    );
    assert_eq!(
        air.public_digest,
        <[u8; Hash::LENGTH]>::from(input_material.statement_hash)
    );
    assert_eq!(
        native.proof.commits.roots.first().copied(),
        Some(air.composition_root)
    );

    let mut auxiliary_composition_native = native.clone();
    attach_full_bootstrap_bfv_native_air_composition_values(&mut auxiliary_composition_native);
    let err = soracloud_fhe_full_bootstrap_execution_proof_from_native_air_envelope_v1(
        input_material.statement_hash,
        &vk_box,
        norito::to_bytes(&auxiliary_composition_native).expect_value(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "auxiliary composition value commitments");

    let mut wrong_public_digest_native = native.clone();
    wrong_public_digest_native
        .proof
        .air
        .as_mut()
        .expect_value()
        .public_digest =
        <[u8; Hash::LENGTH]>::from(Hash::new(b"stale-execution-native-air-public-digest"));
    let err = soracloud_fhe_full_bootstrap_execution_proof_from_native_air_envelope_v1(
        input_material.statement_hash,
        &vk_box,
        norito::to_bytes(&wrong_public_digest_native).expect_value(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "native AIR public digest mismatch");

    let mut suffixed_transcript_native = native.clone();
    suffixed_transcript_native.transcript_label =
        soracloud_fhe_full_bootstrap_native_air_transcript_label_v1(1);
    let err = soracloud_fhe_full_bootstrap_execution_proof_from_native_air_envelope_v1(
        input_material.statement_hash,
        &vk_box,
        norito::to_bytes(&suffixed_transcript_native).expect_value(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "native AIR transcript label mismatch");

    let mut wrong_transcript_native = native;
    wrong_transcript_native.transcript_label =
        FHE_FULL_BOOTSTRAP_MATERIAL_NATIVE_AIR_TRANSCRIPT_LABEL_V1.to_owned();
    let err = soracloud_fhe_full_bootstrap_execution_proof_from_native_air_envelope_v1(
        input_material.statement_hash,
        &vk_box,
        norito::to_bytes(&wrong_transcript_native).expect_value(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "native AIR transcript label mismatch");

    let proof = prove_soracloud_fhe_full_bootstrap_execution_proof_from_input_material_v1(
        &input_material,
        &vk_box,
    )
    .expect_value();
    proof.validate().expect_value();
    assert_eq!(proof.statement_hash, input_material.statement_hash);
    assert_eq!(proof.proof.vk_commitment, Some(crate::zk::hash_vk(&vk_box)));
    let generated_envelope =
        full_bootstrap_execution_proof_attachment_envelope(&proof.proof).expect_value();
    let generated_open: StarkFriOpenProofV1 =
        norito::decode_from_bytes(&generated_envelope.proof_bytes).expect_value();
    assert_eq!(generated_open.envelope_bytes, envelope_bytes);
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_input_material_prover_accepts_native_verifier_key() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let native_vk_box = sample_fhe_full_bootstrap_execution_native_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let input_material = execution.proof_input_material();

    let proof = prove_soracloud_fhe_full_bootstrap_execution_proof_from_input_material_v1(
        &input_material,
        &native_vk_box,
    )
    .expect_value();
    assert_eq!(proof.statement_hash, input_material.statement_hash);
    assert_eq!(proof.proof.vk_commitment, Some(crate::zk::hash_vk(&vk_box)));
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_prover_emits_valid_native_air_proof() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let prover_input_material = execution.prover_input_material();
    let proof = execution
        .prove_from_prover_input(&prover_input_material, &vk_box)
        .expect_value();
    proof.validate().expect_value();
    assert_eq!(
        proof.statement_hash,
        prover_input_material.proof_input_material.statement_hash
    );
    assert_eq!(proof.proof.vk_commitment, Some(crate::zk::hash_vk(&vk_box)));
    let envelope = full_bootstrap_execution_proof_attachment_envelope(&proof.proof).expect_value();
    let open: StarkFriOpenProofV1 = norito::decode_canonical(&envelope.proof_bytes).expect_value();
    let native: crate::zk_stark::StarkVerifyEnvelopeV1 =
        norito::decode_canonical(&open.envelope_bytes).expect_value();
    assert!(
        soracloud_fhe_full_bootstrap_native_air_transcript_label_is_allowed_v1(
            &native.transcript_label,
        ),
        "generated execution proof must use the canonical base BFV-native AIR transcript label"
    );
    assert_eq!(
        native.proof.air.as_ref().expect_value().public_digest,
        <[u8; Hash::LENGTH]>::from(proof.statement_hash)
    );
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let rewrapped_under_alternate_ambient = {
        let _guard = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        soracloud_fhe_full_bootstrap_execution_proof_from_native_air_envelope_v1(
            proof.statement_hash,
            &vk_box,
            open.envelope_bytes.clone(),
        )
        .expect_value()
    };
    assert_eq!(
        rewrapped_under_alternate_ambient.proof.proof.bytes, proof.proof.proof.bytes,
        "execution proof wrapper bytes must be ambient-layout independent"
    );
    assert_eq!(
        rewrapped_under_alternate_ambient.proof.envelope_hash, proof.proof.envelope_hash,
        "execution proof envelope hash must be ambient-layout independent"
    );

    let mut stale_prefix_witness = prover_input_material
        .proof_input_material
        .witness_material
        .clone();
    let stale_prefix_c0 = &mut stale_prefix_witness.trace.coefficient_to_slot_output.c0[0];
    *stale_prefix_c0 = (*stale_prefix_c0 + 1) % execution.params.ciphertext_modulus;
    let stale_prefix_proof_input = bfv_full_bootstrap_execution_proof_input_material_v1(
        &execution.transcript.public_key,
        &stale_prefix_witness,
    )
    .expect_value();
    let stale_prefix_prover_input = bfv_full_bootstrap_execution_prover_input_material_v1(
        &stale_prefix_proof_input,
        &prover_input_material.prover_key,
        &prover_input_material.verifier_key,
    )
    .expect_value();
    let err = execution
        .prove_from_prover_input(&stale_prefix_prover_input, &vk_box)
        .expect_error();
    assert_invalid_parameter_contains(
        err.clone(),
        "artifact-bound prover input material digest failed validation",
    );
    assert_invalid_parameter_contains(err, "governed artifact trace");
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_audited_prover_accepts_release_package() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let (
        params,
        evaluation_keys,
        transcript,
        artifacts,
        _job,
        input,
        output,
        input_bound,
        output_bound,
    ) = sample_full_bootstrap_execution_verification_case_with_verifier_key(&vk_box);
    let reviewer_key_pair = checked_keypair();
    let (release_audit_package, release_audit_package_digest) =
        sample_full_bootstrap_release_audit_package_and_digest(
            &params,
            &evaluation_keys,
            &artifacts,
            &reviewer_key_pair,
        );

    let proofs =
        prove_soracloud_fhe_full_bootstrap_execution_proofs_for_claims_with_release_audit_v1(
            &params,
            &evaluation_keys,
            &transcript,
            &artifacts,
            &input,
            &output,
            BfvCiphertextBoundModeV1::ExactResidualMultiple,
            input_bound,
            output_bound,
            &vk_box,
            &release_audit_package,
            release_audit_package_digest,
            "sora-zk-audit-wg-2026",
            reviewer_key_pair.public_key(),
        )
        .expect_value();
    assert_eq!(proofs.len(), input.slots.len());
    let expected_claim_proofs = sample_full_bootstrap_execution_proofs_for_claims(
        &params,
        &evaluation_keys,
        &transcript,
        &artifacts,
        &input,
        &output,
        input_bound,
        output_bound,
        crate::zk::hash_vk(&vk_box),
    );
    let expected_statement_hashes = expected_claim_proofs
        .iter()
        .map(|proof| proof.statement_hash)
        .collect::<Vec<_>>();
    let generated_statement_hashes = proofs
        .iter()
        .map(|proof| proof.statement_hash)
        .collect::<Vec<_>>();
    assert_eq!(
        generated_statement_hashes, expected_statement_hashes,
        "audited execution prover must emit one statement per canonical output-slot claim"
    );
    for (left_index, left_hash) in generated_statement_hashes.iter().enumerate() {
        for (right_index, right_hash) in generated_statement_hashes
            .iter()
            .enumerate()
            .skip(left_index + 1)
        {
            assert_ne!(
                left_hash, right_hash,
                "audited execution prover collapsed slot {left_index} and {right_index} statements"
            );
        }
    }
    for proof in &proofs {
        proof.validate().expect_value();
        assert_eq!(proof.proof.vk_commitment, Some(crate::zk::hash_vk(&vk_box)));
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_audited_prover_accepts_bounded_noise_release_package() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, public_key, mut evaluation_keys, _refresh_transcript, _digest) =
        sample_registered_bounded_noise_bfv_material();
    let artifacts =
        sample_full_bootstrap_bounded_noise_circuit_artifacts_for_secret(&params, &secret_key);
    let material = sample_full_bootstrap_material_for_artifacts(&params, &artifacts);
    install_full_bootstrap_material(&mut evaluation_keys, &params, &public_key, material.clone());
    add_full_bootstrap_blind_rotation_bounded_galois_keys(
        &mut evaluation_keys,
        &params,
        &secret_key,
        &material,
        &artifacts,
    );
    let transcript = BfvEvaluationKeyRefreshTranscriptV1 {
        public_key: public_key.clone(),
        rotation_transcripts: Vec::new(),
        bootstrap_transcript: None,
    };
    let input = BfvIdentifierCiphertext {
        slots: vec![
            encrypt_bounded_noise_from_seed(
                &params,
                &public_key,
                &[17],
                b"soracloud-bounded-audited-full-bootstrap-execution-input",
            )
            .expect_value(),
        ],
    };
    let input_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).expect_value();
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 1;
    let reviewer_key_pair = checked_keypair();
    let (release_audit_package, release_audit_package_digest) =
        sample_full_bootstrap_release_audit_package_and_digest(
            &params,
            &evaluation_keys,
            &artifacts,
            &reviewer_key_pair,
        );
    let release_audit = BfvFullBootstrapReleaseAuditRuntimeContext {
        package: &release_audit_package,
        expected_package_digest: release_audit_package_digest,
        trusted_reviewer_id: "sora-zk-audit-wg-2026",
        trusted_reviewer_public_key: reviewer_key_pair.public_key(),
    };
    let (output, output_bound) =
        execute_soracloud_fhe_job_with_bounded_noise_bounds_and_full_bootstrap_artifacts(
            &params,
            &evaluation_keys,
            &job,
            std::slice::from_ref(&input),
            &[input_bound],
            Some(&artifacts),
            Some(&release_audit),
        )
        .expect_value();
    let output_bound = output_bound.expect_value();

    let proofs =
        prove_soracloud_fhe_full_bootstrap_execution_proofs_for_claims_with_release_audit_v1(
            &params,
            &evaluation_keys,
            &transcript,
            &artifacts,
            &input,
            &output,
            BfvCiphertextBoundModeV1::BoundedNoise,
            input_bound,
            output_bound,
            &vk_box,
            &release_audit_package,
            release_audit_package_digest,
            "sora-zk-audit-wg-2026",
            reviewer_key_pair.public_key(),
        )
        .expect_value();
    assert_eq!(proofs.len(), input.slots.len());
    let expected_claim_proofs = sample_full_bootstrap_execution_proofs_for_claims_with_bound_mode(
        &params,
        &evaluation_keys,
        &transcript,
        &artifacts,
        &input,
        &output,
        BfvFullBootstrapExecutionProofBoundModeV1::BoundedNoise,
        input_bound,
        output_bound,
        crate::zk::hash_vk(&vk_box),
    );
    let expected_statement_hashes = expected_claim_proofs
        .iter()
        .map(|proof| proof.statement_hash)
        .collect::<Vec<_>>();
    let generated_statement_hashes = proofs
        .iter()
        .map(|proof| proof.statement_hash)
        .collect::<Vec<_>>();
    assert_eq!(
        generated_statement_hashes, expected_statement_hashes,
        "bounded audited execution prover must emit canonical bounded-mode output-slot claims"
    );
    for proof in &proofs {
        proof.validate().expect_value();
        assert_eq!(proof.proof.vk_commitment, Some(crate::zk::hash_vk(&vk_box)));
    }

    let mut drifted_output = output.clone();
    drifted_output.slots[0].c0[0] = (drifted_output.slots[0].c0[0] + 1) % params.ciphertext_modulus;
    let err = prove_soracloud_fhe_full_bootstrap_execution_proofs_for_claims_with_release_audit_v1(
        &params,
        &evaluation_keys,
        &transcript,
        &artifacts,
        &input,
        &drifted_output,
        BfvCiphertextBoundModeV1::BoundedNoise,
        input_bound,
        output_bound,
        &vk_box,
        &release_audit_package,
        release_audit_package_digest,
        "sora-zk-audit-wg-2026",
        reviewer_key_pair.public_key(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "release-audited bounded-noise output mismatch");

    let drifted_output_bound = if output_bound == u128::MAX {
        output_bound - 1
    } else {
        output_bound + 1
    };
    let err = prove_soracloud_fhe_full_bootstrap_execution_proofs_for_claims_with_release_audit_v1(
        &params,
        &evaluation_keys,
        &transcript,
        &artifacts,
        &input,
        &output,
        BfvCiphertextBoundModeV1::BoundedNoise,
        input_bound,
        drifted_output_bound,
        &vk_box,
        &release_audit_package,
        release_audit_package_digest,
        "sora-zk-audit-wg-2026",
        reviewer_key_pair.public_key(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "release-audited output bound");

    let mut downgraded_package = release_audit_package.clone();
    downgraded_package
        .record
        .evidence
        .proof_profile
        .binds_fri_queries_to_air_commitment_roots = false;
    let err = prove_soracloud_fhe_full_bootstrap_execution_proofs_for_claims_with_release_audit_v1(
        &params,
        &evaluation_keys,
        &transcript,
        &artifacts,
        &input,
        &output,
        BfvCiphertextBoundModeV1::BoundedNoise,
        input_bound,
        output_bound,
        &vk_box,
        &downgraded_package,
        release_audit_package_digest,
        "sora-zk-audit-wg-2026",
        reviewer_key_pair.public_key(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err.clone(), "release audit package failed validation");
    assert_invalid_parameter_contains(err, "AIR-root query binding");

    let err = prove_soracloud_fhe_full_bootstrap_execution_proofs_for_claims_with_release_audit_v1(
        &params,
        &evaluation_keys,
        &transcript,
        &artifacts,
        &input,
        &output,
        BfvCiphertextBoundModeV1::BoundedNoise,
        input_bound,
        output_bound,
        &vk_box,
        &release_audit_package,
        Hash::new(b"stale-bounded-execution-release-audit-package-digest"),
        "sora-zk-audit-wg-2026",
        reviewer_key_pair.public_key(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "release audit package digest mismatch");

    let wrong_vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let err = prove_soracloud_fhe_full_bootstrap_execution_proofs_for_claims_with_release_audit_v1(
        &params,
        &evaluation_keys,
        &transcript,
        &artifacts,
        &input,
        &output,
        BfvCiphertextBoundModeV1::BoundedNoise,
        input_bound,
        output_bound,
        &wrong_vk_box,
        &release_audit_package,
        release_audit_package_digest,
        "sora-zk-audit-wg-2026",
        reviewer_key_pair.public_key(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "verifier key must match governed artifact");
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_audited_prover_rejects_air_root_query_downgrade() {
    let fixture = ExecutionAuditFixture::new();
    let mut downgraded_package = fixture.package.clone();
    downgraded_package
        .record
        .evidence
        .proof_profile
        .binds_fri_queries_to_air_commitment_roots = false;

    ExecutionAuditProofCase {
        package: &downgraded_package,
        ..fixture.proof_case()
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "AIR-root query binding",
    ]);
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_audited_prover_rejects_output_or_bound_drift() {
    let fixture = ExecutionAuditFixture::new();

    let mut drifted_output = fixture.execution.output.clone();
    drifted_output.slots[0].c0[0] =
        (drifted_output.slots[0].c0[0] + 1) % fixture.execution.params.ciphertext_modulus;
    ExecutionAuditProofCase {
        output: &drifted_output,
        ..fixture.proof_case()
    }
    .assert_rejected(&["release-audited exact output mismatch"]);

    let drifted_output_bound = if fixture.execution.output_bound == u128::MAX {
        fixture.execution.output_bound - 1
    } else {
        fixture.execution.output_bound + 1
    };
    ExecutionAuditProofCase {
        output_bound: drifted_output_bound,
        ..fixture.proof_case()
    }
    .assert_rejected(&["release-audited output bound"]);
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_audited_prover_rejects_role_spliced_artifacts() {
    let fixture = ExecutionAuditFixture::new();
    let mut role_spliced_artifacts = fixture.execution.artifacts.clone();
    role_spliced_artifacts.sample_extraction_key =
        encode_bfv_full_bootstrap_circuit_artifact_payload_v1(
            &fixture.execution.params,
            1,
            BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
            b"role-spliced-soracloud-execution-audited-prover-sample-extraction",
        )
        .expect_value();
    let mut role_spliced_evaluation_keys = fixture.execution.evaluation_keys.clone();
    role_spliced_evaluation_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material
        .as_mut()
        .expect_value()
        .sample_extraction_key_digest = Hash::new(&role_spliced_artifacts.sample_extraction_key);

    ExecutionAuditProofCase {
        evaluation_keys: &role_spliced_evaluation_keys,
        artifacts: &role_spliced_artifacts,
        ..fixture.proof_case()
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "sample-extraction key artifact hex does not match the governed artifact bytes",
    ]);
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_audited_prover_rejects_stale_proof_key_artifacts() {
    let fixture = ExecutionAuditFixture::new();
    let full_bootstrap_material = fixture
        .execution
        .evaluation_keys
        .bootstrap_key
        .as_ref()
        .and_then(|bootstrap_key| bootstrap_key.full_bootstrap_material.as_ref())
        .expect_value();
    let evaluator_artifact_set_digest = bfv_full_bootstrap_evaluator_artifact_set_digest_v1(
        &fixture.execution.params,
        1,
        &fixture.execution.artifacts.coefficient_to_slot_key,
        &fixture.execution.artifacts.slot_to_coefficient_key,
        &fixture.execution.artifacts.blind_rotation_key,
        &fixture.execution.artifacts.sample_extraction_key,
        &fixture.execution.artifacts.accumulator,
        &fixture.execution.artifacts.proof_public_input_schema,
        &fixture.execution.artifacts.arithmetic_air_constraint_system,
    )
    .expect_value();
    let stale_evaluator_artifact_set_digest = Hash::new(
        b"retargeted Core audited full-bootstrap proof-key evaluator artifact set digest v1",
    );
    assert_ne!(
        stale_evaluator_artifact_set_digest, evaluator_artifact_set_digest,
        "stale proof-key artifacts must target a different evaluator artifact set"
    );
    let stale_prover_key_material =
        encode_bfv_full_bootstrap_native_stark_fri_prover_key_material_v1(
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
        )
        .expect_value();
    let stale_verifier_key_material =
        sample_full_bootstrap_native_verifier_material_for_core_vk(&fixture.verifier_key);
    let (stale_prover_key_artifact, stale_verifier_key_artifact) =
        sample_full_bootstrap_proof_key_artifact_payloads(
            &fixture.execution.params,
            full_bootstrap_material.proof_public_input_schema_digest,
            stale_evaluator_artifact_set_digest,
            &stale_prover_key_material,
            &stale_verifier_key_material,
        );

    let mut stale_prover_artifacts = fixture.execution.artifacts.clone();
    stale_prover_artifacts.prover_key = stale_prover_key_artifact;
    ExecutionAuditProofCase {
        artifacts: &stale_prover_artifacts,
        ..fixture.proof_case()
    }
    .assert_rejected(&["release audit package failed validation", "artifact"]);

    let mut stale_verifier_artifacts = fixture.execution.artifacts.clone();
    stale_verifier_artifacts.verifier_key = stale_verifier_key_artifact;
    ExecutionAuditProofCase {
        artifacts: &stale_verifier_artifacts,
        ..fixture.proof_case()
    }
    .assert_rejected(&["release audit package failed validation", "artifact"]);
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_audited_prover_rejects_untrusted_or_stale_package() {
    let ExecutionAuditFixture {
        execution:
            FullBootstrapExecutionFixture {
                params,
                evaluation_keys,
                transcript,
                artifacts,
                input,
                output,
                input_bound,
                output_bound,
                ..
            },
        verifier_key: vk_box,
        reviewer_key_pair,
        package: release_audit_package,
        package_digest: release_audit_package_digest,
    } = ExecutionAuditFixture::new();
    let release_audit_material = evaluation_keys
        .bootstrap_key
        .as_ref()
        .and_then(|bootstrap_key| bootstrap_key.full_bootstrap_material.as_ref())
        .expect_value();
    let valid_audit_report_bytes = sample_full_bootstrap_release_audit_report_bytes_for_artifacts(
        &params,
        release_audit_material,
        &artifacts,
    );
    let valid_audit_archive_bytes = sample_full_bootstrap_release_audit_archive_bytes_for_artifacts(
        &params,
        release_audit_material,
        &artifacts,
    );
    let audit_case = ExecutionAuditProofCase {
        params: &params,
        evaluation_keys: &evaluation_keys,
        transcript: &transcript,
        artifacts: &artifacts,
        input: &input,
        output: &output,
        bound_mode: BfvCiphertextBoundModeV1::ExactResidualMultiple,
        input_bound,
        output_bound,
        verifier_key: &vk_box,
        package: &release_audit_package,
        package_digest: release_audit_package_digest,
        reviewer_id: "sora-zk-audit-wg-2026",
        reviewer_public_key: reviewer_key_pair.public_key(),
    };

    ExecutionAuditProofCase {
        reviewer_id: "sora-zk-audit-wg-2026-untrusted",
        ..audit_case
    }
    .assert_rejected(&["release audit package failed validation", "reviewer id"]);

    let other_reviewer_key_pair = checked_keypair();
    ExecutionAuditProofCase {
        reviewer_public_key: other_reviewer_key_pair.public_key(),
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "reviewer public key",
    ]);

    ExecutionAuditProofCase {
        package_digest: Hash::new(b"stale-execution-release-audit-package-digest"),
        ..audit_case
    }
    .assert_rejected(&["release audit package digest mismatch"]);

    let mut report_tamper_package = release_audit_package.clone();
    report_tamper_package
        .audit_report_bytes
        .extend_from_slice(b"; execution proof report byte tamper after signing");
    ExecutionAuditProofCase {
        package: &report_tamper_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "release audit report bytes digest mismatch",
    ]);

    let mut archive_tamper_package = release_audit_package.clone();
    archive_tamper_package
        .audit_evidence_archive_bytes
        .extend_from_slice(b"; execution proof archive byte tamper after signing");
    ExecutionAuditProofCase {
        package: &archive_tamper_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "release audit evidence archive bytes digest mismatch",
    ]);

    let wrong_vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let mut drifted_output = output.clone();
    drifted_output.slots[0].c0[0] = (drifted_output.slots[0].c0[0] + 1) % params.ciphertext_modulus;
    ExecutionAuditProofCase {
        output: &drifted_output,
        verifier_key: &wrong_vk_box,
        package_digest: Hash::new(
            b"stale-execution-release-audit-package-digest-retargeted-output",
        ),
        ..audit_case
    }
    .assert_rejected(&["release audit package digest mismatch"]);

    for (digest, expected) in [
        (Hash::prehashed([0_u8; Hash::LENGTH]), "zero hash"),
        (
            Hash::new(b"pending BFV full-bootstrap proof-key pair commitment"),
            "placeholder",
        ),
    ] {
        ExecutionAuditProofCase {
            package_digest: digest,
            ..audit_case
        }
        .assert_rejected(&["release audit package failed validation", expected]);
    }

    for (digest, expected) in [
        (
            release_audit_package.record_digest,
            "distinct from package record digest",
        ),
        (
            release_audit_package.manifest_digest,
            "distinct from package manifest digest",
        ),
    ] {
        ExecutionAuditProofCase {
            package_digest: digest,
            ..audit_case
        }
        .assert_rejected(&["release audit package failed validation", expected]);
    }

    let mut stale_transcript = transcript.clone();
    let (_stale_secret_key, stale_public_key, _stale_relinearization_key) = keygen_from_seed(
        &params,
        b"soracloud-fhe-execution-audited-stale-transcript-keygen",
    )
    .expect_value();
    stale_transcript.public_key = stale_public_key;
    ExecutionAuditProofCase {
        transcript: &stale_transcript,
        ..audit_case
    }
    .assert_rejected(&["refresh transcript public-key digest"]);

    let mut rejected_manifest_package = release_audit_package.clone();
    rejected_manifest_package.manifest.verdict =
        iroha_crypto::fhe_bfv::BfvFullBootstrapReleaseAuditVerdictV1::Rejected;
    ExecutionAuditProofCase {
        package: &rejected_manifest_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "approved for release",
    ]);

    let zero_report_package = signed_full_bootstrap_release_audit_package_with_artifact_bytes(
        &params,
        &evaluation_keys,
        &artifacts,
        vec![0_u8; 32],
        valid_audit_archive_bytes.clone(),
        &reviewer_key_pair,
    );
    ExecutionAuditProofCase {
        package: &zero_report_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "must not be all zero",
    ]);

    let zero_archive_package = signed_full_bootstrap_release_audit_package_with_artifact_bytes(
        &params,
        &evaluation_keys,
        &artifacts,
        valid_audit_report_bytes.clone(),
        vec![0_u8; 32],
        &reviewer_key_pair,
    );
    ExecutionAuditProofCase {
        package: &zero_archive_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "must not be all zero",
    ]);

    let unheadered_archive_package =
        signed_full_bootstrap_release_audit_package_with_artifact_bytes(
            &params,
            &evaluation_keys,
            &artifacts,
            valid_audit_report_bytes.clone(),
            b"soracloud-core-full-bootstrap-audit-archive-without-header".to_vec(),
            &reviewer_key_pair,
        );
    ExecutionAuditProofCase {
        package: &unheadered_archive_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "canonical v1 header",
    ]);

    let mut zero_body_archive_bytes =
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1.to_vec();
    zero_body_archive_bytes.extend_from_slice(&[0_u8; 32]);
    let zero_body_archive_package = signed_full_bootstrap_release_audit_package_with_artifact_bytes(
        &params,
        &evaluation_keys,
        &artifacts,
        valid_audit_report_bytes.clone(),
        zero_body_archive_bytes,
        &reviewer_key_pair,
    );
    ExecutionAuditProofCase {
        package: &zero_body_archive_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "body must not be all zero",
    ]);

    let blank_archive_body =
        vec![b' '; iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_BODY_MIN_BYTES];
    let mut blank_body_archive_bytes =
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1.to_vec();
    blank_body_archive_bytes.extend_from_slice(&blank_archive_body);
    let blank_body_archive_package =
        signed_full_bootstrap_release_audit_package_with_artifact_bytes(
            &params,
            &evaluation_keys,
            &artifacts,
            valid_audit_report_bytes.clone(),
            blank_body_archive_bytes,
            &reviewer_key_pair,
        );
    ExecutionAuditProofCase {
        package: &blank_body_archive_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "body must not be blank",
    ]);

    let mut delayed_placeholder_archive_body = vec![b' '; 544];
    delayed_placeholder_archive_body.extend_from_slice(b" delayed pending execution audit archive");
    let delayed_placeholder_archive_bytes = [
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1,
        delayed_placeholder_archive_body.as_slice(),
    ]
    .concat();
    let delayed_placeholder_archive_package =
        signed_full_bootstrap_release_audit_package_with_artifact_bytes(
            &params,
            &evaluation_keys,
            &artifacts,
            valid_audit_report_bytes.clone(),
            delayed_placeholder_archive_bytes,
            &reviewer_key_pair,
        );
    let err = iroha_crypto::fhe_bfv::validate_bfv_full_bootstrap_release_audit_package_v1(
        &delayed_placeholder_archive_package,
    )
    .expect_error();
    assert!(
        format!("{err:?}").contains("placeholder audit artifact"),
        "unexpected delayed placeholder package error: {err:?}"
    );
    ExecutionAuditProofCase {
        package: &delayed_placeholder_archive_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "placeholder audit artifact",
    ]);

    for sentinel in [
        b"sample".as_slice(),
        b"template".as_slice(),
        b"example".as_slice(),
        b"mock".as_slice(),
        b"fixture".as_slice(),
    ] {
        let mut delayed_sentinel_archive_body = vec![b' '; 544];
        delayed_sentinel_archive_body.extend_from_slice(b" delayed ");
        delayed_sentinel_archive_body.extend_from_slice(sentinel);
        delayed_sentinel_archive_body.extend_from_slice(b" execution audit archive");
        let delayed_sentinel_archive_bytes = [
            iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1,
            delayed_sentinel_archive_body.as_slice(),
        ]
        .concat();
        let delayed_sentinel_archive_package =
            signed_full_bootstrap_release_audit_package_with_artifact_bytes(
                &params,
                &evaluation_keys,
                &artifacts,
                valid_audit_report_bytes.clone(),
                delayed_sentinel_archive_bytes,
                &reviewer_key_pair,
            );
        ExecutionAuditProofCase {
            package: &delayed_sentinel_archive_package,
            ..audit_case
        }
        .assert_rejected(&[
            "release audit package failed validation",
            "placeholder audit artifact",
        ]);
    }

    let delayed_nested_archive_body = [
        b"soracloud-core-full-bootstrap-delayed-execution-audit-archive-prefix ",
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1,
        b"nested audit report header hidden after evidence archive body text",
    ]
    .concat();
    let delayed_nested_archive_bytes = [
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1,
        delayed_nested_archive_body.as_slice(),
    ]
    .concat();
    let delayed_nested_archive_package =
        signed_full_bootstrap_release_audit_package_with_artifact_bytes(
            &params,
            &evaluation_keys,
            &artifacts,
            valid_audit_report_bytes.clone(),
            delayed_nested_archive_bytes,
            &reviewer_key_pair,
        );
    ExecutionAuditProofCase {
        package: &delayed_nested_archive_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "audit artifact header",
    ]);

    let copied_audit_body = copied_full_bootstrap_release_audit_body_from_valid_artifacts(
        &valid_audit_report_bytes,
        &valid_audit_archive_bytes,
    );
    let copied_body_report_bytes =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_report_bytes_v1(&copied_audit_body)
            .expect_value();
    let copied_body_archive_bytes =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_archive_bytes_v1(
            &copied_audit_body,
        )
        .expect_value();
    let copied_body_package = signed_full_bootstrap_release_audit_package_with_artifact_bytes(
        &params,
        &evaluation_keys,
        &artifacts,
        copied_body_report_bytes,
        copied_body_archive_bytes,
        &reviewer_key_pair,
    );
    ExecutionAuditProofCase {
        package: &copied_body_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "distinct from evidence archive body",
    ]);

    let (other_secret_key, _other_public_key, _other_relinearization_key) =
        keygen_from_seed(&params, b"soracloud-fhe-stale-release-audit-package-keygen")
            .expect_value();
    let other_artifacts =
        sample_full_bootstrap_circuit_artifacts_for_secret(&params, &other_secret_key);
    let mut stale_evaluation_keys = evaluation_keys.clone();
    stale_evaluation_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material = Some(sample_full_bootstrap_material_for_artifacts(
        &params,
        &other_artifacts,
    ));
    let stale_package = sample_full_bootstrap_release_audit_package(
        &params,
        &stale_evaluation_keys,
        &other_artifacts,
        &reviewer_key_pair,
    );
    ExecutionAuditProofCase {
        package: &stale_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "prover-key artifact hex does not match the governed artifact bytes",
    ]);
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_audited_prover_rejects_malformed_evaluation_key_context()
{
    let fixture = ExecutionAuditFixture::new();
    let audit_case = fixture.proof_case();

    let mut missing_bootstrap_keys = fixture.execution.evaluation_keys.clone();
    missing_bootstrap_keys.bootstrap_key = None;
    ExecutionAuditProofCase {
        evaluation_keys: &missing_bootstrap_keys,
        ..audit_case
    }
    .assert_rejected(&["requires bootstrap key material"]);

    let mut refresh_only_keys = fixture.execution.evaluation_keys.clone();
    refresh_only_keys.bootstrap_key.as_mut().expect_value().mode =
        BfvBootstrapKeyMode::RefreshOnlyV1;
    ExecutionAuditProofCase {
        evaluation_keys: &refresh_only_keys,
        ..audit_case
    }
    .assert_rejected(&["requires FullBootstrapV1 bootstrap key material"]);

    let mut missing_material_keys = fixture.execution.evaluation_keys.clone();
    missing_material_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material = None;
    ExecutionAuditProofCase {
        evaluation_keys: &missing_material_keys,
        ..audit_case
    }
    .assert_rejected(&["requires governed full-bootstrap material"]);

    let mut missing_public_key_digest_keys = fixture.execution.evaluation_keys.clone();
    missing_public_key_digest_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .public_key_digest = None;
    ExecutionAuditProofCase {
        evaluation_keys: &missing_public_key_digest_keys,
        ..audit_case
    }
    .assert_rejected(&["requires governed bootstrap public-key digest"]);

    let mut stale_public_key_digest_keys = fixture.execution.evaluation_keys.clone();
    stale_public_key_digest_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .public_key_digest = Some(Hash::new(b"stale-execution-governed-bootstrap-public-key"));
    ExecutionAuditProofCase {
        evaluation_keys: &stale_public_key_digest_keys,
        ..audit_case
    }
    .assert_rejected(&["refresh transcript public-key digest"]);

    let mut malformed_bootstrap_key_entries = fixture.execution.evaluation_keys.clone();
    malformed_bootstrap_key_entries
        .bootstrap_key
        .as_mut()
        .expect_value()
        .max_refresh_rounds = 1;
    ExecutionAuditProofCase {
        evaluation_keys: &malformed_bootstrap_key_entries,
        ..audit_case
    }
    .assert_rejected(&["max_refresh_rounds"]);

    let mut malformed_zero_refresh_entries = fixture.execution.evaluation_keys.clone();
    malformed_zero_refresh_entries
        .bootstrap_key
        .as_mut()
        .expect_value()
        .zero_refresh
        .c0
        .push(1);
    ExecutionAuditProofCase {
        evaluation_keys: &malformed_zero_refresh_entries,
        ..audit_case
    }
    .assert_rejected(&["must not carry encrypted-zero zero_refresh material"]);

    let mut all_zero_seed_transcript = fixture.execution.transcript.clone();
    all_zero_seed_transcript.rotation_transcripts[0].seed =
        vec![0; BFV_REFRESH_TRANSCRIPT_SEED_MAX_BYTES];
    ExecutionAuditProofCase {
        transcript: &all_zero_seed_transcript,
        ..audit_case
    }
    .assert_rejected(&[
        "refresh transcript failed exact-lift validation",
        "rotation_transcripts.seed",
    ]);

    let mut stale_package_with_all_zero_transcript = fixture.package.clone();
    stale_package_with_all_zero_transcript.record_digest =
        Hash::new(b"stale-execution-package-digest-behind-transcript-inventory-error");
    let err = prove_soracloud_fhe_full_bootstrap_execution_proofs_for_claims_with_release_audit_v1(
        &fixture.execution.params,
        &fixture.execution.evaluation_keys,
        &all_zero_seed_transcript,
        &fixture.execution.artifacts,
        &fixture.execution.input,
        &fixture.execution.output,
        BfvCiphertextBoundModeV1::ExactResidualMultiple,
        fixture.execution.input_bound,
        fixture.execution.output_bound,
        &fixture.verifier_key,
        &stale_package_with_all_zero_transcript,
        fixture.package_digest,
        "sora-zk-audit-wg-2026",
        fixture.reviewer_key_pair.public_key(),
    )
    .expect_error();
    let debug = format!("{err:?}");
    assert_invalid_parameter_contains(
        err.clone(),
        "refresh transcript failed exact-lift validation",
    );
    assert_invalid_parameter_contains(err, "rotation_transcripts.seed");
    assert!(
        !debug.contains("release audit package failed validation"),
        "transcript inventory diagnostics must not be masked by stale package validation: {debug}"
    );

    let mut stale_transcript_body = fixture.execution.transcript.clone();
    stale_transcript_body.rotation_transcripts[0]
        .seed
        .extend_from_slice(b"-stale-execution-audited-prover");
    ExecutionAuditProofCase {
        transcript: &stale_transcript_body,
        ..audit_case
    }
    .assert_rejected(&["refresh transcript failed exact-lift validation"]);

    ExecutionAuditProofCase {
        bound_mode: BfvCiphertextBoundModeV1::BoundedNoise,
        ..audit_case
    }
    .assert_rejected(&["refresh transcript failed bounded-noise validation"]);
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_audited_prover_rejects_wrong_verifier_key() {
    let fixture = ExecutionAuditFixture::new();
    let wrong_verifier_key = sample_fhe_full_bootstrap_material_stark_vk_box();
    ExecutionAuditProofCase {
        verifier_key: &wrong_verifier_key,
        ..fixture.proof_case()
    }
    .assert_rejected(&["verifier key must match governed artifact"]);
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_prover_accepts_native_verifier_key_preflight() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let native_vk_box = sample_fhe_full_bootstrap_execution_native_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let prover_input_material = execution.prover_input_material();
    let proof = execution
        .prove_from_prover_input(&prover_input_material, &native_vk_box)
        .expect_value();
    assert_eq!(proof.proof.vk_commitment, Some(crate::zk::hash_vk(&vk_box)));
    let envelope = full_bootstrap_execution_proof_attachment_envelope(&proof.proof).expect_value();
    let open: StarkFriOpenProofV1 = norito::decode_from_bytes(&envelope.proof_bytes).expect_value();
    assert!(
        crate::zk_stark::verify_stark_fri_bfv_full_bootstrap_air_envelope(
            &open.envelope_bytes,
            &prover_input_material,
        ),
        "Core release-prover output must satisfy the shared BFV native STARK verifier"
    );
}
