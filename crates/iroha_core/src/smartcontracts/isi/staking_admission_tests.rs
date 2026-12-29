// Initial-dispatch fixtures begin with a policy-pristine World and explicit Nexus.
// All mandatory policies are authored into signed genesis before ordinary H2 execution.
// This grants no authority to a synthetic header or unretained source hash.
// Staking admission needs an original NPoS schedule; permissioned genesis
// deliberately forbids this policy and cannot establish the required authority.
fn original_npos_staking_state(policy: SumeragiNposParameters) -> State {
    original_npos_staking_state_with_validators(policy, None)
}

fn original_npos_staking_state_with_validators(
    policy: SumeragiNposParameters,
    validator_keys: Option<Vec<KeyPair>>,
) -> State {
    use crate::sumeragi::{
        startup,
        test_chain::{CertifiedTestChain, TestChainConfig, crypto_fixture_policy},
    };
    use iroha_data_model::parameter::system::{SumeragiConsensusMode, SumeragiParameter};
    let (world, mut nexus) = staking_fixture_world_and_nexus();
    // Match the component fixture's explicitly free fee schedule, but carry it
    // only as signed author input instead of an initialized World parameter.
    nexus.fees.base_fee = Quantity::zero();
    nexus.fees.per_byte_fee = Quantity::zero();
    nexus.fees.per_instruction_fee = Quantity::zero();
    nexus.fees.per_gas_unit_fee = Quantity::zero();
    let mut config = TestChainConfig::new(world, 0);
    config.consensus_mode = SumeragiConsensusMode::Npos;
    let length = policy.epoch_length_blocks;
    // Replace the constructor's one authored staking parameter with this
    // fixture's exact monetary profile; never remove policy from a live World.
    assert_eq!(config.genesis_parameters.len(), 1);
    config.genesis_parameters[0] = Parameter::Custom(
        committed_staking_fixture_policy()
            .into_custom_parameter()
            .expect("valid original staking policy"),
    );
    config
        .genesis_parameters
        .push(Parameter::Custom(policy.into_custom_parameter()));
    config
        .genesis_parameters
        .push(Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(
            length,
        )));
    let fee_parameter = iroha_data_model::parameter::Parameter::Custom(
        nexus
            .fees
            .clone()
            .into_custom_parameter()
            .expect("canonical signed fixture fee policy"),
    );
    if let Some(slot) = config.genesis_parameters.iter_mut().find(|parameter| {
        matches!(
            parameter,
            iroha_data_model::parameter::Parameter::Custom(value)
                if value.id() == &iroha_data_model::block::consensus::RootFeePolicy::parameter_id()
        )
    }) {
        *slot = fee_parameter;
    } else {
        config.genesis_parameters.push(fee_parameter);
    }
    config.nexus = Some(nexus);
    let account = AccountId::new(config.genesis_key.public_key().clone());
    let mode = config.consensus_mode;
    let mut signing_policy = crypto_fixture_policy();
    if let Some(keys) = validator_keys {
        // Admit both algorithms for ordinary signatures so only the signed
        // incumbent roster can determine which one a global validator needs.
        config.validator_keys = Some(keys);
        let mut algorithms = signing_policy.allowed_algorithms().to_vec();
        algorithms.push(Algorithm::MlDsa);
        algorithms.sort_unstable();
        signing_policy =
            iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(algorithms)
                .expect("explicit two-suite transaction policy");
    }
    let prepared = CertifiedTestChain::prepare_with_crypto_policy(config, signing_policy)
        .expect("original signed staking genesis");
    assert_eq!(
        prepared.genesis.consensus_metadata().mode,
        SumeragiConsensusMode::Npos,
        "the retained original signed source establishes the NPoS schedule",
    );
    let state = std::sync::Arc::try_unwrap(prepared.state)
        .unwrap_or_else(|_| panic!("unpublished staking State is unique"));
    startup::apply_genesis(
        &state,
        prepared.genesis.block().clone(),
        &account,
        mode.into(),
        None,
    )
    .expect("apply original authenticated staking genesis");
    let (_, authority) = crate::state::validator_committee::current_authority(&state.view())
        .expect("fixture owns authenticated NPoS scheduling authority");
    assert_eq!(
        (authority.first_height, authority.last_height),
        (1, length.get())
    );
    state
}

fn original_staking_header(state: &State) -> iroha_data_model::block::BlockHeader {
    iroha_data_model::block::BlockHeader::new(
        nonzero!(2_u64),
        state.view().latest_block_hash(),
        None,
        1,
        0,
    )
}

#[test]
fn staking_genesis_inputs_are_pristine_before_policy_authorship() {
    let (world, nexus) = staking_fixture_world_and_nexus();
    let parameters = world.parameters.view();
    assert!(parameters.get().crypto_policy().is_none());
    assert!(parameters.get().staking_policy().is_none());
    assert!(parameters.get().root_fees().is_none());
    assert!(world.view().sumeragi_npos_parameters().unwrap().is_none());
    assert!(world.accounts.view().get(&*ALICE_ID).is_some());
    assert_eq!(nexus.lane_catalog, staking_test_lane_catalog());
    assert_eq!(nexus.configured_lane_catalog, nexus.lane_catalog);
    assert_eq!(nexus.configured_dataspace_catalog, nexus.dataspace_catalog);
    let policy = staking_fixture_npos_policy(6);
    assert_eq!(policy.epoch_length_blocks.get(), 6);
    assert_eq!(policy.evidence_horizon_blocks, 1);
    assert_eq!(policy.slashing_delay_blocks, 1);
    policy.validate().expect("valid original epoch policy");
}

#[test]
fn staking_initial_fixture_owns_original_root_and_retains_epoch_policy() {
    let original_lanes = staking_test_lane_catalog();
    let state = original_npos_staking_state(staking_fixture_npos_policy(6));
    let parent = state
        .view()
        .latest_block_hash()
        .expect("committed original genesis");
    assert_eq!(state.network_id_ref().into_genesis_hash(), parent);
    assert_eq!(state.view().height(), 1);
    assert_eq!(state.kura().blocks_count(), 1);
    assert_eq!(
        state.view().world().parameters().staking_policy(),
        Some(&committed_staking_fixture_policy()),
    );
    assert_eq!(
        state
            .view()
            .world()
            .parameters()
            .require_crypto_policy()
            .unwrap(),
        &crate::sumeragi::test_chain::crypto_fixture_policy(),
    );
    let header = original_staking_header(&state);
    assert_eq!(header.prev_block_hash(), Some(parent));
    let mut block = state.block(header);
    let mut stx = block.transaction_for_callback_testing();
    assert!(crate::executor::root_scope::execution_root_scope(&mut stx).is_ok());
    assert_eq!(
        stx.world
            .sumeragi_npos_parameters()
            .expect("original policy decoder completes")
            .expect("retained epoch policy")
            .epoch_length_blocks
            .get(),
        6
    );
    assert_eq!(stx.nexus.lane_catalog, original_lanes);
    drop(stx);
    drop(block);
    let component = setup_state();
    let mut block = component.block(original_staking_header(&component));
    let mut stx = block.transaction_for_callback_testing();
    assert!(crate::executor::root_scope::execution_root_scope(&mut stx).is_err());
}

