use iroha_core::zk::confidential_v2;
use iroha_data_model::{
    asset::{AssetDefinitionId, AssetId},
    domain::DomainId,
    offline::{
        KAGEMUSHA_REVIEWED_SOURCE_CLOSURE_SCHEMA_V1, KagemushaRecipientOutputDerivationRequestV2,
        KagemushaReviewedSourceClosureV1, KagemushaScaledAmountV2,
    },
};
use p256::ecdsa::{SigningKey, signature::Signer as _};

use super::*;

#[cfg(feature = "privacy-production-enabled")]
const KAGEMUSHA_V4_GUARD_FD_ENV: &str = "IROHA_KAGEMUSHA_V4_GUARD_FD";
const CURRENT_TAIRA_CHAIN_ID: &str = "fc56984b-2be7-431d-840e-21514d1883f0";
// The runtime alias is exactly `sbd#cbsi`; offline wire objects carry its typed ID.
const CBSI_SBD_ASSET_DEFINITION_ID: &str = "7ZepsJTHCVLKsrFFNZGSRGZgvBhv";

/// Live phase channel inherited from the Kagemusha resource supervisor.
#[derive(Debug)]
struct KagemushaV4GuardChannel {
    #[cfg_attr(
        not(feature = "privacy-production-enabled"),
        expect(
            dead_code,
            reason = "default-build tests validate guard admission; production tests write phases"
        )
    )]
    channel: std::fs::File,
}

impl KagemushaV4GuardChannel {
    #[cfg(feature = "privacy-production-enabled")]
    fn require(initial_phase: &str) -> Result<Self, String> {
        let descriptor = std::env::var_os(KAGEMUSHA_V4_GUARD_FD_ENV);
        let mut guard = Self::from_descriptor_value(descriptor.as_deref()).map_err(|error| {
                format!(
                    "Kagemusha production acceptance requires the resource supervisor ({KAGEMUSHA_V4_GUARD_FD_ENV}): {error}"
                )
            })?;
        guard
            .write_phase(initial_phase)
            .map_err(|error| format!("Kagemusha resource-supervisor handshake failed: {error}"))?;
        Ok(guard)
    }

    #[cfg(unix)]
    fn from_descriptor_value(value: Option<&std::ffi::OsStr>) -> std::io::Result<Self> {
        use std::os::unix::fs::FileTypeExt as _;

        let value = value.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "resource-supervisor descriptor is absent",
            )
        })?;
        let descriptor = value
            .to_str()
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "descriptor is not UTF-8")
            })?
            .parse::<i32>()
            .map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "descriptor is not an integer",
                )
            })?;
        if descriptor < 3 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "descriptor must not alias standard input or output",
            ));
        }

        let mut last_error = None;
        for path in [
            format!("/proc/self/fd/{descriptor}"),
            format!("/dev/fd/{descriptor}"),
        ] {
            match std::fs::OpenOptions::new().write(true).open(path) {
                Ok(channel) => {
                    if !channel.metadata()?.file_type().is_fifo() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "resource-supervisor descriptor is not a pipe",
                        ));
                    }
                    return Ok(Self { channel });
                }
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "resource-supervisor descriptor is not open",
            )
        }))
    }

    #[cfg(not(unix))]
    fn from_descriptor_value(_value: Option<&std::ffi::OsStr>) -> std::io::Result<Self> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "resource-supervised generation requires a POSIX host",
        ))
    }

    #[cfg(feature = "privacy-production-enabled")]
    fn write_phase(&mut self, phase: &str) -> std::io::Result<()> {
        use std::io::Write as _;

        if phase.is_empty()
            || !phase.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':')
            })
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "resource-supervisor phase is not canonical ASCII",
            ));
        }
        writeln!(self.channel, "stage={phase}")?;
        self.channel.flush()
    }
}

#[cfg(unix)]
#[test]
fn raw_production_acceptance_without_guard_fd_is_rejected() {
    let error = KagemushaV4GuardChannel::from_descriptor_value(None)
        .expect_err("raw production key generation must not pass admission");
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);

    let error = KagemushaV4GuardChannel::from_descriptor_value(Some(std::ffi::OsStr::new(
        "not-a-descriptor",
    )))
    .expect_err("malformed supervisor descriptors must be rejected");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
}

#[cfg(not(unix))]
#[test]
fn raw_production_acceptance_requires_a_posix_host() {
    for descriptor in [None, Some(std::ffi::OsStr::new("not-a-descriptor"))] {
        let error = KagemushaV4GuardChannel::from_descriptor_value(descriptor)
            .expect_err("resource supervision must reject non-POSIX hosts");
        assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
    }
}

#[test]
fn recursive_spend_v4_worker_preserves_results_and_maps_panics() {
    assert_eq!(
        KAGEMUSHA_RECURSIVE_SPEND_WORKER_STACK_BYTES_V4,
        64 * 1024 * 1024
    );

    let value = run_kagemusha_recursive_spend_worker_v4(
        "krv4-test-ok",
        BridgeError::KagemushaRecursiveSpendV4Artifact,
        || Ok(21_u8),
    )
    .expect("worker result");
    assert_eq!(value, 21);

    let propagated = run_kagemusha_recursive_spend_worker_v4(
        "krv4-test-err",
        BridgeError::KagemushaRecursiveSpendV4Artifact,
        || Err::<(), _>(BridgeError::KagemushaProve),
    )
    .expect_err("work error must be preserved");
    assert_eq!(propagated.code(), ERR_KAGEMUSHA_PROVE);

    let panic_error = run_kagemusha_recursive_spend_worker_v4(
        "krv4-test-panic",
        BridgeError::KagemushaRecursiveSpendV4Artifact,
        || -> BridgeResult<()> { panic!("worker panic fixture") },
    )
    .expect_err("worker panic must map to the boundary error");
    assert_eq!(
        panic_error.code(),
        ERR_KAGEMUSHA_RECURSIVE_SPEND_V4_ARTIFACT
    );

    let recovered = run_kagemusha_recursive_spend_worker_v4(
        "krv4-test-after-panic",
        BridgeError::KagemushaRecursiveSpendV4Artifact,
        || Ok(22_u8),
    )
    .expect("the resource permit must recover after a worker panic");
    assert_eq!(recovered, 22);
}

#[test]
fn recursive_spend_v4_source_mutex_recovers_after_worker_panic() {
    let mutex = Mutex::new(());
    let panicked = std::panic::catch_unwind(|| {
        let _guard = lock_kagemusha_recursive_spend_source_mutex_v4(&mutex);
        panic!("installed source mutex poison fixture");
    });
    assert!(panicked.is_err(), "fixture must poison the mutex once");

    let _guard = lock_kagemusha_recursive_spend_source_mutex_v4(&mutex);
    assert!(!mutex.is_poisoned());
}

#[test]
fn recursive_spend_v4_worker_serializes_release_sized_lifecycles() {
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    std::thread::scope(|scope| {
        for index in 0..4 {
            let active = Arc::clone(&active);
            let peak = Arc::clone(&peak);
            scope.spawn(move || {
                run_kagemusha_recursive_spend_worker_v4(
                    "krv4-test-serialized",
                    BridgeError::KagemushaRecursiveSpendV4Artifact,
                    move || {
                        let current = active.fetch_add(1, AtomicOrdering::SeqCst) + 1;
                        peak.fetch_max(current, AtomicOrdering::SeqCst);
                        std::thread::sleep(Duration::from_millis(10 + index));
                        active.fetch_sub(1, AtomicOrdering::SeqCst);
                        Ok(())
                    },
                )
                .expect("serialized worker");
            });
        }
    });
    assert_eq!(active.load(AtomicOrdering::SeqCst), 0);
    assert_eq!(peak.load(AtomicOrdering::SeqCst), 1);
}

fn fixture_key_pair(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
        .expect("fixture seed must derive a valid keypair")
}

fn reviewed_source_closure_v1(
    source_commit: &str,
    source_tree_sha256: [u8; 32],
    seed: u8,
) -> (KagemushaReviewedSourceClosureV1, [u8; 32]) {
    let tracked_binary_diff_sha256 = Sha256::digest([seed; 32]).into();
    let untracked_path_mode_blob_oid_manifest_sha256 = Sha256::digest([]).into();
    let mut combined = Sha256::new();
    combined.update(b"iroha-source-diff-v1\0");
    combined.update(b"tracked-binary-diff-sha256\0");
    combined.update(tracked_binary_diff_sha256);
    combined.update(b"untracked-path-blob-manifest-sha256\0");
    combined.update(untracked_path_mode_blob_oid_manifest_sha256);
    let closure = KagemushaReviewedSourceClosureV1 {
        schema: KAGEMUSHA_REVIEWED_SOURCE_CLOSURE_SCHEMA_V1.to_owned(),
        base_commit: source_commit.to_owned(),
        source_commit: source_commit.to_owned(),
        source_repo_dirty: true,
        source_tree_sha256,
        tracked_binary_diff_sha256,
        untracked_file_count: 0,
        untracked_path_mode_blob_oid_manifest: Vec::new(),
        untracked_path_mode_blob_oid_manifest_sha256,
        ignored_cargo_lock_size_bytes: 1,
        ignored_cargo_lock_sha256: Sha256::digest([seed.wrapping_add(1)]).into(),
        combined_source_fingerprint_sha256: combined.finalize().into(),
    };
    let descriptor_sha256 = closure
        .canonical_descriptor_sha256()
        .expect("valid reviewed source closure fixture");
    (closure, descriptor_sha256)
}

