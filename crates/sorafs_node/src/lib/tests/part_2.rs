#[test]
fn concurrent_local_checkpoint_writers_never_publish_partial_bytes() {
    let (_temp, root) = canonical_temp_dir();
    let path = Arc::new(root.join("checkpoint.to"));
    let barrier = Arc::new(Barrier::new(8));
    let payloads = (0_u8..8)
        .map(|byte| Arc::<[u8]>::from(vec![byte; 4_096]))
        .collect::<Vec<_>>();
    let workers = payloads
        .iter()
        .map(|payload| {
            let path = Arc::clone(&path);
            let barrier = Arc::clone(&barrier);
            let payload = Arc::clone(payload);
            std::thread::spawn(move || {
                barrier.wait();
                write_local_checkpoint_atomic_bounded(&path, payload.as_ref(), 8_192)
            })
        })
        .collect::<Vec<_>>();
    for worker in workers {
        worker.join().expect("checkpoint writer joins").unwrap();
    }
    let bytes = fs::read(&*path).expect("read final checkpoint");
    assert!(
        payloads
            .iter()
            .any(|payload| payload.as_ref() == bytes.as_slice())
    );
    let leftovers = fs::read_dir(root)
        .expect("read temp dir")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
        .count();
    assert_eq!(leftovers, 0);
}

#[cfg(unix)]
#[test]
fn local_checkpoint_rejects_symlink_targets_and_parents() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    let (_temp, root) = canonical_temp_dir();
    let victim = root.join("victim");
    fs::write(&victim, b"unchanged").expect("write victim");
    let target = root.join("checkpoint.to");
    symlink(&victim, &target).expect("symlink target");
    assert!(write_local_checkpoint_atomic(&target, b"replacement").is_err());
    assert!(read_local_checkpoint_bounded(&target, 128).is_err());
    assert_eq!(fs::read(&victim).unwrap(), b"unchanged");

    let real_parent = root.join("real-parent");
    fs::create_dir(&real_parent).expect("create real parent");
    let linked_parent = root.join("linked-parent");
    symlink(&real_parent, &linked_parent).expect("symlink parent");
    assert!(write_local_checkpoint_atomic(&linked_parent.join("state.to"), b"state").is_err());
    assert!(!real_parent.join("state.to").exists());

    let nested_target = linked_parent.join("nested").join("state.to");
    assert!(write_local_checkpoint_atomic(&nested_target, b"state").is_err());
    assert!(!real_parent.join("nested").exists());

    let hardlink_target = root.join("hardlink-target.to");
    write_local_checkpoint_atomic(&hardlink_target, b"state").expect("write hardlink target");
    let hardlink_alias = root.join("hardlink-alias.to");
    fs::hard_link(&hardlink_target, &hardlink_alias).expect("create hardlink alias");
    assert!(read_local_checkpoint_bounded(&hardlink_target, 128).is_err());
    assert!(write_local_checkpoint_atomic(&hardlink_target, b"replacement").is_err());

    let permissive_parent = root.join("permissive-parent");
    fs::create_dir(&permissive_parent).expect("create permissive parent");
    fs::set_permissions(&permissive_parent, fs::Permissions::from_mode(0o777))
        .expect("make parent writable");
    assert!(write_local_checkpoint_atomic(&permissive_parent.join("state.to"), b"state").is_err());
    fs::set_permissions(&permissive_parent, fs::Permissions::from_mode(0o700))
        .expect("restore parent permissions");
}

#[test]
fn local_checkpoint_rejects_parent_traversal_and_randomizes_temporary_names() {
    let temp = tempfile::tempdir().expect("temp dir");
    let traversal = temp.path().join("runtime").join("..").join("escaped.to");
    assert!(write_local_checkpoint_atomic(&traversal, b"state").is_err());
    assert!(!temp.path().join("escaped.to").exists());

    let path = temp.path().join("checkpoint.to");
    let first = local_checkpoint_tmp_path(&path).expect("first randomized temp path");
    let second = local_checkpoint_tmp_path(&path).expect("second randomized temp path");
    assert_ne!(first, second);
    assert!(
        first
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with('.')
    );
    assert!(
        second
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with('.')
    );
}

#[cfg(unix)]
#[test]
fn local_checkpoint_identity_rejects_same_length_file_swap() {
    let temp = tempfile::tempdir().expect("temp dir");
    let first = temp.path().join("first.to");
    let second = temp.path().join("second.to");
    fs::write(&first, b"same-size-a").expect("write first");
    fs::write(&second, b"same-size-b").expect("write second");
    let first_meta = fs::metadata(&first).expect("first metadata");
    let second_meta = fs::metadata(&second).expect("second metadata");
    assert!(same_local_file_identity(&first_meta, &first_meta));
    assert!(!same_local_file_identity(&first_meta, &second_meta));
}

#[test]
fn runtime_initialization_requires_every_checkpoint_after_first_start() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let handle = NodeHandle::try_new(cfg.clone()).expect("initialize runtime checkpoints");
    drop(handle);

    let marker = runtime_state_initialization_path(cfg.data_dir());
    assert_eq!(
        fs::read(&marker).expect("read initialization marker"),
        RUNTIME_STATE_INITIALIZATION_BYTES
    );
    for (_, path) in required_runtime_checkpoint_paths(cfg.data_dir()) {
        assert!(
            path.is_file(),
            "missing initialized checkpoint {}",
            path.display()
        );
        let bytes = fs::read(&path).expect("read initialized checkpoint");
        fs::remove_file(&path).expect("remove initialized checkpoint");
        assert!(matches!(
            NodeHandle::try_new(cfg.clone()),
            Err(NodeInitError::Checkpoint { .. })
        ));
        write_local_checkpoint_atomic(&path, &bytes).expect("restore checkpoint for next case");
    }

    fs::remove_file(&marker).expect("remove initialization marker");
    assert!(matches!(
        NodeHandle::try_new(cfg),
        Err(NodeInitError::Checkpoint {
            component: "runtime initialization marker",
            ..
        })
    ));
}

#[test]
fn runtime_initialization_rejects_retired_markers_and_checkpoints() {
    for (retired_path, component) in [
        (
            retired_runtime_state_initialization_path_v1 as fn(&Path) -> PathBuf,
            "retired runtime initialization marker",
        ),
        (
            retired_auxiliary_runtime_checkpoint_path_v1 as fn(&Path) -> PathBuf,
            "retired auxiliary runtime checkpoint",
        ),
        (
            retired_runtime_state_initialization_path_v2 as fn(&Path) -> PathBuf,
            "retired runtime initialization marker",
        ),
        (
            retired_auxiliary_runtime_checkpoint_path_v2 as fn(&Path) -> PathBuf,
            "retired auxiliary runtime checkpoint",
        ),
    ] {
        let (cfg, _dir) = storage_config_with_temp_dir();
        drop(NodeHandle::new(cfg.clone()));
        let path = retired_path(cfg.data_dir());
        write_local_checkpoint_atomic(&path, b"retired-runtime-state")
            .expect("write retired runtime-state artifact");

        let error = NodeHandle::try_new(cfg).expect_err("retired runtime-state artifact must fail");
        assert!(
            matches!(
                error,
                NodeInitError::Checkpoint {
                    component: actual_component,
                    ..
                } if actual_component == component
            ),
            "unexpected startup error: {error}"
        );
    }
}

#[test]
fn runtime_initialization_rejects_noncanonical_v3_marker() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    drop(NodeHandle::new(cfg.clone()));
    let marker = runtime_state_initialization_path(cfg.data_dir());
    write_local_private_checkpoint_atomic(&marker, b"sorafs.node.runtime-state.initialized.v1\n")
        .expect("replace runtime-state marker");

    let error = NodeHandle::try_new(cfg)
        .expect_err("noncanonical runtime-state v3 marker must fail startup");
    assert!(
        matches!(
            error,
            NodeInitError::Checkpoint {
                component: "runtime initialization marker",
                ref message,
                ..
            } if message.contains("runtime-state v3")
        ),
        "unexpected startup error: {error}"
    );
}

#[test]
fn auxiliary_runtime_checkpoint_rejects_retired_version() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    drop(NodeHandle::new(cfg.clone()));
    let path = auxiliary_runtime_checkpoint_path(cfg.data_dir());
    let bytes = fs::read(&path).expect("read initialized auxiliary checkpoint");
    for retired_version in [1, 2] {
        let mut checkpoint = norito::decode_from_bytes::<AuxiliaryRuntimeCheckpointV3>(&bytes)
            .expect("decode initialized auxiliary checkpoint");
        checkpoint.version = retired_version;
        let retired = norito::to_bytes(&checkpoint).expect("encode retired checkpoint version");
        write_local_checkpoint_atomic(&path, &retired)
            .expect("replace auxiliary checkpoint with retired version");

        let error = NodeHandle::try_new(cfg.clone())
            .expect_err("retired auxiliary version must fail startup");
        assert!(
            matches!(
                error,
                NodeInitError::Checkpoint {
                    component: "auxiliary runtime",
                    ref message,
                    ..
                } if message.contains(&format!(
                    "unsupported auxiliary runtime checkpoint version {retired_version}"
                ))
            ),
            "unexpected startup error: {error}"
        );
    }
}

#[test]
fn governance_outbox_rejects_retired_entry_version_before_kind_dispatch() {
    let payload_bytes = b"retired-governance-outbox-entry".to_vec();
    let payload_digest = *blake3::hash(&payload_bytes).as_bytes();
    let entry = GovernanceOutboxEntryV1 {
        version: 1,
        sequence: 1,
        kind: GovernanceOutboxKindV1::DealSettlement,
        payload_digest,
        binding_digest: governance_outbox_binding_digest(
            1,
            1,
            GovernanceOutboxKindV1::DealSettlement,
            payload_digest,
        ),
        payload_bytes,
    };

    let error =
        validate_governance_outbox_entry(&entry).expect_err("retired outbox version must fail");
    assert!(
        error
            .to_string()
            .contains("unsupported governance outbox entry version 1"),
        "unexpected validation error: {error}"
    );
}

#[test]
fn auxiliary_runtime_checkpoint_restores_privacy_source_state() {
    let (base, _dir) = storage_config_with_temp_dir();
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(base.data_dir().clone())
        .runtime_retention(RuntimeRetentionPolicy::new(4, 8, 1024 * 1024))
        .build();
    let source = NodeHandle::new(cfg.clone());
    source
        .record_privacy_aggregate_source_event(privacy_source_event(
            "restart-event",
            "restart-population",
            0x42,
            1_800_000_001,
        ))
        .expect("persist privacy source event");
    let path = auxiliary_runtime_checkpoint_path(cfg.data_dir());
    assert!(path.exists());
    drop(source);

    let restored = NodeHandle::new(cfg);
    assert_eq!(restored.privacy_aggregate_source_event_count(), 1);
    assert_eq!(
        restored
            .record_privacy_aggregate_source_event(privacy_source_event(
                "restart-event",
                "restart-population",
                0x42,
                1_800_000_001,
            ))
            .expect("restart retry is idempotent"),
        PrivacySourceEventRecordOutcomeV1::AlreadyRecorded
    );
}

#[test]
fn concurrent_auxiliary_runtime_updates_survive_restart() {
    let (base, _dir) = storage_config_with_temp_dir();
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(base.data_dir().clone())
        .runtime_retention(RuntimeRetentionPolicy::new(8, 32, 1024 * 1024))
        .build();
    let source = NodeHandle::new(cfg.clone());
    let barrier = Arc::new(Barrier::new(16));
    let workers = (0_u8..16)
        .map(|index| {
            let handle = source.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                handle.record_privacy_aggregate_source_event(privacy_source_event(
                    &format!("concurrent-{index}"),
                    "concurrent-population",
                    index.saturating_add(1),
                    1_800_000_100 + u64::from(index),
                ))
            })
        })
        .collect::<Vec<_>>();
    for worker in workers {
        worker.join().expect("runtime writer joins").unwrap();
    }
    assert_eq!(source.privacy_aggregate_source_event_count(), 16);
    drop(source);

    let restored = NodeHandle::new(cfg);
    assert_eq!(restored.privacy_aggregate_source_event_count(), 16);
}

#[test]
fn auxiliary_runtime_checkpoint_corruption_and_oversize_fail_startup() {
    let (base, _dir) = storage_config_with_temp_dir();
    let checkpoint_max_bytes = 64 * 1024;
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(base.data_dir().clone())
        .runtime_retention(RuntimeRetentionPolicy::new(4, 8, checkpoint_max_bytes))
        .build();
    drop(NodeHandle::new(cfg.clone()));
    let path = auxiliary_runtime_checkpoint_path(cfg.data_dir());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"not-norito").unwrap();
    let corrupt_error = NodeHandle::try_new(cfg.clone())
        .expect_err("corrupt auxiliary checkpoint must fail startup");
    assert!(
        matches!(
            corrupt_error,
            NodeInitError::Checkpoint {
                component: "auxiliary runtime",
                ..
            }
        ),
        "unexpected startup error: {corrupt_error}"
    );

    let oversized_len = usize::try_from(checkpoint_max_bytes)
        .expect("test checkpoint limit fits usize")
        .checked_add(1)
        .expect("test checkpoint oversize length does not overflow");
    fs::write(&path, vec![0xAA; oversized_len]).unwrap();
    assert!(
        matches!(
            NodeHandle::try_new(cfg),
            Err(NodeInitError::Checkpoint {
                component: "auxiliary runtime",
                ..
            })
        ),
        "oversized auxiliary checkpoint must fail its own startup boundary"
    );
}

