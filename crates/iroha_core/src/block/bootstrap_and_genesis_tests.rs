#[test]
#[allow(clippy::too_many_lines)]
fn non_genesis_contract_deployment_bootstrap_survives_block_and_committed_replay() {
    for parallel_apply in [false, true] {
        let chain_id = block_test_result!(ok => ChainId::try_from(format!( "contract-deployment-bootstrap-block-{parallel_apply}" )); "canonical contract-deployment test chain id");
        let network_id = deterministic_test_network_id(0x10);
        let leader = crate::block::checked_keypair();
        let (authority, authority_keypair) = gen_account_in("bootstrap");
        let (adversary, adversary_keypair) = gen_account_in("adversary");
        let permission: Permission = block_test_expr!(value => iroha_executor_data_model::permission::smart_contract::CanRegisterSmartContractCode .into());
        let accepted_hash = Hash::new(b"accepted native upload bootstrap");
        let existing_replay_hash = Hash::new(b"existing authority bootstrap replay");
        let decorated_hash = Hash::new(b"decorated authority bootstrap");

        let make_bootstrap_transaction = block_test_expr!(value => |authority: &AccountId, keypair: &KeyPair, code_hash: Hash, decorated: bool, creation_time_ms: u64| { let mut account = Account::new(authority.clone()); if decorated { let mut metadata = Metadata::default(); metadata.insert( "bootstrap-note".parse().expect("metadata name"), Json::new("decorated"), ); account = account.with_metadata(metadata); } let instructions: Vec<InstructionBox> = vec![ Register::account(account).into(), Grant::account_permission(permission.clone(), authority.clone()).into(), iroha_data_model::isi::smart_contract_code::UploadSmartContractCodeChunk { code_hash, total_size: 1, chunk_index: 0, chunk_count: 1, chunk: vec![0xA5], } .into(), ]; let contract_address = block_test_result!(ok => iroha_data_model::smart_contract::ContractAddress::derive( &network_id, authority, 0, DataSpaceId::UNIVERSAL, ); "bootstrap contract address"); let mut transaction_metadata = Metadata::default(); for key in ["gov_contract_address", "contract_address"] { transaction_metadata.insert( key.parse().expect("deployment metadata name"), Json::new(contract_address.to_string()), ); } let (_time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(creation_time_ms)); TransactionBuilder::new_with_time_source( network_id, authority.clone(), &time_source, iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None), ) .with_metadata(transaction_metadata) .with_instructions(instructions) .sign(keypair.private_key()) });
        let install_lane_manifest = block_test_expr!(value => |state: &State| { let status = crate::governance::manifest::LaneManifestStatus { lane: LaneId::SINGLE, alias: "bootstrap".to_owned(), dataspace: DataSpaceId::UNIVERSAL, visibility: iroha_data_model::nexus::LaneVisibility::Public, storage: iroha_data_model::nexus::LaneStorageProfile::FullReplica, governance: None, manifest_path: None, governance_rules: None, privacy_commitments: Vec::new(), }; let registry = std::sync::Arc::new( crate::governance::manifest::LaneManifestRegistry::from_statuses(BTreeMap::from([ (LaneId::SINGLE, status), ])), ); state.install_lane_manifests(&registry); });

        let mut state = block_test_result!(ok => State::try_new_with_chain_and_network_id_with_default_telemetry( World::new(), Kura::blank_kura_for_testing(), LiveQueryStore::start_test(), chain_id.clone(), network_id, ); "test state must accept its explicit network id");
        install_lane_manifest(&state);
        let mut pipeline = state.pipeline.clone();
        pipeline.parallel_overlay = true;
        pipeline.parallel_apply = parallel_apply;
        pipeline.workers = 2;
        state.set_pipeline(pipeline.clone());

        let (_genesis_handle, genesis_time_source) = TimeSource::new_mock(Duration::from_millis(1));
        let genesis = block_test_expr!(value => BlockBuilder::new_with_time_source(Vec::new(), genesis_time_source) .chain(0, None) .sign(leader.private_key()) .unpack(|_| {}));
        let mut genesis_state_block = state.block(genesis.header());
        let valid_genesis = block_test_expr!(value => genesis .validate_and_record_transactions(&mut genesis_state_block) .unpack(|_| {}));
        let genesis_signed = valid_genesis.as_ref().clone();
        block_test_result!(ok => genesis_state_block .commit(); "commit empty genesis block");
        let committed_genesis = valid_genesis.commit_unchecked().unpack(|_| {});

        let accepted = block_test_expr!(value => make_bootstrap_transaction( &authority, &authority_keypair, accepted_hash.clone(), false, 10, ));
        let (_block_handle, block_time_source) = TimeSource::new_mock(Duration::from_millis(20));
        let deployment = block_test_expr!(value => BlockBuilder::new_with_time_source( vec![AcceptedTransaction::new_unchecked(Cow::Owned(accepted))], block_time_source, ) .chain(1, Some(&genesis_signed)) .sign(leader.private_key()) .unpack(|_| {}));
        block_test_check!(bool => deployment.header().height().get() > 1, "deployment bootstrap must execute after genesis");
        let mut deployment_state_block = state.block(deployment.header());
        let valid_deployment = block_test_expr!(value => deployment .validate_and_record_transactions(&mut deployment_state_block) .unpack(|_| {}));
        let deployment_errors = block_test_expr!(value => valid_deployment .as_ref() .errors() .map(|(index, error)| format!("{index}: {error:?}")) .collect::<Vec<_>>());
        block_test_check!(bool => deployment_errors.is_empty(), "exact non-genesis bootstrap must succeed with parallel_apply={parallel_apply}: {deployment_errors:?}");
        block_test_result!(ok => deployment_state_block .world .account(&authority); "bootstrap account exists in validated block");
        block_test_check!(bool => deployment_state_block .world .account_permissions_iter(&authority) .expect("bootstrap permissions") .any(|stored| stored == &permission));
        block_test_check!(bool => deployment_state_block .world .contract_code_upload_progress(&authority, &accepted_hash) .is_some());
        let deployment_signed: SignedBlock = valid_deployment.as_ref().clone();
        block_test_result!(ok => deployment_state_block .commit(); "commit deployment bootstrap block");
        let committed_deployment = valid_deployment.commit_unchecked().unpack(|_| {});

        let existing_replay = block_test_expr!(value => make_bootstrap_transaction( &authority, &authority_keypair, existing_replay_hash.clone(), false, 30, ));
        let decorated = block_test_expr!(value => make_bootstrap_transaction( &adversary, &adversary_keypair, decorated_hash.clone(), true, 31, ));
        let (_rejected_handle, rejected_time_source) =
            TimeSource::new_mock(Duration::from_millis(40));
        let rejected = block_test_expr!(value => BlockBuilder::new_with_time_source( vec![ AcceptedTransaction::new_unchecked(Cow::Owned(existing_replay)), AcceptedTransaction::new_unchecked(Cow::Owned(decorated)), ], rejected_time_source, ) .chain(2, Some(&deployment_signed)) .sign(leader.private_key()) .unpack(|_| {}));
        block_test_check!(bool => rejected.header().height().get() > 1, "adversarial bootstrap cases must execute after genesis");
        let mut rejected_state_block = state.block(rejected.header());
        let valid_rejected = block_test_expr!(value => rejected .validate_and_record_transactions(&mut rejected_state_block) .unpack(|_| {}));
        block_test_check!(eq => valid_rejected.as_ref().errors().count(), 2, "existing-authority replay and decorated bootstrap must both reject");
        assert!(rejected_state_block.world.account(&adversary).is_err());
        block_test_check!(bool => rejected_state_block .world .contract_code_upload_progress(&authority, &existing_replay_hash) .is_none());
        block_test_check!(bool => rejected_state_block .world .contract_code_upload_progress(&adversary, &decorated_hash) .is_none());
        block_test_result!(ok => rejected_state_block .commit(); "commit block containing rejected bootstraps");
        let committed_rejected = valid_rejected.commit_unchecked().unpack(|_| {});

        let mut replay_state = block_test_expr!(value => State::new_with_chain_for_testing( World::new(), Kura::blank_kura_for_testing(), LiveQueryStore::start_test(), chain_id.clone(), ));
        install_lane_manifest(&replay_state);
        replay_state.set_pipeline(pipeline);
        for committed in [
            &committed_genesis,
            &committed_deployment,
            &committed_rejected,
        ] {
            let mut replay_block = replay_state.block(committed.as_ref().header());
            let _ = replay_block.apply(committed, Vec::new());
            block_test_result!(ok => replay_block .commit(); "committed bootstrap chain must replay");
        }

        let replay_view = replay_state.view();
        let replay_world = replay_view.world();
        block_test_result!(ok => replay_world .account(&authority); "bootstrap account survives committed replay");
        assert!(replay_world.account(&adversary).is_err());
        block_test_check!(bool => replay_world .account_permissions_iter(&authority) .expect("replayed bootstrap permissions") .any(|stored| stored == &permission));
        block_test_check!(bool => replay_world .contract_code_upload_progress(&authority, &accepted_hash) .is_some());
        block_test_check!(bool => replay_world .contract_code_upload_progress(&authority, &existing_replay_hash) .is_none());
        block_test_check!(bool => replay_world .contract_code_upload_progress(&adversary, &decorated_hash) .is_none());
    }
}