// Exact candidate-consent, account-authority, and transaction rollback controls.
fn signed_candidate(
    stx: &StateTransaction<'_, '_>,
    validator: &AccountId,
    peer_key: &KeyPair,
    stake: u64,
    lane_id: LaneId,
) -> RegisterPublicLaneCandidate {
    let mut registration = RegisterPublicLaneValidator::new(
        lane_id,
        validator.clone(),
        PeerId::new(peer_key.public_key().clone()),
        validator.clone(),
        Quantity::from(stake),
        Metadata::default(),
        fixture_registration_plan(stx, lane_id, validator, Quantity::from(stake)),
    );
    let registered = stx
        .world
        .peers
        .iter()
        .any(|peer| peer == &registration.peer_id);
    let key_height = if registered || stx._curr_block.is_genesis() {
        stx.block_height()
    } else {
        stx.block_height()
            + stx
                .world
                .parameters
                .get()
                .sumeragi
                .key_activation_lead_blocks
    };
    let activation_height = next_unfrozen_election_height(
        key_height,
        stx.world
            .sumeragi_npos_parameters()
            .expect("original policy decoder completes")
            .expect("NPoS schedule")
            .epoch_length_blocks
            .get(),
    )
    .expect("election height");
    registration.monetary_plan.precondition =
        PublicLaneMonetaryPreconditionV1::Registration(PublicLaneMonetaryRegistrationV1 {
            activation_height,
        });
    let authorization = PublicLaneCandidateAuthorization::new(
        *stx.network_id(),
        registration.clone(),
        activation_height,
    );
    RegisterPublicLaneCandidate {
        registration,
        activation_height,
        proof_of_possession: iroha_crypto::consensus_pop_prove(peer_key.private_key())
            .expect("candidate PoP"),
        peer_signature: iroha_crypto::SignatureOf::try_new(peer_key.private_key(), &authorization)
            .expect("candidate consent"),
    }
}

/// Commit the key list of a network founded before ML-DSA-65 voting. No instruction can add to it.
fn commit_bls_only_key_list(stx: &mut StateTransaction<'_, '_>) {
    let mut consensus = stx.world.parameters.sumeragi().clone();
    consensus.key_allowed_algorithms = vec![Algorithm::BlsNormal];
    stx.world
        .set_sumeragi_for_testing(consensus)
        .expect("valid BLS-only consensus family");
}

/// The consensus key check of a bonded candidate, without staking admission in front of it.
fn candidate_key_check(
    stx: &StateTransaction<'_, '_>,
    key: &KeyPair,
    role: ConsensusKeyRole,
) -> Result<(), String> {
    crate::smartcontracts::isi::world::isi::prepare_staking_peer_identity_with_pop(
        PeerId::new(key.public_key().clone()),
        // An unsupported suite is refused before its proof is read.
        iroha_crypto::consensus_pop_prove(key.private_key()).unwrap_or_default(),
        None,
        None,
        role,
        "candidate key check",
        stx,
    )
    .map(|_| ())
    .map_err(|error| format!("{error:?}"))
}

#[test]
fn voting_upgrade_admits_bonded_candidates_without_changing_current_voters() {
    use iroha_data_model::{isi::SetParameter, sumeragi::epoch::ValidatorVotingUpgradeV1};
    let keys = (1..=4)
        .map(|seed| KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal).unwrap())
        .collect();
    let state =
        original_npos_staking_state_with_validators(staking_fixture_npos_policy(6), Some(keys));
    let mut block = state.block(original_staking_header(&state));
    let mut stx = block.transaction_for_callback_testing();
    let (validator, _, escrow, asset) = prepare_accounts(&mut stx);
    commit_bls_only_key_list(&mut stx);
    let voters = stx.commit_topology.get().clone();
    let order = ValidatorVotingUpgradeV1 {
        network_id: *stx.network_id(),
        selection_epoch: 4,
        source: Algorithm::BlsNormal,
        target: Algorithm::MlDsa,
    };
    let instruction = SetParameter::new(Parameter::Custom(order.into_custom_parameter().unwrap()));
    let target = checked_keypair_with_algorithm(Algorithm::MlDsa);
    let candidate = signed_candidate(&stx, &validator, &target, 1000, LaneId::SINGLE);
    assert!(candidate.clone().execute(&validator, &mut stx).is_err());
    instruction.clone().execute(&validator, &mut stx).unwrap();
    assert!(
        instruction.execute(&validator, &mut stx).is_err(),
        "a live voting order cannot be replaced"
    );
    assert_eq!(
        crate::state::validator_committee::voting_upgrade(&*stx.world).unwrap(),
        Some(order)
    );
    let mut bad = candidate.clone();
    bad.proof_of_possession[0] ^= 1;
    assert!(bad.execute(&validator, &mut stx).is_err());
    candidate.execute(&validator, &mut stx).unwrap();
    assert_eq!(stx.commit_topology.get(), &voters);
    assert_eq!(
        stx.world
            .assets
            .get(&AssetId::new(asset, escrow))
            .unwrap()
            .as_ref(),
        &Quantity::from(1000_u64)
    );
    drop(stx);
    let fresh = block.transaction_for_callback_testing();
    assert_eq!(
        crate::state::validator_committee::voting_upgrade(&*fresh.world).unwrap(),
        None
    );
}

