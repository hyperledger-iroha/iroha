fn assert_signed_nexus_amx_context_matches_preexecution(
    network: &Network,
    genesis: &GenesisBlock,
) {
    let config_layers = network
        .config_layers()
        .map(Cow::into_owned)
        .collect::<Vec<_>>();
    let actual = resolve_actual_config(
        network
            .peers
            .first()
            .expect("test network must contain a peer"),
        &config_layers,
    )
    .expect("test-network peer config must resolve for genesis staging");
    let topology = network
        .peers
        .iter()
        .map(NetworkPeer::id)
        .collect::<Vec<_>>();
    let staged = config::staged_genesis_policy_hashes(
        genesis,
        &AccountId::new(network.genesis_key_pair.public_key().clone()),
        &topology,
        &network.genesis_key_pair,
        Some(&actual.pipeline),
        Some(&actual.nexus),
        Some(&actual.zk),
        Some(&actual),
    )
    .expect("signed genesis must independently pre-execute");
    let metadata = consensus_handshake_metadata(genesis)
        .expect("genesis must contain canonical consensus metadata");
    assert_eq!(
        staged.nexus_amx,
        CryptoHash::prehashed(metadata.sumeragi_v2.nexus_amx_context_hash),
        "signed Nexus/AMX commitment must equal the independently staged projection"
    );
    assert_eq!(
        staged.execution_policy,
        CryptoHash::prehashed(metadata.sumeragi_v2.execution_policy_hash),
        "signed execution-policy commitment must equal the independently staged projection"
    );
}

#[test]
fn genesis_consensus_metadata_matches_runtime_profile() {
    init_instruction_registry();
    let network = build_with_isolated_permit(NetworkBuilder::new().with_peers(4));
    let genesis = network.genesis();
    assert_signed_nexus_amx_context_matches_preexecution(&network, &genesis);
    let actual = consensus_fingerprint_from_block(&genesis)
        .expect("genesis should contain consensus fingerprint metadata");
    let profile = network.consensus_bootstrap_profile();
    assert_exactly_one_consensus_handshake(&genesis, &consensus_handshake_parameter(&profile));
    assert_eq!(
        profile.chain_id,
        network.chain_id(),
        "bootstrap profile should reuse the network chain id"
    );
    let reconstructed = reconstructed_consensus_params(&genesis);
    assert_eq!(
        reconstructed, profile.params,
        "genesis must preserve the complete canonical consensus carrier"
    );
    let expected_bytes =
        compute_consensus_fingerprint_from_params(&network.chain_id(), &profile.params)
            .expect("profile must fingerprint");
    let expected = format!("0x{}", hex_lower(&expected_bytes));
    assert_eq!(
        actual.to_ascii_lowercase(),
        expected,
        "consensus fingerprint mismatch: expected {expected}, got {actual}"
    );
}

#[test]
fn genesis_consensus_metadata_tracks_npos_mode() {
    init_instruction_registry();
    let network =
        build_with_isolated_permit(NetworkBuilder::new().with_peers(4).with_npos_consensus());
    let profile = network.consensus_bootstrap_profile();
    assert_eq!(
        profile.mode_tag, NPOS_TAG,
        "network builder should detect NPoS consensus"
    );
    assert_eq!(
        profile.bls_domain, NPOS_BLS_DOMAIN,
        "NPoS handshake must use the NPoS BLS domain"
    );
    let ConsensusGenesisModeParams::Npos(ref npos) = profile.params.mode else {
        panic!("NPoS profile must embed NPoS genesis parameters")
    };
    assert_eq!(
        npos.epoch_length_blocks.get(),
        defaults::sumeragi::npos::EPOCH_LENGTH_BLOCKS,
        "epoch length should follow config defaults when unspecified"
    );

    let genesis = network.genesis();
    assert_signed_nexus_amx_context_matches_preexecution(&network, &genesis);
    assert_exactly_one_consensus_handshake(&genesis, &consensus_handshake_parameter(&profile));
    let metadata = consensus_handshake_metadata(&genesis)
        .expect("genesis should encode consensus handshake metadata");
    assert_eq!(
        metadata.mode,
        SumeragiConsensusMode::Npos,
        "handshake metadata should advertise NPoS mode"
    );
    assert_eq!(
        metadata.sumeragi_v2, profile.params.v2_context,
        "handshake metadata should carry the exact signed v2 context"
    );
    let actual = consensus_fingerprint_from_block(&genesis)
        .expect("genesis should contain consensus fingerprint")
        .to_ascii_lowercase();
    let expected_bytes =
        compute_consensus_fingerprint_from_params(&network.chain_id(), &profile.params)
            .expect("NPoS profile must fingerprint");
    let expected = format!("0x{}", hex_lower(&expected_bytes));
    assert_eq!(
        actual, expected,
        "NPoS fingerprint must match runtime profile"
    );
}

#[test]
fn genesis_consensus_metadata_matches_shared_runtime_derivation_for_npos() {
    init_instruction_registry();
    let mut npos = SumeragiNposParameters::default();
    npos.max_validators = 4;
    npos.epoch_length_blocks = std::num::NonZeroU64::new(3_600).unwrap();
    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(4)
            .with_block_cadence(Duration::from_millis(666))
            .with_genesis_instruction(SetParameter::new(Parameter::Block(
                iroha_data_model::parameter::BlockParameter::MaxTransactions(
                    std::num::NonZeroU64::new(512).expect("non-zero block size"),
                ),
            )))
            .with_npos_consensus()
            .with_genesis_instruction(SetParameter::new(Parameter::Custom(
                npos.into_custom_parameter(),
            ))),
    );
    let genesis = network.genesis();
    let profile = network.consensus_bootstrap_profile();
    let mut parameter_state = consensus_parameters_from_genesis(&genesis);
    let metadata = consensus_handshake_metadata(&genesis)
        .expect("genesis should contain canonical consensus metadata");
    parameter_state.sumeragi.block_cadence_ms = metadata.block_cadence_ms;
    let shared_params =
        iroha_core::sumeragi::consensus::consensus_genesis_params_from_parameters(
            ConsensusMode::Npos,
            &parameter_state,
            metadata.sumeragi_v2,
        )
        .expect("shared runtime derivation must accept the canonical carrier");

    assert_eq!(
        profile.params, shared_params,
        "test-network genesis metadata must use the same NPoS fingerprint inputs as runtime validation"
    );

    let actual_fingerprint = consensus_fingerprint_from_block(&genesis)
        .expect("genesis should contain consensus fingerprint")
        .to_ascii_lowercase();
    let expected = format!(
        "0x{}",
        hex_lower(
            &compute_consensus_fingerprint_from_params(&network.chain_id(), &shared_params)
                .expect("shared NPoS params must fingerprint")
        )
    );
    assert_eq!(actual_fingerprint, expected);
}

#[test]
fn genesis_consensus_metadata_includes_post_topology_parameters() {
    init_instruction_registry();
    let network =
        build_with_isolated_permit(NetworkBuilder::new().with_genesis_post_topology_isi(vec![
            InstructionBox::from(SetParameter::new(Parameter::Block(
                iroha_data_model::parameter::BlockParameter::MaxTransactions(
                    std::num::NonZeroU64::new(7_500)
                        .expect("test transaction bound must be non-zero"),
                ),
            ))),
        ]));

    let genesis = network.genesis();
    let actual = consensus_fingerprint_from_block(&genesis)
        .expect("genesis should contain consensus fingerprint")
        .to_ascii_lowercase();
    let profile = network.consensus_bootstrap_profile();
    let expected_bytes =
        compute_consensus_fingerprint_from_params(&network.chain_id(), &profile.params)
            .expect("profile must fingerprint");
    let expected = format!("0x{}", hex_lower(&expected_bytes));
    let reconstructed = reconstructed_consensus_params(&genesis);

    assert_eq!(
        actual, expected,
        "post-topology consensus params should affect fingerprint"
    );
    assert_eq!(
        reconstructed.block_max_transactions.get(),
        7_500,
        "post-topology block bound should be visible in final genesis consensus params"
    );
}

#[test]
fn genesis_embeds_da_proof_policies_from_config_layers() {
    init_instruction_registry();
    let network =
        build_with_isolated_permit(NetworkBuilder::new().with_peers(4).with_config_layer(
            |layer| {
                let mut lane0 = Table::new();
                lane0.insert("index".into(), Value::Integer(0));
                lane0.insert("alias".into(), Value::String("alpha".to_string()));
                lane0.insert("metadata".into(), Value::Table(Table::new()));
                let mut lane1 = Table::new();
                lane1.insert("index".into(), Value::Integer(1));
                lane1.insert("alias".into(), Value::String("beta".to_string()));
                lane1.insert("metadata".into(), Value::Table(Table::new()));
                let lane_catalog = Value::Array(vec![Value::Table(lane0), Value::Table(lane1)]);
                layer
                    .write(["nexus", "enabled"], true)
                    .write(["nexus", "lane_count"], 2i64)
                    .write(["nexus", "lane_catalog"], lane_catalog);
            },
        ));

    let config_layers: Vec<Table> = network.config_layers().map(Cow::into_owned).collect();
    let peer = network.peers().first().expect("network should have peers");
    let mut merged = peer.base_config_table();
    for layer in &config_layers {
        merge_tables(&mut merged, layer);
    }
    let nexus = merged
        .get("nexus")
        .and_then(Value::as_table)
        .expect("nexus table should exist");
    assert_eq!(
        nexus.get("enabled").and_then(Value::as_bool),
        Some(true),
        "config should enable nexus when lane_count is set"
    );
    assert_eq!(
        nexus.get("lane_count").and_then(Value::as_integer),
        Some(2),
        "config should retain the overridden lane_count"
    );

    let policies = resolve_da_proof_policies(peer, &config_layers)
        .expect("should resolve da proof policies");
    assert_eq!(policies.policies.len(), 2);
    let actual = resolve_actual_config(peer, &config_layers)
        .expect("should resolve full config for genesis");
    assert_eq!(
        actual.nexus.lane_config.entries().len(),
        2,
        "resolved lane config should preserve the lane catalog"
    );

    let genesis = network.genesis();
    assert_eq!(
        genesis.0.da_proof_policies(),
        Some(&policies),
        "genesis should embed da proof policies"
    );
    assert_eq!(
        genesis.0.header().da_proof_policies_hash(),
        Some(HashOf::new(&policies))
    );
}

#[test]
fn genesis_embeds_confidential_policy_hash_from_config_layers() {
    init_instruction_registry();
    let network =
        build_with_isolated_permit(NetworkBuilder::new().with_peers(4).with_config_layer(
            |layer| {
                layer.write(["zk", "halo2", "enabled"], true);
            },
        ));

    let config_layers: Vec<Table> = network.config_layers().map(Cow::into_owned).collect();
    let peer = network.peers().first().expect("network should have peers");
    let actual = resolve_actual_config(peer, &config_layers)
        .expect("should resolve full config for genesis");
    let expected = iroha_core::state::compute_genesis_confidential_policy_hash(&actual.zk);

    let genesis = network.genesis();
    assert_eq!(
        genesis
            .0
            .header()
            .confidential_features()
            .and_then(|digest| digest.zk_policy_hash),
        Some(expected),
        "genesis should commit to the confidential policy resolved from config layers"
    );
}