#[cfg(unix)]
#[test]
fn auxiliary_runtime_checkpoint_symlink_fails_startup() {
    use std::os::unix::fs::symlink;

    let (cfg, _dir) = storage_config_with_temp_dir();
    drop(NodeHandle::new(cfg.clone()));
    let path = auxiliary_runtime_checkpoint_path(cfg.data_dir());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let victim = cfg.data_dir().join("victim.to");
    fs::write(&victim, b"not-a-checkpoint").unwrap();
    fs::remove_file(&path).expect("remove initialized auxiliary checkpoint");
    symlink(&victim, &path).unwrap();
    assert!(
        matches!(
            NodeHandle::try_new(cfg),
            Err(NodeInitError::Checkpoint {
                component: "auxiliary runtime",
                ..
            })
        ),
        "symlinked auxiliary checkpoint must fail its own startup boundary"
    );
}

fn moderation_repro_manifest_fixture(
    manifest_id_byte: u8,
    runner_hash_byte: u8,
) -> ModerationReproManifestV1 {
    let mut body = ModerationReproBodyV1 {
        schema_version: MODERATION_REPRO_MANIFEST_VERSION_V1,
        manifest_id: [manifest_id_byte; 16],
        // The digest is derived from the canonical body below; it is not
        // an operator-selected fixture label.
        manifest_digest: [0; 32],
        runner_hash: [runner_hash_byte; 32],
        runtime_version: format!("sorafs-ai-runner {runner_hash_byte}.0.0"),
        issued_at_unix: 1_800_000_000 + u64::from(runner_hash_byte),
        seed_material: ModerationSeedMaterialV1 {
            domain_tag: "sfm4a:calibration".to_string(),
            seed_version: 1,
            run_nonce: [0x44; 32],
        },
        thresholds: ModerationThresholdsV1 {
            quarantine: 6_000,
            escalate: 8_500,
        },
        models: vec![ModerationModelFingerprintV1 {
            model_id: [0x55; 16],
            artifact_path: "models/model-55.norito".to_string(),
            artifact_bytes: 1,
            artifact_digest: [0x66; 32],
            weights_digest: [0x77; 32],
            engine: iroha_data_model::sorafs::moderation::ModerationModelEngineV1::DeterministicLinearV1,
            feature_profile: iroha_data_model::sorafs::moderation::ModerationFeatureProfileV1::ByteHistogramAndBigramV1,
            calibration_knot_count: 2,
            max_input_bytes: 1024,
            max_operations: 3073,
            working_memory_bytes: 4096,
            weight: Some(10_000),
        }],
        notes: Some("registry fixture".to_string()),
    };
    body.refresh_manifest_digest()
        .expect("refresh moderation fixture digest");
    let keypair = iroha_crypto::KeyPair::try_from_seed(vec![0x9A; 32], Algorithm::Ed25519)
        .expect("moderation fixture seed must derive keypair");
    let signature =
        SignatureOf::try_new(keypair.private_key(), &body).expect("moderation fixture signature");
    ModerationReproManifestV1 {
        body,
        signatures: vec![ModerationReproSignatureV1 {
            role: "council".to_string(),
            public_key: keypair.public_key().clone(),
            signature,
        }],
    }
}

fn moderation_screening_authority_bundle_fixture(
    now_unix: u64,
    policy_issued_at_unix: u64,
    policy_id_byte: u8,
) -> ModerationScreeningAuthorityBundleV1 {
    let manifest_key =
        KeyPair::try_from_seed(vec![0xD1; 32], Algorithm::Ed25519).expect("manifest key");
    let governance_key =
        KeyPair::try_from_seed(vec![0xD2; 32], Algorithm::Ed25519).expect("governance key");
    let runner_key =
        KeyPair::try_from_seed(vec![0xD3; 32], Algorithm::Ed25519).expect("runner key");
    let mut manifest_body = ModerationReproBodyV1 {
        schema_version: MODERATION_REPRO_MANIFEST_VERSION_V1,
        manifest_id: [0xD4; 16],
        manifest_digest: [0; 32],
        runner_hash: [0xD5; 32],
        runtime_version: "sorafs-ai-runner config-authority-v1".to_owned(),
        issued_at_unix: now_unix.saturating_sub(200),
        seed_material: ModerationSeedMaterialV1 {
            domain_tag: "sfm4a:config-authority".to_owned(),
            seed_version: 1,
            run_nonce: [0xD6; 32],
        },
        thresholds: ModerationThresholdsV1 {
            quarantine: 6_000,
            escalate: 8_500,
        },
        models: vec![ModerationModelFingerprintV1 {
            model_id: [0xD7; 16],
            artifact_path: "models/config-authority-v1.norito".to_owned(),
            artifact_bytes: 1,
            artifact_digest: [0xD8; 32],
            weights_digest: [0xD9; 32],
            engine: iroha_data_model::sorafs::moderation::ModerationModelEngineV1::DeterministicLinearV1,
            feature_profile: iroha_data_model::sorafs::moderation::ModerationFeatureProfileV1::ByteHistogramAndBigramV1,
            calibration_knot_count: 2,
            max_input_bytes: 1024,
            max_operations: 3073,
            working_memory_bytes: 4096,
            weight: Some(10_000),
        }],
        notes: None,
    };
    manifest_body
        .refresh_manifest_digest()
        .expect("manifest digest");
    let manifest = ModerationReproManifestV1 {
        signatures: vec![ModerationReproSignatureV1 {
            role: "model-governance".to_owned(),
            public_key: manifest_key.public_key().clone(),
            signature: SignatureOf::try_new(manifest_key.private_key(), &manifest_body)
                .expect("manifest signature"),
        }],
        body: manifest_body,
    };
    let mut policy_body = ModerationTrustPolicyBodyV1 {
        schema_version: MODERATION_TRUST_POLICY_VERSION_V1,
        policy_id: [policy_id_byte; 16],
        policy_digest: [0; 32],
        manifest_id: manifest.body.manifest_id,
        manifest_digest: manifest.body.manifest_digest,
        runner_hash: manifest.body.runner_hash,
        issued_at_unix: policy_issued_at_unix,
        valid_from_unix: policy_issued_at_unix,
        valid_until_unix: now_unix.saturating_add(3_600),
        result_quorum: 1,
        governance_quorum: 1,
        max_result_age_secs: 600,
        max_result_ttl_secs: 300,
        max_clock_skew_secs: 30,
        trusted_signers: vec![ModerationTrustedSignerV1 {
            role: "runner".to_owned(),
            public_key: runner_key.public_key().clone(),
            valid_from_unix: policy_issued_at_unix,
            valid_until_unix: now_unix.saturating_add(3_600),
            revoked_at_unix: None,
        }],
        notes: None,
    };
    policy_body.refresh_policy_digest().expect("policy digest");
    let policy = ModerationTrustPolicyV1 {
        signatures: vec![ModerationTrustPolicySignatureV1 {
            role: "governance".to_owned(),
            public_key: governance_key.public_key().clone(),
            signature: SignatureOf::try_new(governance_key.private_key(), &policy_body)
                .expect("policy signature"),
        }],
        body: policy_body,
    };
    ModerationScreeningAuthorityBundleV1 {
        version: MODERATION_SCREENING_AUTHORITY_BUNDLE_VERSION_V1,
        manifest,
        policy,
        governance_trust_anchors: vec![governance_key.public_key().clone()],
        minimum_governance_quorum: 1,
    }
}

fn write_moderation_screening_authority_bundle(
    root: &Path,
    bundle: &ModerationScreeningAuthorityBundleV1,
) -> (PathBuf, [u8; 32]) {
    let bytes = norito::to_bytes(bundle).expect("encode authority bundle");
    let root = fs::canonicalize(root).expect("canonicalize authority fixture root");
    let path = root.join("moderation-screening-authority.to");
    fs::write(&path, &bytes).expect("write authority bundle");
    #[cfg(unix)]
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
        .expect("secure authority bundle permissions");
    (path, *blake3::hash(&bytes).as_bytes())
}

fn moderation_screening_storage_config(
    data_dir: PathBuf,
    bundle_path: Option<PathBuf>,
    bundle_digest: Option<[u8; 32]>,
) -> StorageConfig {
    StorageConfig::builder()
        .enabled(true)
        .data_dir(data_dir)
        .moderation_screening_enabled(true)
        .moderation_screening_authority_bundle_path(bundle_path)
        .moderation_screening_authority_bundle_digest(bundle_digest)
        .build()
}

#[test]
fn moderation_screening_authority_loads_from_digest_pinned_config_and_rejects_rotation_attacks() {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let now_unix = unix_now_secs();
    let policy_issued_at_unix = now_unix.saturating_sub(50);
    let bundle =
        moderation_screening_authority_bundle_fixture(now_unix, policy_issued_at_unix, 0xE1);
    let (path, digest) = write_moderation_screening_authority_bundle(temp_dir.path(), &bundle);
    let storage_dir = path
        .parent()
        .expect("authority fixture must have a parent")
        .join("storage");
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(storage_dir)
        .moderation_screening_enabled(true)
        .moderation_screening_authority_bundle_path(Some(path))
        .moderation_screening_authority_bundle_digest(Some(digest))
        .moderation_quarantine_key_provider(Some(test_quarantine_key_provider_config()))
        .build();
    assert!(matches!(
        NodeHandle::try_new(cfg.clone()),
        Err(NodeInitError::ModerationQuarantineKeyWrapperUnavailable)
    ));
    let key_wrapper = test_quarantine_key_wrapper();
    let node = NodeHandle::try_new_with_quarantine_key_wrapper(cfg, Arc::clone(&key_wrapper))
        .expect("load config-authoritative screening bundle with runtime key wrapper");
    assert!(node.has_moderation_screening_authority());
    assert!(node.moderation_screening_enabled());
    assert!(node.uses_moderation_quarantine_key_wrapper(&key_wrapper));
    assert_eq!(
        node.moderation_quarantine_key_id(),
        Some("kms:test/quarantine-v1")
    );

    let older = moderation_screening_authority_bundle_fixture(
        now_unix,
        policy_issued_at_unix.saturating_sub(1),
        0xE0,
    )
    .into_authority(now_unix)
    .expect("older authority is otherwise valid");
    assert!(matches!(
        node.install_moderation_screening_authority(older),
        Err(ModerationScreeningAuthenticationError::PolicyRollback { .. })
    ));

    let equivocation =
        moderation_screening_authority_bundle_fixture(now_unix, policy_issued_at_unix, 0xE2)
            .into_authority(now_unix)
            .expect("equivocating authority is otherwise valid");
    assert!(matches!(
        node.install_moderation_screening_authority(equivocation),
        Err(ModerationScreeningAuthenticationError::PolicyEquivocation { .. })
    ));
}

#[test]
fn moderation_screening_authority_startup_rejects_missing_mismatched_and_noncanonical_bundles() {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let missing =
        moderation_screening_storage_config(temp_dir.path().join("missing-storage"), None, None);
    assert!(matches!(
        NodeHandle::try_new(missing),
        Err(NodeInitError::ModerationScreeningAuthorityBundle { .. })
    ));

    let relative_path = moderation_screening_storage_config(
        temp_dir.path().join("relative-path-storage"),
        Some(PathBuf::from("relative-authority.to")),
        Some([0xA5; 32]),
    );
    assert!(matches!(
        NodeHandle::try_new(relative_path),
        Err(NodeInitError::ModerationScreeningAuthorityBundle { .. })
    ));

    let now_unix = unix_now_secs();
    let bundle =
        moderation_screening_authority_bundle_fixture(now_unix, now_unix.saturating_sub(50), 0xE3);
    let (path, digest) = write_moderation_screening_authority_bundle(temp_dir.path(), &bundle);
    let missing_digest = moderation_screening_storage_config(
        temp_dir.path().join("missing-digest-storage"),
        Some(path.clone()),
        None,
    );
    assert!(matches!(
        NodeHandle::try_new(missing_digest),
        Err(NodeInitError::ModerationScreeningAuthorityBundle { .. })
    ));

    let mismatched_digest = moderation_screening_storage_config(
        temp_dir.path().join("mismatch-storage"),
        Some(path.clone()),
        Some([0xFF; 32]),
    );
    assert!(matches!(
        NodeHandle::try_new(mismatched_digest),
        Err(NodeInitError::ModerationScreeningAuthorityBundle { .. })
    ));

    let mut noncanonical = fs::read(&path).expect("read canonical bundle");
    noncanonical.push(0);
    fs::write(&path, &noncanonical).expect("write noncanonical bundle");
    #[cfg(unix)]
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
        .expect("secure noncanonical bundle permissions");
    let noncanonical_config = moderation_screening_storage_config(
        temp_dir.path().join("noncanonical-storage"),
        Some(path),
        Some(*blake3::hash(&noncanonical).as_bytes()),
    );
    assert!(matches!(
        NodeHandle::try_new(noncanonical_config),
        Err(NodeInitError::ModerationScreeningAuthorityBundle { .. })
    ));
    assert_ne!(digest, [0; 32]);
}

