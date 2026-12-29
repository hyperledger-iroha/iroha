#[cfg(feature = "zk-stark")]
#[test]
fn governed_full_bootstrap_verifier_artifact_rejects_each_alternate_nested_layout() {
    let params = ram_lfe_bfv_parameters_v1();
    let artifacts = sample_full_bootstrap_circuit_artifacts(&params);
    validate_governed_full_bootstrap_execution_verifier_key_artifact_canonical_layouts(
        &artifacts.verifier_key,
    )
    .expect_value();

    let outer: iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactPayloadV1 =
        norito::decode_canonical(&artifacts.verifier_key).expect_value();
    let key: iroha_crypto::fhe_bfv::BfvFullBootstrapProofKeyV1 =
        norito::decode_canonical(&outer.payload).expect_value();
    let material_envelope: iroha_crypto::fhe_bfv::BfvFullBootstrapProofKeyMaterialEnvelopeV1 =
        norito::decode_canonical(&key.key_material).expect_value();
    let native_material: iroha_crypto::fhe_bfv::BfvFullBootstrapNativeProofKeyMaterialV1 =
        norito::decode_canonical(&material_envelope.native_key_material).expect_value();
    let native_payload: iroha_crypto::fhe_bfv::BfvFullBootstrapNativeStarkFriVerifyingKeyPayloadV1 =
        norito::decode_canonical(&native_material.native_payload).expect_value();

    let mut outer_with_alternate_key = outer.clone();
    outer_with_alternate_key.payload = encode_alternate_norito_layout(&key);

    let mut key_with_alternate_envelope = key.clone();
    key_with_alternate_envelope.key_material = encode_alternate_norito_layout(&material_envelope);
    let mut outer_with_alternate_envelope = outer.clone();
    outer_with_alternate_envelope.payload =
        norito::encode_canonical(&key_with_alternate_envelope).expect_value();

    let mut envelope_with_alternate_native = material_envelope.clone();
    envelope_with_alternate_native.native_key_material =
        encode_alternate_norito_layout(&native_material);
    let mut key_with_alternate_native = key.clone();
    key_with_alternate_native.key_material =
        norito::encode_canonical(&envelope_with_alternate_native).expect_value();
    let mut outer_with_alternate_native = outer.clone();
    outer_with_alternate_native.payload =
        norito::encode_canonical(&key_with_alternate_native).expect_value();

    let mut native_with_alternate_payload = native_material.clone();
    native_with_alternate_payload.native_payload = encode_alternate_norito_layout(&native_payload);
    let alternate_native_payload_artifact =
        canonical_verifier_key_artifact_bytes_with_nested_material(
            &outer,
            &key,
            &material_envelope,
            &native_with_alternate_payload,
        );

    let alternate_artifacts = [
        ("artifact", encode_alternate_norito_layout(&outer)),
        (
            "proof-key payload",
            norito::encode_canonical(&outer_with_alternate_key).expect_value(),
        ),
        (
            "material envelope",
            norito::encode_canonical(&outer_with_alternate_envelope).expect_value(),
        ),
        (
            "native material",
            norito::encode_canonical(&outer_with_alternate_native).expect_value(),
        ),
        ("native payload", alternate_native_payload_artifact),
    ];
    for (layout, bytes) in alternate_artifacts {
        let error =
            validate_governed_full_bootstrap_execution_verifier_key_artifact_canonical_layouts(
                &bytes,
            )
            .expect_error();
        assert!(
            error.to_string().contains("non-canonical encoding"),
            "alternate {layout} returned the wrong error: {error}"
        );
    }

    let core_payload = canonical_stark_verifier_key_box(
        SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
    )
    .bytes;
    let mut native_with_core_payload = native_material.clone();
    native_with_core_payload.native_payload = core_payload.clone();
    let canonical_core_artifact = canonical_verifier_key_artifact_bytes_with_nested_material(
        &outer,
        &key,
        &material_envelope,
        &native_with_core_payload,
    );
    validate_governed_full_bootstrap_execution_verifier_key_artifact_canonical_layouts(
        &canonical_core_artifact,
    )
    .expect_value();

    let core_payload: crate::zk_stark::StarkFriVerifyingKeyV1 =
        norito::decode_canonical(&core_payload).expect_value();
    native_with_core_payload.native_payload = encode_alternate_norito_layout(&core_payload);
    let alternate_core_artifact = canonical_verifier_key_artifact_bytes_with_nested_material(
        &outer,
        &key,
        &material_envelope,
        &native_with_core_payload,
    );
    let error = validate_governed_full_bootstrap_execution_verifier_key_artifact_canonical_layouts(
        &alternate_core_artifact,
    )
    .expect_error();
    assert!(
        error.to_string().contains("non-canonical encoding"),
        "alternate governed core verifier-key payload returned the wrong error: {error}"
    );
}

fn sample_fhe_input_admission_attachment(
    proof_box: iroha_data_model::proof::ProofBox,
) -> iroha_data_model::proof::ProofAttachment {
    let mut attachment = iroha_data_model::proof::ProofAttachment::new_ref(
        FHE_INPUT_ADMISSION_BACKEND.into(),
        proof_box,
        iroha_data_model::proof::VerifyingKeyId::new(
            FHE_INPUT_ADMISSION_BACKEND,
            FHE_INPUT_ADMISSION_CIRCUIT_ID,
        ),
    );
    attachment.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(
        &attachment.proof.bytes,
    )));
    let envelope = proof_attachment_envelope(&attachment).expect_value();
    attachment.vk_commitment = Some(envelope.vk_hash);
    attachment
}

fn sample_attachment_with_envelope(
    attachment: &iroha_data_model::proof::ProofAttachment,
    envelope: &OpenVerifyEnvelope,
) -> iroha_data_model::proof::ProofAttachment {
    let mut tampered = attachment.clone();
    tampered.proof.bytes = norito::to_bytes(envelope).expect_value();
    tampered.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(&tampered.proof.bytes)));
    tampered.vk_commitment = Some(envelope.vk_hash);
    tampered
}

fn sample_open_proof_attachment(
    statement_hash: Hash,
    vk_commitment: [u8; Hash::LENGTH],
    circuit_id: &'static str,
    public_inputs_schema: &'static [u8],
    envelope_bytes: Vec<u8>,
) -> iroha_data_model::proof::ProofAttachment {
    let open = StarkFriOpenProofV1 {
        version: 1,
        public_inputs: vec![vec![<[u8; Hash::LENGTH]>::from(statement_hash)]],
        envelope_bytes,
    };
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Stark,
        circuit_id,
        vk_commitment,
        public_inputs_schema.to_vec(),
        norito::to_bytes(&open).expect_value(),
    );
    let proof_box = iroha_data_model::proof::ProofBox::new(
        FHE_INPUT_ADMISSION_BACKEND.into(),
        norito::to_bytes(&envelope).expect_value(),
    );
    let mut proof = iroha_data_model::proof::ProofAttachment::new_ref(
        FHE_INPUT_ADMISSION_BACKEND.into(),
        proof_box,
        iroha_data_model::proof::VerifyingKeyId::new(FHE_INPUT_ADMISSION_BACKEND, circuit_id),
    );
    proof.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(&proof.proof.bytes)));
    proof.vk_commitment = Some(vk_commitment);
    proof
}

fn sample_fhe_public_key_proof(
    statement_hash: Hash,
    vk_commitment: [u8; Hash::LENGTH],
) -> SoracloudFhePublicKeyProofV1 {
    SoracloudFhePublicKeyProofV1 {
        schema_version: SORACLOUD_FHE_PUBLIC_KEY_PROOF_VERSION_V1,
        statement_hash,
        proof: sample_open_proof_attachment(
            statement_hash,
            vk_commitment,
            SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1,
            SORACLOUD_FHE_PUBLIC_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
            vec![0xA7; 32],
        ),
    }
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
fn sample_fhe_public_key_attachment(
    proof_box: iroha_data_model::proof::ProofBox,
) -> iroha_data_model::proof::ProofAttachment {
    let mut attachment = iroha_data_model::proof::ProofAttachment::new_ref(
        FHE_INPUT_ADMISSION_BACKEND.into(),
        proof_box,
        iroha_data_model::proof::VerifyingKeyId::new(
            FHE_INPUT_ADMISSION_BACKEND,
            SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1,
        ),
    );
    attachment.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(
        &attachment.proof.bytes,
    )));
    let envelope = public_key_proof_attachment_envelope(&attachment).expect_value();
    attachment.vk_commitment = Some(envelope.vk_hash);
    attachment
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
fn sample_verified_fhe_public_key_proof(
    statement_hash: Hash,
    vk_box: &iroha_data_model::proof::VerifyingKeyBox,
) -> SoracloudFhePublicKeyProofV1 {
    let proof_box = crate::zk::prove_stark_fri_open_verify_envelope(
        FHE_INPUT_ADMISSION_BACKEND,
        SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1,
        vk_box,
        SORACLOUD_FHE_PUBLIC_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
        vec![vec![<[u8; Hash::LENGTH]>::from(statement_hash)]],
    )
    .expect_value();
    SoracloudFhePublicKeyProofV1 {
        schema_version: SORACLOUD_FHE_PUBLIC_KEY_PROOF_VERSION_V1,
        statement_hash,
        proof: sample_fhe_public_key_attachment(proof_box),
    }
}

fn sample_fhe_bootstrap_key_proof(
    statement_hash: Hash,
    vk_commitment: [u8; Hash::LENGTH],
) -> SoracloudFheBootstrapKeyProofV1 {
    SoracloudFheBootstrapKeyProofV1 {
        schema_version: SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_VERSION_V1,
        statement_hash,
        proof: sample_open_proof_attachment(
            statement_hash,
            vk_commitment,
            SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
            SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
            vec![0xB5; 32],
        ),
    }
}

#[cfg(feature = "zk-stark")]
fn sample_fhe_bootstrap_key_attachment(
    proof_box: iroha_data_model::proof::ProofBox,
) -> iroha_data_model::proof::ProofAttachment {
    let mut attachment = iroha_data_model::proof::ProofAttachment::new_ref(
        FHE_INPUT_ADMISSION_BACKEND.into(),
        proof_box,
        iroha_data_model::proof::VerifyingKeyId::new(
            FHE_INPUT_ADMISSION_BACKEND,
            SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
        ),
    );
    attachment.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(
        &attachment.proof.bytes,
    )));
    let envelope = bootstrap_key_proof_attachment_envelope(&attachment).expect_value();
    attachment.vk_commitment = Some(envelope.vk_hash);
    attachment
}

#[cfg(feature = "zk-stark")]
fn sample_verified_fhe_bootstrap_key_proof(
    statement_hash: Hash,
    vk_box: &iroha_data_model::proof::VerifyingKeyBox,
) -> SoracloudFheBootstrapKeyProofV1 {
    let proof_box = crate::zk::prove_stark_fri_open_verify_envelope(
        FHE_INPUT_ADMISSION_BACKEND,
        SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
        vk_box,
        SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
        vec![vec![<[u8; Hash::LENGTH]>::from(statement_hash)]],
    )
    .expect_value();
    SoracloudFheBootstrapKeyProofV1 {
        schema_version: SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_VERSION_V1,
        statement_hash,
        proof: sample_fhe_bootstrap_key_attachment(proof_box),
    }
}

#[cfg(feature = "zk-stark")]
fn sample_soracloud_fhe_generic_binding_air_proof_box(
    statement_hash: Hash,
    vk_box: &iroha_data_model::proof::VerifyingKeyBox,
    circuit_id: &str,
    schema_descriptor: &[u8],
) -> iroha_data_model::proof::ProofBox {
    let backend = FHE_INPUT_ADMISSION_BACKEND;
    assert_eq!(vk_box.backend, backend);
    let vk_payload: crate::zk_stark::StarkFriVerifyingKeyV1 =
        norito::decode_from_bytes(&vk_box.bytes).expect_value();
    let vk_hash = crate::zk::hash_vk(vk_box);
    let public_inputs = vec![vec![<[u8; Hash::LENGTH]>::from(statement_hash)]];
    let domain_tag = crate::zk::stark_open_verify_domain_tag_current(
        backend,
        circuit_id,
        vk_hash,
        schema_descriptor,
        &public_inputs,
    );
    let params = crate::zk_stark::StarkFriParamsV1 {
        version: 1,
        n_log2: vk_payload.n_log2,
        blowup_log2: vk_payload.blowup_log2,
        fold_arity: vk_payload.fold_arity,
        queries: vk_payload.queries,
        merkle_arity: vk_payload.merkle_arity,
        hash_fn: vk_payload.hash_fn,
        domain_tag,
    };
    let public_digest = crate::zk::stark_open_verify_air_public_digest_current(
        backend,
        circuit_id,
        vk_hash,
        schema_descriptor,
        &public_inputs,
    )
    .expect_value();
    let air_circuit_id =
        crate::zk::normalize_stark_fri_circuit_id_for_backend(backend, circuit_id).expect_value();
    let fixture_air_circuit_id = format!("{air_circuit_id}:generic-binding-fixture");
    let envelope_bytes = crate::zk_stark::prove_stark_fri_air_envelope_bytes(
        params,
        crate::zk::STARK_OPEN_VERIFY_AIR_TRANSCRIPT_LABEL_V1.to_owned(),
        fixture_air_circuit_id,
        public_digest,
    )
    .expect_value();
    let mut native: crate::zk_stark::StarkVerifyEnvelopeV1 =
        norito::decode_from_bytes(&envelope_bytes).expect_value();
    native.proof.air.as_mut().expect_value().circuit_id = air_circuit_id;
    let envelope_bytes = norito::to_bytes(&native).expect_value();
    let open = StarkFriOpenProofV1 {
        version: 1,
        public_inputs,
        envelope_bytes,
    };
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Stark,
        circuit_id,
        vk_hash,
        schema_descriptor.to_vec(),
        norito::to_bytes(&open).expect_value(),
    );
    iroha_data_model::proof::ProofBox::new(
        backend.to_owned(),
        norito::to_bytes(&envelope).expect_value(),
    )
}