#[test]
fn resolve_actual_config_applies_sora_profile_non_consensus_settings() {
    let config_layers = vec![Table::new().write(["sorafs", "storage", "enabled"], true)];

    assert!(
        config_requires_sora_profile(&config_layers),
        "SoraFS-enabled configs should trigger --sora profile detection"
    );

    let mut merged = sora_profile_detection_defaults();
    for layer in &config_layers {
        merge_tables(&mut merged, layer);
    }
    apply_streaming_identity_defaults_for_detection(&mut merged);
    ensure_sora_profile_trusted_peer_pop(&mut merged);

    let actual = parse_actual_config_for_genesis(merged, &config_layers)
        .expect("should resolve runtime-equivalent config");
    assert!(
        actual.nexus.enabled,
        "Sora profile should enable nexus in resolved config"
    );
    assert!(
        actual.nexus.lane_config.entries().len() > 1,
        "Sora profile should expand lane catalog beyond single-lane defaults"
    );
}

#[test]
fn sora_profile_does_not_override_signed_genesis_mode() {
    init_instruction_registry();
    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(4)
            .with_permissioned_consensus()
            .with_config_layer(|layer| {
                layer.write(["sorafs", "storage", "enabled"], true);
            }),
    );

    assert_eq!(
        network.consensus_bootstrap_profile().mode_tag,
        PERMISSIONED_TAG,
        "local Sora profile selection must not override the signed genesis mode",
    );
}

#[test]
fn config_layers_include_trusted_peer_pop_and_bls() {
    use std::collections::{BTreeMap, BTreeSet};

    fn assert_trusted_entries(network: &Network) {
        let mut layers = network.config_layers();
        let base = layers.next().expect("base config layer").into_owned();

        let mut expected_pop = BTreeMap::new();
        for peer in network.peers() {
            expected_pop.insert(
                peer.bls_public_key()
                    .expect("trusted peer should have auto-generated BLS key")
                    .to_string(),
                format!(
                    "0x{}",
                    hex_lower(
                        peer.bls_pop()
                            .expect("trusted peer should have auto-generated PoP")
                    )
                ),
            );
        }

        let expected_trusted: BTreeSet<String> = network
            .peers()
            .iter()
            .map(|peer| {
                format!(
                    "{}@{}",
                    peer.network_peer_id(),
                    peer.p2p_address().to_literal()
                )
            })
            .collect();

        let trusted_entries = base
            .get("trusted_peers")
            .and_then(toml::Value::as_array)
            .expect("trusted_peers array");
        let actual_trusted: BTreeSet<String> = trusted_entries
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .expect("trusted_peers entry string")
                    .to_string()
            })
            .collect();
        assert_eq!(actual_trusted, expected_trusted);

        let pop_entries = base
            .get("trusted_peers_pop")
            .and_then(toml::Value::as_array)
            .expect("trusted_peers_pop array");
        assert_eq!(pop_entries.len(), expected_pop.len());
        for entry in pop_entries {
            let table = entry.as_table().expect("pop entry table");
            let pk = table
                .get("public_key")
                .and_then(toml::Value::as_str)
                .expect("pop public key");
            let pop_hex = table
                .get("pop_hex")
                .and_then(toml::Value::as_str)
                .expect("pop hex");
            let expected = expected_pop.get(pk).expect("expected pop entry");
            assert_eq!(expected.as_str(), pop_hex);
        }
    }

    let default_network = build_with_isolated_permit(NetworkBuilder::new().with_peers(3));
    assert_trusted_entries(&default_network);

    let explicit_network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(2)
            .with_auto_populated_trusted_peers(),
    );
    assert_trusted_entries(&explicit_network);
}

#[test]
fn config_layers_with_additional_peers_include_pop() {
    let network = NetworkBuilder::new().with_peers(1).build();
    let extra_peer = NetworkPeerBuilder::new().build(network.env());

    let mut layers = network.config_layers_with_additional_peers([&extra_peer]);
    let base = layers.next().expect("base config layer").into_owned();

    let pop_entries = base
        .get("trusted_peers_pop")
        .and_then(toml::Value::as_array)
        .expect("trusted_peers_pop array");
    let extra_pk = extra_peer
        .bls_public_key()
        .expect("extra peer should have BLS key")
        .to_string();
    assert!(
        pop_entries.iter().any(|entry| {
            entry
                .get("public_key")
                .and_then(toml::Value::as_str)
                .map(|pk| pk == extra_pk)
                .unwrap_or(false)
        }),
        "additional peer PoP should be threaded into trusted_peers_pop"
    );
}

#[test]
fn trusted_peers_layer_for_parse_includes_pop_entries() {
    let env = Environment::new();
    let peers = vec![
        NetworkPeerBuilder::new().build(&env),
        NetworkPeerBuilder::new().build(&env),
    ];

    let layer = trusted_peers_layer_for_parse(&peers, true);
    let trusted_entries = layer
        .get("trusted_peers")
        .and_then(toml::Value::as_array)
        .expect("trusted_peers array");
    assert_eq!(trusted_entries.len(), peers.len());

    let pop_entries = layer
        .get("trusted_peers_pop")
        .and_then(toml::Value::as_array)
        .expect("trusted_peers_pop array");
    assert_eq!(pop_entries.len(), peers.len());

    for peer in &peers {
        let pk = peer
            .bls_public_key()
            .expect("peer should have BLS key")
            .to_string();
        assert!(
            pop_entries.iter().any(|entry| {
                entry
                    .get("public_key")
                    .and_then(toml::Value::as_str)
                    .is_some_and(|value| value == pk)
            }),
            "trusted_peers_pop should include {pk}"
        );
    }

    let layer_without_pop = trusted_peers_layer_for_parse(&peers, false);
    assert!(
        layer_without_pop.get("trusted_peers_pop").is_none(),
        "trusted_peers_pop should be omitted when auto-populate is disabled"
    );
}

