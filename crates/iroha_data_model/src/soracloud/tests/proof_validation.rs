macro_rules! oversized_proof_payload_test {
    (
            $name:ident,
            sample = $sample:ident,
            replace = $replace:ident,
            circuit = $circuit:expr,
            schema = $schema:expr,
            max_outer = $max_outer:expr,
            max_wrapper = $max_wrapper:expr,
            max_native = $max_native:expr,
            fill = $fill:expr $(,)?
        ) => {
        #[test]
        fn $name() {
            let sample = $sample();
            let envelope =
                norito::decode_from_bytes::<OpenVerifyEnvelope>(&sample.proof.proof.bytes)
                    .expect("decode sample OpenVerifyEnvelope");
            let open_proof =
                norito::decode_from_bytes::<StarkFriOpenProofV1>(&envelope.proof_bytes)
                    .expect("decode sample STARK public-input wrapper");

            let assert_invalid_bytes = |err: &SoracloudManifestError, reason: &str| {
                assert_soracloud_invalid_field(err, "proof.proof.bytes");
                assert!(err.to_string().contains(reason), "unexpected error: {err}");
            };

            let mut oversized_outer = sample.clone();
            oversized_outer.proof.proof.bytes = vec![$fill; $max_outer + 1];
            oversized_outer.proof.envelope_hash = Some(<[u8; 32]>::from(Hash::new(
                &oversized_outer.proof.proof.bytes,
            )));
            let err = oversized_outer
                .validate()
                .expect_err("oversized OpenVerify envelope bytes must be rejected");
            assert_invalid_bytes(&err, "OpenVerifyEnvelope length");

            let mut oversized_circuit = sample.clone();
            let mut oversized_circuit_envelope = envelope.clone();
            oversized_circuit_envelope.circuit_id = format!("{}_x", $circuit);
            $replace(&mut oversized_circuit, &oversized_circuit_envelope);
            let err = oversized_circuit
                .validate()
                .expect_err("oversized OpenVerify circuit id must be rejected");
            assert_invalid_bytes(&err, "circuit id length");

            let mut oversized_schema = sample.clone();
            let mut oversized_schema_envelope = envelope.clone();
            oversized_schema_envelope.public_inputs = $schema.to_vec();
            oversized_schema_envelope.public_inputs.push(b'x');
            $replace(&mut oversized_schema, &oversized_schema_envelope);
            let err = oversized_schema
                .validate()
                .expect_err("oversized OpenVerify public-input schema must be rejected");
            assert_invalid_bytes(&err, "public inputs length");

            let mut oversized_wrapper = sample.clone();
            let mut oversized_wrapper_envelope = envelope.clone();
            oversized_wrapper_envelope.proof_bytes = vec![$fill; $max_wrapper + 1];
            $replace(&mut oversized_wrapper, &oversized_wrapper_envelope);
            let err = oversized_wrapper
                .validate()
                .expect_err("oversized STARK wrapper bytes must be rejected");
            assert_invalid_bytes(&err, "proof bytes length");

            let mut oversized_native = sample;
            let mut oversized_native_envelope = envelope;
            let mut oversized_native_open = open_proof;
            oversized_native_open.envelope_bytes = vec![$fill; $max_native + 1];
            oversized_native_envelope.proof_bytes =
                norito::to_bytes(&oversized_native_open).expect("encode oversized STARK wrapper");
            $replace(&mut oversized_native, &oversized_native_envelope);
            let err = oversized_native
                .validate()
                .expect_err("oversized native STARK envelope bytes must be rejected");
            assert_invalid_bytes(&err, "native envelope bytes length");
        }
    };
}