fn lightweight_authenticated_source_v4() -> Arc<KagemushaRecursiveSpendInstalledArtifactSourceV4> {
    use iroha_crypto::SignatureOf;
    use iroha_data_model::offline::{
        KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MANIFEST_SCHEMA_V4,
        KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MANIFEST_VERSION_V4,
        KAGEMUSHA_RECURSIVE_SPEND_CRYPTOGRAPHIC_REVIEW_SCHEMA_V4,
        KAGEMUSHA_RECURSIVE_SPEND_CRYPTOGRAPHIC_REVIEW_VERSION_V4,
        KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4,
        KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_BACKEND_V4,
        KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_TRANSCRIPT_V4,
        KAGEMUSHA_RECURSIVE_SPEND_RELEASE_ATTESTATION_SCHEMA_V4,
        KAGEMUSHA_RECURSIVE_SPEND_RELEASE_AUTH_VERSION_V1,
        KAGEMUSHA_RECURSIVE_SPEND_RELEASE_AUTH_VERSION_V4,
        KAGEMUSHA_RECURSIVE_SPEND_RELEASE_POLICY_SCHEMA_V1,
        KAGEMUSHA_RECURSIVE_SPEND_STEP_EP_CIRCUIT_ID_V4,
        KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4, KAGEMUSHA_STEP_CIRCUIT_MINIMUM_K_V4,
        KAGEMUSHA_STEP_CIRCUIT_MINIMUM_UNUSABLE_ROWS_V4, KAGEMUSHA_STEP_CIRCUIT_PARAMS_VERSION_V4,
        KAGEMUSHA_STEP_CIRCUIT_RELEASE_ADVICE_COLUMNS_V4,
        KAGEMUSHA_STEP_CIRCUIT_RELEASE_LOOKUP_COLUMNS_V4, KAGEMUSHA_TOPUP_FINALITY_CIRCUIT_ID_V2,
        KAGEMUSHA_TOPUP_FINALITY_ROSTER_ARTIFACT_PURPOSE_V2,
        KAGEMUSHA_TOPUP_FINALITY_ROSTER_ARTIFACT_TYPE_V2,
        KAGEMUSHA_TOPUP_FINALITY_ROSTER_FILE_NAME_V4, KagemushaAuthenticatedReleaseV4,
        KagemushaPastaCycleArtifactKindV4 as Kind, KagemushaPastaCycleParityV1 as Parity,
        KagemushaPastaCycleProofProfileV4, KagemushaPastaPublicLayoutV4,
        KagemushaRecursiveSpendArtifactManifestV4,
        KagemushaRecursiveSpendCryptographicReviewApprovalV4,
        KagemushaRecursiveSpendCryptographicReviewEvidenceV4,
        KagemushaRecursiveSpendCryptographicReviewPayloadV4,
        KagemushaRecursiveSpendReleaseApprovalRoleV1, KagemushaRecursiveSpendReleaseApprovalV4,
        KagemushaRecursiveSpendReleaseAttestationV4, KagemushaRecursiveSpendReleasePolicyV1,
        KagemushaRecursiveSpendReleaseRolePolicyV1, KagemushaStepCircuitParamsV4,
        KagemushaTopUpFinalityRosterArtifactReferenceV4,
    };

    fn digest(bytes: &[u8]) -> [u8; 32] {
        Sha256::digest(bytes).into()
    }

    fn profile_and_frames(
        generation: &str,
        parity: Parity,
        structure_seed: u8,
    ) -> (KagemushaPastaCycleProofProfileV4, Vec<Vec<u8>>) {
        let k = KAGEMUSHA_STEP_CIRCUIT_MINIMUM_K_V4;
        let layout = KagemushaPastaPublicLayoutV4::for_ipa_round_count(k)
            .expect("lightweight fixture public layout");
        let circuit_params = KagemushaStepCircuitParamsV4 {
            version: KAGEMUSHA_STEP_CIRCUIT_PARAMS_VERSION_V4,
            k,
            num_advice_per_phase: KAGEMUSHA_STEP_CIRCUIT_RELEASE_ADVICE_COLUMNS_V4.to_vec(),
            num_lookup_advice_per_phase: KAGEMUSHA_STEP_CIRCUIT_RELEASE_LOOKUP_COLUMNS_V4.to_vec(),
            num_fixed: 1,
            lookup_bits: k - 1,
            num_instance_columns: 1,
            public_input_limbs: layout.instance_column_limbs,
            minimum_unusable_rows: KAGEMUSHA_STEP_CIRCUIT_MINIMUM_UNUSABLE_ROWS_V4,
            max_parent_proof_bytes: 128,
        };
        let mut profile = KagemushaPastaCycleProofProfileV4 {
            parity,
            circuit_id: match parity {
                Parity::StepEq => KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4,
                Parity::StepEp => KAGEMUSHA_RECURSIVE_SPEND_STEP_EP_CIRCUIT_ID_V4,
            }
            .to_owned(),
            parameter_generation: generation.to_owned(),
            ipa_k: k,
            circuit_params,
            compiled_protocol_structure_sha256: digest(&[structure_seed; 32]),
            step_proof_size_bytes: 128,
            artifacts: Vec::new(),
        };
        let mut frames = Vec::with_capacity(4);
        let mut descriptors = Vec::with_capacity(4);
        for (index, kind) in [
            Kind::ParamsIpa,
            Kind::ProvingKey,
            Kind::VerifyingKey,
            Kind::BootstrapWitness,
        ]
        .into_iter()
        .enumerate()
        {
            let payload = vec![
                structure_seed.wrapping_add(
                    u8::try_from(index).expect("four artifact roles fit u8"),
                );
                32 + index
            ];
            let mut framed = Vec::new();
            let descriptor =
                iroha_core::zk::kagemusha_artifact_v4::write_kagemusha_pasta_cycle_artifact_v4(
                    &mut framed,
                    generation,
                    &profile,
                    kind,
                    &payload,
                )
                .expect("frame lightweight authenticated artifact");
            descriptors.push(descriptor);
            frames.push(framed);
        }
        profile.artifacts = descriptors;
        profile.validate().expect("valid lightweight profile");
        (profile, frames)
    }

    let generation = "sbd-streaming-install-v4";
    let (step_eq, mut framed_artifacts) = profile_and_frames(generation, Parity::StepEq, 0x31);
    let (step_ep, step_ep_frames) = profile_and_frames(generation, Parity::StepEp, 0x61);
    framed_artifacts.extend(step_ep_frames);
    let benchmark_evidence = b"SBD streaming installer benchmark evidence".to_vec();
    let asset = AssetDefinitionId::new(
        DomainId::try_new("offline", "universal").expect("offline domain"),
        "sbd".parse().expect("SBD asset name"),
    );
    let source_commit = "0123456789abcdef0123456789abcdef01234567";
    let source_tree_sha256 = digest(b"SBD streaming installer source tree");
    let (reviewed_source_closure, reviewed_source_closure_descriptor_sha256) =
        reviewed_source_closure_v1(source_commit, source_tree_sha256, 0x21);
    let mut manifest = KagemushaRecursiveSpendArtifactManifestV4 {
        schema: KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MANIFEST_SCHEMA_V4.to_owned(),
        version: KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MANIFEST_VERSION_V4,
        bridge_abi_version: KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4,
        proof_backend: KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_BACKEND_V4.to_owned(),
        transcript_profile: KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_TRANSCRIPT_V4.to_owned(),
        generation: generation.to_owned(),
        source_commit: source_commit.to_owned(),
        source_tree_sha256,
        source_repo_dirty: true,
        reviewed_source_closure,
        reviewed_source_closure_descriptor_sha256,
        chain_id: ChainId::from("sbd-streaming-install-test"),
        asset,
        asset_scale: 2,
        activation_height: 1,
        withdrawal_height: 100,
        max_proof_bytes: 512,
        profiles: vec![step_eq, step_ep],
        topup_finality_roster_artifact: KagemushaTopUpFinalityRosterArtifactReferenceV4 {
            file_name: KAGEMUSHA_TOPUP_FINALITY_ROSTER_FILE_NAME_V4.to_owned(),
            size_bytes: 64,
            sha256: digest(b"SBD streaming installer finality roster"),
            artifact_generation: generation.to_owned(),
            circuit_id: KAGEMUSHA_TOPUP_FINALITY_CIRCUIT_ID_V2.to_owned(),
            purpose: KAGEMUSHA_TOPUP_FINALITY_ROSTER_ARTIFACT_PURPOSE_V2.to_owned(),
            artifact_type: KAGEMUSHA_TOPUP_FINALITY_ROSTER_ARTIFACT_TYPE_V2.to_owned(),
            required_bridge_abi_version: KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4,
        },
        benchmark_evidence_sha256: digest(b"SBD benchmark placeholder"),
        cryptographic_review_sha256: digest(b"SBD review placeholder"),
        release_attestation_sha256: digest(b"SBD attestation placeholder"),
    };
    let candidate = manifest
        .immutable_candidate()
        .expect("derive lightweight immutable candidate");
    let roles = [
        KagemushaRecursiveSpendReleaseApprovalRoleV1::Release,
        KagemushaRecursiveSpendReleaseApprovalRoleV1::CryptographicReview,
        KagemushaRecursiveSpendReleaseApprovalRoleV1::PhysicalDeviceBenchmark,
    ];
    let key_pairs = [
        fixture_key_pair(0x31),
        fixture_key_pair(0x32),
        fixture_key_pair(0x33),
    ];
    let policy = KagemushaRecursiveSpendReleasePolicyV1 {
        schema: KAGEMUSHA_RECURSIVE_SPEND_RELEASE_POLICY_SCHEMA_V1.to_owned(),
        version: KAGEMUSHA_RECURSIVE_SPEND_RELEASE_AUTH_VERSION_V1,
        policy_id: "sbd-streaming-install-policy-v1".to_owned(),
        roles: roles
            .iter()
            .zip(&key_pairs)
            .map(
                |(&role, key_pair)| KagemushaRecursiveSpendReleaseRolePolicyV1 {
                    role,
                    threshold: 1,
                    authorized_signers: vec![key_pair.public_key().clone()],
                },
            )
            .collect(),
    };
    let review_payload = KagemushaRecursiveSpendCryptographicReviewPayloadV4::approved(
        &candidate,
        digest(b"SBD streaming installer review report"),
        [
            digest(b"SBD streaming constraint review"),
            digest(b"SBD streaming recursion review"),
            digest(b"SBD streaming public input review"),
            digest(b"SBD streaming artifact review"),
            digest(b"SBD streaming replay review"),
            digest(b"SBD streaming parser review"),
        ],
    )
    .expect("approve lightweight candidate review");
    let cryptographic_review =
        norito::to_bytes(&KagemushaRecursiveSpendCryptographicReviewEvidenceV4 {
            schema: KAGEMUSHA_RECURSIVE_SPEND_CRYPTOGRAPHIC_REVIEW_SCHEMA_V4.to_owned(),
            version: KAGEMUSHA_RECURSIVE_SPEND_CRYPTOGRAPHIC_REVIEW_VERSION_V4,
            payload: review_payload.clone(),
            approvals: vec![KagemushaRecursiveSpendCryptographicReviewApprovalV4 {
                public_key: key_pairs[1].public_key().clone(),
                signature: SignatureOf::try_new(key_pairs[1].private_key(), &review_payload)
                    .expect("sign lightweight cryptographic review"),
            }],
        })
        .expect("encode lightweight cryptographic review");
    manifest.benchmark_evidence_sha256 = digest(&benchmark_evidence);
    manifest.cryptographic_review_sha256 = digest(&cryptographic_review);
    let subject = manifest
        .release_attestation_subject()
        .expect("derive lightweight release subject");
    let attestation = KagemushaRecursiveSpendReleaseAttestationV4 {
        schema: KAGEMUSHA_RECURSIVE_SPEND_RELEASE_ATTESTATION_SCHEMA_V4.to_owned(),
        version: KAGEMUSHA_RECURSIVE_SPEND_RELEASE_AUTH_VERSION_V4,
        subject: subject.clone(),
        approvals: roles
            .iter()
            .zip(&key_pairs)
            .map(
                |(&role, key_pair)| KagemushaRecursiveSpendReleaseApprovalV4 {
                    role,
                    public_key: key_pair.public_key().clone(),
                    signature: SignatureOf::try_new(
                        key_pair.private_key(),
                        &subject.approval_payload(role),
                    )
                    .expect("sign lightweight release approval"),
                },
            )
            .collect(),
    };
    manifest.release_attestation_sha256 =
        digest(&norito::to_bytes(&attestation).expect("encode lightweight release attestation"));
    let authenticated_release = KagemushaAuthenticatedReleaseV4::verify(
        &manifest,
        &policy,
        &attestation,
        &benchmark_evidence,
        &cryptographic_review,
    )
    .expect("authenticate lightweight signed release");
    let manifest_sha256 = authenticated_release.manifest_sha256();
    let descriptors = manifest
        .profiles
        .iter()
        .flat_map(|profile| {
            profile
                .artifacts
                .iter()
                .map(move |descriptor| (profile.parity, descriptor))
        })
        .collect::<Vec<_>>();
    assert_eq!(descriptors.len(), framed_artifacts.len());
    let artifacts = descriptors
        .into_iter()
        .zip(framed_artifacts)
        .map(|((parity, descriptor), framed)| {
            let (mut file, retained_read_only, staging_path) =
                open_kagemusha_recursive_spend_artifact_v4()
                    .expect("open lightweight artifact spool");
            file.write_all(&framed)
                .expect("write lightweight artifact spool");
            file.seek(SeekFrom::Start(0))
                .expect("rewind lightweight artifact spool");
            let mut framed_sha256 = Sha256::new();
            framed_sha256.update(&framed);
            let mut ingest = KagemushaRecursiveSpendArtifactIngestV4 {
                manifest: manifest.clone(),
                manifest_sha256,
                state: KagemushaArtifactIngestStateV4 {
                    descriptor: descriptor.clone(),
                    file: Some(file),
                    framed_sha256,
                    written: descriptor.size_bytes,
                    ready: false,
                    failed: false,
                },
                retained_read_only,
                staging_path,
                sealed_read_only: false,
            };
            validate_kagemusha_recursive_spend_artifact_spool_v4(&mut ingest)
                .expect("validate lightweight artifact spool");
            seal_kagemusha_recursive_spend_artifact_read_only_v4(&mut ingest)
                .expect("seal lightweight artifact spool read-only");
            validate_kagemusha_recursive_spend_artifact_spool_v4(&mut ingest)
                .expect("reauthenticate sealed lightweight artifact spool");
            assert!(ingest.retained_read_only.is_none());
            assert!(ingest.staging_path.is_none());
            assert!(
                ingest
                    .file
                    .as_ref()
                    .is_some_and(kagemusha_recursive_spend_file_is_read_only_v4)
            );
            KagemushaRecursiveSpendInstalledArtifactV4 {
                parity,
                descriptor: descriptor.clone(),
                file: Arc::new(Mutex::new(
                    ingest.file.take().expect("sealed lightweight artifact"),
                )),
            }
        })
        .collect();
    Arc::new(
        KagemushaRecursiveSpendInstalledArtifactSourceV4::new(authenticated_release, artifacts)
            .expect("construct lightweight authenticated source"),
    )
}

fn authenticate_lightweight_source_inventory_v4(
    source: Arc<KagemushaRecursiveSpendInstalledArtifactSourceV4>,
) -> Result<(), String> {
    use iroha_core::zk::kagemusha_artifact_source_v4::{
        KagemushaAuthenticatedArtifactSourceV4 as _,
        with_kagemusha_authenticated_artifact_payload_from_source_v4,
    };

    let roles = source
        .authenticated_release()
        .manifest()
        .profiles
        .iter()
        .flat_map(|profile| {
            profile
                .artifacts
                .iter()
                .map(move |descriptor| (profile.parity, descriptor.kind))
        })
        .collect::<Vec<_>>();
    if roles.len() != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4 {
        return Err("lightweight Kagemusha V4 source role count mismatch".to_owned());
    }
    for (parity, kind) in roles {
        with_kagemusha_authenticated_artifact_payload_from_source_v4(
            source.as_ref(),
            parity,
            kind,
            |reader, _| {
                std::io::copy(reader, &mut std::io::sink()).map_err(|error| error.to_string())?;
                Ok(())
            },
        )?;
    }
    Ok(())
}

fn lightweight_read_only_artifact_file_v4(bytes: &[u8]) -> File {
    let (mut writable, retained_read_only, staging_path) =
        open_kagemusha_recursive_spend_artifact_v4().expect("open adversarial artifact spool");
    writable
        .write_all(bytes)
        .expect("write adversarial artifact bytes");
    writable.flush().expect("flush adversarial artifact bytes");
    writable
        .sync_all()
        .expect("sync adversarial artifact bytes");
    let read_only = reopen_kagemusha_recursive_spend_artifact_read_only_v4(
        writable,
        retained_read_only,
        staging_path,
        bytes
            .len()
            .try_into()
            .expect("artifact byte length fits u64"),
    )
    .expect("seal adversarial artifact read-only");
    assert!(kagemusha_recursive_spend_file_is_read_only_v4(&read_only));
    read_only
}

