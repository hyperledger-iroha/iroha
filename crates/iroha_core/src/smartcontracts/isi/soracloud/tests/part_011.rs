#[test]
fn run_soracloud_fhe_job_rejects_persisted_fhe_input_without_bound_mode() -> Result<(), eyre::Report>
{
    let state = sample_soracloud_state()?;
    let bundle = sample_fhe_state_bundle();
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle(&mut stx, &bundle)?;

    let (service_name, binding_name) = portal_vault_names();
    let legacy_key = "/state/private/legacy-input";
    let legacy_payload = sample_fhe_payload(b"alice", b"seed-legacy-bound-mode-input");
    let exact_key = "/state/private/exact-input";
    let exact_payload = sample_fhe_payload(b"bob", b"seed-exact-bound-mode-input");
    let input_residual_bound =
        bfv_encrypted_zero_refresh_residual_multiple_bound(&ram_lfe_bfv_parameters_v1())
            .expect_value();

    let mut legacy_entry = sample_fhe_state_entry(
        &service_name,
        &binding_name,
        legacy_key,
        legacy_payload.clone(),
        input_residual_bound,
        Hash::new(b"legacy-bound-mode-input-state"),
    );
    legacy_entry.fhe_bound_mode = None;
    stx.world.soracloud_service_state_entries.insert(
        (
            service_name.as_ref().to_owned(),
            binding_name.as_ref().to_owned(),
            legacy_key.to_string(),
        ),
        legacy_entry,
    );
    let mut exact_entry = sample_fhe_state_entry(
        &service_name,
        &binding_name,
        exact_key,
        exact_payload.clone(),
        input_residual_bound,
        Hash::new(b"exact-bound-mode-input-state"),
    );
    exact_entry.last_update_sequence = 2;
    record_service_state_entry(&mut stx, exact_entry)?;

    let job = sample_fhe_job(vec![
        sample_fhe_input_ref(legacy_key, &legacy_payload),
        sample_fhe_input_ref(exact_key, &exact_payload),
    ]);
    let governance_tx_hash = Hash::new(b"gov-fhe-missing-bound-mode");
    let err = default_soracloud_fhe_job_instruction(
        &service_name,
        &binding_name,
        job,
        governance_tx_hash,
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_error();
    assert_invalid_parameter_contains(err, "missing exact BFV bound-mode metadata");
    Ok(())
}

#[test]
fn run_soracloud_fhe_job_rejects_bounded_noise_persisted_fhe_input() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let bundle = sample_fhe_state_bundle();
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle(&mut stx, &bundle)?;

    let (service_name, binding_name) = portal_vault_names();
    let input_key = "/state/private/bounded-input";
    let input_payload = sample_fhe_payload(b"alice", b"seed-bounded-noise-job-input");
    let exact_input_key = "/state/private/exact-input";
    let exact_input_payload = sample_fhe_payload(b"bob", b"seed-exact-job-input");
    let input_residual_bound =
        bfv_encrypted_zero_refresh_residual_multiple_bound(&ram_lfe_bfv_parameters_v1())
            .expect_value();
    let mut bounded_entry = sample_fhe_state_entry(
        &service_name,
        &binding_name,
        input_key,
        input_payload.clone(),
        input_residual_bound,
        Hash::new(b"bounded-noise-input-state"),
    );
    bounded_entry.fhe_bound_mode = Some(BfvCiphertextBoundModeV1::BoundedNoise);
    record_service_state_entry(&mut stx, bounded_entry)?;
    let mut exact_entry = sample_fhe_state_entry(
        &service_name,
        &binding_name,
        exact_input_key,
        exact_input_payload.clone(),
        input_residual_bound,
        Hash::new(b"exact-input-state"),
    );
    exact_entry.last_update_sequence = 2;
    record_service_state_entry(&mut stx, exact_entry)?;

    let job = sample_fhe_job(vec![
        sample_fhe_input_ref(input_key, &input_payload),
        sample_fhe_input_ref(exact_input_key, &exact_input_payload),
    ]);
    let governance_tx_hash = Hash::new(b"gov-fhe-bounded-input");
    let err = default_soracloud_fhe_job_instruction(
        &service_name,
        &binding_name,
        job,
        governance_tx_hash,
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_error();
    assert_invalid_parameter_contains(err, "not annotated with exact BFV residual metadata");
    Ok(())
}

#[test]
fn run_soracloud_fhe_job_rejects_oversized_persisted_fhe_input_envelope() -> Result<(), eyre::Report>
{
    let state = sample_soracloud_state()?;
    let bundle = sample_fhe_state_bundle();
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle(&mut stx, &bundle)?;

    let (service_name, binding_name) = portal_vault_names();
    let input_key = "/state/private/oversized-input";
    let input_payload = sample_oversized_fhe_payload(b"alice", b"seed-oversized-job-input");
    let input_residual_bound =
        bfv_encrypted_zero_refresh_residual_multiple_bound(&ram_lfe_bfv_parameters_v1())
            .expect_value();
    record_service_state_entry(
        &mut stx,
        sample_fhe_state_entry(
            &service_name,
            &binding_name,
            input_key,
            input_payload.clone(),
            input_residual_bound,
            Hash::new(b"oversized-input-state"),
        ),
    )?;

    let mut job = sample_fhe_job(vec![sample_fhe_input_ref(input_key, &input_payload)]);
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 1;
    let governance_tx_hash = Hash::new(b"gov-fhe-oversized-input");
    let err = default_soracloud_fhe_job_instruction(
        &service_name,
        &binding_name,
        job,
        governance_tx_hash,
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_error();
    assert_invalid_parameter_contains(err, "requires bootstrap-key proof");

    let exact_input_key = "/state/private/exact-input";
    let exact_input_payload = sample_fhe_payload(b"bob", b"seed-exact-oversized-job-input");
    let mut exact_entry = sample_fhe_state_entry(
        &service_name,
        &binding_name,
        exact_input_key,
        exact_input_payload.clone(),
        input_residual_bound,
        Hash::new(b"exact-oversized-input-state"),
    );
    exact_entry.last_update_sequence = 2;
    record_service_state_entry(&mut stx, exact_entry)?;

    let add_job = sample_fhe_job(vec![
        sample_fhe_input_ref(input_key, &input_payload),
        sample_fhe_input_ref(exact_input_key, &exact_input_payload),
    ]);
    let add_governance_tx_hash = Hash::new(b"gov-fhe-oversized-input-add");
    let err = default_soracloud_fhe_job_instruction(
        &service_name,
        &binding_name,
        add_job,
        add_governance_tx_hash,
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_error();
    assert_invalid_parameter_contains(err, "slot count");
    Ok(())
}

#[test]
fn mutate_soracloud_state_rejects_fhe_input_admission_modes_without_registered_verifier()
-> Result<(), eyre::Report> {
    enum AdmissionMode {
        Exact,
        BoundedNoise,
    }

    for mode in [AdmissionMode::Exact, AdmissionMode::BoundedNoise] {
        let state = sample_soracloud_state()?;
        let mut state_block = state.block(sample_block_header());
        let mut stx = state_block.transaction();
        let (service_name, binding_name) = portal_vault_names();

        let (state_key, payload, governance_tx_hash, admission_proof) = match mode {
            AdmissionMode::Exact => {
                deploy_service_bundle(&mut stx, &sample_fhe_state_bundle())?;
                let state_key = "/state/private/input-1";
                let payload = sample_fhe_payload(b"alice", b"seed-proof-missing-vk");
                let governance_tx_hash = Hash::new(b"gov-fhe-input-proof");
                let residual_bound = bfv_encrypted_zero_refresh_residual_multiple_bound(
                    &ram_lfe_bfv_parameters_v1(),
                )
                .expect_value();
                let proof = sample_fhe_input_admission_proof(
                    &service_name,
                    &binding_name,
                    state_key,
                    &payload,
                    governance_tx_hash,
                    residual_bound,
                );
                (state_key, payload, governance_tx_hash, proof)
            }
            AdmissionMode::BoundedNoise => {
                let state_key = "/state/private/input-bounded-proof";
                let (_secret_key, public_key, _evaluation_keys, _transcript, _digest) =
                    sample_registered_bounded_noise_bfv_material();
                let payload = sample_bounded_noise_fhe_payload(
                    &public_key,
                    &[21, 34],
                    "seed-proof-bounded-noise",
                );
                let governance_tx_hash = Hash::new(b"gov-fhe-input-proof-bounded-noise");
                let noise_bound =
                    bfv_fresh_bounded_noise_ciphertext_bound(&ram_lfe_bfv_parameters_v1())
                        .expect_value();
                let proof = sample_fhe_input_admission_proof_with_public_key_and_bound_mode(
                    &service_name,
                    &binding_name,
                    state_key,
                    &payload,
                    governance_tx_hash,
                    noise_bound,
                    &public_key,
                    BfvCiphertextBoundModeV1::BoundedNoise,
                );
                (state_key, payload, governance_tx_hash, proof)
            }
        };

        let error = state_upsert_instruction(
            &service_name,
            &binding_name,
            state_key,
            payload,
            SoraStateEncryptionV1::FheCiphertext,
            governance_tx_hash,
            Some(admission_proof),
        )
        .execute(&ALICE_ID, &mut stx)
        .expect_error();
        assert_invariant_contains(error, "FHE input admission verifying key not found");
        assert!(
            stx.world
                .soracloud_service_state_entries
                .get(&(
                    service_name.as_ref().to_owned(),
                    binding_name.as_ref().to_owned(),
                    state_key.to_string(),
                ))
                .is_none(),
            "failed {state_key} admission must not persist state"
        );
    }
    Ok(())
}

#[test]
fn mutate_soracloud_state_rejects_oversized_fhe_input_admission_envelope()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let bundle = sample_fhe_state_bundle();
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle(&mut stx, &bundle)?;

    let (service_name, binding_name) = portal_vault_names();
    let state_key = "/state/private/input-oversized";
    let payload = sample_oversized_fhe_payload(b"alice", b"seed-proof-oversized-envelope");
    let governance_tx_hash = Hash::new(b"gov-fhe-input-proof-oversized-envelope");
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

    let err = state_upsert_instruction(
        &service_name,
        &binding_name,
        state_key,
        payload,
        SoraStateEncryptionV1::FheCiphertext,
        governance_tx_hash,
        Some(admission_proof),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_error();

    assert_invalid_parameter_contains(err, "slot count");
    assert!(
        stx.world
            .soracloud_service_state_entries
            .get(&(
                service_name.as_ref().to_owned(),
                binding_name.as_ref().to_owned(),
                state_key.to_string(),
            ))
            .is_none(),
        "oversized FHE input admission must not persist state"
    );
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
fn mutate_soracloud_state_accepts_registered_fhe_input_admission_modes() -> Result<(), eyre::Report>
{
    enum AdmissionMode {
        Exact,
        BoundedNoise,
    }

    for mode in [AdmissionMode::Exact, AdmissionMode::BoundedNoise] {
        let state = sample_soracloud_state()?;
        let mut state_block = state.block(sample_block_header());
        let mut stx = state_block.transaction();
        stx.zk.stark.enabled = true;

        let vk_box = sample_fhe_input_admission_vk_box();
        let vk_id = register_fhe_input_admission_verifier(&mut stx, vk_box.clone())?;
        assert_eq!(
            vk_id,
            iroha_data_model::proof::VerifyingKeyId::new(
                FHE_INPUT_ADMISSION_BACKEND,
                FHE_INPUT_ADMISSION_CIRCUIT_ID,
            )
        );
        deploy_service_bundle(&mut stx, &sample_fhe_state_bundle())?;

        let (service_name, binding_name) = portal_vault_names();
        let (state_key, payload, bound, public_key_digest, bound_mode, admission_proof) = match mode
        {
            AdmissionMode::Exact => {
                let state_key = "/state/private/input-verified";
                let payload = sample_fhe_payload(b"alice", b"seed-proof-registered-vk");
                let governance_tx_hash = Hash::new(b"gov-fhe-input-proof-registered");
                let bound = bfv_encrypted_zero_refresh_residual_multiple_bound(
                    &ram_lfe_bfv_parameters_v1(),
                )
                .expect_value();
                let proof = sample_verified_fhe_input_admission_proof(
                    &service_name,
                    &binding_name,
                    state_key,
                    &payload,
                    governance_tx_hash,
                    bound,
                    &vk_box,
                );
                (
                    state_key,
                    payload,
                    bound,
                    sample_bfv_public_key_digest(),
                    BfvCiphertextBoundModeV1::ExactResidualMultiple,
                    (governance_tx_hash, proof),
                )
            }
            AdmissionMode::BoundedNoise => {
                let state_key = "/state/private/input-verified-bounded";
                let (_secret_key, public_key, _evaluation_keys, _transcript, _digest) =
                    sample_registered_bounded_noise_bfv_material();
                let payload = sample_bounded_noise_fhe_payload(
                    &public_key,
                    &[21, 34],
                    "seed-proof-registered-bounded-vk",
                );
                let governance_tx_hash = Hash::new(b"gov-fhe-input-proof-registered-bounded");
                let bound = bfv_fresh_bounded_noise_ciphertext_bound(&ram_lfe_bfv_parameters_v1())
                    .expect_value();
                let proof =
                    sample_verified_fhe_input_admission_proof_with_public_key_and_bound_mode(
                        &service_name,
                        &binding_name,
                        state_key,
                        &payload,
                        governance_tx_hash,
                        bound,
                        &public_key,
                        BfvCiphertextBoundModeV1::BoundedNoise,
                        &vk_box,
                    );
                (
                    state_key,
                    payload,
                    bound,
                    bfv_public_key_digest(&ram_lfe_bfv_parameters_v1(), &public_key).expect_value(),
                    BfvCiphertextBoundModeV1::BoundedNoise,
                    (governance_tx_hash, proof),
                )
            }
        };
        let (governance_tx_hash, admission_proof) = admission_proof;

        state_upsert_instruction(
            &service_name,
            &binding_name,
            state_key,
            payload.clone(),
            SoraStateEncryptionV1::FheCiphertext,
            governance_tx_hash,
            Some(admission_proof),
        )
        .execute(&ALICE_ID, &mut stx)?;

        stx.apply();
        state_block.commit()?;

        let view = state.view();
        let world = view.world();
        let entry = world
            .soracloud_service_state_entries()
            .get(&(
                service_name.as_ref().to_owned(),
                binding_name.as_ref().to_owned(),
                state_key.to_string(),
            ))
            .expect_value();
        assert_eq!(entry.encryption, SoraStateEncryptionV1::FheCiphertext);
        assert_eq!(entry.payload_commitment, Hash::new(&payload));
        assert_eq!(entry.fhe_public_key_digest, Some(public_key_digest));
        assert_eq!(entry.fhe_residual_multiple_bound, Some(bound));
        assert_eq!(entry.fhe_bound_mode, Some(bound_mode));
        assert_eq!(
            world.verifying_keys().get(&vk_id).expect_value().namespace,
            "soracloud"
        );
    }
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
fn mutate_soracloud_state_rejects_restored_fhe_input_verifier_metadata_drift()
-> Result<(), eyre::Report> {
    type VerifierTamper = VerifierRecordTamper;

    for (tamper, expected_error, state_key, seed) in [
        (
            VerifierTamper::CircuitId,
            "canonical v1 circuit",
            "/state/private/input-wrong-circuit",
            b"seed-proof-wrong-circuit".as_slice(),
        ),
        (
            VerifierTamper::Version,
            "canonical v1 circuit version",
            "/state/private/input-wrong-version",
            b"seed-proof-wrong-version".as_slice(),
        ),
        (
            VerifierTamper::Curve,
            "goldilocks STARK field",
            "/state/private/input-wrong-field",
            b"seed-proof-wrong-field".as_slice(),
        ),
        (
            VerifierTamper::VkLen,
            "vk_len mismatch",
            "/state/private/input-wrong-vk-len",
            b"seed-proof-wrong-vk-len".as_slice(),
        ),
    ] {
        let state = sample_soracloud_state()?;
        let bundle = sample_fhe_state_bundle();
        let mut state_block = state.block(sample_block_header());
        let mut stx = state_block.transaction();
        stx.zk.stark.enabled = true;

        let vk_box = sample_fhe_input_admission_vk_box();
        let vk_id = register_fhe_input_admission_verifier(&mut stx, vk_box.clone())?;
        tamper_verifier_record(
            &mut stx,
            &vk_id,
            &vk_box,
            SORACLOUD_FHE_INPUT_ADMISSION_CIRCUIT_ID_V1,
            u32::from(SORACLOUD_FHE_INPUT_ADMISSION_PROOF_VERSION_V1),
            tamper,
        );

        deploy_service_bundle(&mut stx, &bundle)?;

        let (service_name, binding_name) = portal_vault_names();
        let payload = sample_fhe_payload(b"alice", seed);
        let governance_tx_hash = Hash::new(state_key.as_bytes());
        let residual_bound =
            bfv_encrypted_zero_refresh_residual_multiple_bound(&ram_lfe_bfv_parameters_v1())
                .expect_value();
        let admission_proof = sample_verified_fhe_input_admission_proof(
            &service_name,
            &binding_name,
            state_key,
            &payload,
            governance_tx_hash,
            residual_bound,
            &vk_box,
        );

        let err = state_upsert_instruction(
            &service_name,
            &binding_name,
            state_key,
            payload,
            SoraStateEncryptionV1::FheCiphertext,
            governance_tx_hash,
            Some(admission_proof),
        )
        .execute(&ALICE_ID, &mut stx)
        .expect_error();

        assert_invariant_contains(err, expected_error);
        assert!(
            stx.world
                .soracloud_service_state_entries
                .get(&(
                    service_name.as_ref().to_owned(),
                    binding_name.as_ref().to_owned(),
                    state_key.to_string(),
                ))
                .is_none(),
            "metadata-drifted verifier must not persist FHE input state"
        );
    }
    Ok(())
}

#[test]
fn record_soracloud_decryption_request_persists_policy_snapshot() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let bundle = sample_bundle_with_state_binding(
        "portal",
        "1.0.0",
        0,
        "vault",
        "/state/private",
        SoraStateEncryptionV1::ClientCiphertext,
        SoraStateMutabilityV1::ReadWrite,
        4_096,
        16_384,
    );
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle(&mut stx, &bundle)?;

    let service_name: iroha_data_model::name::Name = "portal".parse().expect_value();
    let policy = sample_decryption_policy();
    let request = sample_decryption_request();
    iroha_data_model::isi::InstructionBox::from(isi::RecordSoracloudDecryptionRequest {
        service_name: service_name.clone(),
        policy: policy.clone(),
        request: request.clone(),
        provenance: decryption_request_provenance(&service_name, policy.clone(), request.clone()),
    })
    .execute(&ALICE_ID, &mut stx)?;

    stx.apply();
    state_block.commit()?;

    let view = state.view();
    let world = view.world();
    let record = world
        .soracloud_decryption_request_records()
        .get(&(service_name.as_ref().to_owned(), request.request_id.clone()))
        .expect_value();
    assert_eq!(record.service_version, "1.0.0");
    assert_eq!(record.policy.policy_name, policy.policy_name);
    assert_eq!(
        record.policy_snapshot_hash(),
        Hash::new(Encode::encode(&policy))
    );
    let audit = world
        .soracloud_service_audit_events()
        .get(&2)
        .expect_value();
    assert_eq!(
        audit.action,
        SoraServiceLifecycleActionV1::DecryptionRequest
    );
    assert_eq!(audit.policy_name.as_ref(), Some(&policy.policy_name));
    assert_eq!(
        audit.policy_snapshot_hash,
        Some(record.policy_snapshot_hash())
    );
    Ok(())
}

fn deploy_sample_training_service(
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<iroha_data_model::name::Name, InstructionExecutionError> {
    let service_name: iroha_data_model::name::Name = "portal".parse().expect_value();
    deploy_service_bundle(
        state_transaction,
        &sample_training_bundle(service_name.as_ref(), "1.0.0"),
    )?;
    Ok(service_name)
}

fn execute_sample_training_start(
    state_transaction: &mut StateTransaction<'_, '_>,
    service_name: &iroha_data_model::name::Name,
) -> Result<(), InstructionExecutionError> {
    iroha_data_model::isi::InstructionBox::from(isi::StartSoracloudTrainingJob {
        service_name: service_name.clone(),
        model_name: "vision_model".to_string(),
        job_id: "job-1".to_string(),
        worker_group_size: 4,
        target_steps: 100,
        checkpoint_interval_steps: 20,
        max_retries: 3,
        step_compute_units: 50,
        compute_budget_units: 40_000,
        storage_budget_bytes: 8_192,
        provenance: training_start_provenance(
            service_name,
            "vision_model",
            "job-1",
            4,
            100,
            20,
            3,
            50,
            40_000,
            8_192,
        ),
    })
    .execute(&ALICE_ID, state_transaction)
}

fn execute_sample_training_checkpoint(
    state_transaction: &mut StateTransaction<'_, '_>,
    service_name: &iroha_data_model::name::Name,
) -> Result<Hash, InstructionExecutionError> {
    let metrics_hash = Hash::new(b"metrics");
    iroha_data_model::isi::InstructionBox::from(isi::CheckpointSoracloudTrainingJob {
        service_name: service_name.clone(),
        job_id: "job-1".to_string(),
        completed_step: 100,
        checkpoint_size_bytes: 1_024,
        metrics_hash,
        provenance: training_checkpoint_provenance(service_name, "job-1", 100, 1_024, metrics_hash),
    })
    .execute(&ALICE_ID, state_transaction)?;
    Ok(metrics_hash)
}

fn execute_sample_model_artifact_registration(
    state_transaction: &mut StateTransaction<'_, '_>,
    service_name: &iroha_data_model::name::Name,
) -> Result<(Hash, Hash, Hash, Hash), InstructionExecutionError> {
    let weight_artifact_hash = Hash::new(b"weights");
    let training_config_hash = Hash::new(b"train-config");
    let reproducibility_hash = Hash::new(b"repro");
    let provenance_attestation_hash = Hash::new(b"prov");
    iroha_data_model::isi::InstructionBox::from(isi::RegisterSoracloudModelArtifact {
        service_name: service_name.clone(),
        model_name: "vision_model".to_string(),
        training_job_id: "job-1".to_string(),
        weight_artifact_hash,
        dataset_ref: "dataset://train".to_string(),
        training_config_hash,
        reproducibility_hash,
        provenance_attestation_hash,
        provenance: model_artifact_provenance(
            service_name,
            "vision_model",
            "job-1",
            weight_artifact_hash,
            "dataset://train",
            training_config_hash,
            reproducibility_hash,
            provenance_attestation_hash,
        ),
    })
    .execute(&ALICE_ID, state_transaction)?;
    Ok((
        weight_artifact_hash,
        training_config_hash,
        reproducibility_hash,
        provenance_attestation_hash,
    ))
}

#[test]
fn start_soracloud_training_job_records_authoritative_job_state() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let service_name = deploy_sample_training_service(&mut stx)?;
    execute_sample_training_start(&mut stx, &service_name)?;

    stx.apply();
    state_block.commit()?;

    let view = state.view();
    let world = view.world();
    let record = world
        .soracloud_training_jobs()
        .get(&(service_name.as_ref().to_owned(), "job-1".to_string()))
        .expect_value();
    assert_eq!(record.model_name, "vision_model");
    assert_eq!(record.service_version, "1.0.0");
    assert_eq!(record.status, SoraTrainingJobStatusV1::Running);
    assert_eq!(record.created_sequence, 2);
    assert_eq!(
        world
            .soracloud_training_job_audit_events()
            .get(&2)
            .expect_value()
            .action,
        SoraTrainingJobActionV1::Start
    );
    Ok(())
}

#[test]
fn checkpoint_soracloud_training_job_updates_authoritative_state() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let service_name = deploy_sample_training_service(&mut stx)?;
    execute_sample_training_start(&mut stx, &service_name)?;
    let metrics_hash = execute_sample_training_checkpoint(&mut stx, &service_name)?;

    stx.apply();
    state_block.commit()?;

    let view = state.view();
    let world = view.world();
    let record = world
        .soracloud_training_jobs()
        .get(&(service_name.as_ref().to_owned(), "job-1".to_string()))
        .expect_value();
    assert_eq!(record.status, SoraTrainingJobStatusV1::Completed);
    assert_eq!(record.completed_steps, 100);
    assert_eq!(record.checkpoint_count, 1);
    assert_eq!(record.compute_consumed_units, 20_000);
    assert_eq!(record.storage_consumed_bytes, 1_024);
    assert_eq!(record.latest_metrics_hash, Some(metrics_hash));
    Ok(())
}

#[test]
fn retry_soracloud_training_job_records_retry_pending_state() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let service_name = deploy_sample_training_service(&mut stx)?;
    execute_sample_training_start(&mut stx, &service_name)?;
    iroha_data_model::isi::InstructionBox::from(isi::RetrySoracloudTrainingJob {
        service_name: service_name.clone(),
        job_id: "job-1".to_string(),
        reason: "worker unavailable".to_string(),
        provenance: training_retry_provenance(&service_name, "job-1", "worker unavailable"),
    })
    .execute(&ALICE_ID, &mut stx)?;

    stx.apply();
    state_block.commit()?;

    let view = state.view();
    let world = view.world();
    let record = world
        .soracloud_training_jobs()
        .get(&(service_name.as_ref().to_owned(), "job-1".to_string()))
        .expect_value();
    assert_eq!(record.status, SoraTrainingJobStatusV1::RetryPending);
    assert_eq!(record.retry_count, 1);
    assert_eq!(
        record.last_failure_reason.as_deref(),
        Some("worker unavailable")
    );
    assert_eq!(
        world
            .soracloud_training_job_audit_events()
            .get(&3)
            .expect_value()
            .action,
        SoraTrainingJobActionV1::Retry
    );
    Ok(())
}

#[test]
fn register_soracloud_model_artifact_records_authoritative_state() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let service_name = deploy_sample_training_service(&mut stx)?;
    execute_sample_training_start(&mut stx, &service_name)?;
    execute_sample_training_checkpoint(&mut stx, &service_name)?;
    execute_sample_model_artifact_registration(&mut stx, &service_name)?;

    stx.apply();
    state_block.commit()?;

    let view = state.view();
    let world = view.world();
    let artifact = world
        .soracloud_model_artifacts()
        .get(&(service_name.as_ref().to_owned(), "job-1".to_string()))
        .expect_value();
    assert_eq!(artifact.model_name, "vision_model");
    assert_eq!(artifact.dataset_ref, "dataset://train");
    assert!(artifact.consumed_by_version.is_none());
    assert_eq!(
        world
            .soracloud_model_artifact_audit_events()
            .get(&4)
            .expect_value()
            .action,
        SoraModelArtifactActionV1::Register
    );
    Ok(())
}

#[test]
fn model_weight_lifecycle_updates_authoritative_registry_state() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let service_name = deploy_sample_training_service(&mut stx)?;
    execute_sample_training_start(&mut stx, &service_name)?;
    execute_sample_training_checkpoint(&mut stx, &service_name)?;
    let (
        weight_artifact_hash,
        training_config_hash,
        reproducibility_hash,
        provenance_attestation_hash,
    ) = execute_sample_model_artifact_registration(&mut stx, &service_name)?;
    iroha_data_model::isi::InstructionBox::from(isi::RegisterSoracloudModelWeight {
        service_name: service_name.clone(),
        model_name: "vision_model".to_string(),
        weight_version: "v2".to_string(),
        training_job_id: "job-1".to_string(),
        parent_version: None,
        weight_artifact_hash,
        dataset_ref: "dataset://train".to_string(),
        training_config_hash,
        reproducibility_hash,
        provenance_attestation_hash,
        provenance: model_weight_register_provenance(
            &service_name,
            "vision_model",
            "v2",
            "job-1",
            None,
            weight_artifact_hash,
            "dataset://train",
            training_config_hash,
            reproducibility_hash,
            provenance_attestation_hash,
        ),
    })
    .execute(&ALICE_ID, &mut stx)?;

    let gate_report_hash = Hash::new(b"gate");
    iroha_data_model::isi::InstructionBox::from(isi::PromoteSoracloudModelWeight {
        service_name: service_name.clone(),
        model_name: "vision_model".to_string(),
        weight_version: "v2".to_string(),
        gate_approved: true,
        gate_report_hash,
        provenance: model_weight_promote_provenance(
            &service_name,
            "vision_model",
            "v2",
            true,
            gate_report_hash,
        ),
    })
    .execute(&ALICE_ID, &mut stx)?;
    iroha_data_model::isi::InstructionBox::from(isi::RollbackSoracloudModelWeight {
        service_name: service_name.clone(),
        model_name: "vision_model".to_string(),
        target_version: "v2".to_string(),
        reason: "reaffirm baseline".to_string(),
        provenance: model_weight_rollback_provenance(
            &service_name,
            "vision_model",
            "v2",
            "reaffirm baseline",
        ),
    })
    .execute(&ALICE_ID, &mut stx)
    .expect_error();

    stx.apply();
    state_block.commit()?;

    let view = state.view();
    let world = view.world();
    let registry = world
        .soracloud_model_registries()
        .get(&(service_name.as_ref().to_owned(), "vision_model".to_string()))
        .expect_value();
    let version = world
        .soracloud_model_weight_versions()
        .get(&(
            service_name.as_ref().to_owned(),
            "vision_model".to_string(),
            "v2".to_string(),
        ))
        .expect_value();
    let artifact = world
        .soracloud_model_artifacts()
        .get(&(service_name.as_ref().to_owned(), "job-1".to_string()))
        .expect_value();
    assert_eq!(registry.current_version.as_deref(), Some("v2"));
    assert_eq!(version.training_job_id, "job-1");
    assert_eq!(version.promoted_sequence, Some(6));
    assert_eq!(version.gate_report_hash, Some(gate_report_hash));
    assert_eq!(artifact.consumed_by_version.as_deref(), Some("v2"));
    assert_eq!(
        world
            .soracloud_model_weight_audit_events()
            .get(&5)
            .expect_value()
            .action,
        SoraModelWeightActionV1::Register
    );
    assert_eq!(
        world
            .soracloud_model_weight_audit_events()
            .get(&6)
            .expect_value()
            .action,
        SoraModelWeightActionV1::Promote
    );
    Ok(())
}