macro_rules! public_input_shape_replay_test {
    (
            $name:ident,
            sample = $sample:ident,
            replace = $replace:ident,
            other_statement = $other_statement:expr $(,)?
        ) => {
        #[test]
        fn $name() {
            let sample = $sample();
            let envelope =
                norito::decode_from_bytes::<OpenVerifyEnvelope>(&sample.proof.proof.bytes)
                    .expect("decode sample OpenVerifyEnvelope");
            let open_proof =
                norito::decode_from_bytes::<StarkFriOpenProofV1>(&envelope.proof_bytes)
                    .expect("decode sample STARK public-input wrapper");
            let statement = <[u8; Hash::LENGTH]>::from(sample.statement_hash);
            let other_statement = <[u8; Hash::LENGTH]>::from(sample_hash($other_statement));

            let assert_rejected = |label: &str, public_inputs: Vec<Vec<[u8; Hash::LENGTH]>>| {
                let mut proof = sample.clone();
                let mut replay_envelope = envelope.clone();
                let mut replay_open = open_proof.clone();
                replay_open.public_inputs = public_inputs;
                replay_envelope.proof_bytes =
                    norito::to_bytes(&replay_open).expect("encode replay-shaped STARK wrapper");
                $replace(&mut proof, &replay_envelope);
                let err = proof.validate().expect_err(label);
                assert_soracloud_invalid_field(&err, "proof.proof.bytes");
            };

            assert_rejected(
                "extra STARK public-input row must be rejected",
                vec![vec![statement], vec![other_statement]],
            );
            assert_rejected(
                "extra STARK public-input column must be rejected",
                vec![vec![statement, other_statement]],
            );
            assert_rejected(
                "duplicate STARK public-input statement must be rejected",
                vec![vec![statement], vec![statement]],
            );
        }
    };
}

macro_rules! open_verify_bounds_test {
    (
            $name:ident,
            bounds = $bounds:ident,
            circuit = $circuit:expr,
            schema = $schema:expr,
            max_wrapper = $max_wrapper:expr $(,)?
        ) => {
        #[test]
        fn $name() {
            let bounds = $bounds();
            assert_eq!(bounds.max_circuit_id_bytes, $circuit.len());
            assert_eq!(bounds.max_public_input_bytes, $schema.len());
            assert_eq!(bounds.max_proof_bytes, $max_wrapper);
            assert_eq!(bounds.max_aux_bytes, 0);
            assert!(!bounds.allow_aux);
            assert!(bounds.require_nonzero_vk_hash);
        }
    };
}

macro_rules! proof_attachment_commitment_test {
    ($name:ident, sample = $sample:ident, forged = $forged:expr $(,)?) => {
        #[test]
        fn $name() {
            let mut proof = $sample();
            let vk_commitment = proof
                .proof
                .vk_commitment
                .expect("sample verifier-key commitment");
            proof.proof.vk_commitment = None;
            let err = proof
                .validate()
                .expect_err("missing vk_commitment must be rejected");
            assert_soracloud_invalid_field(&err, "proof.vk_commitment");

            proof.proof.vk_commitment = Some(vk_commitment);
            proof.proof.envelope_hash = None;
            let err = proof
                .validate()
                .expect_err("missing envelope hash must be rejected");
            assert_soracloud_invalid_field(&err, "proof.envelope_hash");

            proof.proof.envelope_hash = Some(<[u8; 32]>::from(Hash::new(&proof.proof.proof.bytes)));
            proof
                .validate()
                .expect("matching envelope hash must be accepted");

            let mut forged_commitment = proof.clone();
            forged_commitment.proof.vk_commitment = Some([$forged; 32]);
            let err = forged_commitment
                .validate()
                .expect_err("forged vk_commitment must be rejected");
            assert_soracloud_invalid_field(&err, "proof.vk_commitment");

            let mut forged_hash = proof.proof.envelope_hash.expect("matching hash");
            forged_hash[0] ^= 0x01;
            proof.proof.envelope_hash = Some(forged_hash);
            let err = proof
                .validate()
                .expect_err("forged envelope hash must be rejected");
            assert_soracloud_invalid_field(&err, "proof");
        }
    };
}