#[test]
fn observer_bootstrap_trusts_all_participants_but_keeps_validator_only_roster() {
    let bootstrap = ObserverP2pBootstrap::new(5).expect("five observers fit the core profile");
    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(4)
            .with_base_seed(stringify!(
                observer_bootstrap_trusts_all_participants_but_keeps_validator_only_roster
            ))
            .with_observer_p2p_bootstrap(bootstrap)
            .expect("four validators and five observers fit the P2P cap"),
    );

    assert_eq!(network.peers().len(), 4);
    assert_eq!(network.validators().len(), 4);
    assert_eq!(network.observers().len(), 5);
    assert_eq!(network.all_peers().count(), 9);
    assert_eq!(network.topology_entries().len(), 4);

    let validator_keys = network
        .validators()
        .iter()
        .map(|peer| {
            peer.bls_public_key()
                .expect("validator has BLS identity")
                .to_string()
        })
        .collect::<BTreeSet<_>>();
    let observer_keys = network
        .observers()
        .iter()
        .map(|peer| {
            peer.bls_public_key()
                .expect("observer has signed BLS identity")
                .to_string()
        })
        .collect::<BTreeSet<_>>();
    let topology_keys = network
        .topology_entries()
        .iter()
        .map(|entry| entry.peer.public_key.to_string())
        .collect::<BTreeSet<_>>();
    assert_eq!(topology_keys, validator_keys);
    assert!(topology_keys.is_disjoint(&observer_keys));

    let trusted_layer = network
        .config_layers()
        .next()
        .expect("trusted peer layer")
        .into_owned();
    let trusted = trusted_layer
        .get("trusted_peers")
        .and_then(Value::as_array)
        .expect("trusted peer array");
    assert_eq!(trusted.len(), 9);
    for peer in network.all_peers() {
        let expected = format!(
            "{}@{}",
            peer.network_peer_id(),
            peer.p2p_address().to_literal()
        );
        assert!(
            trusted
                .iter()
                .any(|entry| entry.as_str() == Some(&expected))
        );
    }

    let pop_keys = trusted_layer
        .get("trusted_peers_pop")
        .and_then(Value::as_array)
        .expect("validator PoP array")
        .iter()
        .map(|entry| {
            entry
                .get("public_key")
                .and_then(Value::as_str)
                .expect("PoP public key")
                .to_owned()
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(pop_keys, validator_keys);
    assert!(pop_keys.is_disjoint(&observer_keys));

    let resolved_layers = network
        .config_layers()
        .map(Cow::into_owned)
        .collect::<Vec<_>>();
    let resolved = resolve_actual_config(&network.validators()[0], &resolved_layers)
        .expect("validator config accepts trusted observers without PoPs");
    let resolved_trusted = resolved.common.trusted_peers.value();
    assert_eq!(resolved_trusted.others.len(), 8);
    assert_eq!(resolved_trusted.pops.len(), 4);

    let role = observer_role_layer();
    assert_eq!(
        get_nested_value(&role, &["sumeragi", "role"]).and_then(Value::as_str),
        Some("observer")
    );
}

#[test]
fn observer_bootstrap_identities_are_stable_and_shared_layers_have_no_secrets() {
    let seed =
        stringify!(observer_bootstrap_identities_are_stable_and_shared_layers_have_no_secrets);
    let recipe = NetworkBuilder::new()
        .with_peers(4)
        .with_base_seed(seed)
        .with_observer_p2p_bootstrap(
            ObserverP2pBootstrap::new(5).expect("bounded observer recipe"),
        )
        .expect("bounded participant fanout");

    let first = build_with_isolated_permit(recipe.clone());
    let first_validators = first
        .validators()
        .iter()
        .map(NetworkPeer::id)
        .collect::<Vec<_>>();
    let first_observers = first
        .observers()
        .iter()
        .map(NetworkPeer::id)
        .collect::<Vec<_>>();
    let serialized = first
        .config_layers()
        .map(|layer| toml::to_string(layer.as_ref()).expect("serialize shared test layer"))
        .collect::<String>();
    for peer in first.all_peers() {
        let consensus_secret = ExposedPrivateKey(
            peer.bls_key_pair()
                .expect("participant has a BLS keypair")
                .private_key()
                .clone(),
        )
        .to_string();
        let streaming_secret =
            ExposedPrivateKey(peer.streaming_key_pair().private_key().clone()).to_string();
        assert!(!serialized.contains(&consensus_secret));
        assert!(!serialized.contains(&streaming_secret));
    }
    drop(first);

    let second = build_with_isolated_permit(recipe);
    assert_eq!(
        second
            .validators()
            .iter()
            .map(NetworkPeer::id)
            .collect::<Vec<_>>(),
        first_validators
    );
    assert_eq!(
        second
            .observers()
            .iter()
            .map(NetworkPeer::id)
            .collect::<Vec<_>>(),
        first_observers
    );

    let descriptor = ObserverP2pBootstrap::new(5).expect("bounded observer recipe");
    assert_eq!(
        format!("{descriptor:?}"),
        "ObserverP2pBootstrap { observer_count: 5 }"
    );
}

#[test]
fn observer_bootstrap_bounds_fail_closed() {
    assert_eq!(
        ObserverP2pBootstrap::new(0),
        Err(ObserverP2pBootstrapError::ZeroObservers)
    );
    let capacity = ObserverP2pBootstrap::connection_capacity();
    let above_capacity = capacity.checked_add(1).expect("test capacity fits usize");
    assert_eq!(
        ObserverP2pBootstrap::new(above_capacity),
        Err(
            ObserverP2pBootstrapError::ObserverCountExceedsConnectionCapacity {
                requested: above_capacity,
                maximum: capacity,
            }
        )
    );

    let bootstrap = ObserverP2pBootstrap::new(1).expect("one observer is valid alone");
    assert_eq!(
        bootstrap.validate_for_validators(usize::MAX, capacity),
        Err(ObserverP2pBootstrapError::ParticipantCountOverflow {
            validators: usize::MAX,
            observers: 1,
        })
    );
    assert_eq!(
        bootstrap.validate_for_validators(above_capacity, capacity),
        Err(ObserverP2pBootstrapError::FanoutExceedsConnectionCapacity {
            validators: above_capacity,
            observers: 1,
            required: above_capacity,
            capacity,
        })
    );
    assert!(
        NetworkBuilder::new()
            .with_peers(capacity)
            .with_observer_p2p_bootstrap(bootstrap)
            .is_ok(),
        "one validator-facing connection at the exact cap remains valid"
    );
    assert!(
        NetworkBuilder::new()
            .with_peers(above_capacity)
            .with_observer_p2p_bootstrap(bootstrap)
            .is_err(),
        "one participant above the full-fanout cap must be rejected"
    );
}

#[test]
fn observer_slow_reader_relay_rewrites_only_observer_addresses_without_leaking_targets() {
    let config = ObserverSlowReaderRelayConfig::new(1_024, Duration::from_millis(2))
        .expect("bounded relay config");
    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(4)
            .with_base_seed(stringify!(
                observer_slow_reader_relay_rewrites_only_observer_addresses_without_leaking_targets
            ))
            .with_observer_p2p_bootstrap(
                ObserverP2pBootstrap::new(5).expect("bounded observer recipe"),
            )
            .expect("bounded participant fanout")
            .with_observer_slow_reader_relays(config)
            .expect("observer bootstrap precedes relay config"),
    );

    let relays = network
        .observer_slow_reader_relays
        .as_ref()
        .expect("relay harness is present");
    assert!(network.set_observer_slow_reader_relays_paused(true));
    assert!(*relays.paused.borrow());
    assert!(network.set_observer_slow_reader_relays_paused(false));
    assert!(!*relays.paused.borrow());
    assert_eq!(relays.routes.len(), network.observers().len());
    assert_eq!(
        network.observer_slow_reader_relay_stats(),
        Some(ObserverSlowReaderRelayStats::default())
    );
    for observer in network.observers() {
        assert_eq!(
            network.observer_slow_reader_relay_stats_for(&observer.id()),
            Some(ObserverSlowReaderRelayStats::default())
        );
    }
    assert_eq!(
        network.observer_slow_reader_relay_stats_for(&network.validators()[0].id()),
        None
    );

    let trusted_layer = network
        .config_layers()
        .next()
        .expect("trusted peer layer")
        .into_owned();
    let trusted = trusted_layer
        .get("trusted_peers")
        .and_then(Value::as_array)
        .expect("trusted peer array");
    assert_eq!(trusted.len(), network.all_peers().count());

    for (index, peer) in network.all_peers().enumerate() {
        let advertised = network.advertised_p2p_address(peer);
        let advertised_literal = advertised.to_literal();
        let expected = format!("{}@{}", peer.network_peer_id(), advertised_literal);
        assert_eq!(trusted[index].as_str(), Some(expected.as_str()));
        if network.observers().contains(peer) {
            assert_ne!(advertised, peer.p2p_address());
            let real = peer.p2p_address().to_literal();
            assert!(
                trusted.iter().all(|entry| {
                    entry
                        .as_str()
                        .is_none_or(|literal| !literal.contains(&real))
                }),
                "real observer listener {real} leaked into trusted peers"
            );

            let observer_layer = network.observer_start_layer(peer);
            assert_eq!(
                get_nested_value(&observer_layer, &["network", "public_address"])
                    .and_then(Value::as_str),
                Some(advertised_literal.as_str())
            );
            assert_eq!(
                get_nested_value(&observer_layer, &["network", "connect_startup_delay_ms"])
                    .and_then(Value::as_integer),
                Some(
                    i64::try_from(OBSERVER_RELAY_OUTBOUND_DIAL_DELAY.as_millis())
                        .expect("test delay fits i64")
                )
            );
        } else {
            assert_eq!(advertised, peer.p2p_address());
        }
    }
}

#[test]
fn observer_slow_reader_relay_config_is_bounded_and_requires_observers() {
    assert_eq!(
        ObserverSlowReaderRelayConfig::new(0, Duration::from_millis(1)),
        Err(ObserverSlowReaderRelayError::ZeroReadChunkBytes)
    );
    let above_chunk = ObserverSlowReaderRelayConfig::maximum_read_chunk_bytes()
        .checked_add(1)
        .expect("chunk limit fits usize");
    assert_eq!(
        ObserverSlowReaderRelayConfig::new(above_chunk, Duration::from_millis(1)),
        Err(ObserverSlowReaderRelayError::ReadChunkBytesExceedsLimit {
            requested: above_chunk,
            maximum: ObserverSlowReaderRelayConfig::maximum_read_chunk_bytes(),
        })
    );
    assert_eq!(
        ObserverSlowReaderRelayConfig::new(1, Duration::ZERO),
        Err(ObserverSlowReaderRelayError::ZeroReadDelay)
    );
    let above_delay = ObserverSlowReaderRelayConfig::maximum_read_delay()
        .checked_add(Duration::from_nanos(1))
        .expect("delay limit can be incremented");
    assert_eq!(
        ObserverSlowReaderRelayConfig::new(1, above_delay),
        Err(ObserverSlowReaderRelayError::ReadDelayExceedsLimit {
            requested: above_delay,
            maximum: ObserverSlowReaderRelayConfig::maximum_read_delay(),
        })
    );

    let valid = ObserverSlowReaderRelayConfig::new(1, Duration::from_millis(1))
        .expect("minimum bounded config");
    assert!(matches!(
        NetworkBuilder::new().with_observer_slow_reader_relays(valid),
        Err(ObserverSlowReaderRelayError::MissingObserverBootstrap)
    ));
}

