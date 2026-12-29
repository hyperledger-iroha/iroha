#[test]
fn kagemusha_artifact_jni_management_bounds_every_array_before_copy() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    for (symbol, bounded_copies, limits) in [
        (
            "java_native_kagemusha_artifact_begin_v4",
            3,
            &[
                "KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_MANIFEST_BYTES_V4",
                "KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4",
            ][..],
        ),
        (
            "java_native_kagemusha_artifact_write_v4",
            1,
            &["KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_JNI_MAX_CHUNK_BYTES_V4"][..],
        ),
        (
            "java_native_kagemusha_artifact_set_install_v4",
            7,
            &[
                "KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_MANIFEST_BYTES_V4",
                "KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4",
                "KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_POLICY_BYTES_V1",
                "KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_ATTESTATION_BYTES_V1",
                "KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_EVIDENCE_BYTES_V1",
                "KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_PROMOTION_BYTES_V4",
            ][..],
        ),
        (
            "java_native_kagemusha_artifact_set_is_installed_v4",
            2,
            &[
                "KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_MANIFEST_BYTES_V4",
                "KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4",
            ][..],
        ),
        (
            "java_native_kagemusha_build_artifact_binding_v4",
            2,
            &[
                "KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_MANIFEST_BYTES_V4",
                "KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4",
            ][..],
        ),
        (
            "java_native_kagemusha_artifact_set_uninstall_v4",
            1,
            &["KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4"][..],
        ),
        (
            "java_native_kagemusha_candidate_lab_artifact_begin_v4",
            3,
            &[
                "KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_MAX_CANDIDATE_BYTES_V4",
                "KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4",
            ][..],
        ),
        (
            "java_native_kagemusha_candidate_lab_artifact_write_v4",
            1,
            &["KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_JNI_MAX_CHUNK_BYTES_V4"][..],
        ),
        (
            "java_native_kagemusha_candidate_lab_artifact_set_install_v4",
            2,
            &[
                "KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_MAX_CANDIDATE_BYTES_V4",
                "KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4",
            ][..],
        ),
        (
            "java_native_kagemusha_candidate_lab_artifact_set_is_installed_v4",
            2,
            &[
                "KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_MAX_CANDIDATE_BYTES_V4",
                "KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4",
            ][..],
        ),
        (
            "java_native_kagemusha_candidate_lab_artifact_set_uninstall_v4",
            1,
            &["KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4"][..],
        ),
    ] {
        let implementation = source
            .rsplit_once(&format!("fn {symbol}("))
            .unwrap_or_else(|| panic!("missing Kagemusha JNI ingest boundary {symbol}"))
            .1
            .split_once("\n}\n")
            .unwrap_or_else(|| panic!("missing end of Kagemusha JNI ingest boundary {symbol}"))
            .0;
        assert_eq!(
            implementation
                .matches("read_java_byte_array_bounded(")
                .count(),
            bounded_copies,
            "{symbol} must bound every Java byte-array copy"
        );
        assert!(
            !implementation.contains("read_java_byte_array("),
            "{symbol} must not retain an unbounded Java byte-array copy"
        );
        for limit in limits {
            assert!(
                implementation.contains(limit),
                "{symbol} must enforce {limit} before copying"
            );
        }
    }
}

#[test]
fn kagemusha_busy_error_code_matches_c_and_swift_wrappers() {
    assert_eq!(BridgeError::KagemushaBusy.code(), -318);

    let header = BRIDGE_HEADER_FOR_TESTS;
    assert!(header.contains("#define CONNECT_NORITO_ERR_KAGEMUSHA_BUSY -318"));

    let swift = include_str!("../../../../../IrohaSwift/Sources/IrohaSwift/NativeBridge.swift");
    assert!(swift.contains("case kagemushaBusy"));
    assert!(swift.contains("case -318: return .kagemushaBusy"));

    let swift_lifecycle = include_str!(
        "../../../../../IrohaSwift/Sources/IrohaSwift/KagemushaRecursiveSpendV4.swift"
    );
    assert!(swift_lifecycle.contains("catch NativeBridgeError.kagemushaBusy"));
    assert!(swift_lifecycle.contains("KagemushaRecursiveSpendError.proofWorkerBusy"));

    let top_up = swift_lifecycle
        .split_once("    public func buildUnsigned() throws")
        .expect("Swift top-up proof builder")
        .1
        .split_once("/// Canonical unsigned ABI-21 online-to-offline request fields.")
        .expect("end of Swift top-up proof builder")
        .0;
    assert!(top_up.contains("catch NativeBridgeError.kagemushaBusy"));
    assert!(top_up.contains("KagemushaRecursiveSpendError.proofWorkerBusy"));
}

#[test]
fn swift_kagemusha_artifact_busy_paths_preserve_retryable_state() {
    let source = include_str!(
        "../../../../../IrohaSwift/Sources/IrohaSwift/KagemushaRecursiveSpendV2.swift"
    );
    let finalize = source
        .split_once("    public func finalize() throws {")
        .expect("Swift artifact finalizer")
        .1
        .split_once("    public func cancel() throws {")
        .expect("end of Swift artifact finalizer")
        .0;
    let busy_finalize = finalize
        .split_once("catch NativeBridgeError.kagemushaBusy {")
        .expect("Swift artifact finalizer maps the busy status")
        .1
        .split_once("} catch {")
        .expect("Swift artifact finalizer retains its terminal-error cleanup")
        .0;
    assert!(busy_finalize.contains("KagemushaRecursiveSpendError.proofWorkerBusy"));
    assert!(!busy_finalize.contains("kagemushaRecursiveSpendArtifactCancelV4"));
    assert!(!busy_finalize.contains("self.handle = nil"));
    let terminal_finalize = finalize
        .split_once("} catch {")
        .expect("Swift artifact finalizer terminal-error branch")
        .1;
    assert!(terminal_finalize.contains("kagemushaRecursiveSpendArtifactCancelV4"));
    assert!(terminal_finalize.contains("self.handle = nil"));

    let install = source
        .split_once(
            "    public func install() throws -> KagemushaRecursiveSpendInstalledArtifactSetV4 {",
        )
        .expect("Swift artifact-set installer")
        .1
        .split_once("    public func isInstalled() throws -> Bool {")
        .expect("end of Swift artifact-set installer")
        .0;
    let native_install = install
        .find("kagemushaRecursiveSpendArtifactSetInstallV4(")
        .expect("Swift artifact-set native install call");
    let busy_install = install
        .find("catch NativeBridgeError.kagemushaBusy {")
        .expect("Swift artifact-set installer maps the busy status");
    let relinquish = install
        .find("artifact.relinquishInstalledHandle(handle)")
        .expect("Swift artifact-set installer transfers successful handles");
    let close_session = install
        .find("artifacts.removeAll()")
        .expect("Swift artifact-set installer closes successful sessions");
    assert!(native_install < busy_install);
    assert!(busy_install < relinquish);
    assert!(busy_install < close_session);
    let busy_install_branch = &install[busy_install..relinquish];
    assert!(busy_install_branch.contains("KagemushaRecursiveSpendError.proofWorkerBusy"));
    assert!(!busy_install_branch.contains("artifact.relinquishInstalledHandle(handle)"));
    assert!(!busy_install_branch.contains("artifacts.removeAll()"));
    assert!(!busy_install_branch.contains("installed = true"));

    let coordinator = include_str!(
        "../../../../../IrohaSwift/Sources/IrohaSwift/KagemushaArtifactCoordinator.swift"
    );
    assert!(coordinator.contains("private struct PendingCandidate"));
    let acquire = coordinator
        .split_once("    public func acquire(")
        .expect("Swift artifact coordinator acquire")
        .1
        .split_once("    /// Explicitly removes the coordinator's current native generation.")
        .expect("end of Swift artifact coordinator acquire")
        .0;
    let pending_match = acquire
        .find("if let pending {")
        .expect("Swift coordinator checks a retained candidate");
    let retry_install = acquire
        .find("pending.artifacts == identity")
        .expect("Swift coordinator pins the retained artifact identity");
    let cancel_mismatch = acquire
        .find("try cancelPendingCandidate()")
        .expect("Swift coordinator cancels a different candidate");
    let active_reuse = acquire
        .find("if let active,")
        .expect("Swift coordinator retains active-generation reuse");
    assert!(pending_match < retry_install);
    assert!(retry_install < cancel_mismatch);
    assert!(cancel_mismatch < active_reuse);

    let finalized_install = coordinator
        .split_once("    private func installFinalizedCandidate(")
        .expect("Swift finalized-candidate installer")
        .1
        .split_once("    private func cancelPendingCandidate() throws {")
        .expect("end of Swift finalized-candidate installer")
        .0;
    let retain_busy = finalized_install
        .split_once("catch KagemushaRecursiveSpendError.proofWorkerBusy where !installReturned {")
        .expect("Swift coordinator retains only pre-install busy candidates")
        .1
        .split_once("} catch {")
        .expect("Swift coordinator keeps terminal install cleanup separate")
        .0;
    assert!(retain_busy.contains("pending = PendingCandidate("));
    assert!(retain_busy.contains("throw KagemushaRecursiveSpendError.proofWorkerBusy"));
    assert!(!retain_busy.contains("candidate.cancel()"));
    assert!(!retain_busy.contains("candidate.uninstall()"));

    let uninstall = coordinator
        .split_once("    public func uninstallCurrent() throws {")
        .expect("Swift artifact coordinator uninstall")
        .1
        .split_once("    public func cancelPendingInstallation() throws {")
        .expect("Swift artifact coordinator pending-cancel API")
        .0;
    assert!(uninstall.contains("try cancelPendingCandidate()"));

    let coordinator_tests = include_str!(
        "../../../../../IrohaSwift/Tests/IrohaSwiftTests/KagemushaArtifactCoordinatorTests.swift"
    );
    let busy_retry_test = coordinator_tests
        .split_once(
            "func testBusyInstallRetriesFinalizedSessionWithoutRestreamOrCancellation() throws {",
        )
        .expect("Swift fake-session busy retry test")
        .1
        .split_once("    func testRotationRejectsStaleLease")
        .expect("end of Swift fake-session busy retry test")
        .0;
    assert!(busy_retry_test.contains("world.installAttemptCount, 2"));
    assert!(busy_retry_test.contains("world.sessionCount, 1"));
    assert!(busy_retry_test.contains("world.cancelCount, 0"));
    assert!(
        busy_retry_test.contains(
            "func testDifferentAcquireCancelAndUninstallDiscardBusyPendingSession() throws"
        )
    );
}

