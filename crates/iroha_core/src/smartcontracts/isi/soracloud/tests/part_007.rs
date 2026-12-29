fn retarget_proof_backend(attachment: &mut ProofAttachment, backend: &str, circuit_id: &str) {
    attachment.backend = backend.to_owned();
    attachment.proof.backend = backend.to_owned();
    attachment.vk_ref = iroha_data_model::proof::VerifyingKeyId::new(backend, circuit_id);
}

#[cfg(feature = "zk-stark")]
#[derive(Clone, Copy)]
enum NativeAirBackendExpectation {
    Accept,
    StarkDisabled,
    ProofCap,
}

#[cfg(feature = "zk-stark")]
fn exercise_native_air_backend(
    seed: &[u8],
    expectation: NativeAirBackendExpectation,
) -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let (_, vk_commitment) =
        install_fhe_full_bootstrap_execution_verifier_record(&mut stx, vk_box.clone());
    assert_eq!(vk_commitment, crate::zk::hash_vk(&vk_box));
    let (statement_hash, native) = sample_safe_full_bootstrap_bfv_native_air_envelope(seed);
    let public_padding_context =
        sample_full_bootstrap_bfv_native_air_public_padding_context_for_statement(
            statement_hash,
            &native,
        );
    let proof =
        sample_full_bootstrap_execution_bfv_native_air_proof(statement_hash, &native, &vk_box);
    let proof_cap = if matches!(expectation, NativeAirBackendExpectation::ProofCap) {
        let envelope = full_bootstrap_execution_proof_attachment_envelope(&proof.proof)?;
        let open =
            norito::decode_from_bytes::<StarkFriOpenProofV1>(&envelope.proof_bytes).expect_value();
        assert!(
            open.envelope_bytes.len() > 1,
            "sample native envelope must have a meaningful byte cap"
        );
        Some(open.envelope_bytes.len() - 1)
    } else {
        None
    };
    enable_stark_sample_proof_quotas(&mut stx, &[proof.proof.proof.bytes.len()]);
    match expectation {
        NativeAirBackendExpectation::Accept => {}
        NativeAirBackendExpectation::StarkDisabled => stx.zk.stark.enabled = false,
        NativeAirBackendExpectation::ProofCap => {
            stx.zk.stark.max_proof_bytes = proof_cap.expect_value();
        }
    }

    let result = verify_soracloud_fhe_full_bootstrap_execution_proof_backend(
        &proof.proof,
        statement_hash,
        public_padding_context,
        &vk_box,
        &mut stx,
    );
    match expectation {
        NativeAirBackendExpectation::Accept => result.expect_value(),
        NativeAirBackendExpectation::StarkDisabled => {
            assert_invalid_parameter_contains(
                result.expect_error(),
                "STARK verification is disabled",
            );
        }
        NativeAirBackendExpectation::ProofCap => {
            assert_invalid_parameter_contains(result.expect_error(), "STARK proof byte cap");
        }
    }
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_prover_rejects_verifier_input_cases() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let prover_input_material = execution.prover_input_material();

    #[derive(Clone, Copy)]
    enum ProverInputMutation {
        UnboundVerifierKey,
        StaleProverKeyCommitment,
        StaleVerifierKeyCommitment,
        VerifierKeyMaterialMetadataDrift,
    }

    for (label, mutation, expected_diagnostic) in [
        (
            "unbound_verifier_key",
            ProverInputMutation::UnboundVerifierKey,
            "verifier key must match prover input material",
        ),
        (
            "stale_prover_key_commitment",
            ProverInputMutation::StaleProverKeyCommitment,
            "material commitment",
        ),
        (
            "stale_verifier_key_commitment",
            ProverInputMutation::StaleVerifierKeyCommitment,
            "material commitment",
        ),
        (
            "verifier_key_material_metadata_drift",
            ProverInputMutation::VerifierKeyMaterialMetadataDrift,
            "statement material field count",
        ),
    ] {
        let mut case_prover_input_material = prover_input_material.clone();
        let mut case_vk_box = vk_box.clone();
        let verify_key_material = matches!(
            mutation,
            ProverInputMutation::VerifierKeyMaterialMetadataDrift
        );

        match mutation {
            ProverInputMutation::UnboundVerifierKey => {
                let mut payload: crate::zk_stark::StarkFriVerifyingKeyV1 =
                    norito::decode_from_bytes(&case_vk_box.bytes).expect_value();
                payload.queries = payload.queries.saturating_add(1);
                case_vk_box.bytes = norito::to_bytes(&payload).expect_value();
            }
            ProverInputMutation::StaleProverKeyCommitment => {
                case_prover_input_material
                    .prover_key
                    .key_material_commitment =
                    Hash::new(b"stale core full-bootstrap prover input proof-key commitment");
            }
            ProverInputMutation::StaleVerifierKeyCommitment => {
                case_prover_input_material
                    .verifier_key
                    .key_material_commitment =
                    Hash::new(b"stale core full-bootstrap prover input verifier-key commitment");
            }
            ProverInputMutation::VerifierKeyMaterialMetadataDrift => {
                let mut material_envelope:
                    iroha_crypto::fhe_bfv::BfvFullBootstrapProofKeyMaterialEnvelopeV1 =
                    norito::decode_from_bytes(&case_prover_input_material.verifier_key.key_material)
                        .expect_value();
                material_envelope.statement_material_field_count = material_envelope
                    .statement_material_field_count
                    .checked_add(1)
                    .expect_value();
                case_prover_input_material.verifier_key.key_material =
                    norito::to_bytes(&material_envelope).expect_value();
            }
        }

        let err = if verify_key_material {
            full_bootstrap_execution_prover_input_material_verifier_key(&case_prover_input_material)
                .expect_error()
        } else {
            execution
                .prove_from_prover_input(&case_prover_input_material, &case_vk_box)
                .expect_error()
        };
        assert_invalid_parameter_case_contains(label, err, expected_diagnostic);
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_prover_rejects_stale_prefix_trace_against_artifacts() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let prover_input_material = execution.prover_input_material();

    let mut stale_witness = prover_input_material
        .proof_input_material
        .witness_material
        .clone();
    let stale_prefix_c0 = &mut stale_witness.trace.coefficient_to_slot_output.c0[0];
    *stale_prefix_c0 = (*stale_prefix_c0 + 1) % execution.params.ciphertext_modulus;
    let stale_proof_input = bfv_full_bootstrap_execution_proof_input_material_v1(
        &execution.transcript.public_key,
        &stale_witness,
    )
    .expect_value();
    let stale_prover_input = bfv_full_bootstrap_execution_prover_input_material_v1(
        &stale_proof_input,
        &prover_input_material.prover_key,
        &prover_input_material.verifier_key,
    )
    .expect_value();
    validate_bfv_full_bootstrap_execution_prover_input_material_v1(&stale_prover_input)
        .expect_value();

    let err = execution
        .prove_from_prover_input(&stale_prover_input, &vk_box)
        .expect_error();
    assert_invalid_parameter_contains(err, "governed artifact trace");
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_prover_rejects_stale_galois_key_set() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let prover_input_material = execution.prover_input_material();
    let mut stale_evaluation_keys = execution.evaluation_keys.clone();
    let stale_galois_coefficient = stale_evaluation_keys.galois_keys[0].entries[0].b[0];
    stale_evaluation_keys.galois_keys[0].entries[0].b[0] =
        (stale_galois_coefficient + 1) % execution.params.ciphertext_modulus;

    let err = execution
        .prove_from_prover_input_and_materials(
            &stale_evaluation_keys,
            &execution.artifacts,
            &prover_input_material,
            &vk_box,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "Galois key set digest mismatch");
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_prover_rejects_stale_galois_key_set_digest() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let prover_input_material = execution.prover_input_material();

    let mut stale_witness = prover_input_material
        .proof_input_material
        .witness_material
        .clone();
    stale_witness.galois_key_set_digest =
        Hash::new(b"stale Core full-bootstrap prover-input Galois key-set digest");
    assert_ne!(
        stale_witness.galois_key_set_digest,
        prover_input_material
            .proof_input_material
            .witness_material
            .galois_key_set_digest,
        "fixture must retarget the embedded Galois key-set digest"
    );
    let stale_proof_input = bfv_full_bootstrap_execution_proof_input_material_v1(
        &execution.transcript.public_key,
        &stale_witness,
    )
    .expect_value();
    let stale_prover_input = bfv_full_bootstrap_execution_prover_input_material_v1(
        &stale_proof_input,
        &prover_input_material.prover_key,
        &prover_input_material.verifier_key,
    )
    .expect_value();
    validate_bfv_full_bootstrap_execution_prover_input_material_v1(&stale_prover_input)
        .expect_value();

    let err = execution
        .prove_from_prover_input(&stale_prover_input, &vk_box)
        .expect_error();
    assert_invalid_parameter_contains(err, "Galois key set digest mismatch");
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_prover_rejects_stale_proof_key_artifacts() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let prover_input_material = execution.prover_input_material();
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
    let stale_evaluator_artifact_set_digest =
        Hash::new(b"retargeted Core full-bootstrap proof-key evaluator artifact set digest v1");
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
        .prove_from_prover_input_and_materials(
            &execution.evaluation_keys,
            &stale_prover_artifacts,
            &prover_input_material,
            &vk_box,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "artifact bundle digest mismatch");

    let mut stale_verifier_artifacts = execution.artifacts.clone();
    stale_verifier_artifacts.verifier_key = stale_verifier_key_artifact;
    let err = execution
        .prove_from_prover_input_and_materials(
            &execution.evaluation_keys,
            &stale_verifier_artifacts,
            &prover_input_material,
            &vk_box,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "artifact bundle digest mismatch");
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_prover_rejects_trace_and_air_binding_cases() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let prover_input_material = execution.prover_input_material();

    #[derive(Clone, Copy)]
    enum ProverInputMaterialMutation {
        StaleTraceRow,
        StaleTraceDigest,
        StaleAirContractDigest,
        StaleAirArtifactDigest,
        StaleAirEvaluationTraceDigest,
        NonzeroAirComposition,
        StaleAirEvaluationDigest,
    }

    for (label, mutation, expected_diagnostic) in [
        (
            "stale_trace_row",
            ProverInputMaterialMutation::StaleTraceRow,
            "rows do not match",
        ),
        (
            "stale_trace_digest",
            ProverInputMaterialMutation::StaleTraceDigest,
            "arithmetic trace material digest",
        ),
        (
            "stale_air_contract_digest",
            ProverInputMaterialMutation::StaleAirContractDigest,
            "arithmetic AIR constraint-system",
        ),
        (
            "stale_air_artifact_digest",
            ProverInputMaterialMutation::StaleAirArtifactDigest,
            "arithmetic AIR artifact digest mismatch",
        ),
        (
            "stale_air_evaluation_trace_digest",
            ProverInputMaterialMutation::StaleAirEvaluationTraceDigest,
            "trace material digest mismatch",
        ),
        (
            "nonzero_air_composition",
            ProverInputMaterialMutation::NonzeroAirComposition,
            "composition value 0 must be zero",
        ),
        (
            "stale_air_evaluation_digest",
            ProverInputMaterialMutation::StaleAirEvaluationDigest,
            "arithmetic AIR evaluation material digest mismatch",
        ),
    ] {
        let mut case_prover_input_material = prover_input_material.clone();
        match mutation {
            ProverInputMaterialMutation::StaleTraceRow => {
                let trace_value = case_prover_input_material.arithmetic_trace_material.rows[0][9];
                case_prover_input_material.arithmetic_trace_material.rows[0][9] =
                    if trace_value == 0 { 1 } else { trace_value - 1 };
            }
            ProverInputMaterialMutation::StaleTraceDigest => {
                case_prover_input_material.arithmetic_trace_material_digest =
                    Hash::new(b"stale core full-bootstrap prover input trace material digest");
            }
            ProverInputMaterialMutation::StaleAirContractDigest => {
                case_prover_input_material.arithmetic_air_constraint_system_digest =
                    Hash::new(b"stale core full-bootstrap prover input AIR contract digest");
            }
            ProverInputMaterialMutation::StaleAirArtifactDigest => {
                case_prover_input_material.arithmetic_air_constraint_system_artifact_digest =
                    Hash::new(b"stale core full-bootstrap prover input AIR artifact digest");
            }
            ProverInputMaterialMutation::StaleAirEvaluationTraceDigest => {
                case_prover_input_material
                    .arithmetic_air_evaluation_material
                    .arithmetic_trace_material_digest =
                    Hash::new(b"stale core full-bootstrap AIR evaluation trace material digest");
            }
            ProverInputMaterialMutation::NonzeroAirComposition => {
                case_prover_input_material
                    .arithmetic_air_evaluation_material
                    .composition_values[0] = 1;
            }
            ProverInputMaterialMutation::StaleAirEvaluationDigest => {
                case_prover_input_material.arithmetic_air_evaluation_material_digest =
                    Hash::new(b"stale core full-bootstrap AIR evaluation material digest");
            }
        }

        let err = execution
            .prove_from_prover_input(&case_prover_input_material, &vk_box)
            .expect_error();
        assert_invalid_parameter_case_contains(label, err, expected_diagnostic);
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_prover_rejects_input_material_validation_cases() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let input_material = execution.proof_input_material();

    #[derive(Clone, Copy)]
    enum InputMaterialMutation {
        WrongCircuitVerifierKey,
        StaleStatementHash,
        ZeroStatementHash,
        MalformedPublicKey,
    }

    for (label, mutation, expected_diagnostic) in [
        (
            "wrong_circuit_verifier_key",
            InputMaterialMutation::WrongCircuitVerifierKey,
            "circuit id mismatch",
        ),
        (
            "stale_statement_hash",
            InputMaterialMutation::StaleStatementHash,
            "proof input material statement hash mismatch",
        ),
        (
            "zero_statement_hash",
            InputMaterialMutation::ZeroStatementHash,
            "zero hash",
        ),
        (
            "malformed_public_key",
            InputMaterialMutation::MalformedPublicKey,
            "public key a length",
        ),
    ] {
        let mut case_input_material = input_material.clone();
        let case_vk_box = match mutation {
            InputMaterialMutation::WrongCircuitVerifierKey => {
                sample_fhe_full_bootstrap_material_stark_vk_box()
            }
            InputMaterialMutation::StaleStatementHash => {
                case_input_material.statement_hash =
                    Hash::new(b"stale-soracloud-full-bootstrap-execution-proof-input-statement");
                vk_box.clone()
            }
            InputMaterialMutation::ZeroStatementHash => {
                case_input_material.statement_hash = Hash::prehashed([0_u8; Hash::LENGTH]);
                vk_box.clone()
            }
            InputMaterialMutation::MalformedPublicKey => {
                case_input_material.public_key.a.pop();
                vk_box.clone()
            }
        };

        let err = prove_soracloud_fhe_full_bootstrap_execution_proof_from_input_material_v1(
            &case_input_material,
            &case_vk_box,
        )
        .expect_error();
        assert_invalid_parameter_case_contains(label, err, expected_diagnostic);
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_helper_emits_native_air_proofs() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let proofs = execution.release_proofs(&vk_box);
    assert_eq!(proofs.len(), execution.output.slots.len());
    for proof in proofs {
        proof.validate().expect_value();
        assert_eq!(proof.proof.vk_commitment, Some(crate::zk::hash_vk(&vk_box)));
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_helper_accepts_native_verifier_key_preflight() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let native_vk_box = sample_fhe_full_bootstrap_execution_native_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let proofs = execution.release_proofs(&native_vk_box);
    assert_eq!(proofs.len(), execution.output.slots.len());
    for proof in proofs {
        assert_eq!(proof.proof.vk_commitment, Some(crate::zk::hash_vk(&vk_box)));
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_generic_binding_air_active_verifier()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let vk_commitment = execution.install_governed_verifier(&mut stx, &vk_box);
    assert_eq!(vk_commitment, crate::zk::hash_vk(&vk_box));
    let proofs = execution.binding_air_proofs(&vk_box);
    execution.enable_proof_quotas(&mut stx, &proofs);

    let err = execution.verify(&mut stx, &proofs).expect_error();
    assert_invalid_parameter_contains(err, FHE_FULL_BOOTSTRAP_GENERIC_BINDING_AIR_REJECTED);
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_accepts_release_prover_native_air_active_verifier()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    execution.install_governed_verifier(&mut stx, &vk_box);
    let proofs = execution.release_proofs(&vk_box);
    execution.enable_proof_quotas(&mut stx, &proofs);

    execution.verify(&mut stx, &proofs).expect_value();
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_release_prover_trace_root_drift()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let governed_verifier_key = execution.governed_verifier_key().expect_value();
    install_fhe_full_bootstrap_execution_verifier_record(&mut stx, governed_verifier_key);
    let mut proofs = execution.release_proofs(&vk_box);
    mutate_full_bootstrap_execution_native_stark_envelope(&mut proofs[0], |native| {
        native.proof.air.as_mut().expect_value().trace_root[0] ^= 1;
    });
    execution.enable_proof_quotas(&mut stx, &proofs);

    let err = execution.verify(&mut stx, &proofs).expect_error();
    assert_invalid_parameter_contains(err, "trace root does not match governed arithmetic trace");
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_release_prover_opened_air_drift()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let governed_verifier_key = execution.governed_verifier_key().expect_value();
    install_fhe_full_bootstrap_execution_verifier_record(&mut stx, governed_verifier_key);
    let mut proofs = execution.release_proofs(&vk_box);
    mutate_full_bootstrap_execution_native_stark_envelope(&mut proofs[0], |native| {
        native
            .proof
            .air
            .as_mut()
            .expect_value()
            .openings
            .first_mut()
            .expect_value()
            .composition_value = 1;
    });
    execution.enable_proof_quotas(&mut stx, &proofs);

    let err = execution.verify(&mut stx, &proofs).expect_error();
    assert_invalid_parameter_contains(
        err,
        "composition value does not match governed AIR evaluation",
    );
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_release_prover_rejects_role_spliced_artifacts() {
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    let proof_input_material = execution.proof_input_material();

    let mut role_spliced_artifacts = execution.artifacts.clone();
    role_spliced_artifacts.sample_extraction_key =
        encode_bfv_full_bootstrap_circuit_artifact_payload_v1(
            &execution.params,
            1,
            BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
            b"role-spliced-soracloud-execution-release-prover-sample-extraction",
        )
        .expect_value();
    let role_spliced_sample_extraction_digest =
        Hash::new(&role_spliced_artifacts.sample_extraction_key);
    let mut role_spliced_evaluation_keys = execution.evaluation_keys.clone();
    let role_spliced_bootstrap_key = role_spliced_evaluation_keys
        .bootstrap_key
        .as_mut()
        .expect_value();
    role_spliced_bootstrap_key
        .full_bootstrap_material
        .as_mut()
        .expect_value()
        .sample_extraction_key_digest = role_spliced_sample_extraction_digest;
    let role_spliced_evaluator_artifact_set_digest = {
        let role_spliced_material = role_spliced_bootstrap_key
            .full_bootstrap_material
            .as_ref()
            .expect_value();
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_evaluator_artifact_set_digest_from_material_v1(
            &execution.params,
            role_spliced_material,
        )
        .expect_value()
    };
    let role_spliced_public_input_schema_digest = role_spliced_bootstrap_key
        .full_bootstrap_material
        .as_ref()
        .expect_value()
        .proof_public_input_schema_digest;
    let role_spliced_prover_key_material =
        encode_bfv_full_bootstrap_native_stark_fri_prover_key_material_v1(
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
        )
        .expect_value();
    let role_spliced_verifier_key_material =
        sample_full_bootstrap_native_verifier_material_for_core_vk(&vk_box);
    let (role_spliced_prover_key, role_spliced_verifier_key) =
        bfv_full_bootstrap_proof_key_pair_from_key_material_v1(
            &execution.params,
            1,
            role_spliced_public_input_schema_digest,
            role_spliced_evaluator_artifact_set_digest,
            &role_spliced_prover_key_material,
            &role_spliced_verifier_key_material,
        )
        .expect_value();
    role_spliced_artifacts.prover_key = encode_bfv_full_bootstrap_proof_key_artifact_v1(
        &execution.params,
        1,
        BfvFullBootstrapCircuitArtifactRoleV1::ProverKey,
        &role_spliced_prover_key,
    )
    .expect_value();
    role_spliced_artifacts.verifier_key = encode_bfv_full_bootstrap_proof_key_artifact_v1(
        &execution.params,
        1,
        BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
        &role_spliced_verifier_key,
    )
    .expect_value();
    let role_spliced_prover_key_digest = Hash::new(&role_spliced_artifacts.prover_key);
    let role_spliced_verifier_key_digest = Hash::new(&role_spliced_artifacts.verifier_key);
    {
        let role_spliced_material = role_spliced_bootstrap_key
            .full_bootstrap_material
            .as_mut()
            .expect_value();
        role_spliced_material.proof_key_pair_commitment =
            role_spliced_prover_key.proof_key_pair_commitment;
        role_spliced_material.prover_key_digest = role_spliced_prover_key_digest;
        role_spliced_material.prover_key_material_commitment =
            role_spliced_prover_key.key_material_commitment;
        role_spliced_material.verifier_key_digest = role_spliced_verifier_key_digest;
        role_spliced_material.verifier_key_material_commitment =
            role_spliced_verifier_key.key_material_commitment;
    }
    let role_spliced_material = role_spliced_bootstrap_key
        .full_bootstrap_material
        .as_ref()
        .expect_value();
    let mut role_spliced_witness_material = proof_input_material.witness_material.clone();
    role_spliced_witness_material.bootstrap_key = role_spliced_bootstrap_key.clone();
    role_spliced_witness_material.full_bootstrap_material_digest =
        bfv_full_bootstrap_circuit_material_digest(&execution.params, role_spliced_material)
            .expect_value();
    role_spliced_witness_material.artifact_bundle_digest =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_circuit_artifact_bundle_digest_from_material_v1(
            &execution.params,
            role_spliced_material,
        )
        .expect_value();
    let role_spliced_proof_input_material = bfv_full_bootstrap_execution_proof_input_material_v1(
        &execution.transcript.public_key,
        &role_spliced_witness_material,
    )
    .expect_value();
    let role_spliced_prover_input_material = bfv_full_bootstrap_execution_prover_input_material_v1(
        &role_spliced_proof_input_material,
        &role_spliced_prover_key,
        &role_spliced_verifier_key,
    )
    .expect_value();
    validate_bfv_full_bootstrap_execution_prover_input_material_v1(
        &role_spliced_prover_input_material,
    )
    .expect_value();

    let err = execution
        .prove_from_prover_input_and_materials(
            &role_spliced_evaluation_keys,
            &role_spliced_artifacts,
            &role_spliced_prover_input_material,
            &vk_box,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "role");
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_accepts_bfv_native_zero_composition_air_active_verifier()
-> Result<(), eyre::Report> {
    exercise_native_air_backend(
        b"full-bootstrap-native-zero-composition-active-verifier",
        NativeAirBackendExpectation::Accept,
    )
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_bfv_native_air_when_stark_disabled()
-> Result<(), eyre::Report> {
    exercise_native_air_backend(
        b"full-bootstrap-native-zero-composition-stark-disabled",
        NativeAirBackendExpectation::StarkDisabled,
    )
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_bfv_native_air_over_stark_proof_cap()
-> Result<(), eyre::Report> {
    exercise_native_air_backend(
        b"full-bootstrap-native-zero-composition-stark-proof-cap",
        NativeAirBackendExpectation::ProofCap,
    )
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_requires_governed_native_air_material()
-> Result<(), eyre::Report> {
    let label = "FHE full-bootstrap execution proof";
    let (statement_hash, native) = sample_safe_full_bootstrap_bfv_native_air_envelope(
        b"full-bootstrap-native-air-requires-governed-material",
    );
    let (expected_trace_rows, expected_composition_values) =
        sample_full_bootstrap_bfv_native_air_material(statement_hash, native.params.n_log2);
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let proof =
        sample_full_bootstrap_execution_bfv_native_air_proof(statement_hash, &native, &vk_box);
    let envelope = full_bootstrap_execution_proof_attachment_envelope(&proof.proof)?;
    let guardrails = || crate::zk::ZkVerifyGuardrails {
        halo2_enabled: true,
        halo2_max_envelope_bytes: usize::MAX,
        halo2_max_proof_bytes: usize::MAX,
        stark_enabled: true,
        stark_max_envelope_bytes: usize::MAX,
        stark_max_proof_bytes: usize::MAX,
    };

    let missing_rows_context = Some(BfvFullBootstrapNativeAirPublicPaddingContext {
        slot_index: 0,
        bound_mode: BfvFullBootstrapExecutionProofBoundModeV1::ExactResidualMultiple,
        trace_material_digest: sample_full_bootstrap_bfv_native_air_trace_material_digest(),
        expected_trace_material_digest: Some(
            sample_full_bootstrap_bfv_native_air_trace_material_digest(),
        ),
        expected_trace_rows: None,
        expected_composition_values: Some(expected_composition_values.clone()),
    });
    let err = verify_soracloud_fhe_full_bootstrap_arithmetic_stark_air(
        label,
        FHE_INPUT_ADMISSION_BACKEND,
        &envelope,
        statement_hash,
        missing_rows_context,
        guardrails(),
        proof.proof.proof.bytes.len(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "governed trace rows are required");

    let missing_composition_context = Some(BfvFullBootstrapNativeAirPublicPaddingContext {
        slot_index: 0,
        bound_mode: BfvFullBootstrapExecutionProofBoundModeV1::ExactResidualMultiple,
        trace_material_digest: sample_full_bootstrap_bfv_native_air_trace_material_digest(),
        expected_trace_material_digest: Some(
            sample_full_bootstrap_bfv_native_air_trace_material_digest(),
        ),
        expected_trace_rows: Some(expected_trace_rows),
        expected_composition_values: None,
    });
    let err = verify_soracloud_fhe_full_bootstrap_arithmetic_stark_air(
        label,
        FHE_INPUT_ADMISSION_BACKEND,
        &envelope,
        statement_hash,
        missing_composition_context,
        guardrails(),
        proof.proof.proof.bytes.len(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "governed composition values are required");
    Ok(())
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
#[test]
fn soracloud_fhe_full_bootstrap_execution_guarded_verifier_requires_governed_native_air_material()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let (_vk_id, vk_commitment) =
        install_fhe_full_bootstrap_execution_verifier_record(&mut stx, vk_box.clone());
    assert_eq!(vk_commitment, crate::zk::hash_vk(&vk_box));
    stx.apply();

    let (statement_hash, native) = sample_safe_full_bootstrap_bfv_native_air_envelope(
        b"full-bootstrap-native-air-preverify-requires-governed-material",
    );
    let (_, expected_composition_values) =
        expected_full_bootstrap_bfv_native_air_material(statement_hash, &native.params);
    let proof =
        sample_full_bootstrap_execution_bfv_native_air_proof(statement_hash, &native, &vk_box);
    let mut stx = state_block.transaction();
    enable_stark_sample_proof_quotas(&mut stx, &[proof.proof.proof.bytes.len()]);

    let err = verify_soracloud_fhe_full_bootstrap_execution_proof_backend(
        &proof.proof,
        statement_hash,
        BfvFullBootstrapNativeAirPublicPaddingContext {
            slot_index: 0,
            bound_mode: BfvFullBootstrapExecutionProofBoundModeV1::ExactResidualMultiple,
            trace_material_digest: sample_full_bootstrap_bfv_native_air_trace_material_digest(),
            expected_trace_material_digest: Some(
                sample_full_bootstrap_bfv_native_air_trace_material_digest(),
            ),
            expected_trace_rows: None,
            expected_composition_values: Some(expected_composition_values),
        },
        &vk_box,
        &mut stx,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "governed trace rows are required");
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_generic_air_drift()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    execution.install_governed_verifier(&mut stx, &vk_box);
    let proofs = execution.binding_air_proofs(&vk_box);
    stx.apply();

    for (tamper, expected_error) in native_air_tamper_cases() {
        let mut drifted_proofs = proofs.clone();
        mutate_full_bootstrap_execution_native_stark_envelope(&mut drifted_proofs[0], |native| {
            apply_native_air_tamper(native, tamper);
        });
        let mut stx = state_block.transaction();
        execution.enable_proof_quotas(&mut stx, &drifted_proofs);
        let err = execution.verify(&mut stx, &drifted_proofs).expect_error();
        assert_invalid_parameter_contains(
            err,
            full_bootstrap_generic_air_tamper_error(tamper, expected_error),
        );
    }
    Ok(())
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
#[test]
#[allow(clippy::too_many_lines)]
fn soracloud_fhe_full_bootstrap_execution_guarded_verifier_rejects_release_native_air_drift()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    execution.install_governed_verifier(&mut stx, &vk_box);
    let base_proofs = execution.release_proofs(&vk_box);
    stx.apply();

    for (tamper, _) in native_air_tamper_cases() {
        let mut drifted_proofs = base_proofs.clone();
        mutate_full_bootstrap_execution_native_stark_envelope(&mut drifted_proofs[0], |native| {
            apply_native_air_tamper(native, tamper);
        });
        let mut stx = state_block.transaction();
        execution.enable_proof_quotas(&mut stx, &drifted_proofs);

        let err = execution.verify(&mut stx, &drifted_proofs).expect_error();
        assert_invalid_parameter_contains(err, full_bootstrap_bfv_native_air_tamper_error(tamper));
    }

    Ok(())
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
#[test]
#[allow(clippy::too_many_lines)]
fn soracloud_fhe_full_bootstrap_execution_guarded_verifier_rejects_release_native_air_root_drift()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    execution.install_governed_verifier(&mut stx, &vk_box);
    let base_proofs = execution.release_proofs(&vk_box);
    stx.apply();

    let mut composition_root_drift = base_proofs.clone();
    let drifted_composition_root = [0xCF; Hash::LENGTH];
    mutate_full_bootstrap_execution_native_stark_envelope(
        &mut composition_root_drift[0],
        |native| {
            native
                .proof
                .commits
                .roots
                .first_mut()
                .expect_value()
                .copy_from_slice(&drifted_composition_root);
            native.proof.air.as_mut().expect_value().composition_root = drifted_composition_root;
        },
    );
    {
        let mut stx = state_block.transaction();
        execution.enable_proof_quotas(&mut stx, &composition_root_drift);
        let err = execution
            .verify(&mut stx, &composition_root_drift)
            .expect_error();
        assert_invalid_parameter_contains(
            err,
            "composition root does not match governed AIR evaluation",
        );
    }

    let mut base_root_mismatch = base_proofs;
    mutate_full_bootstrap_execution_native_stark_envelope(&mut base_root_mismatch[0], |native| {
        native
            .proof
            .commits
            .roots
            .first_mut()
            .expect_value()
            .copy_from_slice(&[0xD0; Hash::LENGTH]);
    });
    {
        let mut stx = state_block.transaction();
        execution.enable_proof_quotas(&mut stx, &base_root_mismatch);
        let err = execution
            .verify(&mut stx, &base_root_mismatch)
            .expect_error();
        assert_invalid_parameter_contains(err, "composition root mismatch");
    }

    Ok(())
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
#[test]
#[allow(clippy::too_many_lines)]
fn soracloud_fhe_full_bootstrap_execution_guarded_verifier_rejects_release_native_air_opening_commitment_drift()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&vk_box);
    execution.install_governed_verifier(&mut stx, &vk_box);
    let base_proofs = execution.release_proofs(&vk_box);
    stx.apply();

    for (tamper, expected_error) in execution_native_air_replay_tamper_cases() {
        let mut drifted_proofs = base_proofs.clone();
        mutate_full_bootstrap_execution_native_stark_envelope(&mut drifted_proofs[0], |native| {
            apply_execution_native_air_replay_tamper(native, tamper);
        });
        let mut stx = state_block.transaction();
        execution.enable_proof_quotas(&mut stx, &drifted_proofs);

        let err = execution.verify(&mut stx, &drifted_proofs).expect_error();
        assert_invalid_parameter_contains(err, expected_error);
    }

    Ok(())
}

#[cfg(feature = "zk-preverify")]
#[test]
fn soracloud_fhe_full_bootstrap_execution_guarded_verifier_rejects_invalid_native_air()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    #[cfg(feature = "zk-stark")]
    let vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    #[cfg(feature = "zk-stark")]
    let (
        params,
        evaluation_keys,
        transcript,
        artifacts,
        job,
        input,
        output,
        input_bound,
        output_bound,
    ) = sample_full_bootstrap_execution_verification_case_with_verifier_key(&vk_box);
    #[cfg(not(feature = "zk-stark"))]
    let (
        params,
        evaluation_keys,
        transcript,
        artifacts,
        job,
        input,
        output,
        input_bound,
        output_bound,
    ) = sample_full_bootstrap_execution_verification_case();
    #[cfg(feature = "zk-stark")]
    let governed_verifier_key =
        governed_full_bootstrap_execution_verifier_key(&params, &evaluation_keys, &artifacts)
            .expect_value();
    #[cfg(feature = "zk-stark")]
    assert_eq!(governed_verifier_key, vk_box);
    #[cfg(feature = "zk-stark")]
    let (_vk_id, _vk_commitment) =
        install_fhe_full_bootstrap_execution_verifier_record(&mut stx, governed_verifier_key);
    #[cfg(not(feature = "zk-stark"))]
    let governed_verifier_key =
        governed_full_bootstrap_execution_verifier_key(&params, &evaluation_keys, &artifacts)
            .expect_value();
    #[cfg(not(feature = "zk-stark"))]
    let (_vk_id, vk_commitment) =
        install_fhe_full_bootstrap_execution_verifier_record(&mut stx, governed_verifier_key);
    #[cfg(feature = "zk-stark")]
    let proofs = sample_full_bootstrap_execution_binding_air_proofs_for_claims(
        &params,
        &evaluation_keys,
        &transcript,
        &artifacts,
        &input,
        &output,
        input_bound,
        output_bound,
        &vk_box,
    );
    #[cfg(not(feature = "zk-stark"))]
    let proofs = sample_full_bootstrap_execution_proofs_for_claims(
        &params,
        &evaluation_keys,
        &transcript,
        &artifacts,
        &input,
        &output,
        input_bound,
        output_bound,
        vk_commitment,
    );
    stx.apply();
    let mut stx = state_block.transaction();
    #[cfg(feature = "zk-stark")]
    {
        let proof_lengths = proofs
            .iter()
            .map(|proof| proof.proof.proof.bytes.len())
            .collect::<Vec<_>>();
        enable_stark_sample_proof_quotas(&mut stx, &proof_lengths);
    }
    let proof_calls = u32::try_from(proofs.len()).expect_value();
    let full_identifier_slot_count =
        u32::try_from(RAM_LFE_BFV_IDENTIFIER_SLOT_COUNT).expect_value();
    assert!(
        stx.zk.max_verify_calls_per_tx >= full_identifier_slot_count,
        "default confidential max_verify_calls_per_tx must admit one full Soracloud identifier proof batch"
    );
    assert!(
        stx.zk.max_verify_calls_per_tx >= proof_calls,
        "default confidential max_verify_calls_per_tx must admit this proof batch"
    );
    assert!(
        stx.zk.max_verify_calls_per_block >= proof_calls,
        "default confidential max_verify_calls_per_block must admit this proof batch"
    );

    let result = verify_soracloud_fhe_full_bootstrap_execution_proofs(
        &mut stx,
        &params,
        &evaluation_keys,
        &transcript,
        &job,
        std::slice::from_ref(&input),
        &[input_bound],
        &output,
        Some(output_bound),
        BfvCiphertextBoundModeV1::ExactResidualMultiple,
        Some(&artifacts),
        &proofs,
    );
    #[cfg(feature = "zk-stark")]
    {
        let err = result.expect_error();
        assert_invalid_parameter_contains(err, FHE_FULL_BOOTSTRAP_GENERIC_BINDING_AIR_REJECTED);
    }
    #[cfg(not(feature = "zk-stark"))]
    {
        let err = result.expect_error();
        assert_invalid_parameter_contains(err, "requires the zk-stark feature");
    }
    Ok(())
}

#[test]
fn soracloud_fhe_bootstrap_key_proof_envelope_uses_bootstrap_attachment_context() {
    let policy = sample_fhe_policy();
    let statement_hash = policy
        .bootstrap_key_zero_refresh_proof_statement_digest
        .expect_value();
    let proof = sample_fhe_bootstrap_key_proof(statement_hash, [0x42; Hash::LENGTH]);
    bootstrap_key_proof_attachment_envelope(&proof.proof).expect_value();

    let mut unsupported_backend = proof.proof.clone();
    retarget_proof_backend(
        &mut unsupported_backend,
        "stark/fri/debug-proof",
        SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
    );
    let err = bootstrap_key_proof_attachment_envelope(&unsupported_backend).expect_error();
    assert_invalid_parameter_contains(err, "bootstrap-key proof requires");

    let mut forged_envelope_hash = proof.proof.clone();
    forged_envelope_hash.envelope_hash =
        Some(<[u8; Hash::LENGTH]>::from(Hash::new(b"forged-envelope")));
    let err = bootstrap_key_proof_attachment_envelope(&forged_envelope_hash).expect_error();
    match err {
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message,
        )) => {
            assert!(message.contains("invalid FHE bootstrap-key proof attachment"));
            assert!(message.contains("envelope_hash must match proof bytes"));
        }
        other => panic!("unexpected error: {other:?}"),
    }

    assert_eq!(
        FHE_BOOTSTRAP_KEY_PROOF_ATTACHMENT_CONTEXT.max_open_verify_bytes,
        SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_MAX_OPEN_VERIFY_BYTES
    );
    let oversized_outer = proof.proof.clone();
    let oversized_context = SoracloudFheProofAttachmentDecodeContext {
        max_open_verify_bytes: oversized_outer.proof.bytes.len() - 1,
        ..FHE_BOOTSTRAP_KEY_PROOF_ATTACHMENT_CONTEXT
    };
    let envelope = bootstrap_key_proof_attachment_envelope(&oversized_outer).expect_value();
    drop(envelope);
    let err =
        proof_attachment_envelope_with_context(&oversized_outer, &oversized_context).expect_error();
    assert_invalid_parameter_contains(err, "FHE bootstrap-key proof OpenVerifyEnvelope length");
}

#[test]
fn soracloud_fhe_bootstrap_key_proof_backend_uses_bootstrap_attachment_context()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let policy = sample_fhe_policy();
    let statement_hash = policy
        .bootstrap_key_zero_refresh_proof_statement_digest
        .expect_value();
    let proof = sample_fhe_bootstrap_key_proof(statement_hash, [0x42; Hash::LENGTH]);
    let mut unsupported_backend = proof.proof.clone();
    retarget_proof_backend(
        &mut unsupported_backend,
        "stark/fri/debug-proof",
        SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
    );

    let err = verify_soracloud_fhe_bootstrap_key_proof_backend(
        &unsupported_backend,
        statement_hash,
        &mut stx,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "bootstrap-key proof requires");
    Ok(())
}

#[test]
fn soracloud_fhe_base_attachments_require_canonical_bfv_backend() {
    let noncanonical_backend = crate::zk::ZK_BACKEND_STARK_FRI_V1;
    let (service_name, binding_name) = portal_vault_names();
    let state_key = "/state/private/base-noncanonical-backend";
    let payload = sample_fhe_payload(b"alice", b"base-noncanonical-backend");
    let governance_tx_hash = Hash::new(b"gov-base-noncanonical-backend");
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
    proof_attachment_envelope(&admission_proof.proof).expect_value();

    let mut noncanonical_input = admission_proof.proof.clone();
    retarget_proof_backend(
        &mut noncanonical_input,
        noncanonical_backend,
        FHE_INPUT_ADMISSION_CIRCUIT_ID,
    );
    let err = proof_attachment_envelope(&noncanonical_input).expect_error();
    assert_invalid_parameter_contains(err, "canonical BFV STARK/FRI backend");

    let public_key_proof =
        sample_fhe_public_key_proof(Hash::new(b"public-key-noncanonical-backend"), [0x51; 32]);
    public_key_proof_attachment_envelope(&public_key_proof.proof).expect_value();

    let mut noncanonical_public_key = public_key_proof.proof.clone();
    retarget_proof_backend(
        &mut noncanonical_public_key,
        noncanonical_backend,
        SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1,
    );
    let err = public_key_proof_attachment_envelope(&noncanonical_public_key).expect_error();
    assert_invalid_parameter_contains(err, "canonical BFV STARK/FRI backend");

    let bootstrap_key_proof = sample_fhe_bootstrap_key_proof(
        Hash::new(b"bootstrap-key-noncanonical-backend"),
        [0x42; 32],
    );
    bootstrap_key_proof_attachment_envelope(&bootstrap_key_proof.proof).expect_value();

    let mut noncanonical_bootstrap_key = bootstrap_key_proof.proof.clone();
    retarget_proof_backend(
        &mut noncanonical_bootstrap_key,
        noncanonical_backend,
        SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
    );
    let err = bootstrap_key_proof_attachment_envelope(&noncanonical_bootstrap_key).expect_error();
    assert_invalid_parameter_contains(err, "canonical BFV STARK/FRI backend");
}

#[test]
fn soracloud_fhe_full_bootstrap_attachments_require_canonical_bfv_backend() {
    let noncanonical_backend = crate::zk::ZK_BACKEND_STARK_FRI_V1;
    let material_statement_hash = Hash::new(b"full-bootstrap-material-noncanonical-backend");
    let material_proof =
        sample_fhe_full_bootstrap_material_proof(material_statement_hash, [0x62; Hash::LENGTH]);
    full_bootstrap_material_proof_attachment_envelope(&material_proof.proof).expect_value();

    let mut noncanonical_material = material_proof.proof.clone();
    retarget_proof_backend(
        &mut noncanonical_material,
        noncanonical_backend,
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
    );
    let err =
        full_bootstrap_material_proof_attachment_envelope(&noncanonical_material).expect_error();
    assert_invalid_parameter_contains(err, "canonical BFV full-bootstrap STARK/FRI backend");

    let execution_statement_hash = Hash::new(b"full-bootstrap-execution-noncanonical-backend");
    let execution_proof =
        sample_fhe_full_bootstrap_execution_proof(execution_statement_hash, [0x63; Hash::LENGTH]);
    full_bootstrap_execution_proof_attachment_envelope(&execution_proof.proof).expect_value();

    let mut noncanonical_execution = execution_proof.proof.clone();
    retarget_proof_backend(
        &mut noncanonical_execution,
        noncanonical_backend,
        SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
    );
    let err =
        full_bootstrap_execution_proof_attachment_envelope(&noncanonical_execution).expect_error();
    assert_invalid_parameter_contains(err, "canonical BFV full-bootstrap STARK/FRI backend");
}

#[test]
fn soracloud_fhe_bootstrap_key_proof_rejects_unverified_fake_proof() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let policy = sample_fhe_policy();
    let statement_hash = policy
        .bootstrap_key_zero_refresh_proof_statement_digest
        .expect_value();
    #[cfg(feature = "zk-stark")]
    let bootstrap_vk_box = sample_fhe_bootstrap_key_stark_vk_box();
    #[cfg(feature = "zk-stark")]
    let (_vk_id, vk_commitment) =
        install_fhe_bootstrap_key_verifier_record(&mut stx, bootstrap_vk_box);
    #[cfg(not(feature = "zk-stark"))]
    let (_vk_id, vk_commitment) =
        install_fhe_bootstrap_key_verifier_record(&mut stx, sample_fhe_bootstrap_key_vk_box());
    let proof = sample_fhe_bootstrap_key_proof(statement_hash, vk_commitment);

    let err = verify_soracloud_fhe_bootstrap_key_proof(
        &mut stx,
        &policy,
        Some(statement_hash),
        Some(&proof),
        true,
    )
    .expect_error();
    #[cfg(feature = "zk-stark")]
    assert_invalid_parameter_contains(err, "native AIR envelope");
    #[cfg(not(feature = "zk-stark"))]
    assert_invalid_parameter_contains(err, "proof verification failed");
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_bootstrap_key_proof_accepts_verified_active_verifier() -> Result<(), eyre::Report>
{
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let policy = sample_fhe_policy();
    let statement_hash = policy
        .bootstrap_key_zero_refresh_proof_statement_digest
        .expect_value();
    let vk_box = sample_fhe_bootstrap_key_stark_vk_box();
    let (_vk_id, vk_commitment) =
        install_fhe_bootstrap_key_verifier_record(&mut stx, vk_box.clone());
    assert_eq!(vk_commitment, crate::zk::hash_vk(&vk_box));
    let proof = sample_verified_fhe_bootstrap_key_proof(statement_hash, &vk_box);
    enable_stark_sample_proof_quotas(&mut stx, &[proof.proof.proof.bytes.len()]);

    verify_soracloud_fhe_bootstrap_key_proof(
        &mut stx,
        &policy,
        Some(statement_hash),
        Some(&proof),
        true,
    )
    .expect_value();
    Ok(())
}

#[test]
#[allow(clippy::too_many_lines)]
fn soracloud_fhe_bootstrap_key_proof_rejects_verifier_record_metadata_drift()
-> Result<(), eyre::Report> {
    for (tamper, expected_error) in verifier_record_tamper_cases() {
        let state = sample_soracloud_state()?;
        let mut state_block = state.block(sample_block_header());
        let mut stx = state_block.transaction();
        let policy = sample_fhe_policy();
        let statement_hash = policy
            .bootstrap_key_zero_refresh_proof_statement_digest
            .expect_value();
        let vk_box = sample_fhe_bootstrap_key_vk_box();
        let (vk_id, vk_commitment) =
            install_fhe_bootstrap_key_verifier_record(&mut stx, vk_box.clone());

        tamper_verifier_record(
            &mut stx,
            &vk_id,
            &vk_box,
            SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
            u32::from(SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_VERSION_V1),
            tamper,
        );

        let proof = sample_fhe_bootstrap_key_proof(statement_hash, vk_commitment);
        let err = verify_soracloud_fhe_bootstrap_key_proof(
            &mut stx,
            &policy,
            Some(statement_hash),
            Some(&proof),
            true,
        )
        .expect_error();
        match tamper {
            VerifierRecordTamper::MaxProofBytes => {
                assert_invalid_parameter_contains(err, expected_error);
            }
            _ => assert_invariant_contains(err, expected_error),
        }
    }
    Ok(())
}

#[test]
fn soracloud_bfv_operation_vectors_reject_tampered_refresh_material() {
    let root = shared_bfv_fixture();
    let operation_vectors = fixture_operation_vectors(&root);
    let (params, public_parameters, _secret_key, evaluation_keys) =
        bfv_operation_material(operation_vectors);

    let rotate = fixture_array(operation_vectors, "vectors")
        .iter()
        .find(|vector| fixture_str(vector, "operation") == "RotateLeft")
        .expect_value();
    let rotate_inputs = operation_vector_inputs(&public_parameters, rotate);
    let rotate_job = operation_vector_job(rotate);
    let mut tampered_rotation_keys = evaluation_keys.clone();
    tampered_rotation_keys.rotation_keys[0].zero_refresh.c0[0] = params.ciphertext_modulus;
    let err = execute_soracloud_fhe_job(
        &params,
        &tampered_rotation_keys,
        &rotate_job,
        &rotate_inputs,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "FHE rotate failed");

    let bootstrap = fixture_array(operation_vectors, "vectors")
        .iter()
        .find(|vector| fixture_str(vector, "operation") == "Bootstrap")
        .expect_value();
    let bootstrap_inputs = operation_vector_inputs(&public_parameters, bootstrap);
    let bootstrap_job = operation_vector_job(bootstrap);
    let mut tampered_bootstrap_keys = evaluation_keys;
    tampered_bootstrap_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .zero_refresh
        .c1
        .pop();
    let err = execute_soracloud_fhe_job(
        &params,
        &tampered_bootstrap_keys,
        &bootstrap_job,
        &bootstrap_inputs,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "FHE bootstrap failed");
}