#[tokio::test]
async fn genesis_public_key_is_checked() {
    // Predefined world state
    let genesis_correct_key = crate::block::checked_keypair();
    let genesis_wrong_key = crate::block::checked_keypair();
    let genesis_correct_account_id = AccountId::new(genesis_correct_key.public_key().clone());
    let genesis_wrong_account_id = AccountId::new(genesis_wrong_key.public_key().clone());
    let genesis_domain = Domain::new(GENESIS_DOMAIN_ID.clone()).build(&genesis_correct_account_id);
    let genesis_wrong_account =
        Account::new(genesis_wrong_account_id.clone()).build(&genesis_wrong_account_id);
    let world = World::with([genesis_domain], [genesis_wrong_account], []);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new(world, kura, query_handle);
    install_test_lane_manifests(&state);

    // Creating an instruction
    let isi = block_test_expr!(value => Log::new( iroha_data_model::Level::DEBUG, "instruction itself doesn't matter here".to_string(), ));

    // Create genesis transaction
    // Sign with `genesis_wrong_key` as peer which has incorrect genesis key pair
    // Bypass `accept_genesis` check to allow signing with wrong key
    let tx = block_test_expr!(value => TransactionBuilder::new_genesis( genesis_wrong_account_id.clone(), iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None), ) .with_instructions([isi]) .sign(genesis_wrong_key.private_key()));
    let tx = AcceptedTransaction::new_unchecked(Cow::Owned(tx));

    // Create genesis block
    let transactions = vec![tx];
    let topology =
        crate::sumeragi::network_topology::test_topology_with_keys([&genesis_correct_key]);
    let unverified_block = block_test_expr!(value => BlockBuilder::new(transactions) .chain(0, state.view().latest_block().as_deref()) .with_confidential_features(test_confidential_features(&state, 1)) .sign(genesis_correct_key.private_key()) .unpack(|_| {}));

    let mut state_block = state.block(unverified_block.header);
    let valid_block = block_test_expr!(value => unverified_block .validate_and_record_transactions(&mut state_block) .unpack(|_| {}));
    state_block.commit().unwrap();

    // Validate genesis block
    // Use correct genesis key and check if transaction is rejected
    let block: SignedBlock = valid_block.into();
    let mut state_block = state.block(block.header());
    let (_handle, time_source) = TimeSource::new_mock(block.header().creation_time());
    let (_, error) = block_test_result!(unwrap_err => ValidBlock::validate( block, &topology, &genesis_correct_account_id, &time_source, &mut state_block, ) .unpack(|_| {}));
    state_block.commit().unwrap();

    // The first transaction should be rejected
    block_test_check!(eq => error.as_ref(), &BlockValidationError::InvalidGenesis(InvalidGenesisError::UnexpectedAuthority));
}