#[test]
fn moderation_screening_authority_startup_bounds_oversized_and_sequence_bomb_inputs() {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let temp_root = fs::canonicalize(temp_dir.path()).expect("canonicalize temp root");
    let oversized =
        vec![0_u8; MODERATION_SCREENING_AUTHORITY_BUNDLE_MAX_BYTES_V1.saturating_add(1)];
    let oversized_path = temp_root.join("oversized-authority.to");
    fs::write(&oversized_path, &oversized).expect("write oversized authority");
    #[cfg(unix)]
    fs::set_permissions(&oversized_path, fs::Permissions::from_mode(0o600))
        .expect("secure oversized bundle permissions");
    let oversized_config = moderation_screening_storage_config(
        temp_root.join("oversized-storage"),
        Some(oversized_path),
        Some(*blake3::hash(&oversized).as_bytes()),
    );
    assert!(matches!(
        NodeHandle::try_new(oversized_config),
        Err(NodeInitError::ModerationScreeningAuthorityBundle { .. })
    ));

    let now_unix = unix_now_secs();
    let mut sequence_bomb =
        moderation_screening_authority_bundle_fixture(now_unix, now_unix.saturating_sub(50), 0xE4);
    sequence_bomb.governance_trust_anchors =
        vec![sequence_bomb.governance_trust_anchors[0].clone(); 4_097];
    let sequence_bomb_bytes = norito::to_bytes(&sequence_bomb).expect("encode sequence bomb");
    assert!(
        sequence_bomb_bytes.len() < MODERATION_SCREENING_AUTHORITY_BUNDLE_MAX_BYTES_V1,
        "sequence bomb must exercise decode bounds rather than the byte cap"
    );
    let sequence_bomb_path = temp_root.join("sequence-bomb-authority.to");
    fs::write(&sequence_bomb_path, &sequence_bomb_bytes).expect("write sequence bomb");
    #[cfg(unix)]
    fs::set_permissions(&sequence_bomb_path, fs::Permissions::from_mode(0o600))
        .expect("secure sequence bomb permissions");
    let sequence_bomb_config = moderation_screening_storage_config(
        temp_root.join("sequence-bomb-storage"),
        Some(sequence_bomb_path),
        Some(*blake3::hash(&sequence_bomb_bytes).as_bytes()),
    );
    assert!(matches!(
        NodeHandle::try_new(sequence_bomb_config),
        Err(NodeInitError::ModerationScreeningAuthorityBundle { .. })
    ));

    let mut duplicate_anchors =
        moderation_screening_authority_bundle_fixture(now_unix, now_unix.saturating_sub(50), 0xE6);
    duplicate_anchors
        .governance_trust_anchors
        .push(duplicate_anchors.governance_trust_anchors[0].clone());
    let duplicate_anchor_bytes =
        norito::to_bytes(&duplicate_anchors).expect("encode duplicate anchors");
    let duplicate_anchor_path = temp_root.join("duplicate-anchor-authority.to");
    fs::write(&duplicate_anchor_path, &duplicate_anchor_bytes)
        .expect("write duplicate-anchor authority");
    #[cfg(unix)]
    fs::set_permissions(&duplicate_anchor_path, fs::Permissions::from_mode(0o600))
        .expect("secure duplicate-anchor permissions");
    let duplicate_anchor_config = moderation_screening_storage_config(
        temp_root.join("duplicate-anchor-storage"),
        Some(duplicate_anchor_path),
        Some(*blake3::hash(&duplicate_anchor_bytes).as_bytes()),
    );
    assert!(matches!(
        NodeHandle::try_new(duplicate_anchor_config),
        Err(NodeInitError::ModerationScreeningAuthorityBundle { .. })
    ));
}

#[cfg(unix)]
#[test]
fn moderation_screening_authority_startup_rejects_symlink_and_hardlink_replacement_paths() {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let now_unix = unix_now_secs();
    let bundle =
        moderation_screening_authority_bundle_fixture(now_unix, now_unix.saturating_sub(50), 0xE5);
    let (source_path, digest) =
        write_moderation_screening_authority_bundle(temp_dir.path(), &bundle);
    let temp_root = source_path
        .parent()
        .expect("authority fixture must have a parent");

    let symlink_path = temp_root.join("symlink-authority.to");
    std::os::unix::fs::symlink(&source_path, &symlink_path).expect("create authority symlink");
    let symlink_config = moderation_screening_storage_config(
        temp_root.join("symlink-storage"),
        Some(symlink_path),
        Some(digest),
    );
    assert!(matches!(
        NodeHandle::try_new(symlink_config),
        Err(NodeInitError::ModerationScreeningAuthorityBundle { .. })
    ));

    let hardlink_path = temp_root.join("hardlink-authority.to");
    fs::hard_link(&source_path, &hardlink_path).expect("create authority hard link");
    let hardlink_config = moderation_screening_storage_config(
        temp_root.join("hardlink-storage"),
        Some(hardlink_path),
        Some(digest),
    );
    assert!(matches!(
        NodeHandle::try_new(hardlink_config),
        Err(NodeInitError::ModerationScreeningAuthorityBundle { .. })
    ));

    let directory_path = temp_root.join("directory-authority");
    fs::create_dir(&directory_path).expect("create non-regular authority path");
    let directory_config = moderation_screening_storage_config(
        temp_root.join("directory-storage"),
        Some(directory_path),
        Some(digest),
    );
    assert!(matches!(
        NodeHandle::try_new(directory_config),
        Err(NodeInitError::ModerationScreeningAuthorityBundle { .. })
    ));
}

fn adversarial_corpus_manifest_fixture() -> AdversarialCorpusManifestV1 {
    AdversarialCorpusManifestV1 {
        schema_version: ADVERSARIAL_CORPUS_VERSION_V1,
        issued_at_unix: 1_800_000_010,
        cohort_label: Some("sfm4a-2026-q1".to_string()),
        families: vec![AdversarialPerceptualFamilyV1 {
            family_id: [0x21; 16],
            description: "jpeg jitter corpus".to_string(),
            variants: vec![
                AdversarialPerceptualVariantV1 {
                    variant_id: [0x31; 16],
                    attack_vector: "jpeg_jitter".to_string(),
                    reference_cid_b64: None,
                    perceptual_hash: Some([0x41; 32]),
                    hamming_radius: 8,
                    embedding_digest: None,
                    notes: Some("hash match".to_string()),
                },
                AdversarialPerceptualVariantV1 {
                    variant_id: [0x32; 16],
                    attack_vector: "mosaic".to_string(),
                    reference_cid_b64: None,
                    perceptual_hash: None,
                    hamming_radius: 0,
                    embedding_digest: Some([0x42; 32]),
                    notes: Some("embedding match".to_string()),
                },
            ],
        }],
    }
}

fn moderation_screening_input_fixture(
    subject: &str,
    verdict: ModerationScreeningVerdict,
) -> ModerationScreeningInput {
    ModerationScreeningInput {
        subject: subject.to_string(),
        subject_digest: [0xA1; 32],
        manifest_id: [0x12; 16],
        runner_hash: [0x34; 32],
        combined_score_bps: match verdict {
            ModerationScreeningVerdict::Pass => 1_000,
            ModerationScreeningVerdict::Warn => 3_000,
            ModerationScreeningVerdict::Quarantine => 6_500,
            ModerationScreeningVerdict::Escalate => 8_700,
            ModerationScreeningVerdict::Block => 9_900,
        },
        verdict,
        screened_at_unix: 1_800_000_050,
        evidence_digest: Some([0xE1; 32]),
        policy_digest: Some([0xC1; 32]),
        notes: Some("local screening fixture".to_string()),
    }
}

fn moderation_quarantine_review_input(quarantine_id: [u8; 16]) -> ModerationQuarantineReviewInput {
    ModerationQuarantineReviewInput {
        quarantine_id,
        reviewed_by: "operator@moderation".to_string(),
        reviewed_at_unix: 1_800_000_060,
        notes: Some("reviewed locally".to_string()),
    }
}

fn moderation_quarantine_release_input(
    quarantine_id: [u8; 16],
) -> ModerationQuarantineReleaseInput {
    ModerationQuarantineReleaseInput {
        quarantine_id,
        release_authority: "release-authority@moderation".to_string(),
        released_at_unix: 1_800_000_070,
        notes: Some("released locally".to_string()),
    }
}

fn moderation_evidence_viewer_session_input(
    quarantine_id: [u8; 16],
    issued_at_unix_ms: u64,
    expires_at_unix_ms: u64,
) -> ModerationEvidenceViewerSessionInput {
    ModerationEvidenceViewerSessionInput {
        quarantine_id,
        requested_by: "operator@moderation".to_string(),
        viewer_account: "juror-1@moderation".to_string(),
        viewer_role: "juror".to_string(),
        purpose: "appeal evidence review".to_string(),
        attestation_digest: [0xA7; 32],
        watermark_metadata_digest: [0xB7; 32],
        session_nonce_digest: [0xC7; 32],
        issued_at_unix_ms,
        expires_at_unix_ms,
        legal_hold_id: Some("legal-hold-2026-07".to_string()),
        notes: Some("payload-free viewer session".to_string()),
        raw_evidence_included: false,
        signed_url_included: false,
        session_token_included: false,
        watermark_secret_included: false,
    }
}

fn moderation_evidence_viewer_access_input(
    session_id: [u8; 16],
    kind: ModerationEvidenceViewerAccessKind,
    event_at_unix_ms: u64,
) -> ModerationEvidenceViewerAccessInput {
    ModerationEvidenceViewerAccessInput {
        session_id,
        kind,
        actor_account: "juror-1@moderation".to_string(),
        event_at_unix_ms,
        request_digest: [0xD7; 32],
        event_metadata_digest: Some([0xE7; 32]),
        notes: Some("payload-free viewer access".to_string()),
        raw_evidence_included: false,
        signed_url_included: false,
        session_token_included: false,
        response_body_included: false,
    }
}

fn moderation_evidence_viewer_audit_report_input(
    window_start_unix: u64,
    window_end_unix: u64,
    generated_at_unix: u64,
) -> ModerationEvidenceViewerAuditReportInput {
    ModerationEvidenceViewerAuditReportInput {
        report_scope: "local-daily".to_string(),
        window_start_unix,
        window_end_unix,
        generated_at_unix,
        policy_digest: Some([0xF7; 32]),
        raw_evidence_included: false,
        raw_access_logs_included: false,
        viewer_accounts_included: false,
        signed_urls_included: false,
        session_tokens_included: false,
        response_bodies_included: false,
    }
}

fn record_test_quarantine(handle: &NodeHandle, subject: &str, payload: &[u8]) -> [u8; 16] {
    let mut screening =
        moderation_screening_input_fixture(subject, ModerationScreeningVerdict::Quarantine);
    screening.subject_digest = *blake3::hash(payload).as_bytes();
    handle
        .record_moderation_screening_result(screening)
        .expect("record quarantine result")
        .quarantine
        .expect("quarantine record")
        .quarantine_id
}

fn store_test_quarantine_object(
    handle: &NodeHandle,
    quarantine_id: [u8; 16],
    payload: Vec<u8>,
    captured_at_unix: u64,
    content_type: Option<&str>,
) -> Result<ModerationQuarantineObjectRecord, ModerationQuarantineObjectError> {
    handle.store_moderation_quarantine_object(ModerationQuarantineObjectInput {
        quarantine_id,
        payload,
        captured_at_unix,
        content_type: content_type.map(str::to_owned),
        notes: None,
    })
}

fn seed_moderation_evidence_viewer_activity(
    handle: &NodeHandle,
    subject: &str,
    payload: &[u8],
    issued_at_unix_ms: u64,
    expires_at_unix_ms: u64,
    access_events: &[(ModerationEvidenceViewerAccessKind, u64)],
) -> ModerationEvidenceViewerSessionRecord {
    let quarantine_id = record_test_quarantine(handle, subject, payload);
    store_test_quarantine_object(
        handle,
        quarantine_id,
        payload.to_vec(),
        issued_at_unix_ms / 1_000,
        None,
    )
    .expect("store quarantine object");
    let session = handle
        .create_moderation_evidence_viewer_session(moderation_evidence_viewer_session_input(
            quarantine_id,
            issued_at_unix_ms,
            expires_at_unix_ms,
        ))
        .expect("create viewer session");
    for (idx, (kind, event_at_unix_ms)) in access_events.iter().copied().enumerate() {
        let mut input =
            moderation_evidence_viewer_access_input(session.session_id, kind, event_at_unix_ms);
        input.request_digest = [0xD7_u8.wrapping_add(idx as u8); 32];
        input.event_metadata_digest = Some([0xE7_u8.wrapping_add(idx as u8); 32]);
        handle
            .record_moderation_evidence_viewer_access(input)
            .expect("record viewer access");
    }
    session
}