fn sample_fhe_bootstrap_key_vk_box() -> iroha_data_model::proof::VerifyingKeyBox {
    iroha_data_model::proof::VerifyingKeyBox::new(
        FHE_INPUT_ADMISSION_BACKEND.into(),
        b"sample-soracloud-bootstrap-key-proof-vk".to_vec(),
    )
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
fn sample_fhe_public_key_stark_vk_box() -> iroha_data_model::proof::VerifyingKeyBox {
    sample_fhe_input_admission_vk_box_for_circuit(SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1)
}

#[cfg(feature = "zk-stark")]
fn sample_fhe_bootstrap_key_stark_vk_box() -> iroha_data_model::proof::VerifyingKeyBox {
    sample_fhe_input_admission_vk_box_for_circuit(SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1)
}

fn install_sample_fhe_verifier_record(
    state_transaction: &mut StateTransaction<'_, '_>,
    vk_box: iroha_data_model::proof::VerifyingKeyBox,
    version: u32,
    circuit_id: &'static str,
    public_inputs_schema_hash: [u8; 32],
    gas_schedule_id: &'static str,
) -> (iroha_data_model::proof::VerifyingKeyId, [u8; Hash::LENGTH]) {
    let vk_id =
        iroha_data_model::proof::VerifyingKeyId::new(FHE_INPUT_ADMISSION_BACKEND, circuit_id);
    let commitment = crate::zk::hash_vk(&vk_box);
    let mut record = iroha_data_model::proof::VerifyingKeyRecord::new_with_owner(
        version,
        circuit_id,
        None,
        "soracloud",
        BackendTag::Stark,
        "goldilocks",
        public_inputs_schema_hash,
        commitment,
    );
    record.vk_len = u32::try_from(vk_box.bytes.len()).expect_value();
    record.status = ConfidentialStatus::Active;
    record.key = Some(vk_box);
    record.gas_schedule_id = Some(gas_schedule_id.into());
    state_transaction
        .world
        .verifying_keys
        .insert(vk_id.clone(), record.clone());
    state_transaction
        .world
        .verifying_keys_by_circuit
        .insert((record.circuit_id, record.version), vk_id.clone());
    (vk_id, commitment)
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
fn install_fhe_public_key_verifier_record(
    state_transaction: &mut StateTransaction<'_, '_>,
    vk_box: iroha_data_model::proof::VerifyingKeyBox,
) -> (iroha_data_model::proof::VerifyingKeyId, [u8; Hash::LENGTH]) {
    install_sample_fhe_verifier_record(
        state_transaction,
        vk_box,
        u32::from(SORACLOUD_FHE_PUBLIC_KEY_PROOF_VERSION_V1),
        SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1,
        soracloud_fhe_public_key_proof_public_inputs_schema_hash_v1(),
        SORACLOUD_FHE_PUBLIC_KEY_PROOF_GAS_SCHEDULE_ID_V1,
    )
}

fn install_fhe_bootstrap_key_verifier_record(
    state_transaction: &mut StateTransaction<'_, '_>,
    vk_box: iroha_data_model::proof::VerifyingKeyBox,
) -> (iroha_data_model::proof::VerifyingKeyId, [u8; Hash::LENGTH]) {
    install_sample_fhe_verifier_record(
        state_transaction,
        vk_box,
        u32::from(SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_VERSION_V1),
        SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
        soracloud_fhe_bootstrap_key_proof_public_inputs_schema_hash_v1(),
        SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_GAS_SCHEDULE_ID_V1,
    )
}

fn sample_fhe_full_bootstrap_material_proof(
    statement_hash: Hash,
    vk_commitment: [u8; Hash::LENGTH],
) -> SoracloudFheFullBootstrapMaterialProofV1 {
    sample_fhe_full_bootstrap_material_proof_with_open_envelope(
        statement_hash,
        vk_commitment,
        vec![0xC5; 32],
    )
}

fn sample_fhe_full_bootstrap_material_proof_with_open_envelope(
    statement_hash: Hash,
    vk_commitment: [u8; Hash::LENGTH],
    envelope_bytes: Vec<u8>,
) -> SoracloudFheFullBootstrapMaterialProofV1 {
    SoracloudFheFullBootstrapMaterialProofV1 {
        schema_version: SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_VERSION_V1,
        statement_hash,
        proof: sample_open_proof_attachment(
            statement_hash,
            vk_commitment,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
            envelope_bytes,
        ),
    }
}

#[cfg(feature = "zk-stark")]
fn sample_full_bootstrap_material_binding_air_proof(
    statement_hash: Hash,
    vk_box: &iroha_data_model::proof::VerifyingKeyBox,
) -> SoracloudFheFullBootstrapMaterialProofV1 {
    let proof_box = crate::zk::prove_stark_fri_open_verify_envelope(
        FHE_INPUT_ADMISSION_BACKEND,
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
        vk_box,
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
        vec![vec![<[u8; Hash::LENGTH]>::from(statement_hash)]],
    )
    .expect_value();
    let proof = SoracloudFheFullBootstrapMaterialProofV1 {
        schema_version: SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_VERSION_V1,
        statement_hash,
        proof: finalize_soracloud_fhe_full_bootstrap_stark_proof_attachment_v1(
            proof_box,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
            &FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_ATTACHMENT_CONTEXT,
        )
        .expect_value(),
    };
    proof.validate().expect_value();
    proof
}

#[cfg(feature = "zk-stark")]
fn sample_full_bootstrap_material_bfv_native_air_proof(
    statement_hash: Hash,
    vk_commitment: [u8; Hash::LENGTH],
    native: &crate::zk_stark::StarkVerifyEnvelopeV1,
) -> SoracloudFheFullBootstrapMaterialProofV1 {
    sample_fhe_full_bootstrap_material_proof_with_open_envelope(
        statement_hash,
        vk_commitment,
        norito::to_bytes(native).expect_value(),
    )
}

fn sample_fhe_full_bootstrap_material_vk_box() -> iroha_data_model::proof::VerifyingKeyBox {
    iroha_data_model::proof::VerifyingKeyBox::new(
        FHE_INPUT_ADMISSION_BACKEND.into(),
        b"sample-soracloud-full-bootstrap-material-proof-vk".to_vec(),
    )
}

#[cfg(feature = "zk-stark")]
fn sample_fhe_full_bootstrap_material_stark_vk_box() -> iroha_data_model::proof::VerifyingKeyBox {
    sample_fhe_input_admission_vk_box_for_circuit(
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
    )
}

#[cfg(feature = "zk-stark")]
fn sample_full_bootstrap_material_proof_input_material()
-> BfvFullBootstrapMaterialProofInputMaterialV1 {
    let params = ram_lfe_bfv_parameters_v1();
    let mut evaluation_keys = sample_bfv_evaluation_key_bundle();
    let (material, artifacts) = sample_full_bootstrap_material_and_artifacts(&params);
    let transcript = sample_full_bootstrap_bfv_refresh_transcript();
    install_full_bootstrap_material(
        &mut evaluation_keys,
        &params,
        &transcript.public_key,
        material,
    );
    bfv_full_bootstrap_material_proof_input_material_v1(
        &params,
        &transcript.public_key,
        &evaluation_keys,
        &artifacts,
    )
    .expect_value()
}

fn sample_fhe_full_bootstrap_execution_proof(
    statement_hash: Hash,
    vk_commitment: [u8; Hash::LENGTH],
) -> SoracloudFheFullBootstrapExecutionProofV1 {
    SoracloudFheFullBootstrapExecutionProofV1 {
        schema_version: SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_VERSION_V1,
        statement_hash,
        proof: sample_open_proof_attachment(
            statement_hash,
            vk_commitment,
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
            vec![0xD5; 32],
        ),
    }
}

#[cfg(feature = "zk-stark")]
fn sample_fhe_full_bootstrap_execution_vk_box() -> iroha_data_model::proof::VerifyingKeyBox {
    let vk_payload = crate::zk_stark::StarkFriVerifyingKeyV1 {
        version: iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_PROOF_KEY_MATERIAL_VERSION_V1,
        circuit_id: SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1.to_owned(),
        n_log2: iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_N_LOG2_V1,
        blowup_log2: iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_BLOWUP_LOG2_V1,
        fold_arity: iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_FOLD_ARITY_V1,
        queries: crate::zk_stark::STARK_FRI_CONSENSUS_MIN_QUERIES,
        merkle_arity: iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_MERKLE_ARITY_V1,
        hash_fn: iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_HASH_SHA256_V1,
    };
    iroha_data_model::proof::VerifyingKeyBox::new(
        FHE_INPUT_ADMISSION_BACKEND.into(),
        norito::to_bytes(&vk_payload).expect_value(),
    )
}

#[cfg(feature = "zk-stark")]
fn sample_fhe_full_bootstrap_execution_native_vk_box() -> iroha_data_model::proof::VerifyingKeyBox {
    iroha_data_model::proof::VerifyingKeyBox::new(
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_PROOF_BACKEND_V1.to_owned(),
        iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_native_stark_fri_verifier_key_payload_v1(
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
        )
        .expect_value(),
    )
}

#[cfg(feature = "zk-stark")]
fn sample_full_bootstrap_native_verifier_payload_for_vk(
    vk_box: &iroha_data_model::proof::VerifyingKeyBox,
) -> Vec<u8> {
    if norito::decode_from_bytes::<
        iroha_crypto::fhe_bfv::BfvFullBootstrapNativeStarkFriVerifyingKeyPayloadV1,
    >(&vk_box.bytes)
    .is_ok()
    {
        return vk_box.bytes.clone();
    }
    let payload: crate::zk_stark::StarkFriVerifyingKeyV1 =
        norito::decode_from_bytes(&vk_box.bytes).expect_value();
    assert_eq!(
        payload.version,
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_PROOF_KEY_MATERIAL_VERSION_V1
    );
    assert_eq!(
        payload.n_log2,
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_N_LOG2_V1
    );
    assert_eq!(
        payload.blowup_log2,
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_BLOWUP_LOG2_V1
    );
    assert_eq!(
        payload.fold_arity,
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_FOLD_ARITY_V1
    );
    assert_eq!(
        payload.queries,
        crate::zk_stark::STARK_FRI_CONSENSUS_MIN_QUERIES
    );
    assert_eq!(
        payload.merkle_arity,
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_MERKLE_ARITY_V1
    );
    assert_eq!(
        payload.hash_fn,
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_HASH_SHA256_V1
    );
    iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_native_stark_fri_verifier_key_payload_v1(
        &payload.circuit_id,
    )
    .expect_value()
}

#[cfg(feature = "zk-stark")]
fn sample_full_bootstrap_native_verifier_material_for_core_vk(
    vk_box: &iroha_data_model::proof::VerifyingKeyBox,
) -> Vec<u8> {
    let native_payload = sample_full_bootstrap_native_verifier_payload_for_vk(vk_box);
    let payload: iroha_crypto::fhe_bfv::BfvFullBootstrapNativeStarkFriVerifyingKeyPayloadV1 =
        norito::decode_from_bytes(&native_payload).expect_value();
    iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_native_stark_fri_verifier_key_material_from_payload_v1(
        &payload.circuit_id,
        &native_payload,
    )
    .expect_value()
}

fn install_fhe_full_bootstrap_material_verifier_record(
    state_transaction: &mut StateTransaction<'_, '_>,
    vk_box: iroha_data_model::proof::VerifyingKeyBox,
) -> (iroha_data_model::proof::VerifyingKeyId, [u8; Hash::LENGTH]) {
    install_sample_fhe_verifier_record(
        state_transaction,
        vk_box,
        u32::from(SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_VERSION_V1),
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
        soracloud_fhe_full_bootstrap_material_proof_public_inputs_schema_hash_v1(),
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_GAS_SCHEDULE_ID_V1,
    )
}

fn install_fhe_full_bootstrap_execution_verifier_record(
    state_transaction: &mut StateTransaction<'_, '_>,
    vk_box: iroha_data_model::proof::VerifyingKeyBox,
) -> (iroha_data_model::proof::VerifyingKeyId, [u8; Hash::LENGTH]) {
    install_sample_fhe_verifier_record(
        state_transaction,
        vk_box,
        u32::from(SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_VERSION_V1),
        SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
        soracloud_fhe_full_bootstrap_execution_proof_public_inputs_schema_hash_v1(),
        SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_GAS_SCHEDULE_ID_V1,
    )
}

struct FullBootstrapExecutionFixture {
    params: BfvParameters,
    evaluation_keys: BfvEvaluationKeyBundle,
    transcript: BfvEvaluationKeyRefreshTranscriptV1,
    artifacts: BfvFullBootstrapCircuitArtifactBundleV1,
    job: FheJobSpecV1,
    input: BfvIdentifierCiphertext,
    output: BfvIdentifierCiphertext,
    input_bound: u128,
    output_bound: u128,
}

type FullBootstrapExecutionFixtureTuple = (
    BfvParameters,
    BfvEvaluationKeyBundle,
    BfvEvaluationKeyRefreshTranscriptV1,
    BfvFullBootstrapCircuitArtifactBundleV1,
    FheJobSpecV1,
    BfvIdentifierCiphertext,
    BfvIdentifierCiphertext,
    u128,
    u128,
);

impl FullBootstrapExecutionFixture {
    fn new() -> Self {
        let params = ram_lfe_bfv_parameters_v1();
        let mut evaluation_keys = sample_bfv_evaluation_key_bundle();
        let (material, artifacts) = sample_full_bootstrap_material_and_artifacts(&params);
        let transcript = sample_full_bootstrap_bfv_refresh_transcript();
        install_full_bootstrap_material(
            &mut evaluation_keys,
            &params,
            &transcript.public_key,
            material.clone(),
        );
        add_full_bootstrap_blind_rotation_galois_keys(
            &mut evaluation_keys,
            &params,
            &material,
            &artifacts,
        );
        let mut job = sample_fhe_job(Vec::new());
        job.operation = FheJobOperationV1::Bootstrap;
        job.bootstrap_count = 1;
        let input = sample_fhe_envelope(b"abc", b"soracloud-full-bootstrap-execution-proof-input");
        let (output, input_bound, output_bound) = sample_full_bootstrap_execution_output_and_bounds(
            &params,
            &evaluation_keys,
            &artifacts,
            &input,
        );
        Self {
            params,
            evaluation_keys,
            transcript,
            artifacts,
            job,
            input,
            output,
            input_bound,
            output_bound,
        }
    }

    #[cfg(feature = "zk-stark")]
    fn new_with_verifier_key(vk_box: &iroha_data_model::proof::VerifyingKeyBox) -> Self {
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
        ) = sample_full_bootstrap_execution_verification_case_with_verifier_key(vk_box);
        Self {
            params,
            evaluation_keys,
            transcript,
            artifacts,
            job,
            input,
            output,
            input_bound,
            output_bound,
        }
    }

    fn into_tuple(self) -> FullBootstrapExecutionFixtureTuple {
        (
            self.params,
            self.evaluation_keys,
            self.transcript,
            self.artifacts,
            self.job,
            self.input,
            self.output,
            self.input_bound,
            self.output_bound,
        )
    }

    fn proofs(
        &self,
        vk_commitment: [u8; Hash::LENGTH],
    ) -> Vec<SoracloudFheFullBootstrapExecutionProofV1> {
        sample_full_bootstrap_execution_proofs_for_claims(
            &self.params,
            &self.evaluation_keys,
            &self.transcript,
            &self.artifacts,
            &self.input,
            &self.output,
            self.input_bound,
            self.output_bound,
            vk_commitment,
        )
    }

    fn governed_verifier_key(
        &self,
    ) -> Result<iroha_data_model::proof::VerifyingKeyBox, InstructionExecutionError> {
        governed_full_bootstrap_execution_verifier_key(
            &self.params,
            &self.evaluation_keys,
            &self.artifacts,
        )
    }

    fn install_governed_verifier_record(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> (iroha_data_model::proof::VerifyingKeyId, [u8; Hash::LENGTH]) {
        install_fhe_full_bootstrap_execution_verifier_record(
            state_transaction,
            self.governed_verifier_key().expect_value(),
        )
    }

    fn verify(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
        proofs: &[SoracloudFheFullBootstrapExecutionProofV1],
    ) -> Result<(), InstructionExecutionError> {
        self.verify_with_bound_mode(
            state_transaction,
            BfvCiphertextBoundModeV1::ExactResidualMultiple,
            proofs,
        )
    }

    fn verify_with_bound_mode(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
        bound_mode: BfvCiphertextBoundModeV1,
        proofs: &[SoracloudFheFullBootstrapExecutionProofV1],
    ) -> Result<(), InstructionExecutionError> {
        verify_soracloud_fhe_full_bootstrap_execution_proofs(
            state_transaction,
            &self.params,
            &self.evaluation_keys,
            &self.transcript,
            &self.job,
            std::slice::from_ref(&self.input),
            &[self.input_bound],
            &self.output,
            Some(self.output_bound),
            bound_mode,
            Some(&self.artifacts),
            proofs,
        )
    }
}

#[cfg(feature = "zk-stark")]
impl FullBootstrapExecutionFixture {
    fn proof_input_material(&self) -> BfvFullBootstrapExecutionProofInputMaterialV1 {
        sample_full_bootstrap_execution_proof_input_material(
            &self.params,
            &self.evaluation_keys,
            &self.transcript,
            &self.artifacts,
            &self.input,
            &self.output,
            self.input_bound,
            self.output_bound,
        )
    }

    fn prover_input_material(&self) -> BfvFullBootstrapExecutionProverInputMaterialV1 {
        sample_full_bootstrap_execution_prover_input_material(
            &self.params,
            &self.evaluation_keys,
            &self.transcript,
            &self.artifacts,
            &self.input,
            &self.output,
            self.input_bound,
            self.output_bound,
        )
    }

    fn prove_from_prover_input(
        &self,
        prover_input: &BfvFullBootstrapExecutionProverInputMaterialV1,
        vk_box: &iroha_data_model::proof::VerifyingKeyBox,
    ) -> Result<SoracloudFheFullBootstrapExecutionProofV1, InstructionExecutionError> {
        self.prove_from_prover_input_and_materials(
            &self.evaluation_keys,
            &self.artifacts,
            prover_input,
            vk_box,
        )
    }

    fn prove_from_prover_input_and_materials(
        &self,
        evaluation_keys: &BfvEvaluationKeyBundle,
        artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
        prover_input: &BfvFullBootstrapExecutionProverInputMaterialV1,
        vk_box: &iroha_data_model::proof::VerifyingKeyBox,
    ) -> Result<SoracloudFheFullBootstrapExecutionProofV1, InstructionExecutionError> {
        prove_soracloud_fhe_full_bootstrap_execution_proof_from_prover_input_material_v1(
            &self.params,
            evaluation_keys,
            artifacts,
            prover_input,
            vk_box,
        )
    }

    fn release_proofs(
        &self,
        vk_box: &iroha_data_model::proof::VerifyingKeyBox,
    ) -> Vec<SoracloudFheFullBootstrapExecutionProofV1> {
        self.try_release_proofs(vk_box).expect_value()
    }

    fn try_release_proofs(
        &self,
        vk_box: &iroha_data_model::proof::VerifyingKeyBox,
    ) -> Result<Vec<SoracloudFheFullBootstrapExecutionProofV1>, InstructionExecutionError> {
        self.try_release_proofs_with(&self.evaluation_keys, &self.artifacts, &self.output, vk_box)
    }

    fn try_release_proofs_with(
        &self,
        evaluation_keys: &BfvEvaluationKeyBundle,
        artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
        output: &BfvIdentifierCiphertext,
        vk_box: &iroha_data_model::proof::VerifyingKeyBox,
    ) -> Result<Vec<SoracloudFheFullBootstrapExecutionProofV1>, InstructionExecutionError> {
        prove_soracloud_fhe_full_bootstrap_execution_proofs_for_claims_v1(
            &self.params,
            evaluation_keys,
            &self.transcript,
            artifacts,
            &self.input,
            output,
            BfvCiphertextBoundModeV1::ExactResidualMultiple,
            self.input_bound,
            self.output_bound,
            vk_box,
        )
    }

    fn binding_air_proofs(
        &self,
        vk_box: &iroha_data_model::proof::VerifyingKeyBox,
    ) -> Vec<SoracloudFheFullBootstrapExecutionProofV1> {
        sample_full_bootstrap_execution_binding_air_proofs_for_claims(
            &self.params,
            &self.evaluation_keys,
            &self.transcript,
            &self.artifacts,
            &self.input,
            &self.output,
            self.input_bound,
            self.output_bound,
            vk_box,
        )
    }

    fn install_governed_verifier(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
        expected: &iroha_data_model::proof::VerifyingKeyBox,
    ) -> [u8; Hash::LENGTH] {
        let governed = self.governed_verifier_key().expect_value();
        assert_eq!(&governed, expected);
        install_fhe_full_bootstrap_execution_verifier_record(state_transaction, governed).1
    }

    fn enable_proof_quotas(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
        proofs: &[SoracloudFheFullBootstrapExecutionProofV1],
    ) {
        let proof_lengths = proofs
            .iter()
            .map(|proof| proof.proof.proof.bytes.len())
            .collect::<Vec<_>>();
        enable_stark_sample_proof_quotas(state_transaction, &proof_lengths);
    }
}

fn sample_full_bootstrap_execution_verification_case() -> FullBootstrapExecutionFixtureTuple {
    FullBootstrapExecutionFixture::new().into_tuple()
}

#[cfg(feature = "zk-stark")]
#[allow(clippy::type_complexity)]
fn sample_full_bootstrap_execution_verification_case_with_verifier_key(
    vk_box: &iroha_data_model::proof::VerifyingKeyBox,
) -> (
    BfvParameters,
    BfvEvaluationKeyBundle,
    BfvEvaluationKeyRefreshTranscriptV1,
    BfvFullBootstrapCircuitArtifactBundleV1,
    FheJobSpecV1,
    BfvIdentifierCiphertext,
    BfvIdentifierCiphertext,
    u128,
    u128,
) {
    let params = ram_lfe_bfv_parameters_v1();
    let mut evaluation_keys = sample_bfv_evaluation_key_bundle();
    let canonical_vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let (secret_key, _public_key, _relinearization_key) =
        keygen_from_seed(&params, b"soracloud-fhe-test-keygen").expect_value();
    let prover_key_material = encode_bfv_full_bootstrap_native_stark_fri_prover_key_material_v1(
        SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
    )
    .expect_value();
    let verifier_key_material =
        sample_full_bootstrap_native_verifier_material_for_core_vk(&canonical_vk_box);
    let mut artifacts = sample_full_bootstrap_circuit_artifacts_for_secret_and_proof_keys(
        &params,
        &secret_key,
        &prover_key_material,
        &verifier_key_material,
    );
    let material = sample_full_bootstrap_material_for_artifacts(&params, &artifacts);
    let transcript = sample_full_bootstrap_bfv_refresh_transcript();
    install_full_bootstrap_material(
        &mut evaluation_keys,
        &params,
        &transcript.public_key,
        material.clone(),
    );
    add_full_bootstrap_blind_rotation_galois_keys(
        &mut evaluation_keys,
        &params,
        &material,
        &artifacts,
    );
    let mut job = sample_fhe_job(Vec::new());
    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 1;
    let input = sample_fhe_envelope(b"abc", b"soracloud-full-bootstrap-execution-proof-input");
    let (output, input_bound, output_bound) = sample_full_bootstrap_execution_output_and_bounds(
        &params,
        &evaluation_keys,
        &artifacts,
        &input,
    );
    if vk_box != &canonical_vk_box {
        retarget_sample_full_bootstrap_verifier_key_artifact(&mut artifacts, vk_box);
    }
    (
        params,
        evaluation_keys,
        transcript,
        artifacts,
        job,
        input,
        output,
        input_bound,
        output_bound,
    )
}

#[cfg(feature = "zk-stark")]
fn retarget_sample_full_bootstrap_verifier_key_artifact(
    artifacts: &mut BfvFullBootstrapCircuitArtifactBundleV1,
    vk_box: &iroha_data_model::proof::VerifyingKeyBox,
) {
    use sha2::{Digest as _, Sha256};

    let mut artifact: iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactPayloadV1 =
        norito::decode_from_bytes(&artifacts.verifier_key).expect_value();
    let mut key: iroha_crypto::fhe_bfv::BfvFullBootstrapProofKeyV1 =
        norito::decode_from_bytes(&artifact.payload).expect_value();
    let mut material_envelope: iroha_crypto::fhe_bfv::BfvFullBootstrapProofKeyMaterialEnvelopeV1 =
        norito::decode_from_bytes(&key.key_material).expect_value();
    let mut native_material: iroha_crypto::fhe_bfv::BfvFullBootstrapNativeProofKeyMaterialV1 =
        norito::decode_from_bytes(&material_envelope.native_key_material).expect_value();
    native_material.native_payload = vk_box.bytes.clone();
    native_material
        .native_payload_digest
        .copy_from_slice(&Sha256::digest(&native_material.native_payload));
    material_envelope.native_key_material = norito::to_bytes(&native_material).expect_value();
    key.key_material = norito::to_bytes(&material_envelope).expect_value();
    artifact.payload = norito::to_bytes(&key).expect_value();
    artifacts.verifier_key = norito::to_bytes(&artifact).expect_value();
}

#[cfg(feature = "zk-stark")]
#[allow(clippy::too_many_arguments)]
fn sample_full_bootstrap_execution_proof_input_material(
    params: &BfvParameters,
    evaluation_keys: &BfvEvaluationKeyBundle,
    transcript: &BfvEvaluationKeyRefreshTranscriptV1,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
    input: &BfvIdentifierCiphertext,
    output: &BfvIdentifierCiphertext,
    input_bound: u128,
    output_bound: u128,
) -> BfvFullBootstrapExecutionProofInputMaterialV1 {
    let bootstrap_key = evaluation_keys.bootstrap_key.as_ref().expect_value();
    let claim = bfv_full_bootstrap_execution_proof_claim_with_witness_digest_v1(
        params,
        bootstrap_key,
        artifacts,
        &evaluation_keys.galois_keys,
        0,
        input.slots.first().expect_value().clone(),
        output.slots.first().expect_value().clone(),
        BfvFullBootstrapExecutionProofBoundModeV1::ExactResidualMultiple,
        input_bound,
        output_bound,
    )
    .expect_value();
    let witness_material = bfv_full_bootstrap_execution_witness_digest_material_v1(
        params,
        bootstrap_key,
        artifacts,
        &evaluation_keys.galois_keys,
        &claim,
    )
    .expect_value();
    bfv_full_bootstrap_execution_proof_input_material_v1(&transcript.public_key, &witness_material)
        .expect_value()
}

#[cfg(feature = "zk-stark")]
#[allow(clippy::too_many_arguments)]
fn sample_full_bootstrap_execution_prover_input_material(
    params: &BfvParameters,
    evaluation_keys: &BfvEvaluationKeyBundle,
    transcript: &BfvEvaluationKeyRefreshTranscriptV1,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
    input: &BfvIdentifierCiphertext,
    output: &BfvIdentifierCiphertext,
    input_bound: u128,
    output_bound: u128,
) -> BfvFullBootstrapExecutionProverInputMaterialV1 {
    let proof_input_material = sample_full_bootstrap_execution_proof_input_material(
        params,
        evaluation_keys,
        transcript,
        artifacts,
        input,
        output,
        input_bound,
        output_bound,
    );
    let bootstrap_key = evaluation_keys.bootstrap_key.as_ref().expect_value();
    let full_bootstrap_material = bootstrap_key
        .full_bootstrap_material
        .as_ref()
        .expect_value();
    let prover_key = decode_bfv_full_bootstrap_proof_key_artifact_v1(
        params,
        full_bootstrap_material,
        BfvFullBootstrapCircuitArtifactRoleV1::ProverKey,
        &artifacts.prover_key,
    )
    .expect_value();
    let verifier_key = decode_bfv_full_bootstrap_proof_key_artifact_v1(
        params,
        full_bootstrap_material,
        BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
        &artifacts.verifier_key,
    )
    .expect_value();
    bfv_full_bootstrap_execution_prover_input_material_v1(
        &proof_input_material,
        &prover_key,
        &verifier_key,
    )
    .expect_value()
}

#[cfg(feature = "zk-stark")]
fn sample_full_bootstrap_release_audit_report_bytes_for_artifacts(
    params: &BfvParameters,
    material: &iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitMaterialV1,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
) -> Vec<u8> {
    let (report_bytes, _) =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_report_and_archive_bytes_for_artifacts_v1(
            params,
            material,
            artifacts,
        )
        .expect_value();
    report_bytes
}

#[cfg(feature = "zk-stark")]
fn sample_full_bootstrap_release_audit_archive_bytes_for_artifacts(
    params: &BfvParameters,
    material: &iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitMaterialV1,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
) -> Vec<u8> {
    let (_, archive_bytes) =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_report_and_archive_bytes_for_artifacts_v1(
            params,
            material,
            artifacts,
        )
        .expect_value();
    archive_bytes
}

#[cfg(feature = "zk-stark")]
fn copied_full_bootstrap_release_audit_body_from_valid_artifacts(
    report_bytes: &[u8],
    archive_bytes: &[u8],
) -> Vec<u8> {
    let report_body = report_bytes
        .strip_prefix(iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1)
        .expect_value();
    let archive_body = archive_bytes
        .strip_prefix(iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1)
        .expect_value();
    let mut seen_labels = std::collections::BTreeSet::new();
    let mut copied_body =
        b"copied-full-bootstrap-release-audit-report-and-archive-body-shared-evidence".to_vec();
    for field in report_body
        .split(|byte| *byte == b';')
        .chain(archive_body.split(|byte| *byte == b';'))
    {
        let start = field
            .iter()
            .position(|byte| !byte.is_ascii_whitespace())
            .unwrap_or(field.len());
        let end = field
            .iter()
            .rposition(|byte| !byte.is_ascii_whitespace())
            .map_or(start, |index| index + 1);
        let trimmed = &field[start..end];
        let Some(label_end) = trimmed.iter().position(|byte| *byte == b'=') else {
            continue;
        };
        let label_key = trimmed[..label_end]
            .iter()
            .map(u8::to_ascii_lowercase)
            .collect::<Vec<_>>();
        if !label_key.is_empty() && seen_labels.insert(label_key) {
            copied_body.extend_from_slice(b"; ");
            copied_body.extend_from_slice(trimmed);
        }
    }
    copied_body
}

#[cfg(feature = "zk-stark")]
fn sample_full_bootstrap_release_audit_package(
    params: &BfvParameters,
    evaluation_keys: &BfvEvaluationKeyBundle,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
    reviewer_key_pair: &KeyPair,
) -> iroha_crypto::fhe_bfv::BfvFullBootstrapReleaseAuditPackageV1 {
    sample_full_bootstrap_release_audit_package_and_digest(
        params,
        evaluation_keys,
        artifacts,
        reviewer_key_pair,
    )
    .0
}

fn sample_full_bootstrap_release_audit_package_and_digest(
    params: &BfvParameters,
    evaluation_keys: &BfvEvaluationKeyBundle,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
    reviewer_key_pair: &KeyPair,
) -> (
    iroha_crypto::fhe_bfv::BfvFullBootstrapReleaseAuditPackageV1,
    Hash,
) {
    let material = evaluation_keys
        .bootstrap_key
        .as_ref()
        .expect_value()
        .full_bootstrap_material
        .as_ref()
        .expect_value();
    let (generated_report_bytes, generated_archive_bytes) =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_report_and_archive_bytes_for_artifacts_v1(
            params,
            material,
            artifacts,
        )
        .expect_value();
    let generated_report_body = generated_report_bytes
        .strip_prefix(iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1)
        .expect_value();
    let generated_archive_body = generated_archive_bytes
        .strip_prefix(iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1)
        .expect_value();
    let report_suffix = generated_report_body
        .strip_prefix(b"machine-generated BFV full-bootstrap release audit report inventory v1")
        .expect_value();
    let archive_suffix = generated_archive_body
        .strip_prefix(b"machine-generated BFV full-bootstrap release evidence archive inventory v1")
        .expect_value();
    let report_body = [
        b"external-review-approved: reviewer-id=sora-zk-audit-wg-2026 independent BFV full-bootstrap release audit report v1"
            .as_slice(),
        report_suffix,
    ]
    .concat();
    let archive_body = [
        b"external-review-evidence-archive: reviewer-id=sora-zk-audit-wg-2026 independent BFV full-bootstrap prover verifier evidence v1"
            .as_slice(),
        archive_suffix,
    ]
    .concat();
    let report_bytes =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_report_bytes_v1(&report_body)
            .expect_value();
    let archive_bytes =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_archive_bytes_v1(&archive_body)
            .expect_value();
    let built = iroha_crypto::fhe_bfv::build_bfv_full_bootstrap_release_audit_package_v1(
        params,
        material,
        artifacts,
        &report_bytes,
        &archive_bytes,
        "sora-zk-audit-wg-2026",
        reviewer_key_pair.private_key(),
    )
    .expect_value();
    (built.package, built.digests.package_digest)
}

#[cfg(feature = "zk-stark")]
struct MaterialAuditFixture {
    params: BfvParameters,
    evaluation_keys: BfvEvaluationKeyBundle,
    artifacts: BfvFullBootstrapCircuitArtifactBundleV1,
    transcript: BfvEvaluationKeyRefreshTranscriptV1,
    verifier_key: iroha_data_model::proof::VerifyingKeyBox,
    reviewer_key_pair: KeyPair,
    package: iroha_crypto::fhe_bfv::BfvFullBootstrapReleaseAuditPackageV1,
    package_digest: Hash,
}

#[cfg(feature = "zk-stark")]
impl MaterialAuditFixture {
    #[track_caller]
    fn new() -> Self {
        let params = ram_lfe_bfv_parameters_v1();
        let mut evaluation_keys = sample_bfv_evaluation_key_bundle();
        let (material, artifacts) = sample_full_bootstrap_material_and_artifacts(&params);
        let transcript = sample_full_bootstrap_bfv_refresh_transcript();
        install_full_bootstrap_material(
            &mut evaluation_keys,
            &params,
            &transcript.public_key,
            material,
        );
        let verifier_key = sample_fhe_full_bootstrap_material_stark_vk_box();
        let reviewer_key_pair = checked_keypair();
        let (package, package_digest) = sample_full_bootstrap_release_audit_package_and_digest(
            &params,
            &evaluation_keys,
            &artifacts,
            &reviewer_key_pair,
        );
        Self {
            params,
            evaluation_keys,
            artifacts,
            transcript,
            verifier_key,
            reviewer_key_pair,
            package,
            package_digest,
        }
    }

    fn proof_case(&self) -> MaterialAuditProofCase<'_> {
        MaterialAuditProofCase {
            params: &self.params,
            evaluation_keys: &self.evaluation_keys,
            artifacts: &self.artifacts,
            transcript: &self.transcript,
            verifier_key: &self.verifier_key,
            package: &self.package,
            package_digest: self.package_digest,
            reviewer_id: "sora-zk-audit-wg-2026",
            reviewer_public_key: self.reviewer_key_pair.public_key(),
        }
    }
}

#[cfg(feature = "zk-stark")]
#[derive(Clone, Copy)]
struct MaterialAuditProofCase<'a> {
    params: &'a BfvParameters,
    evaluation_keys: &'a BfvEvaluationKeyBundle,
    artifacts: &'a BfvFullBootstrapCircuitArtifactBundleV1,
    transcript: &'a BfvEvaluationKeyRefreshTranscriptV1,
    verifier_key: &'a iroha_data_model::proof::VerifyingKeyBox,
    package: &'a iroha_crypto::fhe_bfv::BfvFullBootstrapReleaseAuditPackageV1,
    package_digest: Hash,
    reviewer_id: &'a str,
    reviewer_public_key: &'a iroha_crypto::PublicKey,
}