#[test]
fn recursive_spend_v4_native_boundary_requires_promotion_and_full_release_record() {
    assert_eq!(
        require_kagemusha_recursive_spend_production_promotion_v4().is_ok(),
        iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_BACKEND_AVAILABLE,
    );

    let source = BRIDGE_SOURCE_FOR_TESTS;
    let require_installed = source
        .split_once("fn require_kagemusha_recursive_spend_installed_artifact_set_v4")
        .expect("V4 installed-release guard")
        .1
        .split_once("fn require_kagemusha_recursive_spend_artifact_binding_v4")
        .expect("end of V4 installed-release guard")
        .0;
    let artifact_begin = source
        .split_once(
            "pub unsafe extern \"C\" fn connect_norito_kagemusha_recursive_spend_artifact_begin_v4",
        )
        .expect("V4 artifact begin entrypoint")
        .1
        .split_once(
            "pub unsafe extern \"C\" fn connect_norito_kagemusha_recursive_spend_artifact_write_v4",
        )
        .expect("end of V4 artifact begin entrypoint")
        .0;
    let artifact_install = source
            .split_once(
                "pub unsafe extern \"C\" fn connect_norito_kagemusha_recursive_spend_artifact_set_install_v4",
            )
            .expect("V4 artifact install entrypoint")
            .1
            .split_once(
                "pub unsafe extern \"C\" fn connect_norito_kagemusha_recursive_spend_artifact_set_is_installed_v4",
            )
            .expect("end of V4 artifact install entrypoint")
            .0;

    for guarded in [require_installed, artifact_begin, artifact_install] {
        assert!(guarded.contains("require_kagemusha_recursive_spend_production_promotion_v4"));
    }
    assert!(artifact_install.contains("promotion_record_norito_ptr"));
    assert!(artifact_install.contains("KagemushaRecursiveSpendReleaseRecordV4"));
    assert!(artifact_install.contains(".authenticate(&trusted_policy)"));
    assert!(!artifact_install.contains("KagemushaAuthenticatedReleaseV4::verify"));

    let internal_installer = source
            .split_once("fn install_authenticated_kagemusha_recursive_spend_artifact_set_v4")
            .expect("V4 internal artifact installer")
            .1
            .split_once(
                "pub unsafe extern \"C\" fn connect_norito_kagemusha_recursive_spend_artifact_set_install_v4",
            )
            .expect("end of V4 internal artifact installer")
            .0;
    assert!(internal_installer.contains("KagemushaRecursiveSpendPromotedReleaseV4"));
    assert!(!internal_installer.contains("KagemushaRecursiveSpendReleaseRecordV4"));

    let installed_state = source
        .split_once("struct KagemushaRecursiveSpendInstalledArtifactSetV4")
        .expect("V4 installed artifact state")
        .1
        .split_once("const KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_HANDLE_NAMESPACE_V4")
        .expect("end of V4 installed artifact state")
        .0;
    assert!(installed_state.contains("self.promotion_record"));
    assert!(installed_state.contains("validate_against_authenticated_release"));
    assert!(!installed_state.contains("KagemushaRecursiveSpendReleaseRecordV4"));
}

type KagemushaArtifactBegin = unsafe extern "C" fn(
    *const c_uchar,
    c_ulong,
    *const c_uchar,
    c_ulong,
    *const c_uchar,
    c_ulong,
    *mut u64,
) -> c_int;

fn call_empty_kagemusha_artifact_begin(begin: KagemushaArtifactBegin) -> (c_int, u64) {
    let mut handle = 99;
    let status = unsafe { begin(ptr::null(), 0, ptr::null(), 0, ptr::null(), 0, &mut handle) };
    (status, handle)
}

#[cfg(not(feature = "privacy-production-enabled"))]
#[test]
fn recursive_spend_v4_default_build_is_fail_closed_before_artifact_admission() {
    const {
        if iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_BACKEND_AVAILABLE {
            panic!("default bridge must compile without the production proof backend");
        }
    }
    assert_eq!(
        require_kagemusha_recursive_spend_production_promotion_v4()
            .expect_err("default bridge must not promote production")
            .code(),
        ERR_KAGEMUSHA_RECURSIVE_SPEND_V4_UNAVAILABLE
    );

    let (status, handle) = call_empty_kagemusha_artifact_begin(
        connect_norito_kagemusha_recursive_spend_artifact_begin_v4,
    );
    assert_eq!(status, ERR_KAGEMUSHA_RECURSIVE_SPEND_V4_UNAVAILABLE);
    assert_eq!(handle, 0);
}

#[cfg(feature = "privacy-production-enabled")]
#[test]
fn recursive_spend_v4_production_feature_opens_only_the_authenticated_release_gate() {
    const {
        assert!(iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_BACKEND_AVAILABLE);
    }
    require_kagemusha_recursive_spend_production_promotion_v4()
        .expect("production feature promotes the compiled proof backend");

    let (status, handle) = call_empty_kagemusha_artifact_begin(
        connect_norito_kagemusha_recursive_spend_artifact_begin_v4,
    );
    assert_eq!(status, ERR_NULL_PTR, "promotion must advance past -316");
    assert_eq!(handle, 0);

    let mut out_ptr: *mut c_uchar = ptr::null_mut();
    let mut out_len: c_ulong = 0;
    let status = unsafe {
        connect_norito_kagemusha_recursive_spend_capabilities_v4(&mut out_ptr, &mut out_len)
    };
    assert_eq!(status, 0);
    let bytes = unsafe { slice::from_raw_parts(out_ptr, out_len as usize) }.to_vec();
    connect_norito_free(out_ptr);
    let capabilities = norito::decode_from_bytes::<
        iroha_data_model::offline::KagemushaRecursiveSpendNativeCapabilitiesV4,
    >(&bytes)
    .expect("decode promoted Kagemusha capabilities");
    assert!(!capabilities.proof_backend_available);
    assert_eq!(
        capabilities.missing_gates,
        vec!["authenticated-v4-artifact-installation".to_owned()]
    );
}

#[cfg(all(
    feature = "privacy-production-enabled",
    feature = "kagemusha-candidate-evidence-lab"
))]
#[test]
fn recursive_spend_v4_production_takes_precedence_and_candidate_lab_is_inert() {
    require_kagemusha_recursive_spend_production_promotion_v4()
        .expect("all-features build retains the production gate");
    assert_eq!(
        require_kagemusha_candidate_evidence_lab_preproduction_v4()
            .expect_err("candidate lab must be inert after production promotion")
            .code(),
        ERR_KAGEMUSHA_RECURSIVE_SPEND_V4_UNAVAILABLE
    );

    let (status, handle) = call_empty_kagemusha_artifact_begin(
        connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_begin_v4,
    );
    assert_eq!(status, ERR_KAGEMUSHA_RECURSIVE_SPEND_V4_UNAVAILABLE);
    assert_eq!(handle, 0);
}

#[cfg(feature = "privacy-production-enabled")]
struct ProductionReleaseFramedArtifactV4 {
    file: Mutex<File>,
}

#[cfg(feature = "privacy-production-enabled")]
struct ProductionReleaseFixtureV4 {
    manifest: iroha_data_model::offline::KagemushaRecursiveSpendArtifactManifestV4,
    policy: iroha_data_model::offline::KagemushaRecursiveSpendReleasePolicyV1,
    attestation: iroha_data_model::offline::KagemushaRecursiveSpendReleaseAttestationV4,
    benchmark_evidence: Vec<u8>,
    cryptographic_review: Vec<u8>,
    promotion_record: iroha_data_model::offline::KagemushaRecursiveSpendPromotedReleaseV4,
    topup_roster: iroha_data_model::offline::KagemushaTopUpFinalityRosterArtifactV2,
    topup_signing_keys: Vec<KeyPair>,
    receiver_offer: iroha_torii_shared::offline_api::OfflineRecipientReceiveOfferV2,
    fresh_recipient_request: iroha_data_model::offline::KagemushaRecipientPaymentRequestV2,
    fresh_recipient_opening: KagemushaNoteOpeningV2,
    framed_artifacts: Vec<ProductionReleaseFramedArtifactV4>,
    live_pair: Vec<u8>,
    taira_release_catalog: bool,
}

#[cfg(feature = "privacy-production-enabled")]
const TAIRA_RELEASE_ROSTER_ENV_V4: &str = "IROHA_KAGEMUSHA_TAIRA_RELEASE_ROSTER";
#[cfg(feature = "privacy-production-enabled")]
const TAIRA_RELEASE_CATALOG_DIR_ENV_V4: &str = "IROHA_KAGEMUSHA_TAIRA_RELEASE_CATALOG_DIR";
#[cfg(feature = "privacy-production-enabled")]
const TAIRA_RELEASE_ACTIVATION_HEIGHT_V4: u64 = 2;
#[cfg(feature = "privacy-production-enabled")]
const TAIRA_RELEASE_MINIMUM_WITHDRAWAL_HEIGHT_V4: u64 = 1_000_000;

#[cfg(feature = "privacy-production-enabled")]
fn configured_taira_topup_finality_roster_v4(
    chain_id: &ChainId,
    generation: &str,
) -> Option<iroha_data_model::offline::KagemushaTopUpFinalityRosterArtifactV2> {
    use std::io::Read as _;

    let path = std::env::var_os(TAIRA_RELEASE_ROSTER_ENV_V4).map(std::path::PathBuf::from)?;
    assert!(
        path.is_absolute(),
        "{TAIRA_RELEASE_ROSTER_ENV_V4} must select an absolute canonical Norito roster"
    );
    let metadata = std::fs::symlink_metadata(&path)
        .unwrap_or_else(|error| panic!("inspect configured Taira release roster: {error}"));
    assert!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "configured Taira release roster must be a regular non-symlink file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        assert_eq!(
            metadata.nlink(),
            1,
            "configured Taira release roster must not be hard-linked"
        );
        assert_eq!(
            metadata.mode() & 0o022,
            0,
            "configured Taira release roster must not be group/world writable"
        );
    }
    assert!(
        metadata.len()
            <= iroha_data_model::offline::KAGEMUSHA_TOPUP_FINALITY_ROSTER_ARTIFACT_MAX_BYTES_V2,
        "configured Taira release roster exceeds its canonical size bound"
    );
    let mut file = File::open(&path)
        .unwrap_or_else(|error| panic!("open configured Taira release roster: {error}"));
    let mut bytes = Vec::with_capacity(
        usize::try_from(metadata.len()).expect("bounded Taira roster size fits usize"),
    );
    file.read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("read configured Taira release roster: {error}"));
    let roster = norito::decode_from_bytes::<
        iroha_data_model::offline::KagemushaTopUpFinalityRosterArtifactV2,
    >(&bytes)
    .expect("decode configured canonical Taira release roster");
    assert_eq!(
        norito::to_bytes(&roster).expect("re-encode configured Taira release roster"),
        bytes,
        "configured Taira release roster must use canonical Norito"
    );
    roster
        .validate()
        .expect("configured Taira release roster must have valid BLS PoPs");
    assert_eq!(&roster.chain_id, chain_id);
    assert_eq!(roster.artifact_generation, generation);
    assert_eq!(roster.windows.len(), 1);
    let window = &roster.windows[0];
    assert_eq!(
        window.activates_at_height,
        TAIRA_RELEASE_ACTIVATION_HEIGHT_V4
    );
    assert!(
        window.withdraws_at_height >= TAIRA_RELEASE_MINIMUM_WITHDRAWAL_HEIGHT_V4,
        "configured Taira release roster window is too short for a deployed testnet"
    );
    assert_eq!(
        window.consensus_mode,
        iroha_data_model::block::consensus_v2::ConsensusMode::Npos
    );
    Some(roster)
}

#[cfg(feature = "privacy-production-enabled")]
fn production_topup_finality_roster_v2(
    chain_id: &ChainId,
    generation: &str,
) -> (
    iroha_data_model::offline::KagemushaTopUpFinalityRosterArtifactV2,
    Vec<KeyPair>,
) {
    use iroha_data_model::{
        block::consensus_v2::{ConsensusMode, ValidatorPower},
        offline::{
            KAGEMUSHA_TOPUP_FINALITY_ROSTER_ARTIFACT_VERSION_V2,
            KagemushaTopUpFinalityRosterArtifactV2, KagemushaTopUpFinalityRosterWindowV2,
        },
        peer::PeerId,
    };

    let mut validators = (0x81_u8..=0x84)
        .map(|seed| {
            let key = KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal)
                .expect("deterministic production acceptance BLS key");
            let validator = ValidatorPower {
                validator: PeerId::new(key.public_key().clone()),
                power: 1,
            };
            let pop = iroha_crypto::bls_normal_pop_prove(key.private_key())
                .expect("production acceptance validator PoP");
            (validator, pop, key)
        })
        .collect::<Vec<_>>();
    validators.sort_unstable_by(|left, right| left.0.validator.cmp(&right.0.validator));
    let validator_set = validators
        .iter()
        .map(|(validator, _, _)| validator.clone())
        .collect();
    let validator_set_pops = validators
        .iter()
        .map(|(_, pop, _)| {
            <[u8; 96]>::try_from(pop.as_slice()).expect("BLS normal PoP is exactly 96 bytes")
        })
        .collect();
    let signing_keys = validators.into_iter().map(|(_, _, key)| key).collect();
    (
        KagemushaTopUpFinalityRosterArtifactV2 {
            version: KAGEMUSHA_TOPUP_FINALITY_ROSTER_ARTIFACT_VERSION_V2,
            chain_id: chain_id.clone(),
            artifact_generation: generation.to_owned(),
            windows: vec![KagemushaTopUpFinalityRosterWindowV2 {
                activates_at_height: 1,
                withdraws_at_height: 1_000,
                consensus_mode: ConsensusMode::Permissioned,
                validator_set,
                validator_set_pops,
            }],
        },
        signing_keys,
    )
}

