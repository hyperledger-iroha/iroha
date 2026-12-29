#[test]
fn prevalidated_commit_skips_only_the_authenticated_block_signature() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new(World::new(), Arc::clone(&kura), query);

    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let (leader_public, leader_private) = leader.into_parts();
    let topology = Topology::new(vec![PeerId::new(leader_public.clone())]);

    let _ = commit_block_at_height(&state, &kura, &topology, &leader_private, 1, None, 0);

    let (_tx_handle, tx_time_source) = TimeSource::new_mock(Duration::from_millis(0));
    let (authority, signer) = gen_account_in("prevalidated-commit");
    let tx =
        timed_log_transaction_builder(&state.chain_id, authority, &tx_time_source, "prevalidated")
            .sign(signer.private_key());
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx));

    let (_block_handle, block_time_source) = TimeSource::new_mock(Duration::from_millis(10));
    let builder = BlockBuilder::new_with_time_source(vec![accepted], block_time_source.clone());
    let wrong_leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let builder = builder.chain(0, state.view().latest_block().as_deref());
    let execution_context = default_test_execution_context(
        &builder.0.transactions,
        &builder.0.header,
        PeerId::new(leader_public),
    );
    let builder = builder.with_execution_context(Some(execution_context));
    let new_block = with_current_state_da_sidecars(builder, &state)
        .sign(wrong_leader.private_key())
        .unpack(|_| {});
    let signed_block: SignedBlock = SignedBlock::from(new_block);

    let mut full_voting_block: Option<super::super::VotingBlock> = None;
    let full_result = ValidBlock::validate_keep_voting_block(
        signed_block.clone(),
        &topology,
        &state.chain_id.clone(),
        &ALICE_ID,
        &block_time_source,
        &state,
        &mut full_voting_block,
        false,
    )
    .unpack(|_| {});
    assert!(
        full_result.is_err(),
        "ordinary validation should reject the intentionally wrong leader signature"
    );

    let mut v2_voting_block: Option<super::super::VotingBlock> = None;
    let parent_time = state
        .view()
        .latest_block()
        .expect("leader-signature fixture parent")
        .header()
        .creation_time();
    let v2_cadence = signed_block
        .header()
        .creation_time()
        .saturating_sub(parent_time);
    let v2_result = ValidBlock::validate_sumeragi_v2_candidate_keep_voting_block(
        signed_block.clone(),
        &topology,
        &state.chain_id.clone(),
        &ALICE_ID,
        &block_time_source,
        v2_cadence,
        SumeragiV2ValidationContext::for_body_without_context_bound_attachments(&signed_block),
        &state,
        &mut v2_voting_block,
    )
    .unpack(|_| {});
    let (_validated, staged_state) = v2_result.expect(
        "v2 candidate validation trusts only the separately checked origin block signature",
    );
    drop(staged_state);

    let mut voting_block: Option<super::super::VotingBlock> = None;
    let mut events = Vec::new();
    let mut timings = ValidationTimings::new();
    let result = ValidBlock::validate_prevalidated_commit_keep_voting_block_with_events_and_timing(
        signed_block,
        &topology,
        &state.chain_id.clone(),
        &ALICE_ID,
        &block_time_source,
        &state,
        &mut voting_block,
        &mut timings,
        |event| events.push(event),
    )
    .unpack(|_| {});
    assert!(
        result.is_ok(),
        "prevalidated commit execution may skip only the authenticated block signature"
    );
    assert!(events.is_empty(), "no rejection events expected");
    assert!(
        timings.total_ms >= timings.execution_ms,
        "prevalidated timing should still include execution"
    );
    drop(result);

    let (invalid_authority, invalid_signer) = gen_account_in("prevalidated-invalid-signature");
    let (forged_authority, _) = gen_account_in("prevalidated-forged-authority");
    let invalid_tx = timed_log_transaction_builder(
        &state.chain_id,
        invalid_authority,
        &tx_time_source,
        "invalid-prevalidated",
    )
    .sign(invalid_signer.private_key())
    .with_authority(forged_authority);
    let invalid_builder = BlockBuilder::new_with_time_source(
        vec![AcceptedTransaction::new_unchecked(Cow::Owned(invalid_tx))],
        block_time_source.clone(),
    )
    .chain(0, state.view().latest_block().as_deref());
    let invalid_execution_context = default_test_execution_context(
        &invalid_builder.0.transactions,
        &invalid_builder.0.header,
        topology.as_ref()[0].clone(),
    );
    let invalid_block = with_current_state_da_sidecars(
        invalid_builder.with_execution_context(Some(invalid_execution_context)),
        &state,
    )
    .sign(wrong_leader.private_key())
    .unpack(|_| {});
    let mut invalid_voting_block: Option<super::super::VotingBlock> = None;
    let mut invalid_events = Vec::new();
    let mut invalid_timings = ValidationTimings::new();
    let invalid_result =
        ValidBlock::validate_prevalidated_commit_keep_voting_block_with_events_and_timing(
            invalid_block.into(),
            &topology,
            &state.chain_id,
            &ALICE_ID,
            &block_time_source,
            &state,
            &mut invalid_voting_block,
            &mut invalid_timings,
            |event| invalid_events.push(event),
        )
        .unpack(|_| {});
    let Err(error) = invalid_result else {
        panic!("prevalidated commit must still verify every transaction signature");
    };
    assert!(matches!(
        *error.1,
        BlockValidationError::TransactionAccept(AcceptTransactionFail::SignatureVerification(_))
    ));
    assert_eq!(
        invalid_events.len(),
        1,
        "signature rejection should emit exactly one block event"
    );
}