#[cfg(unix)]
#[test]
fn recursive_spend_v4_artifact_spool_is_anonymous_before_streaming() {
    use std::os::unix::fs::MetadataExt as _;

    let (writable, retained_read_only, staging_path) = open_kagemusha_recursive_spend_artifact_v4()
        .expect("open anonymous production artifact spool");
    let read_only = retained_read_only.expect("retain pinned read-only descriptor");
    assert!(staging_path.is_none());
    assert_eq!(writable.metadata().expect("writable metadata").nlink(), 0);
    assert_eq!(read_only.metadata().expect("read-only metadata").nlink(), 0);
    assert!(kagemusha_recursive_spend_file_is_read_only_v4(&read_only));
}

#[cfg(unix)]
#[test]
fn recursive_spend_v4_artifact_spool_rejects_surviving_hardlink() {
    let temporary = tempfile::tempdir().expect("create hardlink adversarial directory");
    let named = tempfile::Builder::new()
        .prefix(".iroha-krv4-hardlink-")
        .tempfile_in(temporary.path())
        .expect("create hardlink adversarial spool");
    let (writable, staging_path) = named.into_parts();
    let staging_path_buf = staging_path.to_path_buf();
    let surviving = temporary.path().join("surviving-hardlink");
    std::fs::hard_link(&staging_path_buf, &surviving)
        .expect("create deterministic surviving hardlink");

    pin_and_unlink_kagemusha_recursive_spend_artifact_v4(writable, staging_path, 0)
        .expect_err("a multiply linked spool must fail closed");
    assert!(!staging_path_buf.exists());
    assert!(surviving.is_file());
}

#[cfg(unix)]
#[test]
fn recursive_spend_v4_artifact_spool_rejects_symlink_swap() {
    use std::os::unix::fs::symlink;

    let temporary = tempfile::tempdir().expect("create symlink adversarial directory");
    let named = tempfile::Builder::new()
        .prefix(".iroha-krv4-symlink-")
        .tempfile_in(temporary.path())
        .expect("create symlink adversarial spool");
    let (writable, staging_path) = named.into_parts();
    let staging_path_buf = staging_path.to_path_buf();
    let moved = temporary.path().join("moved-original");
    std::fs::rename(&staging_path_buf, &moved).expect("move original staging inode");
    symlink(&moved, &staging_path_buf).expect("replace staging name with symlink");

    pin_and_unlink_kagemusha_recursive_spend_artifact_v4(writable, staging_path, 0)
        .expect_err("a symlink-swapped spool must fail closed");
    assert!(!staging_path_buf.exists());
    assert!(moved.is_file());
}

fn request_authorization_preparation(
    platform: KagemushaRequestAuthorizationPlatformV2,
) -> KagemushaRequestAuthorizationPreparationV2 {
    KagemushaRequestAuthorizationPreparationV2 {
        version: KAGEMUSHA_REQUEST_AUTHORIZATION_PREPARATION_VERSION_V2,
        authority: AccountId::new(fixture_key_pair(0x41).public_key().clone()),
        device_id: "pk3-hardware-device".to_owned(),
        asset_definition_id: AssetDefinitionId::new(
            DomainId::try_new("pk3", "universal").expect("domain"),
            "cash".parse().expect("asset name"),
        ),
        operation_id: [0x42; 32],
        issued_at_ms: 1_900_000_000_000,
        expires_at_ms: 1_900_000_060_000,
        nonce: [0x43; 32],
        payload_digest: [0x44; 32],
        registration_hash: [0x45; 32],
        platform,
    }
}

fn shared_request_authorization_preparation(
    platform: KagemushaRequestAuthorizationPlatformV2,
) -> KagemushaRequestAuthorizationPreparationV2 {
    let authority = fixture_key_pair(0x22).public_key().clone();
    let asset_definition_id = AssetDefinitionId::from_uuid_bytes([
        0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x47, 0x08, 0x89, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F,
        0x10,
    ])
    .expect("fixed UUID-backed asset definition");
    let registration_hash =
        hex::decode("289ab8f0dcaad32e86ab947b6bd48a3a63385b4d52b85f09f54260ad106d00c3")
            .expect("fixed canonical registration hash")
            .try_into()
            .expect("registration hash length");
    KagemushaRequestAuthorizationPreparationV2 {
        version: KAGEMUSHA_REQUEST_AUTHORIZATION_PREPARATION_VERSION_V2,
        authority: AccountId::new(authority),
        device_id: "physical-device-1".to_owned(),
        asset_definition_id,
        operation_id: [0x31; 32],
        issued_at_ms: 1_000,
        expires_at_ms: 2_000,
        nonce: [0x32; 32],
        payload_digest: [0x33; 32],
        registration_hash,
        platform,
    }
}

#[test]
fn hardware_authorization_preparation_matches_shared_mobile_vector() {
    const VECTOR_PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/kagemusha_request_authorization_v2_hardware.hex"
    );

    let android = shared_request_authorization_preparation(
        KagemushaRequestAuthorizationPlatformV2::AndroidKeyMint,
    );
    let ios = shared_request_authorization_preparation(
        KagemushaRequestAuthorizationPlatformV2::IosAppAttest,
    );
    let actual = [
        (
            "authority_public_key",
            hex::encode(android.authority.expect_single_signatory().to_bytes().1),
        ),
        ("registration_hash", hex::encode(android.registration_hash)),
        (
            "android_preparation",
            hex::encode(norito::to_bytes(&android).expect("encode Android preparation")),
        ),
        (
            "android_signing_preimage",
            hex::encode(android.signing_bytes().expect("Android signing preimage")),
        ),
        (
            "ios_preparation",
            hex::encode(norito::to_bytes(&ios).expect("encode iOS preparation")),
        ),
        (
            "ios_client_data_hash",
            hex::encode(ios.signing_bytes().expect("iOS clientDataHash")),
        ),
    ];
    let expected_text = std::fs::read_to_string(VECTOR_PATH).expect("read shared vector");
    let expected = expected_text
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            (!line.is_empty() && !line.starts_with('#'))
                .then(|| line.split_once('='))
                .flatten()
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let mismatches = actual
        .iter()
        .filter(|(name, value)| expected.get(name).copied() != Some(value.as_str()))
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>();
    assert!(
        mismatches.is_empty(),
        "shared mobile hardware-authorization vector drift:\n{}",
        mismatches.join("\n"),
    );
}

fn p256_signing_key() -> SigningKey {
    SigningKey::from_bytes((&[0x46; 32]).into()).expect("valid deterministic P-256 scalar")
}

fn receiver_offer_finality_chain(
    chain_id: &ChainId,
    proof_count: usize,
    first_time_ms: u64,
    ordinary_writes_root: Hash,
) -> Vec<iroha_data_model::bridge::BridgeFinalityProof> {
    use iroha_data_model::{
        block::consensus_v2::{
            BlockSubject, ConsensusMode, ConsensusRound, DataAvailabilityLayout, DualQuorum,
            ExecutionCommitment, GlobalPhase, HeightContext, PayloadEncoding, QuorumCertificate,
            ValidatorPower, finality::V2FinalityArtifact,
        },
        bridge::{BRIDGE_FINALITY_PROOF_VERSION_V2, BridgeFinalityProof},
        peer::PeerId,
    };

    let mut keys = (0_u8..4)
        .map(|index| {
            KeyPair::try_from_seed(
                vec![0xD0_u8.saturating_add(index); 32],
                Algorithm::BlsNormal,
            )
            .expect("derive deterministic receiver-offer validator")
        })
        .collect::<Vec<_>>();
    keys.sort_by(|left, right| {
        PeerId::new(left.public_key().clone()).cmp(&PeerId::new(right.public_key().clone()))
    });
    let roster = keys
        .iter()
        .zip([40_u64, 30, 20, 10])
        .map(|(key, power)| ValidatorPower {
            validator: PeerId::new(key.public_key().clone()),
            power,
        })
        .collect::<Vec<_>>();
    let quorum = DualQuorum::from_roster(&roster).expect("valid four-validator roster");
    let pops = keys
        .iter()
        .map(|key| {
            iroha_crypto::bls_normal_pop_prove(key.private_key())
                .expect("derive receiver-offer validator PoP")
        })
        .collect::<Vec<_>>();
    let mut proofs = Vec::with_capacity(proof_count);
    for offset in 0..proof_count {
        let height = u64::try_from(offset).expect("proof offset fits u64") + 1;
        let parent = proofs
            .last()
            .map(|proof: &BridgeFinalityProof| &proof.finality_artifact);
        let header = iroha_data_model::block::BlockHeader::new(
            NonZeroU64::new(height).expect("nonzero offer finality height"),
            parent.map(|artifact| artifact.block_hash),
            None,
            None,
            first_time_ms + u64::try_from(offset).expect("proof offset fits u64") * 500,
            0,
        );
        let context = HeightContext {
            chain_id: chain_id.clone(),
            protocol_version: iroha_data_model::block::consensus_v2::PROTOCOL_VERSION,
            height,
            epoch: 0,
            epoch_end_height: 100,
            next_epoch_snapshot: None,
            mode: ConsensusMode::Npos,
            parent_commit_qc: parent.map(|artifact| artifact.commit_qc.clone()),
            snapshot_bootstrap: None,
            quorum,
            roster: roster.clone(),
            nexus_amx_context_hash: Hash::new(b"receiver-offer size fixture nexus context"),
            execution_policy_hash: iroha_crypto::Hash::new(b"test execution policy"),
            da_layout: DataAvailabilityLayout {
                encoding: PayloadEncoding::Plain,
                chunk_size_bytes: 1_024,
                data_shards: 0,
                parity_shards: 0,
                max_payload_size_bytes: 4_096,
                max_chunk_count: 4,
            },
            leader_seed: [0xD5; 32],
        };
        let subject = BlockSubject {
            parent_block_hash: header.prev_block_hash(),
            block_hash: header.hash(),
            payload_hash: Hash::new(b"receiver-offer size fixture payload"),
        };
        let round = ConsensusRound {
            context_id: context.id(),
            height,
            view: 0,
        };
        let execution_commitment = ExecutionCommitment::without_topups_or_merge_carrier(
            Hash::new(b"receiver-offer size fixture parent state"),
            Hash::new(b"receiver-offer size fixture post state"),
            ordinary_writes_root,
            1,
            Hash::new(b"receiver-offer size fixture executed wire"),
        );
        let mut commit_qc = QuorumCertificate {
            round,
            proposal_round: round,
            phase: GlobalPhase::Commit,
            subject,
            execution_commitment,
            signers: vec![0, 1, 2],
            aggregate_signature: vec![1],
        };
        let preimage = commit_qc
            .signer_preimage(&context, 0)
            .expect("valid receiver-offer signer preimage");
        let signatures = commit_qc
            .signers
            .iter()
            .map(|index| {
                Signature::try_new(
                    keys[usize::try_from(*index).expect("validator index")].private_key(),
                    &preimage,
                )
                .expect("sign receiver-offer finality vote")
                .payload()
                .to_vec()
            })
            .collect::<Vec<_>>();
        commit_qc.aggregate_signature = iroha_crypto::bls_normal_aggregate_signatures(
            &signatures.iter().map(Vec::as_slice).collect::<Vec<_>>(),
        )
        .expect("aggregate receiver-offer finality votes");
        let artifact = V2FinalityArtifact::new(context, subject, commit_qc, pops.clone());
        artifact
            .verify()
            .expect("realistic finality artifact verifies");
        proofs.push(BridgeFinalityProof {
            version: BRIDGE_FINALITY_PROOF_VERSION_V2,
            block_header: header,
            finality_artifact: artifact,
        });
    }
    proofs
}

fn receiver_offer_sparse_root(
    proof: &iroha_data_model::offline::KagemushaActiveReceiverWitnessProofV1,
) -> Hash {
    let path = Hash::new(&proof.key);
    let value_hash = Hash::new(&proof.value);
    let mut preimage = Vec::with_capacity(1 + 2 * Hash::LENGTH);
    preimage.push(0);
    preimage.extend_from_slice(path.as_ref());
    preimage.extend_from_slice(value_hash.as_ref());
    let mut current = Hash::new(preimage);
    for (level, sibling) in proof.siblings.iter().copied().enumerate() {
        let path_bit = 255_usize.saturating_sub(level);
        let right = path.as_ref()[path_bit / 8] & (1_u8 << (path_bit % 8)) != 0;
        let (left, right) = if right {
            (sibling, current)
        } else {
            (current, sibling)
        };
        let mut node = Vec::with_capacity(1 + 2 * Hash::LENGTH);
        node.push(1);
        node.extend_from_slice(left.as_ref());
        node.extend_from_slice(right.as_ref());
        current = Hash::new(node);
    }
    current
}

const RECEIVER_OFFER_PUBLISHER_SEED_V1: [u8; 32] = [0x5A; 32];
const RECEIVER_OFFER_PUBLISHER_ISSUED_AT_MS_V1: u64 = 1_900_000_000_000;
const RECEIVER_OFFER_PUBLISHER_EXPIRES_AT_MS_V1: u64 = 1_900_000_600_000;