#[tokio::test]
async fn genesis_asset_definition_registration_is_not_domain_gated() {
    let genesis_key_pair = crate::block::checked_keypair();
    let genesis_account_id = AccountId::new(genesis_key_pair.public_key().clone());
    let alice_key_pair = crate::block::checked_keypair();
    let wonderland_domain_id: DomainId =
        DomainId::try_new("wonderland", "universal").expect("Valid domain id");
    let alice_account_id = AccountId::new(alice_key_pair.public_key().clone());

    let genesis_domain = Domain::new(GENESIS_DOMAIN_ID.clone()).build(&genesis_account_id);
    let wonderland_domain = Domain::new(wonderland_domain_id.clone()).build(&alice_account_id);
    let genesis_account = Account::new(genesis_account_id.clone()).build(&genesis_account_id);
    let alice_account = Account::new(alice_account_id.clone()).build(&alice_account_id);

    let world = block_test_expr!(value => World::with( [genesis_domain, wonderland_domain], [genesis_account, alice_account], [], ));
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new(world, kura, query_handle);
    install_test_lane_manifests(&state);

    let asset_definition_id = block_test_expr!(value => AssetDefinitionId::derive_from_components( DomainId::try_new("wonderland", "universal").expect("valid domain id"), "xor".parse().expect("valid asset name"), ));
    let instruction = block_test_expr!(value => Register::asset_definition(AssetDefinition::numeric( asset_definition_id, "xor", iroha_data_model::asset::AssetBalancePolicy::Global, None, )));

    let tx = block_test_expr!(value => TransactionBuilder::new_genesis( genesis_account_id.clone(), iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None), ) .with_instructions([instruction]) .sign(genesis_key_pair.private_key()));
    let block = block_test_expr!(value => SignedBlock::genesis( vec![tx], genesis_key_pair.private_key(), test_confidential_features(&state, 1), None, ));

    let topology = crate::sumeragi::network_topology::test_topology_with_keys([&genesis_key_pair]);
    let mut state_block = state.block(block.header());
    let (_handle, time_source) = TimeSource::new_mock(block.header().creation_time());
    let _valid = block_test_result!(ok => ValidBlock::validate( block, &topology, &genesis_account_id, &time_source, &mut state_block, ) .unpack(|_| {}); "genesis asset-definition registration should not require domain-owner authorization");
    state_block.commit().unwrap();
}

