#[test]
fn client_config_renders_ipv6_torii_url() {
    let tmp = tempfile::tempdir().expect("tmp dir");
    let host = CanonicalHost::parse("::1", "--public-host").expect("ipv6 host");
    write_client_config(
        tmp.path(),
        8080,
        &host,
        DEFAULT_CHAIN_ID,
        None,
        &localnet_client_identity(None, false).expect("default client"),
    )
    .expect("write client config");
    let contents = fs::read_to_string(tmp.path().join("client.toml")).expect("read client config");
    assert!(contents.contains("torii_url = \"http://[::1]:8080/\""));
}

#[test]
fn localnet_readme_records_only_base_seed_fingerprint_when_present() {
    let tmp = tempfile::tempdir().expect("tmp dir");
    let runtime_bundle = LocalnetRuntimeBundle {
        operator_signer_key: tmp.path().join(LOCALNET_OPERATOR_SIGNER_KEY_FILE),
        onboarding_signer_key: tmp.path().join(LOCALNET_ONBOARDING_SIGNER_KEY_FILE),
        onboarding_token_file: tmp.path().join(LOCALNET_ONBOARDING_TOKEN_FILE),
        onboarding_token_hash: [0; 32],
    };
    write_localnet_readme(
        tmp.path(),
        DEFAULT_CHAIN_ID,
        BuildLine::Iroha3,
        Some("Iroha"),
        false,
        SumeragiConsensusMode::Npos,
        4,
        "http://127.0.0.1:29080/",
        &tmp.path().join("genesis.json"),
        &tmp.path().join("genesis.signed.nrt"),
        &tmp.path().join(GENESIS_PUBLIC_KEY_FILE),
        &tmp.path().join(GENESIS_PRIVATE_KEY_FILE),
        &tmp.path().join("client.toml"),
        &tmp.path().join("start.sh"),
        &tmp.path().join("stop.sh"),
        &localnet_client_account_literal(None),
        &localnet_client_account_literal(None),
        &runtime_bundle,
        &tmp.path().join(LOCALNET_ALIAS_SETUP_INTENT_FILE),
    )
    .expect("write readme");
    let contents = fs::read_to_string(tmp.path().join("README.md")).expect("read readme");
    let fingerprint = blake3::hash(b"Iroha").to_hex();
    assert!(contents.contains(&format!("- Base seed BLAKE3 fingerprint: `{fingerprint}`")));
    assert!(!contents.contains("- Base seed: `Iroha`"));
    assert!(!contents.contains("`Iroha`"));
    assert!(contents.contains(LOCALNET_KAGEMUSHA_ASSET_ALIAS));
    assert!(contents.contains("- Ephemeral operator authority: `"));
    assert!(contents.contains("- Ephemeral onboarding authority: `"));
    assert!(
            contents.contains(
                "- Offline escrow account: deterministic account derived from the chain id and asset definition"
            )
        );
    assert!(!contents.contains("Localnet app authority / escrow account"));
}

#[test]
fn private_custody_readme_invokes_lifecycle_scripts_through_bash() {
    let tmp = tempfile::tempdir().expect("tmp dir");
    let runtime_bundle = LocalnetRuntimeBundle {
        operator_signer_key: tmp.path().join(LOCALNET_OPERATOR_SIGNER_KEY_FILE),
        onboarding_signer_key: tmp.path().join(LOCALNET_ONBOARDING_SIGNER_KEY_FILE),
        onboarding_token_file: tmp.path().join(LOCALNET_ONBOARDING_TOKEN_FILE),
        onboarding_token_hash: [0; 32],
    };
    write_localnet_readme(
        tmp.path(),
        DEFAULT_CHAIN_ID,
        BuildLine::Iroha3,
        None,
        true,
        SumeragiConsensusMode::Npos,
        4,
        "http://127.0.0.1:29080/",
        &tmp.path().join("genesis.json"),
        &tmp.path().join("genesis.signed.nrt"),
        &tmp.path().join(GENESIS_PUBLIC_KEY_FILE),
        &tmp.path().join(GENESIS_PRIVATE_KEY_FILE),
        &tmp.path().join("client.toml"),
        &tmp.path().join("start.sh"),
        &tmp.path().join("stop.sh"),
        &localnet_client_account_literal(None),
        &localnet_client_account_literal(None),
        &runtime_bundle,
        &tmp.path().join(LOCALNET_ALIAS_SETUP_INTENT_FILE),
    )
    .expect("write private-custody readme");
    let contents = fs::read_to_string(tmp.path().join("README.md")).expect("read readme");
    assert!(contents.lines().any(|line| line == "bash ./start.sh"));
    assert!(contents.lines().any(|line| line == "bash ./stop.sh"));
    assert!(!contents.lines().any(|line| line == "sh ./start.sh"));
    assert!(!contents.lines().any(|line| line == "sh ./stop.sh"));
    assert!(!contents.lines().any(|line| line == "./start.sh"));
    assert!(!contents.lines().any(|line| line == "./stop.sh"));
}