#[cfg(feature = "privacy-production-enabled")]
fn production_release_profile_v4(
    generation: &str,
    generated: &iroha_core::zk::kagemusha_v2::KagemushaGeneratedParityProfileV4,
) -> iroha_data_model::offline::KagemushaPastaCycleProofProfileV4 {
    use iroha_data_model::offline::{
        KAGEMUSHA_RECURSIVE_SPEND_STEP_EP_CIRCUIT_ID_V4,
        KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4, KagemushaPastaCycleParityV1 as Parity,
        KagemushaPastaCycleProofProfileV4,
    };

    let circuit_id = match generated.parity {
        Parity::StepEq => KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4,
        Parity::StepEp => KAGEMUSHA_RECURSIVE_SPEND_STEP_EP_CIRCUIT_ID_V4,
    };
    KagemushaPastaCycleProofProfileV4 {
        parity: generated.parity,
        circuit_id: circuit_id.to_owned(),
        parameter_generation: generation.to_owned(),
        ipa_k: generated.circuit_params.k,
        circuit_params: generated.circuit_params.clone(),
        compiled_protocol_structure_sha256: generated.compiled_protocol_structure_sha256,
        step_proof_size_bytes: generated.step_proof_size_bytes,
        artifacts: Vec::new(),
    }
}

#[cfg(feature = "privacy-production-enabled")]
fn production_release_circuit_params_v4() -> iroha_data_model::offline::KagemushaStepCircuitParamsV4
{
    use iroha_data_model::offline::{
        KAGEMUSHA_STEP_CIRCUIT_MINIMUM_K_V4, KAGEMUSHA_STEP_CIRCUIT_MINIMUM_UNUSABLE_ROWS_V4,
        KAGEMUSHA_STEP_CIRCUIT_PARAMS_VERSION_V4, KAGEMUSHA_STEP_CIRCUIT_RELEASE_ADVICE_COLUMNS_V4,
        KAGEMUSHA_STEP_CIRCUIT_RELEASE_LOOKUP_COLUMNS_V4, KAGEMUSHA_STEP_PROOF_RELEASE_BYTES_V4,
        KagemushaPastaPublicLayoutV4, KagemushaStepCircuitParamsV4,
    };

    let k = KAGEMUSHA_STEP_CIRCUIT_MINIMUM_K_V4;
    let layout = KagemushaPastaPublicLayoutV4::for_ipa_round_count(k)
        .expect("compact degree-17 production public layout");
    let params = KagemushaStepCircuitParamsV4 {
        version: KAGEMUSHA_STEP_CIRCUIT_PARAMS_VERSION_V4,
        k,
        num_advice_per_phase: KAGEMUSHA_STEP_CIRCUIT_RELEASE_ADVICE_COLUMNS_V4.to_vec(),
        num_lookup_advice_per_phase: KAGEMUSHA_STEP_CIRCUIT_RELEASE_LOOKUP_COLUMNS_V4.to_vec(),
        num_fixed: 1,
        lookup_bits: k - 1,
        num_instance_columns: 1,
        public_input_limbs: layout.instance_column_limbs,
        minimum_unusable_rows: KAGEMUSHA_STEP_CIRCUIT_MINIMUM_UNUSABLE_ROWS_V4,
        max_parent_proof_bytes: KAGEMUSHA_STEP_PROOF_RELEASE_BYTES_V4,
    };
    params
        .validate_release_generation_profile()
        .expect("reviewed compact degree-17 production generation profile");
    params
}

#[cfg(feature = "privacy-production-enabled")]
#[test]
fn production_release_fixture_uses_reviewed_generation_profile() {
    production_release_circuit_params_v4()
        .validate_release_generation_profile()
        .expect("production fixture must stay on the reviewed profile");
}

