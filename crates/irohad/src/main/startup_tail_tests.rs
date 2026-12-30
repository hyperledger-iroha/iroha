#[test]
#[allow(clippy::bool_assert_comparison)] // for expressiveness
fn default_args() {
    let args = Args::try_parse_from(["test"]).unwrap();
    assert_eq!(args.terminal_colors, is_coloring_supported());
    assert!(!args.startup.check_config);
    #[cfg(feature = "test-network-parliament-signers")]
    assert_eq!(
        args.test_network_parliament_beacon_signer_mode,
        TestNetworkParliamentBeaconSignerMode::Valid,
    );
}

#[cfg(feature = "test-network-parliament-signers")]
#[test]
fn feature_only_parliament_beacon_signer_mode_is_exact_and_hidden() {
    for (value, expected) in [
        ("valid", TestNetworkParliamentBeaconSignerMode::Valid),
        ("absent", TestNetworkParliamentBeaconSignerMode::Absent),
        ("invalid", TestNetworkParliamentBeaconSignerMode::Invalid),
    ] {
        let args = Args::try_parse_from([
            "test",
            "--test-network-parliament-beacon-signer-mode",
            value,
        ])
        .expect("parse exact feature-only beacon signer mode");
        assert_eq!(args.test_network_parliament_beacon_signer_mode, expected);
    }
    assert!(
        Args::try_parse_from([
            "test",
            "--test-network-parliament-beacon-signer-mode",
            "faulty",
        ])
        .is_err(),
        "unknown feature-only modes must fail closed",
    );
    let help = Args::try_parse_from(["test", "--help"])
        .expect_err("help exits through clap")
        .to_string();
    assert!(
        !help.contains("test-network-parliament-beacon-signer-mode"),
        "the feature-only child-process argument must remain hidden",
    );
}
#[test]
fn sumeragi_storage_restored_is_one_shot_and_never_asserts_freshness() {
    let args = Args::try_parse_from(["test"]).unwrap();
    assert!(!args.startup.sumeragi_storage_restored);
    let args = Args::try_parse_from(["test", "--sumeragi-storage-restored"]).unwrap();
    assert!(args.startup.sumeragi_storage_restored);
    assert!(!args.startup.sumeragi_assert_fresh_key);
    for conflict in [
        "--sumeragi-assert-fresh-key",
        "--check-config",
        "--check-storage",
        "--check-replay",
        "--attest-runtime-floor=1",
        "--receive-runtime-checkpoint-from=http://localhost",
    ] {
        assert_eq!(
            Args::try_parse_from(["test", "--sumeragi-storage-restored", conflict])
                .unwrap_err()
                .kind(),
            clap::error::ErrorKind::ArgumentConflict,
            "{conflict}"
        );
    }
}
#[test]
fn sumeragi_storage_restored_quarantines_records_and_keeps_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let records = dir.path().join("kura-sumeragi-records");
    let log = dir.path().join("kura-sumeragi-installation.log");
    let kura = dir.path().join("kura");
    assert_eq!(
        quarantine_sumeragi_records(&records, &log, &kura).unwrap(),
        None
    );
    std::fs::create_dir(&records).unwrap();
    std::fs::write(records.join("store_id"), b"restored").unwrap();
    let marker = "sumeragi-storage-restored";
    std::fs::write(records.join(marker), []).unwrap();
    std::fs::write(&log, b"log").unwrap();
    let aside = quarantine_sumeragi_records(&records, &log, &kura)
        .unwrap()
        .expect("the records exist");
    assert_eq!(
        aside,
        dir.path().join("kura-sumeragi-records.quarantined-1")
    );
    assert!(!records.exists());
    assert_eq!(std::fs::read(aside.join("store_id")).unwrap(), b"restored");
    assert_eq!(std::fs::metadata(aside.join(marker)).unwrap().len(), 0);
    assert_eq!(
        quarantine_sumeragi_records(&records, &log, &kura).unwrap(),
        None
    );
    assert!(aside.join(marker).is_file());
    assert_eq!(std::fs::read(&log).unwrap(), b"log");
    assert!(quarantine_sumeragi_records(&records, &records.join("log"), &kura).is_err());
}
#[test]
fn sumeragi_storage_restored_refuses_to_move_kura_or_retained_bodies() {
    let dir = tempfile::tempdir().unwrap();
    let records = dir.path().join("data");
    let kura = records.join("kura");
    let bodies = records.join("kura-sumeragi-bodies");
    let log = dir.path().join("installation.log");
    for store in [&kura, &bodies] {
        std::fs::create_dir_all(store).unwrap();
        std::fs::write(store.join("retained"), b"retained").unwrap();
    }
    for bad_records in [&records, &bodies] {
        let error = quarantine_sumeragi_records(bad_records, &log, &kura).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }
    for store in [&kura, &bodies] {
        assert_eq!(std::fs::read(store.join("retained")).unwrap(), b"retained");
    }
}
#[test]
fn check_config_flag_is_opt_in() {
    let args = Args::try_parse_from(["test", "--check-config"]).unwrap();
    assert!(args.startup.check_config);
    assert!(!args.startup.managed_wait_for_generation);
}
#[test]
fn managed_generation_wait_is_hidden_and_requires_an_explicit_json_config_check() {
    const FLAG: &str = "--managed-wait-for-generation";
    let config = format!("--config={}/peer0.toml", env!("CARGO_MANIFEST_DIR"));
    let args = ["test", FLAG, &config, "--check-config", "--json"];
    let parsed = Args::try_parse_from(args).unwrap();
    assert!(parsed.startup.managed_wait_for_generation);
    for missing in &args[2..] {
        let error =
            Args::try_parse_from(args.into_iter().filter(|arg| arg != missing)).unwrap_err();
        assert_eq!(
            error.kind(),
            clap::error::ErrorKind::MissingRequiredArgument
        );
    }
    let help = Args::try_parse_from(["test", "--help"]).unwrap_err();
    assert!(!help.to_string().contains(FLAG));
}
#[test]
fn managed_generation_requires_an_absolute_config_before_publication() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("unpublished-generation");
    let config = directory.join("peer0.toml");
    assert_eq!(managed_generation_dir(Some(&config)).unwrap(), directory);
    assert!(managed_generation_dir(Some(Path::new("peer0.toml"))).is_err());
    assert!(managed_generation_dir(None).is_err());
}
#[test]
fn managed_generation_requires_exactly_one_marker_then_eof() {
    wait_for_managed_generation(&[1][..]).unwrap();
    for invalid in [&[][..], &[0], b"1", &[1, 1], b"\x01\n"] {
        assert!(wait_for_managed_generation(invalid).is_err());
    }
    let mut extra = std::io::Cursor::new([1, 0, 1]);
    assert!(wait_for_managed_generation(&mut extra).is_err());
    assert_eq!(extra.position(), 2);
}
#[test]
fn managed_generation_wire_warmup_joins_and_preserves_catalog_result() {
    use std::sync::atomic::{AtomicBool, Ordering};

    for expected in [Ok(()), Err("invalid catalog")] {
        let completed = AtomicBool::new(false);
        let caller = std::thread::current().id();
        let result = admit_with_managed_warmups(
            true,
            &[&|| {
                assert_ne!(std::thread::current().id(), caller);
                completed.store(true, Ordering::Relaxed);
            }],
            || expected,
        );
        assert_eq!(result, expected);
        assert!(completed.load(Ordering::Relaxed));
    }
}
#[test]
fn managed_privacy_warmup_joins_and_preserves_static_admission() {
    use std::sync::{OnceLock, mpsc};

    for expected in [Ok(()), Err("invalid genesis")] {
        let catalog = OnceLock::new();
        let (started, jobs) = mpsc::channel();
        let result = admit_with_managed_warmups(
            true,
            &[
                &|| {
                    let _ = catalog.get_or_init(|| Err("invalid release catalog"));
                    started.send("release").unwrap();
                },
                &|| started.send("privacy").unwrap(),
            ],
            || {
                // Both helpers can make progress before signed admission returns.
                let next = || {
                    jobs.recv_timeout(std::time::Duration::from_secs(10))
                        .unwrap()
                };
                assert_ne!(next(), next());
                expected?;
                *catalog.get_or_init(|| Ok(()))
            },
        );
        assert_eq!(result, expected.and(Err("invalid release catalog")));
    }
}
#[test]
fn managed_warmup_preserves_worker_panic_even_when_admission_refuses() {
    use std::sync::atomic::{AtomicBool, Ordering};

    for admission in [Ok(()), Err("invalid genesis")] {
        let completed = AtomicBool::new(false);
        let payload = std::panic::catch_unwind(|| {
            admit_with_managed_warmups(
                true,
                &[
                    &|| std::panic::resume_unwind(Box::new(42_u32)),
                    &|| completed.store(true, Ordering::Relaxed),
                    &|| std::panic::resume_unwind(Box::new(99_u32)),
                ],
                || admission,
            )
        })
        .expect_err("worker failure must reach the startup boundary");
        assert!(completed.load(Ordering::Relaxed));
        assert_eq!(payload.downcast_ref::<u32>(), Some(&42));
    }
}
#[test]
fn unmanaged_admission_leaves_privacy_catalog_to_preparation() {
    let admitted = admit_with_managed_warmups(
        false,
        &[&|| panic!("unmanaged startup must not start a helper")],
        || true,
    );
    assert!(admitted);
}
#[test]
#[allow(clippy::bool_assert_comparison)] // for expressiveness
fn terminal_colors_works_as_expected() -> eyre::Result<()> {
    fn try_with(arg: &str) -> eyre::Result<bool> {
        Ok(Args::try_parse_from(["test", arg])?.terminal_colors)
    }
    assert_eq!(
        Args::try_parse_from(["test"])?.terminal_colors,
        is_coloring_supported()
    );
    assert_eq!(try_with("--terminal-colors")?, true);
    assert_eq!(try_with("--terminal-colors=false")?, false);
    assert_eq!(try_with("--terminal-colors=true")?, true);
    assert!(try_with("--terminal-colors=random").is_err());
    Ok(())
}
#[test]
fn user_provided_config_path_works() {
    let args = Args::try_parse_from(["test", "--config", "/home/custom/file.json"]).unwrap();
    assert_eq!(args.config, Some(PathBuf::from("/home/custom/file.json")));
}
#[test]
fn user_can_provide_any_extension() {
    let _args = Args::try_parse_from(["test", "--config", "file.toml.but.not"])
        .expect("should allow doing this as well");
}
#[test]
fn canonical_single_lane_topology_is_not_custom() {
    let nexus = iroha_config::parameters::actual::Nexus::default();
    assert!(!nexus_topology_is_custom(&nexus));
}
#[test]
fn expanded_lane_catalog_is_custom_topology() {
    use iroha_data_model::nexus::{LaneCatalog, LaneConfig};
    use std::num::NonZeroU32;
    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(2).expect("nonzero lane count"),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: LaneId::new(1),
                alias: "lane-1".to_owned(),
                description: None,
                ..LaneConfig::default()
            },
        ],
    )
    .expect("lane catalog");
    let nexus = iroha_config::parameters::actual::Nexus {
        lane_config: iroha_config::parameters::actual::LaneConfig::from_catalog(&lane_catalog),
        lane_catalog,
        ..Default::default()
    };
    assert!(nexus_topology_is_custom(&nexus));
}
#[test]
fn multilane_config_parses() {
    let config = Config::from_toml_source(TomlSource::inline(multilane_config_table()))
        .expect("multi-lane config should parse");
    assert_eq!(config.nexus.lane_catalog.lane_count().get(), 2);
    assert_eq!(config.nexus.lane_config.entries().len(), 2);
}
#[test]
fn read_genesis_handles_decode_failure() {
    // Create a bogus genesis file and ensure we return an error instead of panicking.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad.genesis.signed.nrt");
    std::fs::write(&path, [0u8, 1u8, 2u8, 3u8]).unwrap();
    let res = read_genesis(&path);
    assert!(res.is_err());
}
#[test]
fn read_genesis_initializes_instruction_registry() {
    use iroha_data_model::isi::{InstructionRegistry, set_instruction_registry};
    let _registry_guard = instruction_registry_test_guard();
    // Start with an empty registry to simulate uninitialized state.
    set_instruction_registry(InstructionRegistry::new());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad.genesis.signed.nrt");
    std::fs::write(&path, [0u8, 1u8, 2u8, 3u8]).unwrap();
    // `read_genesis` should initialize the registry internally and simply
    // return a decode error for the bogus file instead of panicking.
    let res = read_genesis_unlocked(&path);
    assert!(res.is_err());
}
#[cfg(feature = "beep")]
#[test]
fn startup_beep_respects_config_flag() {
    assert!(
        !startup_beep(false),
        "beep disabled by config flag should no-op"
    );
    assert!(
        startup_beep(true),
        "beep enabled by config flag should play once"
    );
}