#[test]
fn a_key_outside_the_committed_list_follows_staking_admission() {
    use iroha_data_model::{
        consensus::ConsensusKeyId,
        isi::{Grant, consensus_keys},
        sumeragi::epoch::ValidatorVotingUpgradeV1,
    };
    const REFUSAL: &str = "consensus key algorithm ml-dsa is not allowed; allowed: [bls_normal]";
    let keys = (1..=4)
        .map(|seed| KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal).unwrap())
        .collect();
    let state =
        original_npos_staking_state_with_validators(staking_fixture_npos_policy(6), Some(keys));
    let mut block = state.block(original_staking_header(&state));
    let mut stx = block.transaction_for_callback_testing();
    let (validator, ..) = prepare_accounts(&mut stx);
    commit_bls_only_key_list(&mut stx);
    let bls = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let ml_dsa = checked_keypair_with_algorithm(Algorithm::MlDsa);
    let global = ConsensusKeyRole::Validator;

    // Without an order, and under the order of another network, the list alone decides.
    let order = ValidatorVotingUpgradeV1 {
        network_id: *stx.network_id(),
        selection_epoch: 4,
        source: Algorithm::BlsNormal,
        target: Algorithm::MlDsa,
    };
    let foreign = ValidatorVotingUpgradeV1 {
        network_id: iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
                b"another network",
            )),
        ),
        ..order
    };
    for published in [None, Some(foreign)] {
        if let Some(order) = published {
            let parameter = Parameter::Custom(order.into_custom_parameter().unwrap());
            stx.world.set_parameter_for_testing(parameter).unwrap();
        }
        candidate_key_check(&stx, &bls, global).expect("the list names BLS-normal");
        let error = candidate_key_check(&stx, &ml_dsa, global)
            .expect_err("the key check must refuse what staking admission refuses");
        assert!(error.contains(REFUSAL), "{error}");
        let candidate = signed_candidate(&stx, &validator, &ml_dsa, 1000, LaneId::SINGLE);
        let error = candidate.execute(&validator, &mut stx).unwrap_err();
        assert!(error.to_string().contains("incumbent signing suite"));
    }

    // A live order admits its target and nothing else.
    let parameter = Parameter::Custom(order.into_custom_parameter().unwrap());
    stx.world.set_parameter_for_testing(parameter).unwrap();
    candidate_key_check(&stx, &ml_dsa, global).expect("the live order admits its target");
    candidate_key_check(&stx, &bls, global).expect("BLS-normal registration is unchanged");
    for third in [Algorithm::BlsSmall, Algorithm::Ed25519] {
        let key = checked_keypair_with_algorithm(third);
        let error = candidate_key_check(&stx, &key, global).unwrap_err();
        assert!(
            error.contains("must use ML-DSA-65 or BLS-Normal"),
            "{error}"
        );
    }

    // The order concerns global votes. Participant lanes and every registration without a bond
    // keep the list: a lane candidate, RegisterPeerWithPop, RegisterConsensusKey and
    // RotateConsensusKey.
    let error = candidate_key_check(&stx, &ml_dsa, ConsensusKeyRole::Committee).unwrap_err();
    assert!(error.contains(REFUSAL), "{error}");
    let error = crate::smartcontracts::isi::world::isi::register_peer_identity_with_pop(
        PeerId::new(ml_dsa.public_key().clone()),
        iroha_crypto::consensus_pop_prove(ml_dsa.private_key()).unwrap(),
        None,
        None,
        global,
        "unbonded registration",
        &mut stx,
    )
    .unwrap_err();
    assert!(format!("{error:?}").contains(REFUSAL), "{error:?}");
    Grant::account_permission(
        iroha_executor_data_model::permission::governance::CanManageConsensusKeys,
        validator.clone(),
    )
    .execute(&ALICE_ID, &mut stx)
    .unwrap();
    let activation_height =
        stx.block_height() + stx.world.parameters.sumeragi().key_activation_lead_blocks;
    let record = |label: &str, key: &KeyPair, replaces: Option<ConsensusKeyId>| {
        let id = ConsensusKeyId::new(global, label);
        ConsensusKeyRecord {
            id,
            public_key: key.public_key().clone(),
            pop: Some(iroha_crypto::consensus_pop_prove(key.private_key()).unwrap()),
            activation_height,
            expiry_height: None,
            replaces,
            status: ConsensusKeyStatus::Pending,
        }
    };
    let first = record("first", &bls, None);
    let registration = |record: &ConsensusKeyRecord| consensus_keys::RegisterConsensusKey {
        id: record.id.clone(),
        record: record.clone(),
    };
    let unlisted = record("unlisted", &ml_dsa, None);
    let error = registration(&unlisted)
        .execute(&validator, &mut stx)
        .unwrap_err();
    assert!(format!("{error:?}").contains(REFUSAL), "{error:?}");
    registration(&first).execute(&validator, &mut stx).unwrap();
    let rotated = record("rotated", &ml_dsa, Some(first.id));
    let error = consensus_keys::RotateConsensusKey {
        id: rotated.id.clone(),
        record: rotated,
    }
    .execute(&validator, &mut stx)
    .unwrap_err();
    assert!(format!("{error:?}").contains(REFUSAL), "{error:?}");
    assert_eq!(
        stx.world.parameters.sumeragi().key_allowed_algorithms,
        [Algorithm::BlsNormal]
    );
}

#[test]
fn global_candidate_follows_the_authenticated_incumbent_signing_suite() {
    for (incumbent, foreign) in [
        (Algorithm::MlDsa, Algorithm::BlsNormal),
        (Algorithm::BlsNormal, Algorithm::MlDsa),
    ] {
        let keys = (1..=4)
            .map(|seed| KeyPair::try_from_seed(vec![seed; 32], incumbent).unwrap())
            .collect();
        let state =
            original_npos_staking_state_with_validators(staking_fixture_npos_policy(6), Some(keys));
        let mut block = state.block(original_staking_header(&state));
        let mut stx = block.transaction_for_callback_testing();
        let (validator, _, escrow, asset) = prepare_accounts(&mut stx);
        let escrow_asset = AssetId::new(asset, escrow);
        let prior_topology = stx.commit_topology.get().clone();
        let foreign_key = checked_keypair_with_algorithm(foreign);
        let other = signed_candidate(&stx, &validator, &foreign_key, 1000, LaneId::SINGLE);
        let error = other
            .registration
            .clone()
            .execute(&validator, &mut stx)
            .expect_err("admission must reject the foreign suite before peer lookup");
        assert!(
            error.to_string().contains("incumbent signing suite"),
            "admission must reject the foreign suite before peer lookup"
        );
        let error = other.execute(&validator, &mut stx).unwrap_err();
        assert!(error.to_string().contains("incumbent signing suite"));

        let key = checked_keypair_with_algorithm(incumbent);
        let candidate = signed_candidate(&stx, &validator, &key, 1000, LaneId::SINGLE);
        let peer = candidate.registration.peer_id.clone();
        let activation = candidate.activation_height;
        let mut bad_proof = candidate.clone();
        bad_proof.proof_of_possession[0] ^= 1;
        let error = bad_proof.execute(&validator, &mut stx).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("invalid consensus proof of possession")
        );
        let mut bad_consent = candidate.clone();
        bad_consent.registration.initial_stake = Quantity::from(2000_u64);
        let error = bad_consent.execute(&validator, &mut stx).unwrap_err();
        assert!(error.to_string().contains("candidate peer signature"));
        assert!(stx.world.assets.get(&escrow_asset).is_none());
        assert!(
            !stx.world
                .peers
                .iter()
                .any(|id| id == &peer || id.public_key() == foreign_key.public_key())
        );
        let record_key = (LaneId::SINGLE, validator.clone());
        assert!(stx.world.public_lane_validators.get(&record_key).is_none());

        crate::executor::Executor::Initial
            .execute_instruction(&mut stx, &validator, &candidate.into())
            .expect("a fresh peer may enter the unfrozen global election");
        let rebind = rebind_for_test(
            &stx,
            LaneId::SINGLE,
            &validator,
            &PeerId::new(foreign_key.public_key().clone()),
            &foreign_key,
        );
        let error = rebind.execute(&validator, &mut stx).unwrap_err();
        assert!(error.to_string().contains("incumbent signing suite"));
        let record = stx.world.public_lane_validators.get(&record_key).unwrap();
        assert_eq!(record.peer_id, peer);
        assert_eq!(record.activation_height, activation);
        assert_eq!(
            record.status,
            PublicLaneValidatorStatus::PendingActivation(activation)
        );
        assert_eq!(stx.commit_topology.get(), &prior_topology);
        assert!(!stx.commit_topology.iter().any(|voter| voter == &peer));
        assert_eq!(
            peer_consensus_key_gate_for_lane(&stx.world, &peer, activation, LaneId::SINGLE),
            ConsensusKeyGate::Live
        );
        assert_eq!(
            stx.world.assets.get(&escrow_asset).unwrap().as_ref(),
            &Quantity::from(1000_u64)
        );
    }
}