macro_rules! open_verify_envelope_drift_test {
    (
            $name:ident,
            proof = $proof_ty:ty,
            sample = $sample:ident,
            replace = $replace:ident,
            fill = $fill:expr,
            wrong_circuit = $wrong_circuit:expr,
            wrong_schema = $wrong_schema:expr,
            check_vk_hash = $check_vk_hash:expr $(,)?
        ) => {
        #[test]
        fn $name() {
            let sample = $sample();
            let envelope =
                norito::decode_from_bytes::<OpenVerifyEnvelope>(&sample.proof.proof.bytes)
                    .expect("decode sample OpenVerifyEnvelope");
            let open_proof =
                norito::decode_from_bytes::<StarkFriOpenProofV1>(&envelope.proof_bytes)
                    .expect("decode sample STARK public-input wrapper");
            let assert_rejected =
                |proof: $proof_ty, label: &'static str| -> SoracloudManifestError {
                    let err = proof.validate().expect_err(label);
                    assert_soracloud_invalid_field(&err, "proof.proof.bytes");
                    err
                };

            let mut malformed = sample.clone();
            malformed.proof.proof.bytes = vec![$fill];
            malformed.proof.envelope_hash =
                Some(<[u8; 32]>::from(Hash::new(&malformed.proof.proof.bytes)));
            assert_rejected(malformed, "malformed OpenVerify bytes must be rejected");

            let mut wrong_backend = sample.clone();
            let mut wrong_backend_envelope = envelope.clone();
            wrong_backend_envelope.backend = BackendTag::Halo2IpaPasta;
            $replace(&mut wrong_backend, &wrong_backend_envelope);
            assert_rejected(wrong_backend, "OpenVerify backend drift must be rejected");

            let mut wrong_circuit = sample.clone();
            let mut wrong_circuit_envelope = envelope.clone();
            wrong_circuit_envelope.circuit_id = $wrong_circuit.to_string();
            $replace(&mut wrong_circuit, &wrong_circuit_envelope);
            assert_rejected(
                wrong_circuit,
                "OpenVerify circuit id drift must be rejected",
            );

            let mut wrong_wrapper_version = sample.clone();
            let mut wrong_wrapper_version_envelope = envelope.clone();
            let mut version_drift = open_proof.clone();
            version_drift.version = 2;
            wrong_wrapper_version_envelope.proof_bytes =
                norito::to_bytes(&version_drift).expect("encode version-drifted STARK wrapper");
            $replace(&mut wrong_wrapper_version, &wrong_wrapper_version_envelope);
            assert_rejected(
                wrong_wrapper_version,
                "STARK wrapper version drift must be rejected",
            );

            let mut wrong_statement = sample.clone();
            let mut wrong_statement_envelope = envelope.clone();
            let mut statement_drift = open_proof.clone();
            statement_drift.public_inputs = vec![vec![<[u8; Hash::LENGTH]>::from(sample_hash(99))]];
            wrong_statement_envelope.proof_bytes =
                norito::to_bytes(&statement_drift).expect("encode statement-drifted STARK wrapper");
            $replace(&mut wrong_statement, &wrong_statement_envelope);
            assert_rejected(
                wrong_statement,
                "STARK wrapper statement drift must be rejected",
            );

            let mut wrong_schema = sample.clone();
            let mut wrong_schema_envelope = envelope.clone();
            wrong_schema_envelope.public_inputs = $wrong_schema.to_vec();
            $replace(&mut wrong_schema, &wrong_schema_envelope);
            assert_rejected(
                wrong_schema,
                "OpenVerify public-input schema drift must be rejected",
            );

            if $check_vk_hash {
                let mut wrong_vk_hash = sample.clone();
                let mut wrong_vk_hash_envelope = envelope.clone();
                wrong_vk_hash_envelope.vk_hash = [0xA4; 32];
                $replace(&mut wrong_vk_hash, &wrong_vk_hash_envelope);
                let err = wrong_vk_hash
                    .validate()
                    .expect_err("OpenVerify verifier-key commitment drift must be rejected");
                assert_soracloud_invalid_field(&err, "proof.vk_commitment");
            }

            let mut empty_native = sample.clone();
            let mut empty_native_envelope = envelope.clone();
            let mut empty_native_open = open_proof.clone();
            empty_native_open.envelope_bytes.clear();
            empty_native_envelope.proof_bytes =
                norito::to_bytes(&empty_native_open).expect("encode empty-native STARK wrapper");
            $replace(&mut empty_native, &empty_native_envelope);
            assert_rejected(
                empty_native,
                "empty native STARK envelope bytes must be rejected",
            );

            let mut all_zero_native = sample;
            let mut all_zero_native_envelope = envelope;
            let mut all_zero_native_open = open_proof;
            all_zero_native_open.envelope_bytes = vec![0; 32];
            all_zero_native_envelope.proof_bytes =
                norito::to_bytes(&all_zero_native_open).expect("encode all-zero STARK wrapper");
            $replace(&mut all_zero_native, &all_zero_native_envelope);
            let err = assert_rejected(
                all_zero_native,
                "all-zero native STARK envelope bytes must be rejected",
            );
            assert!(
                err.to_string().contains("all-zero"),
                "unexpected error: {err}"
            );
        }
    };
}