#[test]
fn fresh_localnet_seed_uses_independent_256_bit_os_entropy() {
    let first = fresh_localnet_seed().expect("first OS-random seed");
    let second = fresh_localnet_seed().expect("second OS-random seed");
    assert_eq!(first.len(), 64);
    assert_eq!(second.len(), 64);
    assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert!(second.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_ne!(first, second);
}

#[test]
fn onboarding_tokens_remain_random_with_reproducible_identity_keys() {
    let operator = localnet_ephemeral_identity(Some(b"fixed-localnet-seed"), b"operator-root")
        .expect("derive operator identity");
    let onboarding = localnet_ephemeral_identity(Some(b"fixed-localnet-seed"), b"onboarding-root")
        .expect("derive onboarding identity");
    let first = tempfile::tempdir().expect("first runtime parent");
    let second = tempfile::tempdir().expect("second runtime parent");
    let first_bundle = write_localnet_runtime_bundle(first.path(), &operator, &onboarding)
        .expect("write first runtime bundle");
    let second_bundle = write_localnet_runtime_bundle(second.path(), &operator, &onboarding)
        .expect("write second runtime bundle");

    assert_ne!(
        first_bundle.onboarding_token_hash, second_bundle.onboarding_token_hash,
        "a reproducible key seed must never make API tokens reproducible"
    );
    let first_token = fs::read_to_string(first_bundle.onboarding_token_file)
        .expect("read first onboarding token");
    let second_token = fs::read_to_string(second_bundle.onboarding_token_file)
        .expect("read second onboarding token");
    assert_ne!(first_token, second_token);
}

fn mandatory_da_localnet_options(build_line: BuildLine, out_dir: PathBuf) -> LocalnetOptions {
    let consensus_mode = if build_line.is_iroha3() {
        SumeragiConsensusMode::Npos
    } else {
        SumeragiConsensusMode::Permissioned
    };
    localnet_options(
        (build_line, None, None),
        NonZeroU16::new(4).expect("non-zero"),
        Some(format!("mandatory-da-{build_line:?}")),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (19090, 23347),
        out_dir,
        (0, Vec::new(), None, consensus_mode),
    )
}

fn assert_da_is_protocol_invariant_not_configuration(build_line: BuildLine) {
    let temp = tempfile::tempdir().expect("tmp dir");
    let opts = mandatory_da_localnet_options(build_line, temp.path().to_path_buf());
    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let peer_cfg: toml::Value = toml::from_str(
        &fs::read_to_string(temp.path().join("peer0.toml")).expect("read generated peer config"),
    )
    .expect("parse peer config");
    let sumeragi = peer_cfg
        .get("sumeragi")
        .and_then(toml::Value::as_table)
        .expect("sumeragi table");
    for retired in ["da", "collectors", "rbc"] {
        assert!(
            !sumeragi.contains_key(retired),
            "node-local v2 config must not contain sumeragi.{retired}"
        );
    }

    let manifest_json = fs::read_to_string(temp.path().join("genesis.json"))
        .expect("read generated genesis manifest");
    assert!(!manifest_json.contains("da_enabled"));
    assert!(!manifest_json.contains("collectors_k"));
}

#[test]
fn every_build_line_omits_retired_da_configuration() {
    assert_da_is_protocol_invariant_not_configuration(BuildLine::Iroha2);
    assert_da_is_protocol_invariant_not_configuration(BuildLine::Iroha3);
}

#[test]
fn rejects_overflowing_port_ranges() {
    let opts = default_localnet_options(
        NonZeroU16::new(4).unwrap(),
        None,
        (
            DEFAULT_BIND_HOST.to_string(),
            DEFAULT_PUBLIC_HOST.to_string(),
        ),
        (u16::MAX, 10),
        PathBuf::from("unused"),
        0,
    );
    let mut sink = BufWriter::new(Vec::<u8>::new());
    let err = generate_localnet(&opts, &mut sink).expect_err("port overflow should fail");
    assert!(
        err.to_string().contains("base_api_port"),
        "unexpected error: {err}"
    );
}

#[test]
fn rejects_overlapping_port_ranges() {
    let opts = default_localnet_options(
        NonZeroU16::new(4).unwrap(),
        None,
        (
            DEFAULT_BIND_HOST.to_string(),
            DEFAULT_PUBLIC_HOST.to_string(),
        ),
        (1337, 1337),
        PathBuf::from("unused"),
        0,
    );
    let mut sink = BufWriter::new(Vec::<u8>::new());
    let err = generate_localnet(&opts, &mut sink).expect_err("overlapping ports should fail");
    assert!(
        err.to_string().contains("overlap"),
        "unexpected error: {err}"
    );
}

#[test]
fn rejects_zero_ports() {
    let opts = default_localnet_options(
        NonZeroU16::new(4).unwrap(),
        None,
        (
            DEFAULT_BIND_HOST.to_string(),
            DEFAULT_PUBLIC_HOST.to_string(),
        ),
        (0, 1000),
        PathBuf::from("unused"),
        0,
    );
    let mut sink = BufWriter::new(Vec::<u8>::new());
    let err = generate_localnet(&opts, &mut sink).expect_err("zero port should fail");
    assert!(
        err.to_string().contains("must be > 0"),
        "unexpected error: {err}"
    );
}

#[test]
fn validate_localnet_options_rejects_zero_block_cadence() {
    let opts = localnet_options(
        (BuildLine::Iroha3, None, None),
        NonZeroU16::new(4).unwrap(),
        None,
        (
            DEFAULT_BIND_HOST.to_string(),
            DEFAULT_PUBLIC_HOST.to_string(),
        ),
        (28080, 28337),
        PathBuf::from("unused"),
        (0, Vec::new(), Some(0), SumeragiConsensusMode::Npos),
    );
    let err = validate_localnet_options(&opts).expect_err("zero block cadence should fail");
    assert!(
        err.to_string().contains("--block-cadence-ms"),
        "unexpected error: {err}"
    );
}

#[test]
fn validate_localnet_options_rejects_roster_above_protocol_maximum() {
    let oversized =
        u16::try_from(MAX_VALIDATORS_PER_HEIGHT + 1).expect("protocol test boundary fits u16");
    let opts = default_localnet_options(
        NonZeroU16::new(oversized).expect("non-zero"),
        None,
        (
            DEFAULT_BIND_HOST.to_string(),
            DEFAULT_PUBLIC_HOST.to_string(),
        ),
        (28_080, 28_337),
        PathBuf::from("unused"),
        0,
    );

    let error = validate_localnet_options(&opts)
        .expect_err("the CLI must reject a roster above the wire-protocol limit");
    assert!(
        error.to_string().contains(
            "`--peers` (129) exceeds the Sumeragi v2 protocol maximum validator roster of 128"
        ),
        "unexpected error: {error}"
    );
}

#[test]
fn validate_localnet_options_rejects_sora_profile_on_iroha2() {
    let opts = localnet_options(
        (BuildLine::Iroha2, Some(SoraProfile::Dataspace), None),
        NonZeroU16::new(4).unwrap(),
        None,
        (
            DEFAULT_BIND_HOST.to_string(),
            DEFAULT_PUBLIC_HOST.to_string(),
        ),
        (28080, 28337),
        PathBuf::from("unused"),
        (0, Vec::new(), None, SumeragiConsensusMode::Permissioned),
    );
    let err = validate_localnet_options(&opts).expect_err("sora profile should require iroha3");
    assert!(
        err.to_string().contains("--build-line iroha3"),
        "unexpected error: {err}"
    );
}

#[test]
fn validate_localnet_options_rejects_every_profile_with_too_few_peers() {
    let opts = default_localnet_options(
        NonZeroU16::new(3).unwrap(),
        None,
        (
            DEFAULT_BIND_HOST.to_string(),
            DEFAULT_PUBLIC_HOST.to_string(),
        ),
        (28080, 28337),
        PathBuf::from("unused"),
        0,
    );
    let err = validate_localnet_options(&opts)
        .expect_err("every generated localnet should enforce the minimum peer count");
    assert!(
        err.to_string().contains("`--peers` must be at least 4"),
        "unexpected error: {err}"
    );
}

#[test]
fn validate_localnet_options_rejects_permissioned_on_sora_nexus() {
    let opts = localnet_options(
        (BuildLine::Iroha3, Some(SoraProfile::Nexus), None),
        NonZeroU16::new(4).unwrap(),
        None,
        (
            DEFAULT_BIND_HOST.to_string(),
            DEFAULT_PUBLIC_HOST.to_string(),
        ),
        (28080, 28337),
        PathBuf::from("unused"),
        (0, Vec::new(), None, SumeragiConsensusMode::Permissioned),
    );
    let err = validate_localnet_options(&opts).expect_err("sora nexus should require NPoS");
    assert!(
        err.to_string().contains("sora-profile"),
        "unexpected error: {err}"
    );
}

#[test]
fn validate_localnet_options_rejects_permissioned_on_sora_dataspace() {
    let opts = localnet_options(
        (BuildLine::Iroha3, Some(SoraProfile::Dataspace), None),
        NonZeroU16::new(4).unwrap(),
        None,
        (
            DEFAULT_BIND_HOST.to_string(),
            DEFAULT_PUBLIC_HOST.to_string(),
        ),
        (28080, 28337),
        PathBuf::from("unused"),
        (0, Vec::new(), None, SumeragiConsensusMode::Permissioned),
    );
    let err = validate_localnet_options(&opts).expect_err("sora profile should require NPoS");
    assert!(
        err.to_string().contains("sora-profile"),
        "unexpected error: {err}"
    );
}

#[test]
fn validate_localnet_options_allows_permissioned_on_iroha3() {
    let opts = localnet_options(
        (BuildLine::Iroha3, None, None),
        NonZeroU16::new(4).unwrap(),
        None,
        (
            DEFAULT_BIND_HOST.to_string(),
            DEFAULT_PUBLIC_HOST.to_string(),
        ),
        (28080, 28337),
        PathBuf::from("unused"),
        (0, Vec::new(), None, SumeragiConsensusMode::Permissioned),
    );
    validate_localnet_options(&opts).expect("permissioned should be allowed on Iroha3");
}

#[test]
fn permissioned_iroha3_disables_nexus_in_peer_config() {
    let temp = tempfile::tempdir().expect("tmp dir");
    let opts = localnet_options(
        (BuildLine::Iroha3, None, None),
        NonZeroU16::new(4).unwrap(),
        Some("permissioned-iroha3".to_owned()),
        (
            DEFAULT_BIND_HOST.to_string(),
            DEFAULT_PUBLIC_HOST.to_string(),
        ),
        (28080, 28337),
        temp.path().to_path_buf(),
        (0, Vec::new(), None, SumeragiConsensusMode::Permissioned),
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new()))
        .expect("generate permissioned iroha3 localnet");

    let peer_cfg: toml::Value = toml::from_str(
        &fs::read_to_string(temp.path().join("peer0.toml")).expect("read generated peer config"),
    )
    .expect("parse peer config");
    let nexus_enabled = peer_cfg
        .get("nexus")
        .and_then(toml::Value::as_table)
        .and_then(|nexus| nexus.get("enabled"))
        .and_then(toml::Value::as_bool);
    assert_eq!(
        nexus_enabled,
        Some(false),
        "permissioned iroha3 localnet should disable nexus"
    );
}