#[cfg(feature = "zk-stark")]
impl MaterialAuditProofCase<'_> {
    #[track_caller]
    fn assert_rejected(self, expected_messages: &[&str]) {
        let error =
            prove_soracloud_fhe_full_bootstrap_material_proof_for_evaluation_keys_with_release_audit_v1(
                self.params,
                self.evaluation_keys,
                self.artifacts,
                self.transcript,
                self.verifier_key,
                self.package,
                self.package_digest,
                self.reviewer_id,
                self.reviewer_public_key,
            )
            .expect_error();
        for expected in expected_messages {
            assert_invalid_parameter_contains(error.clone(), expected);
        }
    }
}

#[cfg(feature = "zk-stark")]
struct ExecutionAuditFixture {
    execution: FullBootstrapExecutionFixture,
    verifier_key: iroha_data_model::proof::VerifyingKeyBox,
    reviewer_key_pair: KeyPair,
    package: iroha_crypto::fhe_bfv::BfvFullBootstrapReleaseAuditPackageV1,
    package_digest: Hash,
}

#[cfg(feature = "zk-stark")]
impl ExecutionAuditFixture {
    #[track_caller]
    fn new() -> Self {
        let verifier_key = sample_fhe_full_bootstrap_execution_vk_box();
        let execution = FullBootstrapExecutionFixture::new_with_verifier_key(&verifier_key);
        let reviewer_key_pair = checked_keypair();
        let (package, package_digest) = sample_full_bootstrap_release_audit_package_and_digest(
            &execution.params,
            &execution.evaluation_keys,
            &execution.artifacts,
            &reviewer_key_pair,
        );
        Self {
            execution,
            verifier_key,
            reviewer_key_pair,
            package,
            package_digest,
        }
    }