macro_rules! attachment_metadata_drift_test {
    (
            $name:ident,
            proof = $proof_ty:ty,
            sample = $sample:ident,
            alias = $alias:expr,
            profile_reason = $profile_reason:expr,
            check_empty = $check_empty:expr $(,)?
        ) => {
        #[test]
        fn $name() {
            let assert_invalid =
                |proof: $proof_ty, label: &'static str, expected_field: &'static str| {
                    let err = proof.validate().expect_err(label);
                    match &err {
                        SoracloudManifestError::InvalidField { field, .. } => {
                            assert_eq!(*field, expected_field);
                        }
                        other => panic!("expected invalid {expected_field}, got {other}"),
                    }
                    err
                };

            let mut proof_backend_mismatch = $sample();
            proof_backend_mismatch.proof.proof.backend = "stark/fri/other".into();
            assert_invalid(
                proof_backend_mismatch,
                "mismatched proof backend must be rejected",
                "proof.proof.backend",
            );

            let mut vk_backend_mismatch = $sample();
            vk_backend_mismatch.proof.vk_ref.backend = "stark/fri/other".into();
            assert_invalid(
                vk_backend_mismatch,
                "mismatched verifier-key backend must be rejected",
                "proof.vk_ref.backend",
            );

            let mut wrong_vk_ref = $sample();
            wrong_vk_ref.proof.vk_ref.name = $alias.to_string();
            assert_invalid(
                wrong_vk_ref,
                "non-canonical verifier id must be rejected",
                "proof.vk_ref.name",
            );

            let mut wrong_stark_profile = $sample();
            wrong_stark_profile.proof.backend = "stark/fri/poseidon2-goldilocks".into();
            wrong_stark_profile.proof.proof.backend = wrong_stark_profile.proof.backend.clone();
            wrong_stark_profile.proof.vk_ref.backend = wrong_stark_profile.proof.backend.clone();
            let err = assert_invalid(
                wrong_stark_profile,
                "alternate STARK/FRI profile must be rejected",
                "proof.backend",
            );
            assert!(
                err.to_string().contains($profile_reason),
                "unexpected error: {err}"
            );

            let mut unsupported = $sample();
            unsupported.proof.backend = "stark/fri/debug-proof".into();
            unsupported.proof.proof.backend = unsupported.proof.backend.clone();
            unsupported.proof.vk_ref.backend = unsupported.proof.backend.clone();
            assert_invalid(
                unsupported,
                "unsupported proof backend must be rejected",
                "proof.backend",
            );

            if $check_empty {
                let mut empty_backend = $sample();
                empty_backend.proof.backend = " \t ".into();
                let err = empty_backend
                    .validate()
                    .expect_err("empty proof backend must be rejected");
                assert!(matches!(
                    err,
                    SoracloudManifestError::EmptyField {
                        field: "proof.backend",
                        ..
                    }
                ));
            }
        }
    };
}

public_input_shape_replay_test!(
    fhe_input_admission_proof_validate_rejects_public_input_shape_replay,
    sample = sample_fhe_input_admission_proof,
    replace = replace_fhe_input_admission_open_verify_envelope,
    other_statement = 21,
);

open_verify_bounds_test!(
    fhe_input_admission_open_verify_bounds_match_published_caps,
    bounds = soracloud_fhe_input_admission_open_verify_bounds,
    circuit = SORACLOUD_FHE_INPUT_ADMISSION_CIRCUIT_ID_V1,
    schema = SORACLOUD_FHE_INPUT_ADMISSION_PUBLIC_INPUTS_SCHEMA_V1,
    max_wrapper = SORACLOUD_FHE_INPUT_ADMISSION_MAX_STARK_WRAPPER_BYTES,
);

oversized_proof_payload_test!(
    fhe_input_admission_proof_validate_rejects_oversized_proof_payloads,
    sample = sample_fhe_input_admission_proof,
    replace = replace_fhe_input_admission_open_verify_envelope,
    circuit = SORACLOUD_FHE_INPUT_ADMISSION_CIRCUIT_ID_V1,
    schema = SORACLOUD_FHE_INPUT_ADMISSION_PUBLIC_INPUTS_SCHEMA_V1,
    max_outer = SORACLOUD_FHE_INPUT_ADMISSION_MAX_OPEN_VERIFY_BYTES,
    max_wrapper = SORACLOUD_FHE_INPUT_ADMISSION_MAX_STARK_WRAPPER_BYTES,
    max_native = SORACLOUD_FHE_INPUT_ADMISSION_MAX_NATIVE_ENVELOPE_BYTES,
    fill = 0xA5,
);
#[test]
fn fhe_input_admission_proof_validate_requires_canonical_vk_ref_name() {
    let mut admission = sample_fhe_input_admission_proof();
    admission.proof.vk_ref.name = "soracloud_fhe_input_admission_alias_v1".to_string();

    let err = admission
        .validate()
        .expect_err("non-canonical FHE verifier id must be rejected");
    assert_soracloud_invalid_field(&err, "proof.vk_ref.name");
}

