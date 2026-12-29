#[test]
fn manifest_capabilities_track_codec_config_changes() {
    let viewer_keys = checked_random_ed25519_keypair();
    let viewer_peer = make_peer(&viewer_keys, 19021);
    let resolution = sample_resolution();

    let mut handle = StreamingHandle::new().with_capabilities(CapabilityFlags::from_bits(0b111));
    let codec = bundled_codec(actual::BundleAcceleration::None);
    handle
        .apply_codec_config(&codec)
        .expect("bundled codec config should load");
    record_peer_capabilities(
        &handle,
        &viewer_peer,
        CapabilityRole::Viewer,
        resolution,
        CapabilityFlags::from_bits(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
    );

    let mut bundled_manifest = sample_manifest();
    bundled_manifest.entropy_mode = EntropyMode::RansBundled;
    bundled_manifest.entropy_tables_checksum = Some(handle.bundle_tables_checksum());
    handle
        .apply_manifest_transport_capabilities(viewer_peer.id(), &mut bundled_manifest)
        .expect("stamp bundled manifest");
    assert!(
        bundled_manifest
            .capabilities
            .contains(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
        "bundled manifests must advertise FEATURE_ENTROPY_BUNDLED"
    );
}

#[test]
fn bundled_manifest_updates_acceleration_bits_on_config_change() {
    let viewer_keys = checked_random_ed25519_keypair();
    let viewer_peer = make_peer(&viewer_keys, 19031);
    let resolution = sample_resolution();

    let mut handle = StreamingHandle::new().with_capabilities(CapabilityFlags::from_bits(0b111));
    let mut codec = bundled_codec(actual::BundleAcceleration::CpuSimd);
    handle
        .apply_codec_config(&codec)
        .expect("bundled codec config should load");
    let negotiated = CapabilityFlags::from_bits(
        CapabilityFlags::FEATURE_ENTROPY_BUNDLED | CapabilityFlags::FEATURE_BUNDLE_ACCEL_CPU_SIMD,
    );
    record_peer_capabilities(
        &handle,
        &viewer_peer,
        CapabilityRole::Viewer,
        resolution,
        negotiated,
    );

    let mut manifest = sample_manifest();
    manifest.entropy_mode = EntropyMode::RansBundled;
    manifest.entropy_tables_checksum = Some(handle.bundle_tables_checksum());
    manifest.transport_capabilities_hash = resolution.capabilities_hash();

    handle
        .apply_manifest_transport_capabilities(viewer_peer.id(), &mut manifest)
        .expect("stamp bundled manifest");
    assert!(
        manifest
            .capabilities
            .contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_CPU_SIMD),
        "CPU manifests must advertise FEATURE_BUNDLE_ACCEL_CPU_SIMD"
    );
    assert!(
        !manifest
            .capabilities
            .contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_GPU),
        "CPU manifests must not advertise the GPU acceleration bit"
    );

    codec.bundle_accel = actual::BundleAcceleration::Gpu;
    let gpu_config = handle.apply_codec_config(&codec);
    if !norito::streaming::BUNDLED_RANS_GPU_BUILD_AVAILABLE {
        let err = gpu_config.expect_err("cpu-only builds must reject GPU bundle acceleration");
        match err {
            StreamingCodecConfigError::BundleAccelerationUnavailable { requested } => {
                assert_eq!(requested, actual::BundleAcceleration::Gpu);
            }
            other => panic!("unexpected GPU bundle acceleration error: {other:?}"),
        }
        return;
    }
    gpu_config.expect("GPU codec config should load");
    let gpu_negotiated = CapabilityFlags::from_bits(
        CapabilityFlags::FEATURE_ENTROPY_BUNDLED | CapabilityFlags::FEATURE_BUNDLE_ACCEL_GPU,
    );
    handle
        .record_negotiated_capabilities(&viewer_peer, CapabilityRole::Viewer, gpu_negotiated)
        .expect("record viewer GPU capabilities");
    handle
        .apply_manifest_transport_capabilities(viewer_peer.id(), &mut manifest)
        .expect("stamp manifest after switching acceleration");
    assert!(
        manifest
            .capabilities
            .contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_GPU),
        "GPU manifests must advertise FEATURE_BUNDLE_ACCEL_GPU"
    );
    assert!(
        !manifest
            .capabilities
            .contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_CPU_SIMD),
        "GPU manifests must drop the CPU acceleration bit"
    );
}