    fn proof_case(&self) -> ExecutionAuditProofCase<'_> {
        ExecutionAuditProofCase {
            params: &self.execution.params,
            evaluation_keys: &self.execution.evaluation_keys,
            transcript: &self.execution.transcript,
            artifacts: &self.execution.artifacts,
            input: &self.execution.input,
            output: &self.execution.output,
            bound_mode: BfvCiphertextBoundModeV1::ExactResidualMultiple,
            input_bound: self.execution.input_bound,
            output_bound: self.execution.output_bound,
            verifier_key: &self.verifier_key,
            package: &self.package,
            package_digest: self.package_digest,
            reviewer_id: "sora-zk-audit-wg-2026",
            reviewer_public_key: self.reviewer_key_pair.public_key(),
        }
    }
}

#[cfg(feature = "zk-stark")]
#[derive(Clone, Copy)]
struct ExecutionAuditProofCase<'a> {
    params: &'a BfvParameters,
    evaluation_keys: &'a BfvEvaluationKeyBundle,
    transcript: &'a BfvEvaluationKeyRefreshTranscriptV1,
    artifacts: &'a BfvFullBootstrapCircuitArtifactBundleV1,
    input: &'a BfvIdentifierCiphertext,
    output: &'a BfvIdentifierCiphertext,
    bound_mode: BfvCiphertextBoundModeV1,
    input_bound: u128,
    output_bound: u128,
    verifier_key: &'a iroha_data_model::proof::VerifyingKeyBox,
    package: &'a iroha_crypto::fhe_bfv::BfvFullBootstrapReleaseAuditPackageV1,
    package_digest: Hash,
    reviewer_id: &'a str,
    reviewer_public_key: &'a iroha_crypto::PublicKey,
}