#[test]
fn fhe_input_admission_proof_validate_rejects_backend_mismatch() {
    let mut admission = sample_fhe_input_admission_proof();
    admission.proof.proof.backend = "stark/fri/other".into();

    let err = admission
        .validate()
        .expect_err("mismatched proof backend must be rejected");
    assert_soracloud_invalid_field(&err, "proof.proof.backend");

    let mut wrong_stark_profile = sample_fhe_input_admission_proof();
    wrong_stark_profile.proof.backend = "stark/fri/poseidon2-goldilocks".into();
    wrong_stark_profile.proof.proof.backend = wrong_stark_profile.proof.backend.clone();
    wrong_stark_profile.proof.vk_ref.backend = wrong_stark_profile.proof.backend.clone();
    let err = wrong_stark_profile
        .validate()
        .expect_err("alternate STARK/FRI profile must be rejected");
    assert_soracloud_invalid_field(&err, "proof.backend");
    assert!(
        err.to_string().contains("canonical BFV STARK/FRI backend"),
        "unexpected error: {err}"
    );

    let mut unsupported = sample_fhe_input_admission_proof();
    unsupported.proof.backend = "stark/fri/debug-proof".into();
    unsupported.proof.proof.backend = unsupported.proof.backend.clone();
    unsupported.proof.vk_ref.backend = unsupported.proof.backend.clone();
    let err = unsupported
        .validate()
        .expect_err("unsupported FHE admission backend must be rejected");
    assert_soracloud_invalid_field(&err, "proof.backend");
}

#[test]
fn fhe_public_key_proof_validate_accepts_canonical_envelope() {
    let proof = sample_fhe_public_key_proof();
    proof
        .validate()
        .expect("canonical public-key proof envelope must validate");
    assert_eq!(
        soracloud_fhe_public_key_proof_public_inputs_schema_hash_v1(),
        <[u8; 32]>::from(Hash::new(
            SORACLOUD_FHE_PUBLIC_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
        ))
    );
}

proof_attachment_commitment_test!(
    fhe_public_key_proof_validate_requires_vk_commitment_and_matching_envelope_hash,
    sample = sample_fhe_public_key_proof,
    forged = 0xA4,
);

open_verify_envelope_drift_test!(
    fhe_public_key_proof_validate_rejects_open_verify_envelope_drift,
    proof = SoracloudFhePublicKeyProofV1,
    sample = sample_fhe_public_key_proof,
    replace = replace_fhe_public_key_open_verify_envelope,
    fill = 0xAA,
    wrong_circuit = "soracloud_fhe_public_key_v2",
    wrong_schema = b"soracloud:fhe-public-key:public-inputs:v2",
    check_vk_hash = false,
);

public_input_shape_replay_test!(
    fhe_public_key_proof_validate_rejects_public_input_shape_replay,
    sample = sample_fhe_public_key_proof,
    replace = replace_fhe_public_key_open_verify_envelope,
    other_statement = 15,
);

open_verify_bounds_test!(
    fhe_public_key_proof_open_verify_bounds_match_published_caps,
    bounds = soracloud_fhe_public_key_proof_open_verify_bounds,
    circuit = SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1,
    schema = SORACLOUD_FHE_PUBLIC_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
    max_wrapper = SORACLOUD_FHE_PUBLIC_KEY_PROOF_MAX_STARK_WRAPPER_BYTES,
);

oversized_proof_payload_test!(
    fhe_public_key_proof_validate_rejects_oversized_proof_payloads,
    sample = sample_fhe_public_key_proof,
    replace = replace_fhe_public_key_open_verify_envelope,
    circuit = SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1,
    schema = SORACLOUD_FHE_PUBLIC_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
    max_outer = SORACLOUD_FHE_PUBLIC_KEY_PROOF_MAX_OPEN_VERIFY_BYTES,
    max_wrapper = SORACLOUD_FHE_PUBLIC_KEY_PROOF_MAX_STARK_WRAPPER_BYTES,
    max_native = SORACLOUD_FHE_PUBLIC_KEY_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
    fill = 0xAA,
);
attachment_metadata_drift_test!(
    fhe_public_key_proof_validate_rejects_attachment_metadata_drift,
    proof = SoracloudFhePublicKeyProofV1,
    sample = sample_fhe_public_key_proof,
    alias = "soracloud_fhe_public_key_alias_v1",
    profile_reason = "canonical BFV STARK/FRI backend",
    check_empty = false,
);