#[test]
fn validate_paths_populate_stateless_cache() {
    for with_events in [false, true] {
        let (state, topology, leader_private) = stateless_cache_state_fixture();
        let (_tx_handle, _block_handle, block_time_source, tx_hash, signed_block) =
            cacheable_signed_block(&state, &leader_private);
        let mut state_block = state.block(signed_block.header());

        if with_events {
            let events = std::cell::RefCell::new(Vec::new());
            let result = ValidBlock::validate_with_events(
                signed_block,
                &topology,
                &state.chain_id,
                &ALICE_ID,
                &block_time_source,
                &mut state_block,
                |event| events.borrow_mut().push(event),
            )
            .unpack(|_| {});
            assert!(
                result.is_ok(),
                "validation with events should warm stateless cache"
            );
            assert!(events.borrow().is_empty(), "no rejection events expected");
        } else {
            let result = ValidBlock::validate(
                signed_block,
                &topology,
                &state.chain_id,
                &ALICE_ID,
                &block_time_source,
                &mut state_block,
            )
            .unpack(|_| {});
            assert!(result.is_ok(), "validation should warm stateless cache");
        }
        drop(state_block);

        let cache = state.stateless_validation_cache().lock();
        assert!(
            cache.contains_key(&tx_hash),
            "successful static validation must populate stateless cache",
        );
    }
}

#[test]
fn validate_keep_voting_block_enforces_fraud_policy_with_stateless_cache() {
    use std::iter;

    use iroha_config::parameters::actual::{FraudMonitoring, FraudRiskBand};
    use iroha_data_model::{
        ValidationFail, account::Account, asset::AssetDefinition, domain::Domain,
        transaction::error::TransactionRejectionReason,
    };

    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let (authority, signer) = gen_account_in("fraud-cache-test");
    let domain_id: DomainId =
        DomainId::try_new("fraud-cache-test", "universal").expect("fraud-cache-test domain");
    let domain = Domain::new(domain_id.clone()).build(&authority);
    let account = Account::new(authority.clone()).build(&authority);
    let world = World::with([domain], [account], iter::empty::<AssetDefinition>());
    let mut state = State::new(world, Arc::clone(&kura), query);

    let mut pipeline = state.view().pipeline().clone();
    pipeline.stateless_cache_cap = 64;
    state.set_pipeline(pipeline);
    state.set_fraud_monitoring(FraudMonitoring {
        enabled: true,
        required_minimum_band: Some(FraudRiskBand::High),
        missing_assessment_grace: Duration::ZERO,
        ..Default::default()
    });

    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let (leader_public, leader_private) = leader.into_parts();
    let topology = Topology::new(vec![PeerId::new(leader_public.clone())]);
    let _ = commit_block_at_height(&state, &kura, &topology, &leader_private, 1, None, 0);

    let (_tx_handle, tx_time_source) = TimeSource::new_mock(Duration::from_millis(0));
    let tx =
        timed_log_transaction_builder(&state.chain_id, authority, &tx_time_source, "fraud-check")
            .with_metadata(Metadata::default())
            .sign(signer.private_key());
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx));

    let (_block_handle, block_time_source) = TimeSource::new_mock(Duration::from_millis(10));
    let builder = BlockBuilder::new_with_time_source(vec![accepted], block_time_source);
    let builder = builder.chain(0, state.view().latest_block().as_deref());
    let new_block = with_current_state_da_sidecars(builder, &state)
        .sign(&leader_private)
        .unpack(|_| {});
    let signed_block = SignedBlock::from(new_block);

    let mut voting_block: Option<super::super::VotingBlock> = None;
    let (valid_block, _) = ValidBlock::validate_keep_voting_block(
        signed_block,
        &topology,
        &state.chain_id.clone(),
        &ALICE_ID,
        &TimeSource::new_system(),
        &state,
        &mut voting_block,
        false,
    )
    .unpack(|_| {})
    .expect("block validation should complete and record transaction result");

    let committed_block: SignedBlock = valid_block.into();
    let rejection = committed_block
        .error(0)
        .expect("fraud policy rejection should be recorded for missing assessment");
    match rejection {
        TransactionRejectionReason::Validation(ValidationFail::NotPermitted(msg)) => {
            assert!(
                msg.contains("fraud monitoring requires an attached assessment"),
                "unexpected rejection message: {msg}"
            );
        }
        other => panic!("unexpected rejection reason: {other:?}"),
    }
}