fn receiver_offer_publisher_key_pair_v1() -> KeyPair {
    let private_key = PrivateKey::from_bytes(Algorithm::Ed25519, &RECEIVER_OFFER_PUBLISHER_SEED_V1)
        .expect("valid deterministic receiver-offer publisher seed");
    KeyPair::from_private_key(private_key)
        .expect("derive deterministic receiver-offer publisher keypair")
}

fn receiver_offer_publisher_envelope_v1(
    lineage: &iroha_torii_shared::offline_api::OfflineRecipientRegistrationLineage,
) -> Vec<u8> {
    const DOMAIN: &[u8] = b"iroha.kagemusha.finality-checkpoint-update.v1\0";

    let anchor = lineage
        .finality_chain
        .first()
        .expect("nonempty receiver-offer finality chain");
    let chain = lineage.selector.chain_id.as_str().as_bytes();
    let chain_length = u16::try_from(chain.len()).expect("fixture chain ID fits u16");
    let mut payload = Vec::with_capacity(DOMAIN.len() + 2 + 4 * 8 + 2 + chain.len() + 32);
    payload.extend_from_slice(DOMAIN);
    payload.extend_from_slice(&1_u16.to_be_bytes());
    payload.extend_from_slice(&1_u64.to_be_bytes());
    payload.extend_from_slice(&RECEIVER_OFFER_PUBLISHER_ISSUED_AT_MS_V1.to_be_bytes());
    payload.extend_from_slice(&RECEIVER_OFFER_PUBLISHER_EXPIRES_AT_MS_V1.to_be_bytes());
    payload.extend_from_slice(&anchor.finality_artifact.height.to_be_bytes());
    payload.extend_from_slice(&chain_length.to_be_bytes());
    payload.extend_from_slice(chain);
    payload.extend_from_slice(anchor.finality_artifact.context_id().0.as_ref());

    let key_pair = receiver_offer_publisher_key_pair_v1();
    let signature = Signature::try_new(key_pair.private_key(), &payload)
        .expect("sign deterministic receiver-offer publisher payload");
    signature
        .verify(key_pair.public_key(), &payload)
        .expect("deterministic receiver-offer publisher signature verifies");
    assert_eq!(signature.payload().len(), 64);
    format!(
        "{{\"v\":1,\"alg\":\"Ed25519\",\"payload_base64\":\"{}\",\"signature_base64\":\"{}\"}}",
        b64gp::STANDARD.encode(&payload),
        b64gp::STANDARD.encode(signature.payload()),
    )
    .into_bytes()
}

fn realistic_recipient_receive_offer_v2(
    proof_count: usize,
) -> iroha_torii_shared::offline_api::OfflineRecipientReceiveOfferV2 {
    use iroha_data_model::offline::{
        KAGEMUSHA_ACTIVE_RECEIVER_WITNESS_KEY_V1, KagemushaActiveReceiverActiveEntryV1,
        KagemushaActiveReceiverEntryV1, KagemushaActiveReceiverKeyV1,
        KagemushaActiveReceiverSnapshotV1, KagemushaActiveReceiverValueV1,
        KagemushaActiveReceiverWitnessProofV1,
    };
    use iroha_torii_shared::offline_api::{
        OFFLINE_RECIPIENT_LINEAGE_VERSION, OfflineRecipientLineageSelectorV2,
        OfflineRecipientReceiveOfferV2, OfflineRecipientRegistrationLineage,
    };

    let chain_id = CURRENT_TAIRA_CHAIN_ID
        .parse::<ChainId>()
        .expect("current Taira chain id");
    let sbd_asset = CBSI_SBD_ASSET_DEFINITION_ID
        .parse::<AssetDefinitionId>()
        .expect("canonical SBD asset definition");
    let request = peer_split_recipient_request_for_asset_v4(
        &chain_id,
        &sbd_asset,
        KagemushaScaledAmountV2::new(625, 2).expect("receiver-offer amount"),
        0xE1,
    );
    let first_time_ms = 1_900_000_000_000;
    let evaluated_height = u64::try_from(proof_count).expect("proof count fits u64");
    let evaluated_at_ms =
        first_time_ms + u64::try_from(proof_count - 1).expect("proof count fits u64") * 500;
    let policy_hash = Hash::new(b"receiver-offer governed policy");
    let active_entry =
        KagemushaActiveReceiverEntryV1::Active(KagemushaActiveReceiverActiveEntryV1 {
            key: KagemushaActiveReceiverKeyV1 {
                account_id: request.recipient().clone(),
                device_id: request.receiver_device_id().to_owned(),
                asset_definition_id: request.asset().clone(),
            },
            value: KagemushaActiveReceiverValueV1 {
                registration_hash: Hash::new(b"receiver-offer registration"),
                registration_state_hash: Hash::new(b"receiver-offer protected state"),
                admission_policy_hash: policy_hash,
                current_policy_hash: policy_hash,
                admission_height: 1,
                admission_transaction_hash: Hash::new(b"receiver-offer admission tx"),
                public_key: *request.receiver_public_key(),
                expires_at_ms: first_time_ms + 10 * 60 * 1_000,
                account_exists: true,
                asset_definition_exists: true,
            },
        });
    let snapshot = KagemushaActiveReceiverSnapshotV1::available(
        evaluated_height,
        evaluated_at_ms,
        policy_hash,
        vec![active_entry.clone()],
    )
    .expect("one-entry active receiver snapshot");
    let (_, active_receiver_membership) = snapshot
        .active_membership(active_entry.key())
        .expect("active receiver membership");
    let active_receiver_witness = KagemushaActiveReceiverWitnessProofV1 {
        key: KAGEMUSHA_ACTIVE_RECEIVER_WITNESS_KEY_V1.to_vec(),
        value: norito::to_bytes(&snapshot.commitment).expect("snapshot commitment archive"),
        siblings: vec![Hash::new([]); 256],
    };
    let ordinary_writes_root = receiver_offer_sparse_root(&active_receiver_witness);
    assert!(active_receiver_witness.verify(ordinary_writes_root));
    let finality_chain = receiver_offer_finality_chain(
        request.chain_id(),
        proof_count,
        first_time_ms,
        ordinary_writes_root,
    );
    let tip = finality_chain
        .last()
        .expect("nonempty offer finality chain");
    let selector = OfflineRecipientLineageSelectorV2 {
        chain_id: request.chain_id().clone(),
        recipient: request.recipient().clone(),
        receiver_device_id: request.receiver_device_id().to_owned(),
        asset: request.asset().clone(),
    };
    let lineage = OfflineRecipientRegistrationLineage {
        version: OFFLINE_RECIPIENT_LINEAGE_VERSION,
        selector,
        active_receiver_entry: active_entry,
        active_receiver_membership,
        active_receiver_witness,
        evaluated_context_id: tip.finality_artifact.context_id(),
        evaluated_block_height: tip.finality_artifact.height,
        evaluated_block_hash: hex::encode(tip.finality_artifact.block_hash.as_ref()),
        finality_chain,
    };
    let publisher_checkpoint_envelope = receiver_offer_publisher_envelope_v1(&lineage);
    OfflineRecipientReceiveOfferV2 {
        version: OFFLINE_RECIPIENT_LINEAGE_VERSION,
        request,
        lineage,
        publisher_checkpoint_envelope: Some(publisher_checkpoint_envelope),
    }
}

fn realistic_recipient_receive_offer_with_envelope_size_v2(
    proof_count: usize,
    publisher_envelope_bytes: usize,
) -> iroha_torii_shared::offline_api::OfflineRecipientReceiveOfferV2 {
    let mut offer = realistic_recipient_receive_offer_v2(proof_count);
    offer.publisher_checkpoint_envelope = Some(vec![0xE7; publisher_envelope_bytes]);
    offer
}

fn recipient_offer_fresh_amount_request_v2(
    offer: &iroha_torii_shared::offline_api::OfflineRecipientReceiveOfferV2,
) -> iroha_data_model::offline::KagemushaRecipientPaymentRequestV2 {
    peer_split_recipient_request_for_asset_and_request_v4(
        &offer.lineage.selector.chain_id,
        &offer.lineage.selector.asset,
        KagemushaScaledAmountV2::new(700, 2).expect("fresh receiver-offer amount"),
        0xE1,
        0xE2,
        1_900_000_000_000,
        1_900_000_300_000,
    )
}

fn decode_hex_fixture(encoded: &str) -> Vec<u8> {
    hex::decode(encoded.split_whitespace().collect::<String>()).expect("valid hex fixture")
}

fn recipient_offer_trusted_checkpoint_v2(
    offer: &iroha_torii_shared::offline_api::OfflineRecipientReceiveOfferV2,
) -> [u8; 40] {
    let anchor = offer
        .lineage
        .finality_chain
        .first()
        .expect("nonempty receiver-offer finality chain");
    let mut checkpoint = [0_u8; 40];
    checkpoint[..8].copy_from_slice(&anchor.finality_artifact.height.to_be_bytes());
    checkpoint[8..].copy_from_slice(anchor.finality_artifact.context_id().0.as_ref());
    checkpoint
}

fn fixture_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut encoded = String::with_capacity(bytes.len() * 2 + bytes.len() / 32 + 1);
    for chunk in bytes.chunks(32) {
        for byte in chunk {
            write!(encoded, "{byte:02x}").expect("write fixture hex");
        }
        encoded.push('\n');
    }
    encoded
}

#[test]
#[ignore = "fixture regeneration is an explicit maintainer action"]
fn regenerate_recipient_receive_offer_v2_fixtures() {
    let offer = realistic_recipient_receive_offer_v2(1);
    let fresh_amount_request = recipient_offer_fresh_amount_request_v2(&offer);
    let publisher_key_pair = receiver_offer_publisher_key_pair_v1();
    let publisher_public_key = publisher_key_pair.public_key().to_bytes().1.to_vec();
    let fixture_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures");
    let fixtures = [
        (
            "offline_recipient_receive_offer_v2.hex",
            norito::to_bytes(&offer).expect("encode receiver offer"),
        ),
        (
            "offline_recipient_payment_request_v2.hex",
            norito::to_bytes(&offer.request).expect("encode recipient request"),
        ),
        (
            "offline_recipient_payment_request_v2_fresh_amount.hex",
            norito::to_bytes(&fresh_amount_request).expect("encode fresh-amount recipient request"),
        ),
        (
            "offline_recipient_registration_lineage_v2.hex",
            norito::to_bytes(&offer.lineage).expect("encode recipient lineage"),
        ),
        (
            "offline_recipient_checkpoint_envelope.hex",
            offer
                .publisher_checkpoint_envelope
                .clone()
                .expect("receiver offer publisher envelope"),
        ),
        (
            "offline_recipient_checkpoint_publisher_public_key.hex",
            publisher_public_key,
        ),
        (
            "offline_recipient_trusted_checkpoint_v2.hex",
            recipient_offer_trusted_checkpoint_v2(&offer).to_vec(),
        ),
    ];
    for (name, bytes) in fixtures {
        std::fs::write(fixture_dir.join(name), fixture_hex(&bytes))
            .expect("write receiver-offer fixture");
    }
}