#[test]
fn initial_executor_candidate_bonds_after_key_lead_without_joining_current_topology() {
    let state = original_npos_staking_state(staking_fixture_npos_policy(6));
    let mut block = state.block(original_staking_header(&state));
    let mut stx = block.transaction_for_callback_testing();
    let (validator, _, escrow, definition) = prepare_accounts(&mut stx);
    let mut consensus = stx.world.parameters.sumeragi().clone();
    consensus.key_activation_lead_blocks = 7;
    stx.world
        .set_sumeragi_for_testing(consensus)
        .expect("valid fixture consensus family");
    let peer_key = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let candidate = signed_candidate(&stx, &validator, &peer_key, 1000, LaneId::new(42));
    let peer = candidate.registration.peer_id.clone();
    let prior_topology = stx.commit_topology.get().clone();
    crate::executor::Executor::Initial
        .execute_instruction(&mut stx, &validator, &candidate.into())
        .expect("ordinary stake owner can register a candidate without peer administration");
    let record = stx
        .world
        .public_lane_validators
        .get(&(LaneId::new(42), validator.clone()))
        .expect("candidate record");
    assert_eq!(record.activation_height, 19);
    assert_eq!(
        record.status,
        PublicLaneValidatorStatus::PendingActivation(19)
    );
    assert!(!validator_election_eligible_at_height(record, 18));
    assert!(validator_election_eligible_at_height(record, 19));
    assert_eq!(stx.commit_topology.get(), &prior_topology);
    assert!(!stx.commit_topology.iter().any(|voter| voter == &peer));
    assert_eq!(
        peer_consensus_key_gate_for_lane(&stx.world, &peer, 2, LaneId::new(42)),
        ConsensusKeyGate::NotYetActive
    );
    assert_eq!(
        peer_consensus_key_gate_for_lane(&stx.world, &peer, 19, LaneId::new(42)),
        ConsensusKeyGate::Live
    );
    assert!(
        !crate::state::peer_has_live_consensus_key_for_role(
            &stx.world,
            &peer,
            19,
            ConsensusKeyRole::Validator
        ),
        "participant enrollment cannot create a global voting key"
    );
    let escrow_asset = stx
        .world
        .assets
        .get(&AssetId::new(definition, escrow))
        .expect("stake escrow");
    assert_eq!(escrow_asset.as_ref(), &Quantity::from(1000_u64));
}

#[test]
fn candidate_rejects_other_authority_tampered_consent_and_invalid_pop() {
    let state = setup_state();
    let mut block = state.block(block_header_with_height(2));
    let mut stx = block.transaction_for_callback_testing();
    let (validator, intruder, _, _) = prepare_accounts(&mut stx);
    let peer_key = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let candidate = signed_candidate(&stx, &validator, &peer_key, 1000, LaneId::new(42));
    let peer = candidate.registration.peer_id.clone();
    assert!(candidate.clone().execute(&intruder, &mut stx).is_err());
    let mut tampered = candidate.clone();
    tampered.registration.initial_stake = Quantity::from(2000_u64);
    assert!(tampered.execute(&validator, &mut stx).is_err());
    let mut invalid_pop = candidate;
    invalid_pop.proof_of_possession = vec![0; 96];
    assert!(invalid_pop.execute(&validator, &mut stx).is_err());
    assert!(!stx.world.peers.iter().any(|id| id == &peer));
    assert!(
        stx.world
            .public_lane_validators
            .get(&(LaneId::new(42), validator.clone()))
            .is_none()
    );
}

#[test]
fn failed_candidate_transaction_rolls_back_peer_key_and_stake() {
    let state = original_npos_staking_state(SumeragiNposParameters::default());
    let mut block = state.block(original_staking_header(&state));
    let (validator, delegator, escrow, definition, nexus) = {
        let mut stx = block.transaction_for_callback_testing();
        let (validator, delegator, escrow, definition) = prepare_accounts(&mut stx);
        let nexus = stx.nexus.clone();
        stx.apply();
        (validator, delegator, escrow, definition, nexus)
    };
    let peer_key = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let peer = PeerId::new(peer_key.public_key().clone());
    {
        let mut stx = block.transaction_for_callback_testing();
        *stx.nexus = nexus.clone();
        let lane = LaneId::new(42);
        let candidate = signed_candidate(&stx, &validator, &peer_key, 1_000, lane);
        crate::executor::Executor::Initial
            .execute_instruction(&mut stx, &validator, &candidate.into())
            .expect("first transaction instruction bonds the candidate");
        assert!(
            stx.world.peers.iter().any(|id| id == &peer),
            "the rejected transaction must contain a successful peer write"
        );
        assert!(
            stx.world
                .public_lane_stake_custody
                .get(&(lane, validator.clone()))
                .is_some(),
            "the rejected transaction must contain a successful custody write"
        );
        let unauthorized_bond = BondPublicLaneStake {
            monetary_plan: fixture_bond_plan(&stx, lane, &validator, &delegator, Quantity::one()),
            lane_id: lane,
            validator: validator.clone(),
            staker: delegator.clone(),
            amount: Quantity::one(),
            metadata: Metadata::default(),
        };
        let error = crate::executor::Executor::Initial
            .execute_instruction(&mut stx, &validator, &unauthorized_bond.into())
            .expect_err("a later unauthorized bond rejects the whole transaction");
        assert!(matches!(
            error,
            iroha_data_model::executor::ValidationFail::InstructionFailed(
                Error::InvariantViolation(message)
            ) if message.contains("authority must match staker")
        ));
        // A rejected multi-instruction transaction drops its entire StateTransaction.
    }
    let mut stx = block.transaction_for_callback_testing();
    *stx.nexus = nexus;
    assert!(!stx.world.peers.iter().any(|id| id == &peer));
    assert!(
        stx.world
            .consensus_keys_by_pk()
            .get(&peer.public_key().to_string())
            .is_none()
    );
    assert!(
        stx.world
            .public_lane_validators
            .get(&(LaneId::new(42), validator.clone()))
            .is_none()
    );
    assert!(
        stx.world
            .assets
            .get(&AssetId::new(definition.clone(), escrow))
            .is_none()
    );
    assert_eq!(
        stx.world
            .assets
            .get(&AssetId::new(definition, validator))
            .expect("candidate's source balance after rollback")
            .as_ref(),
        &Quantity::from(10_000_u64)
    );
}