#[cfg(feature = "quic")]
#[test]
fn bundled_entropy_requires_viewer_support() {
    let mut handle = StreamingHandle::new().with_capabilities(CapabilityFlags::from_bits(0b101));
    let codec = bundled_codec(actual::BundleAcceleration::None);
    handle
        .apply_codec_config(&codec)
        .expect("bundle tables should load");

    let report = sample_capability_report(
        0xCB,
        CapabilityRole::Viewer,
        1,
        CapabilityFlags::from_bits(0),
    );
    let resolution = sample_resolution();
    let err = handle
        .build_capability_ack(&report, resolution)
        .expect_err("publisher should reject viewers lacking bundled rANS support");
    assert!(matches!(
        err,
        StreamingProcessError::BundledEntropyUnsupported
    ));
}

#[test]
fn normalize_viewer_feature_bits_tracks_codec_config() {
    let handle = StreamingHandle::new();
    let base = CapabilityFlags::from_bits(0);
    let normalized = handle.normalize_viewer_feature_bits(base);
    assert!(
        normalized.contains(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
        "bundled mode should advertise FEATURE_ENTROPY_BUNDLED by default"
    );

    let mut bundled = handle.clone();
    let codec = bundled_codec(actual::BundleAcceleration::CpuSimd);
    bundled
        .apply_codec_config(&codec)
        .expect("bundle tables should load");
    let normalized = bundled.normalize_viewer_feature_bits(base);
    assert!(
        normalized.contains(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
        "bundled mode should advertise FEATURE_ENTROPY_BUNDLED"
    );
    assert!(
        normalized.contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_CPU_SIMD),
        "bundled mode should advertise the configured acceleration bit"
    );

    let mut gpu = handle.clone();
    let gpu_codec = bundled_codec(actual::BundleAcceleration::Gpu);
    let gpu_result = gpu.apply_codec_config(&gpu_codec);
    if !norito::streaming::BUNDLED_RANS_GPU_BUILD_AVAILABLE {
        let err = gpu_result.expect_err("cpu-only builds must reject GPU bundle acceleration");
        match err {
            StreamingCodecConfigError::BundleAccelerationUnavailable { requested } => {
                assert_eq!(requested, actual::BundleAcceleration::Gpu);
            }
            other => panic!("unexpected GPU bundle acceleration error: {other:?}"),
        }
        return;
    }
    gpu_result.expect("bundle tables should load");
    let normalized_gpu = gpu.normalize_viewer_feature_bits(base);
    assert!(
        normalized_gpu.contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_GPU),
        "GPU acceleration should set the GPU capability bit"
    );
}