#[test]
fn receiver_offer_size_budget_covers_one_realistic_finality_proof() {
    use iroha_torii_shared::offline_api::{
        OFFLINE_RECIPIENT_LINEAGE_MAX_RESPONSE_BYTES, OFFLINE_RECIPIENT_OFFER_MAX_PEER_BYTES,
        OFFLINE_RECIPIENT_OFFER_MAX_PEER_WIRE_BYTES,
        OFFLINE_RECIPIENT_OFFER_PEER_WIRE_HEADER_BYTES,
    };

    let one = realistic_recipient_receive_offer_v2(1);
    assert_eq!(one.request.chain_id.as_str(), CURRENT_TAIRA_CHAIN_ID);
    assert_eq!(one.request.asset.to_string(), CBSI_SBD_ASSET_DEFINITION_ID);
    assert_eq!(one.lineage.selector.chain_id, one.request.chain_id);
    assert_eq!(one.lineage.selector.asset, one.request.asset);
    let one_bytes = norito::to_bytes(&one).expect("encode one-proof offer");
    assert_eq!(one_bytes.len(), 12_363);
    assert_eq!(
        one_bytes,
        decode_hex_fixture(include_str!(
            "../../../tests/fixtures/offline_recipient_receive_offer_v2.hex"
        ))
    );
    assert_eq!(
        norito::to_bytes(&one.request).expect("encode offer request"),
        decode_hex_fixture(include_str!(
            "../../../tests/fixtures/offline_recipient_payment_request_v2.hex"
        ))
    );
    let fresh_amount_request = recipient_offer_fresh_amount_request_v2(&one);
    assert_ne!(fresh_amount_request.amount, one.request.amount);
    assert_ne!(fresh_amount_request.request_id, one.request.request_id);
    assert_eq!(fresh_amount_request.chain_id, one.request.chain_id);
    assert_eq!(fresh_amount_request.asset, one.request.asset);
    assert_eq!(fresh_amount_request.recipient, one.request.recipient);
    assert_eq!(
        fresh_amount_request.receiver_device_id,
        one.request.receiver_device_id
    );
    assert_eq!(
        fresh_amount_request.receiver_public_key,
        one.request.receiver_public_key
    );
    assert_eq!(fresh_amount_request.expires_at_ms, 1_900_000_300_000);
    assert_eq!(
        norito::to_bytes(&fresh_amount_request).expect("encode fresh-amount request"),
        decode_hex_fixture(include_str!(
            "../../../tests/fixtures/offline_recipient_payment_request_v2_fresh_amount.hex"
        ))
    );
    let trusted = &one.lineage.finality_chain[0].finality_artifact;
    one.lineage
        .verify_against(
            &fresh_amount_request,
            1_900_000_001_000,
            trusted.height,
            *trusted.context_id().0.as_ref(),
        )
        .expect("one request-independent lineage verifies a fresh SBD amount request");
    assert_eq!(
        norito::to_bytes(&one.lineage).expect("encode offer lineage"),
        decode_hex_fixture(include_str!(
            "../../../tests/fixtures/offline_recipient_registration_lineage_v2.hex"
        ))
    );
    assert_eq!(
        one.publisher_checkpoint_envelope
            .as_deref()
            .expect("offer envelope"),
        decode_hex_fixture(include_str!(
            "../../../tests/fixtures/offline_recipient_checkpoint_envelope.hex"
        ))
    );
    let publisher_key_pair = receiver_offer_publisher_key_pair_v1();
    let publisher_public_key = publisher_key_pair.public_key().to_bytes().1;
    assert_eq!(
        hex::encode(publisher_public_key),
        "0d7550754e0800a5d237eef5826035766b9b3e5a15868a940ab289958788e3b0"
    );
    assert_eq!(
        b64gp::STANDARD.encode(publisher_public_key),
        "DXVQdU4IAKXSN+71gmA1dmubPloVhoqUCrKJlYeI47A="
    );
    assert_eq!(
        publisher_public_key,
        decode_hex_fixture(include_str!(
            "../../../tests/fixtures/offline_recipient_checkpoint_publisher_public_key.hex"
        ))
    );
    assert_eq!(
        recipient_offer_trusted_checkpoint_v2(&one),
        decode_hex_fixture(include_str!(
            "../../../tests/fixtures/offline_recipient_trusted_checkpoint_v2.hex"
        ))
        .as_slice()
    );
    let decoded_one = norito::decode_from_bytes::<
        iroha_torii_shared::offline_api::OfflineRecipientReceiveOfferV2,
    >(&one_bytes)
    .expect("decode canonical one-proof offer fixture");
    assert_eq!(decoded_one, one);
    assert_eq!(
        norito::to_bytes(&decoded_one).expect("re-encode canonical offer fixture"),
        one_bytes
    );
    assert_eq!(OFFLINE_RECIPIENT_OFFER_MAX_PEER_BYTES, 24_576);
    assert_eq!(OFFLINE_RECIPIENT_OFFER_PEER_WIRE_HEADER_BYTES, 84);
    assert_eq!(OFFLINE_RECIPIENT_OFFER_MAX_PEER_WIRE_BYTES, 24_660);
    assert!(one_bytes.len() <= OFFLINE_RECIPIENT_OFFER_MAX_PEER_BYTES);
    assert_eq!(
        one_bytes.len() + OFFLINE_RECIPIENT_OFFER_PEER_WIRE_HEADER_BYTES,
        12_447
    );
    assert!(
        one_bytes.len() + OFFLINE_RECIPIENT_OFFER_PEER_WIRE_HEADER_BYTES
            <= OFFLINE_RECIPIENT_OFFER_MAX_PEER_WIRE_BYTES
    );
    one.validate_structure()
        .expect("one-proof offer fits direct peer transport");

    let worst_case = realistic_recipient_receive_offer_with_envelope_size_v2(1, 2 * 1_024);
    let worst_case_bytes = norito::to_bytes(&worst_case).expect("encode worst-case-envelope offer");
    assert!(worst_case_bytes.len() <= OFFLINE_RECIPIENT_OFFER_MAX_PEER_BYTES);
    worst_case
        .validate_structure()
        .expect("one-proof offer fits with a maximum-size publisher envelope");
    let decoded_worst_case = decode_canonical_kagemusha_archive::<
        iroha_torii_shared::offline_api::OfflineRecipientReceiveOfferV2,
    >(&worst_case_bytes)
    .expect("bounded specialized decoder accepts a maximum-envelope peer offer");
    assert_eq!(decoded_worst_case, worst_case);

    let maximum = realistic_recipient_receive_offer_with_envelope_size_v2(64, 2 * 1_024);
    let maximum_bytes = norito::to_bytes(&maximum).expect("encode 64-proof offer");
    assert!(maximum_bytes.len() > OFFLINE_RECIPIENT_OFFER_MAX_PEER_BYTES);
    assert!(maximum_bytes.len() <= OFFLINE_RECIPIENT_LINEAGE_MAX_RESPONSE_BYTES);
    assert!(maximum.validate_structure().is_err());
    let decoded_maximum = decode_canonical_kagemusha_archive::<
        iroha_torii_shared::offline_api::OfflineRecipientReceiveOfferV2,
    >(&maximum_bytes)
    .expect("bounded specialized decoder accepts a canonical 64-proof offer");
    assert_eq!(decoded_maximum, maximum);
    let maximum_lineage_bytes =
        norito::to_bytes(&maximum.lineage).expect("encode 64-proof lineage");
    let decoded_maximum_lineage = decode_canonical_kagemusha_archive::<
        iroha_torii_shared::offline_api::OfflineRecipientRegistrationLineage,
    >(&maximum_lineage_bytes)
    .expect("bounded specialized decoder accepts a canonical 64-proof lineage");
    assert_eq!(decoded_maximum_lineage, maximum.lineage);
    eprintln!(
        "receiver offer canonical sizes: one_proof={} one_wire={} max64={} max64_wire={}",
        one_bytes.len(),
        one_bytes.len() + OFFLINE_RECIPIENT_OFFER_PEER_WIRE_HEADER_BYTES,
        maximum_bytes.len(),
        maximum_bytes.len() + OFFLINE_RECIPIENT_OFFER_PEER_WIRE_HEADER_BYTES,
    );
}

#[test]
fn receiver_offer_bridge_roundtrip_and_adversarial_inputs_fail_closed() {
    use iroha_data_model::offline::{
        KagemushaActiveReceiverAmbiguousEntryV1, KagemushaActiveReceiverEntryV1,
    };

    let offer = realistic_recipient_receive_offer_v2(1);
    let offer_bytes = norito::to_bytes(&offer).expect("encode canonical receiver offer");
    let request_bytes = norito::to_bytes(&offer.request).expect("encode canonical request");
    let lineage_bytes = norito::to_bytes(&offer.lineage).expect("encode canonical lineage");
    let envelope = offer
        .publisher_checkpoint_envelope()
        .expect("fixture publisher envelope");
    let created =
        kagemusha_recipient_receive_offer_create_v2(&request_bytes, &lineage_bytes, envelope)
            .expect("native offer creation succeeds");
    assert_eq!(created, offer_bytes);
    let projected = kagemusha_recipient_receive_offer_project_v2(&created)
        .expect("strict native projection succeeds");
    assert_eq!(projected.request_archive, request_bytes);
    assert_eq!(projected.lineage_archive, lineage_bytes);
    assert_eq!(projected.publisher_checkpoint_envelope, envelope);

    let anchor = &offer.lineage.finality_chain[0].finality_artifact;
    let anchor_context = *anchor.context_id().0.as_ref();
    let verified_at_ms = 1_900_000_001_000;
    let (verified_projection, verified) = kagemusha_recipient_receive_offer_verify_v2(
        &created,
        verified_at_ms,
        anchor.height,
        anchor_context,
    )
    .expect("whole canonical offer verifies");
    assert_eq!(verified_projection.request_archive, request_bytes);
    assert_eq!(verified_projection.publisher_checkpoint_envelope, envelope);
    assert_eq!(verified.lineage_archive, lineage_bytes);
    assert_eq!(
        &verified.promoted_checkpoint[..8],
        &offer.lineage.evaluated_block_height.to_be_bytes()
    );

    assert!(
        kagemusha_recipient_receive_offer_create_v2(&request_bytes, &lineage_bytes, &[],).is_err()
    );
    assert!(
        kagemusha_recipient_receive_offer_create_v2(
            &request_bytes,
            &lineage_bytes,
            &vec![1; 2 * 1_024 + 1],
        )
        .is_err()
    );
    let mut missing_envelope = offer.clone();
    missing_envelope.publisher_checkpoint_envelope = None;
    assert!(
        kagemusha_recipient_receive_offer_project_v2(
            &norito::to_bytes(&missing_envelope).expect("encode missing-envelope offer")
        )
        .is_err()
    );
    let mut empty_envelope = offer.clone();
    empty_envelope.publisher_checkpoint_envelope = Some(Vec::new());
    assert!(empty_envelope.validate_structure().is_err());
    let mut oversized_envelope = offer.clone();
    oversized_envelope.publisher_checkpoint_envelope = Some(vec![1; 2 * 1_024 + 1]);
    assert!(oversized_envelope.validate_structure().is_err());

    let mut substituted_request = offer.clone();
    substituted_request
        .request
        .receiver_device_id
        .push_str("-substituted");
    assert!(substituted_request.validate_structure().is_err());
    let mut selector_mismatch = offer.clone();
    selector_mismatch
        .lineage
        .selector
        .receiver_device_id
        .push_str("-wrong");
    assert!(selector_mismatch.validate_structure().is_err());
    let mut asset_mismatch = offer.clone();
    asset_mismatch.lineage.selector.asset = AssetDefinitionId::new(
        DomainId::try_new("offline", "universal").expect("alternate domain"),
        "other".parse().expect("alternate asset name"),
    );
    assert!(asset_mismatch.validate_structure().is_err());

    assert!(
        offer
            .lineage
            .verify_against(
                &offer.request,
                verified_at_ms,
                anchor.height + 1,
                anchor_context,
            )
            .is_err()
    );
    let mut wrong_context = anchor_context;
    wrong_context[0] ^= 1;
    assert!(
        offer
            .lineage
            .verify_against(&offer.request, verified_at_ms, anchor.height, wrong_context,)
            .is_err()
    );
    assert!(
        offer
            .lineage
            .verify_against(
                &offer.request,
                1_899_999_999_999,
                anchor.height,
                anchor_context,
            )
            .is_err()
    );
    assert!(
        offer
            .lineage
            .verify_against(
                &offer.request,
                1_900_000_300_001,
                anchor.height,
                anchor_context,
            )
            .is_err()
    );
    assert!(
        offer
            .lineage
            .verify_against(
                &offer.request,
                offer.request.expires_at_ms(),
                anchor.height,
                anchor_context,
            )
            .is_err()
    );

    let three = realistic_recipient_receive_offer_v2(3);
    let suffix_anchor = &three.lineage.finality_chain[1].finality_artifact;
    three
        .lineage
        .verify_against(
            &three.request,
            1_900_000_003_000,
            suffix_anchor.height,
            *suffix_anchor.context_id().0.as_ref(),
        )
        .expect("a newer durable checkpoint verifies the in-chain suffix");
    let mut skipped = three.clone();
    skipped.lineage.finality_chain.remove(1);
    assert!(
        skipped
            .lineage
            .verify_against(
                &skipped.request,
                1_900_000_003_000,
                1,
                *three.lineage.finality_chain[0]
                    .finality_artifact
                    .context_id()
                    .0
                    .as_ref()
            )
            .is_err()
    );
    let mut reordered = three.clone();
    reordered.lineage.finality_chain.swap(0, 1);
    assert!(
        reordered
            .lineage
            .verify_against(
                &reordered.request,
                1_900_000_003_000,
                1,
                *three.lineage.finality_chain[0]
                    .finality_artifact
                    .context_id()
                    .0
                    .as_ref()
            )
            .is_err()
    );
    let mut tampered_finality = offer.clone();
    tampered_finality.lineage.finality_chain[0]
        .finality_artifact
        .commit_qc
        .aggregate_signature[0] ^= 1;
    assert!(
        tampered_finality
            .lineage
            .verify_against(
                &tampered_finality.request,
                verified_at_ms,
                anchor.height,
                anchor_context
            )
            .is_err()
    );
    let mut oversized_chain = offer.clone();
    oversized_chain.lineage.finality_chain = vec![offer.lineage.finality_chain[0].clone(); 65];
    assert!(
        oversized_chain
            .lineage
            .verify_against(
                &oversized_chain.request,
                verified_at_ms,
                anchor.height,
                anchor_context
            )
            .is_err()
    );

    let mut tip_height = offer.clone();
    tip_height.lineage.evaluated_block_height += 1;
    assert!(
        tip_height
            .lineage
            .verify_against(
                &tip_height.request,
                verified_at_ms,
                anchor.height,
                anchor_context
            )
            .is_err()
    );
    let mut tip_hash = offer.clone();
    tip_hash.lineage.evaluated_block_hash = hex::encode(Hash::new(b"wrong tip").as_ref());
    assert!(
        tip_hash
            .lineage
            .verify_against(
                &tip_hash.request,
                verified_at_ms,
                anchor.height,
                anchor_context
            )
            .is_err()
    );
    let mut tip_context = offer.clone();
    tip_context.lineage.evaluated_context_id = three.lineage.finality_chain[2]
        .finality_artifact
        .context_id();
    assert!(
        tip_context
            .lineage
            .verify_against(
                &tip_context.request,
                verified_at_ms,
                anchor.height,
                anchor_context
            )
            .is_err()
    );

    let mut witness_value = offer.clone();
    witness_value.lineage.active_receiver_witness.value[0] ^= 1;
    assert!(
        witness_value
            .lineage
            .verify_against(
                &witness_value.request,
                verified_at_ms,
                anchor.height,
                anchor_context
            )
            .is_err()
    );
    let mut witness_sibling = offer.clone();
    witness_sibling.lineage.active_receiver_witness.siblings[0] = Hash::new(b"tampered");
    assert!(
        witness_sibling
            .lineage
            .verify_against(
                &witness_sibling.request,
                verified_at_ms,
                anchor.height,
                anchor_context
            )
            .is_err()
    );
    let mut membership = offer.clone();
    membership.lineage.active_receiver_membership.leaf_index = 1;
    assert!(
        membership
            .lineage
            .verify_against(
                &membership.request,
                verified_at_ms,
                anchor.height,
                anchor_context
            )
            .is_err()
    );
    let mut ambiguous = offer.clone();
    let key = ambiguous.lineage.active_receiver_entry.key().clone();
    ambiguous.lineage.active_receiver_entry =
        KagemushaActiveReceiverEntryV1::Ambiguous(KagemushaActiveReceiverAmbiguousEntryV1 {
            key,
            candidate_count: 2,
            candidates_digest: Hash::new(b"ambiguous candidates"),
        });
    assert!(ambiguous.validate_structure().is_err());

    for mutate in [
        0_u8, // wrong policy
        1,    // revoked account
        2,    // wrong receiver tuple key
        3,    // registration expires before request
        4,    // wrong admission policy
        5,    // wrong receiver public key
    ] {
        let mut hostile = offer.clone();
        let hostile_request_expiry = hostile.request.expires_at_ms();
        let KagemushaActiveReceiverEntryV1::Active(active) =
            &mut hostile.lineage.active_receiver_entry
        else {
            unreachable!()
        };
        match mutate {
            0 => active.value.current_policy_hash = Hash::new(b"superseded policy"),
            1 => active.value.account_exists = false,
            2 => active.key.device_id.push_str("-wrong"),
            3 => active.value.expires_at_ms = hostile_request_expiry - 1,
            4 => active.value.admission_policy_hash = Hash::new(b"wrong admission policy"),
            5 => {
                let other =
                    SigningKey::from_bytes((&[0x47; 32]).into()).expect("alternate P-256 key");
                active.value.public_key =
                    iroha_data_model::offline::KagemushaDevicePublicKeyV2::from_sec1_bytes(
                        other.verifying_key().to_encoded_point(false).as_bytes(),
                    )
                    .expect("alternate receiver public key");
            }
            _ => unreachable!(),
        }
        assert!(
            hostile
                .lineage
                .verify_against(
                    &hostile.request,
                    verified_at_ms,
                    anchor.height,
                    anchor_context
                )
                .is_err()
        );
    }

    let mut shared_ptr = std::ptr::NonNull::<c_uchar>::dangling().as_ptr();
    let mut shared_len: c_ulong = 9;
    let mut envelope_ptr = std::ptr::NonNull::<c_uchar>::dangling().as_ptr();
    let mut envelope_len: c_ulong = 9;
    let mut checkpoint_ptr = std::ptr::NonNull::<c_uchar>::dangling().as_ptr();
    let mut checkpoint_len: c_ulong = 9;
    let shared_ptr_out = &mut shared_ptr as *mut *mut c_uchar;
    let shared_len_out = &mut shared_len as *mut c_ulong;
    let status = unsafe {
        connect_norito_kagemusha_recipient_receive_offer_verify_v2(
            offer_bytes.as_ptr(),
            offer_bytes.len() as c_ulong,
            verified_at_ms,
            anchor.height,
            anchor_context.as_ptr(),
            anchor_context.len() as c_ulong,
            shared_ptr_out,
            shared_len_out,
            shared_ptr_out,
            shared_len_out,
            &mut envelope_ptr,
            &mut envelope_len,
            &mut checkpoint_ptr,
            &mut checkpoint_len,
        )
    };
    assert_eq!(status, ERR_KAGEMUSHA_PROVE);
    assert!(shared_ptr.is_null());
    assert_eq!(shared_len, 0);
    assert!(envelope_ptr.is_null());
    assert_eq!(envelope_len, 0);
    assert!(checkpoint_ptr.is_null());
    assert_eq!(checkpoint_len, 0);

    let invalid_offer = [0_u8];
    let mut invalid_request_ptr = std::ptr::NonNull::<c_uchar>::dangling().as_ptr();
    let mut invalid_request_len: c_ulong = 9;
    let mut invalid_lineage_ptr = std::ptr::NonNull::<c_uchar>::dangling().as_ptr();
    let mut invalid_lineage_len: c_ulong = 9;
    let mut invalid_envelope_ptr = std::ptr::NonNull::<c_uchar>::dangling().as_ptr();
    let mut invalid_envelope_len: c_ulong = 9;
    let status = unsafe {
        connect_norito_kagemusha_recipient_receive_offer_project_v2(
            invalid_offer.as_ptr(),
            invalid_offer.len() as c_ulong,
            &mut invalid_request_ptr,
            &mut invalid_request_len,
            &mut invalid_lineage_ptr,
            &mut invalid_lineage_len,
            &mut invalid_envelope_ptr,
            &mut invalid_envelope_len,
        )
    };
    assert_eq!(status, ERR_KAGEMUSHA_PROVE);
    assert!(invalid_request_ptr.is_null());
    assert_eq!(invalid_request_len, 0);
    assert!(invalid_lineage_ptr.is_null());
    assert_eq!(invalid_lineage_len, 0);
    assert!(invalid_envelope_ptr.is_null());
    assert_eq!(invalid_envelope_len, 0);
}