#[test]
fn fhe_bootstrap_key_proof_validate_accepts_canonical_envelope() {
    let proof = sample_fhe_bootstrap_key_proof();
    proof
        .validate()
        .expect("canonical bootstrap-key proof envelope must validate");
    assert_eq!(
        soracloud_fhe_bootstrap_key_proof_public_inputs_schema_hash_v1(),
        <[u8; 32]>::from(Hash::new(
            SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
        ))
    );
}

proof_attachment_commitment_test!(
    fhe_bootstrap_key_proof_validate_requires_vk_commitment_and_matching_envelope_hash,
    sample = sample_fhe_bootstrap_key_proof,
    forged = 0x25,
);

open_verify_envelope_drift_test!(
    fhe_bootstrap_key_proof_validate_rejects_open_verify_envelope_drift,
    proof = SoracloudFheBootstrapKeyProofV1,
    sample = sample_fhe_bootstrap_key_proof,
    replace = replace_fhe_bootstrap_key_open_verify_envelope,
    fill = 0xB5,
    wrong_circuit = "soracloud_fhe_bootstrap_key_proof_v2",
    wrong_schema = b"soracloud:fhe-bootstrap-key:public-inputs:v2",
    check_vk_hash = false,
);

public_input_shape_replay_test!(
    fhe_bootstrap_key_proof_validate_rejects_public_input_shape_replay,
    sample = sample_fhe_bootstrap_key_proof,
    replace = replace_fhe_bootstrap_key_open_verify_envelope,
    other_statement = 21,
);

open_verify_bounds_test!(
    fhe_bootstrap_key_proof_open_verify_bounds_match_published_caps,
    bounds = soracloud_fhe_bootstrap_key_proof_open_verify_bounds,
    circuit = SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
    schema = SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
    max_wrapper = SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_MAX_STARK_WRAPPER_BYTES,
);

oversized_proof_payload_test!(
    fhe_bootstrap_key_proof_validate_rejects_oversized_proof_payloads,
    sample = sample_fhe_bootstrap_key_proof,
    replace = replace_fhe_bootstrap_key_open_verify_envelope,
    circuit = SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
    schema = SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
    max_outer = SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_MAX_OPEN_VERIFY_BYTES,
    max_wrapper = SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_MAX_STARK_WRAPPER_BYTES,
    max_native = SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
    fill = 0xB5,
);
attachment_metadata_drift_test!(
    fhe_bootstrap_key_proof_validate_rejects_attachment_metadata_drift,
    proof = SoracloudFheBootstrapKeyProofV1,
    sample = sample_fhe_bootstrap_key_proof,
    alias = "soracloud_fhe_bootstrap_key_alias_v1",
    profile_reason = "canonical BFV STARK/FRI backend",
    check_empty = true,
);

#[test]
fn fhe_full_bootstrap_material_proof_validate_accepts_canonical_envelope() {
    let proof = sample_fhe_full_bootstrap_material_proof();
    proof
        .validate()
        .expect("canonical full-bootstrap material proof envelope must validate");
    assert_eq!(
        soracloud_fhe_full_bootstrap_material_proof_public_inputs_schema_hash_v1(),
        <[u8; 32]>::from(Hash::new(
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
        ))
    );
}

proof_attachment_commitment_test!(
    fhe_full_bootstrap_material_proof_validate_requires_vk_commitment_and_matching_envelope_hash,
    sample = sample_fhe_full_bootstrap_material_proof,
    forged = 0x26,
);

open_verify_envelope_drift_test!(
    fhe_full_bootstrap_material_proof_validate_rejects_open_verify_envelope_drift,
    proof = SoracloudFheFullBootstrapMaterialProofV1,
    sample = sample_fhe_full_bootstrap_material_proof,
    replace = replace_fhe_full_bootstrap_material_open_verify_envelope,
    fill = 0xC5,
    wrong_circuit = "soracloud_fhe_full_bootstrap_material_v2",
    wrong_schema = b"soracloud:fhe-full-bootstrap-material:public-inputs:v2",
    check_vk_hash = false,
);

public_input_shape_replay_test!(
    fhe_full_bootstrap_material_proof_validate_rejects_public_input_shape_replay,
    sample = sample_fhe_full_bootstrap_material_proof,
    replace = replace_fhe_full_bootstrap_material_open_verify_envelope,
    other_statement = 21,
);

open_verify_bounds_test!(
    fhe_full_bootstrap_material_proof_open_verify_bounds_match_published_caps,
    bounds = soracloud_fhe_full_bootstrap_material_proof_open_verify_bounds,
    circuit = SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
    schema = SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
    max_wrapper = SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_MAX_STARK_WRAPPER_BYTES,
);