fn reputation_provider_input_fixture() -> ReputationProviderInputV1 {
    let metrics = ReputationProviderMetricsV1 {
        version: REPUTATION_PROVIDER_METRICS_VERSION_V1,
        por_success_bps: 9_800,
        pdp_success_bps: 9_700,
        potr_success_bps: 9_600,
        latency_health_bps: 9_000,
        dispute_rate_bps: 100,
        token_violation_rate_bps: 50,
        repair_breach_rate_bps: 0,
    };
    ReputationProviderInputV1 {
        version: REPUTATION_PROVIDER_INPUT_VERSION_V1,
        provider_id: "provider-a".to_string(),
        metrics,
        reserve_stage: ReputationReserveStageV1::Active,
        previous_score_bps: None,
        active_dispute: false,
        slashing_event: false,
    }
}

fn signed_reputation_snapshot_fixture_with(
    snapshot_id: [u8; 16],
    generated_at_unix: u64,
    previous_snapshot_id: Option<[u8; 16]>,
) -> SignedReputationSnapshotV1 {
    signed_reputation_snapshot_fixture_for_policy(
        &reputation_trust_policy_fixture(),
        snapshot_id,
        generated_at_unix,
        previous_snapshot_id,
    )
}

fn signed_reputation_snapshot_fixture_for_policy(
    policy: &ReputationSnapshotTrustPolicyV1,
    snapshot_id: [u8; 16],
    generated_at_unix: u64,
    previous_snapshot_id: Option<[u8; 16]>,
) -> SignedReputationSnapshotV1 {
    let input = reputation_provider_input_fixture();
    let scoring_evidence = ReputationScoringEvidenceV1 {
        version: REPUTATION_SCORING_EVIDENCE_VERSION_V1,
        provider_inputs: vec![input.clone()],
        trust_edges: Vec::new(),
    };
    let snapshot = build_reputation_snapshot(
        snapshot_id,
        generated_at_unix,
        ReputationWeightsV1::default(),
        &[input],
        previous_snapshot_id,
    )
    .expect("reputation snapshot fixture");
    let mut envelope = SignedReputationSnapshotV1 {
        version: SIGNED_REPUTATION_SNAPSHOT_VERSION_V1,
        policy_digest: policy.canonical_digest().expect("reputation policy digest"),
        snapshot,
        scoring_evidence_digest: scoring_evidence
            .canonical_digest()
            .expect("reputation evidence digest"),
        scoring_evidence,
        signatures: Vec::new(),
    };
    let signing_key = reputation_signing_key();
    let signature = IrohaSignature::try_new(
        signing_key.private_key(),
        &envelope
            .signing_digest()
            .expect("reputation signing digest"),
    )
    .expect("sign reputation snapshot");
    envelope.signatures.push(ReputationSnapshotSignatureV1 {
        signer_id: "council-1".to_owned(),
        signature: signature
            .payload()
            .try_into()
            .expect("Ed25519 signature is fixed-width"),
    });
    envelope
}

fn signed_reputation_snapshot_fixture() -> SignedReputationSnapshotV1 {
    signed_reputation_snapshot_fixture_with([0x42; 16], unix_now_secs(), None)
}

fn transparency_ledger_publication_fixture() -> ModerationLedgerCyclePublicationV1 {
    use iroha_data_model::sorafs::transparency::{
        MODERATION_LEDGER_ENTRY_VERSION_V1, ModerationLedgerEntryKindV1, ModerationLedgerEntryV1,
        ModerationLedgerMetadataV1,
    };

    let cycle_id = *b"cycle-2026-wk-02";
    let entries = [
        ModerationLedgerEntryV1 {
            version: MODERATION_LEDGER_ENTRY_VERSION_V1,
            cycle_id,
            entry_id: [0x22; 16],
            sequence: 2,
            occurred_at_unix: 1_800_000_020,
            kind: ModerationLedgerEntryKindV1::GarEnforcementReceipt,
            subject: "gar-receipt-22".to_string(),
            subject_digest: [0x22; 32],
            payload_digest: [0x23; 32],
            summary_digest: [0x24; 32],
            policy_digest: Some([0x25; 32]),
            evidence_uris: vec!["sora://transparency/22".to_string()],
            metadata: vec![ModerationLedgerMetadataV1 {
                key: "source".to_string(),
                value: "gar".to_string(),
            }],
        },
        ModerationLedgerEntryV1 {
            version: MODERATION_LEDGER_ENTRY_VERSION_V1,
            cycle_id,
            entry_id: [0x11; 16],
            sequence: 1,
            occurred_at_unix: 1_800_000_010,
            kind: ModerationLedgerEntryKindV1::AppealOutcome,
            subject: "appeal-case-11".to_string(),
            subject_digest: [0x11; 32],
            payload_digest: [0x12; 32],
            summary_digest: [0x13; 32],
            policy_digest: Some([0x14; 32]),
            evidence_uris: vec!["sora://transparency/11".to_string()],
            metadata: vec![ModerationLedgerMetadataV1 {
                key: "source".to_string(),
                value: "appeal".to_string(),
            }],
        },
    ];
    ModerationLedgerCyclePublicationV1::from_entries(
        cycle_id,
        1_800_000_000,
        1_800_604_800,
        1_800_604_801,
        None,
        &entries,
    )
    .expect("transparency ledger publication fixture")
}

fn privacy_aggregate_fixture(aggregate_id: &str, seed: u8) -> ModerationPrivacyAggregateV1 {
    use iroha_data_model::sorafs::transparency::{
        MODERATION_PRIVACY_AGGREGATE_VERSION_V1, MODERATION_PRIVACY_PARAMETERS_VERSION_V1,
        ModerationLedgerMetadataV1, ModerationPrivacyAggregateMetricV1, ModerationPrivacyModeV1,
        ModerationPrivacyNoiseSourceV1, ModerationPrivacyParametersV1,
        ModerationPrivacyThresholdPrfCommitmentV1,
    };

    ModerationPrivacyAggregateV1 {
        version: MODERATION_PRIVACY_AGGREGATE_VERSION_V1,
        aggregate_id: aggregate_id.to_string(),
        window_start_unix: 1_800_000_000,
        window_end_unix: 1_800_604_800,
        generated_at_unix: 1_800_604_800,
        population_label: format!("{aggregate_id}-population"),
        population_digest: [seed; 32],
        privacy: ModerationPrivacyParametersV1 {
            version: MODERATION_PRIVACY_PARAMETERS_VERSION_V1,
            mode: ModerationPrivacyModeV1::DifferentialPrivacyWithSuppression,
            epsilon_numerator: Some(4),
            epsilon_denominator: Some(5),
            delta_ppb: Some(0),
            per_subject_metric_cap: Some(1),
            suppression_threshold: Some(25),
        },
        noise_source: ModerationPrivacyNoiseSourceV1::ThresholdPrf(
            ModerationPrivacyThresholdPrfCommitmentV1 {
                commitment: [0xCC; 32],
            },
        ),
        metrics: vec![
            ModerationPrivacyAggregateMetricV1 {
                key: "appeals_upheld".to_string(),
                value: u64::from(seed),
                unit: "count".to_string(),
            },
            ModerationPrivacyAggregateMetricV1 {
                key: "moderation_actions".to_string(),
                value: u64::from(seed) + 10,
                unit: "count".to_string(),
            },
        ],
        policy_digest: [0xC0; 32],
        metadata: vec![ModerationLedgerMetadataV1 {
            key: "publisher".to_string(),
            value: "sfm4c".to_string(),
        }],
    }
}

fn privacy_source_event(
    event_id: &str,
    population_label: &str,
    seed: u8,
    occurred_at_unix: u64,
) -> PrivacyAggregateSourceEvent {
    PrivacyAggregateSourceEvent {
        event_id: event_id.to_string(),
        occurred_at_unix,
        population_label: population_label.to_string(),
        population_digest: [seed; 32],
        subject_digest: *blake3::hash(event_id.as_bytes()).as_bytes(),
        metrics: vec![
            PrivacyAggregateSourceMetric {
                key: "appeals_upheld".to_string(),
                value: 1,
                unit: "count".to_string(),
            },
            PrivacyAggregateSourceMetric {
                key: "moderation_actions".to_string(),
                value: 3,
                unit: "count".to_string(),
            },
        ],
        policy_digest: [0xC0; 32],
    }
}

fn record_privacy_source_events(handle: &NodeHandle, events: &[PrivacyAggregateSourceEvent]) {
    for event in events {
        handle
            .record_privacy_aggregate_source_event(event.clone())
            .expect("record source event");
    }
}

fn transparency_ledger_source_entry(
    event_id: &str,
    occurred_at_unix: u64,
    kind: iroha_data_model::sorafs::transparency::ModerationLedgerEntryKindV1,
    subject: &str,
    seed: u8,
) -> TransparencyLedgerSourceEntry {
    TransparencyLedgerSourceEntry {
        event_id: event_id.to_string(),
        occurred_at_unix,
        kind,
        subject: subject.to_string(),
        subject_digest: [seed; 32],
        payload_digest: [seed.wrapping_add(1); 32],
        summary_digest: [seed.wrapping_add(2); 32],
        policy_digest: Some([seed.wrapping_add(3); 32]),
        evidence_uris: vec![format!("sora://transparency/{event_id}")],
        metadata: vec![
            ModerationLedgerMetadataV1 {
                key: "pipeline".to_string(),
                value: "sfm4c".to_string(),
            },
            ModerationLedgerMetadataV1 {
                key: "source".to_string(),
                value: "unit-test".to_string(),
            },
        ],
    }
}

fn gar_enforcement_receipt_fixture(
    action: iroha_data_model::sorafs::gar::GarEnforcementActionV1,
) -> GarEnforcementReceiptV1 {
    GarEnforcementReceiptV1 {
        receipt_id: *b"gar-receipt-0001",
        gar_name: "docs.sora".to_string(),
        canonical_host: "docs.gateway.sora.net".to_string(),
        action,
        triggered_at_unix: 1_800_000_010,
        expires_at_unix: Some(1_800_086_410),
        policy_version: Some("2026-q2".to_string()),
        policy_digest: Some([0xAB; 32]),
        operator: iroha_data_model::account::AccountId::parse_encoded(
            "sorauﾛ1NﾗhBUd2BﾂｦﾄiﾔﾆﾂﾇKSﾃaﾘﾒﾓQﾗrﾒoﾘﾅnｳﾘbQｳQJﾆLJ5HSE",
        )
        .map(iroha_data_model::account::ParsedAccountId::into_account_id)
        .expect("account id"),
        reason: "Guardian freeze window".to_string(),
        notes: Some("Escalated during SFM-4c drill".to_string()),
        evidence_uris: vec!["sora://gar/receipts/docs/0001".to_string()],
        labels: vec!["guardian-freeze".to_string(), "sfm4c".to_string()],
    }
}

fn privacy_aggregate_cycle_config() -> PrivacyAggregateCycleConfig {
    use iroha_data_model::sorafs::transparency::{
        MODERATION_PRIVACY_PARAMETERS_VERSION_V1, ModerationLedgerMetadataV1,
        ModerationPrivacyModeV1, ModerationPrivacyParametersV1,
    };

    PrivacyAggregateCycleConfig {
        query_id: [0xB0; 32],
        first_cycle_start_unix: 100,
        cycle_seconds: 100,
        aggregate_id_prefix: "sfm4c-weekly".to_string(),
        populations: vec![
            PrivacyAggregatePopulationV1 {
                label: "jurisdiction-a".to_string(),
                digest: [0xA0; 32],
            },
            PrivacyAggregatePopulationV1 {
                label: "jurisdiction-b".to_string(),
                digest: [0xB0; 32],
            },
        ],
        metrics: vec![
            PrivacyAggregateMetricSchemaV1 {
                key: "appeals_upheld".to_string(),
                unit: "count".to_string(),
            },
            PrivacyAggregateMetricSchemaV1 {
                key: "moderation_actions".to_string(),
                unit: "count".to_string(),
            },
        ],
        privacy: ModerationPrivacyParametersV1 {
            version: MODERATION_PRIVACY_PARAMETERS_VERSION_V1,
            mode: ModerationPrivacyModeV1::DifferentialPrivacyWithSuppression,
            epsilon_numerator: Some(4),
            epsilon_denominator: Some(5),
            delta_ppb: Some(0),
            per_subject_metric_cap: Some(1),
            suppression_threshold: Some(2),
        },
        policy_digest: [0xC0; 32],
        metadata: vec![ModerationLedgerMetadataV1 {
            key: "publisher".to_string(),
            value: "sfm4c-worker".to_string(),
        }],
    }
}