fn push_test_cbor_head(encoded: &mut Vec<u8>, major: u8, value: usize) {
    match value {
        0..=23 => encoded.push((major << 5) | value as u8),
        24..=255 => encoded.extend_from_slice(&[(major << 5) | 24, value as u8]),
        256..=65_535 => {
            encoded.push((major << 5) | 25);
            encoded.extend_from_slice(&(value as u16).to_be_bytes());
        }
        _ => panic!("test CBOR value is too large"),
    }
}

fn push_test_cbor_text(encoded: &mut Vec<u8>, value: &str) {
    push_test_cbor_head(encoded, 3, value.len());
    encoded.extend_from_slice(value.as_bytes());
}

fn push_test_cbor_bytes(encoded: &mut Vec<u8>, value: &[u8]) {
    push_test_cbor_head(encoded, 2, value.len());
    encoded.extend_from_slice(value);
}

fn ios_app_attest_assertion_object(
    authenticator_data: &[u8],
    signature_der: &[u8],
    signature_first: bool,
) -> Vec<u8> {
    let mut encoded = vec![0xA2];
    let push_authenticator_data = |encoded: &mut Vec<u8>| {
        push_test_cbor_text(encoded, "authenticatorData");
        push_test_cbor_bytes(encoded, authenticator_data);
    };
    let push_signature = |encoded: &mut Vec<u8>| {
        push_test_cbor_text(encoded, "signature");
        push_test_cbor_bytes(encoded, signature_der);
    };
    if signature_first {
        push_signature(&mut encoded);
        push_authenticator_data(&mut encoded);
    } else {
        push_authenticator_data(&mut encoded);
        push_signature(&mut encoded);
    }
    encoded
}

#[test]
fn ios_app_attest_assertion_object_is_exact_bounded_and_directly_finalizable() {
    let preparation =
        request_authorization_preparation(KagemushaRequestAuthorizationPlatformV2::IosAppAttest);
    let preparation_archive = norito::to_bytes(&preparation).expect("encode preparation");
    let client_data_hash = preparation.signing_bytes().expect("clientDataHash");
    let mut authenticator_data = vec![0x47; 32];
    authenticator_data.push(0);
    authenticator_data.extend_from_slice(&1_u32.to_be_bytes());
    let mut signed = authenticator_data.clone();
    signed.extend_from_slice(&client_data_hash);
    let signature: p256::ecdsa::Signature = p256_signing_key().sign(&signed);
    let signature_der = signature.to_der();

    for signature_first in [false, true] {
        let assertion_object = ios_app_attest_assertion_object(
            &authenticator_data,
            signature_der.as_bytes(),
            signature_first,
        );
        let (decoded_authenticator_data, decoded_signature) =
            kagemusha_parse_ios_app_attest_assertion_object_v1(&assertion_object)
                .expect("exact App Attest assertion object");
        assert_eq!(decoded_authenticator_data, authenticator_data);
        assert_eq!(decoded_signature, signature_der.as_bytes());
        let (authorization, raw_signature, extracted_authenticator_data) =
            kagemusha_finalize_ios_app_attest_authorization_archive_v2(
                &preparation_archive,
                &assertion_object,
            )
            .expect("direct App Attest finalization");
        assert_eq!(raw_signature.len(), 64);
        assert_eq!(extracted_authenticator_data, authenticator_data);
        decode_canonical_kagemusha_archive::<
            iroha_data_model::offline::KagemushaRequestAuthorizationV2,
        >(&authorization)
        .expect("canonical on-wire authorization");
    }

    let valid =
        ios_app_attest_assertion_object(&authenticator_data, signature_der.as_bytes(), false);
    let mut trailing = valid.clone();
    trailing.push(0);
    assert!(kagemusha_parse_ios_app_attest_assertion_object_v1(&trailing).is_err());

    let mut duplicate = vec![0xA2];
    for _ in 0..2 {
        push_test_cbor_text(&mut duplicate, "authenticatorData");
        push_test_cbor_bytes(&mut duplicate, &authenticator_data);
    }
    assert!(kagemusha_parse_ios_app_attest_assertion_object_v1(&duplicate).is_err());

    let mut unknown = valid.clone();
    let key_offset = 1 + 1;
    unknown[key_offset..key_offset + "authenticatorData".len()]
        .copy_from_slice(b"unknownFieldName!");
    assert!(kagemusha_parse_ios_app_attest_assertion_object_v1(&unknown).is_err());

    let mut indefinite = valid.clone();
    indefinite[0] = 0xBF;
    indefinite.push(0xFF);
    assert!(kagemusha_parse_ios_app_attest_assertion_object_v1(&indefinite).is_err());
    assert!(
        kagemusha_parse_ios_app_attest_assertion_object_v1(&vec![
            0;
            KAGEMUSHA_IOS_APP_ATTEST_ASSERTION_OBJECT_MAX_BYTES_V1
                + 1
        ])
        .is_err()
    );

    let android =
        request_authorization_preparation(KagemushaRequestAuthorizationPlatformV2::AndroidKeyMint);
    assert!(
        kagemusha_finalize_ios_app_attest_authorization_archive_v2(
            &norito::to_bytes(&android).expect("encode Android preparation"),
            &valid,
        )
        .is_err(),
        "an App Attest result must not finalize an Android preparation",
    );
}

