//! Exercise Taira FHE admission through signed instructions and authoritative state.

use super::*;
use crate::zk_stark::taira_fhe::prove_statement;
use iroha_crypto::fhe_bfv::{
    TAIRA_PUBLIC_TEST_REFRESH_SEED_V1, taira_public_test_ciphertext_v1,
    taira_public_test_keypair_v1, taira_public_test_refresh_key_v1,
};
use iroha_data_model::proof::{VerifyingKeyBox, VerifyingKeyId, VerifyingKeyRecord};

fn deploy_taira_fhe_service(
    stx: &mut StateTransaction<'_, '_>,
) -> Result<(Name, Name), InstructionExecutionError> {
    let bundle = sample_bundle_with_state_binding(
        ("portal", "1.0.0"),
        0,
        "vault",
        "/state/private",
        SoraStateEncryptionV1::FheCiphertext,
        SoraStateMutabilityV1::ReadWrite,
        (131_072, 262_144),
    );
    let service_name = bundle.service.service_name.clone();
    isi::DeploySoracloudService {
        provenance: bundle_provenance(&bundle),
        bundle,
        initial_service_configs: BTreeMap::new(),
        initial_service_secrets: BTreeMap::new(),
        precondition: SoraServiceMutationPreconditionV1::ServiceAbsent,
    }
    .execute(&ALICE_ID, stx)?;
    Ok((service_name, "vault".parse().expect("binding name")))
}

fn governed_material(service_name: &Name, version: u32) -> SoracloudFheGovernedMaterialV1 {
    test_material(service_name, version, false)
}

fn test_material(
    service_name: &Name,
    version: u32,
    refresh: bool,
) -> SoracloudFheGovernedMaterialV1 {
    let params = ram_lfe_bfv_parameters_v1();
    let (_, public_key, relinearization_key) = taira_public_test_keypair_v1().unwrap();
    let keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: Vec::new(),
        galois_keys: Vec::new(),
        bootstrap_key: refresh.then(|| taira_public_test_refresh_key_v1().unwrap()),
    };
    let transcript = BfvEvaluationKeyRefreshTranscriptV1 {
        public_key,
        rotation_transcripts: Vec::new(),
        bootstrap_transcript: keys.bootstrap_key.as_ref().map(|key| {
            BfvBootstrapRefreshTranscriptV1 {
                key_id: key.key_id.clone(),
                max_refresh_rounds: key.max_refresh_rounds,
                seed: TAIRA_PUBLIC_TEST_REFRESH_SEED_V1.to_vec(),
            }
        }),
    };
    let mut policy = sample_fhe_policy();
    policy.evaluation_key_digest = keys.digest(&params).unwrap();
    policy.evaluation_key_refresh_transcript_digest = transcript
        .digest_for_evaluation_keys(&params, &keys)
        .unwrap();
    policy.public_key_proof_statement_digest = Some(
        transcript
            .public_key_proof_statement_digest(&params)
            .unwrap(),
    );
    policy.bootstrap_key_zero_refresh_proof_statement_digest = transcript
        .bootstrap_key_zero_refresh_proof_statement_digest_for_evaluation_keys_with_mode(
            &params,
            &keys,
            policy.refresh_transcript_mode,
        )
        .unwrap();
    policy.max_bootstrap_count = u16::from(refresh);
    sample_governed_fhe_material(
        service_name,
        NonZeroU32::new(version).expect("nonzero version"),
        policy,
        sample_fhe_param_set(),
        keys,
        transcript,
        None,
    )
}