#[cfg(feature = "privacy-production-enabled")]
fn production_release_fixture_v4(
    resource_guard: &mut KagemushaV4GuardChannel,
) -> ProductionReleaseFixtureV4 {
    use iroha_crypto::SignatureOf;
    use iroha_data_model::offline::{
        KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MANIFEST_SCHEMA_V4,
        KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MANIFEST_VERSION_V4,
        KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_ROLES_V4,
        KAGEMUSHA_RECURSIVE_SPEND_CRYPTOGRAPHIC_REVIEW_SCHEMA_V4,
        KAGEMUSHA_RECURSIVE_SPEND_CRYPTOGRAPHIC_REVIEW_VERSION_V4,
        KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4,
        KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_BACKEND_V4,
        KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_TRANSCRIPT_V4,
        KAGEMUSHA_RECURSIVE_SPEND_PROMOTED_RELEASE_SCHEMA_V4,
        KAGEMUSHA_RECURSIVE_SPEND_RELEASE_ATTESTATION_SCHEMA_V4,
        KAGEMUSHA_RECURSIVE_SPEND_RELEASE_AUTH_VERSION_V1,
        KAGEMUSHA_RECURSIVE_SPEND_RELEASE_AUTH_VERSION_V4,
        KAGEMUSHA_RECURSIVE_SPEND_RELEASE_POLICY_SCHEMA_V1, KAGEMUSHA_TOPUP_FINALITY_CIRCUIT_ID_V2,
        KAGEMUSHA_TOPUP_FINALITY_ROSTER_ARTIFACT_PURPOSE_V2,
        KAGEMUSHA_TOPUP_FINALITY_ROSTER_ARTIFACT_TYPE_V2,
        KAGEMUSHA_TOPUP_FINALITY_ROSTER_FILE_NAME_V4,
        KagemushaPastaCycleArtifactKindV4 as ArtifactKind, KagemushaPastaCycleParityV1 as Parity,
        KagemushaRecursiveSpendArtifactManifestV4,
        KagemushaRecursiveSpendCryptographicReviewApprovalV4,
        KagemushaRecursiveSpendCryptographicReviewEvidenceV4,
        KagemushaRecursiveSpendCryptographicReviewPayloadV4,
        KagemushaRecursiveSpendPromotedReleaseV4, KagemushaRecursiveSpendReleaseApprovalRoleV1,
        KagemushaRecursiveSpendReleaseApprovalV4, KagemushaRecursiveSpendReleaseAttestationV4,
        KagemushaRecursiveSpendReleasePolicyV1, KagemushaRecursiveSpendReleaseRolePolicyV1,
        KagemushaTopUpFinalityRosterArtifactReferenceV4,
    };

    fn digest(bytes: &[u8]) -> [u8; 32] {
        Sha256::digest(bytes).into()
    }

    let generation = "production-gate-real-artifacts-v4";
    let receiver_offer = realistic_recipient_receive_offer_v2(1);
    let fresh_recipient_request = recipient_offer_fresh_amount_request_v2(&receiver_offer);
    let fresh_recipient_opening = peer_split_recipient_opening_for_request_seed_v4(0xE2);
    let chain_id = receiver_offer.lineage.selector.chain_id.clone();
    let asset = receiver_offer.lineage.selector.asset.clone();
    assert_eq!(chain_id.as_str(), CURRENT_TAIRA_CHAIN_ID);
    assert_eq!(asset.to_string(), CBSI_SBD_ASSET_DEFINITION_ID);
    assert_eq!(fresh_recipient_request.asset, asset);
    let configured_taira_roster = configured_taira_topup_finality_roster_v4(&chain_id, generation);
    let taira_release_catalog = configured_taira_roster.is_some();
    let (topup_roster, topup_signing_keys) = configured_taira_roster.map_or_else(
        || production_topup_finality_roster_v2(&chain_id, generation),
        |roster| (roster, Vec::new()),
    );
    let activation_height = if taira_release_catalog {
        TAIRA_RELEASE_ACTIVATION_HEIGHT_V4
    } else {
        1
    };
    let withdrawal_height = if taira_release_catalog {
        topup_roster.windows[0].withdraws_at_height
    } else {
        1_000
    };
    let topup_roster_bytes =
        norito::to_bytes(&topup_roster).expect("encode production top-up finality roster");

    let params = production_release_circuit_params_v4();
    let mut step_eq_profile = None;
    let mut step_ep_profile = None;
    let mut generated_frames = Vec::with_capacity(8);
    let generated_pair = iroha_core::zk::kagemusha_v2::generate_kagemusha_pasta_cycle_artifacts_streaming_with_progress_v4(
                params.clone(),
                params,
                |generated_profile, kind, spool| {
                    let profile = production_release_profile_v4(generation, generated_profile);
                    let profile_slot = match generated_profile.parity {
                        Parity::StepEq => &mut step_eq_profile,
                        Parity::StepEp => &mut step_ep_profile,
                    };
                    if let Some(existing) = profile_slot.as_ref() {
                        assert_eq!(existing, &profile, "streamed parity profile changed");
                    } else {
                        *profile_slot = Some(profile.clone());
                    }

                    let (mut file, retained_read_only, staging_path) =
                        open_kagemusha_recursive_spend_artifact_v4()
                            .expect("open genuine KRV4 release artifact spool");
                    let descriptor = iroha_core::zk::kagemusha_artifact_v4::write_kagemusha_pasta_cycle_artifact_streaming_v4(
                        &mut file,
                        generation,
                        &profile,
                        kind,
                        spool.size_bytes(),
                        spool.sha256(),
                        |writer| spool.copy_to(writer),
                    )
                    .expect("stream genuine KRV4 release artifact into its canonical frame");
                    file.flush()
                        .and_then(|()| file.sync_all())
                        .expect("durably spool genuine KRV4 release artifact");
                    let file = reopen_kagemusha_recursive_spend_artifact_read_only_v4(
                        file,
                        retained_read_only,
                        staging_path,
                        descriptor.size_bytes,
                    )
                    .expect("seal genuine KRV4 release artifact read-only");
                    assert!(kagemusha_recursive_spend_file_is_read_only_v4(&file));
                    generated_frames.push((
                        generated_profile.parity,
                        kind,
                        descriptor,
                        ProductionReleaseFramedArtifactV4 {
                            file: Mutex::new(file),
                        },
                    ));
                    Ok(())
                },
                |phase| {
                    resource_guard
                        .write_phase(phase)
                        .map_err(|error| error.to_string())
                },
            )
            .expect("generate and self-verify the genuine compact degree-17 Eq/Ep release");
    let max_recursive_pair_bytes = generated_pair.max_recursive_pair_bytes;
    let live_pair = generated_pair.initialization_pair_bytes;
    assert!(
        u32::try_from(live_pair.len()).is_ok_and(|bytes| bytes < max_recursive_pair_bytes),
        "recursive release ceiling must exceed the initialization sample"
    );
    eprintln!("KAGEMUSHA_SBD_PRODUCTION_STAGE_V1 fixture:artifacts-generated");
    assert_eq!(generated_frames.len(), 8, "all exact release roles emitted");
    generated_frames.sort_by_key(|(parity, kind, _, _)| {
        let parity_rank = match parity {
            Parity::StepEq => 0_u8,
            Parity::StepEp => 1,
        };
        let kind_rank = match kind {
            ArtifactKind::ParamsIpa => 0_u8,
            ArtifactKind::ProvingKey => 1,
            ArtifactKind::VerifyingKey => 2,
            ArtifactKind::BootstrapWitness => 3,
        };
        (parity_rank, kind_rank)
    });
    let mut step_eq = step_eq_profile.expect("Eq release profile emitted");
    let mut step_ep = step_ep_profile.expect("Ep release profile emitted");
    let mut framed_artifacts = Vec::with_capacity(8);
    for (parity, _, descriptor, framed) in generated_frames {
        match parity {
            Parity::StepEq => step_eq.artifacts.push(descriptor),
            Parity::StepEp => step_ep.artifacts.push(descriptor),
        }
        framed_artifacts.push(framed);
    }
    step_eq.validate().expect("complete streamed Eq profile");
    step_ep.validate().expect("complete streamed Ep profile");

    let benchmark_evidence =
            b"resource-guarded KRV4 integration benchmark evidence; mobile acceptance is simulator-only"
                .to_vec();
    let source_commit = "0123456789abcdef0123456789abcdef01234567";
    let source_tree_sha256 = digest(b"production gate exact reviewed source tree");
    let (reviewed_source_closure, reviewed_source_closure_descriptor_sha256) =
        reviewed_source_closure_v1(source_commit, source_tree_sha256, 0x81);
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
        chain_id,
        asset,
        asset_scale: 2,
        activation_height,
        withdrawal_height,
        max_proof_bytes: max_recursive_pair_bytes,
        profiles: vec![step_eq, step_ep],
        topup_finality_roster_artifact: KagemushaTopUpFinalityRosterArtifactReferenceV4 {
            file_name: KAGEMUSHA_TOPUP_FINALITY_ROSTER_FILE_NAME_V4.to_owned(),
            size_bytes: u64::try_from(topup_roster_bytes.len())
                .expect("production roster size fits u64"),
            sha256: digest(&topup_roster_bytes),
            artifact_generation: generation.to_owned(),
            circuit_id: KAGEMUSHA_TOPUP_FINALITY_CIRCUIT_ID_V2.to_owned(),
            purpose: KAGEMUSHA_TOPUP_FINALITY_ROSTER_ARTIFACT_PURPOSE_V2.to_owned(),
            artifact_type: KAGEMUSHA_TOPUP_FINALITY_ROSTER_ARTIFACT_TYPE_V2.to_owned(),
            required_bridge_abi_version: KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4,
        },
        benchmark_evidence_sha256: digest(b"initial benchmark digest slot"),
        cryptographic_review_sha256: digest(b"initial cryptographic review digest slot"),
        release_attestation_sha256: digest(b"initial release attestation digest slot"),
    };
    let candidate = manifest
        .immutable_candidate()
        .expect("derive exact immutable release candidate");

    let roles = [
        KagemushaRecursiveSpendReleaseApprovalRoleV1::Release,
        KagemushaRecursiveSpendReleaseApprovalRoleV1::CryptographicReview,
        KagemushaRecursiveSpendReleaseApprovalRoleV1::PhysicalDeviceBenchmark,
    ];
    let key_pairs = [
        fixture_key_pair(0x71),
        fixture_key_pair(0x72),
        fixture_key_pair(0x73),
    ];
    let policy = KagemushaRecursiveSpendReleasePolicyV1 {
        schema: KAGEMUSHA_RECURSIVE_SPEND_RELEASE_POLICY_SCHEMA_V1.to_owned(),
        version: KAGEMUSHA_RECURSIVE_SPEND_RELEASE_AUTH_VERSION_V1,
        policy_id: "production-gate-release-policy-v1".to_owned(),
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
        digest(b"complete production gate cryptographic review report"),
        [
            digest(b"production gate constraint coverage evidence"),
            digest(b"production gate cycle transcript evidence"),
            digest(b"production gate public input transition evidence"),
            digest(b"production gate artifact and key evidence"),
            digest(b"production gate replay and finality evidence"),
            digest(b"production gate parser and resource evidence"),
        ],
    )
    .expect("approved candidate-bound cryptographic review");
    let cryptographic_review =
        norito::to_bytes(&KagemushaRecursiveSpendCryptographicReviewEvidenceV4 {
            schema: KAGEMUSHA_RECURSIVE_SPEND_CRYPTOGRAPHIC_REVIEW_SCHEMA_V4.to_owned(),
            version: KAGEMUSHA_RECURSIVE_SPEND_CRYPTOGRAPHIC_REVIEW_VERSION_V4,
            payload: review_payload.clone(),
            approvals: vec![KagemushaRecursiveSpendCryptographicReviewApprovalV4 {
                public_key: key_pairs[1].public_key().clone(),
                signature: SignatureOf::try_new(key_pairs[1].private_key(), &review_payload)
                    .expect("sign production cryptographic review"),
            }],
        })
        .expect("encode canonical cryptographic review evidence");
    manifest.benchmark_evidence_sha256 = digest(&benchmark_evidence);
    manifest.cryptographic_review_sha256 = digest(&cryptographic_review);
    let subject = manifest
        .release_attestation_subject()
        .expect("build non-circular release subject");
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
                    .expect("sign production release approval"),
                },
            )
            .collect(),
    };
    manifest.release_attestation_sha256 =
        digest(&norito::to_bytes(&attestation).expect("encode release attestation"));
    let authenticated = iroha_data_model::offline::KagemushaAuthenticatedReleaseV4::verify(
        &manifest,
        &policy,
        &attestation,
        &benchmark_evidence,
        &cryptographic_review,
    )
    .expect("authenticate complete production release");
    let promotion_record = KagemushaRecursiveSpendPromotedReleaseV4 {
        schema: KAGEMUSHA_RECURSIVE_SPEND_PROMOTED_RELEASE_SCHEMA_V4.to_owned(),
        version: KAGEMUSHA_RECURSIVE_SPEND_RELEASE_AUTH_VERSION_V4,
        generation: generation.to_owned(),
        candidate_sha256: candidate.sha256().expect("candidate digest"),
        manifest_sha256: authenticated.manifest_sha256(),
        release_attestation_sha256: authenticated.release_attestation_sha256(),
        release_policy_sha256: authenticated.release_policy_sha256(),
        approved_signers: authenticated.approved_signers().to_vec(),
        artifact_inventory_verified: true,
        bridge_abi_version: KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4,
        artifact_roles: KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_ROLES_V4
            .map(str::to_owned)
            .to_vec(),
        max_proof_bytes: manifest.max_proof_bytes,
    };
    promotion_record
        .validate_against_authenticated_release(&authenticated)
        .expect("promotion record binds exact authenticated release");

    ProductionReleaseFixtureV4 {
        manifest,
        policy,
        attestation,
        benchmark_evidence,
        cryptographic_review,
        promotion_record,
        topup_roster,
        topup_signing_keys,
        receiver_offer,
        fresh_recipient_request,
        fresh_recipient_opening,
        framed_artifacts,
        live_pair,
        taira_release_catalog,
    }
}

#[cfg(feature = "privacy-production-enabled")]
fn production_topup_finality_proof_v2(
    manifest: &iroha_data_model::offline::KagemushaRecursiveSpendArtifactManifestV4,
    topup_roster: &iroha_data_model::offline::KagemushaTopUpFinalityRosterArtifactV2,
    topup_signing_keys: &[KeyPair],
    anchor: &iroha_data_model::offline::KagemushaRecursiveSpendTopUpAnchorV4,
) -> iroha_data_model::offline::KagemushaTopUpFinalityProofV2 {
    use iroha_crypto::{HashOf, Signature};
    use iroha_data_model::{
        block::{
            BlockHeader,
            consensus_v2::{
                BlockSubject, ConsensusRound, DataAvailabilityLayout, DualQuorum,
                ExecutionCommitment, GlobalPhase, HeightContext, HeightContextId, PROTOCOL_VERSION,
                PayloadEncoding, QuorumCertificate, finality::V2FinalityArtifact,
            },
        },
        offline::{
            KAGEMUSHA_TOPUP_FINALITY_PROOF_VERSION_V2, KagemushaTopUpFinalityCompactQcV2,
            KagemushaTopUpFinalityHeightContextV2, KagemushaTopUpFinalityProofV2,
        },
    };

    let window = topup_roster
        .windows
        .first()
        .expect("production top-up roster window");
    let height = anchor.finalized_height;
    let parent_context_id = HeightContextId(HashOf::from_untyped_unchecked(Hash::new(
        b"production SBD acceptance parent context",
    )));
    let context = HeightContext {
        chain_id: anchor.chain_id.clone(),
        protocol_version: PROTOCOL_VERSION,
        height,
        epoch: 0,
        epoch_end_height: manifest.withdrawal_height,
        next_epoch_snapshot: None,
        snapshot_bootstrap: None,
        mode: window.consensus_mode,
        parent_commit_qc: Some(QuorumCertificate {
            round: ConsensusRound {
                context_id: parent_context_id,
                height: height - 1,
                view: 0,
            },
            proposal_round: ConsensusRound {
                context_id: parent_context_id,
                height: height - 1,
                view: 0,
            },
            phase: GlobalPhase::Commit,
            subject: BlockSubject {
                parent_block_hash: Some(HashOf::from_untyped_unchecked(Hash::new(
                    b"production SBD acceptance grandparent",
                ))),
                block_hash: HashOf::from_untyped_unchecked(Hash::new(
                    b"production SBD acceptance parent block",
                )),
                payload_hash: Hash::new(b"production SBD acceptance parent payload"),
            },
            execution_commitment: ExecutionCommitment::without_topups_or_merge_carrier(
                Hash::new(b"production SBD acceptance parent parent state"),
                Hash::new(b"production SBD acceptance parent post state"),
                Hash::new(b"production SBD acceptance parent ordinary writes"),
                1,
                Hash::new(b"production SBD acceptance parent executed wire"),
            ),
            signers: vec![0, 1, 2],
            aggregate_signature: vec![0x44; 96],
        }),
        roster: window.validator_set.clone(),
        quorum: DualQuorum::from_roster(&window.validator_set)
            .expect("production top-up finality quorum"),
        nexus_amx_context_hash: Hash::new(b"production SBD acceptance nexus"),
        execution_policy_hash: iroha_crypto::Hash::new(b"test execution policy"),
        da_layout: DataAvailabilityLayout {
            encoding: PayloadEncoding::Plain,
            chunk_size_bytes: 1_024,
            data_shards: 0,
            parity_shards: 0,
            max_payload_size_bytes: 4_096,
            max_chunk_count: 4,
        },
        leader_seed: [0x86; 32],
    };
    context
        .validate()
        .expect("production finality height context");

    let commitment =
        iroha_core::zk::kagemusha_finality::build_single_kagemusha_topup_execution_commitment_v2(
            anchor.topup_operation_id,
            anchor.anchor_digest,
        )
        .expect("single finalized production SBD top-up commitment");
    let subject = BlockSubject {
        parent_block_hash: context
            .parent_commit_qc
            .as_ref()
            .map(|parent| parent.subject.block_hash),
        block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
            b"production SBD acceptance finalized block",
        )),
        payload_hash: Hash::new(b"production SBD acceptance finalized payload"),
    };
    let execution_commitment = ExecutionCommitment::new_without_merge_carrier(
        Hash::new(b"production SBD acceptance parent state"),
        commitment.post_state_root,
        commitment.ordinary_writes_root,
        Some(commitment.topup_anchor_root),
        1,
        1,
        Hash::new(b"production SBD acceptance finalized executed wire"),
    )
    .expect("production SBD execution commitment");
    let round = ConsensusRound {
        context_id: context.id(),
        height,
        view: 3,
    };
    let mut certificate = QuorumCertificate {
        round,
        proposal_round: round,
        phase: GlobalPhase::Commit,
        subject,
        execution_commitment,
        signers: vec![0, 1, 2],
        aggregate_signature: vec![1],
    };
    let preimage = certificate
        .signer_preimage(&context, 0)
        .expect("production SBD Commit vote preimage");
    let signatures = certificate
        .signers
        .iter()
        .map(|index| {
            Signature::try_new(
                topup_signing_keys[usize::try_from(*index).expect("validator index fits usize")]
                    .private_key(),
                &preimage,
            )
            .expect("sign production SBD Commit vote")
            .payload()
            .to_vec()
        })
        .collect::<Vec<_>>();
    certificate.aggregate_signature = iroha_crypto::bls_normal_aggregate_signatures(
        &signatures.iter().map(Vec::as_slice).collect::<Vec<_>>(),
    )
    .expect("aggregate production SBD Commit votes");
    let pops = window
        .validator_set_pops
        .iter()
        .map(|pop| pop.to_vec())
        .collect::<Vec<_>>();
    V2FinalityArtifact::new(context.clone(), subject, certificate.clone(), pops)
        .verify()
        .expect("production SBD live finality artifact");
    let projection = KagemushaTopUpFinalityHeightContextV2 {
        context_id: context.id(),
        chain_id: context.chain_id.clone(),
        protocol_version: context.protocol_version,
        height: context.height,
        epoch: context.epoch,
        epoch_end_height: context.epoch_end_height,
        next_epoch_snapshot: context.next_epoch_snapshot.clone(),
        mode: context.mode,
        parent_commit_qc: context.parent_commit_qc.clone(),
        snapshot_bootstrap: context.snapshot_bootstrap,
        nexus_amx_context_hash: context.nexus_amx_context_hash,
        execution_policy_hash: context.execution_policy_hash,
        da_layout: context.da_layout,
        leader_seed: context.leader_seed,
    };
    let proof = KagemushaTopUpFinalityProofV2 {
        version: KAGEMUSHA_TOPUP_FINALITY_PROOF_VERSION_V2,
        anchor: anchor.compact_ref().expect("production SBD compact anchor"),
        commit_qc: KagemushaTopUpFinalityCompactQcV2 {
            height_context: projection,
            certificate,
        },
        anchor_path: commitment.anchor_path,
    };
    proof
        .validate_structure()
        .expect("production SBD top-up finality proof structure");
    proof
}