#[test]
#[allow(clippy::too_many_lines)] // End-to-end config assertions are kept together for this localnet scenario.
fn npos_iroha3_without_sora_profile_enables_nexus_in_peer_config() {
    let temp = tempfile::tempdir().expect("tmp dir");
    let opts = default_localnet_options(
        NonZeroU16::new(4).unwrap(),
        Some("npos-iroha3".to_owned()),
        (
            DEFAULT_BIND_HOST.to_string(),
            DEFAULT_PUBLIC_HOST.to_string(),
        ),
        (28080, 28337),
        temp.path().to_path_buf(),
        0,
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new()))
        .expect("generate npos iroha3 localnet");

    let seed_bytes = opts.seed.as_ref().map(String::as_bytes);
    let (genesis_public_key, _) = generate_genesis_key_pair(seed_bytes, GENESIS_SEED)
        .expect("test localnet genesis key generation should succeed");
    let gas_account_id = localnet_gas_account_id(&genesis_public_key)
        .expect("test localnet gas account derivation should succeed");

    let peer_cfg: toml::Value = toml::from_str(
        &fs::read_to_string(temp.path().join("peer0.toml")).expect("read generated peer config"),
    )
    .expect("parse peer config");
    let nexus = peer_cfg
        .get("nexus")
        .and_then(toml::Value::as_table)
        .expect("nexus table");
    let nexus_enabled = nexus.get("enabled").and_then(toml::Value::as_bool);
    assert_eq!(
        nexus_enabled,
        Some(true),
        "npos iroha3 localnet should enable nexus without a sora profile"
    );
    let gas_account_id = account_id_runtime_literal(&gas_account_id, None);
    let staking = nexus
        .get("staking")
        .and_then(toml::Value::as_table)
        .expect("nexus staking table");
    let expected_stake_asset_id = localnet_stake_asset_literal();
    let expected_fee_asset_id = localnet_fee_asset_literal();
    assert_eq!(
        staking.get("stake_asset_id").and_then(toml::Value::as_str),
        Some(expected_stake_asset_id.as_str())
    );
    assert_eq!(
        staking
            .get("stake_escrow_account_id")
            .and_then(toml::Value::as_str),
        Some(gas_account_id.as_str())
    );
    assert_eq!(
        staking
            .get("slash_sink_account_id")
            .and_then(toml::Value::as_str),
        Some(gas_account_id.as_str())
    );
    let fees = nexus
        .get("fees")
        .and_then(toml::Value::as_table)
        .expect("nexus fees table");
    assert_eq!(
        fees.get("fee_asset_id").and_then(toml::Value::as_str),
        Some(expected_fee_asset_id.as_str())
    );
    assert_eq!(
        fees.get("base_fee").and_then(toml::Value::as_str),
        Some("0")
    );
    assert_eq!(
        fees.get("per_instruction_fee")
            .and_then(toml::Value::as_str),
        Some("0.001")
    );
    assert_eq!(
        fees.get("per_gas_unit_fee").and_then(toml::Value::as_str),
        Some("0.00005")
    );
    assert_eq!(
        fees.get("settlement_mode").and_then(toml::Value::as_str),
        Some("direct")
    );
    assert_eq!(
        fees.get("fee_sink_account_id")
            .and_then(toml::Value::as_str),
        Some(gas_account_id.as_str())
    );
    assert_eq!(
        fees.get("sponsor_vault_custody_account_id")
            .and_then(toml::Value::as_str),
        Some(gas_account_id.as_str())
    );

    let pipeline = peer_cfg
        .get("pipeline")
        .and_then(toml::Value::as_table)
        .expect("pipeline table");
    let pipeline_gas = pipeline
        .get("gas")
        .and_then(toml::Value::as_table)
        .expect("pipeline.gas table");
    assert_eq!(
        pipeline_gas
            .get("tech_account_id")
            .and_then(toml::Value::as_str),
        Some(gas_account_id.as_str())
    );
}