#[test]
fn rollback_soracloud_model_weight_updates_authoritative_registry_state() -> Result<(), eyre::Report>
{
    let state = sample_soracloud_state()?;
    let bundle = sample_training_bundle("portal", "1.0.0");
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle(&mut stx, &bundle)?;

    let service_name: iroha_data_model::name::Name = "portal".parse().expect_value();
    record_model_registry(
        &mut stx,
        SoraModelRegistryV1 {
            schema_version: SORA_MODEL_REGISTRY_VERSION_V1,
            service_name: service_name.clone(),
            service_version: "1.0.0".to_string(),
            model_name: "vision_model".to_string(),
            current_version: Some("v2".to_string()),
            updated_sequence: 4,
        },
    )?;
    let mut version = SoraModelWeightVersionRecordV1 {
        schema_version: SORA_MODEL_WEIGHT_VERSION_RECORD_VERSION_V1,
        service_name: service_name.clone(),
        service_version: "1.0.0".to_string(),
        model_name: "vision_model".to_string(),
        weight_version: "v1".to_string(),
        parent_version: None,
        training_job_id: "job-1".to_string(),
        source_provenance: Some(SoraModelProvenanceRefV1 {
            kind: SoraModelProvenanceKindV1::TrainingJob,
            id: "job-1".to_string(),
        }),
        weight_artifact_hash: Hash::new(b"weights-v1"),
        dataset_ref: "dataset://train".to_string(),
        training_config_hash: Hash::new(b"train-config-v1"),
        reproducibility_hash: Hash::new(b"repro-v1"),
        provenance_attestation_hash: Hash::new(b"prov-v1"),
        registered_sequence: 2,
        promoted_sequence: Some(2),
        gate_report_hash: Some(Hash::new(b"gate-v1")),
        promoted_by: Some(ALICE_KEYPAIR.public_key().clone()),
    };
    record_model_weight_version(&mut stx, version.clone())?;
    version.weight_version = "v2".to_string();
    version.parent_version = Some("v1".to_string());
    version.training_job_id = "job-2".to_string();
    version.source_provenance.as_mut().expect_value().id = "job-2".to_string();
    version.weight_artifact_hash = Hash::new(b"weights-v2");
    version.training_config_hash = Hash::new(b"train-config-v2");
    version.reproducibility_hash = Hash::new(b"repro-v2");
    version.provenance_attestation_hash = Hash::new(b"prov-v2");
    version.registered_sequence = 3;
    version.promoted_sequence = Some(4);
    version.gate_report_hash = Some(Hash::new(b"gate-v2"));
    record_model_weight_version(&mut stx, version)?;
    record_model_weight_audit_event(
        &mut stx,
        SoraModelWeightAuditEventV1 {
            schema_version: SORA_MODEL_WEIGHT_AUDIT_EVENT_VERSION_V1,
            sequence: 4,
            action: SoraModelWeightActionV1::Promote,
            service_name: service_name.clone(),
            service_version: "1.0.0".to_string(),
            model_name: "vision_model".to_string(),
            target_version: "v2".to_string(),
            current_version: Some("v2".to_string()),
            parent_version: Some("v1".to_string()),
            gate_approved: Some(true),
            rollback_reason: None,
            signer: ALICE_KEYPAIR.public_key().clone(),
        },
    )?;

    iroha_data_model::isi::InstructionBox::from(isi::RollbackSoracloudModelWeight {
        service_name: service_name.clone(),
        model_name: "vision_model".to_string(),
        target_version: "v1".to_string(),
        reason: "revert".to_string(),
        provenance: model_weight_rollback_provenance(&service_name, "vision_model", "v1", "revert"),
    })
    .execute(&ALICE_ID, &mut stx)?;

    stx.apply();
    state_block.commit()?;

    let view = state.view();
    let world = view.world();
    let registry = world
        .soracloud_model_registries()
        .get(&(service_name.as_ref().to_owned(), "vision_model".to_string()))
        .expect_value();
    assert_eq!(registry.current_version.as_deref(), Some("v1"));
    assert_eq!(registry.updated_sequence, 5);
    assert_eq!(
        world
            .soracloud_model_weight_audit_events()
            .get(&5)
            .expect_value()
            .action,
        SoraModelWeightActionV1::Rollback
    );
    Ok(())
}