oversized_proof_payload_test!(
    fhe_full_bootstrap_material_proof_validate_rejects_oversized_proof_payloads,
    sample = sample_fhe_full_bootstrap_material_proof,
    replace = replace_fhe_full_bootstrap_material_open_verify_envelope,
    circuit = SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
    schema = SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
    max_outer = SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_MAX_OPEN_VERIFY_BYTES,
    max_wrapper = SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_MAX_STARK_WRAPPER_BYTES,
    max_native = SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
    fill = 0xC5,
);
attachment_metadata_drift_test!(
    fhe_full_bootstrap_material_proof_validate_rejects_attachment_metadata_drift,
    proof = SoracloudFheFullBootstrapMaterialProofV1,
    sample = sample_fhe_full_bootstrap_material_proof,
    alias = "soracloud_fhe_full_bootstrap_material_alias_v1",
    profile_reason = "canonical BFV full-bootstrap",
    check_empty = true,
);

#[test]
fn fhe_full_bootstrap_execution_proof_validate_accepts_canonical_envelope() {
    let proof = sample_fhe_full_bootstrap_execution_proof();
    proof
        .validate()
        .expect("canonical full-bootstrap execution proof validates");

    let envelope = norito::decode_from_bytes::<OpenVerifyEnvelope>(&proof.proof.proof.bytes)
        .expect("decode sample OpenVerifyEnvelope");
    assert_eq!(
        envelope.circuit_id,
        SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1
    );
    assert_eq!(
        envelope.public_inputs,
        SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_PUBLIC_INPUTS_SCHEMA_V1
    );
    assert_eq!(
        soracloud_fhe_full_bootstrap_execution_proof_public_inputs_schema_hash_v1(),
        <[u8; 32]>::from(Hash::new(
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_PUBLIC_INPUTS_SCHEMA_V1
        ))
    );
}

proof_attachment_commitment_test!(
    fhe_full_bootstrap_execution_proof_validate_requires_vk_commitment_and_matching_envelope_hash,
    sample = sample_fhe_full_bootstrap_execution_proof,
    forged = 0x27,
);

open_verify_envelope_drift_test!(
    fhe_full_bootstrap_execution_proof_validate_rejects_open_verify_envelope_drift,
    proof = SoracloudFheFullBootstrapExecutionProofV1,
    sample = sample_fhe_full_bootstrap_execution_proof,
    replace = replace_fhe_full_bootstrap_execution_open_verify_envelope,
    fill = 0xD5,
    wrong_circuit = "soracloud_fhe_full_bootstrap_execution_v2",
    wrong_schema = b"soracloud:fhe-full-bootstrap-execution:public-inputs:v2",
    check_vk_hash = true,
);

public_input_shape_replay_test!(
    fhe_full_bootstrap_execution_proof_validate_rejects_public_input_shape_replay,
    sample = sample_fhe_full_bootstrap_execution_proof,
    replace = replace_fhe_full_bootstrap_execution_open_verify_envelope,
    other_statement = 21,
);

open_verify_bounds_test!(
    fhe_full_bootstrap_execution_proof_open_verify_bounds_match_published_caps,
    bounds = soracloud_fhe_full_bootstrap_execution_proof_open_verify_bounds,
    circuit = SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
    schema = SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
    max_wrapper = SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_MAX_STARK_WRAPPER_BYTES,
);

oversized_proof_payload_test!(
    fhe_full_bootstrap_execution_proof_validate_rejects_oversized_proof_payloads,
    sample = sample_fhe_full_bootstrap_execution_proof,
    replace = replace_fhe_full_bootstrap_execution_open_verify_envelope,
    circuit = SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
    schema = SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
    max_outer = SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_MAX_OPEN_VERIFY_BYTES,
    max_wrapper = SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_MAX_STARK_WRAPPER_BYTES,
    max_native = SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
    fill = 0xD5,
);
attachment_metadata_drift_test!(
    fhe_full_bootstrap_execution_proof_validate_rejects_attachment_metadata_drift,
    proof = SoracloudFheFullBootstrapExecutionProofV1,
    sample = sample_fhe_full_bootstrap_execution_proof,
    alias = "soracloud_fhe_full_bootstrap_execution_alias_v1",
    profile_reason = "canonical BFV full-bootstrap",
    check_empty = false,
);

