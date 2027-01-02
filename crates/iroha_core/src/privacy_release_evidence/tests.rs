// Privacy-release evidence regression tests.
//
// Included by `privacy_release_evidence::tests` to preserve exact libtest names.
use super::*;
/// Registry protocols that keep their on-chain identity but have no compiled engine.
const PROTOCOLS_WITHOUT_AN_ENGINE_V1: [PrivacyRuntimeProtocolIdV1; 3] = [
    PrivacyRuntimeProtocolIdV1::IrohaZkAmsV1,
    PrivacyRuntimeProtocolIdV1::VegaExistingCredentialZkV1,
    PrivacyRuntimeProtocolIdV1::IrohaZkX509StarkP256V1,
];
const RAYON_POOL_CHILD_MARKER_V1: &str = "IROHA_PRIVACY_RELEASE_RAYON_POOL_CHILD_V1";
#[test]
fn anonymous_pgc_bootstrap_evidence_uses_selected_namespace_wire_bytes() {
    use crate::privacy_engines::anonymous_pgc::{AnonymousPgcError, AnonymousPgcReadError};

    let mut pairs = (2..18)
        .map(|value| {
            TwistedElGamalKeyPairV1::from_secret(evidence_secret_scalar_v1(value)).unwrap()
        })
        .collect::<Vec<_>>();
    pairs.sort_by_key(TwistedElGamalKeyPairV1::public_key);
    let keys = pairs
        .iter()
        .map(TwistedElGamalKeyPairV1::public_key)
        .collect::<Vec<_>>();
    let randomness = (200..216)
        .map(evidence_secret_scalar_v1)
        .collect::<Vec<_>>();
    let balances = vec![100; keys.len()];
    let encrypted = keys
        .iter()
        .zip(&randomness)
        .map(|(key, randomness)| encrypt_with_randomness(*key, 100, randomness).unwrap())
        .collect::<Vec<_>>();
    let material = anonymous_pgc_bootstrap_material_v1(
        &keys,
        &encrypted,
        &balances,
        &randomness,
        1600,
        PrivacyReleaseCaseKindV1::PositiveCanonicalEndToEnd,
    )
    .expect("real release bootstrap proof");
    let profile =
        compiled_privacy_profile_v1(PrivacyRuntimeProtocolIdV1::AnonymousPgcKOutOfNV1).unwrap();
    let binding = TranscriptBindingV1 {
        network_id: &[0x81; 32],
        genesis_hash: [0x81; 32],
        action_index: 0,
        statement_digest: material.bootstrap_digest,
        parameter_id: *profile.parameter_id.as_bytes(),
        parameter_digest: *profile.parameter_digest.as_bytes(),
        verifier_digest: *profile.verifier_digest.as_bytes(),
        statement_schema_digest: *profile.statement_schema_digest.as_bytes(),
        engine_manifest_digest: *profile.engine_manifest_digest.as_bytes(),
        generator_digest: AnonymousPgcParametersV1::get().unwrap().generator_digest(),
    };
    let canonical = material.namespace.canonical_wire_bytes_v1().unwrap();
    let runtime_only = norito::encode_canonical(&material.namespace).unwrap();
    assert_ne!(canonical, runtime_only);
    for (namespace, accepted) in [(&canonical, true), (&runtime_only, false)] {
        let statement = AnonymousPgcBootstrapStatementV1::new(
            namespace,
            *material.initial_root.as_bytes(),
            material.initial_epoch,
            1600,
            &keys,
            &encrypted,
            &binding,
        )
        .unwrap();
        let verified = verify_bootstrap_encoded(&statement, &material.proof);
        if accepted {
            let verified = verified.expect("selected wire transcript");
            assert_eq!(verified.account_count(), 16);
            assert_eq!(verified.total_supply(), 1600);
        } else {
            assert!(
                matches!(
                    verified,
                    Err(AnonymousPgcReadError::Relation(
                        AnonymousPgcError::BootstrapProofEquationFailed
                    ))
                ),
                "runtime-only layout cannot substitute the wire transcript"
            );
        }
    }
}
fn compiled_profile_digest_mutations_v1() -> [fn(&mut CompiledPrivacyProfileV1); 5] {
    [
        |profile| profile.parameter_id.0[0] ^= 1,
        |profile| profile.parameter_digest.0[0] ^= 1,
        |profile| profile.verifier_digest.0[0] ^= 1,
        |profile| profile.statement_schema_digest.0[0] ^= 1,
        |profile| profile.engine_manifest_digest.0[0] ^= 1,
    ]
}
#[test]
fn zk_ace_is_unavailable_and_bootle_release_context_binds_every_profile_digest() {
    let zk_ace = PrivacyRuntimeProtocolIdV1::ZkAcePqAuthorizationV1;
    assert_eq!(
        compiled_privacy_profile_v1(zk_ace),
        Err(
            crate::privacy_profiles::CompiledPrivacyProfileErrorV1::EngineUnavailable {
                protocol_id: zk_ace,
            }
        )
    );

    let protocol_id = PrivacyRuntimeProtocolIdV1::IrohaBootleLanternAnoncredV1;
    let profile = compiled_privacy_profile_v1(protocol_id).expect("compiled profile");
    let baseline = norito::encode_canonical(&release_statement_context_from_compiled_profile_v1(
        &profile,
        release_network_id_from_genesis_hash([0xa7; 32]),
        3,
        PrivacyTransactionIntentDigestV1::new([0x51; 32]),
    ))
    .expect("release context");
    for mutate in compiled_profile_digest_mutations_v1() {
        let mut changed = profile;
        mutate(&mut changed);
        let changed =
            norito::encode_canonical(&release_statement_context_from_compiled_profile_v1(
                &changed,
                release_network_id_from_genesis_hash([0xa7; 32]),
                3,
                PrivacyTransactionIntentDigestV1::new([0x51; 32]),
            ))
            .expect("changed release context");
        assert_ne!(
            changed,
            baseline,
            "{} release context omitted one compiled-profile digest",
            protocol_id.canonical_label()
        );
    }
}
#[test]
fn verange_release_transcript_binds_every_compiled_profile_digest() {
    let profile =
        compiled_privacy_profile_v1(PrivacyRuntimeProtocolIdV1::VeRangeTransparentRangeV1)
            .expect("compiled VeRange profile");
    let parameters =
        VeRangeParametersV1::for_profile(VeRangeBitLengthV1::Bits32).expect("VeRange parameters");
    let encode = |profile: &CompiledPrivacyProfileV1| {
        let binding = verange_binding_from_compiled_profile_v1(
            [0x61; 32],
            parameters.generator_digest(),
            profile,
        );
        let mut material = Vec::new();
        append_p256_binding_material_v1(&mut material, &binding);
        material
    };
    let baseline = encode(&profile);
    for mutate in compiled_profile_digest_mutations_v1() {
        let mut changed = profile;
        mutate(&mut changed);
        assert_ne!(
            encode(&changed),
            baseline,
            "VeRange release transcript omitted one compiled-profile digest"
        );
    }
}
#[test]
fn fcmp_release_statement_length_frames_every_compiled_profile_digest() {
    let profile = compiled_privacy_profile_v1(PrivacyRuntimeProtocolIdV1::MoneroFcmpPlusPlusV1)
        .expect("compiled FCMP++ profile");
    let encode = |profile: &CompiledPrivacyProfileV1| {
        let mut material = Vec::new();
        append_fcmp_compiled_profile_tuple_v1(&mut material, profile)
            .expect("FCMP++ profile tuple");
        material
    };
    let baseline = encode(&profile);
    let baseline_context =
        fcmp_release_context_hash_v1(&profile).expect("FCMP++ release context hash");
    let domain_length = usize::from(u16::from_be_bytes(
        baseline[..2].try_into().expect("domain length"),
    ));
    assert_eq!(
        &baseline[2..2 + domain_length],
        b"iroha.privacy.release.fcmp-plus-plus.compiled-profile-tuple.v1"
    );
    let count_offset = 2 + domain_length;
    assert_eq!(
        u16::from_be_bytes(
            baseline[count_offset..count_offset + 2]
                .try_into()
                .expect("field count")
        ),
        5
    );
    let mut offset = count_offset + 2;
    for expected in [
        profile.parameter_id.as_bytes().as_slice(),
        profile.parameter_digest.as_bytes().as_slice(),
        profile.verifier_digest.as_bytes().as_slice(),
        profile.statement_schema_digest.as_bytes().as_slice(),
        profile.engine_manifest_digest.as_bytes().as_slice(),
    ] {
        let length = usize::try_from(u64::from_be_bytes(
            baseline[offset..offset + 8]
                .try_into()
                .expect("field length"),
        ))
        .expect("field length fits usize");
        assert_eq!(length, 32);
        offset += 8;
        assert_eq!(&baseline[offset..offset + length], expected);
        offset += length;
    }
    assert_eq!(offset, baseline.len(), "profile tuple has trailing bytes");
    for mutate in compiled_profile_digest_mutations_v1() {
        let mut changed = profile;
        mutate(&mut changed);
        assert_ne!(
            encode(&changed),
            baseline,
            "FCMP++ release statement omitted one compiled-profile digest"
        );
        assert_ne!(
            fcmp_release_context_hash_v1(&changed).expect("changed FCMP++ release context hash"),
            baseline_context,
            "FCMP++ proof context omitted one compiled-profile digest"
        );
    }
}
#[test]
fn jindo_release_envelope_requires_the_production_native_dispatch() {
    let profile =
        compiled_privacy_profile_v1(PrivacyRuntimeProtocolIdV1::IrohaJindoPolynomialCommitmentV1)
            .expect("compiled Jindo profile");
    let authoritative_network_id =
        release_network_id_from_genesis_hash(JINDO_RELEASE_GENESIS_HASH_V1);
    let polynomial_commitments = (1_i32..=4)
        .map(|coefficient| {
            let mut encoding =
                vec![0_u8; iroha_data_model::privacy::IROHA_JINDO_LATTICE_COMMITMENT_BYTES_V1];
            encoding[..4].copy_from_slice(&coefficient.to_le_bytes());
            iroha_data_model::privacy::PrivacyJindoLatticeCommitmentV1::new(encoding)
        })
        .collect();
    let statement = iroha_data_model::privacy::IrohaJindoPolynomialCommitmentStatementV1 {
        context: release_statement_context_from_compiled_profile_v1(
            &profile,
            authoritative_network_id,
            JINDO_RELEASE_ACTION_INDEX_V1,
            PrivacyTransactionIntentDigestV1::new([0x51; 32]),
        ),
        polynomial_commitments,
        evaluation_point: jindo_field_v1(13),
        claimed_evaluations: (17_u64..=20).map(jindo_field_v1).collect(),
    };
    let native_rejection = verify_jindo_release_production_envelope_v1(
        &statement,
        &[0x01],
        &authoritative_network_id,
        JINDO_RELEASE_GENESIS_HASH_V1,
        JINDO_RELEASE_ACTION_INDEX_V1,
    );
    assert_eq!(
        native_rejection,
        Err(PrivacyReleaseEvidenceErrorClassV1::NativeVerifierRejected),
        "a canonical Jindo envelope with an invalid wire must reach the native verifier"
    );
    assert_eq!(
        require_jindo_release_production_native_rejection_v1(
            native_rejection,
            PrivacyReleaseEvidenceErrorClassV1::ProofCorruptionAccepted,
        ),
        Ok(()),
    );
    let mut impossible_second_action = statement;
    impossible_second_action.context.action_index = 1;
    let pre_native_rejection = verify_jindo_release_production_envelope_v1(
        &impossible_second_action,
        &[0x01],
        &authoritative_network_id,
        JINDO_RELEASE_GENESIS_HASH_V1,
        JINDO_RELEASE_ACTION_INDEX_V1,
    );
    assert_eq!(
        pre_native_rejection,
        Err(PrivacyReleaseEvidenceErrorClassV1::ProductionEnvelopeRejected),
        "Taira's sole-action context must reject before native Jindo verification"
    );
    assert_eq!(
        require_jindo_release_production_native_rejection_v1(
            pre_native_rejection,
            PrivacyReleaseEvidenceErrorClassV1::ProofCorruptionAccepted,
        ),
        Err(PrivacyReleaseEvidenceErrorClassV1::EvidenceInvariant),
        "release evidence must not count a pre-native rejection as native corruption coverage"
    );
}
#[test]
fn privacy_release_rayon_pool_fresh_process_child_v1() {
    if std::env::var_os(RAYON_POOL_CHILD_MARKER_V1).is_none() {
        return;
    }
    assert_eq!(
        std::env::var("RUST_MIN_STACK").as_deref(),
        Ok("1048576"),
        "the child must exercise the release override under a hostile one-MiB default"
    );
    assert_eq!(PRIVACY_RELEASE_RAYON_THREAD_COUNT_V1, 4);
    assert_eq!(PRIVACY_RELEASE_STAGE_STACK_BYTES_V1, 8 * 1024 * 1024);
    initialize_privacy_release_rayon_pool_v1().expect("initialize exact release Rayon pool");
    let worker_stack_probes = rayon::broadcast(|_| {
        #[expect(
            clippy::large_stack_arrays,
            reason = "the worker probe must exceed the hostile one-MiB stack to verify the release stack override"
        )]
        let stack_probe = [0xA5_u8; 2 * 1024 * 1024];
        assert_eq!(stack_probe[0], 0xA5);
        assert_eq!(stack_probe[stack_probe.len() - 1], 0xA5);
        std::hint::black_box(&stack_probe);
    });
    assert_eq!(
        worker_stack_probes.len(),
        usize::from(PRIVACY_RELEASE_RAYON_THREAD_COUNT_V1)
    );
    assert_eq!(
        rayon::current_num_threads(),
        usize::from(PRIVACY_RELEASE_RAYON_THREAD_COUNT_V1)
    );
    assert_eq!(
        initialize_privacy_release_rayon_pool_v1(),
        Err(PrivacyReleaseRayonPoolErrorV1::InitializationRejected),
        "a second global-pool initialization must fail closed"
    );
}
#[test]
fn privacy_release_rayon_pool_is_one_time_and_exact_at_api_boundary_v1() {
    let executable = std::env::current_exe().expect("resolve core unit-test executable");
    let output = crate::unit_test_support::test_child_output(
        std::process::Command::new(executable)
            .arg("privacy_release_rayon_pool_fresh_process_child_v1")
            .arg("--nocapture")
            .env(RAYON_POOL_CHILD_MARKER_V1, "1")
            .env("RUST_MIN_STACK", "1048576"),
    )
    .expect("execute release Rayon API child");
    assert!(
        output.status.success(),
        "release Rayon API child failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
#[test]
fn frozen_stage_order_is_explicit_and_matches_the_enum_product() {
    assert!(validate_privacy_release_stage_coordinates_v1(
        &PRIVACY_RELEASE_STAGE_COORDINATES_V1
    ));
    let mut observed = Vec::new();
    for protocol_id in PrivacyRuntimeProtocolIdV1::EXACT12_PROTOCOLS {
        for case_kind in PrivacyReleaseCaseKindV1::ALL {
            observed.push(privacy_release_stage_ordinal_v1(protocol_id, case_kind));
        }
    }
    assert_eq!(observed.len(), PRIVACY_RELEASE_STAGE_COUNT_V1);
    assert_eq!(
        observed,
        (0..u16::try_from(PRIVACY_RELEASE_STAGE_COUNT_V1).unwrap()).collect::<Vec<_>>()
    );
    assert_eq!(
        PRIVACY_RELEASE_STAGE_COORDINATES_V1
            .map(|coordinate| coordinate.stage_ordinal)
            .to_vec(),
        observed
    );
}
#[test]
fn resource_facts_are_frozen_for_every_exact12_stage_with_an_engine() {
    for protocol_id in PrivacyRuntimeProtocolIdV1::EXACT12_PROTOCOLS
        .into_iter()
        .filter(|protocol_id| !PROTOCOLS_WITHOUT_AN_ENGINE_V1.contains(protocol_id))
    {
        for case_kind in PrivacyReleaseCaseKindV1::ALL {
            let facts = privacy_release_resource_facts_v1(protocol_id, case_kind)
                .expect("every stage with an engine has frozen resource facts");
            assert!(facts.validate());
            if case_kind == PrivacyReleaseCaseKindV1::MaximumShapeResource {
                assert_eq!(facts.primary_units, facts.primary_ceiling);
                assert_eq!(facts.secondary_units, facts.secondary_ceiling);
                assert_eq!(facts.relation_depth, facts.relation_depth_ceiling);
            }
        }
    }
}
#[test]
fn exact_parsers_reject_aliases_and_case_folding() {
    for case_kind in PrivacyReleaseCaseKindV1::ALL {
        assert_eq!(
            PrivacyReleaseCaseKindV1::from_canonical_label(case_kind.canonical_label()),
            Some(case_kind)
        );
    }
    assert_eq!(
        PrivacyReleaseCaseKindV1::from_canonical_label("Positive-Canonical-End-To-End"),
        None
    );
    assert_eq!(
        PrivacyReleaseCaseKindV1::from_canonical_label("positive-canonical-end-to-end "),
        None
    );
    assert_eq!(
        PrivacyReleaseCaseKindV1::from_canonical_label("positive"),
        None
    );
}
#[test]
fn evidence_seeds_are_deterministic_and_purpose_separated() {
    let case_kind = PrivacyReleaseCaseKindV1::ProofCorruptionAndTruncation;
    let purposes: [&[u8]; 6] = [
        b"canonical-fixture-keygen",
        b"canonical-fixture-encryption",
        b"canonical-proof",
        b"invalid-path-fixture-keygen",
        b"invalid-path-fixture-encryption",
        b"invalid-path-proof",
    ];
    for protocol_id in [
        PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
        PrivacyRuntimeProtocolIdV1::PqMaspStarkV1,
    ] {
        let seeds = purposes
            .iter()
            .map(|purpose| {
                stage_purpose_seed_v1(protocol_id, case_kind, purpose)
                    .expect("fixed evidence purpose derives a seed")
            })
            .collect::<Vec<_>>();
        for (index, seed) in seeds.iter().enumerate() {
            assert_eq!(
                *seed,
                stage_purpose_seed_v1(protocol_id, case_kind, purposes[index])
                    .expect("same purpose derives the same seed")
            );
            for other in &seeds[index + 1..] {
                assert_ne!(seed, other);
            }
        }
    }
    assert_ne!(
        stage_purpose_seed_v1(
            PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
            case_kind,
            b"canonical-proof",
        )
        .expect("IVM proof seed"),
        stage_purpose_seed_v1(
            PrivacyRuntimeProtocolIdV1::PqMaspStarkV1,
            case_kind,
            b"canonical-proof",
        )
        .expect("PQ-MASP proof seed"),
    );
}
#[test]
fn maximum_fixture_dimensions_equal_governed_first_release_caps() {
    assert_eq!(BOOTLE_LANTERN_MAX_ALLOWED_VALUES_PER_ATTRIBUTE_V1, 32);
    assert_eq!(ORCHARD_MAX_ACTIONS_V1, 2);
    assert_eq!(ORCHARD_TREE_DEPTH_V1, 32);
    let orchard = orchard_maximum_spend_fixture_v1()
        .expect("maximum Orchard fixture has two shared-anchor real spends");
    assert_eq!(orchard.spends.len(), ORCHARD_MAX_ACTIONS_V1);
    assert_eq!(orchard.total_value, 36);
    assert_ne!(orchard.anchor, orchard_empty_root_v1());
}
#[test]
fn ordered_proof_artifact_cardinality_is_closed_and_fail_closed() {
    let artifact = |protocol_id: PrivacyRuntimeProtocolIdV1,
                    case_kind: PrivacyReleaseCaseKindV1,
                    artifact_ordinal: u8| {
        let canonical_proof_bytes =
            vec![artifact_ordinal.saturating_add(1); usize::from(artifact_ordinal) + 1];
        PrivacyReleaseProofArtifactEvidenceV1 {
            artifact_ordinal,
            proof_sha256: sha256_v1(&canonical_proof_bytes),
            canonical_proof_bytes,
            proof_bytes_ceiling: privacy_release_proof_artifact_ceiling_v1(
                protocol_id,
                case_kind,
                artifact_ordinal,
            )
            .expect("valid fixture artifact has a canonical ceiling"),
        }
    };
    let ordinary_protocol = PrivacyRuntimeProtocolIdV1::MoneroFcmpPlusPlusV1;
    let ordinary_case = PrivacyReleaseCaseKindV1::PositiveCanonicalEndToEnd;
    let pgc_protocol = PrivacyRuntimeProtocolIdV1::AnonymousPgcKOutOfNV1;
    let maximum_case = PrivacyReleaseCaseKindV1::MaximumShapeResource;
    assert_eq!(
        privacy_release_proof_artifact_count_v1(ordinary_protocol, ordinary_case),
        1
    );
    assert_eq!(
        privacy_release_proof_artifact_count_v1(pgc_protocol, maximum_case),
        2
    );
    assert_eq!(
        privacy_release_proof_artifact_count_v1(pgc_protocol, ordinary_case),
        2
    );
    assert!(validate_privacy_release_proof_artifacts_v1(
        ordinary_protocol,
        ordinary_case,
        &[artifact(ordinary_protocol, ordinary_case, 0)],
    ));
    assert!(validate_privacy_release_proof_artifacts_v1(
        pgc_protocol,
        maximum_case,
        &[
            artifact(pgc_protocol, maximum_case, 0),
            artifact(pgc_protocol, maximum_case, 1),
        ],
    ));
    assert!(validate_privacy_release_proof_artifacts_v1(
        pgc_protocol,
        ordinary_case,
        &[
            artifact(pgc_protocol, ordinary_case, 0),
            artifact(pgc_protocol, ordinary_case, 1),
        ],
    ));
    assert_eq!(
        privacy_release_proof_artifact_ceiling_v1(pgc_protocol, ordinary_case, 0),
        u64::try_from(MAX_PGC_BOOTSTRAP_PROOF_BYTES_V1).ok()
    );
    assert_eq!(
        privacy_release_proof_artifact_ceiling_v1(pgc_protocol, ordinary_case, 1),
        u64::try_from(MAX_PGC_PAYMENT_PROOF_BYTES_V1).ok()
    );
    let valid = artifact(ordinary_protocol, ordinary_case, 0);
    let mut hash_mismatch = valid.clone();
    hash_mismatch.proof_sha256[0] ^= 1;
    let mut empty = valid.clone();
    empty.canonical_proof_bytes.clear();
    empty.proof_sha256 = sha256_v1(&empty.canonical_proof_bytes);
    let mut over_ceiling = valid.clone();
    over_ceiling.canonical_proof_bytes = vec![
        7;
        usize::try_from(over_ceiling.proof_bytes_ceiling)
            .expect("FCMP++ ceiling fits usize")
            + 1
    ];
    over_ceiling.proof_sha256 = sha256_v1(&over_ceiling.canonical_proof_bytes);
    let mut zero_ceiling = valid.clone();
    zero_ceiling.proof_bytes_ceiling = 0;
    let mut substituted_ceiling = valid.clone();
    substituted_ceiling.proof_bytes_ceiling = substituted_ceiling
        .proof_bytes_ceiling
        .checked_sub(1)
        .expect("FCMP++ ceiling is nonzero");
    let mut unbounded_ceiling = valid.clone();
    unbounded_ceiling.proof_bytes_ceiling = PRIVACY_RELEASE_MAX_PROOF_ARTIFACT_BYTES_V1 + 1;
    let mut byte_mutation = valid.clone();
    byte_mutation.canonical_proof_bytes[0] ^= 1;
    let malformed = [
        Vec::new(),
        vec![valid.clone(), valid.clone()],
        vec![hash_mismatch],
        vec![empty],
        vec![over_ceiling],
        vec![zero_ceiling],
        vec![substituted_ceiling],
        vec![unbounded_ceiling],
        vec![byte_mutation],
    ];
    for artifacts in malformed {
        assert!(!validate_privacy_release_proof_artifacts_v1(
            ordinary_protocol,
            ordinary_case,
            &artifacts,
        ));
    }
    let pgc_artifact_zero = artifact(pgc_protocol, maximum_case, 0);
    let pgc_artifact_one = artifact(pgc_protocol, maximum_case, 1);
    for artifacts in [
        vec![pgc_artifact_zero.clone()],
        vec![pgc_artifact_one.clone(), pgc_artifact_zero.clone()],
        vec![pgc_artifact_zero.clone(), pgc_artifact_zero.clone()],
        vec![
            pgc_artifact_zero.clone(),
            PrivacyReleaseProofArtifactEvidenceV1 {
                artifact_ordinal: 2,
                ..pgc_artifact_one.clone()
            },
        ],
        vec![
            pgc_artifact_zero.clone(),
            pgc_artifact_one.clone(),
            pgc_artifact_one,
        ],
    ] {
        assert!(!validate_privacy_release_proof_artifacts_v1(
            pgc_protocol,
            maximum_case,
            &artifacts,
        ));
    }
}
#[test]
fn proof_artifact_consensus_cap_is_exact_and_cap_plus_one_rejects() {
    assert_eq!(
        PRIVACY_RELEASE_MAX_PROOF_ARTIFACT_BYTES_V1,
        u64::from(TAIRA_PRIVACY_MAX_PROOF_BYTES_PER_ACTION_V1)
    );
    assert_eq!(PRIVACY_RELEASE_MAX_PROOF_ARTIFACT_BYTES_V1, 9 * 1024 * 1024);
    let protocol_id = PrivacyRuntimeProtocolIdV1::PqMaspStarkV1;
    let case_kind = PrivacyReleaseCaseKindV1::PositiveCanonicalEndToEnd;
    let ceiling = privacy_release_proof_artifact_ceiling_v1(protocol_id, case_kind, 0)
        .expect("PQ-MASP stage has one canonical ceiling");
    assert_eq!(ceiling, PRIVACY_RELEASE_MAX_PROOF_ARTIFACT_BYTES_V1);
    let canonical_proof_bytes =
        vec![0x5a; usize::try_from(ceiling).expect("Taira proof cap fits usize")];
    let mut artifact = PrivacyReleaseProofArtifactEvidenceV1 {
        artifact_ordinal: 0,
        proof_sha256: sha256_v1(&canonical_proof_bytes),
        canonical_proof_bytes,
        proof_bytes_ceiling: ceiling,
    };
    assert!(validate_privacy_release_proof_artifacts_v1(
        protocol_id,
        case_kind,
        core::slice::from_ref(&artifact),
    ));
    artifact.canonical_proof_bytes.push(0);
    artifact.proof_sha256 = sha256_v1(&artifact.canonical_proof_bytes);
    assert!(!validate_privacy_release_proof_artifacts_v1(
        protocol_id,
        case_kind,
        core::slice::from_ref(&artifact),
    ));
}
#[test]
fn every_typed_artifact_has_one_exact_bound_and_oversized_bounds_reject() {
    let mut artifact_count = 0_usize;
    for protocol_id in PrivacyRuntimeProtocolIdV1::EXACT12_PROTOCOLS {
        for case_kind in PrivacyReleaseCaseKindV1::ALL {
            let stage_count = usize::from(privacy_release_proof_artifact_count_v1(
                protocol_id,
                case_kind,
            ));
            artifact_count = artifact_count
                .checked_add(stage_count)
                .expect("closed artifact count fits usize");
            for ordinal in 0..stage_count {
                let ceiling = privacy_release_proof_artifact_ceiling_v1(
                    protocol_id,
                    case_kind,
                    u8::try_from(ordinal).expect("at most two artifacts"),
                );
                if PROTOCOLS_WITHOUT_AN_ENGINE_V1.contains(&protocol_id) {
                    assert_eq!(ceiling, None, "no engine can produce this artifact");
                    continue;
                }
                let ceiling = ceiling.expect("every required artifact has one canonical ceiling");
                assert!(ceiling > 0);
                assert!(ceiling <= PRIVACY_RELEASE_MAX_PROOF_ARTIFACT_BYTES_V1);
                // A proof one byte over its exact ceiling is refused.
                if stage_count == 1 {
                    let canonical_proof_bytes =
                        vec![0x58; usize::try_from(ceiling + 1).expect("ceiling fits usize")];
                    let artifact = PrivacyReleaseProofArtifactEvidenceV1 {
                        artifact_ordinal: 0,
                        proof_sha256: sha256_v1(&canonical_proof_bytes),
                        canonical_proof_bytes,
                        proof_bytes_ceiling: ceiling,
                    };
                    assert!(!validate_privacy_release_proof_artifacts_v1(
                        protocol_id,
                        case_kind,
                        core::slice::from_ref(&artifact),
                    ));
                }
            }
            assert!(
                privacy_release_proof_artifact_ceiling_v1(
                    protocol_id,
                    case_kind,
                    u8::try_from(stage_count).expect("at most two artifacts"),
                )
                .is_none()
            );
        }
    }
    assert_eq!(artifact_count, PRIVACY_RELEASE_PROOF_ARTIFACT_COUNT_V1);
}
#[test]
fn canonical_proof_bytes_use_json_base64_and_round_trip_exactly() {
    let protocol_id = PrivacyRuntimeProtocolIdV1::MoneroFcmpPlusPlusV1;
    let case_kind = PrivacyReleaseCaseKindV1::PositiveCanonicalEndToEnd;
    let canonical_proof_bytes = vec![0x00, 0x01, 0xfe, 0xff];
    let artifact = PrivacyReleaseProofArtifactEvidenceV1 {
        artifact_ordinal: 0,
        proof_sha256: sha256_v1(&canonical_proof_bytes),
        canonical_proof_bytes,
        proof_bytes_ceiling: privacy_release_proof_artifact_ceiling_v1(protocol_id, case_kind, 0)
            .expect("FCMP++ stage has one canonical ceiling"),
    };
    let json = norito::json::to_json(&artifact).expect("artifact JSON encodes");
    assert!(json.contains("\"canonical_proof_bytes\":\"AAH+/w==\""));
    let decoded: PrivacyReleaseProofArtifactEvidenceV1 =
        norito::json::from_str(&json).expect("artifact JSON decodes");
    assert_eq!(decoded, artifact);
    let unpadded = json.replace("AAH+/w==", "AAH+/w");
    assert!(
        norito::json::from_str::<PrivacyReleaseProofArtifactEvidenceV1>(&unpadded).is_err(),
        "non-canonical base64 spelling must reject"
    );
    let mut legacy_json = json;
    let closing_brace = legacy_json
        .pop()
        .expect("canonical artifact JSON has a closing brace");
    assert_eq!(closing_brace, '}');
    legacy_json.push_str(",\"proof_bytes\":4}");
    assert!(
        norito::json::from_str::<PrivacyReleaseProofArtifactEvidenceV1>(&legacy_json).is_err(),
        "removed reported-length field must not be accepted as a compatibility alias"
    );
}
#[test]
fn every_protocol_has_one_distinct_nonempty_canonical_descriptor() {
    let descriptors =
        PrivacyRuntimeProtocolIdV1::EXACT12_PROTOCOLS.map(privacy_release_protocol_descriptor_v1);
    assert!(descriptors.iter().all(|descriptor| !descriptor.is_empty()));
    for (index, descriptor) in descriptors.iter().enumerate() {
        assert!(!descriptors[index + 1..].contains(descriptor));
    }
}
#[test]
fn jindo_release_descriptor_binds_monomial_repetitions_and_fail_closed_qrom_gate() {
    let descriptor = privacy_release_protocol_descriptor_v1(
        PrivacyRuntimeProtocolIdV1::IrohaJindoPolynomialCommitmentV1,
    );
    assert!(descriptor.contains("challenge=32-independent-uniform-signed-monomials"));
    assert!(descriptor.contains("all-distinct-signed-monomial-differences-machine-checked-units"));
    assert!(descriptor.contains("qrom-production-certificate=unavailable"));
    assert!(descriptor.contains("split-challenge=uniform-nonzero-Fp-star"));
    assert!(descriptor.contains("wire=IJP3-no-IJP1-no-IJP2"));
    assert!(!descriptor.contains("S35"));
}

#[test]
fn zk_ace_release_descriptor_binds_final_geometry_and_unresolved_qrom_gate() {
    let protocol_id = PrivacyRuntimeProtocolIdV1::ZkAcePqAuthorizationV1;
    let descriptor = privacy_release_protocol_descriptor_v1(protocol_id);
    assert!(descriptor.contains("poseidon-x7-goldilocks-digest384-six-independent-lanes"));
    assert!(descriptor.contains("fixed-secondary=136 unique verifier queries"));
    assert!(descriptor.contains("fixed-depth=11 binary Fp4 FRI rounds"));
    assert!(descriptor.contains("proof-cap=2131222 exact bytes"));
    assert!(descriptor.contains("classical-rom-security=128"));
    assert!(descriptor.contains("qrom-qualification=unavailable"));
    assert!(descriptor.contains("activation=unavailable"));
    for case_kind in PrivacyReleaseCaseKindV1::ALL {
        assert_eq!(
            run_privacy_release_stage_v1(protocol_id, case_kind),
            Err(PrivacyReleaseEvidenceErrorV1 {
                protocol_id,
                case_kind,
                class: PrivacyReleaseEvidenceErrorClassV1::ProtocolUnavailable,
            })
        );
    }
}

#[test]
#[ignore = "operator-only native proof construction for the complete Bootle/Lantern release stage"]
fn bootle_lantern_release_stage_exercises_one_shot_issuance_and_wire_rejection() {
    let protocol_id = PrivacyRuntimeProtocolIdV1::IrohaBootleLanternAnoncredV1;
    let case_kind = PrivacyReleaseCaseKindV1::ProofCorruptionAndTruncation;
    let evidence = run_privacy_release_stage_v1(protocol_id, case_kind)
        .expect("Bootle/Lantern corruption-and-truncation release stage");
    assert_eq!(evidence.protocol_id, protocol_id);
    assert_eq!(evidence.case_kind, case_kind);
    assert_eq!(
        evidence.failure_class,
        PrivacyReleaseFailureClassV1::CanonicalWireCorruptionAndTruncationRejected
    );
    assert_eq!(evidence.proof_artifacts.len(), 1);
    assert_eq!(
        evidence.proof_artifacts[0].canonical_proof_bytes.len(),
        BOOTLE_PROOF_BYTES_V1
    );
    assert_eq!(
        evidence.proof_artifacts[0].proof_bytes_ceiling,
        u64::try_from(BOOTLE_PROOF_BYTES_V1).expect("fixed ILN1 length fits u64")
    );
    assert!(validate_privacy_release_proof_artifacts_v1(
        protocol_id,
        case_kind,
        &evidence.proof_artifacts,
    ));
}

#[test]
fn protocols_without_an_engine_have_no_release_stage() {
    for protocol_id in PROTOCOLS_WITHOUT_AN_ENGINE_V1 {
        assert!(compiled_privacy_profile_v1(protocol_id).is_err());
        assert!(
            privacy_release_protocol_descriptor_v1(protocol_id)
                .ends_with("; engine=none; activation=unavailable")
        );
        for case_kind in PrivacyReleaseCaseKindV1::ALL {
            assert!(privacy_release_resource_facts_v1(protocol_id, case_kind).is_none());
            assert_eq!(
                run_privacy_release_stage_v1(protocol_id, case_kind),
                Err(PrivacyReleaseEvidenceErrorV1 {
                    protocol_id,
                    case_kind,
                    class: PrivacyReleaseEvidenceErrorClassV1::ProtocolUnavailable,
                })
            );
        }
    }
}

#[test]
fn ironwood_is_not_an_exact12_release_evidence_coordinate() {
    let protocol_id = PrivacyRuntimeProtocolIdV1::IronwoodHalo2ActionsV1;
    assert_eq!(
        privacy_release_protocol_descriptor_v1(protocol_id),
        "ironwood-halo2-actions-v1; exact12-coordinate=excluded; qualification=unavailable; activation=unavailable-pending-governed-storage-transition"
    );
    for case_kind in PrivacyReleaseCaseKindV1::ALL {
        assert!(privacy_release_resource_facts_v1(protocol_id, case_kind).is_none());
        assert_eq!(
            run_privacy_release_stage_v1(protocol_id, case_kind),
            Err(PrivacyReleaseEvidenceErrorV1 {
                protocol_id,
                case_kind,
                class: PrivacyReleaseEvidenceErrorClassV1::ProtocolUnavailable,
            })
        );
    }
}