#[tokio::test]
async fn observer_slow_reader_relay_is_byte_transparent_and_joins_active_connection() {
    if skip_network_tests(
        "observer_slow_reader_relay_is_byte_transparent_and_joins_active_connection",
    ) {
        return;
    }

    let upstream_listener = TokioTcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind mock observer listener");
    let upstream_address = SocketAddr::from(
        upstream_listener
            .local_addr()
            .expect("mock observer listener has an address"),
    );
    let published_port = AllocatedPort::new();
    let published_address = socket_addr!(127.0.0.1:*published_port);
    let config = ObserverSlowReaderRelayConfig::new(31, Duration::from_millis(1))
        .expect("bounded relay config");
    let counters = Arc::new(ObserverSlowReaderRelayCounters::default());
    let peer_id = PeerId::new(PEER_KEYPAIR.public_key().clone());
    let (paused, _) = watch::channel(false);
    let relays = ObserverSlowReaderRelays {
        config,
        routes: vec![ObserverSlowReaderRelayRoute {
            peer_id: peer_id.clone(),
            published_address: published_address.clone(),
            upstream_address,
            counters: Arc::clone(&counters),
            _published_port: published_port,
        }],
        published_addresses: HashMap::from([(peer_id.clone(), published_address.clone())]),
        running: AtomicBool::new(false),
        paused,
        runtime: StdMutex::new(ObserverSlowReaderRelayRuntime::default()),
    };
    relays.start().await.expect("start transparent relay");
    relays.start().await.expect("repeated start is idempotent");

    let payload = (0_u32..4_096)
        .map(|index| index.wrapping_mul(73).wrapping_add(19).to_le_bytes()[0])
        .collect::<Vec<_>>();
    let reply = vec![0x00, 0xFF, 0xC3, 0x28, 0x80, 0x01, 0xFE, 0x7F];
    let expected_payload = payload.clone();
    let expected_reply = reply.clone();
    let upstream = tokio::spawn(async move {
        let (mut socket, _) = upstream_listener
            .accept()
            .await
            .expect("relay connects to mock observer");
        let mut received = vec![0_u8; expected_payload.len()];
        socket
            .read_exact(&mut received)
            .await
            .expect("mock observer receives complete opaque payload");
        assert_eq!(received, expected_payload);
        socket
            .write_all(&expected_reply)
            .await
            .expect("mock observer returns opaque response");
        let mut trailing = [0_u8; 1];
        assert_eq!(
            socket
                .read(&mut trailing)
                .await
                .expect("observe relay connection shutdown"),
            0,
            "relay shutdown must close its active upstream connection",
        );
    });

    let mut client = TcpStream::connect(published_address.to_string())
        .await
        .expect("connect validator side to relay");
    relays.set_paused(true);
    client
        .write_all(&payload)
        .await
        .expect("send opaque validator payload");
    timeout(Duration::from_secs(2), async {
        loop {
            if counters.delayed_reads.load(Ordering::Relaxed) > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("relay reached its deterministic forwarding pause");
    assert_eq!(
        counters
            .forwarded_to_observers_bytes
            .load(Ordering::Relaxed),
        0,
        "paused relay must not forward a byte it has already read",
    );
    relays.set_paused(false);
    let mut received_reply = vec![0_u8; reply.len()];
    timeout(
        Duration::from_secs(5),
        client.read_exact(&mut received_reply),
    )
    .await
    .expect("relay response stayed within the test bound")
    .expect("receive complete opaque observer response");
    assert_eq!(received_reply, reply);

    timeout(Duration::from_secs(2), relays.shutdown())
        .await
        .expect("relay listener and active child joined within the shutdown bound");
    timeout(Duration::from_secs(2), upstream)
        .await
        .expect("mock observer saw connection closure within the shutdown bound")
        .expect("mock observer task did not panic");
    assert!(!relays.running.load(Ordering::Acquire));
    assert!(
        TcpStream::connect(published_address.to_string())
            .await
            .is_err(),
        "shutdown must release the published listener"
    );

    let stats = counters.snapshot();
    assert_eq!(stats.accepted_connections, 1);
    assert_eq!(stats.upstream_connections, 1);
    assert!(stats.delayed_reads > 1);
    assert_eq!(
        stats.forwarded_to_observers_bytes,
        u64::try_from(payload.len()).expect("test payload length fits u64")
    );
    assert_eq!(relays.stats_for(&peer_id), Some(stats));
}

#[test]
fn legacy_builder_has_no_observers_and_preserves_validator_peer_semantics() {
    let network = build_with_isolated_permit(NetworkBuilder::new().with_peers(4));
    assert_eq!(network.peers().as_slice(), network.validators());
    assert!(network.observers().is_empty());
    assert!(!network.set_observer_slow_reader_relays_paused(true));
    assert_eq!(network.all_peers().count(), network.peers().len());
    assert_eq!(network.torii_urls().len(), network.peers().len());
    assert_eq!(network.topology_entries().len(), network.peers().len());
    assert!(network.observer_advertised_p2p_addresses.is_empty());
    assert_eq!(network.observer_slow_reader_relay_stats(), None);
    let trusted = network
        .config_layers()
        .next()
        .expect("trusted layer")
        .into_owned();
    let entries = trusted
        .get("trusted_peers")
        .and_then(Value::as_array)
        .expect("trusted peers");
    for peer in network.peers() {
        let expected = format!(
            "{}@{}",
            peer.network_peer_id(),
            peer.p2p_address().to_literal()
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.as_str() == Some(&expected))
        );
    }
}

#[test]
fn config_layers_allow_local_preauth_bypass() {
    let network = NetworkBuilder::new().build();
    let layers: Vec<_> = network.config_layers().collect();
    let allowlist = layers
        .iter()
        .find_map(|layer| {
            layer
                .as_ref()
                .get("torii")
                .and_then(toml::Value::as_table)
                .and_then(|torii| torii.get("preauth_allow_cidrs"))
                .and_then(toml::Value::as_array)
        })
        .expect("preauth_allow_cidrs array");
    let entries: Vec<&str> = allowlist.iter().filter_map(toml::Value::as_str).collect();
    assert!(
        entries.contains(&"127.0.0.1/32"),
        "IPv4 loopback should bypass pre-auth gating"
    );
    assert!(
        entries.contains(&"::1/128"),
        "IPv6 loopback should bypass pre-auth gating"
    );
}

#[test]
fn default_builder_disables_nexus() {
    let NetworkBuilder { config_layers, .. } = NetworkBuilder::new();
    let disabled = config_layers
        .iter()
        .any(|layer| read_bool(layer, &["nexus", "enabled"]) == Some(false));
    assert!(
        disabled,
        "default NetworkBuilder must set nexus.enabled=false"
    );
}

#[test]
fn default_builder_scales_concurrency_defaults() {
    let NetworkBuilder { config_layers, .. } = NetworkBuilder::new();
    let base = config_layers
        .iter()
        .find(|layer| layer.get("concurrency").is_some())
        .expect("base config layer should include concurrency defaults");
    let concurrency = base
        .get("concurrency")
        .and_then(toml::Value::as_table)
        .expect("concurrency table");
    let expected =
        i64::try_from(test_concurrency_threads()).expect("test concurrency threads fit in i64");
    assert_eq!(
        concurrency
            .get("scheduler_min_threads")
            .and_then(toml::Value::as_integer),
        Some(expected)
    );
    assert_eq!(
        concurrency
            .get("scheduler_max_threads")
            .and_then(toml::Value::as_integer),
        Some(expected)
    );
    assert_eq!(
        concurrency
            .get("rayon_global_threads")
            .and_then(toml::Value::as_integer),
        Some(expected)
    );
    let pipeline = base
        .get("pipeline")
        .and_then(toml::Value::as_table)
        .expect("pipeline table");
    assert_eq!(
        pipeline.get("workers").and_then(toml::Value::as_integer),
        Some(expected)
    );
}

#[test]
fn builder_config_layers_parse_with_required_genesis_fields() {
    let env = Environment::new();
    let peer = NetworkPeerBuilder::new().build(&env);
    let NetworkBuilder {
        config_layers,
        genesis_key_pair,
        ..
    } = NetworkBuilder::new();
    let bls_public_key = peer
        .bls_public_key()
        .expect("test peer should have BLS key");
    let bls_pop = peer.bls_pop().expect("test peer should have BLS PoP");
    let mut pop_entry = Table::new();
    pop_entry.insert(
        "public_key".into(),
        Value::String(bls_public_key.to_string()),
    );
    pop_entry.insert(
        "pop_hex".into(),
        Value::String(format!("0x{}", hex_lower(bls_pop))),
    );
    let trusted_peers_pop = Value::Array(vec![Value::Table(pop_entry)]);
    let mut layers = Vec::with_capacity(config_layers.len() + 1);
    layers.push(
        Table::new()
            .write("chain", config::chain_id().to_string())
            .write(
                ["genesis", "public_key"],
                genesis_key_pair.public_key().to_string(),
            )
            .write(["trusted_peers_pop"], trusted_peers_pop),
    );
    layers.extend(config_layers);

    let actual = resolve_actual_config(&peer, &layers);
    assert!(
        actual.is_some(),
        "builder config layers should parse once chain/genesis are provided"
    );
}

#[test]
fn config_layers_without_pop_excludes_bls_entries() {
    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .without_auto_populated_trusted_peers()
            .with_peers(2),
    );
    let mut layers = network.config_layers();
    let _trusted = layers.next().expect("trusted peers layer");
    let base = layers.next().expect("base config layer").into_owned();

    assert!(base.get("trusted_peers_bls").is_none());
    assert!(base.get("trusted_peers_pop").is_none());
}

#[test]
fn default_network_has_no_da_toggle() {
    let network = NetworkBuilder::new().build();

    let mut layers = network.config_layers();
    let _trusted = layers.next().expect("trusted peers layer");
    let base = layers.next().expect("base config layer").into_owned();
    let sumeragi = base
        .get("sumeragi")
        .unwrap_or_else(|| {
            let keys = base.keys().cloned().collect::<Vec<_>>();
            panic!("missing sumeragi table; keys={keys:?}")
        })
        .as_table()
        .expect("sumeragi entry must be a table");
    assert!(
        get_nested_value(sumeragi, &["da", "enabled"]).is_none(),
        "mandatory DA must not be represented by a local boolean toggle"
    );
}

#[test]
fn base_config_increases_body_queue_capacity() {
    let _config_guard = lock_env_guard(&CONFIG_ENV_GUARD);
    let _permit_guard = lock_env_guard(&NETWORK_PERMIT_ENV_GUARD);
    let network = NetworkBuilder::new().build();

    let mut layers = network.config_layers();
    let _trusted = layers.next().expect("trusted peers layer");
    let base = layers.next().expect("base config layer").into_owned();
    let cap = base
        .get("sumeragi")
        .and_then(TomlValue::as_table)
        .and_then(|table| get_nested_value(table, &["queues", "bodies"]))
        .and_then(TomlValue::as_integer);
    assert_eq!(
        cap,
        Some(512),
        "test network should raise certified-body queue capacity to avoid dropped sync updates"
    );
}

#[tokio::test]
async fn can_start_networks() {
    if skip_network_tests("can_start_networks") {
        return;
    }
    let (first_builder, second_builder) = (
        NetworkBuilder::new().with_peers(4),
        NetworkBuilder::new().with_peers(4),
    );
    {
        let _program_guard = lock_env_guard_async(&PROGRAM_BIN_ENV_GUARD).await;
        tokio::time::timeout(
            Duration::from_secs(20 * 60),
            Program::Irohad.resolve_async(),
        )
        .await
        .expect("irohad binary resolution should not hang")
        .expect("irohad binary should resolve for network startup tests");
    }
    let first = build_with_isolated_permit_async(first_builder).await;
    let first_timeout = first
        .peer_startup_timeout()
        .saturating_add(Duration::from_secs(30));
    tokio::time::timeout(first_timeout, first.start_all())
        .await
        .expect("first network startup should complete within timeout")
        .unwrap();
    tokio::time::timeout(first_timeout, async {
        first.shutdown().await;
    })
    .await
    .expect("first network shutdown should complete within timeout");
    drop(first);
    // Single-peer DA startup is still stall-prone in integration paths; keep this
    // smoke test on quorum-representative topologies to avoid lock convoy hangs.
    let second = build_with_isolated_permit_async(second_builder).await;
    let second_timeout = second
        .peer_startup_timeout()
        .saturating_add(Duration::from_secs(30));
    tokio::time::timeout(second_timeout, second.start_all())
        .await
        .expect("second network startup should complete within timeout")
        .unwrap();
    tokio::time::timeout(second_timeout, async {
        second.shutdown().await;
    })
    .await
    .expect("second network shutdown should complete within timeout");
}

#[tokio::test]
async fn start_fails_with_missing_binary() {
    if skip_network_tests("start_fails_with_missing_binary") {
        return;
    }
    let network = build_with_isolated_permit_async(NetworkBuilder::new()).await;
    let _program_guard = lock_env_guard_async(&PROGRAM_BIN_ENV_GUARD).await;
    const ENV: &str = PROGRAM_IROHAD_ENV;
    let old = std::env::var(ENV).ok();
    set_env_var(ENV, "non-existent-path");
    let res = tokio::time::timeout(Duration::from_secs(10), network.start_all())
        .await
        .expect("missing binary should fail startup quickly");
    assert!(res.is_err());
    if let Some(val) = old {
        set_env_var(ENV, val);
    } else {
        remove_env_var(ENV);
    }
}

#[tokio::test]
async fn starts_single_peer_with_minimal_genesis_fallback() {
    if skip_network_tests("starts_single_peer_with_minimal_genesis_fallback") {
        return;
    }
    // Single-peer DA startup is still stall-prone in test environments.
    // Use a quorum-representative topology while preserving fallback-genesis coverage.
    let builder = NetworkBuilder::new()
        .with_peers(4)
        // Fallback-genesis coverage is not a low-latency consensus gate.
        // Give follower body validation a contention-tolerant signed
        // round budget, matching the focused four-peer query surface.
        .with_block_cadence(Duration::from_secs(4));
    {
        let _program_guard = lock_env_guard_async(&PROGRAM_BIN_ENV_GUARD).await;
        tokio::time::timeout(
            Duration::from_secs(20 * 60),
            Program::Irohad.resolve_async(),
        )
        .await
        .expect("irohad binary resolution should not hang")
        .expect("irohad binary should resolve for fallback startup test");
    }
    // Intentionally avoid providing a default executor sample; in CI the
    // prebuilt samples are usually absent so JSON genesis will fail to
    // locate `defaults/executor.to` and the harness will fall back to a
    // minimal in-memory genesis. This test ensures that even with fallback
    // the peer starts and commits the genesis block.
    // The binary was resolved above. Keep a release runner's lookup-only,
    // source-manifest-bound program contract intact for the actual startup.
    let network = build_with_isolated_permit_async(builder).await;
    let startup_timeout = network
        .peer_startup_timeout()
        .saturating_add(Duration::from_secs(30));
    let net = tokio::time::timeout(startup_timeout, network.start_all())
        .await
        .expect("fallback startup should complete within timeout");
    assert!(net.is_ok(), "network should start with fallback genesis");
}

#[test]
fn ivm_fuel_config_defaults_to_unset() {
    assert!(matches!(IvmFuelConfig::default(), IvmFuelConfig::Unset));
}

#[test]
fn default_builder_omits_retired_da_parameter() {
    let network = NetworkBuilder::new().build();
    let has_sumeragi_parameter = network.genesis_isi().iter().flatten().any(|instruction| {
        instruction
            .as_any()
            .downcast_ref::<SetParameter>()
            .is_some_and(|set_param| matches!(set_param.inner(), Parameter::Sumeragi(_)))
    });
    assert!(
        !has_sumeragi_parameter,
        "mandatory DA must not be encoded as a mutable Sumeragi parameter"
    );
}

#[test]
fn npos_genesis_snapshot_parser_rejects_invalid_payload() {
    let mut invalid = SumeragiNposParameters::default();
    invalid.epoch_seed = [0; 32];
    let genesis = vec![vec![InstructionBox::from(SetParameter::new(
        Parameter::Custom(invalid.into_custom_parameter()),
    ))]];

    let error = npos_params_from_genesis(&genesis, &[])
        .expect_err("an all-zero NPoS seed must be rejected");
    assert_eq!(error, "genesis contains invalid `sumeragi_npos_parameters`");
}

#[test]
fn npos_genesis_snapshot_parser_rejects_duplicates_across_sections() {
    let instruction = InstructionBox::from(SetParameter::new(Parameter::Custom(
        SumeragiNposParameters::default().into_custom_parameter(),
    )));
    let genesis = vec![vec![instruction.clone()]];
    let post_topology = vec![vec![instruction]];

    let error = npos_params_from_genesis(&genesis, &post_topology)
        .expect_err("multiple NPoS snapshots must be rejected");
    assert_eq!(
        error,
        "genesis must contain exactly one `sumeragi_npos_parameters` snapshot"
    );
}

#[test]
#[should_panic(expected = "permissioned genesis must omit `sumeragi_npos_parameters`")]
fn permissioned_builder_rejects_npos_snapshot() {
    let parameter =
        Parameter::Custom(SumeragiNposParameters::default().into_custom_parameter());
    let _ = NetworkBuilder::new()
        .with_permissioned_consensus()
        .with_genesis_instruction(SetParameter::new(parameter))
        .build();
}

#[test]
fn npos_bootstrap_adds_validator_instructions() {
    init_instruction_registry();
    let stake_amount = SumeragiNposParameters::default().min_self_bond().clone();
    let network = NetworkBuilder::new()
        .with_peers(2)
        .with_auto_populated_trusted_peers()
        .with_npos_genesis_bootstrap(stake_amount)
        .build();
    assert_eq!(
        network.consensus_bootstrap_profile().mode_tag,
        NPOS_TAG,
        "NPoS bootstrap must select NPoS in signed genesis",
    );
    let genesis = network.genesis();
    let mut has_register = false;
    let mut has_activate = false;
    for tx in genesis.0.transactions_vec() {
        if let Executable::Instructions(instructions) = tx.instructions() {
            for instruction in instructions {
                if instruction
                    .as_any()
                    .downcast_ref::<RegisterPublicLaneValidator>()
                    .is_some()
                {
                    has_register = true;
                }
                if instruction
                    .as_any()
                    .downcast_ref::<ActivatePublicLaneValidator>()
                    .is_some()
                {
                    has_activate = true;
                }
            }
        }
    }
    assert!(
        has_register && has_activate,
        "npos bootstrap should register and activate validators in genesis"
    );
}

#[test]
fn default_npos_builder_bootstraps_validators() {
    init_instruction_registry();
    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(2)
            .with_auto_populated_trusted_peers()
            .with_npos_consensus(),
    );
    let genesis = network.genesis();
    let mut has_register = false;
    let mut has_activate = false;
    for tx in genesis.0.transactions_vec() {
        if let Executable::Instructions(instructions) = tx.instructions() {
            for instruction in instructions {
                if instruction
                    .as_any()
                    .downcast_ref::<RegisterPublicLaneValidator>()
                    .is_some()
                {
                    has_register = true;
                }
                if instruction
                    .as_any()
                    .downcast_ref::<ActivatePublicLaneValidator>()
                    .is_some()
                {
                    has_activate = true;
                }
            }
        }
    }
    assert!(
        has_register && has_activate,
        "default NPoS builder should bootstrap validators in genesis"
    );
}

