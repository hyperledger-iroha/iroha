#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the test audits the complete generated Sumeragi v2 schema and its prohibited legacy fields"
)]
fn generated_configs_use_strict_sumeragi_v2_schema() {
    let temp = tempfile::tempdir().expect("make temp dir");
    let opts = default_localnet_options(
        NonZeroU16::new(4).expect("non-zero"),
        Some("kagami-channel-caps".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (20080, 24337),
        temp.path().to_path_buf(),
        0,
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let peer_cfg: toml::Value = toml::from_str(
        &fs::read_to_string(temp.path().join("peer0.toml")).expect("read generated config"),
    )
    .expect("parse generated config");
    let network = peer_cfg
        .get("network")
        .and_then(toml::Value::as_table)
        .expect("network table");
    assert_eq!(
        network
            .get("max_frame_bytes")
            .and_then(toml::Value::as_integer),
        Some(i64::try_from(LOCALNET_MAX_FRAME_BYTES).expect("production frame cap fits i64")),
        "the global encrypted frame cap must carry maximal topic plaintext plus P2P framing"
    );
    for (key, expected) in [
        (
            "max_frame_bytes_consensus",
            LOCALNET_MAX_FRAME_BYTES_CONSENSUS,
        ),
        (
            "max_frame_bytes_block_sync",
            LOCALNET_MAX_FRAME_BYTES_BLOCK_SYNC,
        ),
    ] {
        assert_eq!(
            network.get(key).and_then(toml::Value::as_integer),
            Some(i64::try_from(expected).expect("topic plaintext frame cap fits i64")),
            "{key} must remain within the global encrypted frame ceiling"
        );
    }
    assert_eq!(
        network
            .get("max_frame_bytes_control")
            .and_then(toml::Value::as_integer),
        Some(i64::try_from(LOCALNET_MAX_FRAME_BYTES_CONTROL).expect("control frame cap fits i64")),
        "the control topic must carry worst-case proposals and timeout certificates"
    );
    let sumeragi = peer_cfg
        .get("sumeragi")
        .and_then(toml::Value::as_table)
        .expect("sumeragi table");
    assert!(
        !sumeragi.contains_key("round_timeout_ms"),
        "round timing is derived from signed genesis cadence"
    );
    assert_eq!(
        sumeragi.get("role").and_then(toml::Value::as_str),
        Some("validator")
    );
    let queues = sumeragi
        .get("queues")
        .and_then(toml::Value::as_table)
        .expect("sumeragi queues");
    assert_eq!(
        queues.get("commands").and_then(toml::Value::as_integer),
        Some(i64::try_from(LOCALNET_SUMERAGI_QUEUE_COMMANDS).expect("queue fits i64"))
    );
    assert_eq!(
        queues
            .get("authenticated_non_validator_sources")
            .and_then(toml::Value::as_integer),
        Some(
            i64::try_from(LOCALNET_SUMERAGI_AUTHENTICATED_NON_VALIDATOR_SOURCES)
                .expect("source count fits i64")
        )
    );
    assert_eq!(
        queues.get("bodies").and_then(toml::Value::as_integer),
        Some(i64::try_from(LOCALNET_SUMERAGI_QUEUE_BODIES).expect("queue fits i64"))
    );
    assert_eq!(
        queues.get("body_bytes").and_then(toml::Value::as_integer),
        Some(231 * 1024 * 1024)
    );
    assert_eq!(
        queues
            .get("body_source_bytes")
            .and_then(toml::Value::as_integer),
        Some(
            i64::try_from(LOCALNET_SUMERAGI_QUEUE_BODY_SOURCE_BYTES)
                .expect("source budget fits i64")
        )
    );
    assert_eq!(
        queues.get("chunks").and_then(toml::Value::as_integer),
        Some(i64::try_from(LOCALNET_SUMERAGI_QUEUE_CHUNKS).expect("queue fits i64"))
    );
    assert_eq!(
        queues.get("ready_bodies").and_then(toml::Value::as_integer),
        Some(i64::try_from(LOCALNET_SUMERAGI_QUEUE_READY_BODIES).expect("queue fits i64"))
    );
    let keys = sumeragi
        .get("keys")
        .and_then(toml::Value::as_table)
        .expect("sumeragi keys");
    assert_eq!(
        keys.get("allowed_algorithms")
            .and_then(toml::Value::as_array)
            .and_then(|algorithms| algorithms.first())
            .and_then(toml::Value::as_str),
        Some("bls_normal")
    );
    for retired in [
        "consensus_mode",
        "protocol_version",
        "da",
        "advanced",
        "recovery",
        "collectors",
        "rbc",
        "pacing_governor",
        "persistence",
    ] {
        assert!(
            !sumeragi.contains_key(retired),
            "generated v2 config must not contain retired sumeragi.{retired}"
        );
    }
}

#[test]
fn localnet_tx_gossip_overrides_follow_fast_pipeline() {
    let overrides = localnet_tx_gossip_overrides(LOCALNET_PIPELINE_TIME_MS).expect("fast pipeline");
    assert_eq!(overrides.period_ms, LOCALNET_TX_GOSSIP_PERIOD_FAST_MS);
    assert_eq!(overrides.resend_ticks, LOCALNET_TX_GOSSIP_RESEND_TICKS_FAST);
    assert!(
        localnet_tx_gossip_overrides(LOCALNET_PIPELINE_TIME_MS + 1).is_none(),
        "slow pipelines should keep default tx gossip cadence"
    );
}

#[test]
fn perf_profile_permissioned_applies_bounded_runtime_limits() {
    let temp = tempfile::tempdir().expect("tmp dir");
    let opts = localnet_options(
        (
            BuildLine::Iroha3,
            None,
            Some(LocalnetPerfProfile::Throughput10kPermissioned),
        ),
        NonZeroU16::new(4).expect("non-zero"),
        Some("perf-profile-permissioned".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (48080, 48337),
        temp.path().to_path_buf(),
        (0, Vec::new(), None, SumeragiConsensusMode::Permissioned),
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let source = TomlSource::from_file(temp.path().join("peer0.toml")).expect("read config");
    let parsed = actual::Root::from_toml_source(source).expect("config should parse");
    assert_eq!(
        parsed.queue.capacity.get(),
        LOCALNET_PERF_QUEUE_CAPACITY,
        "perf localnet should keep the fixed queue allocation bounded"
    );
    assert_eq!(
        parsed.queue.capacity_per_user.get(),
        LOCALNET_PERF_QUEUE_CAPACITY,
        "perf localnet per-user capacity should match the bounded queue capacity"
    );
    assert_eq!(
        parsed.torii.api_high_load_tx_threshold,
        Some(LOCALNET_PERF_QUEUE_CAPACITY),
        "perf localnet should expose backpressure at the bounded queue capacity"
    );
    assert_eq!(
        parsed.sumeragi.block.max_transactions.get(),
        LOCALNET_PERF_RUNTIME_BLOCK_MAX_TRANSACTIONS,
        "perf localnet should cap runtime proposal assembly below the semantic block max"
    );
    let expected_filter: Directives = LOCALNET_PERF_LOGGER_FILTER
        .parse()
        .expect("perf logger filter should parse");
    assert_eq!(parsed.logger.filter, Some(expected_filter));
    assert_eq!(
        parsed.pipeline.signature_batch_max_ed25519,
        LOCALNET_SIGNATURE_BATCH_MAX_ED25519
    );

    let genesis_path = temp.path().join("genesis.json");
    let manifest = genesis_json_from_path(&genesis_path);
    let params = genesis_parameters(&manifest);
    assert_eq!(params.sumeragi().block_cadence_ms().get(), 1_000);
    assert_eq!(
        params.block.max_transactions.get(),
        LOCALNET_BLOCK_MAX_TRANSACTIONS
    );
}

#[test]
fn perf_profile_npos_applies_election_and_runtime_limits() {
    let temp = tempfile::tempdir().expect("tmp dir");
    let opts = localnet_options(
        (
            BuildLine::Iroha3,
            None,
            Some(LocalnetPerfProfile::Throughput10kNpos),
        ),
        NonZeroU16::new(4).expect("non-zero"),
        Some("perf-profile-npos".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (58080, 58337),
        temp.path().to_path_buf(),
        (0, Vec::new(), None, SumeragiConsensusMode::Npos),
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let source = TomlSource::from_file(temp.path().join("peer0.toml")).expect("read config");
    let parsed = actual::Root::from_toml_source(source).expect("config should parse");
    let expected_filter: Directives = LOCALNET_PERF_LOGGER_FILTER
        .parse()
        .expect("perf logger filter should parse");
    assert_eq!(parsed.logger.filter, Some(expected_filter));
    assert_eq!(
        parsed.pipeline.signature_batch_max_ed25519,
        LOCALNET_SIGNATURE_BATCH_MAX_ED25519
    );
    assert_eq!(
        parsed.sumeragi.block.max_transactions.get(),
        LOCALNET_PERF_RUNTIME_BLOCK_MAX_TRANSACTIONS,
        "NPoS perf localnet should use the same bounded runtime proposal cap"
    );

    let genesis_path = temp.path().join("genesis.json");
    let manifest = genesis_json_from_path(&genesis_path);
    let params = genesis_parameters(&manifest);
    assert_eq!(params.sumeragi().block_cadence_ms().get(), 1_000);

    let npos = params
        .custom()
        .get(&SumeragiNposParameters::parameter_id())
        .and_then(SumeragiNposParameters::from_custom_parameter)
        .expect("npos parameters must be present");
    assert_eq!(npos.seat_band_pct(), 100);
    assert_eq!(npos.min_self_bond(), &Quantity::from(1_u64));
}

#[test]
fn validate_localnet_options_rejects_perf_profile_mismatch() {
    let opts = localnet_options(
        (
            BuildLine::Iroha3,
            None,
            Some(LocalnetPerfProfile::Throughput10kNpos),
        ),
        NonZeroU16::new(4).expect("non-zero"),
        None,
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (58080, 58337),
        PathBuf::from("localnet"),
        (0, Vec::new(), None, SumeragiConsensusMode::Permissioned),
    );

    let err = validate_localnet_options(&opts).expect_err("mismatch should fail");
    assert!(
        err.to_string().contains("perf-profile"),
        "unexpected error: {err}"
    );
}

#[test]
fn test_build_uses_explicit_fixture_for_unseeded_genesis_helpers() {
    let (public_key, _) = generate_genesis_key_pair(None, GENESIS_SEED)
        .expect("unseeded genesis key fixture should succeed");
    assert_eq!(
        public_key,
        REAL_GENESIS_ACCOUNT_KEYPAIR.public_key().clone()
    );
}

#[test]
fn extra_account_keys_are_unique_when_unseeded() {
    let (first, _) = generate_account_key_pair(None, b"acct0").expect("first random account key");
    let (second, _) = generate_account_key_pair(None, b"acct1").expect("second random account key");
    assert_ne!(first, second);
}

type ConsensusHandshakeMetaTest = iroha_data_model::parameter::system::ConsensusHandshakeMetadata;

#[test]
fn generated_genesis_handshake_meta_decodes() {
    let temp = tempfile::tempdir().expect("make temp dir");
    let opts = LocalnetOptions {
        build_line: BuildLine::Iroha3,
        sora_profile: None,
        perf_profile: None,
        peers: NonZeroU16::new(4).expect("non-zero"),
        seed: Some("Iroha".to_owned()),
        bind_host: DEFAULT_PUBLIC_HOST.to_owned(),
        public_host: DEFAULT_PUBLIC_HOST.to_owned(),
        base_api_port: 29080,
        base_p2p_port: 33337,
        out_dir: temp.path().to_path_buf(),
        extra_accounts: 0,
        assets: vec![AssetSpec {
            id: localnet_sample_asset_literal(),
            name: LOCALNET_SAMPLE_ASSET_NAME.to_owned(),
            alias: None,
            owned_by: ALICE_ID.clone(),
            mint_to: ALICE_ID.clone(),
            quantity: 100,
        }],
        block_cadence_ms: None,
        consensus_mode: SumeragiConsensusMode::Npos,
    };

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let genesis_path = temp.path().join("genesis.signed.nrt");
    let bytes = fs::read(&genesis_path).expect("read signed genesis");
    let block =
        decode_framed_signed_block(&bytes).expect("decode signed genesis from framed payload");

    let mut found = None;
    for tx in block.external_transactions() {
        if let Executable::Instructions(batch) = tx.instructions() {
            for instr in batch {
                if let Some(set_param) = instr.as_any().downcast_ref::<SetParameter>()
                    && let Parameter::Custom(custom) = set_param.inner()
                    && custom.id() == &consensus_metadata::handshake_meta_id()
                {
                    let meta: ConsensusHandshakeMetaTest = custom
                        .payload()
                        .try_into_any()
                        .expect("decode consensus_handshake_meta payload");
                    found = Some(meta);
                }
            }
        }
    }

    let meta = found.expect("handshake metadata must be present");
    assert_eq!(
        meta.wire_protocol_version,
        u32::from(PROTOCOL_VERSION),
        "unexpected wire proto version"
    );
    assert!(
        meta.consensus_fingerprint.to_string().starts_with("0x"),
        "fingerprint must be hex-prefixed"
    );
}

#[test]
fn localnet_signed_genesis_uses_first_release_npos_context() {
    let temp = tempfile::tempdir().expect("tmp dir");
    let opts = default_localnet_options(
        NonZeroU16::new(4).expect("non-zero"),
        Some("localnet-da-enabled".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (28180, 28437),
        temp.path().to_path_buf(),
        0,
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet");

    let manifest = localnet_genesis_for_opts(&opts);
    assert_eq!(manifest.consensus_mode(), SumeragiConsensusMode::Npos);
    assert!(manifest.consensus_fingerprint().is_some());
}

#[test]
fn default_block_cadence_is_injected_when_unset() {
    let temp = tempfile::tempdir().expect("tmp dir");
    let opts = default_localnet_options(
        NonZeroU16::new(4).expect("non-zero"),
        Some("default-pipeline-time".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (28090, 28357),
        temp.path().to_path_buf(),
        0,
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let genesis_path = temp.path().join("genesis.json");
    let manifest = genesis_json_from_path(&genesis_path);

    let params = genesis_parameters(&manifest);
    assert_eq!(
        params.sumeragi().block_cadence_ms().get(),
        LOCALNET_PIPELINE_TIME_MS
    );
}

#[test]
fn localnet_sets_block_max_transactions() {
    let temp = tempfile::tempdir().expect("tmp dir");
    let opts = default_localnet_options(
        NonZeroU16::new(4).expect("non-zero"),
        Some("localnet-block-max".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (30080, 30337),
        temp.path().to_path_buf(),
        0,
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let manifest = localnet_genesis_for_opts(&opts);
    let params = manifest
        .effective_parameters()
        .expect("generated localnet genesis has one structured parameter block");
    assert_eq!(
        params.block().max_transactions().get(),
        LOCALNET_BLOCK_MAX_TRANSACTIONS,
        "localnet should raise max transactions per block"
    );
}

#[test]
fn localnet_npos_bootstraps_public_lane_stake() {
    use std::collections::BTreeSet;

    let temp = tempfile::tempdir().expect("tmp dir");
    let opts = default_localnet_options(
        NonZeroU16::new(4).expect("non-zero"),
        Some("localnet-npos-stake".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (31080, 31337),
        temp.path().to_path_buf(),
        0,
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let manifest = localnet_genesis_for_opts(&opts);
    let mut validators = Vec::new();
    let mut activations = Vec::new();
    for instruction in manifest.instructions() {
        if let Some(register) = instruction
            .as_any()
            .downcast_ref::<RegisterPublicLaneValidator>()
        {
            validators.push(register);
        }
        if let Some(activate) = instruction
            .as_any()
            .downcast_ref::<ActivatePublicLaneValidator>()
        {
            activations.push(activate);
        }
    }
    assert_eq!(
        validators.len(),
        usize::from(opts.peers.get()),
        "expected one public-lane validator per peer"
    );
    assert_eq!(
        activations.len(),
        validators.len(),
        "expected one activation per public-lane validator"
    );
    let params = manifest
        .effective_parameters()
        .expect("generated localnet genesis has one structured parameter block");
    let expected_stake_amount = localnet_npos_stake_amount(
        &params,
        opts.perf_profile
            .map(LocalnetPerfProfile::spec)
            .map(|spec| spec.stake_amount),
    );
    for register in &validators {
        assert_eq!(register.lane_id, LaneId::SINGLE);
        assert_eq!(register.validator, register.stake_account);
        assert_eq!(register.initial_stake, expected_stake_amount);
    }
    for activate in &activations {
        assert_eq!(activate.lane_id, LaneId::SINGLE);
    }

    let peers = build_peers(
        opts.peers.get(),
        opts.seed.as_ref().map(String::as_bytes),
        opts.base_api_port,
        opts.base_p2p_port,
    )
    .expect("test localnet peer key generation should succeed");
    let expected: BTreeSet<_> = peers
        .iter()
        .map(|peer| AccountId::new(peer.public_key.clone()))
        .collect();
    let actual: BTreeSet<_> = validators
        .iter()
        .map(|register| register.validator.clone())
        .collect();
    assert_eq!(actual, expected, "validator roster should match peers");
    let actual_activations: BTreeSet<_> = activations
        .iter()
        .map(|activate| activate.validator.clone())
        .collect();
    assert_eq!(
        actual_activations, expected,
        "activation roster should match peers"
    );
}

#[test]
fn localnet_npos_stake_amount_respects_min_self_bond() {
    let mut params = Parameters::default();
    let npos = SumeragiNposParameters {
        min_self_bond: (LOCALNET_STAKE_AMOUNT + 1).into(),
        ..Default::default()
    };
    let expected = npos.min_self_bond.clone();
    params.set_parameter(Parameter::Custom(npos.into_custom_parameter()));

    let stake_amount = localnet_npos_stake_amount(&params, Some(LOCALNET_STAKE_AMOUNT));
    assert_eq!(stake_amount, expected);
}

fn assert_localnet_dataspace_catalog_quorum(out_dir: &Path, peer_count: NonZeroU16) {
    let peer_cfg: toml::Value = toml::from_str(
        &fs::read_to_string(out_dir.join("peer0.toml")).expect("read generated peer config"),
    )
    .expect("parse peer config");
    let catalog = peer_cfg
        .get("nexus")
        .and_then(toml::Value::as_table)
        .and_then(|nexus| nexus.get("dataspace_catalog"))
        .and_then(toml::Value::as_array)
        .expect("nexus dataspace catalog");

    let fault_tolerance = localnet_dataspace_fault_tolerance(peer_count);
    let committee_size = fault_tolerance
        .checked_mul(3)
        .and_then(|value| value.checked_add(1))
        .expect("committee size");
    assert_eq!(
        committee_size,
        u32::from(peer_count.get()),
        "committee size should match peer count"
    );
    for entry in catalog {
        let entry = entry.as_table().expect("dataspace entry");
        let alias = entry
            .get("alias")
            .and_then(toml::Value::as_str)
            .expect("dataspace alias");
        let id = entry
            .get("id")
            .and_then(toml::Value::as_integer)
            .expect("dataspace id");
        assert_eq!(
            entry
                .get("fault_tolerance")
                .and_then(toml::Value::as_integer),
            Some(i64::from(fault_tolerance)),
            "fault tolerance should scale with peers"
        );
        if alias == "universal" {
            assert!(
                entry.get("manifest_hash").is_none(),
                "universal dataspace keeps the reserved id without a manifest hash"
            );
        } else {
            let expected_manifest = localnet_dataspace_manifest_hash(id);
            assert_eq!(
                entry.get("manifest_hash").and_then(toml::Value::as_str),
                Some(expected_manifest.as_str()),
                "non-universal dataspaces must carry an id-derived manifest hash"
            );
        }
    }
}

#[test]
fn localnet_npos_validator_roster_and_quorum_match_peer_count() {
    use std::collections::BTreeSet;

    let temp = tempfile::tempdir().expect("tmp dir");
    let peer_count = NonZeroU16::new(7).expect("non-zero");
    let opts = default_localnet_options(
        peer_count,
        Some("localnet-npos-quorum".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (31080, 31337),
        temp.path().to_path_buf(),
        0,
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet files");

    let peer_cfg: toml::Value = toml::from_str(
        &fs::read_to_string(temp.path().join("peer0.toml"))
            .expect("read seven-validator peer config"),
    )
    .expect("parse seven-validator peer config");
    let queues = peer_cfg
        .get("sumeragi")
        .and_then(toml::Value::as_table)
        .and_then(|sumeragi| sumeragi.get("queues"))
        .and_then(toml::Value::as_table)
        .expect("seven-validator Sumeragi queues");
    assert_eq!(
        queues
            .get("body_source_bytes")
            .and_then(toml::Value::as_integer),
        Some(
            i64::try_from(LOCALNET_SUMERAGI_QUEUE_BODY_SOURCE_BYTES)
                .expect("source budget fits i64")
        )
    );
    assert_eq!(
        queues.get("body_bytes").and_then(toml::Value::as_integer),
        Some(330 * 1024 * 1024),
        "seven validators, two authenticated non-validator sources, and anonymous delivery each need one isolated body quota"
    );

    let manifest = localnet_genesis_for_opts(&opts);
    let validators: Vec<_> = manifest
        .instructions()
        .filter_map(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<RegisterPublicLaneValidator>()
        })
        .collect();
    assert_eq!(
        validators.len(),
        usize::from(peer_count.get()),
        "expected one public-lane validator per peer"
    );

    let peers = build_peers(
        peer_count.get(),
        opts.seed.as_ref().map(String::as_bytes),
        opts.base_api_port,
        opts.base_p2p_port,
    )
    .expect("test localnet peer key generation should succeed");
    let expected: BTreeSet<_> = peers
        .iter()
        .map(|peer| AccountId::new(peer.public_key.clone()))
        .collect();
    let actual: BTreeSet<_> = validators
        .iter()
        .map(|register| register.validator.clone())
        .collect();
    assert_eq!(actual, expected, "validator roster should match peers");

    assert_localnet_dataspace_catalog_quorum(temp.path(), peer_count);
}

#[test]
fn localnet_body_ingress_budget_enforces_protocol_roster_limit() {
    localnet_sumeragi_body_bytes(MAX_VALIDATORS_PER_HEIGHT)
        .expect("the protocol-maximum roster must remain representable");
    let error = localnet_sumeragi_body_bytes(MAX_VALIDATORS_PER_HEIGHT + 1)
        .expect_err("an oversized roster must fail before capacity arithmetic");
    assert!(
        error
            .to_string()
            .contains("exceeds the Sumeragi v2 protocol maximum"),
        "unexpected error: {error}"
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn nexus_localnet_alias_lanes_bind_dataspaces_and_seed_validators() {
    use std::collections::{BTreeMap, BTreeSet};

    let temp = tempfile::tempdir().expect("tmp dir");
    let peer_count = NonZeroU16::new(4).expect("non-zero");
    let opts = localnet_options(
        (BuildLine::Iroha3, Some(SoraProfile::Nexus), None),
        peer_count,
        Some("localnet-nexus-alias-lanes".to_owned()),
        (DEFAULT_BIND_HOST.to_owned(), DEFAULT_PUBLIC_HOST.to_owned()),
        (32080, 32337),
        temp.path().to_path_buf(),
        (0, Vec::new(), None, SumeragiConsensusMode::Npos),
    );

    generate_localnet(&opts, &mut BufWriter::new(Vec::new())).expect("generate localnet");

    let peer_cfg: toml::Value = toml::from_str(
        &fs::read_to_string(temp.path().join("peer0.toml")).expect("read generated peer config"),
    )
    .expect("parse peer config");
    let nexus = peer_cfg
        .get("nexus")
        .and_then(toml::Value::as_table)
        .expect("nexus table");
    assert_eq!(
        nexus.get("lane_count").and_then(toml::Value::as_integer),
        Some(LOCALNET_NEXUS_ALIAS_LANE_COUNT),
        "nexus profile should declare explicit alias-aware lane count"
    );

    let lane_catalog = nexus
        .get("lane_catalog")
        .and_then(toml::Value::as_array)
        .expect("nexus lane catalog");
    let lanes_by_alias: BTreeMap<_, _> = lane_catalog
        .iter()
        .map(|entry| {
            let entry = entry.as_table().expect("lane entry");
            let alias = entry
                .get("alias")
                .and_then(toml::Value::as_str)
                .expect("lane alias")
                .to_owned();
            let dataspace = entry
                .get("dataspace")
                .and_then(toml::Value::as_str)
                .expect("lane dataspace")
                .to_owned();
            let visibility = entry
                .get("visibility")
                .and_then(toml::Value::as_str)
                .expect("lane visibility")
                .to_owned();
            (alias, (dataspace, visibility))
        })
        .collect();
    assert_eq!(
        lanes_by_alias.get("paynet"),
        Some(&("paynet".to_owned(), "public".to_owned()))
    );
    assert_eq!(
        lanes_by_alias.get("nexus"),
        Some(&("nexus".to_owned(), "public".to_owned()))
    );

    let dataspace_catalog = nexus
        .get("dataspace_catalog")
        .and_then(toml::Value::as_array)
        .expect("nexus dataspace catalog");
    let dataspaces_by_alias: BTreeMap<_, _> = dataspace_catalog
        .iter()
        .map(|entry| {
            let entry = entry.as_table().expect("dataspace entry");
            let alias = entry
                .get("alias")
                .and_then(toml::Value::as_str)
                .expect("dataspace alias")
                .to_owned();
            let id = entry
                .get("id")
                .and_then(toml::Value::as_integer)
                .expect("dataspace id");
            (alias, id)
        })
        .collect();
    assert_eq!(
        dataspaces_by_alias.get("paynet"),
        Some(
            &i64::try_from(LOCALNET_PAYNET_ALIAS_DATASPACE_ID)
                .expect("PAYNET dataspace id fits i64")
        )
    );
    assert_eq!(
        dataspaces_by_alias.get("nexus"),
        Some(
            &i64::try_from(LOCALNET_CBUAE_ALIAS_DATASPACE_ID).expect("CBUAE dataspace id fits i64")
        )
    );

    let manifest = localnet_genesis_for_opts(&opts);
    let mut registrations_by_lane = BTreeMap::<u32, usize>::new();
    let mut activations_by_lane = BTreeMap::<u32, usize>::new();
    for instruction in manifest.instructions() {
        if let Some(register) = instruction
            .as_any()
            .downcast_ref::<RegisterPublicLaneValidator>()
        {
            *registrations_by_lane
                .entry(register.lane_id.as_u32())
                .or_default() += 1;
        }
        if let Some(activate) = instruction
            .as_any()
            .downcast_ref::<ActivatePublicLaneValidator>()
        {
            *activations_by_lane
                .entry(activate.lane_id.as_u32())
                .or_default() += 1;
        }
    }

    let expected_lanes = BTreeSet::from([
        LaneId::SINGLE.as_u32(),
        LOCALNET_PAYNET_ALIAS_LANE_INDEX,
        LOCALNET_CBUAE_ALIAS_LANE_INDEX,
    ]);
    assert_eq!(
        registrations_by_lane
            .keys()
            .copied()
            .collect::<BTreeSet<_>>(),
        expected_lanes,
        "nexus localnet should seed validators for each public alias lane"
    );
    assert_eq!(
        activations_by_lane.keys().copied().collect::<BTreeSet<_>>(),
        expected_lanes,
        "nexus localnet should activate validators for each public alias lane"
    );
    for lane in expected_lanes {
        assert_eq!(
            registrations_by_lane.get(&lane),
            Some(&usize::from(peer_count.get())),
            "expected one validator registration per peer on lane {lane}"
        );
        assert_eq!(
            activations_by_lane.get(&lane),
            Some(&usize::from(peer_count.get())),
            "expected one validator activation per peer on lane {lane}"
        );
    }
}

#[test]
fn private_dataspace_cli_selector_is_typed_and_fail_closed() {
    use clap::Parser as _;

    #[derive(clap::Parser)]
    struct TestArgs {
        #[command(flatten)]
        localnet: Args,
    }

    let parsed = TestArgs::try_parse_from([
        "kagami-localnet-test",
        "--out-dir",
        "/tmp/kagami-localnet-test",
        "--sora-profile",
        "dataspace",
        "--private-dataspace",
        "sbp",
    ])
    .expect("parse typed SBP private dataspace selector");
    assert_eq!(
        resolve_sora_profile(
            parsed.localnet.sora_profile,
            parsed.localnet.private_dataspace,
        )
        .expect("resolve typed SBP private dataspace selector"),
        Some(SoraProfile::PrivateSbp)
    );

    assert!(
        TestArgs::try_parse_from([
            "kagami-localnet-test",
            "--out-dir",
            "/tmp/kagami-localnet-test",
            "--private-dataspace",
            "cbuae",
        ])
        .is_err(),
        "private dataspace selection must require an explicit Sora profile"
    );
    assert!(
        resolve_sora_profile(
            Some(SoraProfileArg::Nexus),
            Some(PrivateDataspaceArg::Cbuae),
        )
        .is_err(),
        "private dataspace selection must reject the public Nexus profile"
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn private_dataspace_profiles_match_the_pk_routing_contract() {
    fn expected_dataspace(
        alias: &str,
        id: i64,
        description: &str,
        fault_tolerance: i64,
    ) -> toml::Value {
        let mut entry = toml::Table::new();
        entry.insert("alias".into(), toml::Value::String(alias.to_owned()));
        entry.insert("id".into(), toml::Value::Integer(id));
        if id != 0 {
            entry.insert(
                "manifest_hash".into(),
                toml::Value::String(localnet_dataspace_manifest_hash(id)),
            );
        }
        entry.insert(
            "description".into(),
            toml::Value::String(description.to_owned()),
        );
        entry.insert(
            "fault_tolerance".into(),
            toml::Value::Integer(fault_tolerance),
        );
        toml::Value::Table(entry)
    }

    fn expected_lane(
        index: i64,
        alias: &str,
        description: &str,
        dataspace: &str,
        visibility: &str,
        governance: Option<&str>,
    ) -> toml::Value {
        let mut entry = toml::Table::new();
        entry.insert("index".into(), toml::Value::Integer(index));
        entry.insert("alias".into(), toml::Value::String(alias.to_owned()));
        entry.insert(
            "description".into(),
            toml::Value::String(description.to_owned()),
        );
        entry.insert(
            "dataspace".into(),
            toml::Value::String(dataspace.to_owned()),
        );
        entry.insert(
            "visibility".into(),
            toml::Value::String(visibility.to_owned()),
        );
        if let Some(governance) = governance {
            entry.insert(
                "governance".into(),
                toml::Value::String(governance.to_owned()),
            );
        }
        entry.insert("metadata".into(), toml::Value::Table(toml::Table::new()));
        toml::Value::Table(entry)
    }

    struct Case {
        profile: SoraProfile,
        alias: &'static str,
        id: i64,
        lane: i64,
        lane_count: i64,
        dataspace_description: &'static str,
        lane_description: &'static str,
        routes: &'static [(&'static str, &'static str, i64, &'static str)],
    }

    const SBP_ROUTES: &[(&str, &str, i64, &str)] = &[
        ("account", "*@sbp", 3, "sbp"),
        ("account", "*@hbl.sbp", 3, "sbp"),
        ("account", "*@ubl.sbp", 3, "sbp"),
        ("instruction", "governance", 1, "governance"),
        ("instruction", "smartcontract::deploy", 2, "zk"),
        ("instruction", "transfer::asset@sbp", 3, "sbp"),
        ("instruction", "transfer::asset@hbl.sbp", 3, "sbp"),
        ("instruction", "transfer::asset@ubl.sbp", 3, "sbp"),
    ];
    const CBUAE_ROUTES: &[(&str, &str, i64, &str)] = &[
        ("account", "*@cbuae", 4, "cbuae"),
        ("instruction", "governance", 1, "governance"),
        ("instruction", "smartcontract::deploy", 2, "zk"),
        ("instruction", "transfer::asset@cbuae", 4, "cbuae"),
    ];
    let cases = [
        Case {
            profile: SoraProfile::PrivateSbp,
            alias: "sbp",
            id: 10,
            lane: 3,
            lane_count: 4,
            dataspace_description: "State Bank of Pakistan dataspace",
            lane_description: "State Bank of Pakistan private lane",
            routes: SBP_ROUTES,
        },
        Case {
            profile: SoraProfile::PrivateCbuae,
            alias: "cbuae",
            id: 12,
            lane: 4,
            lane_count: 5,
            dataspace_description: "CBUAE dataspace",
            lane_description: "CBUAE private lane",
            routes: CBUAE_ROUTES,
        },
    ];

    for case in cases {
        let profile = Some(case.profile);
        let dataspace_catalog = localnet_dataspace_catalog(profile, 1);
        assert_eq!(
            dataspace_catalog,
            vec![
                expected_dataspace("universal", 0, "Single-lane data space", 1),
                expected_dataspace("governance", 1, "Governance proposals and manifests", 1,),
                expected_dataspace("zk", 2, "Zero-knowledge proofs and attachments", 1,),
                expected_dataspace(case.alias, case.id, case.dataspace_description, 1,),
            ],
            "private dataspace catalog must exactly match the canonical PK catalog"
        );

        let (lane_count, lane_catalog) =
            localnet_lane_catalog(profile).expect("private lane catalog");
        assert_eq!(lane_count, case.lane_count);
        assert_eq!(
            lane_catalog,
            vec![
                expected_lane(
                    0,
                    "core",
                    "Primary public lane",
                    "universal",
                    "public",
                    None,
                ),
                expected_lane(
                    1,
                    "governance",
                    "Governance lane",
                    "governance",
                    "public",
                    None,
                ),
                expected_lane(2, "zk", "Zero-knowledge lane", "zk", "public", None,),
                expected_lane(
                    case.lane,
                    case.alias,
                    case.lane_description,
                    case.alias,
                    "restricted",
                    Some("parliament"),
                ),
            ],
            "private lane catalog must exactly match the canonical PK catalog (CBUAE leaves lane 3 sparse)"
        );

        let routing = localnet_routing_policy(profile).expect("private routing policy");
        let observed = routing
            .get("rules")
            .and_then(toml::Value::as_array)
            .expect("private routing rules")
            .iter()
            .map(|rule| {
                let rule = rule.as_table().expect("routing rule table");
                let matcher = rule
                    .get("matcher")
                    .and_then(toml::Value::as_table)
                    .expect("routing matcher");
                let (matcher_kind, matcher_value) = ["account", "instruction"]
                    .into_iter()
                    .find_map(|kind| {
                        matcher
                            .get(kind)
                            .and_then(toml::Value::as_str)
                            .map(|value| (kind.to_owned(), value.to_owned()))
                    })
                    .expect("account or instruction routing matcher");
                (
                    matcher_kind,
                    matcher_value,
                    rule.get("lane")
                        .and_then(toml::Value::as_integer)
                        .expect("routing lane"),
                    rule.get("dataspace")
                        .and_then(toml::Value::as_str)
                        .expect("routing dataspace")
                        .to_owned(),
                )
            })
            .collect::<Vec<_>>();
        let expected = case
            .routes
            .iter()
            .map(|(kind, matcher, lane, dataspace)| {
                (
                    (*kind).to_owned(),
                    (*matcher).to_owned(),
                    *lane,
                    (*dataspace).to_owned(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            observed, expected,
            "routing identity and order must be exact"
        );
        assert_eq!(
            localnet_public_validator_lanes(profile),
            vec![LaneId::SINGLE, LaneId::new(1), LaneId::new(2)],
            "all canonical public lanes, and no restricted lane, must receive public NPoS validator bootstrap"
        );
    }
}