fn privacy_aggregate_schedule_config() -> PrivacyAggregateScheduleConfig {
    PrivacyAggregateScheduleConfig {
        first_cycle_start_unix: 100,
        cycle_seconds: 100,
        publish_delay_seconds: 10,
    }
}

fn privacy_cycle_prf_input(
    config: &PrivacyAggregateCycleConfig,
    cycle_start_unix: u64,
    cycle_end_unix: u64,
    due_at_unix: u64,
    output: [u8; 32],
) -> PrivacyCyclePrfInputV1 {
    let request = PrivacyCyclePrfRequestV1::new(
        config.query_id,
        config.policy_digest,
        privacy_population_inventory_digest(&config.populations),
        privacy_metric_schema_digest(&config.metrics),
        PrivacyAggregateCycleWindow {
            cycle_start_unix,
            cycle_end_unix,
            due_at_unix,
        },
    )
    .expect("test privacy PRF request");
    PrivacyCyclePrfInputV1::new(
        request,
        PrivacyCyclePrfOutputV1::new(output).expect("test privacy PRF input"),
    )
}

fn privacy_composition_budget_policy() -> PrivacyCompositionBudgetPolicyV1 {
    PrivacyCompositionBudgetPolicyV1 {
        budget_id: [0xB0; 32],
        epsilon_limit_numerator: 80,
        epsilon_limit_denominator: 1,
        max_publications: 100,
    }
}

fn privacy_aggregate_policy_config() -> config::PrivacyAggregatePolicyConfig {
    privacy_aggregate_policy_config_for_cycle(privacy_aggregate_cycle_config())
}

fn privacy_aggregate_policy_config_for_cycle(
    mut cycle: PrivacyAggregateCycleConfig,
) -> config::PrivacyAggregatePolicyConfig {
    // Runtime publication metadata is valid on generated records, but it
    // is intentionally excluded from the governed policy projection.
    cycle.metadata.clear();
    config::PrivacyAggregatePolicyConfig::new(cycle, privacy_composition_budget_policy())
        .expect("test privacy aggregate policy")
}

fn privacy_aggregate_storage_config(root: &Path) -> StorageConfig {
    with_test_signed_governance_config(
        StorageConfig::builder()
            .enabled(true)
            .provider_id(Some(ProviderId::new([0x91; 32])))
            .data_dir(root.join("storage"))
            .privacy_aggregate_schedule(Some(privacy_aggregate_schedule_config()))
            .privacy_aggregate_policy(Some(privacy_aggregate_policy_config()))
            .privacy_cycle_prf_provider_binding(Some(test_privacy_cycle_prf_provider_binding()))
            .privacy_release_anchor_provider_binding(Some(test_privacy_release_anchor_binding()))
            .privacy_leader_lease_provider_binding(Some(test_transparency_leader_lease_binding()))
            .privacy_fenced_publisher_binding(Some(test_fenced_transparency_provider_binding())),
        root,
    )
    .build()
}

fn privacy_aggregate_storage_config_with_temp_dir() -> (StorageConfig, TempDir) {
    let (temp_dir, root) = canonical_temp_dir();
    (privacy_aggregate_storage_config(&root), temp_dir)
}

fn appeal_finance_report_fixture() -> SoraFsAppealFinanceReportV1 {
    SoraFsAppealFinanceReportV1 {
        version: SORAFS_APPEAL_FINANCE_REPORT_VERSION_V1,
        report_id: [0x42; 16],
        case_id: "case-42".to_string(),
        round_id: Some("round-1".to_string()),
        generated_at_unix_ms: 1_800_000_031_000,
        appeal_finance_config_version: "baseline-v1".to_string(),
        evidence_bundle_digest: Some([0xA7; 32]),
        outcome: SoraFsAppealFinanceOutcomeV1::Overturn,
        deposit_xor: xor("420"),
        refund: SoraFsAppealFinanceAccountFlowV1 {
            account_id: "refund-account".to_string(),
            amount_xor: xor("420"),
        },
        treasury: SoraFsAppealFinanceAccountFlowV1 {
            account_id: "treasury-account".to_string(),
            amount_xor: xor("50"),
        },
        held: SoraFsAppealFinanceAccountFlowV1 {
            account_id: "escrow-account".to_string(),
            amount_xor: xor("0"),
        },
        panel_size: 3,
        panel_reward_total_xor: xor("85"),
        rewards_paid_total_xor: xor("60"),
        rewards_forfeited_treasury_xor: xor("25"),
        juror_payouts: vec![
            SoraFsAppealFinanceJurorPayoutV1 {
                juror_id: "juror-a".to_string(),
                stipend_xor: xor("25"),
                bonus_xor: xor("5"),
                total_xor: xor("30"),
            },
            SoraFsAppealFinanceJurorPayoutV1 {
                juror_id: "juror-b".to_string(),
                stipend_xor: xor("25"),
                bonus_xor: xor("5"),
                total_xor: xor("30"),
            },
        ],
        no_show_juror_ids: vec!["juror-c".to_string()],
    }
}

fn proof_token_issuance_fixture() -> ProofTokenIssuanceV1 {
    ProofTokenIssuanceV1 {
        version: iroha_data_model::sorafs::transparency::PROOF_TOKEN_ISSUANCE_VERSION_V1,
        token_id: [0x61; 16],
        issued_at_unix: 1_800_000_030,
        expires_at_unix: Some(1_800_086_430),
        moderation_action_code: 2,
        signer_key: [0x62; 32],
        token_blake3: [0x63; 32],
        blinded_digest: [0x64; 32],
        entry_ids: vec!["denylist/global".to_string(), "gar/policy/42".to_string()],
        evidence_digest: Some([0x65; 32]),
        policy_digest: Some([0x66; 32]),
        metadata: vec![
            iroha_data_model::sorafs::transparency::ModerationLedgerMetadataV1 {
                key: "issuer".to_string(),
                value: "gateway-a".to_string(),
            },
        ],
    }
}

const VALID_PROOF_TOKEN_SIGNER_HEX: &str =
    "f4bfda67d38a409557e4a910dbdf0a862ee5aa6cf6c2284aa38b0b82c4f16532";
const VALID_PROOF_TOKEN_B64: &str = "U0ZHVAEBAgAAAABrSdIeAAAAAGtLI55hYWFhYWFhYWFhYWFhYWFhAAIAD2RlbnlsaXN0L2dsb2JhbAANZ2FyL3BvbGljeS80MmRkZGRkZGRkZGRkZGRkZGRkZGRkZGRkZGRkZGRkZGRkAEDHmshANx2cvkpmh1mCkrE94PJ6hL0A0qX4vQ-T3rWyTUKZG6uGoYM2sXbL36cYTahpsgcQ35z4R9bb1owinokB";

fn proof_token_signer_key_fixture() -> [u8; 32] {
    hex::decode(VALID_PROOF_TOKEN_SIGNER_HEX)
        .expect("valid proof-token signer hex")
        .try_into()
        .expect("proof-token signer key length")
}

fn appeal_finance_weekly_rollup_fixture() -> SoraFsAppealFinanceWeeklyRollupV1 {
    let report = appeal_finance_report_fixture();
    SoraFsAppealFinanceWeeklyRollupV1::from_reports(
        PorReportIsoWeek {
            year: 2026,
            week: 26,
        },
        1_800_000_100_000,
        &[report],
    )
    .expect("appeal finance weekly rollup fixture")
}

fn por_challenge_publication_fixture() -> PorChallengePublicationV1 {
    PorChallengePublicationV1::try_new(por_sample_challenge(), 0)
        .expect("PoR challenge publication fixture")
}

fn por_weekly_report_fixture() -> PorWeeklyReportV1 {
    let report = PorWeeklyReportV1 {
        version: sorafs_manifest::por::POR_WEEKLY_REPORT_VERSION_V1,
        cycle: PorReportIsoWeek {
            year: 2026,
            week: 30,
        },
        generated_at: 1_800_604_800,
        challenges_total: 2,
        challenges_verified: 1,
        challenges_failed: 1,
        forced_challenges: 0,
        repairs_enqueued: 1,
        repairs_completed: 1,
        mean_latency_ms: Some(80),
        p95_latency_ms: Some(130),
        slashing_events: Vec::new(),
        providers_missing_vrf: Vec::new(),
        top_offenders: Vec::new(),
        notes: None,
    };
    report.validate().expect("PoR weekly report fixture");
    report
}

fn appeal_finance_settlement_receipt_fixture() -> SoraFsAppealFinanceSettlementReceiptV1 {
    SoraFsAppealFinanceSettlementReceiptV1 {
        version: SORAFS_APPEAL_FINANCE_SETTLEMENT_RECEIPT_VERSION_V1,
        receipt_id: [0x52; 16],
        case_id: "case-42".to_string(),
        round_id: Some("round-1".to_string()),
        generated_at_unix_ms: 1_800_000_032_000,
        finalized_block_height: 42,
        finalized_block_hash: [0x43; 32],
        appeal_finance_config_version: "baseline-v1".to_string(),
        appeal_finance_policy_digest: [0x44; 32],
        outcome: SoraFsAppealFinanceOutcomeV1::Frivolous,
        escrow_id_hex: "11".repeat(32),
        payer_account: "payer-account".to_string(),
        destination_account: "escrow-account".to_string(),
        release_authority_account: Some("release-authority".to_string()),
        submitted_step: "drawdown_non_refund".to_string(),
        required_authority: "release-authority".to_string(),
        amount_xor: xor("420"),
        tx_hash_hex: "22".repeat(32),
        reconciliation_digest_hex: "33".repeat(32),
        reconciliation_status: "settled".to_string(),
        observed_lifecycle_status: "drawn_down".to_string(),
        observed_remaining_xor: xor("0"),
        deposit_xor: xor("420"),
        refund_xor: xor("0"),
        treasury_xor: xor("210"),
        held_xor: xor("210"),
        panel_size: 7,
        configured_signer_count: 1,
    }
}

#[test]
fn moderation_model_registry_admits_repro_manifest_and_rejects_conflict() {
    let (_dir, handle) = node_with_temp_storage();
    let manifest = moderation_repro_manifest_fixture(0x10, 0x30);
    let expected_manifest_digest = manifest.body.manifest_digest;

    let record = handle
        .admit_moderation_repro_manifest(manifest.clone())
        .expect("admit repro manifest");
    assert_eq!(record.manifest_id, [0x10; 16]);
    assert_eq!(record.manifest_digest, expected_manifest_digest);
    assert_eq!(record.runner_hash, [0x30; 32]);
    assert_eq!(record.model_count, 1);
    assert_eq!(record.signer_count, 1);

    let repeated = handle
        .admit_moderation_repro_manifest(manifest)
        .expect("re-admit matching repro manifest");
    assert_eq!(repeated, record);

    let err = handle
        .admit_moderation_repro_manifest(moderation_repro_manifest_fixture(0x10, 0x31))
        .expect_err("conflicting manifest id rejected");
    assert!(matches!(
        err,
        ModerationModelRegistryError::ConflictingReproManifest { .. }
    ));

    let snapshot = handle
        .export_moderation_model_registry_snapshot()
        .expect("export moderation model registry snapshot");
    assert_eq!(snapshot.reproducibility_manifests, vec![record]);
    assert!(snapshot.adversarial_corpora.is_empty());
}

#[test]
fn moderation_model_registry_admits_corpus_manifest_snapshot() {
    let (_dir, handle) = node_with_temp_storage();
    let manifest = adversarial_corpus_manifest_fixture();
    let expected_digest =
        *blake3::hash(&to_bytes(&manifest).expect("encode corpus fixture")).as_bytes();

    let record = handle
        .admit_moderation_corpus_manifest(manifest.clone())
        .expect("admit corpus manifest");
    assert_eq!(record.corpus_digest, expected_digest);
    assert_eq!(record.cohort_label.as_deref(), Some("sfm4a-2026-q1"));
    assert_eq!(record.family_count, 1);
    assert_eq!(record.variant_count, 2);

    let repeated = handle
        .admit_moderation_corpus_manifest(manifest)
        .expect("re-admit matching corpus manifest");
    assert_eq!(repeated, record);

    let snapshot = handle
        .export_moderation_model_registry_snapshot()
        .expect("export moderation model registry snapshot");
    assert!(snapshot.reproducibility_manifests.is_empty());
    assert_eq!(snapshot.adversarial_corpora, vec![record]);
}

#[test]
fn moderation_model_registry_checkpoint_persists_and_reloads_snapshot() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let source = NodeHandle::new(cfg.clone());
    let repro_record = source
        .admit_moderation_repro_manifest(moderation_repro_manifest_fixture(0x12, 0x32))
        .expect("admit repro manifest");
    let corpus_record = source
        .admit_moderation_corpus_manifest(adversarial_corpus_manifest_fixture())
        .expect("admit corpus manifest");

    let checkpoint_path = moderation_model_registry_checkpoint_path(cfg.data_dir());
    let checkpoint_bytes = fs::read(&checkpoint_path).expect("read registry checkpoint");
    let checkpoint: ModerationModelRegistrySnapshot =
        norito::decode_from_bytes(&checkpoint_bytes).expect("decode registry checkpoint");
    assert_eq!(
        checkpoint.reproducibility_manifests,
        vec![repro_record.clone()]
    );
    assert_eq!(checkpoint.adversarial_corpora, vec![corpus_record.clone()]);

    drop(source);
    let restored = NodeHandle::new(cfg);
    let restored_snapshot = restored
        .export_moderation_model_registry_snapshot()
        .expect("export restored registry snapshot");
    assert_eq!(
        restored_snapshot,
        ModerationModelRegistrySnapshot {
            reproducibility_manifests: vec![repro_record],
            adversarial_corpora: vec![corpus_record],
        }
    );
}