#[cfg(feature = "zk-stark")]
impl ExecutionAuditProofCase<'_> {
    #[track_caller]
    fn assert_rejected(self, expected_messages: &[&str]) {
        let error =
            prove_soracloud_fhe_full_bootstrap_execution_proofs_for_claims_with_release_audit_v1(
                self.params,
                self.evaluation_keys,
                self.transcript,
                self.artifacts,
                self.input,
                self.output,
                self.bound_mode,
                self.input_bound,
                self.output_bound,
                self.verifier_key,
                self.package,
                self.package_digest,
                self.reviewer_id,
                self.reviewer_public_key,
            )
            .expect_error();
        for expected in expected_messages {
            assert_invalid_parameter_contains(error.clone(), expected);
        }
    }
}

fn release_audit_package_digest_alias_cases(
    package: &iroha_crypto::fhe_bfv::BfvFullBootstrapReleaseAuditPackageV1,
) -> Vec<(Hash, &'static str)> {
    let payload = &package.record.signoff.payload;
    vec![
        (package.record_digest, "distinct from package record digest"),
        (
            package.manifest_digest,
            "distinct from package manifest digest",
        ),
        (
            payload.release_audit_evidence_digest,
            "distinct from signed release evidence digest",
        ),
        (
            payload.centered_scale_round_source_chain_digest,
            "distinct from signed centered scale-round source-chain digest",
        ),
        (
            payload.artifact_bundle_digest,
            "distinct from signed artifact bundle digest",
        ),
        (
            payload.evaluator_artifact_set_digest,
            "distinct from signed evaluator artifact set digest",
        ),
        (
            payload.proof_key_pair_commitment,
            "distinct from signed proof-key pair commitment",
        ),
        (
            payload.prover_key_digest,
            "distinct from signed prover-key digest",
        ),
        (
            payload.verifier_key_digest,
            "distinct from signed verifier-key digest",
        ),
        (
            payload.prover_native_payload_digest,
            "distinct from signed prover native payload digest",
        ),
        (
            payload.verifier_native_payload_digest,
            "distinct from signed verifier native payload digest",
        ),
        (
            payload.native_circuit_fingerprint,
            "distinct from signed native circuit fingerprint",
        ),
        (
            payload.generated_circuit_body_digest,
            "distinct from signed generated circuit body digest",
        ),
        (
            payload.audit_report_digest,
            "distinct from signed audit report digest",
        ),
        (
            payload.audit_evidence_archive_digest,
            "distinct from signed evidence archive digest",
        ),
    ]
}

#[cfg(feature = "zk-stark")]
fn signed_full_bootstrap_release_audit_package_with_artifact_bytes(
    params: &BfvParameters,
    evaluation_keys: &BfvEvaluationKeyBundle,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
    audit_report_bytes: Vec<u8>,
    audit_evidence_archive_bytes: Vec<u8>,
    reviewer_key_pair: &KeyPair,
) -> iroha_crypto::fhe_bfv::BfvFullBootstrapReleaseAuditPackageV1 {
    try_signed_full_bootstrap_release_audit_package_with_artifact_bytes(
        params,
        evaluation_keys,
        artifacts,
        audit_report_bytes,
        audit_evidence_archive_bytes,
        reviewer_key_pair,
    )
    .expect_value()
}

#[cfg(feature = "zk-stark")]
fn try_signed_full_bootstrap_release_audit_package_with_artifact_bytes(
    params: &BfvParameters,
    evaluation_keys: &BfvEvaluationKeyBundle,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
    audit_report_bytes: Vec<u8>,
    audit_evidence_archive_bytes: Vec<u8>,
    reviewer_key_pair: &KeyPair,
) -> Result<
    iroha_crypto::fhe_bfv::BfvFullBootstrapReleaseAuditPackageV1,
    iroha_crypto::fhe_bfv::BfvError,
> {
    let material = evaluation_keys
        .bootstrap_key
        .as_ref()
        .expect_value()
        .full_bootstrap_material
        .as_ref()
        .expect_value();
    let record = match iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_record_v1(
        params,
        material,
        artifacts,
        Hash::new(audit_report_bytes.as_slice()),
        Hash::new(audit_evidence_archive_bytes.as_slice()),
        "sora-zk-audit-wg-2026",
        reviewer_key_pair.private_key(),
    ) {
        Ok(record) => record,
        Err(err) => {
            let err_text = err.to_string();
            let expected_mutated_package_fixture = err_text.contains("must not identify")
                && err_text.contains("audit artifact")
                && !err_text.contains("header-only");
            if !expected_mutated_package_fixture {
                return Err(err);
            }
            let mut package = sample_full_bootstrap_release_audit_package(
                params,
                evaluation_keys,
                artifacts,
                reviewer_key_pair,
            );
            let replace_report = err_text.contains("report digest");
            let replace_archive = err_text.contains("evidence archive digest");
            let replace_both = !replace_report && !replace_archive;
            if replace_report || replace_both {
                package.audit_report_bytes = audit_report_bytes;
            }
            if replace_archive || replace_both {
                package.audit_evidence_archive_bytes = audit_evidence_archive_bytes;
            }
            return Ok(package);
        }
    };
    let record_digest =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_record_digest_v1(&record)?;
    let manifest = iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_manifest_v1(&record)?;
    let manifest_digest =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_manifest_digest_v1(&manifest)?;
    Ok(
        iroha_crypto::fhe_bfv::BfvFullBootstrapReleaseAuditPackageV1 {
            version: iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_PACKAGE_VERSION_V1,
            field_count:
                iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_PACKAGE_FIELD_COUNT_V1,
            record,
            record_digest,
            manifest,
            manifest_digest,
            audit_report_bytes,
            audit_evidence_archive_bytes,
        },
    )
}

fn sample_full_bootstrap_execution_output_and_bounds(
    params: &BfvParameters,
    evaluation_keys: &BfvEvaluationKeyBundle,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
    input: &BfvIdentifierCiphertext,
) -> (BfvIdentifierCiphertext, u128, u128) {
    let bootstrap_key = evaluation_keys.bootstrap_key.as_ref().expect_value();
    let input_bound = bfv_encrypted_zero_refresh_residual_multiple_bound(params).expect_value();
    let reviewer_key_pair = checked_keypair();
    let (release_audit_package, release_audit_package_digest) =
        sample_full_bootstrap_release_audit_package_and_digest(
            params,
            evaluation_keys,
            artifacts,
            &reviewer_key_pair,
        );
    let slots = input
        .slots
        .iter()
        .map(|slot| {
            iroha_crypto::fhe_bfv::full_bootstrap_ciphertext_with_release_audited_artifacts_registered_rns_exact_v1(
                params,
                bootstrap_key,
                artifacts,
                &evaluation_keys.galois_keys,
                slot,
                &release_audit_package,
                release_audit_package_digest,
                "sora-zk-audit-wg-2026",
                reviewer_key_pair.public_key(),
            )
            .expect_value()
        })
        .collect();
    let output_bound = iroha_crypto::fhe_bfv::bfv_full_bootstrap_with_release_audited_artifacts_output_residual_multiple_bound_v1(
        params,
        bootstrap_key,
        artifacts,
        &evaluation_keys.galois_keys,
        input_bound,
        &release_audit_package,
        release_audit_package_digest,
        "sora-zk-audit-wg-2026",
        reviewer_key_pair.public_key(),
    )
    .expect_value();
    (BfvIdentifierCiphertext { slots }, input_bound, output_bound)
}

#[allow(clippy::too_many_arguments)]
fn sample_full_bootstrap_execution_proofs_for_claims(
    params: &BfvParameters,
    evaluation_keys: &BfvEvaluationKeyBundle,
    transcript: &BfvEvaluationKeyRefreshTranscriptV1,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
    input: &BfvIdentifierCiphertext,
    output: &BfvIdentifierCiphertext,
    input_bound: u128,
    output_bound: u128,
    vk_commitment: [u8; Hash::LENGTH],
) -> Vec<SoracloudFheFullBootstrapExecutionProofV1> {
    sample_full_bootstrap_execution_proofs_for_claims_with_bound_mode(
        params,
        evaluation_keys,
        transcript,
        artifacts,
        input,
        output,
        BfvFullBootstrapExecutionProofBoundModeV1::ExactResidualMultiple,
        input_bound,
        output_bound,
        vk_commitment,
    )
}

#[allow(clippy::too_many_arguments)]
fn sample_full_bootstrap_execution_proofs_for_claims_with_bound_mode(
    params: &BfvParameters,
    evaluation_keys: &BfvEvaluationKeyBundle,
    transcript: &BfvEvaluationKeyRefreshTranscriptV1,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
    input: &BfvIdentifierCiphertext,
    output: &BfvIdentifierCiphertext,
    bound_mode: BfvFullBootstrapExecutionProofBoundModeV1,
    input_bound: u128,
    output_bound: u128,
    vk_commitment: [u8; Hash::LENGTH],
) -> Vec<SoracloudFheFullBootstrapExecutionProofV1> {
    let bootstrap_key = evaluation_keys.bootstrap_key.as_ref().expect_value();
    input
        .slots
        .iter()
        .zip(output.slots.iter())
        .enumerate()
        .map(|(slot_index, (input_ciphertext, output_ciphertext))| {
            let claim = bfv_full_bootstrap_execution_proof_claim_with_witness_digest_v1(
                params,
                bootstrap_key,
                artifacts,
                &evaluation_keys.galois_keys,
                u32::try_from(slot_index).expect_value(),
                input_ciphertext.clone(),
                output_ciphertext.clone(),
                bound_mode,
                input_bound,
                output_bound,
            )
            .expect_value();
            let statement_hash =
                bfv_full_bootstrap_execution_proof_statement_digest_with_witness_v1(
                    params,
                    &transcript.public_key,
                    bootstrap_key,
                    artifacts,
                    &evaluation_keys.galois_keys,
                    &claim,
                )
                .expect_value();
            sample_fhe_full_bootstrap_execution_proof(statement_hash, vk_commitment)
        })
        .collect()
}

#[cfg(feature = "zk-stark")]
#[allow(clippy::too_many_arguments)]
fn sample_full_bootstrap_execution_binding_air_proofs_for_claims(
    params: &BfvParameters,
    evaluation_keys: &BfvEvaluationKeyBundle,
    transcript: &BfvEvaluationKeyRefreshTranscriptV1,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
    input: &BfvIdentifierCiphertext,
    output: &BfvIdentifierCiphertext,
    input_bound: u128,
    output_bound: u128,
    vk_box: &iroha_data_model::proof::VerifyingKeyBox,
) -> Vec<SoracloudFheFullBootstrapExecutionProofV1> {
    let bootstrap_key = evaluation_keys.bootstrap_key.as_ref().expect_value();
    input
        .slots
        .iter()
        .zip(output.slots.iter())
        .enumerate()
        .map(|(slot_index, (input_ciphertext, output_ciphertext))| {
            let claim = bfv_full_bootstrap_execution_proof_claim_with_witness_digest_v1(
                params,
                bootstrap_key,
                artifacts,
                &evaluation_keys.galois_keys,
                u32::try_from(slot_index).expect_value(),
                input_ciphertext.clone(),
                output_ciphertext.clone(),
                BfvFullBootstrapExecutionProofBoundModeV1::ExactResidualMultiple,
                input_bound,
                output_bound,
            )
            .expect_value();
            let statement_hash =
                bfv_full_bootstrap_execution_proof_statement_digest_with_witness_v1(
                    params,
                    &transcript.public_key,
                    bootstrap_key,
                    artifacts,
                    &evaluation_keys.galois_keys,
                    &claim,
                )
                .expect_value();
            let proof_box = sample_full_bootstrap_execution_generic_binding_air_proof_box(
                statement_hash,
                vk_box,
            );
            let proof = SoracloudFheFullBootstrapExecutionProofV1 {
                schema_version: SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_VERSION_V1,
                statement_hash,
                proof: finalize_soracloud_fhe_full_bootstrap_stark_proof_attachment_v1(
                    proof_box,
                    SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
                    &FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_ATTACHMENT_CONTEXT,
                )
                .expect_value(),
            };
            proof.validate().expect_value();
            proof
        })
        .collect()
}