#[test]
fn private_dataspace_peer_configs_use_direct_fee_settlement() {
    let temp = tempfile::tempdir().expect("tmp dir");
    for (profile, label, base_port) in [
        (SoraProfile::PrivateSbp, "sbp", 28_080_u16),
        (SoraProfile::PrivateCbuae, "cbuae", 29_080_u16),
    ] {
        let out_dir = temp.path().join(label);
        let opts = localnet_options(
            (BuildLine::Iroha3, Some(profile), None),
            NonZeroU16::new(4).expect("non-zero"),
            Some(format!("private-direct-settlement-{label}")),
            (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
            (base_port, base_port.saturating_add(257)),
            out_dir.clone(),
            (0, Vec::new(), None, SumeragiConsensusMode::Npos),
        );

        generate_localnet(&opts, &mut BufWriter::new(Vec::new()))
            .unwrap_or_else(|error| panic!("generate {label} localnet: {error:#}"));
        for peer in 0..4 {
            let peer_cfg: toml::Value = toml::from_str(
                &fs::read_to_string(out_dir.join(format!("peer{peer}.toml")))
                    .expect("read generated peer config"),
            )
            .expect("parse peer config");
            let fees = peer_cfg
                .get("nexus")
                .and_then(toml::Value::as_table)
                .and_then(|nexus| nexus.get("fees"))
                .and_then(toml::Value::as_table)
                .expect("nexus fees table");

            assert_eq!(
                fees.get("per_gas_unit_fee").and_then(toml::Value::as_str),
                Some("0.00005")
            );
            assert_eq!(
                fees.get("settlement_mode").and_then(toml::Value::as_str),
                Some("direct"),
                "private {label} peer {peer} must use genesis-compatible direct fee settlement"
            );
        }
    }
}

#[test]
fn account_id_raw_string_parses_as_account_id() {
    let seed_bytes = Some(b"localnet-gas-parse".as_slice());
    let (genesis_public_key, _) = generate_genesis_key_pair(seed_bytes, GENESIS_SEED)
        .expect("test localnet genesis key generation should succeed");
    let gas_account_id = localnet_gas_account_id(&genesis_public_key)
        .expect("test localnet gas account derivation should succeed");
    let encoded = account_id_raw_string(&gas_account_id);
    let parsed = AccountId::parse_encoded(&encoded)
        .map(iroha_data_model::account::ParsedAccountId::into_account_id)
        .expect("account id parse");
    assert_eq!(parsed, gas_account_id);
}

#[test]
fn account_id_runtime_literal_uses_encoded_literal() {
    let seed_bytes = Some(b"localnet-gas-runtime-literal".as_slice());
    let (genesis_public_key, _) = generate_genesis_key_pair(seed_bytes, GENESIS_SEED)
        .expect("test localnet genesis key generation should succeed");
    let gas_account_id = localnet_gas_account_id(&genesis_public_key)
        .expect("test localnet gas account derivation should succeed");
    let literal = account_id_runtime_literal(&gas_account_id, None);
    assert_eq!(literal, gas_account_id.to_string());
}

#[test]
fn account_id_runtime_literal_respects_requested_chain_discriminant() {
    let seed_bytes = Some(b"localnet-gas-runtime-taira".as_slice());
    let (genesis_public_key, _) = generate_genesis_key_pair(seed_bytes, GENESIS_SEED)
        .expect("test localnet genesis key generation should succeed");
    let gas_account_id = localnet_gas_account_id(&genesis_public_key)
        .expect("test localnet gas account derivation should succeed");
    let literal = account_id_runtime_literal(&gas_account_id, Some(369));
    assert!(
        literal.starts_with("test"),
        "expected testnet i105 literal, got {literal}"
    );
    assert!(
        !literal.starts_with("sora"),
        "localnet runtime literal must not use mainnet prefix under Taira"
    );
}

#[test]
fn default_sorafs_telemetry_submitters_match_self_service_policy() {
    let submitters = iroha_config::parameters::defaults::governance::sorafs_telemetry::submitters();
    assert!(
        submitters.is_empty(),
        "self-service telemetry should not pin default submitter accounts"
    );
}

#[test]
fn localnet_npos_bootstrap_does_not_re_register_genesis_account() {
    let temp = tempfile::tempdir().expect("tmp dir");
    let opts = default_localnet_options(
        NonZeroU16::new(4).expect("non-zero"),
        Some("localnet-genesis-account-dedupe".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (31080, 31337),
        temp.path().to_path_buf(),
        0,
    );

    let manifest = localnet_genesis_for_opts(&opts);
    let seed_bytes = opts.seed.as_ref().map(String::as_bytes);
    let (genesis_public_key, _) = generate_genesis_key_pair(seed_bytes, GENESIS_SEED)
        .expect("test localnet genesis key generation should succeed");
    let genesis_account_id = AccountId::new(genesis_public_key.clone());
    let ivm_genesis_registrations = manifest
        .instructions()
        .filter_map(|instruction| instruction.as_any().downcast_ref::<Register<Account>>())
        .filter(|register| register.object.id == genesis_account_id)
        .count();

    assert_eq!(
        ivm_genesis_registrations, 0,
        "expected NPoS bootstrap to avoid re-registering the genesis controller under ivm"
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the test validates one multi-file localnet path-normalization contract end to end"
)]
fn relative_out_dir_paths_are_absolute_in_configs() {
    struct DirGuard {
        prev: PathBuf,
    }

    impl Drop for DirGuard {
        fn drop(&mut self) {
            env::set_current_dir(&self.prev).expect("restore current dir");
        }
    }

    let base = tempfile::tempdir().expect("tmp dir");
    let previous = env::current_dir().expect("current dir");
    env::set_current_dir(base.path()).expect("chdir into temp");
    let _guard = DirGuard { prev: previous };

    let opts = default_localnet_options(
        NonZeroU16::new(4).unwrap(),
        Some("absolute-paths".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (19081, 23338),
        PathBuf::from("localnet"),
        0,
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new()))
        .expect("generate localnet with relative path");

    let out_dir = base.path().join("localnet");
    let peer_cfg = fs::read_to_string(out_dir.join("peer0.toml")).expect("read peer config");
    let parsed: toml::Value = toml::from_str(&peer_cfg).expect("parse peer config");
    let genesis_path = parsed
        .get("genesis")
        .and_then(toml::Value::as_table)
        .and_then(|t| t.get("file"))
        .and_then(toml::Value::as_str)
        .expect("genesis path");
    let kura_path = parsed
        .get("kura")
        .and_then(toml::Value::as_table)
        .and_then(|t| t.get("store_dir"))
        .and_then(toml::Value::as_str)
        .expect("kura store");
    let soracloud_runtime_path = parsed
        .get("soracloud_runtime")
        .and_then(toml::Value::as_table)
        .and_then(|t| t.get("state_dir"))
        .and_then(toml::Value::as_str)
        .expect("soracloud runtime state dir");
    let tiered_state = parsed
        .get("tiered_state")
        .and_then(toml::Value::as_table)
        .expect("tiered_state table");
    let tiered_root = tiered_state
        .get("cold_store_root")
        .and_then(toml::Value::as_str)
        .expect("tiered_state cold_store_root");
    let da_root = tiered_state
        .get("da_store_root")
        .and_then(toml::Value::as_str)
        .expect("tiered_state da_store_root");
    let rans_tables_path = parsed
        .get("streaming")
        .and_then(toml::Value::as_table)
        .and_then(|streaming| streaming.get("codec"))
        .and_then(toml::Value::as_table)
        .and_then(|codec| codec.get("rans_tables_path"))
        .and_then(toml::Value::as_str)
        .expect("streaming codec rANS tables path");
    assert!(
        Path::new(genesis_path).is_absolute(),
        "genesis path should be absolute"
    );
    assert!(
        Path::new(kura_path).is_absolute(),
        "kura store path should be absolute"
    );
    assert!(
        Path::new(soracloud_runtime_path).is_absolute(),
        "soracloud runtime state_dir should be absolute"
    );
    let peer_state_path = Path::new(kura_path)
        .parent()
        .and_then(Path::parent)
        .expect("Kura path lives below the localnet output root")
        .join("state")
        .join("peer0");
    assert!(
        Path::new(soracloud_runtime_path).starts_with(&peer_state_path)
            && !Path::new(soracloud_runtime_path).starts_with(Path::new(kura_path)),
        "soracloud runtime state_dir must remain outside the pristine Kura root"
    );
    assert!(
        Path::new(tiered_root).is_absolute(),
        "tiered_state cold_store_root should be absolute"
    );
    assert!(
        Path::new(da_root).is_absolute(),
        "tiered_state da_store_root should be absolute"
    );
    let expected_rans_tables_path =
        fs::canonicalize(out_dir.join(LOCALNET_RANS_TABLE_RELATIVE_PATH))
            .expect("canonical generated rANS table");
    assert!(
        Path::new(rans_tables_path).is_absolute(),
        "streaming codec rANS tables path should be absolute"
    );
    assert_eq!(
        Path::new(rans_tables_path),
        expected_rans_tables_path,
        "streaming codec must bind the rANS table emitted into its output directory"
    );
    assert!(
        Path::new(tiered_root).starts_with(&peer_state_path)
            && Path::new(da_root).starts_with(&peer_state_path)
            && !Path::new(tiered_root).starts_with(Path::new(kura_path))
            && !Path::new(da_root).starts_with(Path::new(kura_path)),
        "auxiliary state roots must remain outside the pristine Kura root"
    );
    assert!(
        fs::read_dir(kura_path)
            .expect("read pristine Kura root")
            .next()
            .is_none(),
        "generated localnet must leave the Kura root pristine for catalog binding"
    );
}