#[test]
fn global_activation_checks_the_signed_genesis_suite_after_genesis() {
    let keys = (1..=4)
        .map(|seed| KeyPair::try_from_seed(vec![seed; 32], Algorithm::MlDsa).unwrap())
        .collect();
    let state =
        original_npos_staking_state_with_validators(staking_fixture_npos_policy(6), Some(keys));
    // Start each attempt from the same signed genesis and a live key.
    // The voting suite and incumbent membership are independent checks.
    for (candidate, refusal) in [
        (Some(Algorithm::BlsNormal), Some("incumbent signing suite")),
        (
            Some(Algorithm::MlDsa),
            Some("prepared epoch key transition"),
        ),
        (None, None),
    ] {
        let mut block = state.block(original_staking_header(&state));
        let mut stx = block.transaction_for_callback_testing();
        let (validator, _, _, _) = prepare_accounts(&mut stx);
        let lane = LaneId::SINGLE;
        let record = (lane, validator.clone());
        let original = stx.commit_topology.get().clone();
        let peer = if let Some(algorithm) = candidate {
            let key = checked_keypair_with_algorithm(algorithm);
            let peer = PeerId::new(key.public_key().clone());
            assert!(!original.contains(&peer));
            let _ = stx.world.peers.push(peer.clone());
            peer
        } else {
            original.first().expect("genesis voter").clone()
        };
        seed_validator_consensus_key(&mut stx, &peer, ConsensusKeyStatus::Active);
        insert_validator_record_for_key(
            &mut stx,
            lane,
            lane,
            &validator,
            PublicLaneValidatorStatus::PendingActivation(2),
            Quantity::from(1000_u64),
        );
        stx.world
            .public_lane_validators
            .get_mut(&record)
            .unwrap()
            .peer_id = peer;
        stx.apply();
        let mut stx = block.transaction_for_callback_testing();
        let result =
            ActivatePublicLaneValidator::new(lane, validator.clone()).execute(&validator, &mut stx);
        let expected = if let Some(reason) = refusal {
            let err = result.expect_err("unauthorized global activation");
            assert!(err.to_string().contains(reason), "{err}");
            // Lifecycle maintenance can advance matured rows in the working
            // overlay. Reject the transaction before checking its effects.
            drop(stx);
            PublicLaneValidatorStatus::PendingActivation(2)
        } else {
            result.expect("an incumbent with the matching voting suite may activate");
            stx.apply();
            PublicLaneValidatorStatus::Active
        };
        let observed = block.transaction_for_callback_testing();
        assert_eq!(
            observed
                .world
                .public_lane_validators
                .get(&record)
                .unwrap()
                .status,
            expected
        );
        assert_eq!(observed.commit_topology.get(), &original);
    }
}

#[test]
fn activation_requires_validator_authority_after_genesis() {
    let state = setup_state();
    let mut block = state.block(block_header_with_height(2));
    let mut stx = block.transaction_for_callback_testing();
    let (validator, intruder, _, _) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(42);
    RegisterPublicLaneValidator::new(
        lane_id,
        validator.clone(),
        validator_peer_id(&validator),
        validator.clone(),
        Quantity::from(1000_u64),
        Metadata::default(),
        fixture_registration_plan(&stx, lane_id, &validator, Quantity::from(1000_u64)),
    )
    .execute(&validator, &mut stx)
    .expect("registration");
    let instruction = ActivatePublicLaneValidator::new(lane_id, validator.clone());
    let error = instruction
        .clone()
        .execute(&intruder, &mut stx)
        .expect_err("foreign activation");
    assert!(error.to_string().contains("authority must match validator"));
    let error = instruction
        .execute(&validator, &mut stx)
        .expect_err("future boundary");
    assert!(error.to_string().contains("activation height not reached"));
}

#[test]
fn registered_participant_peer_requires_consent_even_for_the_validator_owner() {
    let state = setup_state();
    let mut block = state.block(block_header_with_height(2));
    let mut stx = block.transaction_for_callback_testing();
    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let peer_key = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let peer = PeerId::new(peer_key.public_key().clone());
    stx.world.peers.push(peer.clone());
    stx.commit_topology.get_mut().push(peer.clone());
    seed_validator_consensus_key(&mut stx, &peer, ConsensusKeyStatus::Active);
    let key_id = crate::state::derive_committee_key_id(peer.public_key());
    stx.world
        .consensus_keys
        .get_mut(&key_id)
        .expect("live key")
        .pop = Some(iroha_crypto::bls_normal_pop_prove(peer_key.private_key()).expect("PoP"));
    let lane_id = LaneId::new(42);
    let candidate = signed_candidate(&stx, &validator, &peer_key, 1000, lane_id);
    let error = candidate
        .registration
        .clone()
        .execute(&validator, &mut stx)
        .expect_err("plain registration cannot squat another consensus identity");
    assert!(error.to_string().contains("network-bound consent"));
    candidate
        .execute(&validator, &mut stx)
        .expect("signed participant candidate owns its existing peer binding");
    assert_eq!(
        stx.world
            .public_lane_validators
            .get(&(lane_id, validator.clone()))
            .expect("registered participant")
            .peer_id,
        peer
    );
}

#[test]
fn pending_rebind_requires_network_bound_replacement_peer_consent() {
    let mut state = setup_state();
    set_epoch_length(&mut state, 6);
    let mut block = state.block(block_header_with_height(2));
    let mut stx = block.transaction_for_callback_testing();
    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(42);
    RegisterPublicLaneValidator::new(
        lane_id,
        validator.clone(),
        validator_peer_id(&validator),
        validator.clone(),
        Quantity::from(1000_u64),
        Metadata::default(),
        fixture_registration_plan(&stx, lane_id, &validator, Quantity::from(1000_u64)),
    )
    .execute(&validator, &mut stx)
    .expect("register owner-bound peer");
    let replacement_key = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let replacement = PeerId::new(replacement_key.public_key().clone());
    stx.world.peers.push(replacement.clone());
    seed_validator_consensus_key(&mut stx, &replacement, ConsensusKeyStatus::Active);
    let activation_height = stx
        .world
        .public_lane_validators
        .get(&(lane_id, validator.clone()))
        .expect("registered validator")
        .activation_height;
    let payload = PublicLanePeerBindingAuthorization::new(
        *stx.network_id(),
        lane_id,
        validator.clone(),
        replacement.clone(),
        activation_height,
        validator_peer_id(&validator),
    );
    let mut stale_payload = payload.clone();
    stale_payload.activation_height += 6;
    let stale_signature =
        iroha_crypto::SignatureOf::try_new(replacement_key.private_key(), &stale_payload)
            .expect("future-tenure signature");
    let error = RebindPublicLaneValidatorPeer::new(
        lane_id,
        validator.clone(),
        replacement.clone(),
        stale_signature,
    )
    .execute(&validator, &mut stx)
    .expect_err("consent from another validator tenure");
    assert!(error.to_string().contains("replacement peer signature"));
    let mut wrong_previous = payload.clone();
    wrong_previous.previous_peer_id = replacement.clone();
    let stale_signature =
        iroha_crypto::SignatureOf::try_new(replacement_key.private_key(), &wrong_previous)
            .expect("wrong-binding signature");
    assert!(
        RebindPublicLaneValidatorPeer::new(
            lane_id,
            validator.clone(),
            replacement.clone(),
            stale_signature,
        )
        .execute(&validator, &mut stx)
        .is_err()
    );
    let mut wrong_network = payload.clone();
    wrong_network.network_id = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"another-network")),
    );
    let wrong_network_signature =
        iroha_crypto::SignatureOf::try_new(replacement_key.private_key(), &wrong_network)
            .expect("wrong-network signature");
    assert!(
        RebindPublicLaneValidatorPeer::new(
            lane_id,
            validator.clone(),
            replacement.clone(),
            wrong_network_signature,
        )
        .execute(&validator, &mut stx)
        .is_err()
    );
    let signature = iroha_crypto::SignatureOf::try_new(replacement_key.private_key(), &payload)
        .expect("replacement consent");
    let replay_signature = signature.clone();
    RebindPublicLaneValidatorPeer::new(lane_id, validator.clone(), replacement.clone(), signature)
        .execute(&validator, &mut stx)
        .expect("consenting replacement");
    let replay = RebindPublicLaneValidatorPeer::new(
        lane_id,
        validator.clone(),
        replacement.clone(),
        replay_signature,
    )
    .execute(&validator, &mut stx)
    .expect_err("old-binding consent cannot authorize a same-peer replay");
    assert!(replay.to_string().contains("replacement peer signature"));
    assert_eq!(
        stx.world
            .public_lane_validators
            .get(&(lane_id, validator))
            .expect("validator")
            .peer_id,
        replacement
    );
}