#[test]
fn soracloud_uploaded_model_register_uses_approved_sorafs_pin_without_storing_chunks()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    register_uploaded_model_bundle(&mut stx, 0xA5)?;

    let bundle_key = (
        "portal".to_string(),
        "vision_model".to_string(),
        "v1".to_string(),
    );
    assert!(
        stx.world
            .soracloud_uploaded_model_bundles
            .get(&bundle_key)
            .is_some()
    );
    Ok(())
}

#[test]
fn soracloud_uploaded_model_register_rejects_missing_pending_or_retired_sorafs_pin()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let service_bundle = sample_training_bundle("portal", "1.0.0");
    deploy_service_bundle(&mut stx, &service_bundle)?;

    let missing_digest = ManifestDigest::new([0xB5; 32]);
    let missing_bundle = sample_uploaded_model_bundle("portal", missing_digest);
    let missing_result =
        uploaded_model_bundle_registration(&missing_bundle).execute(&ALICE_ID, &mut stx);
    assert!(missing_result.is_err());

    let pending_digest = ManifestDigest::new([0xC4; 32]);
    insert_uploaded_model_pin(&mut stx, pending_digest, PinStatus::Pending);
    let pending_bundle = sample_uploaded_model_bundle("portal", pending_digest);
    let pending_result =
        uploaded_model_bundle_registration(&pending_bundle).execute(&ALICE_ID, &mut stx);
    assert!(pending_result.is_err());

    let retired_digest = ManifestDigest::new([0xC5; 32]);
    insert_uploaded_model_pin(&mut stx, retired_digest, PinStatus::Retired(9));
    let retired_bundle = sample_uploaded_model_bundle("portal", retired_digest);
    let retired_result =
        uploaded_model_bundle_registration(&retired_bundle).execute(&ALICE_ID, &mut stx);
    assert!(retired_result.is_err());
    Ok(())
}