#[cfg(feature = "zk-stark")]
fn sample_full_bootstrap_execution_generic_binding_air_proof_box(
    statement_hash: Hash,
    vk_box: &iroha_data_model::proof::VerifyingKeyBox,
) -> iroha_data_model::proof::ProofBox {
    sample_soracloud_fhe_generic_binding_air_proof_box(
        statement_hash,
        vk_box,
        SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
        SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
    )
}

#[cfg(feature = "zk-stark")]
fn sample_full_bootstrap_execution_bfv_native_air_proof(
    statement_hash: Hash,
    native: &crate::zk_stark::StarkVerifyEnvelopeV1,
    vk_box: &iroha_data_model::proof::VerifyingKeyBox,
) -> SoracloudFheFullBootstrapExecutionProofV1 {
    let open = StarkFriOpenProofV1 {
        version: 1,
        public_inputs: vec![vec![<[u8; Hash::LENGTH]>::from(statement_hash)]],
        envelope_bytes: norito::to_bytes(native).expect_value(),
    };
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Stark,
        SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
        crate::zk::hash_vk(vk_box),
        SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_PUBLIC_INPUTS_SCHEMA_V1.to_vec(),
        norito::to_bytes(&open).expect_value(),
    );
    let proof_box = iroha_data_model::proof::ProofBox::new(
        FHE_INPUT_ADMISSION_BACKEND.to_owned(),
        norito::to_bytes(&envelope).expect_value(),
    );
    let proof = SoracloudFheFullBootstrapExecutionProofV1 {
        schema_version: SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_VERSION_V1,
        statement_hash,
        proof: finalize_soracloud_fhe_full_bootstrap_stark_proof_attachment_v1(
            proof_box,
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            &FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_ATTACHMENT_CONTEXT,
        )
        .expect_value(),
    };
    proof.validate().expect_value();
    proof
}

#[cfg(feature = "zk-stark")]
#[derive(Clone, Copy)]
enum NativeAirTamper {
    TranscriptLabel,
    DomainTag,
    MissingAir,
    CircuitId,
    TraceWidth,
    OpeningCount,
    CompositionRoot,
    PublicDigest,
}

#[cfg(feature = "zk-stark")]
fn native_air_tamper_cases() -> [(NativeAirTamper, &'static str); 8] {
    [
        (
            NativeAirTamper::TranscriptLabel,
            "native AIR transcript label mismatch",
        ),
        (NativeAirTamper::DomainTag, "native AIR domain tag mismatch"),
        (NativeAirTamper::MissingAir, "requires native AIR section"),
        (NativeAirTamper::CircuitId, "native AIR circuit id mismatch"),
        (
            NativeAirTamper::TraceWidth,
            "native AIR trace width mismatch",
        ),
        (
            NativeAirTamper::OpeningCount,
            "native AIR opening count mismatch",
        ),
        (
            NativeAirTamper::CompositionRoot,
            "native AIR composition root mismatch",
        ),
        (
            NativeAirTamper::PublicDigest,
            "native AIR public digest mismatch",
        ),
    ]
}

#[cfg(feature = "zk-stark")]
fn full_bootstrap_generic_air_tamper_error(
    tamper: NativeAirTamper,
    generic_binding_error: &'static str,
) -> &'static str {
    match tamper {
        NativeAirTamper::TranscriptLabel => "native BFV AIR transcript label mismatch",
        _ => generic_binding_error,
    }
}

#[cfg(feature = "zk-stark")]
fn full_bootstrap_material_generic_air_tamper_error(
    tamper: NativeAirTamper,
    _generic_binding_error: &'static str,
) -> &'static str {
    match tamper {
        NativeAirTamper::TranscriptLabel => "native material AIR context is required",
        _ => FHE_FULL_BOOTSTRAP_GENERIC_BINDING_AIR_REJECTED,
    }
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
fn full_bootstrap_bfv_native_air_tamper_error(tamper: NativeAirTamper) -> &'static str {
    match tamper {
        NativeAirTamper::TranscriptLabel => "native BFV AIR transcript label mismatch",
        NativeAirTamper::DomainTag => "native BFV AIR domain tag mismatch",
        NativeAirTamper::MissingAir => "requires native BFV AIR section",
        NativeAirTamper::CircuitId => "native BFV AIR circuit id mismatch",
        NativeAirTamper::TraceWidth => "native BFV AIR trace width mismatch",
        NativeAirTamper::OpeningCount => "native BFV AIR opening count mismatch",
        NativeAirTamper::CompositionRoot => "native BFV AIR composition root mismatch",
        NativeAirTamper::PublicDigest => "native BFV AIR public digest mismatch",
    }
}