#[test]
fn missed_readiness_reentry_requires_fresh_owner_and_same_peer_consent() {
    use crate::{
        state::validator_committee::tests::{fixture_with_native_selection, outcome},
        sumeragi::{epoch_election::election_seed, test_chain::CertifiedTestChain},
    };
    use iroha_crypto::SignatureOf;

    // A global rebind authenticates the current signing suite against the
    // committed native result and the applied successor schedule.
    let mut chain = CertifiedTestChain::npos_boundary_fixture();
    let network = chain.network_id();
    let selection = chain.committed(9);
    let seed = election_seed(network, 0, selection.commitment().beacon.as_ref().unwrap()).unwrap();
    chain.commit(Vec::new());
    chain.advance_to_npos_pre_boundary_fixture();
    let stale = chain.committed(19).block_hash();
    chain.commit(Vec::new());
    assert_eq!(chain.height(), 20);
    let cutoff = chain.committed(20).block_hash();
    let successor = chain.proposal(None, Vec::new());
    let mut block = chain.state().block(successor.header());
    let mut stx = block.transaction_for_callback_testing();

    // Stage only the missed-seat record and its verified attempt in the
    // successor overlay. Both consent challenges use actual history hashes.
    let mut fixture = fixture_with_native_selection(4, network, selection.block_hash(), seed);
    let key = KeyPair::try_from_seed(vec![1; 32], Algorithm::BlsNormal).unwrap();
    let peer = PeerId::new(key.public_key().clone());
    let index = fixture
        .transition
        .preparation
        .committee
        .iter()
        .position(|seat| seat.validator == peer)
        .unwrap();
    fixture.transition.readiness.remove(index);
    fixture.transition.outcome = Some(outcome(&fixture, false));
    crate::state::validator_committee::verify_progress(&fixture.world.view(), &fixture.transition)
        .unwrap();
    stx.world
        .validator_committee_transitions
        .insert(2, fixture.transition);
    let owner = chain.genesis_account().clone();
    let id = (LaneId::SINGLE, owner.clone());
    let waiting = PublicLaneValidatorRecord {
        lane_id: LaneId::SINGLE,
        validator: owner.clone(),
        peer_id: peer.clone(),
        stake_account: owner.clone(),
        total_stake: 1_000_u64.into(),
        self_stake: 1_000_u64.into(),
        metadata: Metadata::default(),
        status: PublicLaneValidatorStatus::AwaitingReadiness(2),
        activation_height: 1,
        election_exit_height: None,
        deactivation_height: None,
    };
    stx.world
        .public_lane_validators
        .insert(id.clone(), waiting.clone());
    assert!(validator_tenure_contains_height(&waiting, 31).unwrap());
    assert!(!validator_election_eligible_at_height(&waiting, 31));
    let renew = |cutoff| {
        let consent = PublicLanePeerBindingAuthorization::renew_readiness(
            network,
            owner.clone(),
            peer.clone(),
            1,
            cutoff,
        );
        RebindPublicLaneValidatorPeer::new(
            LaneId::SINGLE,
            owner.clone(),
            peer.clone(),
            SignatureOf::try_new(key.private_key(), &consent).unwrap(),
        )
    };
    let ordinary = rebind_for_test(&stx, LaneId::SINGLE, &owner, &peer, &key);
    assert!(ordinary.execute(&owner, &mut stx).is_err());
    assert!(renew(stale).execute(&owner, &mut stx).is_err());
    assert!(
        renew(cutoff)
            .execute(&gen_account_in("nexus").0, &mut stx)
            .is_err()
    );
    assert_eq!(stx.world.public_lane_validators.get(&id), Some(&waiting));
    renew(cutoff).execute(&owner, &mut stx).unwrap();
    let active = stx.world.public_lane_validators.get(&id).unwrap();
    assert!(validator_election_eligible_at_height(active, 31));
    assert_eq!(active.status, PublicLaneValidatorStatus::Active);
    assert_eq!(active.peer_id, waiting.peer_id);
    assert_eq!(active.activation_height, waiting.activation_height);
    assert!(renew(cutoff).execute(&owner, &mut stx).is_err());
}

#[test]
fn global_candidate_without_authenticated_schedule_fails_before_any_write() {
    let state = setup_state();
    let mut block = state.block(block_header_with_height(2));
    let (validator, escrow, definition, nexus) = {
        let mut stx = block.transaction_for_callback_testing();
        let (validator, _, escrow, definition) = prepare_accounts(&mut stx);
        let nexus = stx.nexus.clone();
        stx.apply();
        (validator, escrow, definition, nexus)
    };
    let mut stx = block.transaction_for_callback_testing();
    *stx.nexus = nexus.clone();
    let peer_key = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let mut candidate = signed_candidate(&stx, &validator, &peer_key, 1000, LaneId::new(42));
    candidate.registration.lane_id = LaneId::SINGLE;
    let authorization = PublicLaneCandidateAuthorization::new(
        *stx.network_id(),
        candidate.registration.clone(),
        candidate.activation_height,
    );
    candidate.peer_signature =
        iroha_crypto::SignatureOf::try_new(peer_key.private_key(), &authorization)
            .expect("exact candidate consent");
    let error = candidate
        .execute(&validator, &mut stx)
        .expect_err("global admission needs the exact committed finality anchor");
    assert!(matches!(
        error,
        Error::InvariantViolation(message)
            if message.as_ref() == "height 0 is not committed in this view"
    ));
    // Reject the actual transaction, then inspect the independent next overlay.
    drop(stx);
    let mut stx = block.transaction_for_callback_testing();
    *stx.nexus = nexus;
    assert!(
        !stx.world
            .peers
            .iter()
            .any(|peer| peer.public_key() == peer_key.public_key())
    );
    assert!(
        stx.world
            .consensus_keys_by_pk()
            .get(&peer_key.public_key().to_string())
            .is_none()
    );
    assert!(
        stx.world
            .public_lane_validators
            .get(&(LaneId::SINGLE, validator))
            .is_none()
    );
    assert!(
        stx.world
            .assets
            .get(&AssetId::new(definition, escrow))
            .is_none()
    );
}

