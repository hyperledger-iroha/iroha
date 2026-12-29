mod config_integration {
    use assertables::assert_contains;
    use iroha_crypto::{Algorithm, ExposedPrivateKey, KeyPair, bls_normal_pop_prove};
    use iroha_genesis::GenesisBuilder;
    use iroha_primitives::addr::socket_addr;
    use path_absolutize::Absolutize as _;

    #[allow(unused_imports)]
    use super::*;

    fn config_factory(genesis_public_key: &PublicKey) -> toml::Table {
        let keypair = KeyPair::random_with_algorithm(Algorithm::BlsNormal);
        let pubkey = keypair.public_key().clone();
        let privkey = keypair.private_key().clone();
        let pop = bls_normal_pop_prove(&privkey).expect("pop prove");

        let mut table = toml::Table::new();
        iroha_config::base::toml::Writer::new(&mut table)
            .write("chain", "0")
            .write("public_key", pubkey.to_string())
            // Use `ExposedPrivateKey`'s Display impl to emit the actual hex instead of
            // the redacted placeholder provided by `PrivateKey::Display`.
            .write("private_key", ExposedPrivateKey(privkey).to_string())
            .write(
                ["network", "address"],
                socket_addr!(127.0.0.1:1337).to_literal(),
            )
            .write(
                ["network", "public_address"],
                socket_addr!(127.0.0.1:1337).to_literal(),
            )
            .write(
                ["torii", "address"],
                socket_addr!(127.0.0.1:8080).to_literal(),
            )
            .write(
                ["streaming", "identity_public_key"],
                "ed01208BA62848CF767D72E7F7F4B9D2D7BA07FEE33760F79ABE5597A51520E292A0CB",
            )
            .write(
                ["streaming", "identity_private_key"],
                "8026208F4C15E5D664DA3F13778801D23D4E89B76E94C1B94B389544168B6CB894F84F",
            )
            .write(["confidential", "enabled"], true)
            .write(["confidential", "assume_valid"], false)
            .write(["genesis", "public_key"], genesis_public_key.to_string());
        let mut pop_entry = toml::Table::new();
        pop_entry.insert(
            "public_key".to_string(),
            toml::Value::String(pubkey.to_string()),
        );
        pop_entry.insert("pop_hex".to_string(), toml::Value::String(hex::encode(pop)));
        table.insert(
            "trusted_peers_pop".to_string(),
            toml::Value::Array(vec![toml::Value::Table(pop_entry)]),
        );
        table
    }

    fn load_config_with_overrides<F>(
        mut adjust: F,
    ) -> eyre::Result<(Config, tempfile::TempDir, PathBuf)>
    where
        F: FnMut(&mut toml::Table, &KeyPair),
    {
        let genesis_key_pair = KeyPair::random();
        let raw = GenesisBuilder::new_without_executor(ChainId::from("chain"), ".").build_raw();
        iroha_genesis::init_instruction_registry();
        let genesis = raw
            .build_and_sign(&genesis_key_pair)
            .expect("build genesis");

        let mut config = config_factory(genesis_key_pair.public_key());
        iroha_config::base::toml::Writer::new(&mut config)
            .write(["genesis", "file"], "./genesis/genesis.signed.nrt")
            .write(["kura", "store_dir"], "../storage")
            .write(["snapshot", "store_dir"], "../snapshots")
            .write(["dev_telemetry", "out_file"], "../logs/telemetry");

        adjust(&mut config, &genesis_key_pair);

        let dir = tempfile::tempdir()?;
        let config_dir = dir.path().join("config");
        let genesis_dir = config_dir.join("genesis");
        std::fs::create_dir_all(&genesis_dir)?;

        let config_path = config_dir.join("config.toml");
        let genesis_path = genesis_dir.join("genesis.signed.nrt");
        let executor_path = genesis_dir.join("executor.to");

        std::fs::write(&config_path, toml::to_string(&config)?)?;
        std::fs::write(&genesis_path, genesis.0.encode_wire()?)?;
        std::fs::write(&executor_path, "")?;

        let (config, _genesis) =
            read_config_and_genesis(&startup_test_args(config_path.clone(), None))
                .map_err(|report| eyre::eyre!("{report:?}"))?;

        Ok((config, dir, config_path))
    }

    fn parse_config_with_overrides<F>(
        mut adjust: F,
    ) -> eyre::Result<(Config, tempfile::TempDir, PathBuf)>
    where
        F: FnMut(&mut toml::Table, &KeyPair),
    {
        let genesis_key_pair = KeyPair::random();
        let mut config = config_factory(genesis_key_pair.public_key());
        iroha_config::base::toml::Writer::new(&mut config)
            .write(["kura", "store_dir"], "../storage")
            .write(["snapshot", "store_dir"], "../snapshots")
            .write(["dev_telemetry", "out_file"], "../logs/telemetry");

        adjust(&mut config, &genesis_key_pair);

        let dir = tempfile::tempdir()?;
        let config_dir = dir.path().join("config");
        std::fs::create_dir_all(&config_dir)?;

        let config_path = config_dir.join("config.toml");
        std::fs::write(&config_path, toml::to_string(&config)?)?;

        let mut reader = ConfigReader::new();
        reader = reader
            .read_toml_with_extends(&config_path)
            .map_err(|report| eyre::eyre!("{report:?}"))?;
        let config = reader
            .read_and_complete::<UserConfig>()
            .map_err(|report| eyre::eyre!("{report:?}"))?
            .parse()
            .map_err(|report| eyre::eyre!("{report:?}"))?;

        Ok((config, dir, config_path))
    }

    fn explicit_budget_config() -> eyre::Result<(Config, tempfile::TempDir, PathBuf)> {
        parse_config_with_overrides(|table, _genesis_key| {
            iroha_config::base::toml::Writer::new(table)
                .write(["nexus", "enabled"], true)
                .write(["nexus", "storage", "local_budget_bytes"], 2_000_i64);
        })
    }

    fn validator_config(
        confidential_enabled: bool,
        assume_valid: bool,
    ) -> eyre::Result<(Config, tempfile::TempDir, PathBuf)> {
        load_config_with_overrides(|table, _genesis_key| {
            iroha_config::base::toml::Writer::new(table)
                .write(["sumeragi", "role"], "validator")
                .write(["confidential", "enabled"], confidential_enabled)
                .write(["confidential", "assume_valid"], assume_valid);
        })
    }

    fn runtime_validation_report(config: &Config, expected_error: &'static str) -> String {
        let mut emitter = Emitter::new();
        validate_config_runtime(&mut emitter, config);
        let report = emitter.into_result().expect_err(expected_error);
        format!("{report:#}")
    }

    #[test]
    fn relative_file_paths_resolution() -> eyre::Result<()> {
        // Given

        let genesis_key_pair = KeyPair::random();
        let raw = GenesisBuilder::new_without_executor(ChainId::from("chain"), ".").build_raw();
        iroha_genesis::init_instruction_registry();
        let genesis = raw
            .build_and_sign(&genesis_key_pair)
            .expect("build genesis");

        let mut config = config_factory(genesis_key_pair.public_key());
        iroha_config::base::toml::Writer::new(&mut config)
            .write(["genesis", "file"], "./genesis/genesis.signed.nrt")
            .write(["kura", "store_dir"], "../storage")
            .write(["snapshot", "store_dir"], "../snapshots")
            .write(["dev_telemetry", "out_file"], "../logs/telemetry");

        let dir = tempfile::tempdir()?;
        let genesis_path = dir.path().join("config/genesis/genesis.signed.nrt");
        let executor_path = dir.path().join("config/genesis/executor.to");
        let config_path = dir.path().join("config/config.toml");
        std::fs::create_dir(dir.path().join("config"))?;
        std::fs::create_dir(dir.path().join("config/genesis"))?;
        std::fs::write(config_path, toml::to_string(&config)?)?;
        std::fs::write(genesis_path, genesis.0.encode_wire()?)?;
        std::fs::write(executor_path, "")?;

        let config_path = dir.path().join("config/config.toml");

        // When

        let (config, genesis) = read_config_and_genesis(&startup_test_args(config_path, None))
            .map_err(|report| eyre::eyre!("{report:?}"))?;
        validate_config(&config).map_err(|report| eyre::eyre!("{report:?}"))?;

        // Then

        // No need to check whether genesis.file is resolved - if not, genesis wouldn't be read
        assert!(genesis.is_some());

        assert_eq!(
            config.kura.store_dir.resolve_relative_path().absolutize()?,
            dir.path().join("storage")
        );
        assert_eq!(
            config
                .snapshot
                .store_dir
                .resolve_relative_path()
                .absolutize()?,
            dir.path().join("snapshots")
        );
        assert_eq!(
            config
                .dev_telemetry
                .out_file
                .expect("dev telemetry should be set")
                .resolve_relative_path()
                .absolutize()?,
            dir.path().join("logs/telemetry")
        );

        Ok(())
    }

    fn storage_budget_probe(
        total_bytes: u64,
        available_bytes: u64,
        managed_bytes: u64,
    ) -> StorageBudgetFilesystemProbe {
        StorageBudgetFilesystemProbe {
            filesystem_id: "dev:test".to_owned(),
            path: PathBuf::from("/tmp/nexus-storage"),
            total_bytes,
            available_bytes,
            managed_bytes,
            components: vec![NexusStorageBudgetComponent::Kura],
            managed_roots: Vec::new(),
            derived_budget_bytes: None,
        }
    }

    #[test]
    fn runtime_derived_budget_does_not_mutate_operator_configuration() -> eyre::Result<()> {
        let (mut config, _dir, config_path) =
            parse_config_with_overrides(|table, _genesis_key| {
                iroha_config::base::toml::Writer::new(table).write(["nexus", "enabled"], true);
            })?;
        let original_config = std::fs::read_to_string(&config_path)?;
        assert_eq!(
            config
                .nexus
                .storage
                .local_budget_bytes
                .as_ref()
                .map(|bytes| bytes.0),
            None
        );
        assert_eq!(
            config
                .nexus
                .storage
                .effective_local_budget_bytes
                .as_ref()
                .map(|bytes| bytes.0),
            None
        );

        let filesystem_budget = NexusStorageFilesystemBudget {
            budget_bytes: NonZeroU64::new(800).expect("non-zero budget"),
            components: vec![NexusStorageBudgetComponent::Kura],
        };
        let aggregate = config
            .apply_derived_storage_budget(&[filesystem_budget])
            .expect("valid filesystem budget");

        assert_eq!(aggregate.get(), 800);
        assert_eq!(
            config
                .nexus
                .storage
                .local_budget_bytes
                .as_ref()
                .map(|bytes| bytes.0),
            None
        );
        assert_eq!(
            config
                .nexus
                .storage
                .effective_local_budget_bytes
                .as_ref()
                .map(|bytes| bytes.0),
            Some(800)
        );
        assert_eq!(config.kura.max_disk_usage_bytes.get(), 800);
        assert_eq!(std::fs::read_to_string(config_path)?, original_config);
        Ok(())
    }

    #[test]
    fn operator_local_budget_initializes_the_effective_budget() -> eyre::Result<()> {
        let (config, _dir, config_path) = parse_config_with_overrides(|table, _genesis_key| {
            iroha_config::base::toml::Writer::new(table)
                .write(["nexus", "enabled"], true)
                .write(["nexus", "storage", "local_budget_bytes"], 4_096_i64);
        })?;

        assert_eq!(
            config
                .nexus
                .storage
                .local_budget_bytes
                .as_ref()
                .map(|bytes| bytes.0),
            Some(4_096)
        );
        assert_eq!(
            config
                .nexus
                .storage
                .effective_local_budget_bytes
                .as_ref()
                .map(|bytes| bytes.0),
            Some(4_096)
        );

        let persisted: toml::Value = toml::from_str(&std::fs::read_to_string(config_path)?)?;
        let storage = persisted
            .get("nexus")
            .and_then(toml::Value::as_table)
            .and_then(|nexus| nexus.get("storage"))
            .and_then(toml::Value::as_table)
            .expect("storage table");
        assert_eq!(
            storage
                .get("local_budget_bytes")
                .and_then(toml::Value::as_integer),
            Some(4_096)
        );
        assert!(storage.get("effective_local_budget_bytes").is_none());
        assert!(storage.get("auto_default").is_none());
        assert!(storage.get("max_disk_usage_bytes").is_none());
        Ok(())
    }

    #[test]
    fn runtime_budget_uses_checked_capacity_minus_ceil_headroom() {
        let probe = storage_budget_probe(1_001, 301, 0);
        let budgets = derive_runtime_nexus_storage_budget(&[probe]).expect("safe derived budget");
        assert_eq!(budgets.len(), 1);
        assert_eq!(budgets[0].budget_bytes.get(), 100);
    }

    #[test]
    fn runtime_budget_rejects_existing_usage_above_the_safe_cap() {
        let probe = storage_budget_probe(1_000, 100, 150);
        let error = derive_runtime_nexus_storage_budget(&[probe])
            .expect_err("auto derivation must not activate a cap below managed usage");
        let diagnostic = format!("{error:?}");
        assert!(
            diagnostic.contains("below the 150 managed bytes"),
            "{diagnostic}"
        );
    }

    #[test]
    fn runtime_budget_rejects_zero_underflow_and_overflow() {
        for probe in [
            storage_budget_probe(1_000, 200, 0),
            storage_budget_probe(1_000, 199, 0),
            storage_budget_probe(1_000, 1, u64::MAX),
        ] {
            assert!(
                derive_runtime_nexus_storage_budget(&[probe]).is_err(),
                "invalid capacity arithmetic must fail closed"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn budget_root_allows_ancestor_symlink_but_rejects_exact_and_dangling_links() -> eyre::Result<()>
    {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir()?;
        let real_parent = temp.path().join("real-parent");
        let real_root = real_parent.join("managed");
        std::fs::create_dir_all(&real_root)?;
        let alias_parent = temp.path().join("alias-parent");
        symlink(&real_parent, &alias_parent)?;

        let lexical_root =
            normalize_budget_probe_path(alias_parent.join("managed")).expect("absolute path");
        let resolved = resolve_budget_probe_root(&lexical_root, NexusStorageBudgetComponent::Kura)
            .expect("a symlink strictly above the managed root is allowed");
        let canonical_root = std::fs::canonicalize(&real_root)?;
        assert_eq!(
            resolved.managed_root.as_deref(),
            Some(canonical_root.as_path())
        );

        let exact_link = temp.path().join("exact-root-link");
        symlink(&real_root, &exact_link)?;
        let exact_error = resolve_budget_probe_root(&exact_link, NexusStorageBudgetComponent::Kura)
            .expect_err("the exact managed root must not be a symlink");
        assert!(
            format!("{exact_error:?}").contains("must not be a symbolic link or reparse point")
        );

        let dangling_link = temp.path().join("dangling-root-link");
        symlink(temp.path().join("missing-target"), &dangling_link)?;
        assert!(
            resolve_budget_probe_root(&dangling_link, NexusStorageBudgetComponent::Kura).is_err(),
            "a dangling exact-root link must fail closed"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn explicit_budget_does_not_downgrade_structural_path_failures() -> eyre::Result<()> {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir()?;
        let real_root = temp.path().join("real-root");
        std::fs::create_dir(&real_root)?;
        let linked_root = temp.path().join("linked-root");
        symlink(&real_root, &linked_root)?;

        let (mut config, _dir, _config_path) = explicit_budget_config()?;
        config.kura.store_dir = WithOrigin::inline(linked_root);
        let error = reconcile_nexus_storage_budget(&mut config)
            .expect_err("an explicit budget must not suppress a structural path failure");
        assert!(format!("{error:?}").contains("must not be a symbolic link or reparse point"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn managed_root_measurement_rejects_descendant_links_and_identity_drift() -> eyre::Result<()> {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir()?;
        let root = temp.path().join("managed");
        let outside = temp.path().join("outside");
        std::fs::create_dir(&root)?;
        std::fs::create_dir(&outside)?;
        let descendant_link = root.join("linked-child");
        symlink(&outside, &descendant_link)?;

        let canonical_root = std::fs::canonicalize(&root)?;
        let filesystem_id = filesystem_identity(&canonical_root).expect("filesystem identity");
        let link_error = managed_root_size(&canonical_root, &filesystem_id)
            .expect_err("descendant links must fail closed");
        assert!(
            link_error
                .to_string()
                .contains("symbolic link or reparse point")
        );

        std::fs::remove_file(descendant_link)?;
        assert!(
            managed_root_size(&canonical_root, "dev:stale").is_err(),
            "the filesystem identity is rechecked during measurement"
        );
        Ok(())
    }

    #[test]
    fn operator_explicit_budget_shortfall_accounts_for_managed_bytes() -> eyre::Result<()> {
        let (mut config, _dir, _config_path) = explicit_budget_config()?;
        config.apply_storage_budget();

        let mut filesystem = StorageBudgetFilesystemProbe {
            filesystem_id: "dev:1".to_owned(),
            path: PathBuf::from("/tmp/storage"),
            total_bytes: 10_000,
            available_bytes: 1_000,
            managed_bytes: 100,
            components: NexusStorageBudgetComponent::ORDER.to_vec(),
            managed_roots: Vec::new(),
            derived_budget_bytes: None,
        };
        assert_eq!(
            operator_explicit_budget_shortfall(&config, &filesystem),
            Some(2_000)
        );

        filesystem.available_bytes = 1_900;
        assert_eq!(
            operator_explicit_budget_shortfall(&config, &filesystem),
            None
        );
        Ok(())
    }

    #[test]
    fn normalize_windows_volume_mount_point_adds_trailing_separator() {
        assert_eq!(
            normalize_windows_volume_mount_point(r"C:\nexus\storage"),
            r"C:\nexus\storage\"
        );
        assert_eq!(
            normalize_windows_volume_mount_point(
                r"\\?\Volume{ABCDEF12-3456-7890-ABCD-EF1234567890}\"
            ),
            r"\\?\Volume{ABCDEF12-3456-7890-ABCD-EF1234567890}\"
        );
    }

    #[test]
    fn normalize_windows_volume_identity_uses_lowercased_guid_path() {
        assert_eq!(
            normalize_windows_volume_identity(r"\\?\Volume{ABCDEF12-3456-7890-ABCD-EF1234567890}\"),
            r"volume:\\?\volume{abcdef12-3456-7890-abcd-ef1234567890}\"
        );
    }

    #[test]
    fn windows_string_from_wide_buffer_stops_at_first_nul() {
        let buffer: Vec<u16> = "Volume\0ignored".encode_utf16().collect();
        assert_eq!(
            windows_string_from_wide_buffer(&buffer).as_deref(),
            Some("Volume")
        );
        assert_eq!(windows_string_from_wide_buffer(&[]), None);
    }

    #[test]
    fn validate_config_io_flags_address_conflict() -> eyre::Result<()> {
        let (config, _dir, _config_path) = load_config_with_overrides(|table, _genesis_key| {
            if let Some(genesis_table) =
                table.get_mut("genesis").and_then(toml::Value::as_table_mut)
            {
                genesis_table.remove("file");
            }
            iroha_config::base::toml::Writer::new(table).write(
                ["torii", "address"],
                socket_addr!(127.0.0.1:1337).to_literal(),
            );
        })?;

        let mut emitter = Emitter::new();
        validate_config_io(&mut emitter, &config);
        let report = emitter
            .into_result()
            .expect_err("expected validation errors");
        let report_text = format!("{report:#}");
        assert_contains!(
            report_text,
            "Torii and Network addresses are the same, but should be different"
        );

        Ok(())
    }

    #[test]
    fn check_config_and_runtime_enforce_frame_cap_boundary() -> eyre::Result<()> {
        let (exact_config, _exact_dir, _exact_config_path) =
            load_config_with_overrides(|table, _genesis_key| {
                iroha_config::base::toml::Writer::new(table).write(
                    ["network", "max_frame_bytes"],
                    i64::try_from(iroha_p2p::MAX_ENCRYPTED_FRAME_BYTES)
                        .expect("runtime frame limit fits i64"),
                );
            })?;
        validate_network_frame_runtime_limit(&exact_config)
            .expect("the exact deterministic runtime frame limit must be accepted");

        let (config, _dir, _config_path) = load_config_with_overrides(|table, _genesis_key| {
            iroha_config::base::toml::Writer::new(table).write(
                ["network", "max_frame_bytes"],
                i64::try_from(iroha_p2p::MAX_ENCRYPTED_FRAME_BYTES + 1)
                    .expect("first rejected frame cap fits i64"),
            );
        })?;
        assert_eq!(
            config.network.max_frame_bytes,
            iroha_p2p::MAX_ENCRYPTED_FRAME_BYTES + 1
        );

        let check_report = validate_config_for_check(&config, None, false)
            .expect_err("--check-config must reject an unrepresentable frame cap");
        assert_contains!(
            format!("{check_report:#}"),
            "exceeds the deterministic encrypted P2P runtime limit of 2147483643 bytes"
        );

        let runtime_report = validate_config(&config)
            .expect_err("runtime preflight must reject before binding sockets");
        assert_contains!(
            format!("{runtime_report:#}"),
            "exceeds the deterministic encrypted P2P runtime limit of 2147483643 bytes"
        );

        let encrypted_cap = iroha_config::parameters::defaults::network::MAX_FRAME_BYTES.get();
        let plaintext_ceiling = iroha_p2p::frame_plaintext_cap(encrypted_cap);
        let (topic_config, _topic_dir, _topic_config_path) =
            load_config_with_overrides(|table, _genesis_key| {
                iroha_config::base::toml::Writer::new(table).write(
                    ["network", "max_frame_bytes_consensus"],
                    i64::try_from(plaintext_ceiling + 1)
                        .expect("first rejected topic cap fits i64"),
                );
            })?;

        let check_report = validate_config_for_check(&topic_config, None, false)
            .expect_err("--check-config must reject a topic cap above plaintext capacity");
        let expected = format!(
            "network.max_frame_bytes_consensus ({}) exceeds the AEAD-specific plaintext ceiling of {plaintext_ceiling} bytes derived from network.max_frame_bytes ({encrypted_cap})",
            plaintext_ceiling + 1
        );
        assert_contains!(format!("{check_report:#}"), &expected);

        let runtime_report = validate_config(&topic_config)
            .expect_err("runtime preflight must reject the same invalid topic cap");
        assert_contains!(
            format!("{runtime_report:#}"),
            "network.max_frame_bytes_consensus"
        );

        Ok(())
    }

    #[test]
    fn check_config_enforces_embedded_soracloud_runtime_feature() -> eyre::Result<()> {
        let (mut config, _dir, _config_path) =
            load_config_with_overrides(|table, _genesis_key| {
                iroha_config::base::toml::Writer::new(table)
                    .write(["soracloud_runtime", "production_mode"], true)
                    .write(["soracloud_runtime", "inrou", "enabled"], true)
                    .write(["soracloud_runtime", "inrou", "proxy_only"], false)
                    .write(["soracloud_runtime", "egress", "default_allow"], false)
                    .write(
                        ["soracloud_runtime", "egress", "allowed_hosts"],
                        Vec::<String>::new(),
                    )
                    .write(["soracloud_runtime", "egress", "rate_per_minute"], 60_i64)
                    .write(
                        ["soracloud_runtime", "egress", "max_bytes_per_minute"],
                        1_048_576_i64,
                    )
                    .write(
                        ["soracloud_runtime", "hf", "allow_inference_bridge_fallback"],
                        false,
                    );
            })?;
        config.settlement.offline.enabled = false;

        let result = validate_config_for_check(&config, None, false);

        #[cfg(feature = "embedded-soracloud-runtime")]
        result.expect("featured irohad must accept Soracloud production mode");

        #[cfg(not(feature = "embedded-soracloud-runtime"))]
        {
            let report = result.expect_err(
                "--check-config must reject production mode without the embedded runtime",
            );
            assert_contains!(
                format!("{report:#}"),
                "`soracloud_runtime.production_mode = true` requires building irohad with the `embedded-soracloud-runtime` feature"
            );
        }

        Ok(())
    }

    #[test]
    fn stack_budget_mismatch_warns_but_allows_config() -> eyre::Result<()> {
        let (config, _dir, _config_path) = load_config_with_overrides(|table, _genesis_key| {
            let mut cpu_balanced = toml::Table::new();
            cpu_balanced.insert("max_cycles".to_owned(), toml::Value::Integer(10_000_000));
            cpu_balanced.insert(
                "max_memory_bytes".to_owned(),
                toml::Value::Integer(256 * 1024 * 1024),
            );
            cpu_balanced.insert(
                "max_stack_bytes".to_owned(),
                toml::Value::Integer(8 * 1024 * 1024),
            );
            cpu_balanced.insert(
                "max_io_bytes".to_owned(),
                toml::Value::Integer(24 * 1024 * 1024),
            );
            cpu_balanced.insert(
                "max_egress_bytes".to_owned(),
                toml::Value::Integer(12 * 1024 * 1024),
            );
            cpu_balanced.insert("allow_gpu_hints".to_owned(), toml::Value::Boolean(true));
            cpu_balanced.insert("allow_wasi".to_owned(), toml::Value::Boolean(true));

            let mut profiles = toml::Table::new();
            profiles.insert("cpu-balanced".to_owned(), toml::Value::Table(cpu_balanced));

            iroha_config::base::toml::Writer::new(table)
                .write(["compute", "enabled"], true)
                .write(
                    ["compute", "resource_profiles"],
                    toml::Value::Table(profiles),
                )
                .write(["compute", "default_resource_profile"], "cpu-balanced")
                .write(["ivm", "memory_budget_profile"], "cpu-balanced")
                .write(["concurrency", "guest_stack_bytes"], 4_i64 * 1024 * 1024);
        })?;

        validate_config(&config).map_err(|report| eyre::eyre!("{report:?}"))?;

        Ok(())
    }

    #[test]
    fn validator_requires_confidential_enabled() -> eyre::Result<()> {
        let (config, _dir, _config_path) = validator_config(false, false)?;

        let report = validate_config(&config).unwrap_err();
        assert_contains!(
            format!("{report:#}"),
            "validator nodes must enable confidential verification"
        );

        Ok(())
    }

    #[test]
    fn validate_config_runtime_rejects_validator_confidential_disabled() -> eyre::Result<()> {
        let (config, _dir, _config_path) = validator_config(false, false)?;
        assert_contains!(
            runtime_validation_report(&config, "expected validation errors"),
            "validator nodes must enable confidential verification"
        );

        Ok(())
    }

    #[test]
    fn validate_config_runtime_rejects_sorafs_storage_without_compliance() -> eyre::Result<()> {
        let (mut config, _dir, _config_path) = load_config_with_overrides(|_, _| {})?;
        config.torii.sorafs_storage.enabled = true;
        config.torii.sorafs_gateway.compliance = None;

        assert_contains!(
            runtime_validation_report(
                &config,
                "ungoverned embedded storage must fail before startup"
            ),
            "sorafs.storage.enabled requires the governed sorafs.gateway.compliance controller"
        );

        Ok(())
    }

    #[test]
    fn validate_config_runtime_rejects_gateway_automation_without_storage() -> eyre::Result<()> {
        let (mut config, _dir, _config_path) = load_config_with_overrides(|_, _| {})?;
        config.torii.sorafs_storage.enabled = false;
        config.torii.sorafs_gateway.acme.enabled = true;

        assert_contains!(
            runtime_validation_report(
                &config,
                "gateway automation without storage must fail before startup"
            ),
            "SoraFS gateway ACME/compliance configuration requires sorafs.storage.enabled"
        );

        Ok(())
    }

    #[test]
    fn validator_cannot_assume_valid_confidential() -> eyre::Result<()> {
        let (config, _dir, _config_path) = validator_config(true, true)?;

        let report = validate_config(&config).unwrap_err();
        assert_contains!(
            format!("{report:#}"),
            "validator nodes cannot enable confidential observer mode"
        );

        Ok(())
    }
}

include!("../startup_tail_tests.rs");