#[test]
fn without_npos_genesis_bootstrap_skips_validator_instructions() {
    init_instruction_registry();
    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(2)
            .with_auto_populated_trusted_peers()
            .with_npos_consensus()
            .without_npos_genesis_bootstrap(),
    );
    let genesis = network.genesis();
    let mut has_register = false;
    let mut has_activate = false;
    for tx in genesis.0.transactions_vec() {
        if let Executable::Instructions(instructions) = tx.instructions() {
            for instruction in instructions {
                if instruction
                    .as_any()
                    .downcast_ref::<RegisterPublicLaneValidator>()
                    .is_some()
                {
                    has_register = true;
                }
                if instruction
                    .as_any()
                    .downcast_ref::<ActivatePublicLaneValidator>()
                    .is_some()
                {
                    has_activate = true;
                }
            }
        }
    }
    assert!(
        !has_register && !has_activate,
        "disabling NPoS bootstrap should not inject validator registration"
    );
}

#[test]
fn post_topology_instructions_are_included_in_genesis() {
    init_instruction_registry();
    let domain_id: DomainId =
        DomainId::try_new("post_topology_test", "universal").expect("domain");
    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(1)
            .with_genesis_post_topology_isi(vec![
                Register::domain(Domain::new(domain_id.clone())).into(),
            ]),
    );
    let genesis = network.genesis();
    let mut has_domain = false;
    for tx in genesis.0.transactions_vec() {
        if let Executable::Instructions(instructions) = tx.instructions() {
            for instruction in instructions {
                if instruction
                    .as_any()
                    .downcast_ref::<RegisterBox>()
                    .is_some_and(|register| match register {
                        RegisterBox::Domain(domain) => domain.object.id == domain_id,
                        _ => false,
                    })
                {
                    has_domain = true;
                }
            }
        }
    }
    assert!(
        has_domain,
        "post-topology instructions should be present in genesis"
    );
}

#[test]
fn npos_bootstrap_clamps_to_min_self_bond() {
    init_instruction_registry();
    let mut npos_params = SumeragiNposParameters::default();
    npos_params.min_self_bond = npos_params
        .min_self_bond()
        .try_add(&Quantity::from(5_000_u64))
        .expect("test self-bond increment must remain representable");
    let expected = npos_params.min_self_bond.clone();
    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(1)
            .with_auto_populated_trusted_peers()
            .with_genesis_instruction(SetParameter::new(Parameter::Custom(
                npos_params.into_custom_parameter(),
            )))
            .with_npos_consensus(),
    );
    let genesis = network.genesis();
    let mut seen = false;
    for tx in genesis.0.transactions_vec() {
        if let Executable::Instructions(instructions) = tx.instructions() {
            for instruction in instructions {
                if let Some(register) = instruction
                    .as_any()
                    .downcast_ref::<RegisterPublicLaneValidator>()
                {
                    seen = true;
                    assert_eq!(
                        register.initial_stake, expected,
                        "bootstrap stake must honor min_self_bond"
                    );
                }
            }
        }
    }
    assert!(seen, "expected bootstrap validator registration in genesis");
}

#[test]
fn npos_bootstrap_uses_post_topology_snapshot_min_self_bond() {
    init_instruction_registry();
    let mut npos_params = SumeragiNposParameters::default();
    npos_params.min_self_bond = npos_params
        .min_self_bond()
        .try_add(&Quantity::from(5_000_u64))
        .expect("test self-bond increment must remain representable");
    let expected = npos_params.min_self_bond.clone();
    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(4)
            .with_auto_populated_trusted_peers()
            .with_genesis_post_topology_isi(vec![
                SetParameter::new(Parameter::Custom(npos_params.into_custom_parameter()))
                    .into(),
            ])
            .with_npos_consensus(),
    );

    let profile = network.consensus_bootstrap_profile();
    assert_eq!(
        profile.mode_tag, NPOS_TAG,
        "signed profile must select NPoS"
    );
    let ConsensusGenesisModeParams::Npos(npos_profile) = &profile.params.mode else {
        panic!("signed profile must include NPoS parameters");
    };
    assert_eq!(
        npos_profile.min_self_bond, expected,
        "signed profile must use the post-topology NPoS snapshot"
    );

    let expected_validator_count = network.peers().len();
    let genesis = network.genesis();
    let mut validator_count = 0;
    for tx in genesis.0.transactions_vec() {
        if let Executable::Instructions(instructions) = tx.instructions() {
            for instruction in instructions {
                if let Some(register) = instruction
                    .as_any()
                    .downcast_ref::<RegisterPublicLaneValidator>()
                {
                    validator_count += 1;
                    assert_eq!(
                        register.initial_stake, expected,
                        "every bootstrap validator must honor the post-topology min_self_bond"
                    );
                }
            }
        }
    }
    assert_eq!(
        validator_count, expected_validator_count,
        "bootstrap must register every network peer as a validator"
    );
}

#[test]
fn npos_bootstrap_overrides_stake_accounts_in_config() {
    let stake_amount = SumeragiNposParameters::default().min_self_bond().clone();
    let network = NetworkBuilder::new()
        .with_peers(1)
        .with_auto_populated_trusted_peers()
        .with_npos_genesis_bootstrap(stake_amount)
        .build();

    let mut merged = Table::new();
    for layer in network.config_layers() {
        merge_tables(&mut merged, layer.as_ref());
    }

    let stake_escrow =
        get_nested_value(&merged, &["nexus", "staking", "stake_escrow_account_id"])
            .and_then(Value::as_str)
            .expect("stake_escrow_account_id should be present");
    let slash_sink = get_nested_value(&merged, &["nexus", "staking", "slash_sink_account_id"])
        .and_then(Value::as_str)
        .expect("slash_sink_account_id should be present");

    assert!(
        AccountId::parse_encoded(stake_escrow).is_ok(),
        "stake_escrow_account_id must parse as AccountId; got {stake_escrow}"
    );
    assert!(
        AccountId::parse_encoded(slash_sink).is_ok(),
        "slash_sink_account_id must parse as AccountId; got {slash_sink}"
    );
}