#[cfg(feature = "zk-stark")]
fn apply_native_air_tamper(
    native: &mut crate::zk_stark::StarkVerifyEnvelopeV1,
    tamper: NativeAirTamper,
) {
    match tamper {
        NativeAirTamper::TranscriptLabel => {
            native.transcript_label = "IROHA-STARK-AIR-DRIFT".to_owned();
        }
        NativeAirTamper::DomainTag => {
            native.params.domain_tag = "a1".repeat(Hash::LENGTH);
        }
        NativeAirTamper::MissingAir => {
            native.proof.air = None;
        }
        NativeAirTamper::CircuitId => {
            native.proof.air.as_mut().expect_value().circuit_id =
                "iroha_fhe_native_air_drift_v1".to_owned();
        }
        NativeAirTamper::TraceWidth => {
            let air = native.proof.air.as_mut().expect_value();
            air.trace_width = air.trace_width.saturating_add(1);
        }
        NativeAirTamper::OpeningCount => {
            native
                .proof
                .air
                .as_mut()
                .expect_value()
                .openings
                .pop()
                .expect_value();
        }
        NativeAirTamper::CompositionRoot => {
            native.proof.air.as_mut().expect_value().composition_root = [0xA6; Hash::LENGTH];
        }
        NativeAirTamper::PublicDigest => {
            native.proof.air.as_mut().expect_value().public_digest = [0xA7; Hash::LENGTH];
        }
    }
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
#[derive(Clone, Copy)]
enum ExecutionNativeAirReplayTamper {
    OpeningRowPathShape,
    OpeningRowPathRoot,
    OpeningFirstFriValue,
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
fn execution_native_air_replay_tamper_cases() -> [(ExecutionNativeAirReplayTamper, &'static str); 3]
{
    [
        (
            ExecutionNativeAirReplayTamper::OpeningRowPathShape,
            "native BFV AIR opening 0 row Merkle path depth mismatch",
        ),
        (
            ExecutionNativeAirReplayTamper::OpeningRowPathRoot,
            "native BFV AIR opening 0 Merkle commitment failed validation",
        ),
        (
            ExecutionNativeAirReplayTamper::OpeningFirstFriValue,
            "native BFV AIR FRI query shape failed validation",
        ),
    ]
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
fn apply_execution_native_air_replay_tamper(
    native: &mut crate::zk_stark::StarkVerifyEnvelopeV1,
    tamper: ExecutionNativeAirReplayTamper,
) {
    match tamper {
        ExecutionNativeAirReplayTamper::OpeningRowPathShape => {
            native
                .proof
                .air
                .as_mut()
                .expect_value()
                .openings
                .first_mut()
                .expect_value()
                .row_path
                .siblings
                .pop()
                .expect_value();
        }
        ExecutionNativeAirReplayTamper::OpeningRowPathRoot => {
            native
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
        }
        ExecutionNativeAirReplayTamper::OpeningFirstFriValue => {
            let first_opening_index = native
                .proof
                .air
                .as_ref()
                .and_then(|air| air.openings.first())
                .map(|opening| opening.index)
                .expect_value();
            let first_decommit = native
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
        }
    }
}

#[cfg(feature = "zk-stark")]
fn mutate_fhe_native_stark_envelope(
    attachment: &mut iroha_data_model::proof::ProofAttachment,
    mutate: impl FnOnce(&mut crate::zk_stark::StarkVerifyEnvelopeV1),
) {
    let mut envelope =
        norito::decode_from_bytes::<OpenVerifyEnvelope>(&attachment.proof.bytes).expect_value();
    let mut open =
        norito::decode_from_bytes::<StarkFriOpenProofV1>(&envelope.proof_bytes).expect_value();
    let mut native =
        norito::decode_from_bytes::<crate::zk_stark::StarkVerifyEnvelopeV1>(&open.envelope_bytes)
            .expect_value();
    mutate(&mut native);
    open.envelope_bytes = norito::to_bytes(&native).expect_value();
    envelope.proof_bytes = norito::to_bytes(&open).expect_value();
    attachment.proof.bytes = norito::to_bytes(&envelope).expect_value();
    attachment.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(
        &attachment.proof.bytes,
    )));
}

#[cfg(feature = "zk-stark")]
fn mutate_full_bootstrap_execution_native_stark_envelope(
    proof: &mut SoracloudFheFullBootstrapExecutionProofV1,
    mutate: impl FnOnce(&mut crate::zk_stark::StarkVerifyEnvelopeV1),
) {
    mutate_fhe_native_stark_envelope(&mut proof.proof, mutate);
}

#[cfg(feature = "zk-stark")]
fn mutate_full_bootstrap_material_native_stark_envelope(
    proof: &mut SoracloudFheFullBootstrapMaterialProofV1,
    mutate: impl FnOnce(&mut crate::zk_stark::StarkVerifyEnvelopeV1),
) {
    mutate_fhe_native_stark_envelope(&mut proof.proof, mutate);
}

#[cfg(feature = "zk-stark")]
#[derive(Clone, Copy)]
enum MaterialNativeAirTamper {
    TranscriptLabel,
    DomainTag,
    TraceRoot,
    CompositionRoot,
    PublicDigest,
    OpeningCompositionValue,
    OpeningRowPathShape,
    OpeningRowPathRoot,
    AuxiliaryCompositionValues,
}

#[cfg(feature = "zk-stark")]
fn material_native_air_tamper_cases() -> [(MaterialNativeAirTamper, &'static str); 9] {
    [
        (
            MaterialNativeAirTamper::TranscriptLabel,
            "native material AIR transcript label mismatch",
        ),
        (
            MaterialNativeAirTamper::DomainTag,
            "native material AIR STARK parameter mismatch",
        ),
        (
            MaterialNativeAirTamper::TraceRoot,
            "native material AIR trace root does not match governed material",
        ),
        (
            MaterialNativeAirTamper::CompositionRoot,
            "native material AIR composition root mismatch",
        ),
        (
            MaterialNativeAirTamper::PublicDigest,
            "native material AIR public digest mismatch",
        ),
        (
            MaterialNativeAirTamper::OpeningCompositionValue,
            "native material AIR opening 0 composition value does not match governed material",
        ),
        (
            MaterialNativeAirTamper::OpeningRowPathShape,
            "native material AIR opening 0 row Merkle path depth mismatch",
        ),
        (
            MaterialNativeAirTamper::OpeningRowPathRoot,
            "native material AIR opening 0 Merkle commitment failed validation",
        ),
        (
            MaterialNativeAirTamper::AuxiliaryCompositionValues,
            "auxiliary composition value commitments",
        ),
    ]
}

#[cfg(feature = "zk-stark")]
fn apply_material_native_air_tamper(
    native: &mut crate::zk_stark::StarkVerifyEnvelopeV1,
    tamper: MaterialNativeAirTamper,
) {
    match tamper {
        MaterialNativeAirTamper::TranscriptLabel => {
            native.transcript_label = "IROHA-BFV-FULL-BOOTSTRAP-MATERIAL-AIR-DRIFT".to_owned();
        }
        MaterialNativeAirTamper::DomainTag => {
            native.params.domain_tag = "a1".repeat(Hash::LENGTH);
        }
        MaterialNativeAirTamper::TraceRoot => {
            native.proof.air.as_mut().expect_value().trace_root = [0xB4; Hash::LENGTH];
        }
        MaterialNativeAirTamper::CompositionRoot => {
            native.proof.air.as_mut().expect_value().composition_root = [0xB5; Hash::LENGTH];
        }
        MaterialNativeAirTamper::PublicDigest => {
            native.proof.air.as_mut().expect_value().public_digest = [0xB6; Hash::LENGTH];
        }
        MaterialNativeAirTamper::OpeningCompositionValue => {
            let opening = native
                .proof
                .air
                .as_mut()
                .expect_value()
                .openings
                .first_mut()
                .expect_value();
            opening.composition_value = if opening.composition_value == 0 { 1 } else { 0 };
        }
        MaterialNativeAirTamper::OpeningRowPathShape => {
            native
                .proof
                .air
                .as_mut()
                .expect_value()
                .openings
                .first_mut()
                .expect_value()
                .row_path
                .siblings
                .pop();
        }
        MaterialNativeAirTamper::OpeningRowPathRoot => {
            native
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
                .expect_value()[0] ^= 0x01;
        }
        MaterialNativeAirTamper::AuxiliaryCompositionValues => {
            attach_full_bootstrap_bfv_native_air_composition_values(native);
        }
    }
}

#[cfg(feature = "zk-stark")]
fn sample_full_bootstrap_bfv_native_air_merkle_path(index: u32) -> crate::zk_stark::MerklePath {
    let depth = usize::from(iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_N_LOG2_V1);
    let mut dirs = vec![0_u8; (depth + 7) / 8];
    for bit_index in 0..depth {
        if ((index >> bit_index) & 1) == 1 {
            dirs[bit_index / 8] |= 1 << (bit_index % 8);
        }
    }
    crate::zk_stark::MerklePath {
        dirs,
        siblings: vec![[0; Hash::LENGTH]; depth],
    }
}

#[cfg(feature = "zk-stark")]
fn retarget_full_bootstrap_bfv_native_air_opening(
    opening: &mut crate::zk_stark::StarkAirOpeningV1,
    index: u32,
) {
    let domain_size =
        1_u32 << u32::from(iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_N_LOG2_V1);
    let next_index = (index + 1) % domain_size;
    opening.index = index;
    opening.row_path = sample_full_bootstrap_bfv_native_air_merkle_path(index);
    opening.next_row_path = sample_full_bootstrap_bfv_native_air_merkle_path(next_index);
    opening.composition_path = sample_full_bootstrap_bfv_native_air_merkle_path(index);
}

#[cfg(feature = "zk-stark")]
fn sample_full_bootstrap_bfv_native_air_trace_material_digest() -> Hash {
    Hash::new(b"sample Soracloud BFV full-bootstrap native AIR trace material")
}

#[cfg(feature = "zk-stark")]
fn sample_full_bootstrap_bfv_native_air_public_padding_context()
-> BfvFullBootstrapNativeAirPublicPaddingContext {
    BfvFullBootstrapNativeAirPublicPaddingContext {
        slot_index: 0,
        bound_mode: BfvFullBootstrapExecutionProofBoundModeV1::ExactResidualMultiple,
        trace_material_digest: sample_full_bootstrap_bfv_native_air_trace_material_digest(),
        expected_trace_material_digest: Some(
            sample_full_bootstrap_bfv_native_air_trace_material_digest(),
        ),
        expected_trace_rows: None,
        expected_composition_values: None,
    }
}

#[cfg(feature = "zk-stark")]
fn sample_full_bootstrap_bfv_native_air_material(
    statement_hash: Hash,
    n_log2: u8,
) -> (Vec<Vec<u64>>, Vec<u64>) {
    let public_padding_context = sample_full_bootstrap_bfv_native_air_public_padding_context();
    let public_start =
        u32::from(iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_PRIVATE_ROW_COUNT_V1);
    let public_start_usize = usize::try_from(public_start).expect_value();
    let domain_size = 1_usize << usize::from(n_log2);
    let row_width =
        usize::from(iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_ROW_WIDTH_V1);
    let mut trace_rows = Vec::with_capacity(domain_size);
    for row_index in 0..domain_size {
        let row = if row_index >= public_start_usize {
            iroha_crypto::fhe_bfv::bfv_full_bootstrap_arithmetic_trace_public_padding_row_v1(
                u32::try_from(row_index).expect_value(),
                statement_hash,
                public_padding_context.slot_index,
                public_padding_context.bound_mode,
            )
            .expect_value()
        } else {
            let mut row = vec![0; row_width];
            row[0] = iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_ROW_KIND_ACTIVE_V1;
            row[1] = u64::try_from(row_index).expect_value();
            row[2] = u64::try_from(row_index).expect_value();
            row[3] = u64::from(public_padding_context.slot_index);
            row
        };
        trace_rows.push(row);
    }
    (trace_rows, vec![0; domain_size])
}

#[cfg(feature = "zk-stark")]
fn sample_full_bootstrap_bfv_native_air_public_padding_context_for_statement(
    statement_hash: Hash,
    native: &crate::zk_stark::StarkVerifyEnvelopeV1,
) -> BfvFullBootstrapNativeAirPublicPaddingContext {
    let (expected_trace_rows, expected_composition_values) =
        sample_full_bootstrap_bfv_native_air_material(statement_hash, native.params.n_log2);
    BfvFullBootstrapNativeAirPublicPaddingContext {
        slot_index: 0,
        bound_mode: BfvFullBootstrapExecutionProofBoundModeV1::ExactResidualMultiple,
        trace_material_digest: sample_full_bootstrap_bfv_native_air_trace_material_digest(),
        expected_trace_material_digest: Some(
            sample_full_bootstrap_bfv_native_air_trace_material_digest(),
        ),
        expected_trace_rows: Some(expected_trace_rows),
        expected_composition_values: Some(expected_composition_values),
    }
}

#[cfg(feature = "zk-stark")]
fn try_sample_full_bootstrap_bfv_native_air_envelope(
    statement_hash: Hash,
) -> Option<crate::zk_stark::StarkVerifyEnvelopeV1> {
    let params = soracloud_fhe_full_bootstrap_native_air_stark_params_v1(statement_hash);
    let (trace_rows, composition_values) =
        sample_full_bootstrap_bfv_native_air_material(statement_hash, params.n_log2);
    let transcript_label = soracloud_fhe_full_bootstrap_native_air_transcript_label_v1(0);
    let public_digest = <[u8; Hash::LENGTH]>::from(statement_hash);
    let expected_base_indices =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_arithmetic_trace_canonical_opening_indices_from_transcript_v1(
            statement_hash,
            sample_full_bootstrap_bfv_native_air_trace_material_digest(),
        )
        .ok()?
        .into_iter()
        .map(usize::try_from)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let envelope_bytes =
        crate::zk_stark::prove_stark_fri_reserved_air_envelope_from_rows_and_composition_values_with_base_indices_bytes(
            params,
            transcript_label,
            iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1.to_owned(),
            public_digest,
            trace_rows,
            composition_values,
            &expected_base_indices,
        )
        .ok()?;
    norito::decode_from_bytes(&envelope_bytes).ok()
}

#[cfg(feature = "zk-stark")]
fn sample_safe_full_bootstrap_bfv_native_air_envelope(
    seed: &[u8],
) -> (Hash, crate::zk_stark::StarkVerifyEnvelopeV1) {
    for nonce in 0_u64..10_000 {
        let mut material = Vec::with_capacity(seed.len() + std::mem::size_of::<u64>());
        material.extend_from_slice(seed);
        material.extend_from_slice(&nonce.to_le_bytes());
        let statement_hash = Hash::new(&material);
        if let Some(native) = try_sample_full_bootstrap_bfv_native_air_envelope(statement_hash) {
            let opening_indices = bfv_native_air_opening_indices(&native);
            if iroha_crypto::fhe_bfv::validate_bfv_full_bootstrap_arithmetic_trace_opening_indices_v1(
                &opening_indices,
            )
            .is_err()
            {
                continue;
            }
            return (statement_hash, native);
        }
    }
    panic!("failed to find sample BFV AIR statement hash with public query openings");
}

#[cfg(feature = "zk-stark")]
fn bfv_native_air_opening_indices(native: &crate::zk_stark::StarkVerifyEnvelopeV1) -> Vec<u32> {
    native
        .proof
        .air
        .as_ref()
        .expect_value()
        .openings
        .iter()
        .map(|opening| opening.index)
        .collect()
}

#[cfg(feature = "zk-stark")]
fn expected_full_bootstrap_bfv_native_air_material(
    statement_hash: Hash,
    params: &crate::zk_stark::StarkFriParamsV1,
) -> (Vec<Vec<u64>>, Vec<u64>) {
    sample_full_bootstrap_bfv_native_air_material(statement_hash, params.n_log2)
}

#[cfg(feature = "zk-stark")]
fn bfv_native_air_opening_indices_are_public_only(opening_indices: &[u32]) -> bool {
    opening_indices.iter().copied().all(|index| {
        iroha_crypto::fhe_bfv::validate_bfv_full_bootstrap_arithmetic_trace_opening_indices_v1(&[
            index,
        ])
        .is_ok()
    })
}

#[cfg(feature = "zk-stark")]
fn sample_private_full_bootstrap_bfv_native_air_envelope(
    seed: &[u8],
) -> (Hash, crate::zk_stark::StarkVerifyEnvelopeV1) {
    let (statement_hash, mut native) = sample_safe_full_bootstrap_bfv_native_air_envelope(seed);
    let opening = native
        .proof
        .air
        .as_mut()
        .expect_value()
        .openings
        .first_mut()
        .expect_value();
    retarget_full_bootstrap_bfv_native_air_opening(opening, 0);
    (statement_hash, native)
}

#[cfg(feature = "zk-stark")]
fn sample_duplicate_public_full_bootstrap_bfv_native_air_envelope(
    seed: &[u8],
) -> (Hash, crate::zk_stark::StarkVerifyEnvelopeV1) {
    let (statement_hash, mut native) = sample_safe_full_bootstrap_bfv_native_air_envelope(seed);
    let openings = &mut native.proof.air.as_mut().expect_value().openings;
    let replay_opening = openings.first().expect_value().clone();
    *openings.get_mut(1).expect_value() = replay_opening;
    let opening_indices = bfv_native_air_opening_indices(&native);
    let mut seen = std::collections::BTreeSet::new();
    assert!(
        opening_indices
            .iter()
            .copied()
            .any(|index| !seen.insert(index))
    );
    assert!(bfv_native_air_opening_indices_are_public_only(
        &opening_indices
    ));
    (statement_hash, native)
}

#[cfg(feature = "zk-stark")]
fn attach_full_bootstrap_bfv_native_air_composition_values(
    native: &mut crate::zk_stark::StarkVerifyEnvelopeV1,
) {
    let query_count = native.proof.air.as_ref().expect_value().openings.len();
    let leaf = 30_u64;
    let (comp_root, path) = crate::zk_stark::stark_merkle_root_and_path_from_field_values_v1(
        &native.params,
        &[leaf],
        0,
    )
    .expect_value();
    let comp_values = (0..query_count)
        .map(|_| crate::zk_stark::StarkCompositionValueV1 {
            leaf,
            constant: 7,
            z_coeff: 0,
            aux_terms: vec![
                crate::zk_stark::StarkCompositionTermV1 {
                    wire_index: 1,
                    value: 5,
                    coeff: 3,
                },
                crate::zk_stark::StarkCompositionTermV1 {
                    wire_index: 3,
                    value: 2,
                    coeff: 4,
                },
            ],
            path: path.clone(),
        })
        .collect::<Vec<_>>();
    native.proof.commits.comp_root = Some(comp_root);
    native.proof.comp_values = Some(comp_values);
}

#[cfg(feature = "zk-stark")]
fn enable_stark_sample_proof_quotas(
    state_transaction: &mut StateTransaction<'_, '_>,
    proof_lengths: &[usize],
) {
    let max_proof_len = proof_lengths.iter().copied().max().expect_value();
    let total_proof_bytes = proof_lengths
        .iter()
        .map(|len| u64::try_from(*len).expect_value())
        .sum();
    let proof_calls = u32::try_from(proof_lengths.len()).expect_value();
    state_transaction.zk.stark.enabled = true;
    state_transaction.zk.max_proof_size_bytes = state_transaction
        .zk
        .max_proof_size_bytes
        .max(u32::try_from(max_proof_len).expect_value());
    state_transaction.zk.max_proof_bytes_block = state_transaction
        .zk
        .max_proof_bytes_block
        .max(total_proof_bytes);
    state_transaction.zk.max_verify_calls_per_tx = state_transaction
        .zk
        .max_verify_calls_per_tx
        .max(proof_calls);
    state_transaction.zk.max_verify_calls_per_block = state_transaction
        .zk
        .max_verify_calls_per_block
        .max(proof_calls);
    state_transaction.zk.stark.max_envelope_bytes = state_transaction
        .zk
        .stark
        .max_envelope_bytes
        .max(max_proof_len);
    state_transaction.zk.stark.max_proof_bytes = state_transaction
        .zk
        .stark
        .max_proof_bytes
        .max(max_proof_len);
}

fn sample_fhe_input_admission_proof(
    service_name: &Name,
    binding_name: &Name,
    state_key: &str,
    payload: &[u8],
    governance_tx_hash: Hash,
    residual_multiple_bound: u128,
) -> SoracloudFheInputAdmissionProofV1 {
    sample_fhe_input_admission_proof_with_bound_mode(
        service_name,
        binding_name,
        state_key,
        payload,
        governance_tx_hash,
        residual_multiple_bound,
        BfvCiphertextBoundModeV1::ExactResidualMultiple,
    )
}

fn sample_fhe_input_admission_proof_with_bound_mode(
    service_name: &Name,
    binding_name: &Name,
    state_key: &str,
    payload: &[u8],
    governance_tx_hash: Hash,
    residual_multiple_bound: u128,
    bound_mode: BfvCiphertextBoundModeV1,
) -> SoracloudFheInputAdmissionProofV1 {
    sample_fhe_input_admission_proof_with_public_key_and_bound_mode(
        service_name,
        binding_name,
        state_key,
        payload,
        governance_tx_hash,
        residual_multiple_bound,
        &sample_bfv_public_key(),
        bound_mode,
    )
}

fn sample_fhe_input_admission_proof_with_public_key_and_bound_mode(
    service_name: &Name,
    binding_name: &Name,
    state_key: &str,
    payload: &[u8],
    governance_tx_hash: Hash,
    residual_multiple_bound: u128,
    public_key: &BfvPublicKey,
    bound_mode: BfvCiphertextBoundModeV1,
) -> SoracloudFheInputAdmissionProofV1 {
    let params = ram_lfe_bfv_parameters_v1();
    let envelope = decode_soracloud_fhe_envelope(payload).expect_value();
    let ciphertext_proof_statement_digests =
        derive_soracloud_fhe_input_ciphertext_statement_digests(
            &params,
            public_key,
            &envelope,
            residual_multiple_bound,
            bound_mode,
            "sample FHE input admission",
        )
        .expect_value();
    let statement_hash = expected_fhe_input_admission_statement_hash(
        service_name,
        binding_name,
        state_key,
        SoraStateMutationOperationV1::Upsert,
        u64::try_from(payload.len()).expect_value(),
        Hash::new(payload),
        SoraStateEncryptionV1::FheCiphertext,
        governance_tx_hash,
        &ciphertext_proof_statement_digests,
        residual_multiple_bound,
        bound_mode,
    )
    .expect_value();
    let open = StarkFriOpenProofV1 {
        version: 1,
        public_inputs: vec![vec![<[u8; Hash::LENGTH]>::from(statement_hash)]],
        envelope_bytes: vec![0xA5; 32],
    };
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Stark,
        FHE_INPUT_ADMISSION_CIRCUIT_ID,
        [0x77; 32],
        SORACLOUD_FHE_INPUT_ADMISSION_PUBLIC_INPUTS_SCHEMA_V1.to_vec(),
        norito::to_bytes(&open).expect_value(),
    );
    let proof_box = iroha_data_model::proof::ProofBox::new(
        FHE_INPUT_ADMISSION_BACKEND.into(),
        norito::to_bytes(&envelope).expect_value(),
    );
    SoracloudFheInputAdmissionProofV1 {
        schema_version: iroha_data_model::soracloud::SORACLOUD_FHE_INPUT_ADMISSION_PROOF_VERSION_V1,
        public_key: Some(public_key.clone()),
        ciphertext_proof_statement_digests,
        residual_multiple_bound,
        bound_mode,
        statement_hash,
        proof: sample_fhe_input_admission_attachment(proof_box),
    }
}

#[cfg(feature = "zk-stark")]
fn sample_fhe_input_admission_vk_box() -> iroha_data_model::proof::VerifyingKeyBox {
    sample_fhe_input_admission_vk_box_for_circuit(FHE_INPUT_ADMISSION_CIRCUIT_ID)
}

fn sample_fhe_input_admission_unchecked_vk_box() -> iroha_data_model::proof::VerifyingKeyBox {
    iroha_data_model::proof::VerifyingKeyBox::new(
        FHE_INPUT_ADMISSION_BACKEND.into(),
        b"sample-soracloud-input-admission-proof-vk".to_vec(),
    )
}

fn install_fhe_input_admission_verifier_record(
    state_transaction: &mut StateTransaction<'_, '_>,
    vk_box: iroha_data_model::proof::VerifyingKeyBox,
) -> (iroha_data_model::proof::VerifyingKeyId, [u8; Hash::LENGTH]) {
    install_sample_fhe_verifier_record(
        state_transaction,
        vk_box,
        u32::from(SORACLOUD_FHE_INPUT_ADMISSION_PROOF_VERSION_V1),
        FHE_INPUT_ADMISSION_CIRCUIT_ID,
        soracloud_fhe_input_admission_public_inputs_schema_hash_v1(),
        SORACLOUD_FHE_INPUT_ADMISSION_GAS_SCHEDULE_ID_V1,
    )
}

#[cfg(feature = "zk-stark")]
fn sample_fhe_input_admission_vk_box_for_circuit(
    circuit_id: &str,
) -> iroha_data_model::proof::VerifyingKeyBox {
    let vk_payload = crate::zk_stark::StarkFriVerifyingKeyV1 {
        version: 1,
        circuit_id: circuit_id.to_string(),
        n_log2: crate::zk_stark::STARK_FRI_CONSENSUS_MIN_N_LOG2,
        blowup_log2: crate::zk_stark::STARK_FRI_CONSENSUS_MIN_BLOWUP_LOG2,
        fold_arity: 2,
        queries: crate::zk_stark::STARK_FRI_CONSENSUS_MIN_QUERIES,
        merkle_arity: 2,
        hash_fn: crate::zk_stark::STARK_HASH_SHA256_V1,
    };
    iroha_data_model::proof::VerifyingKeyBox::new(
        FHE_INPUT_ADMISSION_BACKEND.into(),
        norito::to_bytes(&vk_payload).expect_value(),
    )
}

#[cfg(feature = "zk-stark")]
fn sample_verified_fhe_input_admission_proof(
    service_name: &Name,
    binding_name: &Name,
    state_key: &str,
    payload: &[u8],
    governance_tx_hash: Hash,
    residual_multiple_bound: u128,
    vk_box: &iroha_data_model::proof::VerifyingKeyBox,
) -> SoracloudFheInputAdmissionProofV1 {
    sample_verified_fhe_input_admission_proof_with_bound_mode(
        service_name,
        binding_name,
        state_key,
        payload,
        governance_tx_hash,
        residual_multiple_bound,
        BfvCiphertextBoundModeV1::ExactResidualMultiple,
        vk_box,
    )
}

#[cfg(feature = "zk-stark")]
fn sample_verified_fhe_input_admission_proof_with_bound_mode(
    service_name: &Name,
    binding_name: &Name,
    state_key: &str,
    payload: &[u8],
    governance_tx_hash: Hash,
    residual_multiple_bound: u128,
    bound_mode: BfvCiphertextBoundModeV1,
    vk_box: &iroha_data_model::proof::VerifyingKeyBox,
) -> SoracloudFheInputAdmissionProofV1 {
    sample_verified_fhe_input_admission_proof_with_public_key_and_bound_mode(
        service_name,
        binding_name,
        state_key,
        payload,
        governance_tx_hash,
        residual_multiple_bound,
        &sample_bfv_public_key(),
        bound_mode,
        vk_box,
    )
}

#[cfg(feature = "zk-stark")]
fn sample_verified_fhe_input_admission_proof_with_public_key_and_bound_mode(
    service_name: &Name,
    binding_name: &Name,
    state_key: &str,
    payload: &[u8],
    governance_tx_hash: Hash,
    residual_multiple_bound: u128,
    public_key: &BfvPublicKey,
    bound_mode: BfvCiphertextBoundModeV1,
    vk_box: &iroha_data_model::proof::VerifyingKeyBox,
) -> SoracloudFheInputAdmissionProofV1 {
    let params = ram_lfe_bfv_parameters_v1();
    let envelope = decode_soracloud_fhe_envelope(payload).expect_value();
    let ciphertext_proof_statement_digests =
        derive_soracloud_fhe_input_ciphertext_statement_digests(
            &params,
            public_key,
            &envelope,
            residual_multiple_bound,
            bound_mode,
            "sample verified FHE input admission",
        )
        .expect_value();
    let statement_hash = expected_fhe_input_admission_statement_hash(
        service_name,
        binding_name,
        state_key,
        SoraStateMutationOperationV1::Upsert,
        u64::try_from(payload.len()).expect_value(),
        Hash::new(payload),
        SoraStateEncryptionV1::FheCiphertext,
        governance_tx_hash,
        &ciphertext_proof_statement_digests,
        residual_multiple_bound,
        bound_mode,
    )
    .expect_value();
    let proof_box = crate::zk::prove_stark_fri_open_verify_envelope(
        FHE_INPUT_ADMISSION_BACKEND,
        FHE_INPUT_ADMISSION_CIRCUIT_ID,
        vk_box,
        SORACLOUD_FHE_INPUT_ADMISSION_PUBLIC_INPUTS_SCHEMA_V1,
        vec![vec![<[u8; Hash::LENGTH]>::from(statement_hash)]],
    )
    .expect_value();
    SoracloudFheInputAdmissionProofV1 {
        schema_version: iroha_data_model::soracloud::SORACLOUD_FHE_INPUT_ADMISSION_PROOF_VERSION_V1,
        public_key: Some(public_key.clone()),
        ciphertext_proof_statement_digests,
        residual_multiple_bound,
        bound_mode,
        statement_hash,
        proof: sample_fhe_input_admission_attachment(proof_box),
    }
}

#[cfg(feature = "zk-stark")]
fn register_fhe_input_admission_verifier(
    state_transaction: &mut StateTransaction<'_, '_>,
    vk_box: iroha_data_model::proof::VerifyingKeyBox,
) -> Result<iroha_data_model::proof::VerifyingKeyId, InstructionExecutionError> {
    register_fhe_input_admission_verifier_for_circuit(
        state_transaction,
        vk_box,
        FHE_INPUT_ADMISSION_CIRCUIT_ID,
    )
}

#[cfg(feature = "zk-stark")]
fn register_fhe_input_admission_verifier_for_circuit(
    state_transaction: &mut StateTransaction<'_, '_>,
    vk_box: iroha_data_model::proof::VerifyingKeyBox,
    record_circuit_id: &str,
) -> Result<iroha_data_model::proof::VerifyingKeyId, InstructionExecutionError> {
    register_fhe_input_admission_verifier_for_circuit_and_version(
        state_transaction,
        vk_box,
        record_circuit_id,
        u32::from(SORACLOUD_FHE_INPUT_ADMISSION_PROOF_VERSION_V1),
    )
}

#[cfg(feature = "zk-stark")]
fn register_fhe_input_admission_verifier_for_circuit_and_version(
    state_transaction: &mut StateTransaction<'_, '_>,
    vk_box: iroha_data_model::proof::VerifyingKeyBox,
    record_circuit_id: &str,
    record_version: u32,
) -> Result<iroha_data_model::proof::VerifyingKeyId, InstructionExecutionError> {
    Grant::account_permission(
        Permission::new("CanManageVerifyingKeys".to_string(), Json::new(())),
        ALICE_ID.clone(),
    )
    .execute(&SAMPLE_GENESIS_ACCOUNT_ID, state_transaction)?;
    let vk_id = iroha_data_model::proof::VerifyingKeyId::new(
        FHE_INPUT_ADMISSION_BACKEND,
        FHE_INPUT_ADMISSION_CIRCUIT_ID,
    );
    let commitment = crate::zk::hash_vk(&vk_box);
    let mut record = iroha_data_model::proof::VerifyingKeyRecord::new_with_owner(
        record_version,
        record_circuit_id,
        None,
        "soracloud",
        BackendTag::Stark,
        "goldilocks",
        soracloud_fhe_input_admission_public_inputs_schema_hash_v1(),
        commitment,
    );
    record.vk_len = u32::try_from(vk_box.bytes.len()).expect_value();
    record.status = ConfidentialStatus::Active;
    record.key = Some(vk_box);
    record.gas_schedule_id = Some(SORACLOUD_FHE_INPUT_ADMISSION_GAS_SCHEDULE_ID_V1.into());
    iroha_data_model::isi::InstructionBox::from(
        iroha_data_model::isi::verifying_keys::RegisterVerifyingKey {
            id: vk_id.clone(),
            record,
        },
    )
    .execute(&ALICE_ID, state_transaction)?;
    Ok(vk_id)
}

#[track_caller]
fn assert_invalid_parameter_contains(err: InstructionExecutionError, expected: &str) {
    let debug = format!("{err:?}");
    assert!(
        matches!(
            err,
            InstructionExecutionError::InvalidParameter(
                InvalidParameterError::SmartContract(ref message)
            ) if message.contains(expected)
        ) || debug.contains(expected),
        "unexpected error: expected {expected:?}, got {err:?}"
    );
}

#[cfg(feature = "zk-stark")]
#[track_caller]
fn assert_invalid_parameter_case_contains(
    label: &str,
    err: InstructionExecutionError,
    expected: &str,
) {
    let debug = format!("{err:?}");
    assert!(
        matches!(
            err,
            InstructionExecutionError::InvalidParameter(
                InvalidParameterError::SmartContract(ref message)
            ) if message.contains(expected)
        ) || debug.contains(expected),
        "{label}: unexpected error: expected {expected:?}, got {err:?}"
    );
}

#[cfg(feature = "zk-stark")]
#[track_caller]
fn assert_bfv_error_contains(err: &iroha_crypto::fhe_bfv::BfvError, expected: &str) {
    let debug = format!("{err:?}");
    assert!(
        debug.contains(expected),
        "unexpected BFV error: expected {expected:?}, got {err:?}"
    );
}

fn assert_invariant_contains(err: InstructionExecutionError, expected: &str) {
    assert!(
        matches!(
            err,
            InstructionExecutionError::InvariantViolation(ref message) if message.contains(expected)
        ),
        "unexpected error: {err:?}"
    );
}