#[test]
fn private_uploaded_model_execution_receipt_persists_only_for_deterministic_runtime()
-> Result<(), eyre::Report> {
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new(World::default(), kura, query_handle);
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let model_digest = ManifestDigest::new([0xD1; 32]);
    let mut bundle = sample_uploaded_model_bundle("portal", model_digest);
    bundle.runtime_format =
        iroha_data_model::soracloud::SoraUploadedModelRuntimeFormatV1::DeterministicQuantizedCpuV1;
    stx.world.soracloud_uploaded_model_bundles.insert(
        (
            bundle.service_name.as_ref().to_owned(),
            bundle.model_id.clone(),
            bundle.weight_version.clone(),
        ),
        bundle.clone(),
    );

    let artifact = |role: &str, byte: u8| SoraPrivateModelArtifactRefV1 {
        schema_version: iroha_data_model::soracloud::SORA_PRIVATE_MODEL_ARTIFACT_REF_VERSION_V1,
        sorafs_manifest_digest: ManifestDigest::new([byte; 32]),
        artifact_hash: Hash::new([byte; 32]),
        ciphertext_bytes: 64,
        artifact_role: role.to_string(),
    };
    let receipt = SoraPrivateUploadedModelExecutionReceiptV1 {
        schema_version:
            iroha_data_model::soracloud::SORA_PRIVATE_UPLOADED_MODEL_EXECUTION_RECEIPT_VERSION_V1,
        receipt_id: Hash::new(b"private-receipt-ok"),
        service_name: bundle.service_name.clone(),
        model_id: bundle.model_id.clone(),
        weight_version: bundle.weight_version.clone(),
        runtime_version: crate::soracloud_runtime::SORACLOUD_PRIVATE_MODEL_RUNTIME_VERSION_V1
            .to_string(),
        model_manifest_digest: bundle.sorafs_manifest_digest,
        model_bundle_root: bundle.bundle_root,
        policy_id: bundle.decryption_policy_ref.clone(),
        input_artifact: artifact("input", 0xD2),
        output_artifact: artifact("output", 0xD3),
        input_commitment: Hash::new(b"input-commitment"),
        output_commitment: Hash::new(b"output-commitment"),
        request_commitment: Hash::new(b"request-commitment"),
        result_commitment: Hash::new(b"result-commitment"),
        emitted_sequence: 1,
    };

    write_soracloud_private_uploaded_model_execution_receipt(&mut stx, receipt.clone())?;
    assert!(
        stx.world
            .soracloud_private_uploaded_model_execution_receipts
            .get(&receipt.receipt_id)
            .is_some()
    );

    let mut nondeterministic_bundle = bundle.clone();
    nondeterministic_bundle.model_id = "vision_model_hf".to_string();
    nondeterministic_bundle.runtime_format =
        iroha_data_model::soracloud::SoraUploadedModelRuntimeFormatV1::HuggingFaceSafetensors;
    stx.world.soracloud_uploaded_model_bundles.insert(
        (
            nondeterministic_bundle.service_name.as_ref().to_owned(),
            nondeterministic_bundle.model_id.clone(),
            nondeterministic_bundle.weight_version.clone(),
        ),
        nondeterministic_bundle.clone(),
    );
    let mut rejected = receipt;
    rejected.receipt_id = Hash::new(b"private-receipt-rejected");
    rejected.model_id = nondeterministic_bundle.model_id;
    let err =
        write_soracloud_private_uploaded_model_execution_receipt(&mut stx, rejected).expect_error();
    assert!(matches!(
        err,
        InstructionExecutionError::InvariantViolation(_)
    ));
    Ok(())
}