#[tokio::test]
async fn genesis_domain_registration_bootstraps_domain_name_lease() {
    let genesis_key_pair = crate::block::checked_keypair();
    let genesis_account_id = AccountId::new(genesis_key_pair.public_key().clone());
    let wonderland_domain_id: DomainId =
        DomainId::try_new("wonderland", "universal").expect("valid domain id");

    let genesis_domain = Domain::new(GENESIS_DOMAIN_ID.clone()).build(&genesis_account_id);
    let genesis_account = Account::new(genesis_account_id.clone()).build(&genesis_account_id);

    let world = World::with([genesis_domain], [genesis_account], []);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new(world, kura, query_handle);
    install_test_lane_manifests(&state);

    let instruction = Register::domain(Domain::new(wonderland_domain_id.clone()));

    let tx = block_test_expr!(value => TransactionBuilder::new_genesis( genesis_account_id.clone(), iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None), ) .with_instructions([instruction]) .sign(genesis_key_pair.private_key()));
    let block = block_test_expr!(value => SignedBlock::genesis( vec![tx], genesis_key_pair.private_key(), test_confidential_features(&state, 1), None, ));

    let topology = crate::sumeragi::network_topology::test_topology_with_keys([&genesis_key_pair]);
    let mut state_block = state.block(block.header());
    let (_handle, time_source) = TimeSource::new_mock(block.header().creation_time());
    let _valid = block_test_result!(ok => ValidBlock::validate( block, &topology, &genesis_account_id, &time_source, &mut state_block, ) .unpack(|_| {}); "genesis domain registration should bootstrap the SNS lease");
    state_block.commit().unwrap();

    let view = state.view();
    block_test_check!(eq => crate::sns::active_domain_owner(view.world(), &wonderland_domain_id, 0), Some(genesis_account_id), "genesis registration should leave an active domain-name record behind");
}