// The executor upgrade is optional; a genesis without it must still pass static checks.
#[test]
fn genesis_block_without_upgrade_is_valid() {
    let (chain_id, genesis_account, block) = sample_genesis_block();

    assert!(check_genesis_block(&block, &genesis_account, &chain_id).is_ok());
}

#[test]
fn check_genesis_block_rejects_proof_policy_sidecar_substitution() {
    let (chain_id, genesis_account, mut block) = sample_genesis_block();
    let signed_header = block.header();

    block.set_da_proof_policies(Some(
        iroha_data_model::da::commitment::DaProofPolicyBundle::new(Vec::new()),
    ));
    block.replace_header_for_testing(signed_header);

    assert_eq!(
        check_genesis_block(&block, &genesis_account, &chain_id),
        Err(InvalidGenesisError::DaProofPolicyMismatch)
    );
}

#[test]
fn check_genesis_block_rejects_invalid_header_fields() {
    for invalid_field in ["height", "parent hash"] {
        let (chain_id, genesis_account, mut block) = sample_genesis_block();
        let mut header = block.header();
        match invalid_field {
            "height" => {
                header.set_height(nonzero!(2_u64));
            }
            "parent hash" => {
                header.set_prev_block_hash(Some(HashOf::from_untyped_unchecked(Hash::new(
                    b"not-a-genesis-parent",
                ))));
            }
            _ => unreachable!("fixed invalid genesis header matrix"),
        }
        block.replace_header_for_testing(header);
        let signature = BlockSignature::new(
            0,
            checked_block_signature(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key(), block.hash()),
        );
        block
            .replace_signatures([signature].into_iter().collect())
            .expect("replace signature after changing test header");

        assert_eq!(
            check_genesis_block(&block, &genesis_account, &chain_id),
            Err(InvalidGenesisError::InvalidHeader),
            "invalid genesis {invalid_field} must reject"
        );
    }
}