#[test]
fn normalize_viewer_feature_bits_strips_conflicting_acceleration_bits() {
    let mut cpu_handle = StreamingHandle::new();
    let mut codec = bundled_codec(actual::BundleAcceleration::CpuSimd);
    cpu_handle
        .apply_codec_config(&codec)
        .expect("CPU bundler config should load");

    let gpu_bit = CapabilityFlags::from_bits(
        CapabilityFlags::FEATURE_ENTROPY_BUNDLED | CapabilityFlags::FEATURE_BUNDLE_ACCEL_GPU,
    );
    let normalized_cpu = cpu_handle.normalize_viewer_feature_bits(gpu_bit);
    assert!(
        normalized_cpu.contains(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
        "bundled mode must preserve FEATURE_ENTROPY_BUNDLED"
    );
    assert!(
        normalized_cpu.contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_CPU_SIMD),
        "CPU handle must enforce FEATURE_BUNDLE_ACCEL_CPU_SIMD"
    );
    assert!(
        !normalized_cpu.contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_GPU),
        "CPU handle must drop conflicting GPU bits"
    );

    let mut gpu_handle = StreamingHandle::new();
    codec.bundle_accel = actual::BundleAcceleration::Gpu;
    let gpu_result = gpu_handle.apply_codec_config(&codec);
    if norito::streaming::BUNDLED_RANS_GPU_BUILD_AVAILABLE {
        gpu_result.expect("GPU bundler config should load");
        let cpu_caps = CapabilityFlags::from_bits(
            CapabilityFlags::FEATURE_ENTROPY_BUNDLED
                | CapabilityFlags::FEATURE_BUNDLE_ACCEL_CPU_SIMD,
        );
        let normalized_gpu_caps = gpu_handle.normalize_viewer_feature_bits(cpu_caps);
        assert!(
            normalized_gpu_caps.contains(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
            "bundled mode must preserve FEATURE_ENTROPY_BUNDLED"
        );
        assert!(
            normalized_gpu_caps.contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_GPU),
            "GPU handle must enforce FEATURE_BUNDLE_ACCEL_GPU"
        );
        assert!(
            !normalized_gpu_caps.contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_CPU_SIMD),
            "GPU handle must drop conflicting CPU bits"
        );
    } else {
        let err = gpu_result.expect_err("cpu-only builds must reject GPU bundle acceleration");
        match err {
            StreamingCodecConfigError::BundleAccelerationUnavailable { requested } => {
                assert_eq!(requested, actual::BundleAcceleration::Gpu);
            }
            other => panic!("unexpected GPU bundle acceleration error: {other:?}"),
        }
    }
}

#[cfg(feature = "quic")]
#[test]
fn unsupported_feature_bits_rejected() {
    let handle = StreamingHandle::new().with_capabilities(CapabilityFlags::from_bits(0));
    // Request a feature bit outside the allowed mask (bit 14).
    let report = sample_capability_report(
        0xDD,
        CapabilityRole::Viewer,
        1,
        CapabilityFlags::from_bits(1 << 14),
    );
    let resolution = sample_resolution();
    let err = handle
        .build_capability_ack(&report, resolution)
        .expect_err("publisher should reject unsupported feature bits");
    assert!(matches!(
        err,
        StreamingProcessError::UnsupportedFeatures { .. }
    ));
}

#[cfg(feature = "quic")]
#[test]
fn zero_capability_report_protocol_version_rejected() {
    let handle = StreamingHandle::new().with_capabilities(CapabilityFlags::from_bits(0b101));
    let report = sample_capability_report(
        0xDE,
        CapabilityRole::Viewer,
        0,
        CapabilityFlags::from_bits(0),
    );
    let resolution = sample_resolution();
    let err = handle
        .build_capability_ack(&report, resolution)
        .expect_err("publisher should reject zero protocol version");
    assert!(matches!(
        err,
        StreamingProcessError::InvalidProtocolVersion { found: 0 }
    ));
}

#[cfg(feature = "quic")]
#[test]
fn non_viewer_capability_report_role_rejected() {
    let handle = StreamingHandle::new().with_capabilities(CapabilityFlags::from_bits(0b101));
    let report = sample_capability_report(
        0xDF,
        CapabilityRole::Publisher,
        1,
        CapabilityFlags::from_bits(0),
    );
    let resolution = sample_resolution();
    let err = handle
        .build_capability_ack(&report, resolution)
        .expect_err("publisher should reject non-viewer report role");
    assert!(matches!(
        err,
        StreamingProcessError::InvalidCapabilityReportRole {
            expected: CapabilityRole::Viewer,
            found: CapabilityRole::Publisher
        }
    ));
}

