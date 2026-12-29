mod manifest_crypto_checks {
    use std::sync::Arc;

    use super::*;
    use iroha_config::base::toml::TomlSource;
    use iroha_core::{kura::Kura, query::store::LiveQueryStore};
    use iroha_genesis::{GenesisBuilder, GenesisTopologyEntry, ManifestCrypto};

    fn sample_manifest() -> RawGenesisTransaction {
        GenesisBuilder::new_without_executor(ChainId::from("test-chain"), PathBuf::from("."))
            .build_raw()
    }

    fn sample_config_table() -> toml::Table {
        toml::toml! {
            chain = "00000000-0000-0000-0000-000000000000"
            public_key = "ea01309060D021340617E9554CCBC2CF3CC3DB922A9BA323ABDF7C271FCC6EF69BE7A8DEBCA7D9E96C0F0089ABA22CDAADE4A2"
            private_key = "8926201CA347641228C3B79AA43839DEDC85FA51C0E8B9B6A00F6B0D6B0423E902973F"
            trusted_peers_pop = [
              { public_key = "ea01309060D021340617E9554CCBC2CF3CC3DB922A9BA323ABDF7C271FCC6EF69BE7A8DEBCA7D9E96C0F0089ABA22CDAADE4A2", pop_hex = "8515da750f81182aaba5c22fc9f03a01e81ed85e4495a2ca6b29a71c0c8549537e31e79cddf6ff285b9e22d0d9dc17ce0f46e7d0cf78b2ef9feab50c849a1ea8e1e4f07e966f6113faa8a999317545d9f111b8e08a7273913710b43a20b19c08" }
            ]

            [network]
            address = "addr:127.0.0.1:1337#8F78"
            public_address = "addr:127.0.0.1:1337#8F78"

            [genesis]
            public_key = "ed01204164BF554923ECE1FD412D241036D863A6AE430476C898248B8237D77534CFC4"
            file = "./genesis.signed.nrt"

            [streaming]
            identity_public_key = "ed01208BA62848CF767D72E7F7F4B9D2D7BA07FEE33760F79ABE5597A51520E292A0CB"
            identity_private_key = "8026208F4C15E5D664DA3F13778801D23D4E89B76E94C1B94B389544168B6CB894F84F"

            [torii]
            address = "addr:127.0.0.1:8080#8942"

            [logger]
            format = "pretty"
        }
    }

    fn sample_config() -> Config {
        ConfigReader::new()
            .with_toml_source(TomlSource::inline(sample_config_table()))
            .read_and_complete::<UserConfig>()
            .expect("sample config should be readable")
            .parse()
            .expect("sample config should parse")
    }

    fn configure_exact_moderation_strict_ingress(config: &mut Config) {
        let qualification = iroha_torii::sorafs::moderation_runtime::
                torii_moderation_strict_ingress_qualification_v1();
        let authority = AccountId::new(config.common.key_pair.public_key().clone());
        config.torii.sorafs_storage.moderation_orchestrator = Some(
                iroha_config::parameters::actual::SorafsModerationOrchestrator {
                    checkpoint_path: "/var/lib/iroha/sorafs/moderation.to".into(),
                    checkpoint_store_handle: "sealed:moderation:checkpoint-primary".into(),
                    checkpoint_store_revision: 1,
                    checkpoint_store_policy_digest: [0x81; 32],
                    maintenance_authority: authority,
                    transaction_signer_handle: "hsm:moderation:signer-primary".into(),
                    transaction_signer_revision: 1,
                    transaction_signer_policy_digest: [0x82; 32],
                    strict_ingress_handle: iroha_torii::sorafs::moderation_runtime::
                        TORII_MODERATION_STRICT_INGRESS_HANDLE_V1.into(),
                    strict_ingress_revision: qualification.revision(),
                    strict_ingress_policy_digest: qualification.policy_digest(),
                    settlement_handoff_handle: "queue:moderation:settlement-primary".into(),
                    settlement_handoff_revision: 1,
                    settlement_handoff_policy_digest: [0x83; 32],
                    publication_handoff_handle: "dag:moderation:publication-primary".into(),
                    publication_handoff_revision: 1,
                    publication_handoff_policy_digest: [0x84; 32],
                    panel_notification_handle: "queue:moderation:notification-primary".into(),
                    panel_notification_revision: 1,
                    panel_notification_policy_digest: [0x85; 32],
                    max_cases: 8,
                    max_events: 16,
                    max_outbox_entries: 8,
                    max_idempotency_records: 16,
                    max_handoffs: 8,
                    max_submit_attempts: 2,
                    checkpoint_max_bytes: iroha_config_base::util::Bytes(1024 * 1024),
                    worker_interval: std::time::Duration::from_secs(1),
                    maintenance_batch_limit: 4,
                },
            );
    }

    fn genesis_staging_state_for_test(
        config: &Config,
        genesis: &GenesisBlock,
    ) -> (State, Arc<Kura>) {
        let authority = AccountId::new(config.genesis.public_key.clone());
        let mut world = World::with(
            [Domain::new(iroha_genesis::GENESIS_DOMAIN_ID.clone()).build(&authority)],
            [Account::new(authority.clone()).build(&authority)],
            [],
        );
        iroha_core::sns::seed_genesis_alias_bootstrap(
            &mut world,
            &genesis.0,
            &config.nexus.dataspace_catalog,
        );
        let kura = Kura::blank_kura_for_testing();
        let mut state = State::new_with_chain_for_testing(
            world,
            Arc::clone(&kura),
            LiveQueryStore::start_test(),
            config.common.chain.clone(),
        );
        state.set_pipeline(config.pipeline.clone());
        state.set_oracle(config.oracle.clone());
        state.set_fraud_monitoring(config.fraud_monitoring.clone());
        state.set_gov(config.gov.clone());
        state.content = config.content.clone();
        state.set_settlement(config.settlement.clone());
        state.set_kagemusha_release_catalog(
                iroha_core::smartcontracts::isi::offline::KagemushaReleaseCatalogV4::from_offline_config(
                    &config.settlement.offline,
                )
                .expect("test Kagemusha release policy must be valid"),
            );
        state
            .set_zk(config.zk.clone())
            .expect("test ZK config must be valid");
        state
            .set_nexus(config.nexus.clone())
            .expect("test Nexus config must be valid");
        state.set_crypto(config.crypto.clone());
        let nexus = state.nexus_snapshot();
        let lane_manifests =
            Arc::new(LaneManifestRegistry::empty().rebind(&nexus.lane_catalog, &nexus.governance));
        state.install_lane_manifests(&lane_manifests);
        (state, kura)
    }

    fn staged_context_hashes_for_test(
        genesis: &RawGenesisTransaction,
        genesis_authority: &KeyPair,
        config: &Config,
    ) -> (Hash, Hash) {
        let provisional = genesis
            .clone()
            .with_consensus_meta()
            .build_and_sign(genesis_authority)
            .expect("sign provisional genesis fixture");
        let authority = AccountId::new(genesis_authority.public_key().clone());
        let voters = iroha_core::sumeragi::signed_genesis_voting_peers(&provisional)
            .expect("provisional fixture voting roster");
        let topology = Topology::new(voters);
        let (mode, _) =
            signed_v2_genesis_context_metadata(&provisional).expect("signed v2 metadata");
        let (state, _kura) = genesis_staging_state_for_test(config, &provisional);
        let mut voting_block = None;
        let (_valid, staged) = ValidBlock::validate_signed_genesis_keep_voting_block(
            provisional.0,
            &topology,
            &config.common.chain,
            &authority,
            &TimeSource::new_system(),
            &state,
            &mut voting_block,
            mode,
        )
        .unpack(|_| {})
        .unwrap_or_else(|(block, error)| {
            let transaction_errors = (0..block.external_transactions().count())
                .filter_map(|index| {
                    block
                        .error(index)
                        .map(|reason| format!("transaction[{index}]: {reason:?}"))
                })
                .collect::<Vec<_>>();
            panic!(
                "provisional genesis fixture must stage before context binding: {error}; {}",
                transaction_errors.join("; ")
            );
        });
        (
            iroha_core::sumeragi::staged_genesis_nexus_amx_context_hash(&staged),
            iroha_core::sumeragi::staged_genesis_execution_policy_hash(&staged)
                .expect("derive staged execution-policy identity"),
        )
    }

    fn bind_staged_context_for_test(
        genesis: RawGenesisTransaction,
        genesis_authority: &KeyPair,
        config: &Config,
    ) -> GenesisBlock {
        let (nexus_amx_hash, execution_policy_hash) =
            staged_context_hashes_for_test(&genesis, genesis_authority, config);
        let mut parameters = genesis.sumeragi_v2_context_parameters();
        parameters.nexus_amx_context_hash = nexus_amx_hash.into();
        parameters.execution_policy_hash = execution_policy_hash.into();
        genesis
            .with_sumeragi_v2_context_parameters(parameters)
            .with_consensus_meta()
            .build_and_sign(genesis_authority)
            .expect("sign context-bound genesis fixture")
    }

    #[test]
    fn manifest_crypto_matches_config() {
        let manifest = sample_manifest();
        let config = sample_config();
        ensure_manifest_crypto_matches(&manifest, &config)
            .expect("expected manifest and config to match");
    }

    #[test]
    fn detects_hash_mismatch() {
        let manifest = sample_manifest();
        let mut config = sample_config();
        config.crypto.default_hash = "sm3-256".to_owned();
        let err = ensure_manifest_crypto_matches(&manifest, &config)
            .expect_err("hash mismatch should be detected");
        assert!(
            err.contains("default_hash"),
            "error should mention hash: {err}"
        );
    }

    #[test]
    fn detects_allowed_signing_mismatch() {
        let mut manifest = sample_manifest();
        let crypto = ManifestCrypto {
            allowed_signing: vec![Algorithm::Ed25519, Algorithm::Sm2],
            default_hash: "sm3-256".to_owned(),
            ..Default::default()
        };
        manifest = manifest.into_builder().with_crypto(crypto).build_raw();

        let config = sample_config();
        let err = ensure_manifest_crypto_matches(&manifest, &config)
            .expect_err("allowed signing mismatch should be detected");
        assert!(
            err.contains("allowed_signing"),
            "error should mention allowed_signing mismatch: {err}"
        );
    }

    #[test]
    fn detects_allowed_curve_ids_mismatch() {
        let manifest = sample_manifest();
        let mut config = sample_config();
        config.crypto.allowed_curve_ids.push(2);

        let err = ensure_manifest_crypto_matches(&manifest, &config)
            .expect_err("curve id mismatch should be detected");
        assert!(
            err.contains("allowed_curve_ids"),
            "error should mention allowed_curve_ids mismatch: {err}"
        );
    }

    #[test]
    fn verify_genesis_metadata_rejects_crypto_mismatch_in_block() -> eyre::Result<()> {
        let _registry_guard = instruction_registry_test_guard();
        iroha_genesis::init_instruction_registry();
        let mut config = sample_config();
        let genesis_keys = config.common.key_pair.clone();
        let chain = config.common.chain.clone();
        let manifest = GenesisBuilder::new_without_executor(chain.clone(), PathBuf::from("."))
            .build_raw()
            .with_consensus_meta();
        let genesis_block = manifest.build_and_sign(&genesis_keys)?;

        let mut instructions = Vec::new();
        for tx in genesis_block.0.external_transactions() {
            if let Executable::Instructions(batch) = tx.instructions() {
                instructions.extend(batch.iter().cloned());
            }
        }

        let handshake_meta = instructions
            .iter()
            .filter_map(|instr| instr.as_any().downcast_ref::<SetParameter>())
            .find_map(|set| {
                if let Parameter::Custom(custom) = set.inner()
                    && custom.id() == &consensus_metadata::handshake_meta_id()
                {
                    decode_consensus_handshake_meta(custom.payload()).ok()
                } else {
                    None
                }
            })
            .expect("handshake meta should be present in genesis");
        let (mode, mode_tag) = match handshake_meta.mode {
            iroha_data_model::parameter::system::SumeragiConsensusMode::Permissioned => (
                iroha_data_model::block::consensus_v2::ConsensusMode::Permissioned,
                iroha_core::sumeragi::consensus::PERMISSIONED_TAG.to_string(),
            ),
            iroha_data_model::parameter::system::SumeragiConsensusMode::Npos => (
                iroha_data_model::block::consensus_v2::ConsensusMode::Npos,
                iroha_core::sumeragi::consensus::NPOS_TAG.to_string(),
            ),
        };
        let proto = handshake_meta.wire_protocol_version;
        let consensus_fingerprint = handshake_meta.consensus_fingerprint.into_bytes();
        let config_caps = build_consensus_config_caps(&config.nexus, None, None)
            .map_err(|err| eyre::eyre!(format!("{err:?}")))?;
        let consensus_caps = iroha_p2p::ConsensusHandshakeCaps {
            mode,
            proto_version: proto,
            consensus_fingerprint,
            config: config_caps,
        };

        config.genesis.public_key = genesis_keys.public_key().clone();
        config.common.chain = chain;
        config.common.key_pair = genesis_keys.clone();
        config.crypto.allowed_signing = vec![Algorithm::Ed25519];

        let err =
            verify_genesis_metadata(&genesis_block, &config, &consensus_caps, &mode_tag, proto)
                .expect_err("crypto mismatch should be detected");
        let report = format!("{err:?}");
        assert!(
            report.contains("crypto manifest") || report.contains("crypto mismatch"),
            "unexpected error: {report}"
        );

        Ok(())
    }

    #[test]
    fn genesis_validation_accepts_bls_controllers_when_crypto_config_applied() {
        use std::sync::Arc;

        use iroha_core::{block::ValidBlock, kura::Kura, query::store::LiveQueryStore};
        use iroha_data_model::{account::curve::CurveId, prelude::*};
        use iroha_test_samples::{SAMPLE_GENESIS_ACCOUNT_ID, SAMPLE_GENESIS_ACCOUNT_KEYPAIR};

        let _registry_guard = instruction_registry_test_guard();
        iroha_genesis::init_instruction_registry();

        let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");
        let genesis_account_id = SAMPLE_GENESIS_ACCOUNT_ID.clone();
        let domain_id: DomainId =
            DomainId::try_new("wonderland", "universal").expect("valid domain id");
        let bls_keypair = iroha_crypto::KeyPair::random_with_algorithm(Algorithm::BlsNormal);
        let bls_account_id = AccountId::new(bls_keypair.public_key().clone());

        let tx = TransactionBuilder::new(
            chain_id.clone(),
            genesis_account_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([
            InstructionBox::from(Register::domain(Domain::new(domain_id.clone()))),
            InstructionBox::from(Register::account(Account::new(bls_account_id.clone()))),
        ])
        .sign(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key());
        let block = SignedBlock::genesis(
            vec![tx],
            SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key(),
            None,
            None,
        );

        let world = World::with(
            [genesis_domain(
                SAMPLE_GENESIS_ACCOUNT_KEYPAIR.public_key().clone(),
            )],
            [genesis_account(
                SAMPLE_GENESIS_ACCOUNT_KEYPAIR.public_key().clone(),
            )],
            [],
        );
        let kura = Kura::blank_kura_for_testing();
        let query = LiveQueryStore::start_test();
        let state = State::new_for_testing(world, Arc::clone(&kura), query);
        let nexus = state.nexus_snapshot();
        let lane_manifests =
            Arc::new(LaneManifestRegistry::empty().rebind(&nexus.lane_catalog, &nexus.governance));
        state.install_lane_manifests(&lane_manifests);

        let mut crypto = iroha_config::parameters::actual::Crypto::default();
        if !crypto.allowed_signing.contains(&Algorithm::BlsNormal) {
            crypto.allowed_signing.push(Algorithm::BlsNormal);
        }
        crypto.allowed_signing.sort();
        crypto.allowed_signing.dedup();
        let mut curve_ids = crypto
            .allowed_signing
            .iter()
            .filter_map(|algo| CurveId::try_from_algorithm(*algo).ok())
            .map(CurveId::as_u8)
            .collect::<Vec<_>>();
        curve_ids.sort_unstable();
        curve_ids.dedup();
        crypto.allowed_curve_ids = curve_ids;
        state.set_crypto(crypto);

        let topology = Topology::new(vec![PeerId::new(
            SAMPLE_GENESIS_ACCOUNT_KEYPAIR.public_key().clone(),
        )]);
        let time_source = TimeSource::new_system();
        let mut voting_block = None;
        let result = ValidBlock::validate_keep_voting_block(
            block,
            &topology,
            &chain_id,
            &genesis_account_id,
            &time_source,
            &state,
            &mut voting_block,
            false,
        )
        .unpack(|_| {});

        if let Err((block, error)) = result {
            let results = block
                .results()
                .map(|result| format!("{result:?}"))
                .collect::<Vec<_>>();
            panic!(
                "genesis validation should accept BLS controllers when crypto config allows \
                     it: {error:?}; transaction results: {results:?}"
            );
        }
    }

    #[test]
    fn fresh_v2_genesis_staging_does_not_commit_state_or_kura() {
        let _registry_guard = instruction_registry_test_guard();
        iroha_genesis::init_instruction_registry();

        let chain_id = ChainId::from("fresh-v2-genesis-staging-test");
        let genesis_authority = iroha_crypto::KeyPair::try_from_seed(
            b"fresh-v2-genesis-authority".to_vec(),
            Algorithm::Ed25519,
        )
        .expect("deterministic genesis authority");
        let voter_keys = (0_u8..4)
            .map(|index| {
                iroha_crypto::KeyPair::try_from_seed(vec![0x70 + index; 32], Algorithm::BlsNormal)
                    .expect("deterministic BLS voter")
            })
            .collect::<Vec<_>>();
        let topology = voter_keys
            .iter()
            .map(|key| {
                let pop = iroha_crypto::bls_normal_pop_prove(key.private_key()).expect("BLS PoP");
                GenesisTopologyEntry::new(PeerId::new(key.public_key().clone()), pop)
            })
            .collect::<Vec<_>>();
        let raw_genesis = GenesisBuilder::new_without_executor(chain_id.clone(), ".")
            .set_topology(topology)
            .build_raw();

        let authority_id = AccountId::new(genesis_authority.public_key().clone());
        let mut config = sample_config();
        config.common.chain = chain_id.clone();
        config.genesis.public_key = genesis_authority.public_key().clone();
        if !config
            .crypto
            .allowed_signing
            .contains(&Algorithm::BlsNormal)
        {
            config.crypto.allowed_signing.push(Algorithm::BlsNormal);
        }
        let genesis = bind_staged_context_for_test(raw_genesis, &genesis_authority, &config);
        let (state, _kura) = genesis_staging_state_for_test(&config, &genesis);

        let voters = iroha_core::sumeragi::signed_genesis_voting_peers(&genesis)
            .expect("signed voting roster");
        let topology = Topology::new(voters);
        let before_height = state.committed_height();
        let before_hashes = state.committed_block_hashes_snapshot();
        let mut voting_block = None;
        let (mode, signed_parameters) =
            signed_v2_genesis_context_metadata(&genesis).expect("signed v2 metadata");
        let (_valid, staged) = ValidBlock::validate_signed_genesis_keep_voting_block(
            genesis.0.clone(),
            &topology,
            &chain_id,
            &authority_id,
            &TimeSource::new_system(),
            &state,
            &mut voting_block,
            mode,
        )
        .unpack(|_| {})
        .expect("genesis executes in staging overlay");
        let bootstrap = iroha_core::sumeragi::freeze_staged_genesis_v2(
            &genesis,
            &staged,
            mode,
            signed_parameters,
        )
        .expect("freeze staged height context");
        assert_eq!(bootstrap.context().height, 1);
        assert_eq!(bootstrap.context().roster.len(), voter_keys.len());
        assert!(
            bootstrap
                .context()
                .roster
                .iter()
                .all(|entry| entry.power == 1)
        );
        drop(staged);

        assert_eq!(state.committed_height(), before_height);
        assert_eq!(state.committed_block_hashes_snapshot(), before_hashes);
    }

    struct OfflineSemanticGenesisFixture {
        config: Config,
        genesis: GenesisBlock,
        authority: AccountId,
        mode: iroha_data_model::block::consensus_v2::ConsensusMode,
        parameters: iroha_data_model::block::consensus_v2::SumeragiV2GenesisContextParameters,
        cadence_ms: u64,
    }

    fn offline_semantic_genesis_fixture(
        extra_instructions: impl IntoIterator<Item = InstructionBox>,
    ) -> OfflineSemanticGenesisFixture {
        let mut config = sample_config();
        // These fixtures exercise generic staged-genesis semantics. The
        // authenticated ABI-21/V4 catalog path has its own Torii readiness
        // fixtures and cannot be represented by this minimal genesis.
        config.settlement.offline.enabled = false;
        let chain_id = ChainId::from("offline-genesis-validation-test");
        let genesis_authority = iroha_crypto::KeyPair::try_from_seed(
            b"offline-genesis-validation-authority".to_vec(),
            Algorithm::Ed25519,
        )
        .expect("deterministic genesis authority");
        let topology = (0_u8..4)
            .map(|index| {
                let key = iroha_crypto::KeyPair::try_from_seed(
                    vec![0x50 + index; 32],
                    Algorithm::BlsNormal,
                )
                .expect("deterministic BLS validator");
                let pop = iroha_crypto::bls_normal_pop_prove(key.private_key())
                    .expect("BLS proof of possession");
                GenesisTopologyEntry::new(PeerId::new(key.public_key().clone()), pop)
            })
            .collect();
        let authority = AccountId::new(genesis_authority.public_key().clone());

        config.common.chain = chain_id.clone();
        config.genesis.public_key = genesis_authority.public_key().clone();
        if !config
            .crypto
            .allowed_signing
            .contains(&Algorithm::BlsNormal)
        {
            config.crypto.allowed_signing.push(Algorithm::BlsNormal);
        }
        let base_genesis =
            GenesisBuilder::new_without_executor(chain_id, ".").set_topology(topology);
        let base_raw = base_genesis.build_raw();
        let (context_hash, execution_policy_hash) =
            staged_context_hashes_for_test(&base_raw, &genesis_authority, &config);
        let mut parameters = base_raw.sumeragi_v2_context_parameters();
        parameters.nexus_amx_context_hash = context_hash.into();
        parameters.execution_policy_hash = execution_policy_hash.into();
        let mut builder = base_raw
            .into_builder()
            .with_sumeragi_v2_context_parameters(parameters);
        // These fixtures add ordinary world-state instructions only; they
        // deliberately do not alter the signed Nexus/AMX projection.
        for instruction in extra_instructions {
            builder = builder.append_instruction(instruction);
        }
        let genesis = builder
            .build_and_sign(&genesis_authority)
            .expect("signed genesis fixture");
        let (mode, parameters) =
            signed_v2_genesis_context_metadata(&genesis).expect("signed v2 metadata");
        let config_caps = build_consensus_config_caps(&config.nexus, None, None)
            .expect("default consensus config caps");
        let (_, _, _, cadence_ms) = consensus_caps_from_genesis(
            &genesis,
            &config.common.chain,
            &config_caps,
            &config.sumeragi,
        )
        .expect("canonical genesis consensus metadata");
        OfflineSemanticGenesisFixture {
            config,
            genesis,
            authority,
            mode,
            parameters,
            cadence_ms,
        }
    }

    #[test]
    fn check_config_offline_executes_available_genesis() {
        let _registry_guard = instruction_registry_test_guard();
        iroha_genesis::init_instruction_registry();
        let fixture = offline_semantic_genesis_fixture([]);

        validate_genesis_execution_offline(
            &fixture.config,
            &fixture.genesis,
            &fixture.authority,
            fixture.mode,
            fixture.parameters,
            fixture.cadence_ms,
            load_configured_kagemusha_release_catalog(&fixture.config)
                .expect("disabled offline settlement uses an empty catalog"),
        )
        .expect("valid genesis should execute in the disposable overlay");
    }

    #[test]
    fn check_config_installs_offline_catalog_before_genesis_activation() {
        let source = include_str!("../../main.rs");
        let check_path = source
            .split_once("fn validate_genesis_execution_offline(")
            .expect("offline genesis validator")
            .1
            .split_once("fn enforce_build_line(")
            .expect("end offline genesis validator")
            .0;
        let install = check_path
            .find("state.set_kagemusha_release_catalog(kagemusha_release_catalog)")
            .expect("check-config catalog installation");
        let execute = check_path
            .find("ValidBlock::validate_signed_genesis_keep_voting_block(")
            .expect("offline genesis execution");
        let readiness = check_path
            .find("ensure_mandatory_offline_staged_genesis_readiness(")
            .expect("staged offline readiness gate");
        let freeze = check_path
            .find("freeze_staged_genesis_v2(")
            .expect("staged genesis freeze");
        assert!(install < execute);
        assert!(execute < readiness);
        assert!(readiness < freeze);

        let runtime_path = source
            .split_once("pub async fn start_with_runtime_deps(")
            .expect("runtime startup")
            .1
            .split_once("// Resolve the complete replay boundary")
            .expect("end runtime catalog setup")
            .0;
        assert!(
            runtime_path
                .contains("install_configured_kagemusha_release_catalog(&mut state, &config)")
        );
    }

    #[test]
    fn check_config_rejects_public_taira_without_offline_cash_before_genesis_processing() {
        let mut config = sample_config();
        config.common.chain = ChainId::from("taira");
        config.confidential.enabled = true;
        config.confidential.assume_valid = false;
        config.settlement.offline.enabled = false;

        let error = validate_config_for_check(&config, None, false)
            .expect_err("public Taira check-config must require offline cash");
        let rendered = format!("{error:?}");
        assert!(
            rendered.contains("requires settlement.offline.enabled=true"),
            "unexpected public Taira check-config error: {rendered}"
        );
    }

    #[test]
    fn check_config_qualifies_the_fixed_moderation_strict_ingress() {
        let mut exact = sample_config();
        configure_exact_moderation_strict_ingress(&mut exact);
        assert!(
            validate_config_for_check(&exact, None, false)
                .expect("exact fixed moderation ingress must pass static check-config")
                .is_none()
        );

        for (mutation, expected) in [
            (0, "runtime-provider binding is substituted"),
            (1, "runtime-provider binding is stale or revoked"),
        ] {
            let mut invalid = exact.clone();
            let moderation = invalid
                .torii
                .sorafs_storage
                .moderation_orchestrator
                .as_mut()
                .expect("configured moderation runtime");
            if mutation == 0 {
                moderation.strict_ingress_handle =
                    "torii.sorafs.moderation-strict-ingress.secondary".into();
            } else {
                moderation.strict_ingress_revision += 1;
            }
            let report = validate_config_for_check(&invalid, None, false)
                .expect_err("invalid fixed ingress binding must fail check-config");
            assert!(format!("{report:#}").contains(expected));
        }
    }

    #[test]
    fn configured_kagemusha_catalog_loader_requires_paths_only_for_opted_in_assets() {
        let mut config = sample_config();
        config.settlement.offline.enabled = false;
        assert!(
            load_configured_kagemusha_release_catalog(&config)
                .expect("disabled offline settlement uses an empty catalog")
                .is_empty()
        );

        config.settlement.offline.enabled = true;
        config.settlement.offline.kagemusha_release_policy_path = None;
        config.settlement.offline.kagemusha_artifact_dir = None;
        assert!(
            load_configured_kagemusha_release_catalog(&config)
                .expect("enabled support with no opted-in assets uses an empty catalog")
                .is_empty()
        );

        config.settlement.offline.escrow_accounts.insert(
            iroha_data_model::asset::AssetDefinitionId::new(
                iroha_data_model::domain::DomainId::try_new("offline", "universal")
                    .expect("offline asset domain"),
                "cash".parse().expect("offline asset name"),
            ),
            iroha_test_samples::ALICE_ID.clone(),
        );
        assert!(
            load_configured_kagemusha_release_catalog(&config)
                .err()
                .expect("an opted-in asset requires authenticated catalog paths")
                .contains("cannot start without")
        );

        config.settlement.offline.kagemusha_release_policy_path =
            Some(PathBuf::from("/tmp/policy.norito"));
        assert!(
            load_configured_kagemusha_release_catalog(&config)
                .err()
                .expect("catalog paths must be configured together")
                .contains("configured together")
        );
    }

    #[test]
    fn configured_kagemusha_catalog_loader_uses_seal_without_fallback() {
        let mut config = sample_config();
        config.settlement.offline.enabled = true;
        config.settlement.offline.kagemusha_release_policy_path =
            Some(PathBuf::from("/missing/policy.norito"));
        config.settlement.offline.kagemusha_artifact_dir =
            Some(PathBuf::from("/missing/artifacts"));
        config
            .settlement
            .offline
            .kagemusha_catalog_qualification_seal_path =
            Some(PathBuf::from("/missing/catalog-seal.norito"));

        let error = load_configured_kagemusha_release_catalog(&config)
            .err()
            .expect("configured seal must select the fail-closed sealed loader");
        assert!(
            error.contains("sealed Kagemusha V4 release catalog without fallback"),
            "unexpected sealed catalog error: {error}"
        );
    }

    #[test]
    fn qualification_seal_check_requires_local_genesis() {
        let mut config = sample_config();
        config.settlement.offline.enabled = false;

        let error = validate_config_for_check(&config, None, true)
            .err()
            .expect("seal publication must wait for full offline genesis validation");
        let rendered = format!("{error:?}");
        assert!(
            rendered.contains("requires locally available genesis"),
            "unexpected missing-genesis error: {rendered}"
        );
    }

    #[test]
    fn check_config_offline_rejects_genesis_instruction_failure() {
        let _registry_guard = instruction_registry_test_guard();
        iroha_genesis::init_instruction_registry();
        let duplicate_domain =
            DomainId::try_new("duplicate", "universal").expect("valid domain id");
        let instructions = [
            Register::domain(Domain::new(duplicate_domain.clone())).into(),
            Register::domain(Domain::new(duplicate_domain)).into(),
        ];
        let fixture = offline_semantic_genesis_fixture(instructions);

        let error = validate_genesis_execution_offline(
            &fixture.config,
            &fixture.genesis,
            &fixture.authority,
            fixture.mode,
            fixture.parameters,
            fixture.cadence_ms,
            load_configured_kagemusha_release_catalog(&fixture.config)
                .expect("disabled offline settlement uses an empty catalog"),
        )
        .expect_err("duplicate genesis registration must fail semantic execution");
        let rendered = format!("{error:?}");
        assert!(
            rendered.contains("genesis instruction execution failed"),
            "unexpected offline validation error: {rendered}"
        );
    }

    #[test]
    fn consensus_config_caps_use_canonical_v2_fields() {
        let config = sample_config();
        let caps = build_consensus_config_caps(&config.nexus, None, None)
            .expect("config caps should build");
        let expected_nexus_policy_digest =
            iroha_config::parameters::actual::nexus_consensus_policy_digest_with_runtime_policies(
                &config.nexus,
                None,
                None,
            )
            .expect("default Nexus config should produce a policy digest");

        assert_eq!(caps.v2_config_fingerprint, [0; 32]);
        assert_eq!(caps.nexus_policy_digest, expected_nexus_policy_digest);
        assert_eq!(
            caps.ivm_gas_schedule_hash,
            <[u8; 32]>::from(ivm::gas::schedule_hash())
        );
    }

    #[test]
    fn consensus_caps_use_frozen_height_context_mode() {
        use iroha_core::{kura::Kura, query::store::LiveQueryStore};

        let config = sample_config();
        let config_caps = build_consensus_config_caps(&config.nexus, None, None)
            .expect("config caps should build");
        let signed_context =
            iroha_data_model::block::consensus_v2::SumeragiV2GenesisContextParameters::recommended(
            );

        let permissioned_state = State::new_for_testing(
            World::new(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let permissioned_world = permissioned_state.world_view();
        let (mode_tag_perm, bls_perm, caps_perm) = compute_consensus_handshake_caps(
            &permissioned_world,
            u64::try_from(permissioned_state.committed_height()).unwrap_or(u64::MAX),
            &config,
            &config_caps,
            iroha_data_model::block::consensus_v2::ConsensusMode::Permissioned,
            signed_context,
        )
        .expect("valid permissioned v2 handshake config");
        assert_eq!(
            mode_tag_perm,
            iroha_core::sumeragi::consensus::PERMISSIONED_TAG
        );
        assert_eq!(bls_perm, "bls-iroha2:permissioned-sumeragi:v2");
        assert_eq!(
            caps_perm.config.nexus_policy_digest, config_caps.nexus_policy_digest,
            "the Nexus policy digest remains an independent admission gate",
        );
        assert_ne!(
            caps_perm.config.v2_config_fingerprint, [0; 32],
            "the handshake must replace the pre-world placeholder with the canonical v2 fingerprint",
        );
        let permissioned_fp = caps_perm.consensus_fingerprint;
        let permissioned_v2_config_fp = caps_perm.config.v2_config_fingerprint;

        let npos_world = World::new();
        {
            let mut block = npos_world.block();
            let npos = iroha_data_model::parameter::system::SumeragiNposParameters::default();
            block
                .parameters
                .get_mut()
                .set_parameter(Parameter::Custom(npos.into_custom_parameter()));
            block.commit();
        }
        let npos_state = State::new_for_testing(
            npos_world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let npos_world = npos_state.world_view();
        let (mode_tag_npos, bls_npos, caps_npos) = compute_consensus_handshake_caps(
            &npos_world,
            u64::try_from(npos_state.committed_height()).unwrap_or(u64::MAX),
            &config,
            &config_caps,
            iroha_data_model::block::consensus_v2::ConsensusMode::Npos,
            signed_context,
        )
        .expect("valid NPoS v2 handshake config");
        assert_eq!(mode_tag_npos, iroha_core::sumeragi::consensus::NPOS_TAG);
        assert_eq!(bls_npos, "bls-iroha2:npos-sumeragi:v2");
        assert_eq!(
            caps_npos.config.nexus_policy_digest,
            config_caps.nexus_policy_digest,
        );
        assert_ne!(
            permissioned_v2_config_fp, caps_npos.config.v2_config_fingerprint,
            "the canonical shared-config fingerprint must bind the active v2 mode",
        );
        assert_ne!(
            permissioned_fp, caps_npos.consensus_fingerprint,
            "the frozen height-context mode must change the consensus fingerprint"
        );
    }

    #[test]
    fn verify_genesis_metadata_rejects_consensus_mode_mismatch() -> eyre::Result<()> {
        use iroha_data_model::parameter::system::SumeragiConsensusMode;

        let _registry_guard = instruction_registry_test_guard();
        iroha_genesis::init_instruction_registry();
        let config = sample_config();
        let genesis_keys = config.common.key_pair.clone();
        let chain = config.common.chain.clone();
        let permissioned_genesis =
            GenesisBuilder::new_without_executor(chain.clone(), PathBuf::from("."))
                .build_raw()
                .with_consensus_meta()
                .build_and_sign(&genesis_keys)?;
        let npos_genesis = GenesisBuilder::new_without_executor(chain.clone(), PathBuf::from("."))
            .append_parameter(Parameter::Custom(
                iroha_data_model::parameter::system::SumeragiNposParameters::default()
                    .into_custom_parameter(),
            ))
            .build_raw()
            .with_consensus_mode(SumeragiConsensusMode::Npos)
            .with_consensus_meta()
            .build_and_sign(&genesis_keys)?;

        let config_caps = build_consensus_config_caps(&config.nexus, None, None)
            .map_err(|err| eyre::eyre!(format!("{err:?}")))?;
        let (mode_tag, _bls_domain, consensus_caps, _) = consensus_caps_from_genesis(
            &permissioned_genesis,
            &chain,
            &config_caps,
            &config.sumeragi,
        )
        .expect("permissioned signed genesis must produce canonical v2 caps");

        let proto = iroha_core::sumeragi::consensus::PROTO_VERSION;
        let err =
            verify_genesis_metadata(&npos_genesis, &config, &consensus_caps, &mode_tag, proto)
                .expect_err("signed genesis mode mismatch should be detected");
        assert!(
            format!("{err:?}").contains("consensus_mode"),
            "error should mention consensus_mode mismatch: {err:?}"
        );

        Ok(())
    }

    #[test]
    fn verify_genesis_metadata_rejects_fingerprint_mismatch() -> eyre::Result<()> {
        use iroha_core::{kura::Kura, query::store::LiveQueryStore};

        let _registry_guard = instruction_registry_test_guard();
        iroha_genesis::init_instruction_registry();
        let mut config = sample_config();
        let genesis_keys = config.common.key_pair.clone();
        let chain = config.common.chain.clone();

        // Build a canonical manifest with consensus metadata, then tamper with the advertised
        // fingerprint so genesis validation should fail.
        let manifest = GenesisBuilder::new_without_executor(chain, PathBuf::from("."))
            .build_raw()
            .with_consensus_meta();
        let mut manifest_value =
            norito::json::value::to_value(&manifest).expect("serialize manifest");
        if let Some(obj) = manifest_value.as_object_mut() {
            obj.insert(
                "consensus_fingerprint".to_owned(),
                norito::json::Value::String(
                    "0x00000000000000000000000000000000000000000000000000000000000000ff".to_owned(),
                ),
            );
        } else {
            panic!("manifest must serialize as a JSON object");
        }
        let tampered: RawGenesisTransaction =
            norito::json::value::from_value(manifest_value).expect("decode tampered manifest");
        let genesis_block = tampered.build_and_sign(&genesis_keys)?;

        let config_caps = build_consensus_config_caps(&config.nexus, None, None)
            .map_err(|err| eyre::eyre!(format!("{err:?}")))?;
        let kura = Kura::blank_kura_for_testing();
        let query = LiveQueryStore::start_test();
        let state = State::new_for_testing(World::new(), kura, query);
        let world = state.world_view();
        let height = u64::try_from(state.committed_height()).unwrap_or(u64::MAX);
        let (mode_tag, _bls_domain, consensus_caps) = compute_consensus_handshake_caps(
            &world,
            height,
            &config,
            &config_caps,
            iroha_data_model::block::consensus_v2::ConsensusMode::Permissioned,
            iroha_data_model::block::consensus_v2::SumeragiV2GenesisContextParameters::recommended(
            ),
        )
        .expect("valid v2 handshake config");

        // Diverge the runtime chain after computing consensus caps to force a
        // fingerprint mismatch without altering the embedded handshake metadata.
        config.common.chain = ChainId::from("fingerprint-mismatch");
        let proto = iroha_core::sumeragi::consensus::PROTO_VERSION;
        let err =
            verify_genesis_metadata(&genesis_block, &config, &consensus_caps, &mode_tag, proto)
                .expect_err("tampered fingerprint should be rejected");
        assert!(
            format!("{err:?}")
                .to_ascii_lowercase()
                .contains("fingerprint"),
            "expected fingerprint mismatch error, got {err:?}"
        );

        Ok(())
    }

    #[cfg(feature = "sm")]
    #[test]
    fn manifest_crypto_applies_without_genesis_block() -> eyre::Result<()> {
        let genesis_keys = KeyPair::random();
        let mut config_table = config_factory(genesis_keys.public_key());
        iroha_config::base::toml::Writer::new(&mut config_table)
            .write(["kura", "store_dir"], "./storage")
            .write(["snapshot", "store_dir"], "./snapshots")
            .write(["dev_telemetry", "out_file"], "./telemetry.log");
        if let Some(genesis_table) = config_table
            .get_mut("genesis")
            .and_then(toml::Value::as_table_mut)
        {
            genesis_table.remove("file");
        }

        let mut manifest_crypto = ManifestCrypto::default();
        manifest_crypto.default_hash = "sm3-256".to_owned();
        manifest_crypto.allowed_signing = vec![Algorithm::Ed25519, Algorithm::Sm2];
        manifest_crypto.sm2_distid_default = "CN1234567812345678".to_owned();

        let manifest =
            GenesisBuilder::new_without_executor(ChainId::from("test-chain"), PathBuf::from("."))
                .with_crypto(manifest_crypto)
                .build_raw();

        let temp_dir = tempfile::tempdir()?;
        let config_path = temp_dir.path().join("config.toml");
        let manifest_path = temp_dir.path().join("manifest.json");

        std::fs::write(&config_path, toml::to_string(&config_table)?)?;
        std::fs::write(&manifest_path, norito::json::to_vec(&manifest)?)?;

        let (config, genesis) =
            read_config_and_genesis(&startup_test_args(config_path, Some(manifest_path)))
                .map_err(|report| eyre::eyre!("{report:?}"))?;

        assert!(genesis.is_none());
        assert!(config.crypto.default_hash.eq_ignore_ascii_case("sm3-256"));
        assert!(config.crypto.allowed_signing.contains(&Algorithm::Sm2));
        assert_eq!(config.crypto.sm2_distid_default, "CN1234567812345678");

        Ok(())
    }
}