#[cfg(feature = "bls")]
#[test]
fn block_authenticated_genesis_ignores_invalid_per_transaction_bls_proof() {
    use iroha_data_model::prelude::*;

    let chain_id = ChainId::from("block-authenticated-bls-genesis");
    let genesis_keypair = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let unrelated_keypair = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let genesis_account = AccountId::new(genesis_keypair.public_key().clone());

    let pop = iroha_crypto::bls_normal_pop_prove(genesis_keypair.private_key())
        .expect("valid BLS proof of possession");
    let mut metadata = Metadata::default();
    metadata.insert(
        "bls_pop".parse().expect("valid BLS PoP metadata key"),
        iroha_primitives::json::Json::new(hex::encode_upper(pop)),
    );
    let mut transaction = TransactionBuilder::new(
        chain_id.clone(),
        genesis_account.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "genesis".to_owned())])
    .with_metadata(metadata)
    .sign(genesis_keypair.private_key());
    transaction.set_signature(dm_transaction::TransactionSignature(
        SignatureOf::try_new(unrelated_keypair.private_key(), transaction.payload())
            .expect("unrelated BLS key can sign the fixture payload"),
    ));
    transaction
        .verify_signature()
        .expect_err("fixture transaction proof must not authorize the genesis account");

    let block = SignedBlock::genesis(vec![transaction], genesis_keypair.private_key(), None, None);
    let world = World::with(
        [Domain::new(iroha_genesis::GENESIS_DOMAIN_ID.clone()).build(&genesis_account)],
        [Account::new(genesis_account.clone()).build(&genesis_account)],
        [],
    );
    let kura = Kura::blank_kura_for_testing();
    let state = State::new_with_chain_for_testing(
        world,
        Arc::clone(&kura),
        LiveQueryStore::start_test(),
        chain_id.clone(),
    );
    install_test_lane_manifests_for_keypairs(&state, std::slice::from_ref(&genesis_keypair));
    let mut crypto = iroha_config::parameters::actual::Crypto::default();
    if !crypto.allowed_signing.contains(&Algorithm::BlsNormal) {
        crypto.allowed_signing.push(Algorithm::BlsNormal);
    }
    state.set_crypto(crypto);
    let block = with_current_state_confidential_features(
        block,
        &state,
        &[(0, genesis_keypair.private_key())],
    );
    let topology = Topology::new(vec![PeerId::new(genesis_keypair.public_key().clone())]);
    let mut voting_block = None;

    let result = ValidBlock::validate_signed_genesis_keep_voting_block(
        block,
        &topology,
        &chain_id,
        &genesis_account,
        &TimeSource::new_system(),
        &state,
        &mut voting_block,
        dm_consensus_v2::ConsensusMode::Permissioned,
    )
    .unpack(|_| {});

    result.expect(
                "the genesis block signature authenticates the intent; its transaction proof is non-authoritative",
            );
}

#[test]
fn check_genesis_block_rejects_multisig_authority_without_unwinding() {
    use iroha_data_model::{
        account::{MultisigMember, MultisigPolicy},
        prelude::*,
    };
    let (chain_id, _, block) = sample_genesis_block();
    let member = MultisigMember::new(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.public_key().clone(), 1)
        .expect("valid member");
    let multisig_genesis =
        AccountId::new_multisig(MultisigPolicy::new(1, vec![member]).expect("valid policy"));

    assert_eq!(
        check_genesis_block(&block, &multisig_genesis, &chain_id),
        Err(InvalidGenesisError::GenesisAuthorityNotSingleKey)
    );
}

#[test]
fn genesis_block_with_da_commitments_uses_header_tree_commitment() {
    use iroha_data_model::prelude::*;
    use iroha_test_samples::{SAMPLE_GENESIS_ACCOUNT_ID, SAMPLE_GENESIS_ACCOUNT_KEYPAIR};

    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");
    let genesis_account = SAMPLE_GENESIS_ACCOUNT_ID.clone();

    let tx = TransactionBuilder::new(
        chain_id.clone(),
        genesis_account.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "genesis".to_owned())])
    .sign(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key());
    let record = test_da_commitment_record(LaneId::new(0), 1, 1, [0xAA, 0xBB, 0xCC, 0xDD, 0xEE]);
    let bundle = DaCommitmentBundle::new(vec![record]);
    let tree_commitment = bundle
        .merkle_commitment()
        .expect("non-empty bundle must have a tree commitment");

    let block = SignedBlock::genesis(
        vec![tx],
        SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key(),
        None,
        Some(bundle),
    );

    assert_eq!(block.header().da_commitments_hash(), Some(tree_commitment));
    assert!(check_genesis_block(&block, &genesis_account, &chain_id).is_ok());
}