#[test]
fn candidate_requires_committed_schedule_and_rejects_expired_tenure_consent() {
    let state = setup_state();
    let mut block = state.block(block_header_with_height(2));
    let mut stx = block.transaction_for_callback_testing();
    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let peer_key = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let candidate = signed_candidate(&stx, &validator, &peer_key, 1000, LaneId::new(42));
    let mut outdated = candidate.clone();
    outdated.activation_height += 1;
    let error = outdated
        .execute(&validator, &mut stx)
        .expect_err("consent for another boundary");
    assert!(
        error
            .to_string()
            .contains("consent targets activation height")
    );
    {
        // Intentionally missing-policy fixture; retain a complete owned graph
        // before replacing only this transaction's parameter value.
        let mut authored = stx.world.parameters.get().get().clone();
        let removed = authored
            .remove_custom_parameter(&SumeragiNposParameters::parameter_id())
            .expect("optional fixture parameter removal");
        let retained = crate::pipeline_gas_policy::RetainedStateParameters::try_copy_for_testing(
            &authored,
            stx.world.sccp_committee_generations.allocation_budget(),
        )
        .expect("funded missing-policy fixture");
        *stx.world.parameters.get_mut() = retained;
        removed
    };
    let error = candidate
        .execute(&validator, &mut stx)
        .expect_err("missing committed schedule");
    assert!(
        error
            .to_string()
            .contains("committed NPoS election parameters")
    );
    assert!(
        !stx.world
            .peers
            .iter()
            .any(|peer| peer.public_key() == peer_key.public_key())
    );
}

#[test]
fn participant_binding_does_not_enter_global_pool_even_with_validator_key() {
    let state = setup_state();
    let mut block = state.block(block_header_with_height(2));
    let mut stx = block.transaction_for_callback_testing();
    let (validator, _, escrow, definition) = prepare_accounts(&mut stx);
    stx.commit_topology
        .get_mut()
        .push(validator_peer_id(&validator));
    let peer_key = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let peer = PeerId::new(peer_key.public_key().clone());
    let _ = stx.world.peers.push(peer.clone());
    seed_validator_consensus_key(&mut stx, &peer, ConsensusKeyStatus::Active);
    let committee_key = crate::state::derive_committee_key_id(peer.public_key());
    stx.world
        .consensus_keys
        .get_mut(&committee_key)
        .expect("participant consensus key")
        .pop = Some(iroha_crypto::bls_normal_pop_prove(peer_key.private_key()).expect("PoP"));
    let candidate = signed_candidate(&stx, &validator, &peer_key, 1000, LaneId::new(42));
    candidate
        .execute(&validator, &mut stx)
        .expect("participant candidate can retain its own signed peer binding");
    assert!(
        stx.world
            .public_lane_validators
            .get(&(LaneId::new(42), validator))
            .is_some()
    );
    assert_eq!(
        stx.world
            .assets
            .get(&AssetId::new(definition, escrow))
            .expect("participant stake escrow")
            .as_ref(),
        &Quantity::from(1000_u64)
    );
    let global_candidates = crate::state::epoch_validator_candidate_peer_ids_from_world(
        &stx.world,
        stx.commit_topology.iter().cloned(),
        stx.block_height(),
        &stx.nexus,
        None,
    );
    assert!(!global_candidates.contains(&peer));
}

#[test]
fn participant_exit_and_unbonds_keep_reserved_custody_until_liability_ends() {
    let mut policy = committed_staking_fixture_policy();
    policy.min_validator_stake = 1000_u64.into();
    let mut state = setup_state_with_staking_policy(policy);
    set_epoch_length(&mut state, 6);
    let mut block = state.block(block_header_with_height(2));
    let mut stx = block.transaction_for_callback_testing();
    let (validator, delegator, escrow, definition) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(42);

    RegisterPublicLaneValidator::new(
        lane_id,
        validator.clone(),
        validator_peer_id(&validator),
        validator.clone(),
        2000_u64.into(),
        delegation_fixture_terms(),
        fixture_registration_plan(&stx, lane_id, &validator, Quantity::from(2000_u64)),
    )
    .execute(&validator, &mut stx)
    .expect("seed retained validator before topology freeze");
    BondPublicLaneStake {
        monetary_plan: fixture_bond_plan(
            &stx,
            lane_id,
            &(validator.clone()),
            &(delegator.clone()),
            Quantity::from(100_u64),
        ),
        lane_id,
        validator: validator.clone(),
        staker: delegator.clone(),
        amount: 100_u64.into(),
        metadata: delegation_fixture_terms(),
    }
    .execute(&delegator, &mut stx)
    .expect("delegation is admitted before the exit request");
    let release_at_ms = stx.block_unix_timestamp_ms();
    ExitPublicLaneValidator {
        lane_id,
        validator: validator.clone(),
        release_at_ms,
    }
    .execute(&validator, &mut stx)
    .expect("participant exit records a future election cutoff");
    let unbond = |staker: &AccountId, amount, label| SchedulePublicLaneUnbond {
        lane_id,
        validator: validator.clone(),
        staker: staker.clone(),
        amount: Quantity::from(amount),
        request_id: Hash::new(label),
        release_at_ms,
    };
    unbond(&validator, 1000_u64, "participant-self-unbond-a")
        .execute(&validator, &mut stx)
        .expect("owner may schedule a slashable withdrawal");
    unbond(&validator, 1000_u64, "participant-self-unbond-b")
        .execute(&validator, &mut stx)
        .expect(
            "a participant may schedule the rest of its self stake while custody stays reserved",
        );
    let nexus = stx.nexus.clone();
    let delegator_asset = AssetId::new(definition.clone(), delegator.clone());
    let delegator_before = stx
        .world
        .assets
        .get(&delegator_asset)
        .unwrap()
        .as_ref()
        .clone();
    stx.apply();
    let mut stx = block.transaction_for_callback_testing();
    *stx.nexus = nexus.clone();
    let error = BondPublicLaneStake {
        monetary_plan: fixture_bond_plan(
            &stx,
            lane_id,
            &validator,
            &delegator,
            Quantity::from(100_u64),
        ),
        lane_id,
        validator: validator.clone(),
        staker: delegator.clone(),
        amount: 100_u64.into(),
        metadata: Metadata::default(),
    }
    .execute(&delegator, &mut stx)
    .expect_err("an exit request rejects new stake even in a participant lane");
    assert!(matches!(
        error,
        Error::InvariantViolation(message) if message.contains("does not accept new stake")
    ));
    // Drop the rejected transaction; all existing withdrawal liabilities survive.
    drop(stx);
    let mut stx = block.transaction_for_callback_testing();
    *stx.nexus = nexus;
    assert_eq!(
        stx.world.assets.get(&delegator_asset).unwrap().as_ref(),
        &delegator_before
    );
    unbond(&delegator, 100_u64, "global-safe-delegator-unbond")
        .execute(&delegator, &mut stx)
        .expect("delegator may schedule a slashable withdrawal");
    let key = (lane_id, validator.clone());
    let record = stx
        .world
        .public_lane_validators
        .get(&key)
        .expect("retained validator");
    assert!(record.self_stake.is_zero());
    assert!(record.election_exit_height.is_some());
    assert!(record.deactivation_height.is_some());
    let share = stx
        .world
        .public_lane_stake_shares
        .get(&(lane_id, validator.clone(), validator))
        .expect("retained pending self stake");
    assert_eq!(share.pending_unbonds.len(), 2);
    assert!(
        share
            .pending_unbonds
            .values()
            .all(|pending| { pending.liability_release_height > pending.slashable_through_height })
    );
    let escrow_balance = stx
        .world
        .assets
        .get(&AssetId::new(definition, escrow))
        .expect("principal remains in escrow");
    assert_eq!(escrow_balance.as_ref(), &Quantity::from(2100_u64));
}