#[test]
fn authorization_finalizer_abi_exposes_only_platform_exact_paths() {
    let _hardware_c: unsafe extern "C" fn(
        *const c_uchar,
        c_ulong,
        *const c_uchar,
        c_ulong,
        *const c_uchar,
        c_ulong,
        *mut *mut c_uchar,
        *mut c_ulong,
        *mut *mut c_uchar,
        *mut c_ulong,
    ) -> c_int = connect_norito_kagemusha_request_authorization_finalize_hardware_v2;
    let _ios_app_attest_c: unsafe extern "C" fn(
        *const c_uchar,
        c_ulong,
        *const c_uchar,
        c_ulong,
        *mut *mut c_uchar,
        *mut c_ulong,
        *mut *mut c_uchar,
        *mut c_ulong,
        *mut *mut c_uchar,
        *mut c_ulong,
    ) -> c_int = connect_norito_kagemusha_request_authorization_finalize_ios_app_attest_v2;

    let header = BRIDGE_HEADER_FOR_TESTS;
    let hardware_start = header
        .find("int32_t connect_norito_kagemusha_request_authorization_finalize_hardware_v2(")
        .expect("hardware authorization finalizer declaration");
    let hardware_end = hardware_start
        + header[hardware_start..]
            .find(");")
            .expect("hardware declaration terminator")
        + 2;
    let hardware = &header[hardware_start..hardware_end];
    assert_eq!(hardware.matches("const uint8_t*").count(), 3);
    assert_eq!(hardware.matches("uint8_t**").count(), 2);

    let ios_start = header
        .find("int32_t connect_norito_kagemusha_request_authorization_finalize_ios_app_attest_v2(")
        .expect("App Attest authorization finalizer declaration");
    let ios_end = ios_start
        + header[ios_start..]
            .find(");")
            .expect("App Attest declaration terminator")
        + 2;
    let ios = &header[ios_start..ios_end];
    assert_eq!(ios.matches("const uint8_t*").count(), 2);
    assert_eq!(ios.matches("uint8_t**").count(), 3);

    let source = BRIDGE_SOURCE_FOR_TESTS;
    let retired_c_symbol = [
        "connect_norito_kagemusha_request_",
        "authorization_create_v2",
    ]
    .concat();
    for (label, contents) in [("Rust source", source), ("C header", header)] {
        assert!(
            !contents.contains(&retired_c_symbol),
            "{label} must not expose the retired authorization-template finalizer",
        );
    }
    for namespace in ["sdk", "android"] {
        let package = if namespace == "sdk" {
            "org_hyperledger_iroha_sdk_offline"
        } else {
            "org_hyperledger_iroha_android_offline"
        };
        let retired_jni_symbol = [
            "fn Java_",
            package,
            "_KagemushaRecursiveSpendProver_native",
            "CreateAuthorizationV2(",
        ]
        .concat();
        assert!(
            !source.contains(&retired_jni_symbol),
            "{namespace} must not expose the retired JNI authorization finalizer",
        );

        let hardware_symbol = format!(
            "fn Java_{package}_KagemushaRecursiveSpendProver_nativeFinalizeHardwareAuthorizationV2("
        );
        let hardware_start = source
            .find(&hardware_symbol)
            .unwrap_or_else(|| panic!("missing {namespace} hardware JNI finalizer"));
        let hardware_end = hardware_start
            + source[hardware_start..]
                .find(" {\n")
                .expect("hardware JNI signature terminator");
        let hardware_signature = &source[hardware_start..hardware_end];
        assert_eq!(hardware_signature.matches("JByteArray<'_>").count(), 3);
        assert!(hardware_signature.contains("-> jni::sys::jobjectArray"));

        let ios_symbol = format!(
            "fn Java_{package}_KagemushaRecursiveSpendProver_nativeFinalizeIosAppAttestAuthorizationV2("
        );
        let ios_start = source
            .find(&ios_symbol)
            .unwrap_or_else(|| panic!("missing {namespace} App Attest JNI finalizer"));
        let ios_end = ios_start
            + source[ios_start..]
                .find(" {\n")
                .expect("App Attest JNI signature terminator");
        let ios_signature = &source[ios_start..ios_end];
        assert_eq!(ios_signature.matches("JByteArray<'_>").count(), 2);
        assert!(ios_signature.contains("-> jni::sys::jobjectArray"));
    }

    let mut authorization_ptr = ptr::dangling_mut::<c_uchar>();
    let mut authorization_len = 99;
    let mut signature_ptr = ptr::dangling_mut::<c_uchar>();
    let mut signature_len = 99;
    let mut authenticator_data_ptr = ptr::dangling_mut::<c_uchar>();
    let mut authenticator_data_len = 99;
    let status = unsafe {
        connect_norito_kagemusha_request_authorization_finalize_ios_app_attest_v2(
            ptr::dangling(),
            c_ulong::MAX,
            ptr::dangling(),
            c_ulong::MAX,
            &mut authorization_ptr,
            &mut authorization_len,
            &mut signature_ptr,
            &mut signature_len,
            &mut authenticator_data_ptr,
            &mut authenticator_data_len,
        )
    };
    assert_ne!(status, 0);
    assert!(authorization_ptr.is_null());
    assert_eq!(authorization_len, 0);
    assert!(signature_ptr.is_null());
    assert_eq!(signature_len, 0);
    assert!(authenticator_data_ptr.is_null());
    assert_eq!(authenticator_data_len, 0);

    authorization_len = 99;
    signature_ptr = ptr::dangling_mut();
    signature_len = 99;
    authenticator_data_ptr = ptr::dangling_mut();
    authenticator_data_len = 99;
    let status = unsafe {
        connect_norito_kagemusha_request_authorization_finalize_ios_app_attest_v2(
            ptr::dangling(),
            1,
            ptr::dangling(),
            1,
            ptr::null_mut(),
            &mut authorization_len,
            &mut signature_ptr,
            &mut signature_len,
            &mut authenticator_data_ptr,
            &mut authenticator_data_len,
        )
    };
    assert_ne!(status, 0);
    assert_eq!(authorization_len, 0);
    assert!(signature_ptr.is_null());
    assert_eq!(signature_len, 0);
    assert!(authenticator_data_ptr.is_null());
    assert_eq!(authenticator_data_len, 0);
}

#[test]
fn authorization_preparation_is_unsigned_and_platform_finalization_is_exact() {
    let android =
        request_authorization_preparation(KagemushaRequestAuthorizationPlatformV2::AndroidKeyMint);
    android.validate().expect("valid unsigned preparation");
    let android_archive = norito::to_bytes(&android).expect("encode preparation");
    assert!(
        decode_canonical_kagemusha_archive::<
            iroha_data_model::offline::KagemushaRequestAuthorizationV2,
        >(&android_archive)
        .is_err(),
        "an unsigned preparation must never decode as an on-wire authorization",
    );
    let android_signing_bytes = android.signing_bytes().expect("Android signing bytes");
    assert!(android_signing_bytes.len() > 32);
    let android_signature: p256::ecdsa::Signature = p256_signing_key().sign(&android_signing_bytes);
    let android_der = android_signature.to_der();
    let android_signature = kagemusha_device_signature_from_strict_der_v2(android_der.as_bytes())
        .expect("strict Android DER");
    let android_authorization = android
        .finalize(Vec::new(), android_signature)
        .expect("finalize Android authorization");
    assert_eq!(
        android_authorization
            .signing_bytes()
            .expect("final signing bytes"),
        android_signing_bytes,
    );
    assert!(matches!(
        android_authorization.hardware_assertion,
        iroha_data_model::offline::KagemushaOnlineHardwareAssertionV1::AndroidKeyMint(_)
    ));

    let ios =
        request_authorization_preparation(KagemushaRequestAuthorizationPlatformV2::IosAppAttest);
    let ios_client_data_hash = ios.signing_bytes().expect("iOS clientDataHash");
    assert_eq!(ios_client_data_hash.len(), 32);
    let mut authenticator_data = vec![0x47; 32];
    authenticator_data.push(0);
    authenticator_data.extend_from_slice(&1_u32.to_be_bytes());
    let mut signed = authenticator_data.clone();
    signed.extend_from_slice(&ios_client_data_hash);
    let ios_signature: p256::ecdsa::Signature = p256_signing_key().sign(&signed);
    let ios_signature =
        kagemusha_device_signature_from_strict_der_v2(ios_signature.to_der().as_bytes())
            .expect("strict App Attest DER");
    let ios_authorization = ios
        .finalize(authenticator_data.clone(), ios_signature)
        .expect("finalize iOS authorization");
    match ios_authorization.hardware_assertion {
        iroha_data_model::offline::KagemushaOnlineHardwareAssertionV1::IosAppAttest(assertion) => {
            assert_eq!(assertion.authenticator_data, authenticator_data)
        }
        _ => panic!("iOS preparation finalized as the wrong platform"),
    }
}

#[test]
fn authorization_finalization_rejects_non_strict_der_and_platform_data_mismatch() {
    let signing_key = p256_signing_key();
    let android =
        request_authorization_preparation(KagemushaRequestAuthorizationPlatformV2::AndroidKeyMint);
    let signature: p256::ecdsa::Signature =
        signing_key.sign(&android.signing_bytes().expect("signing bytes"));
    let mut trailing_der = signature.to_der().as_bytes().to_vec();
    trailing_der.push(0);
    assert!(kagemusha_device_signature_from_strict_der_v2(&trailing_der).is_err());
    assert!(
        kagemusha_device_signature_from_strict_der_v2(signature.to_bytes().as_slice()).is_err(),
        "raw r||s must not be accepted at the platform DER boundary",
    );
    let canonical = kagemusha_device_signature_from_strict_der_v2(signature.to_der().as_bytes())
        .expect("strict DER");
    assert!(android.finalize(vec![0; 37], canonical).is_err());

    let ios =
        request_authorization_preparation(KagemushaRequestAuthorizationPlatformV2::IosAppAttest);
    assert!(ios.finalize(Vec::new(), canonical).is_err());
}

#[test]
fn fixture_key_pair_uses_checked_seed_derivation() {
    assert_eq!(fixture_key_pair(1).algorithm(), Algorithm::Ed25519);
    assert!(
        KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err(),
        "checked Ed25519 seed derivation must reject weak all-zero fixture seeds"
    );
}

#[test]
fn bounded_archive_reader_rejects_invalid_lengths_before_copying() {
    let bytes = [1_u8, 2, 3, 4];
    let exact =
        unsafe { read_kagemusha_archive_bytes_bounded(bytes.as_ptr(), bytes.len() as c_ulong, 4) }
            .expect("the exact per-field limit is accepted");
    assert_eq!(exact, bytes);

    assert!(matches!(
        unsafe { read_kagemusha_archive_bytes_bounded(bytes.as_ptr(), 0, 4) },
        Err(BridgeError::KagemushaProve)
    ));
    assert!(matches!(
        unsafe { read_kagemusha_archive_bytes_bounded(bytes.as_ptr(), 5, 4) },
        Err(BridgeError::KagemushaProve)
    ));
    assert!(matches!(
        unsafe { read_kagemusha_archive_bytes_bounded(std::ptr::null(), 1, 4) },
        Err(BridgeError::NullPtr)
    ));
}

#[test]
fn recursive_spend_v4_inventory_uses_the_dedicated_abi21_handle_namespace() {
    assert_eq!(
        KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4,
        iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_ROLES_V4.len()
    );
    assert_eq!(KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4, 8);
    assert!(KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_HANDLE_NAMESPACE_V4 <= i64::MAX as u64);
    assert!(!is_kagemusha_recursive_spend_artifact_handle_v4(1));
    assert!(is_kagemusha_recursive_spend_artifact_handle_v4(
        KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_HANDLE_NAMESPACE_V4 | 1
    ));
}

#[test]
fn recursive_spend_v4_uses_the_release_qualified_step_eq_verifier_id() {
    use iroha_data_model::offline::{
        KagemushaPastaCycleParityV1, kagemusha_recursive_spend_verifier_key_id_v4,
    };

    let manifest_sha256 = [0x42; 32];
    assert_eq!(
        kagemusha_recursive_spend_step_eq_verifier_id_v4(manifest_sha256),
        kagemusha_recursive_spend_verifier_key_id_v4(
            KagemushaPastaCycleParityV1::StepEq,
            manifest_sha256,
        )
    );
    assert_ne!(
        kagemusha_recursive_spend_step_eq_verifier_id_v4(manifest_sha256),
        kagemusha_recursive_spend_step_eq_verifier_id_v4([0x43; 32]),
        "a different authenticated manifest must select a different verifier record"
    );
}

#[test]
fn recursive_spend_first_release_has_no_legacy_lifecycle_entrypoints() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    let header = BRIDGE_HEADER_FOR_TESTS;
    for version in [1, 2, 3] {
        for operation in ["init", "append", "verify", "redeem"] {
            let symbol = format!("connect_norito_kagemusha_recursive_spend_{operation}_v{version}");
            assert!(!source.contains(&symbol), "retired source symbol: {symbol}");
            assert!(!header.contains(&symbol), "retired header symbol: {symbol}");
        }
    }
    for retired_prefix in [
        ["retired_", "sdk_native_"].concat(),
        ["retired_", "android_native_"].concat(),
    ] {
        assert!(!source.contains(&retired_prefix));
    }
    assert!(!source.contains(&["#[cfg(any", "())]"].concat()));
}

#[test]
fn recursive_spend_v4_acceptance_uses_only_complete_bundle_verification() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    let raw_statement = [".verify_", "statement_v4("].concat();
    let raw_operation = [".verify_", "operation_v4("].concat();
    let bundle_statement = [".verify_", "bundle_v4("].concat();
    let bundle_operation = [".verify_", "bundle_operation_v4("].concat();

    assert!(!source.contains(&raw_statement));
    assert!(!source.contains(&raw_operation));
    assert!(source.contains(&bundle_statement));
    assert!(source.contains(&bundle_operation));
}

#[test]
fn recursive_spend_v4_branch_restore_verifies_proof_before_returning_frontier() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    let validator = source
        .split_once("fn validate_kagemusha_recursive_spend_branch_against_installed_v4(")
        .expect("V4 branch validator")
        .1
        .split_once("/// Validate one persisted spendable branch")
        .expect("end of V4 branch validator")
        .0;
    let restore = source
            .split_once(
                "pub unsafe extern \"C\" fn connect_norito_kagemusha_recursive_spend_branch_validate_v4",
            )
            .expect("V4 branch-restore entrypoint")
            .1
            .split_once(
                "pub unsafe extern \"C\" fn connect_norito_kagemusha_recursive_spend_topup_provenance_build_v4",
            )
            .expect("end of V4 branch-restore entrypoint")
            .0;
    let authenticate_release = restore
        .find("require_kagemusha_recursive_spend_artifact_binding_v4(")
        .expect("branch restore authenticates the selected release");
    let complete_proof_verification = restore
        .find("validate_kagemusha_recursive_spend_branch_against_installed_v4(")
        .expect("branch restore invokes the complete proof validator");
    assert!(authenticate_release < complete_proof_verification);

    let cached_verifier = validator
        .find("installed.runtime_verifier()?")
        .expect("branch validator loads the authenticated cached verifier");
    let derive_frontier = validator
        .find("kagemusha_output_membership_frontier_from_witness_v4(bundle, witness)")
        .expect("branch restore derives the proof-bound frontier");
    assert!(cached_verifier < derive_frontier);
}