/// Exercise a genuine step-1 -> step-2 recursion with the exact installed
/// release keys before a Taira catalog may be exported.
///
/// This is deliberately a prover/key regression, not finality evidence:
/// Taira's public finality roster does not expose validator private keys to
/// the release builder. A separately generated, genuinely signed local
/// finality carrier supplies structurally valid public init fields, while
/// the installed production prover and verifier authenticate both recursive
/// proofs against the exact Taira manifest and PK/VK pair.
#[cfg(feature = "privacy-production-enabled")]
fn production_release_key_step_count_regression_v1(
    fixture: &ProductionReleaseFixtureV4,
    installed: &KagemushaRecursiveSpendInstalledArtifactSetV4,
) {
    use iroha_core::zk::{
        ZK_BACKEND_HALO2_IPA,
        confidential_v2::{
            CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID, ConfidentialTransferInputV2,
            ConfidentialTransferOutputV2, build_confidential_transfer_proof_v2_with_paths,
            confidential_transfer_v2_vk_box, kagemusha_topup_shield_v2_vk_box,
            parse_transfer_public_inputs,
        },
        hash_vk,
        kagemusha_v2::{KagemushaStepOperationVectorV4, KagemushaStepTransferPublicV4},
    };
    use iroha_data_model::offline::{
        KAGEMUSHA_RECURSIVE_SPEND_TOPUP_ANCHOR_VERSION_V4,
        KAGEMUSHA_RECURSIVE_SPEND_WIRE_VERSION_V4, KAGEMUSHA_VERIFIER_ROLE_TOPUP_SHIELD_V2,
        KagemushaRecursiveSpendArtifactBindingV4, KagemushaRecursiveSpendBranchV2,
        KagemushaRecursiveSpendInitRequestV4, KagemushaRecursiveSpendInputBranchV2,
        KagemushaRecursiveSpendSplitIntentV4, KagemushaScaledAmountV2,
    };

    let artifact_binding = KagemushaRecursiveSpendArtifactBindingV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_WIRE_VERSION_V4,
        generation: fixture.manifest.generation.clone(),
        manifest_sha256: installed.manifest_sha256(),
    };
    artifact_binding
        .validate()
        .expect("release-key regression artifact binding");

    let initial_zero_path = confidential_v2::compute_confidential_merkle_path_v2(&[], 0)
        .expect("release-key regression empty next-zero path");
    let (siblings, directions, _witness_nodes, root) = initial_zero_path.into_parts();
    let topup_zero_frontier = KagemushaOutputMembershipFrontierV4 {
        version: KAGEMUSHA_OUTPUT_MEMBERSHIP_FRONTIER_VERSION_V4,
        leaf_index: 0,
        zero_path: KagemushaConfidentialMerklePathV2 {
            siblings,
            directions,
            root,
        },
    };
    topup_zero_frontier
        .validate()
        .expect("release-key regression top-up frontier");
    let sender_opening = KagemushaNoteOpeningV2 {
        spend_key: [0xA1; 32],
        rho: [0xA2; 32],
        diversifier: confidential_v2::derive_confidential_diversifier_v2(
            b"taira-release-key-step-count-regression-v1",
        ),
    };
    let payer = sample_account(0xA3);
    let amount = KagemushaScaledAmountV2::new(1_000, 2).expect("release-key regression amount");
    let current_note = derive_kagemusha_owned_note_v2(
        &fixture.manifest.chain_id,
        &fixture.manifest.asset,
        amount,
        &sender_opening,
    )
    .expect("release-key regression owned note");
    let topup_output_membership = kagemusha_output_membership_paths_from_frontier_v4(
        &topup_zero_frontier,
        Some(current_note.note_commitment),
        None,
    )
    .expect("release-key regression init membership paths");
    let shield_verifier_id = VerifyingKeyId::new(
        ZK_BACKEND_HALO2_IPA,
        KAGEMUSHA_VERIFIER_ROLE_TOPUP_SHIELD_V2,
    );
    let shield_verifier_commitment = hash_vk(
        &kagemusha_topup_shield_v2_vk_box().expect("release-key regression top-up shield verifier"),
    );
    let topup_anchor = iroha_data_model::offline::KagemushaRecursiveSpendTopUpAnchorV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_TOPUP_ANCHOR_VERSION_V4,
        chain_id: fixture.manifest.chain_id.clone(),
        payer: payer.clone(),
        asset: AssetId::new(fixture.manifest.asset.clone(), payer),
        asset_scale: fixture.manifest.asset_scale,
        amount,
        initial_root: topup_output_membership.initial_root,
        finalized_root: topup_output_membership.final_root,
        shield_leaf_index: 0,
        current_note,
        topup_operation_id: [0xA4; 32],
        shield_verifier_id,
        shield_verifier_commitment,
        artifact_binding: artifact_binding.clone(),
        finalized_height: 42,
        finalized_tx_hash: [0xA5; 32],
        anchor_digest: [0; 32],
    }
    .finalize_digest()
    .expect("release-key regression top-up anchor");
    let (local_roster, local_signing_keys) = production_topup_finality_roster_v2(
        &fixture.manifest.chain_id,
        &fixture.manifest.generation,
    );
    let topup_finality_proof = production_topup_finality_proof_v2(
        &fixture.manifest,
        &local_roster,
        &local_signing_keys,
        &topup_anchor,
    );
    let init_request = KagemushaRecursiveSpendInitRequestV4 {
        topup_anchor,
        topup_finality_proof,
        topup_finality_roster_artifact: local_roster,
        artifact_binding: artifact_binding.clone(),
    };
    init_request
        .validate_public_binding()
        .expect("release-key regression structurally bound init request");
    let init_membership = topup_output_membership
        .for_init_v4(&init_request.topup_anchor)
        .expect("release-key regression init output membership");
    let insertion = topup_output_membership
        .recipient
        .as_ref()
        .expect("release-key regression init insertion");
    let init_zero_path = kagemusha_confidential_privacy_path_v2(&insertion.update_path)
        .expect("release-key regression init privacy path");
    let init_statement = kagemusha_recursive_spend_init_statement_v4(
        &init_request,
        init_membership.dummy_leaf_index,
    )
    .expect("release-key regression init statement");
    assert_eq!(init_statement.proof_step_count, 1);
    assert_eq!(init_statement.peer_hop_count, 0);
    let init_operation = kagemusha_recursive_spend_init_operation_v4(
        &init_request,
        &init_statement,
        &init_membership,
    )
    .expect("release-key regression init operation");

    // Retain one parsed prover for both steps. The recursive append itself
    // verifies the exact opaque init parent; terminal verification follows
    // after the proving keys are released so the two large native views
    // never overlap.
    let prover = installed
        .runtime_prover()
        .expect("load the exact installed release prover once");
    let init_pair = prover
        .prove_init_v4(
            &init_request,
            &init_statement,
            &sender_opening.spend_key,
            sender_opening.rho,
            sender_opening.diversifier,
            &init_zero_path,
            &init_membership,
        )
        .expect("prove the release-key regression initial step");
    let init_bundle = build_kagemusha_recursive_spend_bundle_v4(
        installed,
        init_statement,
        &init_operation,
        init_pair,
    )
    .expect("build the release-key regression initial bundle");
    let input_membership = topup_output_membership
        .note_membership_witness(insertion)
        .expect("release-key regression input membership witness");

    let recipient_request = peer_split_recipient_request_for_asset_and_request_v4(
        &fixture.manifest.chain_id,
        &fixture.manifest.asset,
        amount,
        0xA6,
        0xA7,
        1_900_000_010_000,
        1_900_000_310_000,
    );
    let recipient_digest = recipient_request
        .digest()
        .expect("release-key regression recipient digest");
    let recipient_material: KagemushaRecipientOutputProverMaterialV2 =
        decode_canonical_kagemusha_archive(&recipient_request.sender_output_prover_material)
            .expect("release-key regression recipient prover material");
    assert_eq!(recipient_material.amount, amount.atomic_units);
    let recipient_commitment = confidential_v2::derive_confidential_note_v2(
        &fixture.manifest.asset.to_string(),
        recipient_material.amount,
        recipient_material.rho,
        recipient_material.owner_tag,
    )
    .expect("release-key regression recipient commitment");
    assert_eq!(
        recipient_commitment,
        recipient_request.recipient_output.note_commitment
    );

    let append_frontier =
        kagemusha_output_membership_frontier_from_witness_v4(&init_bundle, &input_membership)
            .expect("release-key regression post-init frontier");
    let append_paths = kagemusha_output_membership_paths_from_frontier_v4(
        &append_frontier,
        Some(recipient_commitment),
        None,
    )
    .expect("release-key regression append membership paths");
    let input_paths = vec![
        kagemusha_confidential_privacy_path_v2(&input_membership.input_path)
            .expect("release-key regression input path"),
        kagemusha_confidential_privacy_path_v2(&input_membership.dummy_input_path)
            .expect("release-key regression dummy input path"),
    ];
    let inputs = vec![ConfidentialTransferInputV2 {
        amount: amount.atomic_units,
        rho: sender_opening.rho,
        diversifier: sender_opening.diversifier,
        leaf_index: usize::try_from(input_membership.leaf_index)
            .expect("release-key regression leaf index"),
    }];
    let outputs = vec![ConfidentialTransferOutputV2 {
        amount: recipient_material.amount,
        rho: recipient_material.rho,
        owner_tag: recipient_material.owner_tag,
    }];
    let transfer_vk =
        confidential_transfer_v2_vk_box().expect("release-key regression transfer verifier");
    let transfer_proof = build_confidential_transfer_proof_v2_with_paths(
        &fixture.manifest.chain_id,
        &fixture.manifest.asset.to_string(),
        &sender_opening.spend_key,
        &input_paths,
        &inputs,
        &outputs,
        init_bundle.statement.final_root,
        CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
        &transfer_vk,
    )
    .expect("release-key regression confidential transfer proof");
    let (
        input_commitments,
        input_nullifiers,
        output_commitments,
        transfer_root,
        asset_tag,
        chain_tag,
    ) = parse_transfer_public_inputs(&transfer_proof.proof.bytes)
        .expect("release-key regression transfer public inputs");
    assert_eq!(
        transfer_proof.nullifiers,
        vec![init_bundle.statement.current_note.spend_nullifier]
    );
    assert_eq!(
        transfer_proof.output_commitments,
        vec![recipient_commitment]
    );
    assert_eq!(transfer_proof.root, init_bundle.statement.final_root);
    let transfer_public = KagemushaStepTransferPublicV4 {
        input_commitments,
        input_nullifiers,
        output_commitments,
        root: transfer_root,
        asset_tag,
        chain_tag,
    };
    let split = KagemushaRecursiveSpendSplitIntentV4 {
        chain_id: fixture.manifest.chain_id.clone(),
        asset: fixture.manifest.asset.clone(),
        inputs: vec![KagemushaRecursiveSpendInputBranchV2 {
            bundle_digest: init_bundle
                .digest()
                .expect("release-key regression parent digest"),
            input_note: init_bundle.statement.current_note.clone(),
            branch_claims: init_bundle.statement.branch_claims.clone(),
            input_root: init_bundle.statement.final_root,
            proof_step_count: init_bundle.statement.proof_step_count,
            peer_hop_count: init_bundle.statement.peer_hop_count,
        }],
        topup_anchor_refs: init_bundle.statement.topup_anchor_refs.clone(),
        asset_scale: fixture.manifest.asset_scale,
        output_artifact_binding: artifact_binding,
        transfer_amount: amount,
        recipient_output: recipient_request.recipient_output.clone(),
        change_output: None,
        recipient_request_digest: recipient_digest,
        operation_id: [0xA8; 32],
    };
    split
        .validate_public_binding()
        .expect("release-key regression split binding");
    let append_membership = append_paths
        .for_append_v4(&split)
        .expect("release-key regression append output membership");
    let append_statement = kagemusha_recursive_spend_append_statement_v4(
        &split,
        KagemushaRecursiveSpendBranchV2::Recipient,
        append_membership.final_root,
        append_membership.dummy_leaf_index,
    )
    .expect("release-key regression append statement");
    assert_eq!(append_statement.proof_step_count, 2);
    assert_eq!(append_statement.peer_hop_count, 1);
    let append_operation = KagemushaStepOperationVectorV4::from_append_v4(
        &split,
        &append_statement,
        &transfer_public,
        &append_membership,
    )
    .expect("release-key regression append operation");
    let parent_pair = kagemusha_recursive_spend_pair_bytes_v4(&init_bundle)
        .expect("release-key regression parent pair");
    let append_pair = prover
        .prove_append_v4(
            &split,
            &append_statement,
            &transfer_public,
            &sender_opening.spend_key,
            &input_paths,
            &inputs,
            &outputs,
            &append_membership,
            &[parent_pair],
        )
        .expect("prove the second step with the exact installed release key");
    let append_bundle = build_kagemusha_recursive_spend_bundle_v4(
        installed,
        append_statement,
        &append_operation,
        append_pair,
    )
    .expect("build the release-key regression append bundle");
    drop(prover);

    let verifier = installed
        .runtime_verifier()
        .expect("load the exact installed release verifier once");
    verifier
        .verify_bundle_operation_v4(&init_bundle, &init_operation)
        .expect("terminally verify the release-key regression initial bundle");
    verifier
        .verify_bundle_operation_v4(&append_bundle, &append_operation)
        .expect("terminally verify the release-key regression second-step bundle");
    assert_eq!(init_bundle.statement.proof_step_count, 1);
    assert_eq!(init_bundle.statement.peer_hop_count, 0);
    assert_eq!(append_bundle.statement.proof_step_count, 2);
    assert_eq!(append_bundle.statement.peer_hop_count, 1);
    eprintln!("KAGEMUSHA_TAIRA_RELEASE_STAGE_V4 release-key-step-count:verified");
}