#[test]
fn soracloud_uploaded_model_register_rejects_adversarial_sorafs_pin_metadata()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_uploaded_model_service(&mut stx)?;

    let digest_mismatch = ManifestDigest::new([0xCA; 32]);
    let digest_mismatch_bundle = sample_uploaded_model_bundle("portal", digest_mismatch);
    insert_uploaded_model_pin_record(
        &mut stx,
        digest_mismatch,
        ManifestDigest::new([0xCB; 32]),
        digest_mismatch_bundle.ciphertext_bytes,
        PinStatus::Approved(1),
    );
    let digest_mismatch_result =
        uploaded_model_bundle_registration(&digest_mismatch_bundle).execute(&ALICE_ID, &mut stx);
    assert!(digest_mismatch_result.is_err());

    let length_mismatch = ManifestDigest::new([0xCC; 32]);
    let length_mismatch_bundle = sample_uploaded_model_bundle("portal", length_mismatch);
    insert_uploaded_model_pin_with_content_length(
        &mut stx,
        length_mismatch,
        length_mismatch_bundle.ciphertext_bytes.saturating_sub(1),
        PinStatus::Approved(1),
    );
    let length_mismatch_result =
        uploaded_model_bundle_registration(&length_mismatch_bundle).execute(&ALICE_ID, &mut stx);
    assert!(length_mismatch_result.is_err());

    assert_uploaded_model_bundle_absent(&stx, "vision_model");
    Ok(())
}