#[test]
fn rollout_provenance_payload_encodes_canonical_tuple() {
    let governance_tx_hash = sample_hash(1);
    let encoded = encode_rollout_provenance_payload(
        "web_portal",
        "rollout-42",
        true,
        Some(50),
        governance_tx_hash,
    )
    .expect("encode payload");
    let expected = norito::to_bytes(&(
        "web_portal",
        "rollout-42",
        true,
        Some(50u8),
        governance_tx_hash,
    ))
    .expect("encode tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_deploy_provenance_payload_encodes_canonical_tuple() {
    let manifest = sample_agent_apartment_manifest();
    let encoded = encode_agent_deploy_provenance_payload(manifest.clone(), 10_000, Some(500_000))
        .expect("encode payload");
    let expected =
        norito::to_bytes(&(manifest, 10_000u64, Some(500_000u64))).expect("encode tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_lease_renew_provenance_payload_encodes_canonical_tuple() {
    let encoded = encode_agent_lease_renew_provenance_payload("agent-apartment", 20_000)
        .expect("encode payload");
    let expected = norito::to_bytes(&("agent-apartment", 20_000u64)).expect("encode tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_restart_provenance_payload_encodes_canonical_tuple() {
    let encoded =
        encode_agent_restart_provenance_payload("agent-apartment", "apply patched policy")
            .expect("encode payload");
    let expected =
        norito::to_bytes(&("agent-apartment", "apply patched policy")).expect("encode tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_policy_revoke_provenance_payload_encodes_canonical_tuple() {
    let encoded = encode_agent_policy_revoke_provenance_payload(
        "agent-apartment",
        "wallet.spend",
        Some("limit exceeded"),
    )
    .expect("encode payload");
    let expected = norito::to_bytes(&("agent-apartment", "wallet.spend", Some("limit exceeded")))
        .expect("encode tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_wallet_spend_provenance_payload_encodes_canonical_tuple() {
    let amount = xor_quantity_from_nanos(1_250_000);
    let encoded = encode_agent_wallet_spend_provenance_payload(
        "agent-apartment",
        "61CtjvNd9T3THAR65GsMVHr82Bjc",
        &amount,
    )
    .expect("encode payload");
    let expected = norito::to_bytes(&("agent-apartment", "61CtjvNd9T3THAR65GsMVHr82Bjc", amount))
        .expect("encode tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_wallet_approve_provenance_payload_encodes_canonical_tuple() {
    let encoded = encode_agent_wallet_approve_provenance_payload("agent-apartment", "spend-req-9")
        .expect("encode payload");
    let expected = norito::to_bytes(&("agent-apartment", "spend-req-9")).expect("encode tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_message_send_provenance_payload_encodes_canonical_tuple() {
    let encoded = encode_agent_message_send_provenance_payload(
        "apartment-a",
        "apartment-b",
        "ops",
        "{\"ping\":true}",
    )
    .expect("encode payload");
    let expected = norito::to_bytes(&("apartment-a", "apartment-b", "ops", "{\"ping\":true}"))
        .expect("encode tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_message_ack_provenance_payload_encodes_canonical_tuple() {
    let encoded = encode_agent_message_ack_provenance_payload("agent-apartment", "msg-1")
        .expect("encode payload");
    let expected = norito::to_bytes(&("agent-apartment", "msg-1")).expect("encode tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_artifact_allow_provenance_payload_encodes_canonical_tuple() {
    let encoded = encode_agent_artifact_allow_provenance_payload(
        "agent-apartment",
        "QmArtifactHash",
        Some("QmProvenanceHash"),
    )
    .expect("encode payload");
    let expected = norito::to_bytes(&(
        "agent-apartment",
        "QmArtifactHash",
        Some("QmProvenanceHash"),
    ))
    .expect("encode tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn agent_autonomy_run_provenance_payload_encodes_canonical_tuple() {
    let encoded = encode_agent_autonomy_run_provenance_payload(
        "agent-apartment",
        "QmArtifactHash",
        Some("QmProvenanceHash"),
        42_000,
        "nightly-retrain",
        Some("{\"inputs\":[\"alpha\",\"beta\"]}"),
    )
    .expect("encode payload");
    let expected = norito::to_bytes(&(
        "agent-apartment",
        "QmArtifactHash",
        Some("QmProvenanceHash"),
        42_000u64,
        "nightly-retrain",
        canonical_agent_workflow_input_json_for_payload(Some("{\"inputs\":[\"alpha\",\"beta\"]}"))
            .as_deref(),
    ))
    .expect("encode tuple");
    assert_eq!(encoded, expected);
}