#[test]
fn self_bond_restores_minimum_without_rewriting_candidate_identity() {
    let mut state = setup_state();
    set_epoch_length(&mut state, 6);
    let mut block = state.block(block_header_with_height(2));
    let mut stx = block.transaction_for_callback_testing();
    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(42);
    RegisterPublicLaneValidator::new(
        lane_id,
        validator.clone(),
        validator_peer_id(&validator),
        validator.clone(),
        1000_u64.into(),
        Metadata::default(),
        fixture_registration_plan(&stx, lane_id, &validator, Quantity::from(1000_u64)),
    )
    .execute(&validator, &mut stx)
    .expect("seed retained validator");
    let original_peer = stx
        .world
        .public_lane_validators
        .get(&(lane_id, validator.clone()))
        .expect("candidate")
        .peer_id
        .clone();
    // A governance minimum increase may be met by a further exact self bond.
    let mut successor = stx.staking_monetary_policy().unwrap().clone();
    successor.min_validator_stake = 2000_u64.into();
    stx.world
        .set_parameter_for_testing(Parameter::Custom(
            successor.into_custom_parameter().unwrap(),
        ))
        .unwrap();
    stx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    let mut block = state.block(block_header_with_height(3));
    let mut stx = block.transaction_for_callback_testing();
    assert_eq!(
        stx.staking_monetary_policy().unwrap().min_validator_stake,
        Quantity::from(2000_u64)
    );
    BondPublicLaneStake {
        monetary_plan: fixture_bond_plan(
            &stx,
            lane_id,
            &validator,
            &validator,
            Quantity::from(1000_u64),
        ),
        lane_id,
        validator: validator.clone(),
        staker: validator.clone(),
        amount: 1000_u64.into(),
        metadata: Metadata::default(),
    }
    .execute(&validator, &mut stx)
    .expect("owner may restore the minimum without changing the peer binding");
    assert_eq!(
        stx.world
            .public_lane_validators
            .get(&(lane_id, validator.clone()))
            .expect("validator")
            .self_stake,
        Quantity::from(2000_u64)
    );
    assert_eq!(
        stx.world
            .public_lane_validators
            .get(&(lane_id, validator.clone()))
            .expect("candidate")
            .peer_id,
        original_peer
    );
}

/// Probe the opening filter against the exact pending seats of the election fixture.
pub(crate) fn assert_pq_opening_guard(world: &impl WorldReadOnly) {
    let original = world.public_lane_validators().iter().next().unwrap().1;
    let mut below = original.clone();
    below.self_stake = Quantity::from(999_u64);
    below.total_stake = below.self_stake.clone();
    assert!(ensure_pq_opening_preserved(world, 7, original, &below).is_err());
    assert!(ensure_pq_opening_preserved(world, 7, &below, original).is_err());
    assert!(ensure_pq_opening_preserved(world, 8, original, &below).is_ok());

    let mut bonded = original.clone();
    bonded.self_stake = Quantity::from(1001_u64);
    bonded.total_stake = bonded.self_stake.clone();
    assert!(ensure_pq_opening_preserved(world, 7, original, &bonded).is_ok());
    let mut exiting = original.clone();
    exiting.election_exit_height = Some(13);
    assert!(ensure_pq_opening_preserved(world, 7, original, &exiting).is_ok());
    let mut candidate = original.clone();
    candidate.peer_id = checked_peer_id();
    assert!(ensure_pq_opening_preserved(world, 7, &candidate, original).is_err());
    let mut other = candidate.clone();
    other.self_stake = below.self_stake.clone();
    other.total_stake = other.self_stake.clone();
    assert!(ensure_pq_opening_preserved(world, 7, &candidate, &other).is_ok());
    candidate.lane_id = LaneId::new(42);
    other.lane_id = candidate.lane_id;
    other.peer_id = original.peer_id.clone();
    assert!(ensure_pq_opening_preserved(world, 7, &candidate, &other).is_ok());
}

#[test]
fn frozen_global_binding_allows_requests_but_rejects_tenure_or_peer_rewrites() {
    let state = setup_state();
    let mut block = state.block(block_header_with_height(2));
    let mut stx = block.transaction_for_callback_testing();
    let (validator, delegator, _, _) = prepare_accounts(&mut stx);
    let original = PublicLaneValidatorRecord {
        lane_id: LaneId::SINGLE,
        validator: validator.clone(),
        peer_id: validator_peer_id(&validator),
        stake_account: validator.clone(),
        total_stake: Quantity::from(1000_u64),
        self_stake: Quantity::from(1000_u64),
        metadata: Metadata::default(),
        status: PublicLaneValidatorStatus::Active,
        activation_height: 1,
        election_exit_height: None,
        deactivation_height: None,
    };
    let key = (LaneId::SINGLE, validator);
    stx.world
        .public_lane_validators
        .insert(key.clone(), original.clone());
    stx.commit_topology.get_mut().push(original.peer_id.clone());
    let mut requested = original.clone();
    requested.election_exit_height = Some(13);
    requested.status = PublicLaneValidatorStatus::Exiting(0);
    ensure_frozen_validator_binding_preserved(&stx, &requested, "request_exit")
        .expect("an exit request cannot revoke the authenticated tenure");
    for mutation in 0..3 {
        let mut replacement = requested.clone();
        match mutation {
            0 => replacement.peer_id = validator_peer_id(&delegator),
            1 => replacement.activation_height += 1,
            _ => replacement.deactivation_height = Some(13),
        }
        let error = ensure_frozen_validator_binding_preserved(&stx, &replacement, "rewrite")
            .expect_err("the current seat must retain its peer and actual tenure");
        assert!(
            error
                .to_string()
                .contains("current or frozen validator binding")
        );
        assert_eq!(stx.world.public_lane_validators.get(&key), Some(&original));
    }
}

#[test]
fn requested_exit_excludes_future_elections_without_ending_voting_or_slashing_tenure() {
    let owner = ALICE_ID.clone();
    let mut record = PublicLaneValidatorRecord {
        lane_id: LaneId::SINGLE,
        validator: owner.clone(),
        peer_id: validator_peer_id(&owner),
        stake_account: owner,
        total_stake: Quantity::from(1000_u64),
        self_stake: Quantity::from(1000_u64),
        metadata: Metadata::default(),
        status: PublicLaneValidatorStatus::Exiting(0),
        activation_height: 1,
        election_exit_height: None,
        deactivation_height: None,
    };
    schedule_validator_deactivation(&mut record, 13, true).unwrap();
    assert!(validator_election_eligible_at_height(&record, 12));
    assert!(!validator_election_eligible_at_height(&record, 13));
    assert!(validator_tenure_contains_height(&record, 100).unwrap());
    assert_eq!(record.deactivation_height, None);
    schedule_validator_deactivation(&mut record, 19, false).unwrap();
    assert_eq!(record.election_exit_height, Some(13));
    assert_eq!(record.deactivation_height, Some(19));
    assert!(validator_tenure_contains_height(&record, 18).unwrap());
    assert!(!validator_tenure_contains_height(&record, 19).unwrap());
}