#[test]
fn taira_fhe_policy_registration_and_rotation_enforce_governance() -> Result<(), eyre::Report> {
    let kura = Kura::blank_kura_for_testing();
    let state = state_with_soracloud_permission_on_chain(
        &kura,
        iroha_model_base::chain::ChainId::from(TAIRA_CHAIN_ID),
    )?;
    soracloud_transaction!(state, block_header, state_block, stx);
    let (service_name, _) = deploy_taira_fhe_service(&mut stx)?;
    let material = governed_material(&service_name, 1);
    let first = material.policy_reference();
    let register = isi::RegisterSoracloudFhePolicy {
        service_name: service_name.clone(),
        provenance: fhe_policy_register_provenance(&service_name, &material),
        material,
    };
    let error = register
        .clone()
        .execute(&ALICE_ID, &mut stx)
        .expect_err("service management alone cannot register FHE policies on Taira");
    assert_invariant_contains(&error, CAN_GOVERN_SORACLOUD_FHE_PERMISSION);
    grant_fhe_governance_permission(&mut stx, &service_name, &first.policy_name)?;
    let mut tampered = register.clone();
    tampered.material = governed_material(&service_name, 2);
    let error = tampered
        .execute(&ALICE_ID, &mut stx)
        .expect_err("registration must authenticate the exact material");
    assert_invalid_parameter_contains(&error, "signature verification failed");
    let other_key_material = sample_governed_fhe_material(
        &service_name,
        first.version,
        sample_fhe_policy(),
        sample_fhe_param_set(),
        sample_bfv_evaluation_key_bundle(),
        sample_bfv_refresh_transcript(),
        None,
    );
    let error = isi::RegisterSoracloudFhePolicy {
        service_name: service_name.clone(),
        provenance: fhe_policy_register_provenance(&service_name, &other_key_material),
        material: other_key_material,
    }
    .execute(&ALICE_ID, &mut stx)
    .expect_err("valid third-party key material must not enter the public opening profile");
    assert_invalid_parameter_contains(&error, "Taira requires the public exact BFV test key");
    let register_hash = set_current_transaction_hash(&mut stx, b"taira-fhe-register");
    register.execute(&ALICE_ID, &mut stx)?;
    let material = governed_material(&service_name, 2);
    let second = material.policy_reference();
    let rotate_hash = set_current_transaction_hash(&mut stx, b"taira-fhe-rotate");
    isi::RotateSoracloudFhePolicy {
        service_name: service_name.clone(),
        provenance: fhe_policy_rotate_provenance(&service_name, &first, &material),
        expected_active: first.clone(),
        material,
    }
    .execute(&ALICE_ID, &mut stx)?;

    let deployment = stx
        .world
        .soracloud_service_deployments
        .get(&service_name)
        .expect("deployed");
    let record = &deployment.fhe_policy_records[&first.policy_name];
    let previous = &record.versions[&first.version];
    assert_eq!(previous.admitted_by_transaction_hash, register_hash);
    assert_eq!(previous.deactivated_by_transaction_hash, Some(rotate_hash));
    assert!(resolve_active_soracloud_fhe_material(deployment, &first).is_err());
    let (_, admitted_hash) = resolve_active_soracloud_fhe_material(deployment, &second)?;
    assert_eq!(admitted_hash, rotate_hash);
    assert_eq!(stx.world.soracloud_service_audit_events.len(), 3);
    Ok(())
}