#[test]
fn moderation_model_registry_restore_rejects_duplicate_records() {
    let cfg = StorageConfig::builder().enabled(false).build();
    let handle = NodeHandle::new(cfg);
    let record = ModerationReproRegistryRecord {
        manifest_id: [0x14; 16],
        manifest_digest: [0x24; 32],
        runner_hash: [0x34; 32],
        runtime_version: "sorafs-ai-runner 1.0.0".to_string(),
        issued_at_unix: 1_800_000_040,
        model_count: 1,
        signer_count: 1,
    };
    let err = handle
        .restore_moderation_model_registry_snapshot(ModerationModelRegistrySnapshot {
            reproducibility_manifests: vec![record.clone(), record],
            adversarial_corpora: Vec::new(),
        })
        .expect_err("duplicate manifest ids rejected");
    assert!(matches!(
        err,
        ModerationModelRegistryError::InvalidRegistrySnapshot { .. }
    ));
    assert_eq!(
        handle
            .export_moderation_model_registry_snapshot()
            .expect("export unchanged model registry snapshot"),
        ModerationModelRegistrySnapshot::default()
    );
}

#[test]
fn moderation_screening_records_deterministic_quarantine_queue() {
    let cfg = StorageConfig::builder().enabled(false).build();
    let handle = NodeHandle::new(cfg);
    let input = moderation_screening_input_fixture(
        "cid:bafy-screening",
        ModerationScreeningVerdict::Quarantine,
    );

    let outcome = handle
        .record_moderation_screening_result(input.clone())
        .expect("record screening result");
    assert_eq!(outcome.record.subject, "cid:bafy-screening");
    assert_eq!(
        outcome.record.verdict,
        ModerationScreeningVerdict::Quarantine
    );
    assert_eq!(outcome.record.combined_score_bps, 6_500);
    assert_eq!(
        &outcome.record.record_digest[..16],
        outcome.record.record_id
    );
    let quarantine = outcome.quarantine.expect("quarantine record");
    assert_eq!(quarantine.screening_record_id, outcome.record.record_id);
    assert_eq!(quarantine.subject_digest, outcome.record.subject_digest);
    assert_eq!(quarantine.verdict, ModerationScreeningVerdict::Quarantine);
    assert_eq!(quarantine.state, ModerationQuarantineState::PendingReview);
    assert!(quarantine.reviewed_at_unix.is_none());
    assert!(quarantine.released_at_unix.is_none());

    let repeated = handle
        .record_moderation_screening_result(input)
        .expect("idempotent screening result");
    assert_eq!(repeated.record, outcome.record);
    assert_eq!(repeated.quarantine, Some(quarantine.clone()));

    let snapshot = handle
        .export_moderation_screening_snapshot()
        .expect("export moderation screening snapshot");
    assert_eq!(snapshot.screening_records, vec![outcome.record]);
    assert_eq!(snapshot.quarantine_records, vec![quarantine]);
}

#[test]
fn moderation_screening_pass_does_not_create_quarantine_record() {
    let cfg = StorageConfig::builder().enabled(false).build();
    let handle = NodeHandle::new(cfg);

    let outcome = handle
        .record_moderation_screening_result(moderation_screening_input_fixture(
            "cid:bafy-pass",
            ModerationScreeningVerdict::Pass,
        ))
        .expect("record pass result");
    assert!(outcome.quarantine.is_none());
    let snapshot = handle
        .export_moderation_screening_snapshot()
        .expect("export moderation screening snapshot");
    assert_eq!(snapshot.screening_records, vec![outcome.record]);
    assert!(snapshot.quarantine_records.is_empty());
}

#[test]
fn moderation_screening_checkpoint_persists_and_reloads_snapshot() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let source = NodeHandle::new(cfg.clone());
    let quarantine_outcome = source
        .record_moderation_screening_result(moderation_screening_input_fixture(
            "cid:bafy-quarantine",
            ModerationScreeningVerdict::Quarantine,
        ))
        .expect("record quarantine result");
    let pass_outcome = source
        .record_moderation_screening_result(moderation_screening_input_fixture(
            "cid:bafy-pass",
            ModerationScreeningVerdict::Pass,
        ))
        .expect("record pass result");

    let checkpoint_path = moderation_screening_checkpoint_path(cfg.data_dir());
    let checkpoint_bytes = fs::read(&checkpoint_path).expect("read screening checkpoint");
    let checkpoint: ModerationScreeningSnapshot =
        norito::decode_from_bytes(&checkpoint_bytes).expect("decode screening checkpoint");
    assert_eq!(checkpoint.screening_records.len(), 2);
    assert_eq!(checkpoint.quarantine_records.len(), 1);

    drop(source);
    let restored = NodeHandle::new(cfg);
    let restored_snapshot = restored
        .export_moderation_screening_snapshot()
        .expect("export restored screening snapshot");
    let mut expected_records = vec![quarantine_outcome.record, pass_outcome.record];
    expected_records.sort_by_key(|record| record.record_id);
    assert_eq!(
        restored_snapshot,
        ModerationScreeningSnapshot {
            screening_records: expected_records,
            quarantine_records: vec![quarantine_outcome.quarantine.expect("quarantine")],
            authenticated_admissions: Vec::new(),
        }
    );
}

#[test]
fn moderation_quarantine_review_and_release_updates_checkpoint() {
    let (cfg, _dir) = storage_config_with_temp_dir();
    let source = NodeHandle::new(cfg.clone());
    let outcome = source
        .record_moderation_screening_result(moderation_screening_input_fixture(
            "cid:bafy-review-release",
            ModerationScreeningVerdict::Quarantine,
        ))
        .expect("record quarantine result");
    let quarantine_id = outcome
        .quarantine
        .as_ref()
        .expect("quarantine record")
        .quarantine_id;

    let reviewed = source
        .review_moderation_quarantine_record(moderation_quarantine_review_input(quarantine_id))
        .expect("review quarantine record");
    assert_eq!(reviewed.state, ModerationQuarantineState::Reviewed);
    assert_eq!(reviewed.reviewed_at_unix, Some(1_800_000_060));
    assert_eq!(reviewed.reviewed_by.as_deref(), Some("operator@moderation"));
    assert!(reviewed.released_at_unix.is_none());

    let released = source
        .release_moderation_quarantine_record(moderation_quarantine_release_input(quarantine_id))
        .expect("release quarantine record");
    assert_eq!(released.state, ModerationQuarantineState::Released);
    assert_eq!(released.reviewed_at_unix, Some(1_800_000_060));
    assert_eq!(released.released_at_unix, Some(1_800_000_070));
    assert_eq!(
        released.release_authority.as_deref(),
        Some("release-authority@moderation")
    );

    drop(source);
    let restored = NodeHandle::new(cfg);
    let snapshot = restored
        .export_moderation_screening_snapshot()
        .expect("export restored screening snapshot");
    assert_eq!(snapshot.screening_records, vec![outcome.record]);
    assert_eq!(snapshot.quarantine_records, vec![released]);
}

#[test]
fn moderation_quarantine_object_store_persists_encrypted_payload_and_reloads() {
    let (cfg, _dir) = storage_config_with_temp_dir_and_quarantine_key_provider();
    let payload = b"quarantine payload bytes retained for operator review".to_vec();
    let source = node_with_test_quarantine_key_wrapper(cfg.clone());
    let quarantine_id = record_test_quarantine(&source, "cid:bafy-object-store", &payload);

    let record = store_test_quarantine_object(
        &source,
        quarantine_id,
        payload.clone(),
        1_800_000_080,
        Some("application/octet-stream"),
    )
    .expect("store quarantine object");
    assert_eq!(record.payload_digest, *blake3::hash(&payload).as_bytes());
    assert_eq!(record.payload_len, payload.len() as u64);
    assert_eq!(record.notes, None);

    let envelope_path =
        moderation_quarantine_object_store_root(cfg.data_dir()).join(&record.envelope_path);
    let envelope_bytes = fs::read(&envelope_path).expect("read encrypted envelope");
    let envelope: crate::moderation::ModerationQuarantineObjectEnvelopeV1 =
        norito::decode_from_bytes(&envelope_bytes).expect("decode encrypted envelope");
    assert_eq!(envelope.wrapping_key_id, "kms:test/quarantine-v1");
    assert!(!envelope.wrapped_dek.is_empty());
    assert!(!envelope.chunks.is_empty());
    assert!(
        !moderation_quarantine_object_store_root(cfg.data_dir())
            .join("local-seal.key")
            .exists(),
        "runtime wrapping keys must never be persisted in the object store"
    );
    assert!(
        !envelope_bytes
            .windows(payload.len())
            .any(|window| window == payload.as_slice()),
        "encrypted object envelope must not contain plaintext payload bytes"
    );

    let decrypted = source
        .read_moderation_quarantine_object(quarantine_id)
        .expect("read quarantine object");
    assert_eq!(decrypted.record, record);
    assert_eq!(decrypted.payload, payload);
    let replay = source
        .store_moderation_quarantine_object(ModerationQuarantineObjectInput {
            quarantine_id,
            payload: decrypted.payload.clone(),
            captured_at_unix: 1_800_000_080,
            content_type: Some("application/octet-stream".to_owned()),
            notes: None,
        })
        .expect("idempotently replay quarantine object store");
    assert_eq!(replay, record);

    let index_path = moderation_quarantine_object_index_path(cfg.data_dir());
    let index_bytes = fs::read(&index_path).expect("read object index");
    let index: ModerationQuarantineObjectSnapshot =
        norito::decode_from_bytes(&index_bytes).expect("decode object index");
    assert_eq!(index.objects, vec![record.clone()]);

    drop(source);
    let restored = node_with_test_quarantine_key_wrapper(cfg);
    assert_eq!(
        restored
            .export_moderation_quarantine_object_snapshot()
            .expect("export restored object index")
            .objects,
        vec![record.clone()]
    );
    let restored_payload = restored
        .read_moderation_quarantine_object(quarantine_id)
        .expect("read restored object");
    assert_eq!(restored_payload.record, record);
    assert_eq!(restored_payload.payload, payload);
}

