#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_material_audited_prover_rejects_air_root_query_downgrade() {
    let fixture = MaterialAuditFixture::new();
    let mut downgraded_package = fixture.package.clone();
    downgraded_package
        .record
        .evidence
        .proof_profile
        .binds_fri_queries_to_air_commitment_roots = false;

    MaterialAuditProofCase {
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
fn soracloud_fhe_full_bootstrap_material_audited_prover_rejects_role_spliced_artifacts() {
    let fixture = MaterialAuditFixture::new();
    let mut role_spliced_artifacts = fixture.artifacts.clone();
    role_spliced_artifacts.sample_extraction_key =
        encode_bfv_full_bootstrap_circuit_artifact_payload_v1(
            &fixture.params,
            1,
            BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
            b"role-spliced-soracloud-material-audited-prover-sample-extraction",
        )
        .expect_value();
    let mut role_spliced_evaluation_keys = fixture.evaluation_keys.clone();
    role_spliced_evaluation_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material
        .as_mut()
        .expect_value()
        .sample_extraction_key_digest = Hash::new(&role_spliced_artifacts.sample_extraction_key);

    MaterialAuditProofCase {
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
fn soracloud_fhe_full_bootstrap_material_audited_prover_rejects_stale_proof_key_artifacts() {
    let MaterialAuditFixture {
        params,
        evaluation_keys,
        artifacts,
        transcript,
        verifier_key: vk_box,
        reviewer_key_pair,
        package: release_audit_package,
        package_digest: release_audit_package_digest,
    } = MaterialAuditFixture::new();
    let full_bootstrap_material = evaluation_keys
        .bootstrap_key
        .as_ref()
        .and_then(|bootstrap_key| bootstrap_key.full_bootstrap_material.as_ref())
        .expect_value();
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
    let stale_evaluator_artifact_set_digest = Hash::new(
        b"retargeted Core material-audited full-bootstrap proof-key evaluator artifact set digest v1",
    );
    assert_ne!(
        stale_evaluator_artifact_set_digest, evaluator_artifact_set_digest,
        "stale proof-key artifacts must target a different evaluator artifact set"
    );
    let execution_vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let stale_prover_key_material =
        encode_bfv_full_bootstrap_native_stark_fri_prover_key_material_v1(
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
        )
        .expect_value();
    let stale_verifier_key_material =
        sample_full_bootstrap_native_verifier_material_for_core_vk(&execution_vk_box);
    let (stale_prover_key_artifact, stale_verifier_key_artifact) =
        sample_full_bootstrap_proof_key_artifact_payloads(
            &params,
            full_bootstrap_material.proof_public_input_schema_digest,
            stale_evaluator_artifact_set_digest,
            &stale_prover_key_material,
            &stale_verifier_key_material,
        );
    let audit_case = MaterialAuditProofCase {
        params: &params,
        evaluation_keys: &evaluation_keys,
        artifacts: &artifacts,
        transcript: &transcript,
        verifier_key: &vk_box,
        package: &release_audit_package,
        package_digest: release_audit_package_digest,
        reviewer_id: "sora-zk-audit-wg-2026",
        reviewer_public_key: reviewer_key_pair.public_key(),
    };

    let mut stale_prover_artifacts = artifacts.clone();
    stale_prover_artifacts.prover_key = stale_prover_key_artifact;
    MaterialAuditProofCase {
        artifacts: &stale_prover_artifacts,
        ..audit_case
    }
    .assert_rejected(&["release audit package failed validation", "artifact"]);

    let mut stale_verifier_artifacts = artifacts.clone();
    stale_verifier_artifacts.verifier_key = stale_verifier_key_artifact;
    MaterialAuditProofCase {
        artifacts: &stale_verifier_artifacts,
        ..audit_case
    }
    .assert_rejected(&["release audit package failed validation", "artifact"]);
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_material_audited_prover_rejects_untrusted_or_stale_package() {
    let MaterialAuditFixture {
        params,
        evaluation_keys,
        artifacts,
        transcript,
        verifier_key: vk_box,
        reviewer_key_pair,
        package: release_audit_package,
        package_digest: release_audit_package_digest,
    } = MaterialAuditFixture::new();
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
    let audit_case = MaterialAuditProofCase {
        params: &params,
        evaluation_keys: &evaluation_keys,
        artifacts: &artifacts,
        transcript: &transcript,
        verifier_key: &vk_box,
        package: &release_audit_package,
        package_digest: release_audit_package_digest,
        reviewer_id: "sora-zk-audit-wg-2026",
        reviewer_public_key: reviewer_key_pair.public_key(),
    };

    MaterialAuditProofCase {
        reviewer_id: "sora-zk-audit-wg-2026-untrusted",
        ..audit_case
    }
    .assert_rejected(&["release audit package failed validation", "reviewer id"]);

    let other_reviewer_key_pair = checked_keypair();
    MaterialAuditProofCase {
        reviewer_public_key: other_reviewer_key_pair.public_key(),
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "reviewer public key",
    ]);

    MaterialAuditProofCase {
        package_digest: Hash::new(b"stale-material-release-audit-package-digest"),
        ..audit_case
    }
    .assert_rejected(&["release audit package digest mismatch"]);

    let mut report_tamper_package = release_audit_package.clone();
    report_tamper_package
        .audit_report_bytes
        .extend_from_slice(b"; material proof report byte tamper after signing");
    MaterialAuditProofCase {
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
        .extend_from_slice(b"; material proof archive byte tamper after signing");
    MaterialAuditProofCase {
        package: &archive_tamper_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "release audit evidence archive bytes digest mismatch",
    ]);

    let wrong_vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    MaterialAuditProofCase {
        verifier_key: &wrong_vk_box,
        package_digest: Hash::new(b"stale-material-release-audit-package-digest-retargeted-vk"),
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
        MaterialAuditProofCase {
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
        MaterialAuditProofCase {
            package_digest: digest,
            ..audit_case
        }
        .assert_rejected(&["release audit package failed validation", expected]);
    }

    let mut stale_transcript = transcript.clone();
    let (_stale_secret_key, stale_public_key, _stale_relinearization_key) = keygen_from_seed(
        &params,
        b"soracloud-fhe-material-audited-stale-transcript-keygen",
    )
    .expect_value();
    stale_transcript.public_key = stale_public_key;
    MaterialAuditProofCase {
        transcript: &stale_transcript,
        ..audit_case
    }
    .assert_rejected(&["refresh transcript public-key digest"]);

    let mut rejected_manifest_package = release_audit_package.clone();
    rejected_manifest_package.manifest.verdict =
        iroha_crypto::fhe_bfv::BfvFullBootstrapReleaseAuditVerdictV1::Rejected;
    MaterialAuditProofCase {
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
    MaterialAuditProofCase {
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
    MaterialAuditProofCase {
        package: &zero_archive_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "must not be all zero",
    ]);

    let short_report_bytes = [
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1,
        b"reviewed".as_slice(),
    ]
    .concat();
    let short_report_package = signed_full_bootstrap_release_audit_package_with_artifact_bytes(
        &params,
        &evaluation_keys,
        &artifacts,
        short_report_bytes,
        valid_audit_archive_bytes.clone(),
        &reviewer_key_pair,
    );
    MaterialAuditProofCase {
        package: &short_report_package,
        ..audit_case
    }
    .assert_rejected(&["release audit package failed validation", "below minimum"]);

    let whitespace_nested_report_bytes = [
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1,
        b" \n\t".as_slice(),
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1,
        b"nested audit archive header hidden in material report body",
    ]
    .concat();
    let whitespace_nested_report_package =
        signed_full_bootstrap_release_audit_package_with_artifact_bytes(
            &params,
            &evaluation_keys,
            &artifacts,
            whitespace_nested_report_bytes,
            valid_audit_archive_bytes.clone(),
            &reviewer_key_pair,
        );
    MaterialAuditProofCase {
        package: &whitespace_nested_report_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "audit artifact header",
    ]);

    let delayed_nested_report_body = [
        b"soracloud-core-full-bootstrap-delayed-material-audit-report-prefix ",
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1,
        b"nested audit archive header hidden after material report body text",
    ]
    .concat();
    let delayed_nested_report_bytes = [
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1,
        delayed_nested_report_body.as_slice(),
    ]
    .concat();
    let delayed_nested_report_package =
        signed_full_bootstrap_release_audit_package_with_artifact_bytes(
            &params,
            &evaluation_keys,
            &artifacts,
            delayed_nested_report_bytes,
            valid_audit_archive_bytes.clone(),
            &reviewer_key_pair,
        );
    MaterialAuditProofCase {
        package: &delayed_nested_report_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "audit artifact header",
    ]);

    let mut delayed_placeholder_report_body = vec![b' '; 544];
    delayed_placeholder_report_body
        .extend_from_slice(b" delayed placeholder material audit report");
    let delayed_placeholder_report_bytes = [
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1,
        delayed_placeholder_report_body.as_slice(),
    ]
    .concat();
    let delayed_placeholder_report_package =
        signed_full_bootstrap_release_audit_package_with_artifact_bytes(
            &params,
            &evaluation_keys,
            &artifacts,
            delayed_placeholder_report_bytes,
            valid_audit_archive_bytes.clone(),
            &reviewer_key_pair,
        );
    let err = iroha_crypto::fhe_bfv::validate_bfv_full_bootstrap_release_audit_package_v1(
        &delayed_placeholder_report_package,
    )
    .expect_error();
    assert!(
        format!("{err:?}").contains("placeholder audit artifact"),
        "unexpected delayed placeholder package error: {err:?}"
    );
    MaterialAuditProofCase {
        package: &delayed_placeholder_report_package,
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
        let mut delayed_sentinel_report_body = vec![b' '; 544];
        delayed_sentinel_report_body.extend_from_slice(b" delayed ");
        delayed_sentinel_report_body.extend_from_slice(sentinel);
        delayed_sentinel_report_body.extend_from_slice(b" material audit report");
        let delayed_sentinel_report_bytes = [
            iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1,
            delayed_sentinel_report_body.as_slice(),
        ]
        .concat();
        let delayed_sentinel_report_package =
            signed_full_bootstrap_release_audit_package_with_artifact_bytes(
                &params,
                &evaluation_keys,
                &artifacts,
                delayed_sentinel_report_bytes,
                valid_audit_archive_bytes.clone(),
                &reviewer_key_pair,
            );
        MaterialAuditProofCase {
            package: &delayed_sentinel_report_package,
            ..audit_case
        }
        .assert_rejected(&[
            "release audit package failed validation",
            "placeholder audit artifact",
        ]);
    }

    let unheadered_report_package = signed_full_bootstrap_release_audit_package_with_artifact_bytes(
        &params,
        &evaluation_keys,
        &artifacts,
        b"soracloud-core-full-bootstrap-audit-report-without-header".to_vec(),
        valid_audit_archive_bytes.clone(),
        &reviewer_key_pair,
    );
    MaterialAuditProofCase {
        package: &unheadered_report_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "canonical v1 header",
    ]);

    let err = try_signed_full_bootstrap_release_audit_package_with_artifact_bytes(
        &params,
        &evaluation_keys,
        &artifacts,
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1.to_vec(),
        valid_audit_archive_bytes.clone(),
        &reviewer_key_pair,
    )
    .expect_error();
    assert_bfv_error_contains(&err, "header-only");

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
    MaterialAuditProofCase {
        package: &copied_body_package,
        ..audit_case
    }
    .assert_rejected(&[
        "release audit package failed validation",
        "distinct from evidence archive body",
    ]);

    let (other_secret_key, _other_public_key, _other_relinearization_key) = keygen_from_seed(
        &params,
        b"soracloud-fhe-stale-material-release-audit-package-keygen",
    )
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
    MaterialAuditProofCase {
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
fn soracloud_fhe_full_bootstrap_material_audited_prover_rejects_malformed_evaluation_key_context() {
    let fixture = MaterialAuditFixture::new();
    let audit_case = fixture.proof_case();

    let mut missing_bootstrap_keys = fixture.evaluation_keys.clone();
    missing_bootstrap_keys.bootstrap_key = None;
    MaterialAuditProofCase {
        evaluation_keys: &missing_bootstrap_keys,
        ..audit_case
    }
    .assert_rejected(&["requires bootstrap key material"]);

    let mut refresh_only_keys = fixture.evaluation_keys.clone();
    refresh_only_keys.bootstrap_key.as_mut().expect_value().mode =
        BfvBootstrapKeyMode::RefreshOnlyV1;
    MaterialAuditProofCase {
        evaluation_keys: &refresh_only_keys,
        ..audit_case
    }
    .assert_rejected(&["requires FullBootstrapV1 bootstrap key material"]);

    let mut missing_material_keys = fixture.evaluation_keys.clone();
    missing_material_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .full_bootstrap_material = None;
    MaterialAuditProofCase {
        evaluation_keys: &missing_material_keys,
        ..audit_case
    }
    .assert_rejected(&["requires governed full-bootstrap material"]);

    let mut missing_public_key_digest_keys = fixture.evaluation_keys.clone();
    missing_public_key_digest_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .public_key_digest = None;
    MaterialAuditProofCase {
        evaluation_keys: &missing_public_key_digest_keys,
        ..audit_case
    }
    .assert_rejected(&["requires governed bootstrap public-key digest"]);

    let mut stale_public_key_digest_keys = fixture.evaluation_keys.clone();
    stale_public_key_digest_keys
        .bootstrap_key
        .as_mut()
        .expect_value()
        .public_key_digest = Some(Hash::new(b"stale-material-governed-bootstrap-public-key"));
    MaterialAuditProofCase {
        evaluation_keys: &stale_public_key_digest_keys,
        ..audit_case
    }
    .assert_rejected(&["refresh transcript public-key digest"]);

    let mut all_zero_seed_transcript = fixture.transcript.clone();
    all_zero_seed_transcript.rotation_transcripts[0].seed =
        vec![0; BFV_REFRESH_TRANSCRIPT_SEED_MAX_BYTES];
    MaterialAuditProofCase {
        transcript: &all_zero_seed_transcript,
        ..audit_case
    }
    .assert_rejected(&["refresh transcript", "rotation_transcripts.seed"]);

    let mut stale_package_with_all_zero_transcript = fixture.package.clone();
    stale_package_with_all_zero_transcript.record_digest =
        Hash::new(b"stale-material-package-digest-behind-transcript-inventory-error");
    let err =
        prove_soracloud_fhe_full_bootstrap_material_proof_for_evaluation_keys_with_release_audit_v1(
            &fixture.params,
            &fixture.evaluation_keys,
            &fixture.artifacts,
            &all_zero_seed_transcript,
            &fixture.verifier_key,
            &stale_package_with_all_zero_transcript,
            fixture.package_digest,
            "sora-zk-audit-wg-2026",
            fixture.reviewer_key_pair.public_key(),
        )
        .expect_error();
    let debug = format!("{err:?}");
    assert_invalid_parameter_contains(err.clone(), "refresh transcript");
    assert_invalid_parameter_contains(err, "rotation_transcripts.seed");
    assert!(
        !debug.contains("release audit package failed validation"),
        "transcript inventory diagnostics must not be masked by stale package validation: {debug}"
    );

    let mut stale_transcript_body = fixture.transcript.clone();
    stale_transcript_body.rotation_transcripts[0]
        .seed
        .extend_from_slice(b"-stale-material-audited-prover");
    MaterialAuditProofCase {
        transcript: &stale_transcript_body,
        ..audit_case
    }
    .assert_rejected(&["refresh transcript"]);
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_material_audited_prover_rejects_wrong_verifier_key() {
    let fixture = MaterialAuditFixture::new();
    let wrong_verifier_key = sample_fhe_full_bootstrap_execution_vk_box();
    MaterialAuditProofCase {
        verifier_key: &wrong_verifier_key,
        ..fixture.proof_case()
    }
    .assert_rejected(&["circuit id mismatch"]);
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_material_prover_emits_valid_native_air_proof() {
    let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let input_material = sample_full_bootstrap_material_proof_input_material();

    let proof = prove_soracloud_fhe_full_bootstrap_material_proof_from_input_material_v1(
        &input_material,
        &vk_box,
    )
    .expect_value();
    proof.validate().expect_value();
    assert_eq!(proof.statement_hash, input_material.statement_hash);
    let envelope = full_bootstrap_material_proof_attachment_envelope(&proof.proof).expect_value();
    assert_eq!(
        envelope.circuit_id,
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1
    );
    let open: StarkFriOpenProofV1 = norito::decode_canonical(&envelope.proof_bytes).expect_value();
    let native: crate::zk_stark::StarkVerifyEnvelopeV1 =
        norito::decode_canonical(&open.envelope_bytes).expect_value();
    assert_eq!(
        native.transcript_label,
        FHE_FULL_BOOTSTRAP_MATERIAL_NATIVE_AIR_TRANSCRIPT_LABEL_V1
    );
    let air = native.proof.air.as_ref().expect_value();
    assert_eq!(
        air.circuit_id,
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1
    );
    assert_eq!(
        air.public_digest,
        <[u8; Hash::LENGTH]>::from(proof.statement_hash)
    );
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let rewrapped_under_alternate_ambient = {
        let _guard = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        soracloud_fhe_full_bootstrap_material_proof_from_native_air_envelope_v1(
            input_material.statement_hash,
            &vk_box,
            open.envelope_bytes.clone(),
        )
        .expect_value()
    };
    assert_eq!(
        rewrapped_under_alternate_ambient.proof.proof.bytes, proof.proof.proof.bytes,
        "material proof wrapper bytes must be ambient-layout independent"
    );
    assert_eq!(
        rewrapped_under_alternate_ambient.proof.envelope_hash, proof.proof.envelope_hash,
        "material proof envelope hash must be ambient-layout independent"
    );

    let mut auxiliary_composition_native = native.clone();
    attach_full_bootstrap_bfv_native_air_composition_values(&mut auxiliary_composition_native);
    let err = soracloud_fhe_full_bootstrap_material_proof_from_native_air_envelope_v1(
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
        <[u8; Hash::LENGTH]>::from(Hash::new(b"stale-material-native-air-public-digest"));
    let err = soracloud_fhe_full_bootstrap_material_proof_from_native_air_envelope_v1(
        input_material.statement_hash,
        &vk_box,
        norito::to_bytes(&wrong_public_digest_native).expect_value(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "native AIR public digest mismatch");

    let mut wrong_transcript_native = native;
    wrong_transcript_native.transcript_label =
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_AIR_TRANSCRIPT_LABEL_V1.to_owned();
    let err = soracloud_fhe_full_bootstrap_material_proof_from_native_air_envelope_v1(
        input_material.statement_hash,
        &vk_box,
        norito::to_bytes(&wrong_transcript_native).expect_value(),
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "native AIR transcript label mismatch");
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_material_native_air_builder_replays_context_before_wrap() {
    let input_material = sample_full_bootstrap_material_proof_input_material();
    let material_air_context =
        soracloud_fhe_full_bootstrap_material_native_air_context_v1(&input_material).expect_value();
    let envelope_bytes =
        build_soracloud_fhe_full_bootstrap_material_native_air_envelope_bytes_from_input_material_v1(
            &input_material,
        )
        .expect_value();
    validate_soracloud_fhe_full_bootstrap_material_native_air_envelope_bytes_for_context_v1(
        "FHE full-bootstrap material proof",
        &envelope_bytes,
        input_material.statement_hash,
        &material_air_context,
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
    )
    .expect_value();

    let mut trace_root_drift: crate::zk_stark::StarkVerifyEnvelopeV1 =
        norito::decode_from_bytes(&envelope_bytes).expect_value();
    trace_root_drift
        .proof
        .air
        .as_mut()
        .expect_value()
        .trace_root = [0xB8; Hash::LENGTH];
    let trace_root_drift_bytes = norito::to_bytes(&trace_root_drift).expect_value();
    let err =
        validate_soracloud_fhe_full_bootstrap_material_native_air_envelope_bytes_for_context_v1(
            "FHE full-bootstrap material proof",
            &trace_root_drift_bytes,
            input_material.statement_hash,
            &material_air_context,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "trace root does not match governed material");

    let mut composition_root_drift: crate::zk_stark::StarkVerifyEnvelopeV1 =
        norito::decode_from_bytes(&envelope_bytes).expect_value();
    let drifted_composition_root = [0xC7; Hash::LENGTH];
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
        validate_soracloud_fhe_full_bootstrap_material_native_air_envelope_bytes_for_context_v1(
            "FHE full-bootstrap material proof",
            &composition_root_drift_bytes,
            input_material.statement_hash,
            &material_air_context,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "composition root does not match governed material");

    let mut base_root_mismatch: crate::zk_stark::StarkVerifyEnvelopeV1 =
        norito::decode_from_bytes(&envelope_bytes).expect_value();
    base_root_mismatch
        .proof
        .commits
        .roots
        .first_mut()
        .expect_value()
        .copy_from_slice(&[0xC9; Hash::LENGTH]);
    let base_root_mismatch_bytes = norito::to_bytes(&base_root_mismatch).expect_value();
    let err =
        validate_soracloud_fhe_full_bootstrap_material_native_air_envelope_bytes_for_context_v1(
            "FHE full-bootstrap material proof",
            &base_root_mismatch_bytes,
            input_material.statement_hash,
            &material_air_context,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "composition root mismatch");

    let mut opening_row_drift: crate::zk_stark::StarkVerifyEnvelopeV1 =
        norito::decode_from_bytes(&envelope_bytes).expect_value();
    let first_opening_row = &mut opening_row_drift
        .proof
        .air
        .as_mut()
        .expect_value()
        .openings
        .first_mut()
        .expect_value()
        .row;
    first_opening_row[2] ^= 0x01;
    let opening_row_drift_bytes = norito::to_bytes(&opening_row_drift).expect_value();
    let err =
        validate_soracloud_fhe_full_bootstrap_material_native_air_envelope_bytes_for_context_v1(
            "FHE full-bootstrap material proof",
            &opening_row_drift_bytes,
            input_material.statement_hash,
            &material_air_context,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "row does not match governed material");

    let mut opening_next_row_drift: crate::zk_stark::StarkVerifyEnvelopeV1 =
        norito::decode_from_bytes(&envelope_bytes).expect_value();
    let first_opening_next_row = &mut opening_next_row_drift
        .proof
        .air
        .as_mut()
        .expect_value()
        .openings
        .first_mut()
        .expect_value()
        .next_row;
    first_opening_next_row[2] ^= 0x01;
    let opening_next_row_drift_bytes = norito::to_bytes(&opening_next_row_drift).expect_value();
    let err =
        validate_soracloud_fhe_full_bootstrap_material_native_air_envelope_bytes_for_context_v1(
            "FHE full-bootstrap material proof",
            &opening_next_row_drift_bytes,
            input_material.statement_hash,
            &material_air_context,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "next row does not match governed material");

    let mut opening_composition_drift: crate::zk_stark::StarkVerifyEnvelopeV1 =
        norito::decode_from_bytes(&envelope_bytes).expect_value();
    let first_opening = opening_composition_drift
        .proof
        .air
        .as_mut()
        .expect_value()
        .openings
        .first_mut()
        .expect_value();
    first_opening.composition_value = if first_opening.composition_value == 0 {
        1
    } else {
        first_opening.composition_value - 1
    };
    let opening_composition_drift_bytes =
        norito::to_bytes(&opening_composition_drift).expect_value();
    let err =
        validate_soracloud_fhe_full_bootstrap_material_native_air_envelope_bytes_for_context_v1(
            "FHE full-bootstrap material proof",
            &opening_composition_drift_bytes,
            input_material.statement_hash,
            &material_air_context,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "composition value does not match governed material");

    let mut opening_index_retarget: crate::zk_stark::StarkVerifyEnvelopeV1 =
        norito::decode_from_bytes(&envelope_bytes).expect_value();
    let first_opening = opening_index_retarget
        .proof
        .air
        .as_mut()
        .expect_value()
        .openings
        .first_mut()
        .expect_value();
    first_opening.index = if first_opening.index == 0 { 1 } else { 0 };
    let opening_index_retarget_bytes = norito::to_bytes(&opening_index_retarget).expect_value();
    let err =
        validate_soracloud_fhe_full_bootstrap_material_native_air_envelope_bytes_for_context_v1(
            "FHE full-bootstrap material proof",
            &opening_index_retarget_bytes,
            input_material.statement_hash,
            &material_air_context,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "FRI query/opening index mismatch");

    let mut opening_short_row_path: crate::zk_stark::StarkVerifyEnvelopeV1 =
        norito::decode_from_bytes(&envelope_bytes).expect_value();
    opening_short_row_path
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
    let opening_short_row_path_bytes = norito::to_bytes(&opening_short_row_path).expect_value();
    let err =
        validate_soracloud_fhe_full_bootstrap_material_native_air_envelope_bytes_for_context_v1(
            "FHE full-bootstrap material proof",
            &opening_short_row_path_bytes,
            input_material.statement_hash,
            &material_air_context,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "row Merkle path depth mismatch");

    let mut opening_row_path_drift: crate::zk_stark::StarkVerifyEnvelopeV1 =
        norito::decode_from_bytes(&envelope_bytes).expect_value();
    opening_row_path_drift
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
    let opening_row_path_drift_bytes = norito::to_bytes(&opening_row_path_drift).expect_value();
    let err =
        validate_soracloud_fhe_full_bootstrap_material_native_air_envelope_bytes_for_context_v1(
            "FHE full-bootstrap material proof",
            &opening_row_path_drift_bytes,
            input_material.statement_hash,
            &material_air_context,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_MAX_NATIVE_ENVELOPE_BYTES,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "Merkle commitment failed validation");
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_material_native_air_composition_binds_row_digest_material() {
    let input_material = sample_full_bootstrap_material_proof_input_material();
    let material_air_context =
        soracloud_fhe_full_bootstrap_material_native_air_context_v1(&input_material).expect_value();
    let canonical_values = soracloud_fhe_full_bootstrap_material_native_air_composition_values_v1(
        input_material.statement_hash,
        material_air_context.input_material_digest,
        &material_air_context.expected_trace_rows,
    )
    .expect_value();
    assert_eq!(
        canonical_values, material_air_context.expected_composition_values,
        "context composition values must come from the checked material rows"
    );

    let mut missing_row = material_air_context.expected_trace_rows.clone();
    missing_row.pop();
    let err = soracloud_fhe_full_bootstrap_material_native_air_composition_values_v1(
        input_material.statement_hash,
        material_air_context.input_material_digest,
        &missing_row,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "row count mismatch");

    let mut wrong_kind_row = material_air_context.expected_trace_rows.clone();
    wrong_kind_row[0][0] = wrong_kind_row[0][0].saturating_add(1);
    let err = soracloud_fhe_full_bootstrap_material_native_air_composition_values_v1(
        input_material.statement_hash,
        material_air_context.input_material_digest,
        &wrong_kind_row,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "row kind mismatch");

    let mut wrong_statement_row = material_air_context.expected_trace_rows.clone();
    wrong_statement_row[0][2] ^= 1;
    let err = soracloud_fhe_full_bootstrap_material_native_air_composition_values_v1(
        input_material.statement_hash,
        material_air_context.input_material_digest,
        &wrong_statement_row,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "row statement digest mismatch");

    let mut wrong_input_digest_row = material_air_context.expected_trace_rows.clone();
    wrong_input_digest_row[0][6] ^= 1;
    let err = soracloud_fhe_full_bootstrap_material_native_air_composition_values_v1(
        input_material.statement_hash,
        material_air_context.input_material_digest,
        &wrong_input_digest_row,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "row input material digest mismatch");

    let mut wrong_seed_row = material_air_context.expected_trace_rows.clone();
    wrong_seed_row[0][10] ^= 1;
    let err = soracloud_fhe_full_bootstrap_material_native_air_composition_values_v1(
        input_material.statement_hash,
        material_air_context.input_material_digest,
        &wrong_seed_row,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "row seed mismatch");

    let mut non_field_row = material_air_context.expected_trace_rows.clone();
    non_field_row[0][13] =
        iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_GOLDILOCKS_MODULUS_V1;
    let err = soracloud_fhe_full_bootstrap_material_native_air_composition_values_v1(
        input_material.statement_hash,
        material_air_context.input_material_digest,
        &non_field_row,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "non-canonical field element");

    let mut wrong_index_row = material_air_context.expected_trace_rows.clone();
    wrong_index_row[1][1] = wrong_index_row[1][1].saturating_add(1);
    let err = soracloud_fhe_full_bootstrap_material_native_air_composition_values_v1(
        input_material.statement_hash,
        material_air_context.input_material_digest,
        &wrong_index_row,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "row index mismatch");
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_material_prover_rejects_input_material_digest_aliases() {
    let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let input_material = sample_full_bootstrap_material_proof_input_material();
    let canonical_digest =
        bfv_full_bootstrap_material_proof_input_material_digest_v1(&input_material).expect_value();

    for (digest, label) in [
        (input_material.statement_hash, "public statement hash"),
        (Hash::prehashed([0_u8; Hash::LENGTH]), "zero digest"),
        (
            Hash::new(b"stale-soracloud-material-proof-input-package-digest"),
            "stale package digest",
        ),
    ] {
        assert_ne!(
            digest, canonical_digest,
            "{label} must not equal the canonical material input package digest",
        );
        let err =
            prove_soracloud_fhe_full_bootstrap_material_proof_from_input_material_with_digest_v1(
                &input_material,
                &vk_box,
                digest,
            )
            .expect_error();
        assert_invalid_parameter_contains(err, "input material digest mismatch");
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_material_prover_rejects_stale_input_material_fields() {
    let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let mut stale_statement = sample_full_bootstrap_material_proof_input_material();
    stale_statement.statement_hash =
        Hash::new(b"stale-soracloud-full-bootstrap-material-proof-input-statement");
    let mut stale_artifacts = sample_full_bootstrap_material_proof_input_material();
    stale_artifacts
        .artifact_bundle
        .accumulator
        .extend_from_slice(b"stale material prover artifact bundle");

    for (input_material, expected_error) in [
        (
            stale_statement,
            "material proof input material statement hash mismatch",
        ),
        (stale_artifacts, "artifact bundle failed validation"),
    ] {
        let error = prove_soracloud_fhe_full_bootstrap_material_proof_from_input_material_v1(
            &input_material,
            &vk_box,
        )
        .expect_error();
        assert_invalid_parameter_contains(error, expected_error);
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn full_bootstrap_material_hash_only_prover_rejects_invalid_and_unavailable_cases() {
    let cases = [
        (
            Hash::prehashed([0_u8; Hash::LENGTH]),
            sample_fhe_full_bootstrap_material_stark_vk_box(),
            "statement hash must not be zero",
        ),
        (
            Hash::new(b"full-bootstrap-material-prover-wrong-circuit-vk"),
            sample_fhe_full_bootstrap_execution_vk_box(),
            "circuit id mismatch",
        ),
        (
            Hash::new(b"full-bootstrap-material-hash-only-valid-shape"),
            sample_fhe_full_bootstrap_material_stark_vk_box(),
            FHE_FULL_BOOTSTRAP_DEDICATED_PROVER_UNAVAILABLE,
        ),
    ];
    for (statement_hash, verifier_key, expected_error) in cases {
        let error =
            prove_soracloud_fhe_full_bootstrap_material_proof_v1(statement_hash, &verifier_key)
                .expect_error();
        assert_invalid_parameter_contains(error, expected_error);
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_material_proof_rejects_generic_binding_air_active_verifier()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let mut policy = sample_fhe_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest =
        Some(Hash::new(b"full-bootstrap-material-statement"));
    let statement_hash = policy
        .full_bootstrap_material_proof_statement_digest
        .expect_value();
    let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let (_vk_id, vk_commitment) =
        install_fhe_full_bootstrap_material_verifier_record(&mut stx, vk_box.clone());
    assert_eq!(vk_commitment, crate::zk::hash_vk(&vk_box));
    let proof = sample_full_bootstrap_material_binding_air_proof(statement_hash, &vk_box);
    enable_stark_sample_proof_quotas(&mut stx, &[proof.proof.proof.bytes.len()]);

    let err = verify_soracloud_fhe_full_bootstrap_material_proof(
        &mut stx,
        &policy,
        Some(statement_hash),
        Some(&proof),
        None,
        true,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, FHE_FULL_BOOTSTRAP_GENERIC_BINDING_AIR_REJECTED);
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_material_proof_accepts_native_air_active_verifier()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let (_vk_id, vk_commitment) =
        install_fhe_full_bootstrap_material_verifier_record(&mut stx, vk_box.clone());
    let input_material = sample_full_bootstrap_material_proof_input_material();
    let proof = prove_soracloud_fhe_full_bootstrap_material_proof_from_input_material_v1(
        &input_material,
        &vk_box,
    )
    .expect_value();
    assert_eq!(proof.proof.vk_commitment, Some(vk_commitment));
    let mut policy = sample_fhe_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest = Some(input_material.statement_hash);
    let material_air_context =
        soracloud_fhe_full_bootstrap_material_native_air_context_v1(&input_material).expect_value();
    enable_stark_sample_proof_quotas(&mut stx, &[proof.proof.proof.bytes.len()]);

    verify_soracloud_fhe_full_bootstrap_material_proof(
        &mut stx,
        &policy,
        Some(input_material.statement_hash),
        Some(&proof),
        Some(&material_air_context),
        true,
    )
    .expect_value();
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_material_proof_rejects_native_air_when_stark_disabled()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let (_vk_id, vk_commitment) =
        install_fhe_full_bootstrap_material_verifier_record(&mut stx, vk_box.clone());
    let input_material = sample_full_bootstrap_material_proof_input_material();
    let proof = prove_soracloud_fhe_full_bootstrap_material_proof_from_input_material_v1(
        &input_material,
        &vk_box,
    )
    .expect_value();
    assert_eq!(proof.proof.vk_commitment, Some(vk_commitment));
    let mut policy = sample_fhe_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest = Some(input_material.statement_hash);
    let material_air_context =
        soracloud_fhe_full_bootstrap_material_native_air_context_v1(&input_material).expect_value();
    enable_stark_sample_proof_quotas(&mut stx, &[proof.proof.proof.bytes.len()]);
    stx.zk.stark.enabled = false;

    let err = verify_soracloud_fhe_full_bootstrap_material_proof(
        &mut stx,
        &policy,
        Some(input_material.statement_hash),
        Some(&proof),
        Some(&material_air_context),
        true,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "disabled by node configuration");
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_material_proof_accepts_nonce_material_air_domain_tag()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let (_vk_id, vk_commitment) =
        install_fhe_full_bootstrap_material_verifier_record(&mut stx, vk_box.clone());
    let input_material = sample_full_bootstrap_material_proof_input_material();
    let material_air_context =
        soracloud_fhe_full_bootstrap_material_native_air_context_v1(&input_material).expect_value();
    let mut nonce_envelope = None;
    for query_nonce in 1..FHE_FULL_BOOTSTRAP_NATIVE_AIR_QUERY_NONCE_LIMIT {
        let stark_params = soracloud_fhe_full_bootstrap_material_native_air_stark_params_v1(
            input_material.statement_hash,
            material_air_context.input_material_digest,
            query_nonce,
        );
        match crate::zk_stark::prove_stark_fri_air_envelope_from_rows_and_composition_values_bytes(
            stark_params,
            FHE_FULL_BOOTSTRAP_MATERIAL_NATIVE_AIR_TRANSCRIPT_LABEL_V1.to_owned(),
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1.to_owned(),
            <[u8; Hash::LENGTH]>::from(input_material.statement_hash),
            material_air_context.expected_trace_rows.clone(),
            material_air_context.expected_composition_values.clone(),
        ) {
            Ok(envelope_bytes) => {
                nonce_envelope = Some((query_nonce, envelope_bytes));
                break;
            }
            Err(err) if err.contains(crate::zk_stark::STARK_FRI_QUERY_INDEX_REPEATED_ERROR) => {
                continue;
            }
            Err(err) => panic!("nonzero material AIR nonce failed unexpectedly: {err}"),
        }
    }
    let (accepted_nonce, envelope_bytes) = nonce_envelope.expect_value();
    let proof = soracloud_fhe_full_bootstrap_material_proof_from_native_air_envelope_v1(
        input_material.statement_hash,
        &vk_box,
        envelope_bytes,
    )
    .expect_value();
    assert_eq!(proof.proof.vk_commitment, Some(vk_commitment));
    let mut policy = sample_fhe_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest = Some(input_material.statement_hash);
    enable_stark_sample_proof_quotas(&mut stx, &[proof.proof.proof.bytes.len()]);
    verify_soracloud_fhe_full_bootstrap_material_proof(
        &mut stx,
        &policy,
        Some(input_material.statement_hash),
        Some(&proof),
        Some(&material_air_context),
        true,
    )
    .expect_value();

    let mut stale_nonce_proof = proof.clone();
    mutate_full_bootstrap_material_native_stark_envelope(&mut stale_nonce_proof, |native| {
        native.params.domain_tag = soracloud_fhe_full_bootstrap_material_native_air_domain_tag_v1(
            input_material.statement_hash,
            material_air_context.input_material_digest,
            FHE_FULL_BOOTSTRAP_NATIVE_AIR_QUERY_NONCE_LIMIT,
        );
    });
    enable_stark_sample_proof_quotas(&mut stx, &[stale_nonce_proof.proof.proof.bytes.len()]);
    let err = verify_soracloud_fhe_full_bootstrap_material_proof(
        &mut stx,
        &policy,
        Some(input_material.statement_hash),
        Some(&stale_nonce_proof),
        Some(&material_air_context),
        true,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "native material AIR STARK parameter mismatch");

    let mut stale_digest_proof = proof;
    mutate_full_bootstrap_material_native_stark_envelope(&mut stale_digest_proof, |native| {
        native.params.domain_tag = soracloud_fhe_full_bootstrap_material_native_air_domain_tag_v1(
            input_material.statement_hash,
            Hash::new(b"stale-material-native-air-input-digest"),
            accepted_nonce,
        );
    });
    enable_stark_sample_proof_quotas(&mut stx, &[stale_digest_proof.proof.proof.bytes.len()]);
    let err = verify_soracloud_fhe_full_bootstrap_material_proof(
        &mut stx,
        &policy,
        Some(input_material.statement_hash),
        Some(&stale_digest_proof),
        Some(&material_air_context),
        true,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "native material AIR STARK parameter mismatch");
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_material_proof_rejects_native_air_drift() -> Result<(), eyre::Report>
{
    for (tamper, expected_error) in material_native_air_tamper_cases() {
        let state = sample_soracloud_state()?;
        let mut state_block = state.block(sample_block_header());
        let mut stx = state_block.transaction();
        let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
        install_fhe_full_bootstrap_material_verifier_record(&mut stx, vk_box.clone());
        let input_material = sample_full_bootstrap_material_proof_input_material();
        let mut proof = prove_soracloud_fhe_full_bootstrap_material_proof_from_input_material_v1(
            &input_material,
            &vk_box,
        )
        .expect_value();
        mutate_full_bootstrap_material_native_stark_envelope(&mut proof, |native| {
            apply_material_native_air_tamper(native, tamper);
        });
        let mut policy = sample_fhe_policy();
        policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
        policy.full_bootstrap_material_proof_statement_digest = Some(input_material.statement_hash);
        let material_air_context =
            soracloud_fhe_full_bootstrap_material_native_air_context_v1(&input_material)
                .expect_value();
        enable_stark_sample_proof_quotas(&mut stx, &[proof.proof.proof.bytes.len()]);

        let err = verify_soracloud_fhe_full_bootstrap_material_proof(
            &mut stx,
            &policy,
            Some(input_material.statement_hash),
            Some(&proof),
            Some(&material_air_context),
            true,
        )
        .expect_error();
        assert_invalid_parameter_contains(err, expected_error);
    }
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_material_proof_rejects_bfv_native_air_without_context()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let (statement_hash, native) = sample_safe_full_bootstrap_bfv_native_air_envelope(
        b"full-bootstrap-material-bfv-native-air-no-context",
    );
    let mut policy = sample_fhe_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest = Some(statement_hash);
    let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let (_vk_id, vk_commitment) =
        install_fhe_full_bootstrap_material_verifier_record(&mut stx, vk_box);
    let proof =
        sample_full_bootstrap_material_bfv_native_air_proof(statement_hash, vk_commitment, &native);
    enable_stark_sample_proof_quotas(&mut stx, &[proof.proof.proof.bytes.len()]);

    let err = verify_soracloud_fhe_full_bootstrap_material_proof(
        &mut stx,
        &policy,
        Some(statement_hash),
        Some(&proof),
        None,
        true,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "native material AIR context is required");
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
#[allow(clippy::too_many_lines)]
fn soracloud_fhe_full_bootstrap_material_proof_rejects_generic_air_drift()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let mut policy = sample_fhe_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest =
        Some(Hash::new(b"full-bootstrap-material-native-air-drift"));
    let statement_hash = policy
        .full_bootstrap_material_proof_statement_digest
        .expect_value();
    let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let (_vk_id, _vk_commitment) =
        install_fhe_full_bootstrap_material_verifier_record(&mut stx, vk_box.clone());
    let base_proof = sample_full_bootstrap_material_binding_air_proof(statement_hash, &vk_box);
    stx.apply();

    for (tamper, expected_error) in native_air_tamper_cases() {
        let mut proof = base_proof.clone();
        mutate_fhe_native_stark_envelope(&mut proof.proof, |native| {
            apply_native_air_tamper(native, tamper);
        });
        let mut stx = state_block.transaction();
        enable_stark_sample_proof_quotas(&mut stx, &[proof.proof.proof.bytes.len()]);
        let err = verify_soracloud_fhe_full_bootstrap_material_proof(
            &mut stx,
            &policy,
            Some(statement_hash),
            Some(&proof),
            None,
            true,
        )
        .expect_error();
        assert_invalid_parameter_contains(
            err,
            full_bootstrap_material_generic_air_tamper_error(tamper, expected_error),
        );
    }

    Ok(())
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
#[test]
fn soracloud_fhe_full_bootstrap_material_guarded_verifier_rejects_native_air_drift()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let (_vk_id, _vk_commitment) =
        install_fhe_full_bootstrap_material_verifier_record(&mut stx, vk_box.clone());
    let input_material = sample_full_bootstrap_material_proof_input_material();
    let base_proof = prove_soracloud_fhe_full_bootstrap_material_proof_from_input_material_v1(
        &input_material,
        &vk_box,
    )
    .expect_value();
    let material_air_context =
        soracloud_fhe_full_bootstrap_material_native_air_context_v1(&input_material).expect_value();
    let mut policy = sample_fhe_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest = Some(input_material.statement_hash);
    stx.apply();

    for (tamper, expected_error) in material_native_air_tamper_cases() {
        let mut proof = base_proof.clone();
        mutate_full_bootstrap_material_native_stark_envelope(&mut proof, |native| {
            apply_material_native_air_tamper(native, tamper);
        });
        let mut stx = state_block.transaction();
        enable_stark_sample_proof_quotas(&mut stx, &[proof.proof.proof.bytes.len()]);
        let err = verify_soracloud_fhe_full_bootstrap_material_proof(
            &mut stx,
            &policy,
            Some(input_material.statement_hash),
            Some(&proof),
            Some(&material_air_context),
            true,
        )
        .expect_error();
        assert_invalid_parameter_contains(err, expected_error);
    }

    Ok(())
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
#[test]
fn soracloud_fhe_full_bootstrap_material_guarded_verifier_requires_native_air_context()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let (_vk_id, _vk_commitment) =
        install_fhe_full_bootstrap_material_verifier_record(&mut stx, vk_box.clone());
    let input_material = sample_full_bootstrap_material_proof_input_material();
    let proof = prove_soracloud_fhe_full_bootstrap_material_proof_from_input_material_v1(
        &input_material,
        &vk_box,
    )
    .expect_value();
    let mut policy = sample_fhe_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest = Some(input_material.statement_hash);
    stx.apply();
    let mut stx = state_block.transaction();

    let err = verify_soracloud_fhe_full_bootstrap_material_proof(
        &mut stx,
        &policy,
        Some(input_material.statement_hash),
        Some(&proof),
        None,
        true,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "native material AIR context is required");
    Ok(())
}

#[cfg(feature = "zk-stark")]
#[test]
#[allow(clippy::too_many_lines)]
fn soracloud_fhe_input_and_bootstrap_proofs_reject_native_air_binding_drift()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let input_vk_box = sample_fhe_input_admission_vk_box();
    let (_input_vk_id, _input_vk_commitment) =
        install_fhe_input_admission_verifier_record(&mut stx, input_vk_box.clone());
    let (service_name, binding_name) = portal_vault_names();
    let state_key = "/state/private/input-native-air-binding";
    let payload = sample_fhe_payload(b"alice", b"seed-proof-input-native-air-binding");
    let governance_tx_hash = Hash::new(b"gov-fhe-input-proof-native-air-binding");
    let residual_bound =
        bfv_encrypted_zero_refresh_residual_multiple_bound(&ram_lfe_bfv_parameters_v1())
            .expect_value();
    let base_input_proof = sample_verified_fhe_input_admission_proof(
        &service_name,
        &binding_name,
        state_key,
        &payload,
        governance_tx_hash,
        residual_bound,
        &input_vk_box,
    );

    for (tamper, expected_error) in native_air_tamper_cases() {
        let mut proof = base_input_proof.clone();
        mutate_fhe_native_stark_envelope(&mut proof.proof, |native| {
            apply_native_air_tamper(native, tamper);
        });
        let err = verify_soracloud_fhe_input_admission_backend(
            &proof.proof,
            proof.statement_hash,
            &mut stx,
        )
        .expect_error();
        assert_invalid_parameter_contains(err, expected_error);
    }

    let bootstrap_vk_box = sample_fhe_bootstrap_key_stark_vk_box();
    let (_bootstrap_vk_id, _bootstrap_vk_commitment) =
        install_fhe_bootstrap_key_verifier_record(&mut stx, bootstrap_vk_box.clone());
    let bootstrap_statement = Hash::new(b"bootstrap-key-native-air-binding");
    let base_bootstrap_proof =
        sample_verified_fhe_bootstrap_key_proof(bootstrap_statement, &bootstrap_vk_box);

    for (tamper, expected_error) in native_air_tamper_cases() {
        let mut proof = base_bootstrap_proof.clone();
        mutate_fhe_native_stark_envelope(&mut proof.proof, |native| {
            apply_native_air_tamper(native, tamper);
        });
        let err = verify_soracloud_fhe_bootstrap_key_proof_backend(
            &proof.proof,
            proof.statement_hash,
            &mut stx,
        )
        .expect_error();
        assert_invalid_parameter_contains(err, expected_error);
    }

    Ok(())
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
#[test]
#[allow(clippy::too_many_lines)]
fn soracloud_fhe_input_and_bootstrap_guarded_verifiers_reject_native_air_drift()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let input_vk_box = sample_fhe_input_admission_vk_box();
    let (_input_vk_id, _input_vk_commitment) =
        install_fhe_input_admission_verifier_record(&mut stx, input_vk_box.clone());
    let bootstrap_vk_box = sample_fhe_bootstrap_key_stark_vk_box();
    let (_bootstrap_vk_id, _bootstrap_vk_commitment) =
        install_fhe_bootstrap_key_verifier_record(&mut stx, bootstrap_vk_box.clone());
    stx.apply();

    let (service_name, binding_name) = portal_vault_names();
    let state_key = "/state/private/input-preverify-native-air-binding";
    let payload = sample_fhe_payload(b"alice", b"seed-proof-input-preverify-native-air-binding");
    let governance_tx_hash = Hash::new(b"gov-fhe-input-preverify-native-air-binding");
    let residual_bound =
        bfv_encrypted_zero_refresh_residual_multiple_bound(&ram_lfe_bfv_parameters_v1())
            .expect_value();
    let base_input_proof = sample_verified_fhe_input_admission_proof(
        &service_name,
        &binding_name,
        state_key,
        &payload,
        governance_tx_hash,
        residual_bound,
        &input_vk_box,
    );
    for (tamper, expected_error) in native_air_tamper_cases() {
        let mut proof = base_input_proof.clone();
        mutate_fhe_native_stark_envelope(&mut proof.proof, |native| {
            apply_native_air_tamper(native, tamper);
        });
        let mut stx = state_block.transaction();
        let err = verify_soracloud_fhe_input_admission_backend(
            &proof.proof,
            proof.statement_hash,
            &mut stx,
        )
        .expect_error();
        assert_invalid_parameter_contains(err, expected_error);
    }

    let bootstrap_statement = Hash::new(b"bootstrap-key-preverify-native-air-binding");
    let base_bootstrap_proof =
        sample_verified_fhe_bootstrap_key_proof(bootstrap_statement, &bootstrap_vk_box);
    for (tamper, expected_error) in native_air_tamper_cases() {
        let mut proof = base_bootstrap_proof.clone();
        mutate_fhe_native_stark_envelope(&mut proof.proof, |native| {
            apply_native_air_tamper(native, tamper);
        });
        let mut stx = state_block.transaction();
        let err = verify_soracloud_fhe_bootstrap_key_proof_backend(
            &proof.proof,
            proof.statement_hash,
            &mut stx,
        )
        .expect_error();
        assert_invalid_parameter_contains(err, expected_error);
    }

    Ok(())
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
#[test]
fn soracloud_fhe_base_guarded_verifiers_reject_wrong_circuit_stark_vk_payload()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let wrong_input_vk_box =
        sample_fhe_input_admission_vk_box_for_circuit(SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1);
    let (_input_vk_id, _wrong_input_vk_commitment) =
        install_fhe_input_admission_verifier_record(&mut stx, wrong_input_vk_box.clone());
    let wrong_public_key_vk_box = sample_fhe_input_admission_vk_box_for_circuit(
        SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
    );
    let (_public_key_vk_id, _wrong_public_key_vk_commitment) =
        install_fhe_public_key_verifier_record(&mut stx, wrong_public_key_vk_box.clone());
    let wrong_bootstrap_key_vk_box =
        sample_fhe_input_admission_vk_box_for_circuit(FHE_INPUT_ADMISSION_CIRCUIT_ID);
    let (_bootstrap_key_vk_id, _wrong_bootstrap_key_vk_commitment) =
        install_fhe_bootstrap_key_verifier_record(&mut stx, wrong_bootstrap_key_vk_box.clone());
    stx.apply();

    let (service_name, binding_name) = portal_vault_names();
    let state_key = "/state/private/input-wrong-circuit-vk-payload";
    let payload = sample_fhe_payload(b"alice", b"seed-input-wrong-circuit-vk-payload");
    let governance_tx_hash = Hash::new(b"gov-input-wrong-circuit-vk-payload");
    let residual_bound =
        bfv_encrypted_zero_refresh_residual_multiple_bound(&ram_lfe_bfv_parameters_v1())
            .expect_value();
    let params = ram_lfe_bfv_parameters_v1();
    let public_key = sample_bfv_public_key();
    let input_envelope = decode_soracloud_fhe_envelope(&payload).expect_value();
    let ciphertext_proof_statement_digests =
        derive_soracloud_fhe_input_ciphertext_statement_digests(
            &params,
            &public_key,
            &input_envelope,
            residual_bound,
            BfvCiphertextBoundModeV1::ExactResidualMultiple,
            "sample wrong-circuit input admission",
        )
        .expect_value();
    let input_statement_hash = expected_fhe_input_admission_statement_hash(
        &service_name,
        &binding_name,
        state_key,
        SoraStateMutationOperationV1::Upsert,
        u64::try_from(payload.len()).expect_value(),
        Hash::new(&payload),
        SoraStateEncryptionV1::FheCiphertext,
        governance_tx_hash,
        &ciphertext_proof_statement_digests,
        residual_bound,
        BfvCiphertextBoundModeV1::ExactResidualMultiple,
    )
    .expect_value();
    let input_proof_box = sample_soracloud_fhe_generic_binding_air_proof_box(
        input_statement_hash,
        &wrong_input_vk_box,
        SORACLOUD_FHE_INPUT_ADMISSION_CIRCUIT_ID_V1,
        SORACLOUD_FHE_INPUT_ADMISSION_PUBLIC_INPUTS_SCHEMA_V1,
    );
    let input_proof = SoracloudFheInputAdmissionProofV1 {
        schema_version: SORACLOUD_FHE_INPUT_ADMISSION_PROOF_VERSION_V1,
        public_key: Some(public_key),
        ciphertext_proof_statement_digests,
        residual_multiple_bound: residual_bound,
        bound_mode: BfvCiphertextBoundModeV1::ExactResidualMultiple,
        statement_hash: input_statement_hash,
        proof: sample_fhe_input_admission_attachment(input_proof_box),
    };
    {
        let mut stx = state_block.transaction();
        let err = verify_soracloud_fhe_input_admission_backend(
            &input_proof.proof,
            input_proof.statement_hash,
            &mut stx,
        )
        .expect_error();
        assert_invalid_parameter_contains(err, "circuit id mismatch");
    }

    let public_key_statement_hash = sample_bfv_public_key_proof_statement_digest();
    let public_key_proof_box = sample_soracloud_fhe_generic_binding_air_proof_box(
        public_key_statement_hash,
        &wrong_public_key_vk_box,
        SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1,
        SORACLOUD_FHE_PUBLIC_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
    );
    let public_key_proof = SoracloudFhePublicKeyProofV1 {
        schema_version: SORACLOUD_FHE_PUBLIC_KEY_PROOF_VERSION_V1,
        statement_hash: public_key_statement_hash,
        proof: sample_fhe_public_key_attachment(public_key_proof_box),
    };
    {
        let mut stx = state_block.transaction();
        let err = verify_soracloud_fhe_public_key_proof_backend(
            &public_key_proof.proof,
            public_key_proof.statement_hash,
            &mut stx,
        )
        .expect_error();
        assert_invalid_parameter_contains(err, "circuit id mismatch");
    }

    let bootstrap_key_statement_hash = sample_bfv_bootstrap_key_proof_statement_digest();
    let bootstrap_key_proof_box = sample_soracloud_fhe_generic_binding_air_proof_box(
        bootstrap_key_statement_hash,
        &wrong_bootstrap_key_vk_box,
        SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
        SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
    );
    let bootstrap_key_proof = SoracloudFheBootstrapKeyProofV1 {
        schema_version: SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_VERSION_V1,
        statement_hash: bootstrap_key_statement_hash,
        proof: sample_fhe_bootstrap_key_attachment(bootstrap_key_proof_box),
    };
    {
        let mut stx = state_block.transaction();
        let err = verify_soracloud_fhe_bootstrap_key_proof_backend(
            &bootstrap_key_proof.proof,
            bootstrap_key_proof.statement_hash,
            &mut stx,
        )
        .expect_error();
        assert_invalid_parameter_contains(err, "circuit id mismatch");
    }
    Ok(())
}

#[cfg(feature = "zk-preverify")]
#[test]
fn soracloud_fhe_full_bootstrap_material_guarded_verifier_rejects_invalid_native_air()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let mut policy = sample_fhe_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest =
        Some(Hash::new(b"full-bootstrap-material-statement"));
    let statement_hash = policy
        .full_bootstrap_material_proof_statement_digest
        .expect_value();
    #[cfg(feature = "zk-stark")]
    let material_vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    #[cfg(feature = "zk-stark")]
    let (_vk_id, _vk_commitment) =
        install_fhe_full_bootstrap_material_verifier_record(&mut stx, material_vk_box.clone());
    #[cfg(not(feature = "zk-stark"))]
    let (_vk_id, vk_commitment) = install_fhe_full_bootstrap_material_verifier_record(
        &mut stx,
        sample_fhe_full_bootstrap_material_vk_box(),
    );
    #[cfg(feature = "zk-stark")]
    let proof = sample_full_bootstrap_material_binding_air_proof(statement_hash, &material_vk_box);
    #[cfg(not(feature = "zk-stark"))]
    let proof = sample_fhe_full_bootstrap_material_proof(statement_hash, vk_commitment);
    stx.apply();
    let mut stx = state_block.transaction();
    #[cfg(feature = "zk-stark")]
    enable_stark_sample_proof_quotas(&mut stx, &[proof.proof.proof.bytes.len()]);

    let result = verify_soracloud_fhe_full_bootstrap_material_proof(
        &mut stx,
        &policy,
        Some(statement_hash),
        Some(&proof),
        #[cfg(feature = "zk-stark")]
        None,
        true,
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
#[allow(clippy::too_many_lines)]
fn soracloud_fhe_full_bootstrap_material_proof_rejects_verifier_record_metadata_drift()
-> Result<(), eyre::Report> {
    for (tamper, expected_error) in verifier_record_tamper_cases() {
        let state = sample_soracloud_state()?;
        let mut state_block = state.block(sample_block_header());
        let mut stx = state_block.transaction();
        let mut policy = sample_fhe_policy();
        policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
        policy.full_bootstrap_material_proof_statement_digest =
            Some(Hash::new(b"full-bootstrap-material-statement"));
        let statement_hash = policy
            .full_bootstrap_material_proof_statement_digest
            .expect_value();
        let vk_box = sample_fhe_full_bootstrap_material_vk_box();
        let (vk_id, vk_commitment) =
            install_fhe_full_bootstrap_material_verifier_record(&mut stx, vk_box.clone());

        tamper_verifier_record(
            &mut stx,
            &vk_id,
            &vk_box,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
            u32::from(SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_VERSION_V1),
            tamper,
        );

        let proof = sample_fhe_full_bootstrap_material_proof(statement_hash, vk_commitment);
        let err = verify_soracloud_fhe_full_bootstrap_material_proof(
            &mut stx,
            &policy,
            Some(statement_hash),
            Some(&proof),
            #[cfg(feature = "zk-stark")]
            None,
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

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_full_bootstrap_material_proof_rejects_wrong_circuit_verifier_record_payload()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let mut policy = sample_fhe_policy();
    policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
    policy.full_bootstrap_material_proof_statement_digest = Some(Hash::new(
        b"full-bootstrap-material-record-wrong-circuit-vk",
    ));
    let statement_hash = policy
        .full_bootstrap_material_proof_statement_digest
        .expect_value();
    let material_vk_box = sample_fhe_full_bootstrap_material_stark_vk_box();
    let (vk_id, _vk_commitment) =
        install_fhe_full_bootstrap_material_verifier_record(&mut stx, material_vk_box);
    let wrong_vk_box = sample_fhe_full_bootstrap_execution_vk_box();
    let wrong_vk_commitment = crate::zk::hash_vk(&wrong_vk_box);
    {
        let record = stx.world.verifying_keys.get_mut(&vk_id).expect_value();
        record.key = Some(wrong_vk_box.clone());
        record.vk_len = u32::try_from(wrong_vk_box.bytes.len()).expect_value();
        record.commitment = wrong_vk_commitment;
    }
    let proof = sample_fhe_full_bootstrap_material_proof(statement_hash, wrong_vk_commitment);

    let err = verify_soracloud_fhe_full_bootstrap_material_proof(
        &mut stx,
        &policy,
        Some(statement_hash),
        Some(&proof),
        None,
        true,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "circuit id mismatch");
    Ok(())
}

#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_non_bootstrap_jobs_before_decoding()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let params = ram_lfe_bfv_parameters_v1();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let transcript = sample_bfv_refresh_transcript();
    let job = sample_fhe_job(Vec::new());
    let mut proof = sample_fhe_full_bootstrap_execution_proof(
        Hash::new(b"full-bootstrap-execution-statement"),
        [0x63; Hash::LENGTH],
    );
    proof.proof.proof.bytes = vec![0xA5];
    proof.proof.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(
        &proof.proof.proof.bytes,
    )));

    let err = verify_soracloud_fhe_full_bootstrap_execution_proofs(
        &mut stx,
        &params,
        &evaluation_keys,
        &transcript,
        &job,
        &[],
        &[],
        &BfvIdentifierCiphertext { slots: Vec::new() },
        None,
        BfvCiphertextBoundModeV1::ExactResidualMultiple,
        None,
        &[proof],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "only accepted for full-bootstrap operations");
    Ok(())
}

#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_artifacts_outside_full_bootstrap_context()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let (
        params,
        mut evaluation_keys,
        transcript,
        artifacts,
        mut job,
        _input,
        _output,
        _input_bound,
        _output_bound,
    ) = sample_full_bootstrap_execution_verification_case();

    job.operation = FheJobOperationV1::Add;
    job.bootstrap_count = 0;
    let err = verify_soracloud_fhe_full_bootstrap_execution_proofs(
        &mut stx,
        &params,
        &evaluation_keys,
        &transcript,
        &job,
        &[],
        &[],
        &BfvIdentifierCiphertext { slots: Vec::new() },
        None,
        BfvCiphertextBoundModeV1::ExactResidualMultiple,
        Some(&artifacts),
        &[],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "only accepted for full-bootstrap operations");

    job.operation = FheJobOperationV1::Bootstrap;
    job.bootstrap_count = 1;
    evaluation_keys.bootstrap_key = None;
    let err = verify_soracloud_fhe_full_bootstrap_execution_proofs(
        &mut stx,
        &params,
        &evaluation_keys,
        &transcript,
        &job,
        &[],
        &[],
        &BfvIdentifierCiphertext { slots: Vec::new() },
        None,
        BfvCiphertextBoundModeV1::ExactResidualMultiple,
        Some(&artifacts),
        &[],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "only accepted for full-bootstrap operations");
    Ok(())
}

#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_is_required_for_full_bootstrap_outputs()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let fixture = FullBootstrapExecutionFixture::new();

    let err = fixture.verify(&mut stx, &[]).expect_error();
    assert_invalid_parameter_contains(err, "proof count must match output slot count");
    Ok(())
}

#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_preflight_rejects_non_exact_proof_count()
-> Result<(), eyre::Report> {
    let fixture = FullBootstrapExecutionFixture::new();

    let err = preflight_soracloud_fhe_full_bootstrap_execution_proofs(
        &fixture.job,
        &fixture.evaluation_keys,
        std::slice::from_ref(&fixture.input),
        Some(&fixture.artifacts),
        &[],
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "proof count must match input/output slot count");

    let proofs = fixture.proofs([0x63; Hash::LENGTH]);
    assert_eq!(proofs.len(), fixture.input.slots.len());
    assert!(
        proofs.len() > 1,
        "preflight count regression requires at least two slots"
    );

    let mut short_proofs = proofs.clone();
    short_proofs.pop();
    let err = preflight_soracloud_fhe_full_bootstrap_execution_proofs(
        &fixture.job,
        &fixture.evaluation_keys,
        std::slice::from_ref(&fixture.input),
        Some(&fixture.artifacts),
        &short_proofs,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "proof count must match input/output slot count");

    let mut surplus_proofs = proofs.clone();
    surplus_proofs.push(proofs[0].clone());
    let err = preflight_soracloud_fhe_full_bootstrap_execution_proofs(
        &fixture.job,
        &fixture.evaluation_keys,
        std::slice::from_ref(&fixture.input),
        Some(&fixture.artifacts),
        &surplus_proofs,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "proof count must match input/output slot count");

    preflight_soracloud_fhe_full_bootstrap_execution_proofs(
        &fixture.job,
        &fixture.evaluation_keys,
        std::slice::from_ref(&fixture.input),
        Some(&fixture.artifacts),
        &proofs,
    )
    .expect_value();
    Ok(())
}

#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_multi_count_before_statement_derivation()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let mut fixture = FullBootstrapExecutionFixture::new();
    fixture.job.bootstrap_count = 2;
    let proofs = fixture.proofs([0x63; Hash::LENGTH]);

    let err = fixture.verify(&mut stx, &proofs).expect_error();
    assert_invalid_parameter_contains(err, "bootstrap_count exactly 1");
    Ok(())
}

#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_surplus_and_reordered_slot_proofs()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let fixture = FullBootstrapExecutionFixture::new();
    let proofs = fixture.proofs([0x63; Hash::LENGTH]);
    assert!(
        proofs.len() >= 2,
        "slot-reorder regression requires at least two output slots"
    );
    assert_ne!(
        proofs[0].statement_hash, proofs[1].statement_hash,
        "slot claims must derive distinct proof statements"
    );

    let mut surplus_proofs = proofs.clone();
    surplus_proofs.push(proofs[0].clone());
    let err = fixture.verify(&mut stx, &surplus_proofs).expect_error();
    assert_invalid_parameter_contains(err, "proof count must match output slot count");

    let mut duplicate_slot_input = fixture.input.clone();
    duplicate_slot_input.slots[1] = duplicate_slot_input.slots[0].clone();
    let mut duplicate_slot_output = fixture.output.clone();
    duplicate_slot_output.slots[1] = duplicate_slot_output.slots[0].clone();
    let duplicate_slot_proofs = sample_full_bootstrap_execution_proofs_for_claims(
        &fixture.params,
        &fixture.evaluation_keys,
        &fixture.transcript,
        &fixture.artifacts,
        &duplicate_slot_input,
        &duplicate_slot_output,
        fixture.input_bound,
        fixture.output_bound,
        [0x63; Hash::LENGTH],
    );
    assert_ne!(
        duplicate_slot_proofs[0].statement_hash, duplicate_slot_proofs[1].statement_hash,
        "slot index must separate otherwise identical full-bootstrap execution claims"
    );
    let mut slot_index_replay = duplicate_slot_proofs;
    slot_index_replay.swap(0, 1);
    let err = verify_soracloud_fhe_full_bootstrap_execution_proofs(
        &mut stx,
        &fixture.params,
        &fixture.evaluation_keys,
        &fixture.transcript,
        &fixture.job,
        std::slice::from_ref(&duplicate_slot_input),
        &[fixture.input_bound],
        &duplicate_slot_output,
        Some(fixture.output_bound),
        BfvCiphertextBoundModeV1::ExactResidualMultiple,
        Some(&fixture.artifacts),
        &slot_index_replay,
    )
    .expect_error();
    assert_invalid_parameter_contains(err, "statement hash mismatch for slot 0");

    let mut reordered_proofs = proofs;
    reordered_proofs.swap(0, 1);
    let err = fixture.verify(&mut stx, &reordered_proofs).expect_error();
    assert_invalid_parameter_contains(err, "statement hash mismatch for slot 0");
    Ok(())
}

#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_statement_hash_mismatch()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let fixture = FullBootstrapExecutionFixture::new();
    let proofs = (0..fixture.output.slots.len())
        .map(|_| {
            sample_fhe_full_bootstrap_execution_proof(
                Hash::new(b"wrong-full-bootstrap-execution-statement"),
                [0x63; Hash::LENGTH],
            )
        })
        .collect::<Vec<_>>();

    let err = fixture.verify(&mut stx, &proofs).expect_error();
    assert_invalid_parameter_contains(err, "statement hash mismatch for slot 0");
    Ok(())
}

#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_bound_mode_replay()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let fixture = FullBootstrapExecutionFixture::new();
    let exact_proofs = fixture.proofs([0x63; Hash::LENGTH]);

    let err = fixture
        .verify_with_bound_mode(
            &mut stx,
            BfvCiphertextBoundModeV1::BoundedNoise,
            &exact_proofs,
        )
        .expect_error();
    assert_invalid_parameter_contains(err, "statement hash mismatch for slot 0");

    let bounded_proofs = sample_full_bootstrap_execution_proofs_for_claims_with_bound_mode(
        &fixture.params,
        &fixture.evaluation_keys,
        &fixture.transcript,
        &fixture.artifacts,
        &fixture.input,
        &fixture.output,
        BfvFullBootstrapExecutionProofBoundModeV1::BoundedNoise,
        fixture.input_bound,
        fixture.output_bound,
        [0x63; Hash::LENGTH],
    );

    let err = fixture.verify(&mut stx, &bounded_proofs).expect_error();
    assert_invalid_parameter_contains(err, "statement hash mismatch for slot 0");
    Ok(())
}

#[test]
fn soracloud_fhe_full_bootstrap_execution_proof_rejects_attachment_metadata_drift()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let fixture = FullBootstrapExecutionFixture::new();
    let proofs = fixture.proofs([0x63; Hash::LENGTH]);

    let mut expect_rejection = |proofs: Vec<SoracloudFheFullBootstrapExecutionProofV1>,
                                expected_message: &str| {
        let err = fixture.verify(&mut stx, &proofs).expect_error();
        assert_invalid_parameter_contains(err, expected_message);
    };

    let mut missing_vk_commitment = proofs.clone();
    missing_vk_commitment[0].proof.vk_commitment = None;
    expect_rejection(missing_vk_commitment, "vk_commitment");

    let mut forged_vk_commitment = proofs.clone();
    forged_vk_commitment[0].proof.vk_commitment = Some([0xA4; Hash::LENGTH]);
    expect_rejection(forged_vk_commitment, "vk_commitment");

    let mut missing_envelope_hash = proofs.clone();
    missing_envelope_hash[0].proof.envelope_hash = None;
    expect_rejection(missing_envelope_hash, "envelope_hash");

    let mut forged_envelope_hash = proofs;
    forged_envelope_hash[0].proof.envelope_hash =
        Some(<[u8; Hash::LENGTH]>::from(Hash::new(b"forged-envelope")));
    expect_rejection(forged_envelope_hash, "envelope_hash");
    Ok(())
}