/// The grant that `iroha taira seat-parliament --fhe-governor-public-key` writes, on a signed
/// genesis: its holder governs that policy, and no one else can obtain the permission.
#[test]
fn taira_fhe_governor_named_in_genesis_registers_only_its_policy() -> Result<(), eyre::Report> {
    let service_name: Name = "portal".parse()?;
    let material = governed_material(&service_name, 1);
    let scope = |policy_name: &Name| {
        Permission::new(
            CAN_GOVERN_SORACLOUD_FHE_PERMISSION.into(),
            Json::new(SoracloudFheGovernancePermissionScopeV1 {
                schema_version: SORACLOUD_FHE_GOVERNANCE_PERMISSION_SCOPE_VERSION_V1,
                service_name: service_name.clone(),
                policy_name: policy_name.clone(),
            }),
        )
    };
    let kura = Kura::blank_kura_for_testing();
    let state = state_with_initial_soracloud_genesis(
        &kura,
        iroha_model_base::chain::ChainId::from(TAIRA_CHAIN_ID),
        vec![
            Register::account(Account::new(BOB_ID.clone())).into(),
            Grant::account_permission(scope(&material.policy_name), BOB_ID.clone()).into(),
        ],
    )?;
    initial_soracloud_transaction!(state, block_header, state_block, stx);
    record_signer(&mut stx, &BOB_KEYPAIR);
    let (deployed, _) = deploy_taira_fhe_service(&mut stx)?;
    assert_eq!(deployed, service_name);

    // The service manager cannot take the permission, and has no other way to govern the policy.
    let mut execute = |instruction: InstructionBox, authority: &AccountId| {
        crate::executor::Executor::Initial.execute_instruction(&mut stx, authority, &instruction)
    };
    let grant: InstructionBox =
        Grant::account_permission(scope(&material.policy_name), ALICE_ID.clone()).into();
    assert!(matches!(
        execute(grant, &ALICE_ID),
        Err(iroha_data_model::ValidationFail::NotPermitted(_))
    ));
    let register = |material: &SoracloudFheGovernedMaterialV1, signer: &KeyPair| {
        let payload =
            encode_fhe_policy_register_provenance_payload(service_name.as_ref(), material).unwrap();
        InstructionBox::from(isi::RegisterSoracloudFhePolicy {
            service_name: service_name.clone(),
            material: material.clone(),
            provenance: ManifestProvenance {
                signer: signer.public_key().clone(),
                signature: checked_signature(signer.private_key(), &payload),
            },
        })
    };
    let refused = |result: Result<(), iroha_data_model::ValidationFail>| {
        let error = format!("{:?}", result.unwrap_err());
        assert!(
            error.contains("not permitted: CanGovernSoracloudFhe"),
            "{error}"
        );
    };
    refused(execute(register(&material, &ALICE_KEYPAIR), &ALICE_ID));

    // The governor's scope is one policy name.
    let mut policy = material.governance_bundle.execution_policy.clone();
    policy.policy_name = "another".parse()?;
    let other = sample_governed_fhe_material(
        &service_name,
        NonZeroU32::MIN,
        policy,
        material.governance_bundle.param_set.clone(),
        material.evaluation_keys.clone(),
        material.evaluation_key_refresh_transcript.clone(),
        None,
    );
    refused(execute(register(&other, &BOB_KEYPAIR), &BOB_ID));

    execute(register(&material, &BOB_KEYPAIR), &BOB_ID)?;
    let deployment = stx
        .world
        .soracloud_service_deployments
        .get(&service_name)
        .expect("deployed service");
    let record = &deployment.fhe_policy_records[&material.policy_name];
    assert_eq!(record.active_version, Some(material.version));
    assert_eq!(deployment.fhe_policy_records.len(), 1);
    Ok(())
}