#[cfg(feature = "privacy-production-enabled")]
fn production_sbd_offline_readiness_v4(
    fixture: &ProductionReleaseFixtureV4,
    installed: &KagemushaRecursiveSpendInstalledArtifactSetV4,
) -> iroha_torii_shared::offline_api::OfflineReadiness {
    use iroha_core::zk::{
        ZK_BACKEND_HALO2_IPA,
        confidential_v2::{
            CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID, CONFIDENTIAL_TRANSFER_V2_PUBLIC_INPUTS_SCHEMA_V1,
            CONFIDENTIAL_UNSHIELD_V3_CIRCUIT_ID, CONFIDENTIAL_UNSHIELD_V3_PUBLIC_INPUTS_SCHEMA_V1,
            CONFIDENTIAL_V2_MAX_PROOF_BYTES, KAGEMUSHA_TOPUP_SHIELD_V2_CIRCUIT_ID,
            KAGEMUSHA_TOPUP_SHIELD_V2_PUBLIC_INPUTS_SCHEMA_V2, confidential_transfer_v2_vk_box,
            confidential_unshield_v3_vk_box, kagemusha_topup_shield_v2_vk_box,
        },
        hash_vk,
    };
    use iroha_data_model::offline::{
        KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_HOPS_V2, KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4,
        KAGEMUSHA_RECURSIVE_SPEND_STEP_EP_CIRCUIT_ID_V4,
        KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4, KAGEMUSHA_VERIFIER_ROLE_STEP_EP_V4,
        KAGEMUSHA_VERIFIER_ROLE_STEP_EQ_V4, KAGEMUSHA_VERIFIER_ROLE_TOPUP_SHIELD_V2,
        KAGEMUSHA_VERIFIER_ROLE_TRANSFER_V2, KAGEMUSHA_VERIFIER_ROLE_UNSHIELD_V2,
        kagemusha_recursive_spend_step_ep_public_inputs_schema_hash_v4,
        kagemusha_recursive_spend_step_eq_public_inputs_schema_hash_v4,
    };
    use iroha_torii_shared::offline_api::{
        OfflineActiveTransferVerifier, OfflineAuthenticatedArtifactSet, OfflineReadiness,
        OfflineVerifierId,
    };

    let active = |name: &str,
                  circuit_id: &str,
                  commitment: [u8; 32],
                  public_inputs_schema_hash: [u8; 32],
                  max_proof_bytes: u32| {
        OfflineActiveTransferVerifier {
            id: OfflineVerifierId {
                backend: ZK_BACKEND_HALO2_IPA.to_owned(),
                name: name.to_owned(),
            },
            version: 4,
            circuit_id: circuit_id.to_owned(),
            commitment: hex::encode(commitment),
            public_inputs_schema_hash: hex::encode(public_inputs_schema_hash),
            max_proof_bytes,
            activation_height: fixture.manifest.activation_height,
            withdrawal_height: Some(fixture.manifest.withdrawal_height),
        }
    };
    let transfer = active(
        KAGEMUSHA_VERIFIER_ROLE_TRANSFER_V2,
        CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
        hash_vk(&confidential_transfer_v2_vk_box().expect("canonical transfer verifier")),
        Hash::new(CONFIDENTIAL_TRANSFER_V2_PUBLIC_INPUTS_SCHEMA_V1).into(),
        CONFIDENTIAL_V2_MAX_PROOF_BYTES,
    );
    let topup = active(
        KAGEMUSHA_VERIFIER_ROLE_TOPUP_SHIELD_V2,
        KAGEMUSHA_TOPUP_SHIELD_V2_CIRCUIT_ID,
        hash_vk(&kagemusha_topup_shield_v2_vk_box().expect("canonical top-up verifier")),
        Hash::new(KAGEMUSHA_TOPUP_SHIELD_V2_PUBLIC_INPUTS_SCHEMA_V2).into(),
        CONFIDENTIAL_V2_MAX_PROOF_BYTES,
    );
    let unshield = active(
        KAGEMUSHA_VERIFIER_ROLE_UNSHIELD_V2,
        CONFIDENTIAL_UNSHIELD_V3_CIRCUIT_ID,
        hash_vk(&confidential_unshield_v3_vk_box().expect("canonical unshield verifier")),
        Hash::new(CONFIDENTIAL_UNSHIELD_V3_PUBLIC_INPUTS_SCHEMA_V1).into(),
        CONFIDENTIAL_V2_MAX_PROOF_BYTES,
    );
    let recursive = |commitment: [u8; 32],
                     role: &str,
                     circuit_id: &str,
                     public_inputs_schema_hash: [u8; 32]| {
        active(
            role,
            circuit_id,
            commitment,
            public_inputs_schema_hash,
            fixture.manifest.max_proof_bytes,
        )
    };
    let step_eq = recursive(
        installed
            .qualified_source
            .step_eq()
            .verifying_key_commitment(),
        KAGEMUSHA_VERIFIER_ROLE_STEP_EQ_V4,
        KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4,
        kagemusha_recursive_spend_step_eq_public_inputs_schema_hash_v4(),
    );
    let step_ep = recursive(
        installed
            .qualified_source
            .step_ep()
            .verifying_key_commitment(),
        KAGEMUSHA_VERIFIER_ROLE_STEP_EP_V4,
        KAGEMUSHA_RECURSIVE_SPEND_STEP_EP_CIRCUIT_ID_V4,
        kagemusha_recursive_spend_step_ep_public_inputs_schema_hash_v4(),
    );
    let readiness = OfflineReadiness {
        cash_handoff_capability: iroha_data_model::offline::KAGEMUSHA_CASH_HANDOFF_CAPABILITY_V1
            .to_owned(),
        required_bridge_abi_version: KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4,
        max_hops: KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_HOPS_V2,
        asset_definition_id: fixture.manifest.asset.to_string(),
        asset_scale: Some(fixture.manifest.asset_scale),
        evaluated_block_height: 43,
        evaluated_block_hash: hex::encode(<[u8; 32]>::from(Hash::new(
            b"production SBD acceptance readiness block 43",
        ))),
        active_transfer_verifier: Some(transfer),
        active_topup_shield_verifier: Some(topup),
        active_unshield_verifier: Some(unshield),
        active_recursive_step_eq_verifier: Some(step_eq),
        active_recursive_step_ep_verifier: Some(step_ep),
        artifact_set: Some(OfflineAuthenticatedArtifactSet {
            generation: fixture.manifest.generation.clone(),
            manifest_sha256: hex::encode(installed.manifest_sha256),
            release_policy_sha256: hex::encode(
                installed
                    .source
                    .authenticated_release
                    .release_policy_sha256(),
            ),
            release_attestation_sha256: hex::encode(
                installed
                    .source
                    .authenticated_release
                    .release_attestation_sha256(),
            ),
            activation_height: fixture.manifest.activation_height,
            withdrawal_height: fixture.manifest.withdrawal_height,
            max_proof_bytes: fixture.manifest.max_proof_bytes,
            asset_scale: fixture.manifest.asset_scale,
        }),
        proof_backend_available: true,
        recursive_lineage_supported: true,
        ready: true,
        blockers: Vec::new(),
    };
    let projected = java_kagemusha_project_readiness_v4_fields(readiness.clone())
        .expect("production SBD readiness must satisfy the exact mobile projection");
    assert_eq!(
        projected.first().map(Vec::as_slice),
        Some(iroha_data_model::offline::KAGEMUSHA_CASH_HANDOFF_CAPABILITY_V1.as_bytes()),
        "mobile readiness must carry the authenticated cash-handoff capability instead of synthesizing it in an SDK",
    );
    readiness
}