#[test]
fn recursive_spend_v4_availability_uses_the_qualified_installed_source() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    let capabilities = source
            .split_once(
                "#[unsafe(no_mangle)]\npub unsafe extern \"C\" fn connect_norito_kagemusha_recursive_spend_capabilities_v4",
            )
            .expect("V4 capability entrypoint")
            .1
            .split_once("fn verify_kagemusha_topup_roster_binding_v4")
            .expect("end of V4 capability entrypoint")
            .0;
    let java_availability = source
        .rsplit_once("fn java_native_kagemusha_pasta_cycle_v4_backend_available")
        .expect("V4 JNI availability helper")
        .1
        .split_once("fn java_native_kagemusha_artifact_begin_v4")
        .expect("end of V4 JNI availability helper")
        .0;

    for implementation in [capabilities, java_availability] {
        assert!(implementation.contains("KAGEMUSHA_RECURSIVE_SPEND_PROOF_BACKEND_AVAILABLE"));
        assert!(implementation.contains("validate_live_inventory"));
        assert!(!implementation.contains("authenticated_verifier_artifacts"));
        assert!(!implementation.contains("authenticated_prover_artifacts"));
        assert!(!implementation.contains("runtime_verifier"));
        assert!(!implementation.contains("cached_verifier"));
    }
    assert!(!capabilities.contains("production-release-not-promoted"));
    assert!(capabilities.contains("authenticated-v4-artifact-installation"));
}

#[test]
fn kagemusha_heavy_proof_permit_is_nonblocking_and_released_on_drop() {
    let permit = Mutex::new(());
    let first = try_acquire_kagemusha_heavy_proof_permit_from_v4(&permit)
        .expect("first proof operation acquires the permit");
    let busy_code = match try_acquire_kagemusha_heavy_proof_permit_from_v4(&permit) {
        Ok(_) => panic!("a concurrent proof operation must not acquire the permit"),
        Err(error) => error.code(),
    };
    assert_eq!(busy_code, ERR_KAGEMUSHA_BUSY);

    drop(first);
    let second = try_acquire_kagemusha_heavy_proof_permit_from_v4(&permit)
        .expect("dropping the first guard releases the permit");
    drop(second);
}

#[test]
fn kagemusha_jni_preacquisition_is_thread_scoped_and_borrowed_by_nested_c_boundary() {
    let permit = Arc::new(Mutex::new(()));
    let outer = try_preacquire_kagemusha_heavy_proof_permit_from_v4(&permit)
        .expect("JNI boundary acquires the process permit");
    let nested_jni = try_preacquire_kagemusha_heavy_proof_permit_from_v4(&permit)
        .expect("nested JNI helper borrows the outer JNI scope");
    assert!(matches!(
        nested_jni,
        KagemushaHeavyProofPreacquiredScopeV4::Borrowed
    ));
    let nested = try_acquire_or_borrow_kagemusha_heavy_proof_permit_from_v4(&permit)
        .expect("nested C boundary borrows the JNI-owned permit");
    assert!(matches!(
        nested,
        KagemushaHeavyProofPermitV4::BorrowedFromJni
    ));

    let concurrent_permit = Arc::clone(&permit);
    let concurrent_code = std::thread::spawn(move || {
        match try_preacquire_kagemusha_heavy_proof_permit_from_v4(&concurrent_permit) {
            Ok(_) => panic!("another thread must not borrow the JNI-owned permit"),
            Err(error) => error.code(),
        }
    })
    .join()
    .expect("concurrent permit probe");
    assert_eq!(concurrent_code, ERR_KAGEMUSHA_BUSY);

    drop(outer);
    let reacquired = try_acquire_or_borrow_kagemusha_heavy_proof_permit_from_v4(&permit)
        .expect("JNI scope drop releases both the marker and process permit");
    assert!(matches!(
        &reacquired,
        KagemushaHeavyProofPermitV4::Acquired { .. }
    ));
    drop(reacquired);
}

#[test]
fn kagemusha_heavy_proof_boundaries_take_permit_before_input_copy() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    for symbol in [
        "connect_norito_kagemusha_topup_shield_build_unsigned_v4",
        "connect_norito_kagemusha_recursive_spend_branch_validate_v4",
        "connect_norito_kagemusha_recursive_spend_init_v4",
        "connect_norito_kagemusha_recursive_spend_append_v4",
        "connect_norito_kagemusha_recursive_spend_verify_v4",
        "connect_norito_kagemusha_recursive_spend_redeem_v4",
        "connect_norito_kagemusha_recursive_spend_candidate_lab_init_v4",
        "connect_norito_kagemusha_recursive_spend_candidate_lab_append_v4",
        "connect_norito_kagemusha_recursive_spend_candidate_lab_verify_v4",
        "connect_norito_kagemusha_recursive_spend_candidate_lab_redeem_v4",
    ] {
        let implementation = source
            .split_once(&format!("fn {symbol}("))
            .unwrap_or_else(|| panic!("missing Kagemusha proof boundary {symbol}"))
            .1
            .split_once("#[unsafe(no_mangle)]")
            .map_or_else(
                || panic!("missing end of Kagemusha proof boundary {symbol}"),
                |(implementation, _)| implementation,
            );
        let permit = implementation
            .find("try_acquire_kagemusha_heavy_proof_permit_v4()")
            .unwrap_or_else(|| panic!("{symbol} must acquire the proof permit"));
        let input_copy = implementation
            .find("read_kagemusha_archive_bytes_bounded(")
            .unwrap_or_else(|| panic!("{symbol} must bound its input copy"));
        assert!(
            permit < input_copy,
            "{symbol} must reject busy work before copying caller input"
        );
    }
}

#[test]
fn kagemusha_jni_boundaries_preacquire_before_copying_java_arrays() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    for (symbol, input_copy) in [
        (
            "java_native_kagemusha_prepare_top_up_v4",
            "java_kagemusha_text(",
        ),
        (
            "java_native_kagemusha_artifact_set_install_v4",
            "read_java_byte_array_bounded(",
        ),
        (
            "java_native_kagemusha_candidate_lab_artifact_set_install_v4",
            "read_java_byte_array_bounded(",
        ),
        (
            "java_native_kagemusha_lifecycle_archive_bounded",
            "read_java_byte_array_bounded(",
        ),
        (
            "java_native_kagemusha_append_spend_v4",
            "read_java_byte_array_bounded(",
        ),
        (
            "java_native_kagemusha_candidate_lab_append_v4",
            "read_java_byte_array_bounded(",
        ),
        (
            "java_native_kagemusha_validate_spendable_branch_v4",
            "read_java_byte_array_bounded(",
        ),
        (
            "java_native_kagemusha_candidate_lab_validate_branch_v4",
            "java_kagemusha_decode_archive_bounded::<",
        ),
    ] {
        let signature = if symbol == "java_native_kagemusha_lifecycle_archive_bounded" {
            format!("fn {symbol}<F>(")
        } else {
            format!("fn {symbol}(")
        };
        let implementation = source
            .rsplit_once(&signature)
            .unwrap_or_else(|| panic!("missing Kagemusha JNI boundary {symbol}"))
            .1
            .split_once("\n}\n")
            .unwrap_or_else(|| panic!("missing end of Kagemusha JNI boundary {symbol}"))
            .0;
        let permit = implementation
            .find("try_preacquire_kagemusha_heavy_proof_permit_v4()")
            .unwrap_or_else(|| panic!("{symbol} must preacquire the proof permit"));
        let input_copy = implementation
            .find(input_copy)
            .unwrap_or_else(|| panic!("{symbol} must retain its bounded Java input copy"));
        assert!(
            permit < input_copy,
            "{symbol} must reject busy work before copying Java arrays"
        );
    }

    let nested_c_acquisition = source
        .split_once("fn try_acquire_or_borrow_kagemusha_heavy_proof_permit_from_v4(")
        .expect("nested C permit helper")
        .1
        .split_once("fn try_acquire_kagemusha_heavy_proof_permit_v4()")
        .expect("end of nested C permit helper")
        .0;
    assert!(nested_c_acquisition.contains("KAGEMUSHA_HEAVY_PROOF_PREACQUIRED_V4"));
    assert!(nested_c_acquisition.contains("BorrowedFromJni"));

    let assert_jni_route = |symbol: &str, helper: &str| {
        let implementation = source
            .rsplit_once(&format!("fn {symbol}("))
            .unwrap_or_else(|| panic!("missing exported Kagemusha JNI boundary {symbol}"))
            .1
            .split_once("\n}\n")
            .unwrap_or_else(|| panic!("missing end of exported JNI boundary {symbol}"))
            .0;
        assert!(
            implementation.contains(helper),
            "{symbol} must route through guarded helper {helper}"
        );
    };
    for prefix in [
        "Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_",
        "Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_",
    ] {
        for (suffix, helper) in [
            (
                "nativeInitSpendV4",
                "java_native_kagemusha_lifecycle_archive_v4(",
            ),
            (
                "nativeAppendSpendV4",
                "java_native_kagemusha_append_spend_v4(",
            ),
            (
                "nativeVerifySpendV4",
                "java_native_kagemusha_lifecycle_archive_v4(",
            ),
            (
                "nativeBuildRedeemV4",
                "java_native_kagemusha_lifecycle_archive_v4(",
            ),
            (
                "nativeValidateSpendableBranchV4",
                "java_native_kagemusha_validate_spendable_branch_v4(",
            ),
        ] {
            assert_jni_route(&format!("{prefix}{suffix}"), helper);
        }
    }
    let candidate_prefix =
        "Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_";
    for (suffix, helper) in [
        (
            "nativeInitV4",
            "java_native_kagemusha_lifecycle_archive_v4(",
        ),
        (
            "nativeAppendV4",
            "java_native_kagemusha_candidate_lab_append_v4(",
        ),
        (
            "nativeVerifyV4",
            "java_native_kagemusha_lifecycle_archive_v4(",
        ),
        (
            "nativeRedeemV4",
            "java_native_kagemusha_lifecycle_archive_v4(",
        ),
        (
            "nativeValidateBranchV4",
            "java_native_kagemusha_candidate_lab_validate_branch_v4(",
        ),
    ] {
        assert_jni_route(&format!("{candidate_prefix}{suffix}"), helper);
    }

    let java_byte_readers = source
        .rsplit_once("fn read_java_byte_array(")
        .expect("Java byte-array reader")
        .1
        .split_once("fn java_sorafs_reference_generated_at(")
        .expect("end of Java byte-array readers")
        .0;
    assert!(java_byte_readers.contains("env.convert_byte_array(array)"));
    assert!(!java_byte_readers.contains("vec![0i8; len]"));
    assert!(!java_byte_readers.contains("buf.into_iter().map"));
}

#[test]
fn kagemusha_artifact_parsers_take_permit_before_heavy_work() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    for (symbol, heavy_work) in [
        (
            "connect_norito_kagemusha_recursive_spend_artifact_finalize_v4",
            "validate_kagemusha_recursive_spend_artifact_spool_v4(",
        ),
        (
            "connect_norito_kagemusha_recursive_spend_artifact_set_install_v4",
            "decode_kagemusha_recursive_spend_manifest_v4(",
        ),
        (
            "connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_finalize_v4",
            "validate_kagemusha_candidate_evidence_lab_artifact_spool_v4(",
        ),
        (
            "connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_set_install_v4",
            "decode_kagemusha_candidate_evidence_lab_candidate_v4(",
        ),
    ] {
        let implementation = source
            .split_once(&format!("fn {symbol}("))
            .unwrap_or_else(|| panic!("missing Kagemusha artifact boundary {symbol}"))
            .1
            .split_once("#[unsafe(no_mangle)]")
            .map_or_else(
                || panic!("missing end of Kagemusha artifact boundary {symbol}"),
                |(implementation, _)| implementation,
            );
        let permit = implementation
            .find("try_acquire_kagemusha_heavy_proof_permit_v4()")
            .unwrap_or_else(|| panic!("{symbol} must acquire the proof permit"));
        let heavy_work = implementation
            .find(heavy_work)
            .unwrap_or_else(|| panic!("{symbol} must retain its authenticated parser"));
        assert!(
            permit < heavy_work,
            "{symbol} must reject busy work before parsing artifacts"
        );
    }
}

#[test]
fn candidate_lab_runtime_uses_the_bounded_candidate_parsers() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    let installed_view = source
            .split_once(
                "impl KagemushaRecursiveSpendArtifactSetViewV4\n    for KagemushaCandidateEvidenceLabInstalledArtifactSetV4",
            )
            .expect("candidate-lab installed artifact view")
            .1
            .split_once(
                "static KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_INSTALLED_ARTIFACT_SET_V4",
            )
            .expect("end of candidate-lab installed artifact view")
            .0;
    assert!(installed_view.contains("self.parsed_verifier()"));
    assert!(installed_view.contains("self.parsed_prover()"));
    assert!(!installed_view.contains("candidate_verifier_artifacts"));
    assert!(!installed_view.contains("candidate_prover_artifacts"));

    let install = source
            .split_once(
                "pub unsafe extern \"C\" fn connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_set_install_v4",
            )
            .expect("candidate-lab artifact-set installer")
            .1
            .split_once(
                "pub unsafe extern \"C\" fn connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_set_is_installed_v4",
            )
            .expect("end of candidate-lab artifact-set installer")
            .0;
    assert!(install.contains("drop(installed.parsed_verifier()?)"));
    assert!(install.contains("drop(installed.parsed_prover()?)"));
}