#[test]
fn taira_fhe_upserts_validate_ciphertexts_and_jobs_require_admission_proofs()
-> Result<(), eyre::Report> {
    let kura = Kura::blank_kura_for_testing();
    let state = state_with_soracloud_permission_on_chain(
        &kura,
        iroha_model_base::chain::ChainId::from(TAIRA_CHAIN_ID),
    )?;
    soracloud_transaction!(state, block_header, state_block, stx);
    let (service_name, binding_name) = deploy_taira_fhe_service(&mut stx)?;
    let material = governed_material(&service_name, 1);
    let policy = material.policy_reference();
    grant_fhe_governance_permission(&mut stx, &service_name, &policy.policy_name)?;
    let governance_tx_hash = set_current_transaction_hash(&mut stx, b"taira-fhe-register");
    isi::RegisterSoracloudFhePolicy {
        service_name: service_name.clone(),
        provenance: fhe_policy_register_provenance(&service_name, &material),
        material,
    }
    .execute(&ALICE_ID, &mut stx)?;
    let upsert = |state_key: &str, payload: &[u8]| {
        let value_size_bytes = Some(payload.len() as u64);
        let encryption = SoraStateEncryptionV1::FheCiphertext;
        let operation = SoraStateMutationOperationV1::Upsert;
        isi::MutateSoracloudState {
            service_name: service_name.clone(),
            binding_name: binding_name.clone(),
            state_key: state_key.to_owned(),
            operation,
            value_size_bytes,
            value_payload: Some(payload.to_vec()),
            encryption,
            governance_tx_hash,
            fhe_input_admission_proof: None,
            provenance: state_mutation_provenance(
                (&service_name, &binding_name, state_key),
                operation,
                (value_size_bytes, Some(Hash::new(payload)), encryption),
                governance_tx_hash,
                None,
            ),
        }
    };
    let first = "/state/private/input-1";
    let second = "/state/private/input-2";
    let error = upsert(first, &[0xff])
        .execute(&ALICE_ID, &mut stx)
        .expect_err("a signed malformed ciphertext must fail before storage");
    assert_invalid_parameter_contains(&error, "invalid FHE ciphertext envelope");
    assert_eq!(stx.world.soracloud_service_state_entries.len(), 0);
    let mut inputs = Vec::new();
    for key in [first, second] {
        let payload = sample_fhe_payload(b"alice", key.as_bytes());
        set_current_transaction_hash(&mut stx, key.as_bytes());
        upsert(key, &payload).execute(&ALICE_ID, &mut stx)?;
        inputs.push(sample_fhe_input_ref(key, &payload));
    }
    set_current_transaction_hash(&mut stx, b"taira-fhe-add");
    let error = sample_run_fhe_job_instruction(
        &service_name,
        &binding_name,
        &sample_fhe_job(inputs),
        &policy,
        None,
        None,
        &[],
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_err("stored ciphertexts without proven bounds cannot enter evaluation");
    assert_invalid_parameter_contains(&error, "missing exact BFV residual metadata");
    assert_eq!(stx.world.soracloud_service_state_entries.len(), 2);
    assert_eq!(stx.world.soracloud_service_audit_events.len(), 4);
    Ok(())
}

fn register_key_verifier(
    stx: &mut StateTransaction<'_, '_>,
    circuit: &str,
) -> Result<VerifyingKeyBox, InstructionExecutionError> {
    let vk = sample_fhe_input_admission_vk_box_for_circuit(circuit);
    let (version, schema, gas) = match circuit {
        SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1 => (
            SORACLOUD_FHE_PUBLIC_KEY_PROOF_VERSION_V1,
            soracloud_fhe_public_key_proof_public_inputs_schema_hash_v1(),
            SORACLOUD_FHE_PUBLIC_KEY_PROOF_GAS_SCHEDULE_ID_V1,
        ),
        SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1 => (
            SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_VERSION_V1,
            soracloud_fhe_bootstrap_key_proof_public_inputs_schema_hash_v1(),
            SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_GAS_SCHEDULE_ID_V1,
        ),
        _ => panic!("expected a Taira BFV key circuit"),
    };
    let mut record = VerifyingKeyRecord::new_with_owner(
        u32::from(version),
        circuit,
        None,
        "soracloud",
        BackendTag::Stark,
        "goldilocks",
        schema,
        crate::zk::hash_vk(&vk),
    );
    record.vk_len = u32::try_from(vk.bytes.len()).unwrap();
    record.status = ConfidentialStatus::Active;
    record.key = Some(vk.clone());
    record.gas_schedule_id = Some(gas.into());
    iroha_data_model::isi::InstructionBox::from(
        iroha_data_model::isi::verifying_keys::RegisterVerifyingKey {
            id: VerifyingKeyId::new(vk.backend.clone(), circuit),
            record,
        },
    )
    .execute(&ALICE_ID, stx)?;
    Ok(vk)
}

fn signed_input(
    service: &Name,
    binding: &Name,
    key: &str,
    value: u64,
    governance_tx_hash: Hash,
    vk: &VerifyingKeyBox,
) -> isi::MutateSoracloudState {
    let params = ram_lfe_bfv_parameters_v1();
    let (_, public, _) = taira_public_test_keypair_v1().unwrap();
    let ciphertext = BfvIdentifierCiphertext {
        slots: vec![taira_public_test_ciphertext_v1(&[value]).unwrap()],
    };
    let payload = norito::encode_canonical(&ciphertext).unwrap();
    let bytes = u64::try_from(payload.len()).unwrap();
    let commitment = Hash::new(&payload);
    let operation = SoraStateMutationOperationV1::Upsert;
    let encryption = SoraStateEncryptionV1::FheCiphertext;
    let bound_mode = BfvCiphertextBoundModeV1::ExactResidualMultiple;
    let bound = bfv_encrypted_zero_refresh_residual_multiple_bound(&params).unwrap();
    let digests = derive_soracloud_fhe_input_ciphertext_statement_digests(
        &params,
        &public,
        &ciphertext,
        bound,
        bound_mode,
        "Taira test",
    )
    .unwrap();
    let statement_hash = expected_fhe_input_admission_statement_hash(
        service,
        binding,
        key,
        operation,
        bytes,
        commitment,
        encryption,
        governance_tx_hash,
        &digests,
        bound,
        bound_mode,
    )
    .unwrap();
    let proof = SoracloudFheInputAdmissionProofV1 {
        schema_version: SORACLOUD_FHE_INPUT_ADMISSION_PROOF_VERSION_V1,
        public_key: Some(public),
        ciphertext_proof_statement_digests: digests,
        residual_multiple_bound: bound,
        bound_mode,
        statement_hash,
        proof: prove_statement(TAIRA_CHAIN_ID, vk, statement_hash).unwrap(),
    };
    let provenance = state_mutation_provenance(
        (service, binding, key),
        operation,
        (Some(bytes), Some(commitment), encryption),
        governance_tx_hash,
        Some(proof.clone()),
    );
    isi::MutateSoracloudState {
        service_name: service.clone(),
        binding_name: binding.clone(),
        state_key: key.to_owned(),
        operation,
        value_size_bytes: Some(bytes),
        value_payload: Some(payload),
        encryption,
        governance_tx_hash,
        fhe_input_admission_proof: Some(proof),
        provenance,
    }
}

// Each job holds several transaction overlays and verifier records across
// signed genesis and block acquisition. Give the debug test its own stack.
fn run_job_test(test: fn() -> Result<(), eyre::Report>) -> Result<(), eyre::Report> {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(test)?
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

#[test]
fn taira_fhe_add_verifies_public_openings_and_persists_the_encrypted_sum()
-> Result<(), eyre::Report> {
    run_job_test(check_encrypted_addition)
}

fn check_encrypted_addition() -> Result<(), eyre::Report> {
    let kura = Kura::blank_kura_for_testing();
    let state = state_with_initial_soracloud_permission_on_chain(
        &kura,
        iroha_model_base::chain::ChainId::from(TAIRA_CHAIN_ID),
    )?;
    initial_soracloud_transaction!(state, block_header, state_block, stx);
    record_signer(&mut stx, &ALICE_KEYPAIR);
    let input_vk = sample_fhe_input_admission_vk_box();
    register_fhe_input_admission_verifier(&mut stx, input_vk.clone())?;
    let key_vk = register_key_verifier(&mut stx, SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1)?;
    let (service, binding) = deploy_taira_fhe_service(&mut stx)?;
    let material = governed_material(&service, 1);
    let reference = material.policy_reference();
    let statement_hash = material
        .governance_bundle
        .execution_policy
        .public_key_proof_statement_digest
        .unwrap();
    grant_fhe_governance_permission(&mut stx, &service, &reference.policy_name)?;
    let governance = set_current_transaction_hash(&mut stx, b"taira-fhe-register");
    isi::RegisterSoracloudFhePolicy {
        service_name: service.clone(),
        provenance: fhe_policy_register_provenance(&service, &material),
        material,
    }
    .execute(&ALICE_ID, &mut stx)?;
    stx.apply();
    state_block.commit_world_overlay_for_testing()?;
    let mut inputs = Vec::new();
    for (key, value) in [("/state/private/x", 17), ("/state/private/y", 25)] {
        initial_soracloud_transaction!(state, block_header, state_block, stx);
        set_current_transaction_hash(&mut stx, key.as_bytes());
        let mutation = signed_input(&service, &binding, key, value, governance, &input_vk);
        let payload = mutation.value_payload.as_deref().unwrap();
        let mut wrong_opening = mutation.fhe_input_admission_proof.clone().unwrap();
        wrong_opening.ciphertext_proof_statement_digests[0] = Hash::new(b"different input");
        let error = verify_taira_fhe_input_openings(
            &wrong_opening,
            &decode_soracloud_fhe_envelope(payload)?,
        )
        .expect_err("the reconstructed BFV opening binds each slot");
        assert_invalid_parameter_contains(&error, "opening statement mismatch");
        inputs.push(sample_fhe_input_ref(key, payload));
        mutation.execute(&ALICE_ID, &mut stx)?;
        assert_eq!(stx.zk_verify_calls_in_tx, 1);
        stx.apply();
        state_block.commit_world_overlay_for_testing()?;
    }
    let job = sample_fhe_job(inputs);
    let run = |proof: Option<&SoracloudFhePublicKeyProofV1>| {
        sample_run_fhe_job_instruction(&service, &binding, &job, &reference, proof, None, &[])
    };
    let proof = SoracloudFhePublicKeyProofV1 {
        schema_version: SORACLOUD_FHE_PUBLIC_KEY_PROOF_VERSION_V1,
        statement_hash,
        proof: prove_statement(TAIRA_CHAIN_ID, &key_vk, statement_hash).unwrap(),
    };
    {
        initial_soracloud_transaction!(state, block_header, state_block, stx);
        let error = run(None)
            .execute(&ALICE_ID, &mut stx)
            .expect_err("key proof required");
        assert_invalid_parameter_contains(&error, "requires public-key proof");
        let mut tampered = proof.clone();
        mutate_fhe_native_stark_envelope(&mut tampered.proof, |native| {
            native.proof.air.as_mut().unwrap().openings[0].row[0] ^= 1;
        });
        let error = run(Some(&tampered))
            .execute(&ALICE_ID, &mut stx)
            .expect_err("a fresh signature over a corrupt STARK opening cannot authorize the job");
        assert_invalid_parameter_contains(&error, "invalid Taira BFV STARK statement binding");
        assert_eq!(stx.world.soracloud_service_state_entries.len(), 2);
        assert_eq!(stx.world.soracloud_service_audit_events.len(), 4);
    }
    initial_soracloud_transaction!(state, block_header, state_block, stx);
    set_current_transaction_hash(&mut stx, b"taira-fhe-add");
    run(Some(&proof)).execute(&ALICE_ID, &mut stx)?;
    let key = (
        service.as_ref().to_owned(),
        binding.as_ref().to_owned(),
        job.output_state_key,
    );
    let output = stx
        .world
        .soracloud_service_state_entries
        .get(&key)
        .expect("stored sum");
    assert_eq!(output.encryption, SoraStateEncryptionV1::FheCiphertext);
    assert!(output.fhe_residual_multiple_bound.is_some());
    let envelope = decode_soracloud_fhe_envelope(&output.payload)?;
    let (secret, _, _) = taira_public_test_keypair_v1().unwrap();
    let result =
        iroha_crypto::fhe_bfv::decrypt(&ram_lfe_bfv_parameters_v1(), &secret, &envelope.slots[0])
            .unwrap();
    assert_eq!(result[0], 42);
    assert!(result[1..].iter().all(|&value| value == 0));
    assert_eq!(stx.zk_verify_calls_in_tx, 1);
    Ok(())
}

#[test]
fn taira_fhe_refresh_replays_the_governed_transcript_and_preserves_plaintext()
-> Result<(), eyre::Report> {
    run_job_test(check_encrypted_zero_refresh)
}

fn check_encrypted_zero_refresh() -> Result<(), eyre::Report> {
    let kura = Kura::blank_kura_for_testing();
    let chain = iroha_model_base::chain::ChainId::from(TAIRA_CHAIN_ID);
    let state = state_with_initial_soracloud_permission_on_chain(&kura, chain.clone())?;
    initial_soracloud_transaction!(state, block_header, state_block, stx);
    record_signer(&mut stx, &ALICE_KEYPAIR);
    let input_vk = sample_fhe_input_admission_vk_box();
    register_fhe_input_admission_verifier(&mut stx, input_vk.clone())?;
    let key_vk = register_key_verifier(&mut stx, SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1)?;
    let refresh_vk =
        register_key_verifier(&mut stx, SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1)?;
    let (service, binding) = deploy_taira_fhe_service(&mut stx)?;
    let material = test_material(&service, 1, true);
    let mut tampered = material.clone();
    tampered
        .evaluation_key_refresh_transcript
        .bootstrap_transcript
        .as_mut()
        .unwrap()
        .seed[0] ^= 1;
    assert!(require_fhe_material_support(&chain, &tampered).is_err());
    let mut tampered = material.clone();
    tampered
        .evaluation_keys
        .bootstrap_key
        .as_mut()
        .unwrap()
        .round_refreshes[0] = taira_public_test_ciphertext_v1(&[1]).unwrap();
    assert!(require_fhe_material_support(&chain, &tampered).is_err());
    let mut tampered = material.clone();
    tampered
        .governance_bundle
        .execution_policy
        .bootstrap_key_zero_refresh_proof_statement_digest = Some(Hash::new(b"another refresh"));
    assert!(require_fhe_material_support(&chain, &tampered).is_err());

    let reference = material.policy_reference();
    let policy = &material.governance_bundle.execution_policy;
    let public_hash = policy.public_key_proof_statement_digest.unwrap();
    let refresh_hash = policy
        .bootstrap_key_zero_refresh_proof_statement_digest
        .unwrap();
    grant_fhe_governance_permission(&mut stx, &service, &reference.policy_name)?;
    let governance = set_current_transaction_hash(&mut stx, b"taira-fhe-register-refresh");
    isi::RegisterSoracloudFhePolicy {
        service_name: service.clone(),
        provenance: fhe_policy_register_provenance(&service, &material),
        material,
    }
    .execute(&ALICE_ID, &mut stx)?;
    let input_key = "/state/private/x";
    set_current_transaction_hash(&mut stx, input_key.as_bytes());
    let mutation = signed_input(&service, &binding, input_key, 17, governance, &input_vk);
    let input = mutation.value_payload.clone().unwrap();
    mutation.execute(&ALICE_ID, &mut stx)?;
    stx.apply();
    state_block.commit_world_overlay_for_testing()?;

    let mut job = sample_fhe_job(vec![sample_fhe_input_ref(input_key, &input)]);
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 1;
    let key_proof = SoracloudFhePublicKeyProofV1 {
        schema_version: SORACLOUD_FHE_PUBLIC_KEY_PROOF_VERSION_V1,
        statement_hash: public_hash,
        proof: prove_statement(TAIRA_CHAIN_ID, &key_vk, public_hash).unwrap(),
    };
    let refresh_proof = SoracloudFheBootstrapKeyProofV1 {
        schema_version: SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_VERSION_V1,
        statement_hash: refresh_hash,
        proof: prove_statement(TAIRA_CHAIN_ID, &refresh_vk, refresh_hash).unwrap(),
    };
    let run = |proof: Option<&SoracloudFheBootstrapKeyProofV1>| {
        sample_run_fhe_job_instruction(
            &service,
            &binding,
            &job,
            &reference,
            Some(&key_proof),
            proof,
            &[],
        )
    };
    initial_soracloud_transaction!(state, block_header, state_block, stx);
    let error = run(None)
        .execute(&ALICE_ID, &mut stx)
        .expect_err("refresh proof required");
    assert_invalid_parameter_contains(&error, "requires bootstrap-key proof");
    run(Some(&refresh_proof)).execute(&ALICE_ID, &mut stx)?;
    assert_eq!(stx.zk_verify_calls_in_tx, 2);
    let key = (
        service.as_ref().to_owned(),
        binding.as_ref().to_owned(),
        job.output_state_key,
    );
    let output = stx
        .world
        .soracloud_service_state_entries
        .get(&key)
        .expect("refreshed output");
    assert_ne!(output.payload, input);
    let ciphertext = decode_soracloud_fhe_envelope(&output.payload)?;
    let (secret, _, _) = taira_public_test_keypair_v1().unwrap();
    let plaintext =
        iroha_crypto::fhe_bfv::decrypt(&ram_lfe_bfv_parameters_v1(), &secret, &ciphertext.slots[0])
            .unwrap();
    assert_eq!(plaintext[0], 17);
    assert!(plaintext[1..].iter().all(|&value| value == 0));
    Ok(())
}