#[test]
fn genesis_asset_definition_in_genesis_domain_is_authorized() {
    use iroha_data_model::prelude::*;
    use iroha_test_samples::{SAMPLE_GENESIS_ACCOUNT_ID, SAMPLE_GENESIS_ACCOUNT_KEYPAIR};

    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");
    let genesis_account = SAMPLE_GENESIS_ACCOUNT_ID.clone();
    let asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("genesis", "universal").expect("valid domain id"),
        "xor".parse().expect("valid asset name"),
    );
    let asset_name = asset_definition_id.name().to_string();

    let tx = TransactionBuilder::new(
        chain_id.clone(),
        genesis_account.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Register::asset_definition(
        AssetDefinition::numeric(asset_definition_id).with_name(asset_name),
    )])
    .sign(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key());

    let block = SignedBlock::genesis(
        vec![tx],
        SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key(),
        None,
        None,
    );

    assert!(check_genesis_block(&block, &genesis_account, &chain_id).is_ok());
}

#[test]
fn signed_genesis_validation_is_storage_side_effect_free() {
    use iroha_data_model::{
        block::consensus_v2::ConsensusMode,
        parameter::{Parameter, system::SumeragiParameter},
        peer::PeerId,
        prelude::*,
    };
    use iroha_genesis::GenesisBuilder;

    use crate::{kura::Kura, query::store::LiveQueryStore, sumeragi::network_topology::Topology};

    iroha_genesis::init_instruction_registry();

    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000001");
    let genesis_keypair = crate::block::checked_keypair();
    let genesis_account = AccountId::new(genesis_keypair.public_key().clone());

    let manifest = GenesisBuilder::new_without_executor(chain_id.clone(), ".")
        .append_parameter(Parameter::Sumeragi(SumeragiParameter::MaxClockDriftMs(100)))
        .next_transaction()
        .append_parameter(Parameter::Sumeragi(SumeragiParameter::MaxClockDriftMs(333)))
        .build_raw();

    let genesis = manifest
        .build_and_sign(&genesis_keypair)
        .expect("ordered genesis parameters should build");

    let genesis_domain =
        Domain::new(iroha_genesis::GENESIS_DOMAIN_ID.clone()).build(&genesis_account);
    let genesis_account_model = Account::new(genesis_account.clone()).build(&genesis_account);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new(
        World::with([genesis_domain], [genesis_account_model], []),
        Arc::clone(&kura),
        query_handle,
    );
    install_test_lane_manifests_for_keypairs(&state, std::slice::from_ref(&genesis_keypair));
    let topology = Topology::new(vec![PeerId::new(genesis_keypair.public_key().clone())]);
    let genesis_block = with_current_state_confidential_features(
        genesis.0,
        &state,
        &[(0, genesis_keypair.private_key())],
    );
    let time_source = TimeSource::new_system();
    let mut voting_block = None;

    let result = ValidBlock::validate_signed_genesis_keep_voting_block(
        genesis_block,
        &topology,
        &chain_id,
        &genesis_account,
        &time_source,
        &state,
        &mut voting_block,
        ConsensusMode::Permissioned,
    )
    .unpack(|_| {});

    if let Err((failed_block, err)) = result {
        let results = failed_block
            .results()
            .map(|result| format!("{result:?}"))
            .collect::<Vec<_>>();
        panic!(
            "ordered genesis parameter transactions should validate: {err}; results={results:?}"
        );
    }
    assert_eq!(
        kura.pipeline_sidecar_queue_len_for_testing(),
        0,
        "disposable signed-genesis validation must not publish pipeline recovery metadata"
    );
}

#[test]
fn check_genesis_block_rejects_chain_id_mismatch() {
    use iroha_data_model::prelude::*;
    use iroha_test_samples::{SAMPLE_GENESIS_ACCOUNT_ID, SAMPLE_GENESIS_ACCOUNT_KEYPAIR};

    let chain_a = ChainId::from("00000000-0000-0000-0000-000000000000");
    let chain_b = ChainId::from("11111111-1111-1111-1111-111111111111");
    let genesis_account = SAMPLE_GENESIS_ACCOUNT_ID.clone();

    let tx_a = TransactionBuilder::new(
        chain_a.clone(),
        genesis_account.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "tx_a".to_owned())])
    .sign(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key());
    let tx_b = TransactionBuilder::new(
        chain_b,
        genesis_account.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "tx_b".to_owned())])
    .sign(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key());

    let block = SignedBlock::genesis(
        vec![tx_a, tx_b],
        SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key(),
        None,
        None,
    );

    assert_eq!(
        check_genesis_block(&block, &genesis_account, &chain_a),
        Err(InvalidGenesisError::ChainIdMismatch)
    );
}