#[cfg(feature = "privacy-production-enabled")]
struct ProductionSbdAcceptanceLifecycleV1 {
    artifact_binding: iroha_data_model::offline::KagemushaRecursiveSpendArtifactBindingV4,
    sender_opening: KagemushaNoteOpeningV2,
    topup_zero_frontier: KagemushaOutputMembershipFrontierV4,
    topup_output_membership: KagemushaOutputMembershipPathsV4,
    topup_unsigned: iroha_data_model::offline::KagemushaRecursiveSpendTopUpUnsignedV4,
    topup_anchor: iroha_data_model::offline::KagemushaRecursiveSpendTopUpAnchorV4,
    topup_finality_proof: iroha_data_model::offline::KagemushaTopUpFinalityProofV2,
    init_local: KagemushaRecursiveSpendInitLocalRequestV4,
    init_result: iroha_data_model::offline::KagemushaRecursiveSpendInitResultV4,
    change_opening: KagemushaNoteOpeningV2,
    append_output_membership: KagemushaOutputMembershipPathsV4,
    append_local: KagemushaRecursiveSpendAppendLocalRequestV4,
    split_result: iroha_data_model::offline::KagemushaRecursiveSpendSplitResultV4,
    peer_payment: iroha_data_model::offline::KagemushaRecursiveSpendPeerPaymentV4,
    verify_local: KagemushaRecursiveSpendVerifyLocalRequestV4,
    verify_result: iroha_data_model::offline::KagemushaRecursiveSpendVerifyResultV4,
    acknowledgement_payload: iroha_data_model::offline::KagemushaReceiverAcknowledgementPayloadV2,
    acknowledgement_signature_raw: Vec<u8>,
    acknowledgement: iroha_data_model::offline::KagemushaReceiverAcknowledgementV2,
    acknowledgement_verify_result:
        iroha_data_model::offline::KagemushaReceiverAcknowledgementVerifyResultV2,
    offline_readiness: iroha_torii_shared::offline_api::OfflineReadiness,
}