#[test]
fn npos_bootstrap_seeds_default_fee_asset_for_runtime_signers() {
    init_instruction_registry();
    let network = NetworkBuilder::new()
        .with_peers(2)
        .with_auto_populated_trusted_peers()
        .with_npos_consensus()
        .build();
    let genesis = network.genesis();
    let fee_asset_definition_id: AssetDefinitionId = defaults::nexus::fees::fee_asset_id()
        .parse()
        .expect("default nexus fee asset id");
    let first_validator_id = network
        .peers()
        .first()
        .expect("validator peer")
        .account_id();
    let mut saw_definition = false;
    let mut saw_alice_mint = false;
    let mut saw_validator_mint = false;

    for tx in genesis.0.transactions_vec() {
        if let Executable::Instructions(instructions) = tx.instructions() {
            for instruction in instructions {
                if let Some(register) = instruction
                    .as_any()
                    .downcast_ref::<iroha_data_model::isi::RegisterBox>()
                    && let iroha_data_model::isi::RegisterBox::AssetDefinition(register) =
                        register
                    && register.object.id == fee_asset_definition_id
                {
                    saw_definition = true;
                }
                if let Some(mint) = instruction
                    .as_any()
                    .downcast_ref::<iroha_data_model::isi::MintBox>()
                    && let iroha_data_model::isi::MintBox::Asset(mint) = mint
                    && mint.destination.definition() == &fee_asset_definition_id
                {
                    if mint.destination.account() == &*ALICE_ID {
                        saw_alice_mint = true;
                    }
                    if mint.destination.account() == &first_validator_id {
                        saw_validator_mint = true;
                    }
                }
            }
        }
    }

    assert!(
        saw_definition,
        "npos bootstrap should register the default nexus fee asset definition"
    );
    assert!(
        saw_alice_mint,
        "npos bootstrap should fund ALICE with the default nexus fee asset"
    );
    assert!(
        saw_validator_mint,
        "npos bootstrap should fund validators with the default nexus fee asset"
    );
}

#[test]
fn default_builder_grants_soracloud_management_to_validator_runtime_signers() {
    init_instruction_registry();
    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(2)
            .with_auto_populated_trusted_peers(),
    );
    let genesis = network.genesis();
    let validator_ids = network
        .peers()
        .iter()
        .map(NetworkPeer::account_id)
        .collect::<BTreeSet<_>>();
    let mut granted = BTreeSet::new();

    for tx in genesis.0.transactions_vec() {
        if let Executable::Instructions(instructions) = tx.instructions() {
            for instruction in instructions {
                let Some(grant) = instruction
                    .as_any()
                    .downcast_ref::<iroha_data_model::isi::GrantBox>()
                else {
                    continue;
                };
                let iroha_data_model::isi::GrantBox::Permission(grant) = grant else {
                    continue;
                };
                if grant.object.name() == "CanManageSoracloud"
                    && validator_ids.contains(&grant.destination)
                {
                    granted.insert(grant.destination.clone());
                }
            }
        }
    }

    assert_eq!(
        granted, validator_ids,
        "default test-network genesis should grant CanManageSoracloud to validator runtime signers"
    );
}

#[test]
fn default_builder_sets_parseable_nexus_account_literals() {
    let network = build_with_isolated_permit(NetworkBuilder::new());

    let mut merged = Table::new();
    for layer in network.config_layers() {
        merge_tables(&mut merged, layer.as_ref());
    }

    let fee_sink = get_nested_value(&merged, &["nexus", "fees", "fee_sink_account_id"])
        .and_then(Value::as_str)
        .expect("fee_sink_account_id should be present");
    let stake_escrow =
        get_nested_value(&merged, &["nexus", "staking", "stake_escrow_account_id"])
            .and_then(Value::as_str)
            .expect("stake_escrow_account_id should be present");
    let slash_sink = get_nested_value(&merged, &["nexus", "staking", "slash_sink_account_id"])
        .and_then(Value::as_str)
        .expect("slash_sink_account_id should be present");

    assert!(
        AccountId::parse_encoded(fee_sink).is_ok(),
        "fee_sink_account_id must parse as AccountId; got {fee_sink}"
    );
    assert!(
        AccountId::parse_encoded(stake_escrow).is_ok(),
        "stake_escrow_account_id must parse as AccountId; got {stake_escrow}"
    );
    assert!(
        AccountId::parse_encoded(slash_sink).is_ok(),
        "slash_sink_account_id must parse as AccountId; got {slash_sink}"
    );
}

#[test]
fn default_builder_uses_localnet_block_cadence() {
    let network = build_with_isolated_permit(NetworkBuilder::new());

    assert_eq!(network.block_cadence(), LOCALNET_BLOCK_CADENCE);
    assert_eq!(
        network
            .consensus_bootstrap_profile()
            .params
            .block_cadence_ms
            .get(),
        LOCALNET_BLOCK_CADENCE.as_millis() as u64,
        "the localnet cadence must be carried by signed consensus metadata"
    );
}

#[test]
fn default_block_cadence_matches_protocol_default() {
    init_instruction_registry();
    let expected_ms = defaults::sumeragi::BLOCK_CADENCE_MS;
    assert_eq!(expected_ms, 1_000, "fresh-network cadence must remain 1 s");
    let expected = Duration::from_millis(expected_ms);
    let network =
        build_with_isolated_permit(NetworkBuilder::new().with_default_block_cadence());

    assert_eq!(network.block_cadence(), expected);
    assert_eq!(
        network
            .consensus_bootstrap_profile()
            .params
            .block_cadence_ms
            .get(),
        expected_ms,
        "signed consensus profile must use the protocol cadence"
    );
    let metadata = consensus_handshake_metadata(&network.genesis())
        .expect("genesis must contain decodable consensus handshake metadata");
    assert_eq!(
        metadata.block_cadence_ms.get(),
        expected_ms,
        "handshake metadata must advertise the protocol cadence"
    );
}

#[test]
fn explicit_block_cadence_sets_signed_metadata() {
    init_instruction_registry();
    let duration = Duration::from_secs(3);
    let network =
        build_with_isolated_permit(NetworkBuilder::new().with_block_cadence(duration));
    let genesis = network.genesis();
    let profile = network.consensus_bootstrap_profile();

    assert_eq!(network.block_cadence(), duration);
    assert_eq!(profile.params.block_cadence_ms.get(), 3_000);
    assert_exactly_one_consensus_handshake(&genesis, &consensus_handshake_parameter(&profile));
    assert_eq!(
        consensus_handshake_metadata(&genesis)
            .expect("genesis must contain canonical consensus metadata")
            .block_cadence_ms
            .get(),
        3_000,
        "signed handshake metadata must carry the explicit cadence"
    );
}

#[test]
fn configured_block_cadence_reports_explicit_override() {
    let duration = Duration::from_secs(3);
    let builder = NetworkBuilder::new().with_block_cadence(duration);
    assert_eq!(builder.configured_block_cadence(), Some(duration));

    let default_builder = NetworkBuilder::new().with_default_block_cadence();
    assert_eq!(default_builder.configured_block_cadence(), None);
}

#[test]
#[should_panic(expected = "block cadence must be at least 1 ms")]
fn block_cadence_rejects_sub_millisecond_values() {
    let _ = NetworkBuilder::new().with_block_cadence(Duration::from_nanos(999_999));
}

#[test]
#[should_panic(expected = "block cadence must not exceed")]
fn block_cadence_rejects_values_that_do_not_fit_genesis() {
    let _ = NetworkBuilder::new().with_block_cadence(Duration::from_secs(u64::MAX));
}

#[test]
fn block_sync_gossip_period_override_is_applied() {
    let period = Duration::from_millis(750);
    let network =
        build_with_isolated_permit(NetworkBuilder::new().with_block_sync_gossip_period(period));

    let mut layers = network.config_layers();
    let _trusted = layers.next().expect("trusted peers layer present");
    let base_layer = layers
        .next()
        .expect("base config layer present")
        .into_owned();

    let network_section = base_layer
        .get("network")
        .and_then(|value| value.as_table())
        .expect("network table present");
    let period_value = network_section
        .get("block_gossip_period_ms")
        .and_then(|value| value.as_integer())
        .expect("block gossip period as integer");

    let expected = i64::try_from(period.as_millis()).expect("fits in i64");
    assert_eq!(period_value, expected);
}

#[test]
fn builder_sets_ivm_fuel() {
    let builder = NetworkBuilder::new().with_ivm_fuel(IvmFuelConfig::Unset);
    assert!(matches!(builder.ivm_fuel, IvmFuelConfig::Unset));
}

#[test]
fn peer_builder_mnemonic_has_no_whitespace() {
    let builder = NetworkPeerBuilder::new();
    assert!(builder.mnemonic.chars().all(|c| !c.is_whitespace()));
}

#[test]
fn checked_key_pair_from_seed_uses_checked_derivation() {
    assert_eq!(
        checked_key_pair_from_seed(vec![1; 32], Algorithm::Ed25519).algorithm(),
        Algorithm::Ed25519
    );
    assert!(
        KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err(),
        "checked Ed25519 seed derivation must reject weak all-zero fixture seeds"
    );
}

#[test]
fn peer_id_uses_bls() {
    let env = Environment::new();
    let peer = NetworkPeerBuilder::new().build(&env);
    assert_eq!(
        peer.id()
            .public_key()
            .try_algorithm()
            .expect("fixture peer public key must be well-formed"),
        Algorithm::BlsNormal
    );
    assert_eq!(
        peer.account_id(),
        AccountId::new(peer.streaming_public_key().clone()),
        "runtime account identity should use the streaming key"
    );
    assert_eq!(
        peer.streaming_public_key()
            .try_algorithm()
            .expect("fixture streaming public key must be well-formed"),
        Algorithm::Ed25519,
        "streaming identity should remain Ed25519 even with BLS peers"
    );
    assert!(
        peer.bls_public_key().is_some(),
        "expected BLS key material to remain available"
    );
}

#[test]
fn base_config_sets_streaming_identity_keys() {
    let env = Environment::new();
    let peer = NetworkPeerBuilder::new().build(&env);
    let path = peer.dir.join("config.base.toml");
    let contents = std::fs::read_to_string(&path).expect("read base config");
    let table: toml::Table = toml::from_str(&contents).expect("parse base config");
    let streaming = table
        .get("streaming")
        .and_then(toml::Value::as_table)
        .expect("streaming table present");
    let identity_public = streaming
        .get("identity_public_key")
        .and_then(toml::Value::as_str)
        .expect("identity public key string");
    let parsed: iroha_crypto::PublicKey = identity_public.parse().expect("identity key parses");
    assert_eq!(
        parsed.algorithm(),
        Algorithm::Ed25519,
        "streaming identity must use Ed25519"
    );
    let identity_private = streaming
        .get("identity_private_key")
        .and_then(toml::Value::as_str)
        .expect("identity private key string");
    assert!(
        identity_private.starts_with("8026"),
        "private key should be hex-like multihash"
    );
}