#[test]
fn soracloud_uploaded_model_register_rejects_malformed_identifiers() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_uploaded_model_service(&mut stx)?;
    assert_uploaded_model_mutations_rejected(
        &mut stx,
        0xE0,
        &[
            |bundle| bundle.model_id = "vision model".to_owned(),
            |bundle| bundle.weight_version = "v1\nreplay".to_owned(),
        ],
    );
    Ok(())
}

#[test]
fn soracloud_uploaded_model_register_rejects_zero_storage_metadata() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_uploaded_model_service(&mut stx)?;

    let adversarial_mutations: [fn(&mut SoraUploadedModelBundleV1); 3] = [
        |bundle: &mut SoraUploadedModelBundleV1| {
            bundle.chunk_count = 0;
        },
        |bundle: &mut SoraUploadedModelBundleV1| {
            bundle.plaintext_bytes = 0;
        },
        |bundle: &mut SoraUploadedModelBundleV1| {
            bundle.ciphertext_bytes = 0;
        },
    ];
    assert_uploaded_model_mutations_rejected(&mut stx, 0xE3, &adversarial_mutations);
    Ok(())
}

#[test]
fn soracloud_uploaded_model_register_rejects_malformed_bundle_manifest_fields()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_uploaded_model_service(&mut stx)?;

    let adversarial_mutations: [fn(&mut SoraUploadedModelBundleV1); 8] = [
        |bundle| {
            bundle.schema_version = SORA_UPLOADED_MODEL_BUNDLE_VERSION_V1 + 1;
        },
        |bundle| {
            bundle.family.clear();
        },
        |bundle| {
            bundle.modalities.clear();
        },
        |bundle| {
            bundle.modalities = vec![" ".to_string()];
        },
        |bundle| {
            bundle.modalities = vec!["text\nimage".to_string()];
        },
        |bundle| {
            bundle.modalities = vec!["text".to_string(), "text".to_string()];
        },
        |bundle| {
            bundle.decryption_policy_ref.clear();
        },
        |bundle| {
            bundle.wrapped_bundle_key.recipient_key_id = "other-recipient".to_string();
        },
    ];
    assert_uploaded_model_mutations_rejected(&mut stx, 0xE6, &adversarial_mutations);
    Ok(())
}

#[test]
fn soracloud_uploaded_model_register_rejects_malformed_key_material() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_uploaded_model_service(&mut stx)?;

    let adversarial_mutations: [fn(&mut SoraUploadedModelBundleV1); 12] = [
        |bundle| {
            bundle.upload_recipient.schema_version =
                iroha_data_model::soracloud::SORA_UPLOADED_MODEL_ENCRYPTION_RECIPIENT_VERSION_V1
                    + 1;
        },
        |bundle| {
            bundle.upload_recipient.key_id.clear();
        },
        |bundle| {
            bundle.upload_recipient.public_key_bytes.clear();
        },
        |bundle| {
            bundle.upload_recipient.public_key_bytes = vec![0u8; 32];
            bundle.upload_recipient.public_key_fingerprint =
                Hash::new(bundle.upload_recipient.public_key_bytes.as_slice());
        },
        |bundle| {
            bundle.upload_recipient.public_key_fingerprint = Hash::new(b"wrong-recipient-key");
        },
        |bundle| {
            bundle.wrapped_bundle_key.schema_version =
                iroha_data_model::soracloud::SORA_UPLOADED_MODEL_WRAPPED_KEY_VERSION_V1 + 1;
        },
        |bundle| {
            bundle.wrapped_bundle_key.ephemeral_public_key.clear();
        },
        |bundle| {
            bundle.wrapped_bundle_key.ephemeral_public_key = vec![0u8; 32];
        },
        |bundle| {
            bundle.wrapped_bundle_key.nonce.clear();
        },
        |bundle| {
            bundle.wrapped_bundle_key.wrapped_key_ciphertext.clear();
        },
        |bundle| {
            bundle.wrapped_bundle_key.ciphertext_hash = Hash::new(b"wrong-wrapped-key");
        },
        |bundle| {
            bundle.wrapped_bundle_key.recipient_key_version = NonZeroU32::new(2).expect_value();
        },
    ];
    assert_uploaded_model_mutations_rejected(&mut stx, 0xEC, &adversarial_mutations);
    Ok(())
}