#[test]
fn moderation_quarantine_range_and_dek_rewrap_survive_restart() {
    let (cfg, _dir) = storage_config_with_temp_dir_and_quarantine_key_provider();
    let payload = (0..(crate::moderation::MODERATION_QUARANTINE_OBJECT_CHUNK_BYTES_V1 as usize
        + 8_192))
        .map(|index| (index % 251) as u8)
        .collect::<Vec<_>>();
    let old_wrapper: Arc<dyn ModerationQuarantineKeyWrapper> = Arc::new(
        TestQuarantineKeyWrapper::single("kms:test/quarantine-old", 0x31),
    );
    let source =
        NodeHandle::try_new_with_quarantine_key_wrapper(cfg.clone(), Arc::clone(&old_wrapper))
            .expect("initialise with old wrapping key");
    let quarantine_id = record_test_quarantine(&source, "cid:bafy-object-range-rewrap", &payload);
    let record = store_test_quarantine_object(
        &source,
        quarantine_id,
        payload.clone(),
        1_800_000_085,
        Some("application/octet-stream"),
    )
    .expect("store multi-chunk object");
    let range_start =
        u64::from(crate::moderation::MODERATION_QUARANTINE_OBJECT_CHUNK_BYTES_V1 - 1_024);
    let range_end = range_start + 4_096;
    let range = source
        .read_moderation_quarantine_object_range(quarantine_id, range_start, range_end)
        .expect("read authenticated cross-chunk range");
    assert_eq!(range.record, record);
    assert_eq!(range.start, range_start);
    assert_eq!(range.end, range_end);
    assert_eq!(
        range.payload,
        payload[range_start as usize..range_end as usize]
    );
    assert!(matches!(
        source
            .read_moderation_quarantine_object_range(
                quarantine_id,
                range_end,
                record.payload_len + 1,
            )
            .expect_err("out-of-bounds range rejected"),
        ModerationQuarantineObjectError::InvalidRange { .. }
    ));
    drop(source);

    let rotated_cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(cfg.data_dir().clone())
        .moderation_quarantine_key_provider(Some(test_quarantine_key_provider_config_for(
            TEST_ROTATED_QUARANTINE_KEY_PROVIDER_QUALIFICATION,
        )))
        .build();
    let rotated_wrapper: Arc<dyn ModerationQuarantineKeyWrapper> =
        Arc::new(TestQuarantineKeyWrapper::rotated(
            "kms:test/quarantine-old",
            0x31,
            "kms:test/quarantine-new",
            0x52,
        ));
    assert!(matches!(
        NodeHandle::try_new_with_quarantine_key_wrapper(cfg.clone(), Arc::clone(&rotated_wrapper),),
        Err(NodeInitError::ModerationQuarantineKeyWrapperInvalid { .. })
    ));
    let rotated = NodeHandle::try_new_with_quarantine_key_wrapper(
        rotated_cfg.clone(),
        Arc::clone(&rotated_wrapper),
    )
    .expect("restart with rotation-capable wrapper");
    let envelope_path =
        moderation_quarantine_object_store_root(cfg.data_dir()).join(&record.envelope_path);
    let before_bytes = fs::read(&envelope_path).expect("read pre-rotation envelope");
    let before: crate::moderation::ModerationQuarantineObjectEnvelopeV1 =
        norito::decode_from_bytes(&before_bytes).expect("decode pre-rotation envelope");
    assert_eq!(before.wrapping_key_id, "kms:test/quarantine-old");
    assert_eq!(
        rotated
            .rewrap_moderation_quarantine_object_dek(quarantine_id)
            .expect("rewrap object DEK"),
        record
    );
    let after_bytes = fs::read(&envelope_path).expect("read rewrapped envelope");
    let after: crate::moderation::ModerationQuarantineObjectEnvelopeV1 =
        norito::decode_from_bytes(&after_bytes).expect("decode rewrapped envelope");
    assert_ne!(after_bytes, before_bytes);
    assert_eq!(after.wrapping_key_id, "kms:test/quarantine-new");
    assert_eq!(after.object_id, before.object_id);
    assert_eq!(after.ciphertext_digest, before.ciphertext_digest);
    assert_eq!(after.chunks, before.chunks);
    assert_eq!(
        rotated
            .read_moderation_quarantine_object(quarantine_id)
            .expect("read rewrapped object")
            .payload,
        payload
    );
    drop(rotated);

    let new_only_wrapper: Arc<dyn ModerationQuarantineKeyWrapper> =
        Arc::new(TestQuarantineKeyWrapper::single_with_qualification(
            "kms:test/quarantine-new",
            0x52,
            TEST_ROTATED_QUARANTINE_KEY_PROVIDER_QUALIFICATION,
        ));
    let restored = NodeHandle::try_new_with_quarantine_key_wrapper(rotated_cfg, new_only_wrapper)
        .expect("restart using only the replacement key");
    assert_eq!(
        restored
            .read_moderation_quarantine_object(quarantine_id)
            .expect("read after rewrap restart")
            .payload,
        payload
    );
}

#[test]
fn moderation_quarantine_startup_recovers_canonical_unindexed_envelope() {
    let (cfg, _dir) = storage_config_with_temp_dir_and_quarantine_key_provider();
    let payload = b"crash between envelope rename and index commit".to_vec();
    let source = node_with_test_quarantine_key_wrapper(cfg.clone());
    let quarantine_id = record_test_quarantine(&source, "cid:bafy-object-crash-orphan", &payload);
    let record = store_test_quarantine_object(&source, quarantine_id, payload, 1_800_000_086, None)
        .expect("store quarantine object");
    let envelope_path =
        moderation_quarantine_object_store_root(cfg.data_dir()).join(&record.envelope_path);
    source
        .persist_moderation_quarantine_object_index_snapshot(
            &ModerationQuarantineObjectSnapshot::default(),
        )
        .expect("simulate index state before interrupted insertion");
    drop(source);

    let restored = node_with_test_quarantine_key_wrapper(cfg);
    assert!(
        restored
            .export_moderation_quarantine_object_snapshot()
            .expect("export moderation quarantine object snapshot")
            .objects
            .is_empty()
    );
    assert!(
        !envelope_path.exists(),
        "startup recovery must durably remove a canonical unindexed envelope"
    );
}

#[test]
fn moderation_quarantine_object_store_rejects_digest_mismatch() {
    let (cfg, _dir) = storage_config_with_temp_dir_and_quarantine_key_provider();
    let expected_payload = b"expected quarantined bytes".to_vec();
    let handle = node_with_test_quarantine_key_wrapper(cfg);
    let quarantine_id =
        record_test_quarantine(&handle, "cid:bafy-object-digest", &expected_payload);

    let err = store_test_quarantine_object(
        &handle,
        quarantine_id,
        b"different bytes".to_vec(),
        1_800_000_081,
        None,
    )
    .expect_err("digest mismatch rejected");
    assert!(matches!(
        err,
        ModerationQuarantineObjectError::DigestMismatch { .. }
    ));
    assert!(
        handle
            .export_moderation_quarantine_object_snapshot()
            .expect("export moderation quarantine object snapshot")
            .objects
            .is_empty()
    );
}

#[test]
fn moderation_quarantine_object_read_rejects_tampered_envelope() {
    let (cfg, _dir) = storage_config_with_temp_dir_and_quarantine_key_provider();
    let payload = b"tamper-detected quarantine payload".to_vec();
    let handle = node_with_test_quarantine_key_wrapper(cfg.clone());
    let quarantine_id = record_test_quarantine(&handle, "cid:bafy-object-tamper", &payload);
    let record = store_test_quarantine_object(&handle, quarantine_id, payload, 1_800_000_082, None)
        .expect("store quarantine object");
    let envelope_path =
        moderation_quarantine_object_store_root(cfg.data_dir()).join(&record.envelope_path);
    let envelope_bytes = fs::read(&envelope_path).expect("read envelope");
    let mut envelope: crate::moderation::ModerationQuarantineObjectEnvelopeV1 =
        norito::decode_from_bytes(&envelope_bytes).expect("decode envelope");
    envelope.chunks[0].ciphertext[0] ^= 0x01;
    let tampered_bytes = norito::to_bytes(&envelope).expect("encode tampered envelope");
    fs::write(&envelope_path, tampered_bytes).expect("write tampered envelope");

    let err = handle
        .read_moderation_quarantine_object(quarantine_id)
        .expect_err("tampered envelope rejected");
    assert!(matches!(
        err,
        ModerationQuarantineObjectError::AuthenticationFailed { .. }
    ));
}

#[test]
fn moderation_quarantine_store_rejects_authenticated_envelope_tampering_on_restart() {
    let (cfg, _dir) = storage_config_with_temp_dir_and_quarantine_key_provider();
    let payload = b"restart audit must authenticate every quarantine envelope".to_vec();
    let handle = node_with_test_quarantine_key_wrapper(cfg.clone());
    let quarantine_id = record_test_quarantine(&handle, "cid:bafy-object-restart-tamper", &payload);
    let record = store_test_quarantine_object(&handle, quarantine_id, payload, 1_800_000_083, None)
        .expect("store quarantine object");
    drop(handle);

    let envelope_path =
        moderation_quarantine_object_store_root(cfg.data_dir()).join(&record.envelope_path);
    let bytes = fs::read(&envelope_path).expect("read envelope");
    let mut envelope: crate::moderation::ModerationQuarantineObjectEnvelopeV1 =
        norito::decode_from_bytes(&bytes).expect("decode envelope");
    envelope.chunks[0].ciphertext[0] ^= 0x80;
    fs::write(
        &envelope_path,
        norito::to_bytes(&envelope).expect("encode canonical tampered envelope"),
    )
    .expect("write tampered envelope");

    assert!(matches!(
        NodeHandle::try_new_with_quarantine_key_wrapper(cfg, test_quarantine_key_wrapper()),
        Err(NodeInitError::Checkpoint {
            component: "moderation quarantine object envelope",
            ..
        })
    ));
}

#[test]
fn moderation_quarantine_store_requires_runtime_wrapper_and_rejects_unknown_orphans() {
    let (cfg, _dir) = storage_config_with_temp_dir_and_quarantine_key_provider();
    let payload = b"indexed quarantine object requires its runtime key wrapper".to_vec();
    let handle = node_with_test_quarantine_key_wrapper(cfg.clone());
    let quarantine_id =
        record_test_quarantine(&handle, "cid:bafy-object-missing-wrapper", &payload);
    store_test_quarantine_object(&handle, quarantine_id, payload, 1_800_000_084, None)
        .expect("store quarantine object");
    drop(handle);

    assert!(matches!(
        NodeHandle::try_new(cfg.clone()),
        Err(NodeInitError::ModerationQuarantineKeyWrapperUnavailable)
    ));

    let orphan = moderation_quarantine_object_store_root(cfg.data_dir()).join("orphan.to");
    fs::write(&orphan, b"not indexed").expect("write orphan object");
    assert!(matches!(
        NodeHandle::try_new_with_quarantine_key_wrapper(cfg, test_quarantine_key_wrapper()),
        Err(NodeInitError::Checkpoint {
            component: "moderation quarantine object store",
            ..
        })
    ));
}

#[cfg(unix)]
#[test]
fn moderation_quarantine_store_rejects_symlink_entries_on_restart() {
    use std::os::unix::fs::symlink;

    let (cfg, _dir) = storage_config_with_temp_dir();
    drop(NodeHandle::new(cfg.clone()));
    let victim = cfg.data_dir().join("quarantine-symlink-victim");
    fs::write(&victim, b"victim").expect("write symlink victim");
    let link = moderation_quarantine_object_store_root(cfg.data_dir()).join("orphan-link.to");
    symlink(&victim, &link).expect("create object-store symlink");

    assert!(matches!(
        NodeHandle::try_new(cfg),
        Err(NodeInitError::Checkpoint {
            component: "moderation quarantine object store",
            ..
        })
    ));
    assert_eq!(fs::read(victim).expect("victim remains intact"), b"victim");
}

#[test]
fn moderation_snapshot_restore_rejects_dangling_cross_checkpoint_references() {
    let (cfg, _dir) = storage_config_with_temp_dir_and_quarantine_key_provider();
    let handle = node_with_test_quarantine_key_wrapper(cfg);
    seed_moderation_evidence_viewer_activity(
        &handle,
        "cid:bafy-cross-checkpoint-refs",
        b"cross-checkpoint reference fixture",
        1_800_000_100_000,
        1_800_000_200_000,
        &[],
    );
    let screening_before = handle
        .export_moderation_screening_snapshot()
        .expect("export moderation screening snapshot");
    let objects_before = handle
        .export_moderation_quarantine_object_snapshot()
        .expect("export moderation quarantine object snapshot");

    let screening_error = handle
        .restore_moderation_screening_snapshot(ModerationScreeningSnapshot::default())
        .expect_err("referenced quarantine cannot be removed");
    assert!(matches!(
        screening_error,
        ModerationScreeningError::InvalidSnapshot { .. }
    ));
    assert_eq!(
        handle
            .export_moderation_screening_snapshot()
            .expect("export moderation screening snapshot"),
        screening_before
    );

    let object_error =
        handle
            .restore_moderation_quarantine_object_snapshot(
                ModerationQuarantineObjectSnapshot::default(),
            )
            .expect_err("viewer-referenced object cannot be removed");
    assert!(matches!(
        object_error,
        ModerationQuarantineObjectError::InvalidSnapshot { .. }
    ));
    assert_eq!(
        handle
            .export_moderation_quarantine_object_snapshot()
            .expect("export moderation quarantine object snapshot"),
        objects_before
    );
}

#[test]
fn moderation_evidence_viewer_session_access_persists_and_reloads() {
    let (cfg, _dir) = storage_config_with_temp_dir_and_quarantine_key_provider();
    let payload = b"payload-free evidence viewer audit fixture".to_vec();
    let source = node_with_test_quarantine_key_wrapper(cfg.clone());
    let quarantine_id = record_test_quarantine(&source, "cid:bafy-evidence-viewer", &payload);
    let object = store_test_quarantine_object(
        &source,
        quarantine_id,
        payload.clone(),
        1_800_000_090,
        Some("application/octet-stream"),
    )
    .expect("store quarantine object");

    let session = source
        .create_moderation_evidence_viewer_session(moderation_evidence_viewer_session_input(
            quarantine_id,
            1_800_000_000_000,
            1_800_000_300_000,
        ))
        .expect("create viewer session");
    assert_eq!(session.quarantine_id, quarantine_id);
    assert_eq!(session.object_id, object.object_id);
    assert_eq!(session.evidence_digest, *blake3::hash(&payload).as_bytes());
    assert_eq!(session.viewer_role, "juror");
    assert_eq!(
        session.session_id.as_slice(),
        &session.session_manifest_digest[..16]
    );

    let access = source
        .record_moderation_evidence_viewer_access(moderation_evidence_viewer_access_input(
            session.session_id,
            ModerationEvidenceViewerAccessKind::Viewed,
            1_800_000_010_000,
        ))
        .expect("record viewer access");
    assert_eq!(access.sequence, 1);
    assert_eq!(access.session_id, session.session_id);
    assert_eq!(access.quarantine_id, quarantine_id);
    assert_eq!(access.kind, ModerationEvidenceViewerAccessKind::Viewed);

    let checkpoint_path = moderation_evidence_viewer_checkpoint_path(cfg.data_dir());
    assert!(
        checkpoint_path.exists(),
        "evidence viewer checkpoint must persist when storage is enabled"
    );
    drop(source);
    let restored = node_with_test_quarantine_key_wrapper(cfg);
    let snapshot = restored
        .export_moderation_evidence_viewer_snapshot()
        .expect("export restored evidence viewer snapshot");
    assert_eq!(snapshot.sessions, vec![session]);
    assert_eq!(snapshot.access_events, vec![access]);
}