#[cfg(feature = "privacy-production-enabled")]
fn production_sbd_acceptance_lifecycle_v1(
    fixture: &ProductionReleaseFixtureV4,
    installed: &KagemushaRecursiveSpendInstalledArtifactSetV4,
) -> ProductionSbdAcceptanceLifecycleV1 {
    use iroha_core::zk::{
        ZK_BACKEND_HALO2_IPA,
        confidential_v2::{confidential_transfer_v2_vk_box, kagemusha_topup_shield_v2_vk_box},
        hash_vk,
    };
    use iroha_data_model::offline::{
        KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_HOPS_V2,
        KAGEMUSHA_RECURSIVE_SPEND_TOPUP_ANCHOR_VERSION_V4,
        KAGEMUSHA_RECURSIVE_SPEND_WIRE_VERSION_V4, KAGEMUSHA_VERIFIER_ROLE_TOPUP_SHIELD_V2,
        KAGEMUSHA_VERIFIER_ROLE_TRANSFER_V2, KagemushaDeviceSignatureV2,
        KagemushaReceiverAcknowledgementV2, KagemushaRecursiveSpendAppendInputV4,
        KagemushaRecursiveSpendArtifactBindingV4, KagemushaRecursiveSpendInitRequestV4,
        KagemushaRecursiveSpendPeerPaymentV4, KagemushaRecursiveSpendTopUpAnchorV4,
        KagemushaRecursiveSpendVerifyRequestV4, KagemushaScaledAmountV2,
    };

    let manifest_bytes = norito::to_bytes(&fixture.manifest).expect("encode release manifest");
    let artifact_binding = KagemushaRecursiveSpendArtifactBindingV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_WIRE_VERSION_V4,
        generation: fixture.manifest.generation.clone(),
        manifest_sha256: Sha256::digest(&manifest_bytes).into(),
    };
    artifact_binding
        .validate()
        .expect("production SBD artifact binding");

    let initial_zero_path = confidential_v2::compute_confidential_merkle_path_v2(&[], 0)
        .expect("empty confidential next-zero path");
    let (siblings, directions, _witness_nodes, root) = initial_zero_path.into_parts();
    let topup_zero_frontier = KagemushaOutputMembershipFrontierV4 {
        version: KAGEMUSHA_OUTPUT_MEMBERSHIP_FRONTIER_VERSION_V4,
        leaf_index: 0,
        zero_path: KagemushaConfidentialMerklePathV2 {
            siblings: siblings.clone(),
            directions: directions.clone(),
            root,
        },
    };
    topup_zero_frontier
        .validate()
        .expect("production SBD top-up frontier");
    let sender_opening = KagemushaNoteOpeningV2 {
        spend_key: [0x91; 32],
        rho: [0x92; 32],
        diversifier: confidential_v2::derive_confidential_diversifier_v2(
            b"production-sbd-acceptance-sender-opening-v1",
        ),
    };
    let payer = sample_account(0x90);
    let topup_operation_id = [0x93; 32];
    let topup_amount =
        KagemushaScaledAmountV2::new(1_000, 2).expect("production SBD acceptance top-up amount");
    let shield_verifier_id = VerifyingKeyId::new(
        ZK_BACKEND_HALO2_IPA,
        KAGEMUSHA_VERIFIER_ROLE_TOPUP_SHIELD_V2,
    );
    let shield_verifier_commitment = hash_vk(
        &kagemusha_topup_shield_v2_vk_box().expect("production SBD top-up shield verifying key"),
    );
    let topup_build = KagemushaTopUpShieldBuildRequestV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_LOCAL_WITNESS_VERSION_V4,
        chain_id: fixture.manifest.chain_id.clone(),
        asset: AssetId::new(fixture.manifest.asset.clone(), payer.clone()),
        amount: topup_amount,
        payer: payer.clone(),
        operation_id: topup_operation_id,
        opening: sender_opening.clone(),
        leaf_index: 0,
        zero_path: KagemushaTopUpZeroPathV2 {
            siblings,
            directions,
            root,
        },
        shield_verifier_id: shield_verifier_id.clone(),
        shield_verifier_commitment,
        artifact_binding: artifact_binding.clone(),
    };
    let topup_build_archive =
        Zeroizing::new(norito::to_bytes(&topup_build).expect("encode top-up shield request"));
    let topup_unsigned =
        kagemusha_topup_shield_build_unsigned_from_archive_v4(&topup_build_archive)
            .expect("build genuine production SBD top-up shield");
    topup_unsigned
        .validate_public_binding()
        .expect("production SBD top-up unsigned binding");
    let topup_output_membership = kagemusha_output_membership_paths_from_frontier_v4(
        &topup_zero_frontier,
        Some(topup_unsigned.current_note.note_commitment),
        None,
    )
    .expect("derive production SBD init membership paths");
    assert_eq!(
        topup_output_membership.initial_root,
        topup_unsigned.shield_evidence.initial_root
    );
    assert_eq!(
        topup_output_membership.final_root,
        topup_unsigned.shield_evidence.finalized_root
    );
    assert_eq!(topup_unsigned.current_note.asset, fixture.manifest.asset);
    assert_eq!(topup_unsigned.current_note.amount, topup_amount);

    let topup_anchor = KagemushaRecursiveSpendTopUpAnchorV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_TOPUP_ANCHOR_VERSION_V4,
        chain_id: fixture.manifest.chain_id.clone(),
        payer,
        asset: topup_unsigned.asset.clone(),
        asset_scale: fixture.manifest.asset_scale,
        amount: topup_unsigned.amount,
        initial_root: topup_unsigned.shield_evidence.initial_root,
        finalized_root: topup_unsigned.shield_evidence.finalized_root,
        shield_leaf_index: topup_unsigned.shield_evidence.leaf_index,
        current_note: topup_unsigned.current_note.clone(),
        topup_operation_id,
        shield_verifier_id,
        shield_verifier_commitment,
        artifact_binding: artifact_binding.clone(),
        finalized_height: 42,
        finalized_tx_hash: [0x94; 32],
        anchor_digest: [0; 32],
    }
    .finalize_digest()
    .expect("finalize production SBD top-up anchor");
    let topup_finality_proof = production_topup_finality_proof_v2(
        &fixture.manifest,
        &fixture.topup_roster,
        &fixture.topup_signing_keys,
        &topup_anchor,
    );
    installed
        .verify_topup_finality(&topup_finality_proof, &fixture.topup_roster, &topup_anchor)
        .expect("verify production SBD top-up against installed release");

    let init_local = KagemushaRecursiveSpendInitLocalRequestV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_LOCAL_WITNESS_VERSION_V4,
        request: KagemushaRecursiveSpendInitRequestV4 {
            topup_anchor: topup_anchor.clone(),
            topup_finality_proof: topup_finality_proof.clone(),
            topup_finality_roster_artifact: fixture.topup_roster.clone(),
            artifact_binding: artifact_binding.clone(),
        },
        opening: sender_opening.clone(),
        output_membership: topup_output_membership.clone(),
    };
    let init_archive =
        Zeroizing::new(norito::to_bytes(&init_local).expect("encode production SBD init"));
    let mut init_ptr = ptr::null_mut();
    let mut init_len = 0;
    assert_eq!(
        unsafe {
            connect_norito_kagemusha_recursive_spend_init_v4(
                init_archive.as_ptr(),
                init_archive.len() as c_ulong,
                &mut init_ptr,
                &mut init_len,
            )
        },
        0,
        "production C ABI must initialize finalized SBD cash"
    );
    let init_result_bytes = unsafe { slice::from_raw_parts(init_ptr, init_len as usize) }.to_vec();
    connect_norito_free(init_ptr);
    let init_result = decode_canonical_kagemusha_archive::<
        iroha_data_model::offline::KagemushaRecursiveSpendInitResultV4,
    >(&init_result_bytes)
    .expect("decode production SBD init result");
    init_result
        .validate_for_request(&init_local.request)
        .expect("production SBD init result binding");
    assert_eq!(
        init_result.bundle.statement.proof_step_count, 1,
        "the installed release key must prove the initial recursive step"
    );
    assert_eq!(
        init_result.bundle.statement.peer_hop_count, 0,
        "initialization must not consume an offline peer hop"
    );

    let change_amount =
        KagemushaScaledAmountV2::new(300, 2).expect("production SBD acceptance change amount");
    let append_operation_id = [0x96; 32];
    let change_preparation = prepare_kagemusha_peer_split_change_opening_v4(
        std::slice::from_ref(&init_result.bundle),
        std::slice::from_ref(&sender_opening),
        &fixture.fresh_recipient_request,
        change_amount,
        &append_operation_id,
        &[0x95; 32],
    )
    .expect("prepare domain-separated production SBD sender change");
    let change_opening = change_preparation.opening.clone();
    let change_note = change_preparation.output.clone();
    assert_ne!(
        change_opening.spend_key, sender_opening.spend_key,
        "peer-split change must use the ABI21 domain-separated spend key"
    );
    let append_frontier = kagemusha_output_membership_frontier_from_witness_v4(
        &init_result.bundle,
        &init_result.membership_witness,
    )
    .expect("derive post-init production SBD frontier");
    let append_output_membership = kagemusha_output_membership_paths_from_frontier_v4(
        &append_frontier,
        Some(
            fixture
                .fresh_recipient_request
                .recipient_output
                .note_commitment,
        ),
        Some(change_note.note_commitment),
    )
    .expect("derive production SBD peer split membership paths");
    let transfer_verifier_id =
        VerifyingKeyId::new(ZK_BACKEND_HALO2_IPA, KAGEMUSHA_VERIFIER_ROLE_TRANSFER_V2);
    let transfer_verifier_commitment = hash_vk(
        &confidential_transfer_v2_vk_box()
            .expect("production SBD confidential transfer verifying key"),
    );
    let append_local = KagemushaRecursiveSpendAppendLocalRequestV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_LOCAL_WITNESS_VERSION_V4,
        previous_inputs: vec![KagemushaRecursiveSpendAppendInputV4 {
            previous_bundle: init_result.bundle.clone(),
            topup_provenance: init_result.topup_provenance.clone(),
        }],
        input_openings: vec![sender_opening.clone()],
        input_membership_witnesses: vec![init_result.membership_witness.clone()],
        change_opening: Some(change_opening.clone()),
        output_artifact_binding: artifact_binding.clone(),
        transfer_verifier_id,
        transfer_verifier_commitment,
        operation_id: append_operation_id,
        block_height: 43,
        output_membership: append_output_membership.clone(),
    };
    append_local
        .validate_for_recipient_request(&fixture.fresh_recipient_request, 1_900_000_001_000)
        .expect("prepared production SBD change must pass append validation");
    let mut legacy_same_key_append = append_local.clone();
    legacy_same_key_append
        .change_opening
        .as_mut()
        .expect("production SBD change opening")
        .spend_key = sender_opening.spend_key;
    assert!(
        legacy_same_key_append.validate_shape().is_err(),
        "ABI21 append must reject legacy input-key reuse for peer change"
    );
    let append_archive =
        Zeroizing::new(norito::to_bytes(&append_local).expect("encode production SBD append"));
    let fresh_request_archive = norito::to_bytes(&fixture.fresh_recipient_request)
        .expect("encode fresh production SBD receiver request");
    let mut split_ptr = ptr::null_mut();
    let mut split_len = 0;
    assert_eq!(
        unsafe {
            connect_norito_kagemusha_recursive_spend_append_v4(
                append_archive.as_ptr(),
                append_archive.len() as c_ulong,
                fresh_request_archive.as_ptr(),
                fresh_request_archive.len() as c_ulong,
                1_900_000_001_000,
                &mut split_ptr,
                &mut split_len,
            )
        },
        0,
        "production C ABI must generate the genuine SBD peer payment"
    );
    let split_result_bytes =
        unsafe { slice::from_raw_parts(split_ptr, split_len as usize) }.to_vec();
    connect_norito_free(split_ptr);
    let split_result = decode_canonical_kagemusha_archive::<
        iroha_data_model::offline::KagemushaRecursiveSpendSplitResultV4,
    >(&split_result_bytes)
    .expect("decode production SBD split result");
    split_result
        .validate_public_binding()
        .expect("production SBD split result binding");
    assert_eq!(
        split_result.recipient_bundle.statement.proof_step_count, 2,
        "the same installed release key must prove a second recursive step"
    );
    assert_eq!(
        split_result.recipient_bundle.statement.peer_hop_count, 1,
        "the first recipient append must consume exactly one offline peer hop"
    );
    assert_eq!(split_result.split.transfer_amount.atomic_units, 700);
    assert_eq!(
        split_result
            .change_bundle
            .as_ref()
            .expect("production SBD sender change")
            .statement
            .current_note
            .amount
            .atomic_units,
        300
    );
    let peer_payment = KagemushaRecursiveSpendPeerPaymentV4::from_split_result(&split_result)
        .expect("project production SBD recipient payment");
    let verify_local = KagemushaRecursiveSpendVerifyLocalRequestV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_LOCAL_WITNESS_VERSION_V4,
        request: KagemushaRecursiveSpendVerifyRequestV4 {
            bundle: peer_payment.recipient_bundle.clone(),
            recipient_request: fixture.fresh_recipient_request.clone(),
            topup_provenance: peer_payment.topup_provenance.clone(),
            maximum_hops: KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_HOPS_V2,
            artifact_binding: artifact_binding.clone(),
            block_height: 43,
            verified_at_ms: 1_900_000_001_000,
        },
    };
    let verify_archive =
        norito::to_bytes(&verify_local).expect("encode production SBD receiver verification");
    let mut verify_ptr = ptr::null_mut();
    let mut verify_len = 0;
    assert_eq!(
        unsafe {
            connect_norito_kagemusha_recursive_spend_verify_v4(
                verify_archive.as_ptr(),
                verify_archive.len() as c_ulong,
                &mut verify_ptr,
                &mut verify_len,
            )
        },
        0,
        "production C ABI must terminally verify the received SBD payment"
    );
    let verify_result_bytes =
        unsafe { slice::from_raw_parts(verify_ptr, verify_len as usize) }.to_vec();
    connect_norito_free(verify_ptr);
    let verify_result = decode_canonical_kagemusha_archive::<
        iroha_data_model::offline::KagemushaRecursiveSpendVerifyResultV4,
    >(&verify_result_bytes)
    .expect("decode production SBD verify result");
    verify_result
        .validate_public_binding()
        .expect("production SBD verify result binding");

    let terminal_verifier = installed
        .runtime_verifier()
        .expect("construct installed production terminal verifier");
    terminal_verifier
        .verify_bundle_v4(&init_result.bundle)
        .expect("terminally verify production SBD initialized branch");
    terminal_verifier
        .verify_bundle_v4(&peer_payment.recipient_bundle)
        .expect("terminally verify production SBD recipient branch");
    terminal_verifier
        .verify_bundle_v4(
            split_result
                .change_bundle
                .as_ref()
                .expect("production SBD change bundle"),
        )
        .expect("terminally verify production SBD sender change branch");

    let acknowledgement_payload = kagemusha_receiver_acknowledgement_payload_v2(
        &fixture.fresh_recipient_request,
        &peer_payment,
        1_900_000_002_000,
    )
    .expect("build production SBD receiver ACK payload");
    let receiver_signing_key = p256_signing_key();
    let acknowledgement_signature: p256::ecdsa::Signature = receiver_signing_key.sign(
        &acknowledgement_payload
            .signing_bytes()
            .expect("production SBD ACK signing bytes"),
    );
    let acknowledgement_signature = acknowledgement_signature
        .normalize_s()
        .unwrap_or(acknowledgement_signature);
    let acknowledgement_signature_raw = acknowledgement_signature.to_bytes().to_vec();
    let acknowledgement = KagemushaReceiverAcknowledgementV2 {
        payload: acknowledgement_payload.clone(),
        signature: KagemushaDeviceSignatureV2::from_raw_bytes(&acknowledgement_signature_raw)
            .expect("production SBD low-S receiver signature"),
    };
    let acknowledgement_archive = acknowledgement
        .canonical_archive_for_payment_v4(
            &fixture.fresh_recipient_request,
            &peer_payment.recipient_bundle,
        )
        .expect("canonical production SBD ACK archive");
    let acknowledgement_verify_result = acknowledgement
        .verified_result_v4(
            &fixture.fresh_recipient_request,
            &peer_payment.recipient_bundle,
        )
        .expect("verify production SBD receiver ACK");
    acknowledgement_verify_result
        .validate_public_binding()
        .expect("production SBD ACK result binding");

    let acknowledgement_payload_archive = norito::to_bytes(&acknowledgement_payload)
        .expect("encode production SBD ACK payload for ABI");
    let payment_archive =
        norito::to_bytes(&peer_payment).expect("encode production SBD peer payment for ACK ABI");
    let mut ack_create_ptr = ptr::null_mut();
    let mut ack_create_len = 0;
    assert_eq!(
        unsafe {
            connect_norito_kagemusha_receiver_acknowledgement_create_v2(
                acknowledgement_payload_archive.as_ptr(),
                acknowledgement_payload_archive.len() as c_ulong,
                acknowledgement_signature_raw.as_ptr(),
                acknowledgement_signature_raw.len() as c_ulong,
                fresh_request_archive.as_ptr(),
                fresh_request_archive.len() as c_ulong,
                payment_archive.as_ptr(),
                payment_archive.len() as c_ulong,
                &mut ack_create_ptr,
                &mut ack_create_len,
            )
        },
        0,
        "production ACK ABI must create the persisted SBD acknowledgement"
    );
    let ack_create_bytes =
        unsafe { slice::from_raw_parts(ack_create_ptr, ack_create_len as usize) }.to_vec();
    connect_norito_free(ack_create_ptr);
    assert_eq!(ack_create_bytes, acknowledgement_archive);
    let mut ack_verify_ptr = ptr::null_mut();
    let mut ack_verify_len = 0;
    assert_eq!(
        unsafe {
            connect_norito_kagemusha_receiver_acknowledgement_verify_v2(
                acknowledgement_archive.as_ptr(),
                acknowledgement_archive.len() as c_ulong,
                fresh_request_archive.as_ptr(),
                fresh_request_archive.len() as c_ulong,
                payment_archive.as_ptr(),
                payment_archive.len() as c_ulong,
                &mut ack_verify_ptr,
                &mut ack_verify_len,
            )
        },
        0,
        "production ACK ABI must verify the persisted SBD acceptance"
    );
    let ack_verify_bytes =
        unsafe { slice::from_raw_parts(ack_verify_ptr, ack_verify_len as usize) }.to_vec();
    connect_norito_free(ack_verify_ptr);
    assert_eq!(
        decode_canonical_kagemusha_archive::<
            iroha_data_model::offline::KagemushaReceiverAcknowledgementVerifyResultV2,
        >(&ack_verify_bytes)
        .expect("decode production ACK ABI result"),
        acknowledgement_verify_result
    );
    let offline_readiness = production_sbd_offline_readiness_v4(fixture, installed);

    ProductionSbdAcceptanceLifecycleV1 {
        artifact_binding,
        sender_opening,
        topup_zero_frontier,
        topup_output_membership,
        topup_unsigned,
        topup_anchor,
        topup_finality_proof,
        init_local,
        init_result,
        change_opening,
        append_output_membership,
        append_local,
        split_result,
        peer_payment,
        verify_local,
        verify_result,
        acknowledgement_payload,
        acknowledgement_signature_raw,
        acknowledgement,
        acknowledgement_verify_result,
        offline_readiness,
    }
}

fn production_sbd_acceptance_file_secret_v1(kind: &str, declared_secret: bool) -> bool {
    if kind == "recursive_init_result_v4" {
        assert!(
            declared_secret,
            "recursive_init_result_v4 embeds the private membership witness"
        );
    }
    declared_secret
}

#[cfg(feature = "privacy-production-enabled")]
#[derive(Clone, Debug, PartialEq, Eq)]
struct ProductionSbdAcceptanceExpectedFileV1 {
    path: String,
    size: u64,
    sha256: [u8; 32],
}

#[cfg(feature = "privacy-production-enabled")]
impl ProductionSbdAcceptanceExpectedFileV1 {
    fn from_bytes(path: &str, bytes: &[u8]) -> Self {
        Self {
            path: path.to_owned(),
            size: bytes
                .len()
                .try_into()
                .expect("acceptance file size fits u64"),
            sha256: Sha256::digest(bytes).into(),
        }
    }
}

#[cfg(all(feature = "privacy-production-enabled", unix))]
#[derive(Debug)]
struct ProductionSbdAcceptanceBundleRootV1 {
    path: std::path::PathBuf,
    directory: File,
    device: u64,
    inode: u64,
}