#[cfg(feature = "quic")]
#[test]
fn publisher_rejects_missing_bundle_acceleration_support() {
    let mut handle = StreamingHandle::new();
    let codec = bundled_codec(actual::BundleAcceleration::CpuSimd);
    handle
        .apply_codec_config(&codec)
        .expect("bundle tables should load");

    let report = sample_capability_report(
        0xDE,
        CapabilityRole::Viewer,
        1,
        CapabilityFlags::from_bits(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
    );
    let resolution = sample_resolution();
    let err = handle
        .build_capability_ack(&report, resolution)
        .expect_err("publisher should reject viewers lacking bundle acceleration support");
    assert!(matches!(
        err,
        StreamingProcessError::BundledAccelerationUnsupported { .. }
    ));
}

#[test]
fn snapshot_decode_tolerates_misaligned_plaintext() {
    let key_pair = checked_random_keypair();
    let peer = make_peer(&key_pair, 16001);
    let resolution = sample_resolution();
    let snapshot = StreamingSessionSnapshot {
        role: CapabilityRole::Viewer,
        session_id: hash_with(0x99),
        key_counter: 3,
        suite: EncryptionSuite::X25519ChaCha20Poly1305(hash_with(0x42)),
        kem_suite_id: 1, // ML-KEM-768 default for streaming snapshots.
        sts_root: hash_with(0x11),
        latest_gck: Some(vec![0xAA, 0xBB, 0xCC]),
        last_content_key_id: Some(7),
        last_content_key_valid_from: Some(1_702_000_000),
        cadence: Some(SessionCadenceSnapshot {
            started_at_ms: 1_701_000_000,
            total_payload_bytes: 4_096,
        }),
        transport_capabilities: Some(TransportCapabilityResolutionSnapshot::from(&resolution)),
        negotiated_capabilities: Some(CapabilityFlags::from_bits(0b101)),
        kyber_remote_public: Some(vec![0x55, 0x66, 0x77]),
        kyber_remote_fingerprint: Some(hash_with(0x22)),
        kyber_local_public: None,
        kyber_local_fingerprint: None,
    };
    let entry = StreamingSnapshotEntry {
        role: CapabilityRole::Viewer,
        peer: peer.id().clone(),
        snapshot,
    };
    let file = StreamingSnapshotFile {
        version: SNAPSHOT_VERSION,
        entries: vec![entry],
    };
    let plaintext = norito_core::to_bytes(&file).expect("canonical snapshot encode");
    let decoded = super::decode_snapshot_plaintext(&plaintext).expect("aligned decode succeeds");
    assert_eq!(decoded, file);

    let align = norito_core::archived_payload_align::<StreamingSnapshotFile>();
    assert!(align > 1, "expected archived snapshot alignment > 1");
    let mut envelope = vec![0u8; align - 1 + plaintext.len()];
    envelope[align - 1..align - 1 + plaintext.len()].copy_from_slice(&plaintext);
    let misaligned_slice = &envelope[align - 1..align - 1 + plaintext.len()];
    assert_eq!(misaligned_slice, plaintext.as_slice());
    assert_ne!(
        (misaligned_slice.as_ptr() as usize) % align,
        0,
        "test failed to craft a misaligned view"
    );
    let decoded =
        super::decode_snapshot_plaintext(misaligned_slice).expect("misaligned decode succeeds");
    assert_eq!(decoded, file);
}

#[test]
fn snapshot_persist_roundtrip() {
    let SnapshotRoundtripFixture {
        _directory,
        snapshot_path,
        material,
        publisher_handle,
        viewer_peer,
        resolution,
    } = snapshot_roundtrip_fixture(17001, 17002, 0x55, 0x66);

    publisher_handle
        .persist_snapshots()
        .expect("persist streaming snapshots");
    assert!(snapshot_path.exists(), "snapshot file should exist");

    let restored_key = snapshot_session_key(&material);
    let restored_handle = StreamingHandle::with_key_material(material)
        .with_snapshot_path(snapshot_path.clone())
        .with_snapshot_encryption_key(&restored_key)
        .expect("configure restored snapshot encryption key");
    restored_handle
        .load_snapshots_from_path(&snapshot_path)
        .expect("load streaming snapshots");
    assert!(
        restored_handle.transport_keys(viewer_peer.id()).is_some(),
        "restored handle should retain transport keys"
    );
    assert_eq!(
        restored_handle.transport_capabilities_hash(viewer_peer.id()),
        Some(resolution.capabilities_hash()),
        "restored handle retains transport capability hash"
    );
}

#[test]
fn snapshot_load_promotes_temp_file() {
    let SnapshotRoundtripFixture {
        _directory,
        snapshot_path,
        material,
        publisher_handle,
        viewer_peer,
        resolution: _,
    } = snapshot_roundtrip_fixture(18001, 18002, 0x5A, 0x6B);

    publisher_handle
        .persist_snapshots()
        .expect("persist streaming snapshots");
    let tmp_path = snapshot_temp_path(&snapshot_path);
    fs::rename(&snapshot_path, &tmp_path).expect("move snapshot to temp");

    let restored_key = snapshot_session_key(&material);
    let restored_handle = StreamingHandle::with_key_material(material)
        .with_snapshot_path(snapshot_path.clone())
        .with_snapshot_encryption_key(&restored_key)
        .expect("configure restored snapshot encryption key");
    restored_handle
        .load_snapshots_from_path(&snapshot_path)
        .expect("load streaming snapshots from temp");
    assert!(snapshot_path.exists(), "snapshot file should be promoted");
    assert!(!tmp_path.exists(), "temp snapshot file should be removed");
    assert!(
        restored_handle.transport_keys(viewer_peer.id()).is_some(),
        "restored handle should retain transport keys"
    );
}

#[test]
fn snapshot_session_key_derivation_is_deterministic() {
    let key_pair = checked_random_ed25519_keypair();
    let material = StreamingKeyMaterial::new(key_pair.clone()).expect("material created");
    let first = snapshot_session_key(&material);
    let second = snapshot_session_key(&material);
    assert_eq!(first.payload(), second.payload());

    let other_pair = checked_random_ed25519_keypair();
    let other_material = StreamingKeyMaterial::new(other_pair).expect("material created");
    let other = snapshot_session_key(&other_material);
    assert_ne!(first.payload(), other.payload());
}

#[test]
fn apply_crypto_config_sets_sm_feature_bit_from_build() {
    let mut handle = StreamingHandle::new().with_capabilities(CapabilityFlags::from_bits(0b1));
    let cfg = actual::Crypto::default();
    handle.apply_crypto_config(&cfg);
    #[cfg(feature = "sm")]
    assert!(
        !handle
            .capabilities()
            .contains(CapabilityFlags::FEATURE_SM_TRANSACTIONS),
        "SM feature bit should be cleared when SM support is disabled in config"
    );
    #[cfg(not(feature = "sm"))]
    assert!(
        !handle
            .capabilities()
            .contains(CapabilityFlags::FEATURE_SM_TRANSACTIONS),
        "SM feature bit should be absent when the build lacks SM support"
    );

    #[cfg(feature = "sm")]
    {
        let mut cfg_enabled = actual::Crypto::default();
        cfg_enabled.allowed_signing = vec![Algorithm::Ed25519, Algorithm::Sm2];
        handle.apply_crypto_config(&cfg_enabled);
    }
    #[cfg(feature = "sm")]
    assert!(
        handle
            .capabilities()
            .contains(CapabilityFlags::FEATURE_SM_TRANSACTIONS),
        "SM feature bit should be present when both build and config enable SM support"
    );
}