#[test]
fn moderation_evidence_viewer_session_rejects_missing_object_and_payload_material() {
    let (cfg, _dir) = storage_config_with_temp_dir_and_quarantine_key_provider();
    let payload = b"evidence viewer missing object fixture".to_vec();
    let handle = node_with_test_quarantine_key_wrapper(cfg);
    let quarantine_id =
        record_test_quarantine(&handle, "cid:bafy-evidence-viewer-missing", &payload);

    let err = handle
        .create_moderation_evidence_viewer_session(moderation_evidence_viewer_session_input(
            quarantine_id,
            1_800_000_000_000,
            1_800_000_300_000,
        ))
        .expect_err("missing object rejected");
    assert!(matches!(
        err,
        ModerationEvidenceViewerError::MissingObject { .. }
    ));

    store_test_quarantine_object(&handle, quarantine_id, payload, 1_800_000_091, None)
        .expect("store quarantine object");
    let mut unsafe_input = moderation_evidence_viewer_session_input(
        quarantine_id,
        1_800_000_000_000,
        1_800_000_300_000,
    );
    unsafe_input.raw_evidence_included = true;
    let err = handle
        .create_moderation_evidence_viewer_session(unsafe_input)
        .expect_err("raw evidence marker rejected");
    assert!(matches!(
        err,
        ModerationEvidenceViewerError::PayloadSafetyViolation { .. }
    ));
}

#[test]
fn moderation_evidence_viewer_access_rejects_expiry_and_tampered_snapshot() {
    let (cfg, _dir) = storage_config_with_temp_dir_and_quarantine_key_provider();
    let payload = b"evidence viewer expired access fixture".to_vec();
    let handle = node_with_test_quarantine_key_wrapper(cfg);
    let quarantine_id =
        record_test_quarantine(&handle, "cid:bafy-evidence-viewer-expired", &payload);
    store_test_quarantine_object(&handle, quarantine_id, payload, 1_800_000_092, None)
        .expect("store quarantine object");
    let session = handle
        .create_moderation_evidence_viewer_session(moderation_evidence_viewer_session_input(
            quarantine_id,
            1_800_000_000_000,
            1_800_000_300_000,
        ))
        .expect("create viewer session");

    let err = handle
        .record_moderation_evidence_viewer_access(moderation_evidence_viewer_access_input(
            session.session_id,
            ModerationEvidenceViewerAccessKind::Viewed,
            1_800_000_300_000,
        ))
        .expect_err("expired normal access rejected");
    assert!(matches!(
        err,
        ModerationEvidenceViewerError::ExpiredSession { .. }
    ));

    let expiry_event = handle
        .record_moderation_evidence_viewer_access(moderation_evidence_viewer_access_input(
            session.session_id,
            ModerationEvidenceViewerAccessKind::SessionExpired,
            1_800_000_300_000,
        ))
        .expect("record session expiry anomaly");
    assert_eq!(
        expiry_event.kind,
        ModerationEvidenceViewerAccessKind::SessionExpired
    );

    let mut tampered = handle
        .export_moderation_evidence_viewer_snapshot()
        .expect("export moderation evidence viewer snapshot");
    tampered.sessions[0].evidence_digest = [0x44; 32];
    let err = handle
        .restore_moderation_evidence_viewer_snapshot(tampered)
        .expect_err("tampered evidence digest rejected");
    assert!(matches!(
        err,
        ModerationEvidenceViewerError::InvalidSnapshot { .. }
    ));
}

#[test]
fn moderation_evidence_viewer_audit_report_records_transparency_source_entry() {
    use iroha_data_model::sorafs::transparency::ModerationLedgerEntryKindV1;

    let (cfg, _dir) = storage_config_with_temp_dir_and_quarantine_key_provider();
    let payload = b"evidence viewer audit report fixture".to_vec();
    let handle = node_with_test_quarantine_key_wrapper(cfg);
    let publisher = RecordingPublisher::attach_to(&handle);
    let quarantine_id =
        record_test_quarantine(&handle, "cid:bafy-evidence-viewer-report", &payload);
    store_test_quarantine_object(&handle, quarantine_id, payload, 1_800_000_093, None)
        .expect("store quarantine object");
    let session = handle
        .create_moderation_evidence_viewer_session(moderation_evidence_viewer_session_input(
            quarantine_id,
            1_800_000_000_000,
            1_800_000_300_000,
        ))
        .expect("create viewer session");
    let mut seeked = moderation_evidence_viewer_access_input(
        session.session_id,
        ModerationEvidenceViewerAccessKind::Seeked,
        1_800_000_020_000,
    );
    seeked.request_digest = [0xD8; 32];
    handle
        .record_moderation_evidence_viewer_access(moderation_evidence_viewer_access_input(
            session.session_id,
            ModerationEvidenceViewerAccessKind::Viewed,
            1_800_000_010_000,
        ))
        .expect("record viewer access");
    handle
        .record_moderation_evidence_viewer_access(seeked)
        .expect("record seek access");

    let result = handle
        .record_moderation_evidence_viewer_audit_report(
            moderation_evidence_viewer_audit_report_input(
                1_800_000_000,
                1_800_086_400,
                1_800_086_401,
            ),
        )
        .expect("record audit report");
    assert_eq!(result.report.session_count, 1);
    assert_eq!(result.report.logged_session_count, 1);
    assert_eq!(result.report.access_event_count, 2);
    assert_eq!(
        result
            .report
            .access_kind_counts
            .iter()
            .map(|count| (count.kind.as_str(), count.count))
            .collect::<Vec<_>>(),
        vec![("seeked", 1), ("viewed", 1)]
    );
    assert_eq!(
        result.source_entry.kind,
        ModerationLedgerEntryKindV1::EvidenceAccess
    );
    assert_eq!(result.source_entry.occurred_at_unix, 1_800_086_399);
    assert_eq!(handle.transparency_ledger_source_entry_count(), 1);
    assert!(
        result
            .source_entry
            .metadata
            .iter()
            .any(|item| item.key == "viewer_accounts_included" && item.value == "false")
    );
    assert!(
        result
            .source_entry
            .metadata
            .iter()
            .all(|item| !item.value.contains("juror-1@moderation"))
    );

    handle
        .record_moderation_evidence_viewer_audit_report(
            moderation_evidence_viewer_audit_report_input(
                1_800_000_000,
                1_800_086_400,
                1_800_086_401,
            ),
        )
        .expect("duplicate report export is idempotent");
    assert_eq!(handle.transparency_ledger_source_entry_count(), 1);

    let publication = handle
        .publish_transparency_ledger_cycle_from_source_entries(
            *b"cycle-evrpt00001",
            1_800_000_000,
            1_800_086_402,
            1_800_086_403,
            None,
        )
        .expect("publish evidence viewer report source cycle");
    assert_eq!(publication.block.entry_count, 1);
    assert_eq!(
        publication.proofs[0].entry.kind,
        ModerationLedgerEntryKindV1::EvidenceAccess
    );
    let published = publisher.take();
    assert_eq!(published.len(), 1);
}

#[test]
fn moderation_evidence_viewer_audit_report_publish_due_publishes_and_is_idempotent() {
    use iroha_data_model::sorafs::transparency::ModerationLedgerEntryKindV1;

    let (cfg, _dir) = storage_config_with_temp_dir_and_quarantine_key_provider();
    let handle = node_with_test_quarantine_key_wrapper(cfg);
    let publisher = RecordingPublisher::attach_to(&handle);
    seed_moderation_evidence_viewer_activity(
        &handle,
        "cid:bafy-evidence-viewer-due-report",
        b"evidence viewer due report fixture",
        1_800_000_000_000,
        1_800_000_060_000,
        &[
            (
                ModerationEvidenceViewerAccessKind::Viewed,
                1_800_000_010_000,
            ),
            (
                ModerationEvidenceViewerAccessKind::DownloadAttempted,
                1_800_000_020_000,
            ),
        ],
    );

    let schedule = PrivacyAggregateScheduleConfig {
        first_cycle_start_unix: 1_800_000_000,
        cycle_seconds: 100,
        publish_delay_seconds: 10,
    };
    let outcome = handle
        .publish_due_moderation_evidence_viewer_audit_report(
            1_800_000_110,
            schedule,
            "local-daily".to_string(),
            Some([0xF7; 32]),
            None,
        )
        .expect("publish due evidence-viewer report");
    let ModerationEvidenceViewerAuditScheduleOutcome::Published {
        window,
        report,
        source_entry,
        publication,
    } = outcome
    else {
        panic!("expected published evidence-viewer audit report");
    };
    assert_eq!(window.cycle_start_unix, 1_800_000_000);
    assert_eq!(window.cycle_end_unix, 1_800_000_100);
    assert_eq!(window.due_at_unix, 1_800_000_110);
    assert_eq!(report.session_count, 1);
    assert_eq!(report.logged_session_count, 1);
    assert_eq!(report.access_event_count, 2);
    assert_eq!(
        source_entry.kind,
        ModerationLedgerEntryKindV1::EvidenceAccess
    );
    assert_eq!(source_entry.occurred_at_unix, 1_800_000_099);
    assert_eq!(publication.block.entry_count, 1);
    assert_eq!(publication.proofs.len(), 1);
    assert_eq!(
        publication.proofs[0].entry.kind,
        ModerationLedgerEntryKindV1::EvidenceAccess
    );
    assert_eq!(handle.transparency_ledger_source_entry_count(), 0);
    assert_eq!(publisher.take().len(), 1);

    let repeat = handle
        .publish_due_moderation_evidence_viewer_audit_report(
            1_800_000_110,
            schedule,
            "local-daily".to_string(),
            Some([0xF7; 32]),
            None,
        )
        .expect("repeat due evidence-viewer report");
    assert!(matches!(
        repeat,
        ModerationEvidenceViewerAuditScheduleOutcome::AlreadyPublished { .. }
    ));
    assert_eq!(handle.transparency_ledger_source_entry_count(), 0);
    assert_eq!(publisher.take().len(), 0);
}

#[test]
fn moderation_evidence_viewer_audit_report_publish_due_configured_uses_storage_config() {
    let (_temp_dir, root) = canonical_temp_dir();
    let schedule = PrivacyAggregateScheduleConfig {
        first_cycle_start_unix: 1_800_000_000,
        cycle_seconds: 100,
        publish_delay_seconds: 10,
    };
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(root.join("storage"))
        .moderation_quarantine_key_provider(Some(test_quarantine_key_provider_config()))
        .evidence_viewer_audit_schedule(Some(schedule))
        .build();
    let handle = node_with_test_quarantine_key_wrapper(cfg);
    assert_eq!(
        handle.configured_evidence_viewer_audit_schedule(),
        Some(schedule)
    );
    let publisher = RecordingPublisher::attach_to(&handle);
    seed_moderation_evidence_viewer_activity(
        &handle,
        "cid:bafy-evidence-viewer-configured-due-report",
        b"configured evidence viewer due report fixture",
        1_800_000_000_000,
        1_800_000_060_000,
        &[(
            ModerationEvidenceViewerAccessKind::Viewed,
            1_800_000_010_000,
        )],
    );

    let outcome = handle
        .publish_due_configured_moderation_evidence_viewer_audit_report(
            1_800_000_110,
            "local-daily".to_string(),
            Some([0xF7; 32]),
            None,
        )
        .expect("publish configured due evidence-viewer report");
    let ModerationEvidenceViewerAuditScheduleOutcome::Published {
        window,
        report,
        publication,
        ..
    } = outcome
    else {
        panic!("expected configured published evidence-viewer audit report");
    };
    assert_eq!(window.cycle_start_unix, 1_800_000_000);
    assert_eq!(window.cycle_end_unix, 1_800_000_100);
    assert_eq!(report.session_count, 1);
    assert_eq!(report.access_event_count, 1);
    assert_eq!(publication.block.entry_count, 1);
    assert_eq!(publisher.take().len(), 1);
}

#[test]
fn moderation_evidence_viewer_audit_report_publish_due_configured_skips_when_disabled() {
    let cfg = StorageConfig::builder()
        .enabled(false)
        .evidence_viewer_audit_schedule(None)
        .build();
    let handle = NodeHandle::new(cfg);
    assert_eq!(handle.configured_evidence_viewer_audit_schedule(), None);

    let outcome = handle
        .publish_due_configured_moderation_evidence_viewer_audit_report(
            1_800_000_110,
            "local-daily".to_string(),
            None,
            None,
        )
        .expect("disabled configured evidence-viewer report");
    assert_eq!(
        outcome,
        ModerationEvidenceViewerAuditScheduleOutcome::Disabled
    );
}