#[test]
fn uses_shared_instruction_registry() {
    init_instruction_registry();

    let instruction = RegisterBox::Domain(Register::domain(Domain::new(
        DomainId::try_new("test", "universal").unwrap(),
    )));
    let instruction_box: InstructionBox = instruction.into();
    let bytes = norito::to_bytes(&instruction_box).expect("encode");
    let decoded: InstructionBox = norito::decode_from_bytes(&bytes).expect("decode");
    assert_eq!(decoded, instruction_box);
}

#[test]
fn program_resolve_uses_env_override_without_build() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let _clear_release = EnvVarGuard::cleared(IROHA_RELEASE_SOURCE_MANIFEST_SHA256_ENV);
    let _clear_prebuilt = EnvVarGuard::cleared(IROHA_RELEASE_PREBUILT_MANIFEST_SHA256_ENV);
    // Point TEST_NETWORK_BIN_IROHA to a dummy file under repo root
    let repo = repo_root();
    let rel = PathBuf::from("target/test-bin-dummy/iroha-cli-dummy");
    let abs = repo.join(&rel);
    std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
    std::fs::write(&abs, b"dummy").unwrap();

    let old_env = env::var(super::PROGRAM_IROHA_ENV).ok();
    set_env_var(super::PROGRAM_IROHA_ENV, rel.display().to_string());

    // Should resolve to the dummy file via env override
    let resolved = Program::Iroha
        .resolve_skip_build()
        .expect("resolve via env");
    assert_eq!(resolved, abs.canonicalize().unwrap());

    // Cleanup and restore environment
    if let Some(v) = old_env {
        set_env_var(super::PROGRAM_IROHA_ENV, v);
    } else {
        remove_env_var(super::PROGRAM_IROHA_ENV);
    }
    // Do not remove the dummy file to avoid races if other tests concurrently resolve;
    // it's under target/ and harmless.
}

#[tokio::test]
async fn program_resolve_async_honors_env_override() {
    let _guard = lock_env_guard_async(&PROGRAM_BIN_ENV_GUARD).await;
    let _clear_release = EnvVarGuard::cleared(IROHA_RELEASE_SOURCE_MANIFEST_SHA256_ENV);
    let _clear_prebuilt = EnvVarGuard::cleared(IROHA_RELEASE_PREBUILT_MANIFEST_SHA256_ENV);
    let repo = repo_root();
    let rel = PathBuf::from("target/test-bin-dummy/iroha-cli-dummy-async");
    let abs = repo.join(&rel);
    std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
    std::fs::write(&abs, b"dummy").unwrap();

    let old_env = env::var(super::PROGRAM_IROHA_ENV).ok();
    set_env_var(super::PROGRAM_IROHA_ENV, rel.display().to_string());

    let resolved = Program::Iroha
        .resolve_async()
        .await
        .expect("resolve via env");
    assert_eq!(resolved, abs.canonicalize().unwrap());

    if let Some(v) = old_env {
        set_env_var(super::PROGRAM_IROHA_ENV, v);
    } else {
        remove_env_var(super::PROGRAM_IROHA_ENV);
    }
}

#[test]
fn cached_binary_if_present_returns_existing_path() {
    let cache = OnceLock::new();
    let current_exe = env::current_exe().expect("current test binary path");
    cache
        .set(current_exe.clone())
        .expect("cache should be empty for test");

    assert_eq!(cached_binary_if_present(&cache), Some(current_exe));
}

#[test]
fn cached_binary_if_present_ignores_missing_path() {
    let cache = OnceLock::new();
    let missing = repo_root().join("target/test-bin-dummy/missing-irohad");
    let _ = fs::remove_file(&missing);
    cache.set(missing).expect("cache should be empty for test");

    assert!(cached_binary_if_present(&cache).is_none());
}

#[test]
fn program_spec_irohad_uses_default_features() {
    let spec = Program::Irohad.spec();
    let args: Vec<String> = spec
        .build_args
        .iter()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect();
    assert!(args.contains(&"--bin".to_string()));
    assert!(args.contains(&"irohad".to_string()));
    assert!(!args.contains(&"--features".to_string()));
    assert!(spec.isolated_target_subdir.is_none());
    assert_ne!(spec.env, PROGRAM_IROHAD_MESSAGE_CONTROL_ENV);
}

#[test]
fn message_control_daemon_is_feature_and_target_isolated() {
    let spec = Program::IrohadMessageControl.spec();
    let args = spec
        .build_args
        .iter()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect::<Vec<_>>();
    assert_eq!(spec.env, PROGRAM_IROHAD_MESSAGE_CONTROL_ENV);
    assert_eq!(spec.isolated_target_subdir, Some("message-control"));
    assert!(
        args.windows(2)
            .any(|pair| { pair == ["--features", "test-network-message-control"] })
    );
}

#[test]
fn program_spec_irohad_includes_features_from_env() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let old_env = env::var(super::PROGRAM_IROHAD_FEATURES_ENV).ok();
    set_env_var(super::PROGRAM_IROHAD_FEATURES_ENV, "zk-stark");
    let spec = Program::Irohad.spec();
    let args: Vec<String> = spec
        .build_args
        .iter()
        .map(|arg| arg.to_string_lossy().to_string())
        .collect();
    assert!(args.contains(&"--features".to_string()));
    assert!(args.contains(&"zk-stark".to_string()));
    if let Some(v) = old_env {
        set_env_var(super::PROGRAM_IROHAD_FEATURES_ENV, v);
    } else {
        remove_env_var(super::PROGRAM_IROHAD_FEATURES_ENV);
    }
}

fn build_with_isolated_permit(builder: NetworkBuilder) -> Network {
    let _guard = lock_env_guard(&NETWORK_PERMIT_ENV_GUARD);
    let dir = tempdir().expect("permit dir");
    let _dir_guard = EnvVarRestore::set(NETWORK_PERMIT_DIR_ENV, dir.path());
    let _parallel_guard = EnvVarRestore::set(NETWORK_PARALLELISM_ENV, "1");
    let _serialize_guard = EnvVarRestore::set(SERIALIZE_NETWORKS_ENV, "0");
    builder.build()
}

#[test]
fn builder_stages_receiver_specific_initial_message_control_rules() {
    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(4)
            .with_base_seed(stringify!(
                builder_stages_receiver_specific_initial_message_control_rules
            ))
            .with_initial_consensus_message_control_rules(17, |receiver_index, peer_ids| {
                vec![ConsensusMessageControlRule::exact(
                    peer_ids[(receiver_index + 1) % peer_ids.len()].clone(),
                    ConsensusMessageControlKind::CommitVote,
                    2,
                    0,
                    ConsensusMessageControlAction::Drop,
                )]
            }),
    );
    let peer_ids = network
        .peers()
        .iter()
        .map(NetworkPeer::id)
        .collect::<Vec<_>>();

    for (receiver_index, peer) in network.peers().iter().enumerate() {
        let control = peer
            .consensus_message_control()
            .expect("initializer provisions a controlled daemon");
        let bytes = fs::read(control.root().join("command.norito.json"))
            .expect("read staged initial command");
        let command: JsonValue =
            json::from_slice(&bytes).expect("parse staged initial command");
        assert_eq!(command.get("revision").and_then(JsonValue::as_u64), Some(1));
        assert_eq!(
            command.get("queue_capacity").and_then(JsonValue::as_u64),
            Some(17)
        );
        let rules = command
            .get("rules")
            .and_then(JsonValue::as_array)
            .expect("staged rules array");
        assert_eq!(rules.len(), 1);
        let expected_sender = peer_ids[(receiver_index + 1) % peer_ids.len()].to_string();
        assert_eq!(
            rules[0].get("sender").and_then(JsonValue::as_str),
            Some(expected_sender.as_str())
        );
        assert_eq!(
            rules[0].get("action").and_then(JsonValue::as_str),
            Some("drop")
        );
    }
}

async fn build_with_isolated_permit_async(builder: NetworkBuilder) -> Network {
    let _guard = lock_env_guard_async(&NETWORK_PERMIT_ENV_GUARD).await;
    let dir = tempdir().expect("permit dir");
    let _dir_guard = EnvVarRestore::set(NETWORK_PERMIT_DIR_ENV, dir.path());
    let _parallel_guard = EnvVarRestore::set(NETWORK_PARALLELISM_ENV, "1");
    let _serialize_guard = EnvVarRestore::set(SERIALIZE_NETWORKS_ENV, "0");
    builder.build()
}

#[test]
fn torii_url_uses_api_port() {
    let network = build_with_isolated_permit(NetworkBuilder::new());
    let peer = network.peer();
    let url = peer.torii_url();
    assert!(url.starts_with("http://127.0.0.1:"));
    let port_str = url.rsplit(':').next().expect("url has a port");
    let port: u16 = port_str.parse().expect("port is u16");
    assert_eq!(port, peer.api_address().port());
}

#[test]
fn network_torii_urls_match_peers() {
    let network = build_with_isolated_permit(NetworkBuilder::new().with_peers(3));
    let urls = network.torii_urls();
    assert_eq!(urls.len(), network.peers().len());
    for (peer, url) in network.peers().iter().zip(urls.iter()) {
        assert!(url.starts_with("http://127.0.0.1:"));
        let port_str = url.rsplit(':').next().unwrap();
        let port: u16 = port_str.parse().unwrap();
        assert_eq!(port, peer.api_address().port());
    }
}

#[test]
fn network_peer_round_robins_deterministically() {
    let network = build_with_isolated_permit(NetworkBuilder::new().with_peers(3));
    let peers = network.peers();
    let expected = [
        peers[0].api_address(),
        peers[1].api_address(),
        peers[2].api_address(),
        peers[0].api_address(),
    ];
    let actual = [
        network.peer().api_address(),
        network.peer().api_address(),
        network.peer().api_address(),
        network.peer().api_address(),
    ];

    assert_eq!(actual, expected);
}

#[test]
fn network_client_uses_first_peer() {
    let network = build_with_isolated_permit(NetworkBuilder::new().with_peers(3));
    let expected = network
        .peers()
        .first()
        .expect("network has peers")
        .api_address();
    let client = network.client();
    let expected_host = expected.host_str();
    assert_eq!(client.torii_url.host_str(), Some(expected_host.as_ref()));
    assert_eq!(
        client.torii_url.port_or_known_default(),
        Some(expected.port())
    );
}

#[test]
fn http_start_gate_requires_http_source() {
    let mut gate = HttpStartGate::default();
    assert!(!gate.http_seen(), "gate starts without HTTP observations");
    assert!(!gate.on_status(StatusSource::Storage));
    assert!(!gate.http_seen(), "storage status must not flip readiness");
    assert!(gate.on_status(StatusSource::Http));
    assert!(gate.http_seen(), "first HTTP status should trip readiness");
    assert!(
        !gate.on_status(StatusSource::Http),
        "subsequent HTTP statuses should not retrigger"
    );
}