#[test]
fn soracloud_uploaded_model_register_rejects_oversized_key_material() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_uploaded_model_service(&mut stx)?;

    let adversarial_mutations: [fn(&mut SoraUploadedModelBundleV1); 3] = [
        |bundle| {
            bundle.upload_recipient.public_key_bytes = vec![7u8; 257];
            bundle.upload_recipient.public_key_fingerprint =
                Hash::new(bundle.upload_recipient.public_key_bytes.as_slice());
        },
        |bundle| {
            bundle.wrapped_bundle_key.ephemeral_public_key = vec![8u8; 257];
        },
        |bundle| {
            bundle.wrapped_bundle_key.wrapped_key_ciphertext = vec![9u8; 4_097];
            bundle.wrapped_bundle_key.ciphertext_hash =
                Hash::new(bundle.wrapped_bundle_key.wrapped_key_ciphertext.as_slice());
        },
    ];
    assert_uploaded_model_mutations_rejected(&mut stx, 0xF5, &adversarial_mutations);
    Ok(())
}

#[test]
fn soracloud_uploaded_model_register_rejects_disallowed_service_plane() -> Result<(), eyre::Report>
{
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let mut service_bundle = sample_bundle("portal", "1.0.0", 0);
    service_bundle.container.capabilities.allow_model_training = false;
    service_bundle.container.capabilities.allow_model_inference = false;
    service_bundle.service.container.manifest_hash = service_bundle.container_manifest_hash();
    deploy_service_bundle(&mut stx, &service_bundle)?;

    let digest = ManifestDigest::new([0xCD; 32]);
    insert_uploaded_model_pin(&mut stx, digest, PinStatus::Approved(1));
    let bundle = sample_uploaded_model_bundle("portal", digest);
    let result = uploaded_model_bundle_registration(&bundle).execute(&ALICE_ID, &mut stx);
    assert!(result.is_err());
    assert_uploaded_model_bundle_absent(&stx, "vision_model");
    Ok(())
}

#[test]
fn soracloud_uploaded_model_register_rejects_nexus_limit_overrides() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let plaintext_bundle = prepare_uploaded_model_bundle(&mut stx, 0xCE)?;
    stx.nexus.uploaded_models.max_plaintext_bytes_per_model = 1;
    let plaintext_result =
        uploaded_model_bundle_registration(&plaintext_bundle).execute(&ALICE_ID, &mut stx);
    assert!(plaintext_result.is_err());

    let chunk_digest = ManifestDigest::new([0xCF; 32]);
    insert_uploaded_model_pin(&mut stx, chunk_digest, PinStatus::Approved(1));
    stx.nexus.uploaded_models.max_plaintext_bytes_per_model = u64::MAX;
    stx.nexus.uploaded_models.max_chunk_count_per_model = 0;
    let chunk_bundle = sample_uploaded_model_bundle("portal", chunk_digest);
    let chunk_result =
        uploaded_model_bundle_registration(&chunk_bundle).execute(&ALICE_ID, &mut stx);
    assert!(chunk_result.is_err());

    assert_uploaded_model_bundle_absent(&stx, "vision_model");
    Ok(())
}

#[test]
fn soracloud_uploaded_model_register_rejects_tampered_signed_bundle() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let mut bundle = prepare_uploaded_model_bundle(&mut stx, 0xC6)?;
    let provenance = uploaded_model_bundle_provenance(&bundle);
    bundle.model_id = "vision_model_replayed".to_string();

    let result = isi::RegisterSoracloudUploadedModelBundle { bundle, provenance }
        .execute(&ALICE_ID, &mut stx);
    assert!(result.is_err());
    assert_uploaded_model_bundle_absent(&stx, "vision_model_replayed");
    Ok(())
}

#[test]
fn soracloud_uploaded_model_register_rejects_tampered_signed_storage_reference()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let mut bundle = prepare_uploaded_model_bundle(&mut stx, 0xF8)?;
    let replay_digest = ManifestDigest::new([0xF9; 32]);
    insert_uploaded_model_pin(&mut stx, replay_digest, PinStatus::Approved(1));
    let provenance = uploaded_model_bundle_provenance(&bundle);
    bundle.sorafs_manifest_digest = replay_digest;

    let result = isi::RegisterSoracloudUploadedModelBundle { bundle, provenance }
        .execute(&ALICE_ID, &mut stx);
    assert!(result.is_err());
    assert_uploaded_model_bundle_absent(&stx, "vision_model");
    Ok(())
}

#[test]
fn soracloud_uploaded_model_register_rejects_provenance_signer_mismatch() -> Result<(), eyre::Report>
{
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let bundle = prepare_uploaded_model_bundle(&mut stx, 0xD0)?;
    let result = isi::RegisterSoracloudUploadedModelBundle {
        bundle: bundle.clone(),
        provenance: uploaded_model_bundle_provenance_for(&bundle, &BOB_KEYPAIR),
    }
    .execute(&ALICE_ID, &mut stx);
    assert!(result.is_err());
    assert_uploaded_model_bundle_absent(&stx, "vision_model");
    Ok(())
}

#[test]
fn soracloud_uploaded_model_register_rejects_duplicate_model_version() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let bundle = prepare_uploaded_model_bundle(&mut stx, 0xC7)?;
    uploaded_model_bundle_registration(&bundle).execute(&ALICE_ID, &mut stx)?;

    let result = uploaded_model_bundle_registration(&bundle).execute(&ALICE_ID, &mut stx);
    assert!(result.is_err());
    assert_eq!(
        stx.world
            .soracloud_uploaded_model_bundles
            .iter()
            .filter(|((service, model, version), _)| {
                service == "portal" && model == "vision_model" && version == "v1"
            })
            .count(),
        1
    );
    Ok(())
}

#[test]
fn soracloud_uploaded_model_finalize_uses_sorafs_pin_metadata_without_chunks()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let bundle = register_uploaded_model_bundle(&mut stx, 0xD5)?;

    let service_name = bundle.service_name.clone();
    let weight_artifact_hash = Hash::new(b"weights");
    let training_config_hash = Hash::new(b"training-config");
    let reproducibility_hash = Hash::new(b"reproducibility");
    let provenance_attestation_hash = Hash::new(b"provenance-attestation");
    isi::FinalizeSoracloudUploadedModelBundle {
        service_name: service_name.clone(),
        model_name: "vision_model".to_string(),
        model_id: bundle.model_id.clone(),
        artifact_id: "uploaded-artifact".to_string(),
        weight_version: bundle.weight_version.clone(),
        bundle_root: bundle.bundle_root,
        weight_artifact_hash,
        dataset_ref: "dataset://upload".to_string(),
        training_config_hash,
        reproducibility_hash,
        provenance_attestation_hash,
        provenance: uploaded_model_finalize_provenance(
            &service_name,
            "vision_model",
            &bundle.model_id,
            "uploaded-artifact",
            &bundle.weight_version,
            bundle.bundle_root,
            weight_artifact_hash,
            "dataset://upload",
            training_config_hash,
            reproducibility_hash,
            provenance_attestation_hash,
        ),
    }
    .execute(&ALICE_ID, &mut stx)?;

    let registry = stx
        .world
        .soracloud_model_registries
        .get(&(service_name.as_ref().to_owned(), "vision_model".to_string()))
        .expect_value();
    assert_eq!(registry.current_version.as_deref(), Some("v1"));
    let artifact = stx
        .world
        .soracloud_model_artifacts
        .get(&(
            service_name.as_ref().to_owned(),
            "uploaded-artifact".to_string(),
        ))
        .expect_value();
    assert_eq!(
        artifact.chunk_manifest_root,
        Some(bundle.chunk_manifest_root)
    );
    Ok(())
}