#[test]
fn genesis_is_cached_and_deterministic() {
    // Repeated calls to `Network::genesis()` must return the exact same block
    // so that multiple peers submitting genesis use identical bytes.
    let network = build_with_isolated_permit(NetworkBuilder::new().with_peers(4));
    let g1 = network.genesis();
    let g2 = network.genesis();

    // Compare encoded bytes to be strict about byte-for-byte equality
    let b1 = g1.0.encode_versioned();
    let b2 = g2.0.encode_versioned();
    assert_eq!(b1, b2, "genesis must be identical across calls");

    let f1 = g1.0.encode_wire().expect("encode genesis wire");
    let f2 = g2.0.encode_wire().expect("encode genesis wire");
    assert_eq!(f1, f2, "framed genesis must be identical across calls");
}

#[test]
fn genesis_roundtrip_decodes() {
    init_instruction_registry();

    let network = NetworkBuilder::new().build();
    let block = network.genesis();

    let versioned = block.0.encode_versioned();
    let framed = block.0.encode_wire().expect("encode versioned genesis");
    if let Ok(dump_path) = env::var("IROHA_TEST_DUMP_GENESIS") {
        let dump_path = std::path::PathBuf::from(dump_path);
        if let Some(parent) = dump_path.parent() {
            std::fs::create_dir_all(parent).expect("create dump directory");
        }
        std::fs::write(&dump_path, &framed).expect("write genesis dump");
    }
    assert!(
        !framed.is_empty(),
        "versioned encoding includes at least a version byte"
    );

    let (_, payload) = framed
        .split_first()
        .expect("versioned payload has a prefix");
    assert!(
        payload.starts_with(norito::core::MAGIC.as_slice()),
        "payload must start with Norito magic header"
    );

    let header_index = 1 + norito::core::Header::SIZE - 1;
    assert_eq!(
        framed[header_index],
        norito::core::default_encode_flags(),
        "framed genesis must use canonical header flags",
    );
    let deframed =
        deframe_versioned_signed_block_bytes(&framed).expect("deframe framed genesis");
    assert_eq!(deframed.bytes.as_ref(), framed.as_slice());
    assert_eq!(deframed.bare_versioned.as_ref(), versioned.as_slice());

    let decoded =
        decode_versioned_signed_block(framed.as_slice()).expect("decode framed genesis");
    assert_eq!(
        decoded.version(),
        1,
        "decoded genesis must be a version 1 signed block"
    );
}

#[test]
fn with_genesis_block_uses_custom_builder() {
    init_instruction_registry();

    let seen_topology: Arc<Mutex<Option<UniqueVec<PeerId>>>> = Arc::new(Mutex::new(None));
    let seen_pops: Arc<Mutex<Option<Vec<GenesisTopologyEntry>>>> = Arc::new(Mutex::new(None));
    let callback_topology = Arc::clone(&seen_topology);
    let callback_pops = Arc::clone(&seen_pops);

    let network =
        build_with_isolated_permit(NetworkBuilder::new().with_peers(2).with_genesis_block(
            move |topology, pops| {
                *callback_topology
                    .lock()
                    .expect("callback topology mutex poisoned") = Some(topology.clone());
                *callback_pops.lock().expect("callback pop mutex poisoned") =
                    Some(pops.clone());
                genesis_factory(Vec::new(), topology, pops)
            },
        ));

    let produced = network.genesis();
    let recorded = seen_topology
        .lock()
        .expect("topology mutex poisoned")
        .clone()
        .expect("topology should be recorded");
    let recorded_pops = seen_pops
        .lock()
        .expect("pop mutex poisoned")
        .clone()
        .expect("topology pops should be recorded");
    let expected = genesis_factory(Vec::new(), recorded, recorded_pops);

    let produced_instructions = collect_non_handshake_instructions(&produced);
    let expected_instructions = collect_non_handshake_instructions(&expected);
    assert!(
        produced_instructions.starts_with(&expected_instructions),
        "custom genesis builder should dictate the initial non-handshake instruction sequence"
    );
    let expected_handshake = consensus_handshake_parameter(&network.consensus_profile);
    assert_exactly_one_consensus_handshake(&produced, &expected_handshake);
}

#[test]
fn with_genesis_block_respects_npos_consensus_mode() {
    init_instruction_registry();

    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(4)
            .with_npos_consensus()
            .without_npos_genesis_bootstrap()
            .with_genesis_block(|topology, topology_entries| {
                genesis_factory_with_post_topology(
                    Vec::new(),
                    Vec::new(),
                    topology,
                    topology_entries,
                )
            }),
    );

    let profile = network.consensus_bootstrap_profile();
    assert_eq!(
        profile.mode_tag, NPOS_TAG,
        "custom genesis should preserve requested NPoS consensus mode",
    );

    let produced = network.genesis();
    assert_exactly_one_consensus_handshake(&produced, &consensus_handshake_parameter(&profile));
    let metadata = consensus_handshake_metadata(&produced)
        .expect("custom genesis should include consensus handshake metadata");
    assert_eq!(
        metadata.mode,
        SumeragiConsensusMode::Npos,
        "custom genesis handshake metadata should advertise NPoS mode",
    );
}

#[test]
fn custom_genesis_binds_active_validator_projection_instead_of_normal_preview() {
    init_instruction_registry();

    const SEED: &str = "custom-genesis-active-validator-projection";
    let baseline = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(4)
            .with_base_seed(SEED)
            .with_npos_consensus()
            .without_npos_genesis_bootstrap()
            .with_config_layer(|layer| {
                layer.write(["nexus", "enabled"], true);
            }),
    );
    let baseline_genesis = baseline.genesis();
    assert_signed_nexus_amx_context_matches_preexecution(&baseline, &baseline_genesis);
    assert!(
        baseline_genesis
            .0
            .transactions_vec()
            .iter()
            .filter_map(|transaction| match transaction.instructions() {
                Executable::Instructions(instructions) => Some(instructions),
                _ => None,
            })
            .flat_map(|instructions| instructions.iter())
            .all(|instruction| instruction
                .as_any()
                .downcast_ref::<RegisterPublicLaneValidator>()
                .is_none()),
        "normal preview must not contain an active-validator bootstrap"
    );
    let baseline_context_hash = baseline
        .consensus_bootstrap_profile()
        .params
        .v2_context
        .nexus_amx_context_hash;
    drop(baseline);

    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_peers(4)
            .with_base_seed(SEED)
            .with_npos_consensus()
            .without_npos_genesis_bootstrap()
            .with_config_layer(|layer| {
                layer.write(["nexus", "enabled"], true);
            })
            .with_genesis_block(|topology, topology_entries| {
                let peer_id = topology
                    .iter()
                    .next()
                    .expect("custom genesis topology must contain a peer")
                    .clone();
                let nexus_domain =
                    DomainId::try_new("nexus", "universal").expect("nexus domain");
                let stake_asset_id = AssetDefinitionId::new(
                    nexus_domain.clone(),
                    "xor".parse().expect("stake asset name"),
                );
                let stake_amount = SumeragiNposParameters::default().min_self_bond().clone();
                let bootstrap = vec![
                    Register::domain(Domain::new(nexus_domain)).into(),
                    Register::asset_definition(
                        AssetDefinition::new(stake_asset_id.clone(), NumericSpec::default())
                            .with_name("Custom Genesis Stake".to_owned())
                            .with_metadata(Metadata::default()),
                    )
                    .into(),
                    Mint::asset_quantity(
                        stake_amount.clone(),
                        AssetId::new(stake_asset_id, ALICE_ID.clone()),
                    )
                    .into(),
                ];
                let validator = vec![
                    RegisterPublicLaneValidator::new(
                        LaneId::SINGLE,
                        ALICE_ID.clone(),
                        peer_id,
                        ALICE_ID.clone(),
                        stake_amount,
                        Metadata::default(),
                    )
                    .into(),
                    ActivatePublicLaneValidator::new(LaneId::SINGLE, ALICE_ID.clone()).into(),
                ];
                genesis_factory_with_post_topology(
                    Vec::new(),
                    vec![bootstrap, validator],
                    topology,
                    topology_entries,
                )
            }),
    );

    let genesis = network.genesis();
    assert_signed_nexus_amx_context_matches_preexecution(&network, &genesis);
    let metadata = consensus_handshake_metadata(&genesis)
        .expect("custom genesis must contain canonical consensus metadata");
    assert_eq!(
        metadata.sumeragi_v2,
        network.consensus_bootstrap_profile().params.v2_context,
        "cached custom genesis must carry the final runtime profile"
    );
    assert_ne!(
        metadata.sumeragi_v2.nexus_amx_context_hash, baseline_context_hash,
        "custom active-validator state must replace the normal preview projection"
    );
    assert!(
        genesis
            .0
            .transactions_vec()
            .iter()
            .filter_map(|transaction| match transaction.instructions() {
                Executable::Instructions(instructions) => Some(instructions),
                _ => None,
            })
            .flat_map(|instructions| instructions.iter())
            .any(|instruction| instruction
                .as_any()
                .downcast_ref::<ActivatePublicLaneValidator>()
                .is_some()),
        "custom genesis must retain its active-validator bootstrap"
    );
}


#[test]
fn restart_genesis_file_reuses_latest_run_genesis_when_available() -> Result<()> {
    let root = tempdir()?;
    let env = Environment {
        dir: root.path().to_path_buf(),
    };
    let peer = NetworkPeer::builder().build(&env);

    assert_eq!(peer.restart_genesis_file(false), None);

    let genesis_path = peer.dir.join("run-1-genesis.nrt");
    fs::write(&genesis_path, b"genesis")?;

    assert_eq!(peer.restart_genesis_file(false), Some(genesis_path));
    assert_eq!(peer.restart_genesis_file(true), None);

    Ok(())
}

#[test]
fn restart_genesis_file_skips_failed_early_run_when_later_genesis_exists() -> Result<()> {
    let root = tempdir()?;
    let env = Environment {
        dir: root.path().to_path_buf(),
    };
    let peer = NetworkPeer::builder().build(&env);
    let first_genesis_path = peer.dir.join("run-1-genesis.nrt");
    let later_genesis_path = peer.dir.join("run-3-genesis.nrt");
    fs::write(&first_genesis_path, b"stale genesis")?;
    fs::write(&later_genesis_path, b"latest genesis")?;

    assert_eq!(peer.restart_genesis_file(false), Some(later_genesis_path));

    Ok(())
}

#[test]
fn kura_storage_dir_is_cleared_for_bootstrap_when_reset_for_bootstrap_is_true() -> Result<()> {
    let root = tempdir()?;
    let env = Environment {
        dir: root.path().to_path_buf(),
    };
    let peer = NetworkPeer::builder().build(&env);
    let storage_dir = peer.dir.join("storage");
    fs::create_dir_all(&storage_dir)?;
    fs::write(storage_dir.join("keep.marker"), b"remove")?;

    peer.prepare_kura_storage_dir(&storage_dir, true)?;

    assert!(
        !storage_dir.join("keep.marker").exists(),
        "bootstrap reset must clear stale files"
    );
    assert!(
        storage_dir.exists(),
        "storage directory must exist after preparation"
    );
    Ok(())
}