#[test]
fn soracloud_uploaded_model_finalize_rejects_unregistered_bundle() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let bundle = prepare_uploaded_model_bundle(&mut stx, 0xFA)?;

    let result = sample_uploaded_model_finalize_instruction(
        &bundle,
        "uploaded-artifact-unregistered",
        bundle.bundle_root,
    )
    .execute(&ALICE_ID, &mut stx);
    assert!(result.is_err());
    assert_uploaded_model_registry_absent(&stx);
    assert_uploaded_model_artifact_absent(&stx, "uploaded-artifact-unregistered");
    Ok(())
}

#[test]
fn soracloud_uploaded_model_finalize_rejects_tampered_bundle_root() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let bundle = register_uploaded_model_bundle(&mut stx, 0xD6)?;

    let result = sample_uploaded_model_finalize_instruction(
        &bundle,
        "uploaded-artifact-tampered",
        Hash::new(b"tampered-bundle-root"),
    )
    .execute(&ALICE_ID, &mut stx);
    assert!(result.is_err());
    assert_uploaded_model_registry_absent(&stx);
    assert_uploaded_model_artifact_absent(&stx, "uploaded-artifact-tampered");
    Ok(())
}

#[test]
fn soracloud_uploaded_model_finalize_rejects_tampered_signed_payload() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let bundle = register_uploaded_model_bundle(&mut stx, 0xD8)?;

    let mut instruction = sample_uploaded_model_finalize_instruction(
        &bundle,
        "uploaded-artifact-replayed",
        bundle.bundle_root,
    );
    instruction.model_id = "vision_model_replayed".to_string();
    let result = instruction.execute(&ALICE_ID, &mut stx);
    assert!(result.is_err());
    assert_uploaded_model_artifact_absent(&stx, "uploaded-artifact-replayed");
    Ok(())
}

#[test]
fn soracloud_uploaded_model_finalize_rejects_malformed_identifiers() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let bundle = register_uploaded_model_bundle(&mut stx, 0xE2)?;

    let invalid_artifact_result = sample_uploaded_model_finalize_instruction(
        &bundle,
        "uploaded artifact",
        bundle.bundle_root,
    )
    .execute(&ALICE_ID, &mut stx);
    assert!(invalid_artifact_result.is_err());

    let mut invalid_model_instruction = sample_uploaded_model_finalize_instruction(
        &bundle,
        "uploaded-artifact-invalid-model",
        bundle.bundle_root,
    );
    invalid_model_instruction.model_id = "vision model".to_string();
    let invalid_model_result = invalid_model_instruction.execute(&ALICE_ID, &mut stx);
    assert!(invalid_model_result.is_err());

    let mut invalid_version_instruction = sample_uploaded_model_finalize_instruction(
        &bundle,
        "uploaded-artifact-invalid-version",
        bundle.bundle_root,
    );
    invalid_version_instruction.weight_version = "v1\tshadow".to_string();
    let invalid_version_result = invalid_version_instruction.execute(&ALICE_ID, &mut stx);
    assert!(invalid_version_result.is_err());

    let mut invalid_model_name_instruction = sample_uploaded_model_finalize_instruction(
        &bundle,
        "uploaded-artifact-invalid-model-name",
        bundle.bundle_root,
    );
    invalid_model_name_instruction.model_name = "vision model".to_string();
    let invalid_model_name_result = invalid_model_name_instruction.execute(&ALICE_ID, &mut stx);
    assert!(invalid_model_name_result.is_err());

    let mut invalid_dataset_instruction = sample_uploaded_model_finalize_instruction(
        &bundle,
        "uploaded-artifact-invalid-dataset",
        bundle.bundle_root,
    );
    invalid_dataset_instruction.dataset_ref = "dataset://upload\nshadow".to_string();
    let invalid_dataset_result = invalid_dataset_instruction.execute(&ALICE_ID, &mut stx);
    assert!(invalid_dataset_result.is_err());

    assert_eq!(
        stx.world
            .soracloud_model_artifacts
            .iter()
            .filter(|((service, artifact), _)| {
                service == "portal" && artifact.starts_with("uploaded-artifact-invalid")
            })
            .count(),
        0
    );
    assert_uploaded_model_artifact_absent(&stx, "uploaded artifact");
    Ok(())
}

#[test]
fn soracloud_uploaded_model_finalize_rejects_duplicate_weight_version() -> Result<(), eyre::Report>
{
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let bundle = register_uploaded_model_bundle(&mut stx, 0xD9)?;
    sample_uploaded_model_finalize_instruction(
        &bundle,
        "uploaded-artifact-original",
        bundle.bundle_root,
    )
    .execute(&ALICE_ID, &mut stx)?;

    let result = sample_uploaded_model_finalize_instruction(
        &bundle,
        "uploaded-artifact-replayed-version",
        bundle.bundle_root,
    )
    .execute(&ALICE_ID, &mut stx);
    assert!(result.is_err());
    assert_uploaded_model_artifact_absent(&stx, "uploaded-artifact-replayed-version");
    Ok(())
}

#[test]
fn soracloud_uploaded_model_finalize_rejects_pin_metadata_changed_after_register()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let bundle = register_uploaded_model_bundle(&mut stx, 0xDA)?;
    let digest = bundle.sorafs_manifest_digest;
    insert_uploaded_model_pin_with_content_length(
        &mut stx,
        digest,
        bundle.ciphertext_bytes + 1,
        PinStatus::Approved(2),
    );

    let result = sample_uploaded_model_finalize_instruction(
        &bundle,
        "uploaded-artifact-mutated-pin",
        bundle.bundle_root,
    )
    .execute(&ALICE_ID, &mut stx);
    assert!(result.is_err());
    assert_uploaded_model_artifact_absent(&stx, "uploaded-artifact-mutated-pin");
    Ok(())
}

#[test]
fn soracloud_uploaded_model_finalize_rejects_pin_digest_changed_after_register()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let bundle = register_uploaded_model_bundle(&mut stx, 0xF1)?;
    let digest = bundle.sorafs_manifest_digest;
    insert_uploaded_model_pin_record(
        &mut stx,
        digest,
        ManifestDigest::new([0xF2; 32]),
        bundle.ciphertext_bytes,
        PinStatus::Approved(2),
    );

    let result = sample_uploaded_model_finalize_instruction(
        &bundle,
        "uploaded-artifact-mutated-pin-digest",
        bundle.bundle_root,
    )
    .execute(&ALICE_ID, &mut stx);
    assert!(result.is_err());
    assert_uploaded_model_artifact_absent(&stx, "uploaded-artifact-mutated-pin-digest");
    Ok(())
}

#[test]
fn soracloud_uploaded_model_finalize_rejects_provenance_signer_mismatch() -> Result<(), eyre::Report>
{
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let bundle = register_uploaded_model_bundle(&mut stx, 0xDB)?;

    let mut instruction = sample_uploaded_model_finalize_instruction(
        &bundle,
        "uploaded-artifact-signer-mismatch",
        bundle.bundle_root,
    );
    instruction.provenance = uploaded_model_finalize_provenance_for(
        &bundle.service_name,
        "vision_model",
        &bundle.model_id,
        "uploaded-artifact-signer-mismatch",
        &bundle.weight_version,
        bundle.bundle_root,
        instruction.weight_artifact_hash,
        &instruction.dataset_ref,
        instruction.training_config_hash,
        instruction.reproducibility_hash,
        instruction.provenance_attestation_hash,
        &BOB_KEYPAIR,
    );
    let result = instruction.execute(&ALICE_ID, &mut stx);
    assert!(result.is_err());
    assert_uploaded_model_artifact_absent(&stx, "uploaded-artifact-signer-mismatch");
    Ok(())
}
