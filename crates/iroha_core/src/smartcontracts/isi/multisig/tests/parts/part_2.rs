#[test]
fn rekey_public_lane_validators_ignores_mismatched_rows() {
    let state = blank_multisig_state("multisig-rekey-public-lane-validators");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();

    let old_key = checked_keypair();
    let old_account = new_account_id(&old_key);
    let new_key = checked_keypair();
    let new_account = new_account_id(&new_key);
    let valid_lane = iroha_data_model::nexus::LaneId::new(8);
    let malformed_lane = iroha_data_model::nexus::LaneId::new(9);
    let active = iroha_data_model::nexus::PublicLaneValidatorStatus::Active;
    let reward_asset_definition = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("multisig", "universal").expect("reward asset domain"),
        "reward".parse().expect("reward asset name"),
    );
    let old_reward_asset =
        iroha_data_model::asset::AssetId::new(reward_asset_definition.clone(), old_account.clone());
    let new_reward_asset =
        iroha_data_model::asset::AssetId::new(reward_asset_definition.clone(), new_account.clone());

    state_transaction.world.public_lane_validators.insert(
        (valid_lane, old_account.clone()),
        iroha_data_model::nexus::PublicLaneValidatorRecord {
            lane_id: valid_lane,
            validator: old_account.clone(),
            peer_id: iroha_data_model::peer::PeerId::from(
                old_account.expect_single_signatory().clone(),
            ),
            stake_account: old_account.clone(),
            total_stake: iroha_primitives::numeric::Quantity::from(1_u32),
            self_stake: iroha_primitives::numeric::Quantity::from(1_u32),
            metadata: Metadata::default(),
            status: active.clone(),
            activation_epoch: Some(1),
            activation_height: Some(1),
            last_reward_epoch: None,
        },
    );
    state_transaction.world.public_lane_validators.insert(
        (malformed_lane, new_account.clone()),
        iroha_data_model::nexus::PublicLaneValidatorRecord {
            lane_id: malformed_lane,
            validator: old_account.clone(),
            peer_id: iroha_data_model::peer::PeerId::from(
                old_account.expect_single_signatory().clone(),
            ),
            stake_account: old_account.clone(),
            total_stake: iroha_primitives::numeric::Quantity::from(2_u32),
            self_stake: iroha_primitives::numeric::Quantity::from(2_u32),
            metadata: Metadata::default(),
            status: active,
            activation_epoch: Some(1),
            activation_height: Some(1),
            last_reward_epoch: None,
        },
    );
    state_transaction.world.public_lane_stake_shares.insert(
        (valid_lane, old_account.clone(), old_account.clone()),
        iroha_data_model::nexus::PublicLaneStakeShare {
            lane_id: valid_lane,
            validator: old_account.clone(),
            staker: old_account.clone(),
            bonded: iroha_primitives::numeric::Quantity::from(3_u32),
            pending_unbonds: BTreeMap::new(),
            metadata: Metadata::default(),
        },
    );
    state_transaction.world.public_lane_stake_shares.insert(
        (malformed_lane, old_account.clone(), old_account.clone()),
        iroha_data_model::nexus::PublicLaneStakeShare {
            lane_id: malformed_lane,
            validator: new_account.clone(),
            staker: old_account.clone(),
            bonded: iroha_primitives::numeric::Quantity::from(4_u32),
            pending_unbonds: BTreeMap::new(),
            metadata: Metadata::default(),
        },
    );
    state_transaction.world.public_lane_rewards.insert(
        (valid_lane, 2),
        iroha_data_model::nexus::PublicLaneRewardRecord {
            lane_id: valid_lane,
            epoch: 2,
            asset: old_reward_asset.clone(),
            total_reward: iroha_primitives::numeric::Quantity::from(5_u32),
            shares: vec![iroha_data_model::nexus::PublicLaneRewardShare {
                account: old_account.clone(),
                role: iroha_data_model::nexus::PublicLaneRewardRole::Validator,
                amount: iroha_primitives::numeric::Quantity::from(5_u32),
            }],
            metadata: Metadata::default(),
        },
    );
    state_transaction.world.public_lane_rewards.insert(
        (malformed_lane, 3),
        iroha_data_model::nexus::PublicLaneRewardRecord {
            lane_id: malformed_lane,
            epoch: 4,
            asset: old_reward_asset.clone(),
            total_reward: iroha_primitives::numeric::Quantity::from(6_u32),
            shares: vec![iroha_data_model::nexus::PublicLaneRewardShare {
                account: old_account.clone(),
                role: iroha_data_model::nexus::PublicLaneRewardRole::Validator,
                amount: iroha_primitives::numeric::Quantity::from(6_u32),
            }],
            metadata: Metadata::default(),
        },
    );

    replace_account_id_in_public_lane(&mut state_transaction, &old_account, &new_account);

    assert!(
        state_transaction
            .world
            .public_lane_validators
            .get(&(valid_lane, old_account.clone()))
            .is_none(),
        "matching validator row should move away from the old key"
    );
    let moved = state_transaction
        .world
        .public_lane_validators
        .get(&(valid_lane, new_account.clone()))
        .expect("matching validator row should move to the new key");
    assert_eq!(moved.validator, new_account);
    assert_eq!(moved.stake_account, new_account);

    let malformed = state_transaction
        .world
        .public_lane_validators
        .get(&(malformed_lane, moved.validator.clone()))
        .expect("malformed row keyed by the new account should remain present");
    assert_eq!(
        malformed.validator, old_account,
        "mismatched row must not be repaired into a live matching validator"
    );
    assert_eq!(malformed.stake_account, old_account);

    assert!(
        state_transaction
            .world
            .public_lane_stake_shares
            .get(&(valid_lane, old_account.clone(), old_account.clone()))
            .is_none(),
        "matching stake-share row should move away from the old key"
    );
    let moved_share = state_transaction
        .world
        .public_lane_stake_shares
        .get(&(valid_lane, new_account.clone(), new_account.clone()))
        .expect("matching stake-share row should move to the new key");
    assert_eq!(moved_share.validator, new_account);
    assert_eq!(moved_share.staker, new_account);
    let malformed_share = state_transaction
        .world
        .public_lane_stake_shares
        .get(&(malformed_lane, old_account.clone(), old_account.clone()))
        .expect("malformed stake-share row should remain on its old key");
    assert_eq!(
        malformed_share.validator, new_account,
        "mismatched stake-share validator must not be rewritten through key repair"
    );
    assert_eq!(malformed_share.staker, old_account);
    assert!(
        state_transaction
            .world
            .public_lane_stake_shares
            .get(&(malformed_lane, new_account.clone(), new_account.clone()))
            .is_none(),
        "malformed stake-share row must not be moved into a live matching key"
    );

    let moved_reward = state_transaction
        .world
        .public_lane_rewards
        .get(&(valid_lane, 2))
        .expect("matching reward row should remain present");
    assert_eq!(moved_reward.asset, new_reward_asset);
    assert_eq!(moved_reward.shares[0].account, new_account);
    let malformed_reward = state_transaction
        .world
        .public_lane_rewards
        .get(&(malformed_lane, 3))
        .expect("malformed reward row should remain present");
    assert_eq!(
        malformed_reward.asset, old_reward_asset,
        "mismatched reward row asset must not be rewritten"
    );
    assert_eq!(malformed_reward.shares[0].account, old_account);
}

#[test]
fn rekey_account_id_moves_asset_holder_index_to_new_account() {
    let state = blank_multisig_state("multisig-rekey-asset-holder-index");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("default", "universal").unwrap();

    let old_key = checked_keypair();
    let old_account = new_account_id(&old_key);
    Register::domain(Domain::new(domain_id.clone()))
        .execute(&old_account, &mut state_transaction)
        .expect("domain registration");
    register_account_in_domain(
        &mut state_transaction,
        &old_account,
        &domain_id,
        &old_account,
        "register old account",
    );

    let asset_def_id: iroha_data_model::asset::AssetDefinitionId =
        iroha_data_model::asset::AssetDefinitionId::new(domain_id.clone(), "rose".parse().unwrap());
    Register::asset_definition({
        let __asset_definition_id = asset_def_id.clone();
        iroha_data_model::asset::AssetDefinition::numeric(__asset_definition_id.clone())
            .with_name(__asset_definition_id.name().to_string())
    })
    .execute(&old_account, &mut state_transaction)
    .expect("register asset definition");

    let old_asset_id =
        iroha_data_model::asset::AssetId::new(asset_def_id.clone(), old_account.clone());
    let (_, old_asset_value) =
        iroha_data_model::asset::Asset::new(old_asset_id.clone(), Quantity::from(5_u32))
            .into_key_value();
    state_transaction
        .world
        .assets
        .insert(old_asset_id.clone(), old_asset_value);
    state_transaction.world.track_asset_holder(&old_asset_id);

    let new_key = checked_keypair();
    let new_account = new_account_id(&new_key);

    rekey_account_id(
        &mut state_transaction,
        &old_account,
        &new_account,
        Some(&domain_id),
    )
    .expect("rekey should succeed");

    let new_asset_id = iroha_data_model::asset::AssetId::with_scope(
        asset_def_id.clone(),
        new_account.clone(),
        *old_asset_id.scope(),
    );
    assert!(
        state_transaction.world.assets.get(&old_asset_id).is_none(),
        "old account asset row should be removed"
    );
    assert!(
        state_transaction.world.assets.get(&new_asset_id).is_some(),
        "new account asset row should exist"
    );

    let holders = state_transaction
        .world
        .asset_definition_holders
        .get(&asset_def_id)
        .expect("holder index should exist after rekey");
    assert!(
        holders.contains(&new_account),
        "new account should be present in holder index"
    );
    assert!(
        !holders.contains(&old_account),
        "old account should be removed from holder index"
    );
}

#[test]
fn multisig_register_preserves_explicit_home_domain() {
    let source_domain: iroha_data_model::domain::DomainId =
        DomainId::try_new("default", "universal").unwrap();
    let signer = random_account_id();
    let spec = test_multisig_spec(BTreeMap::from([(signer.clone(), 1)]), 1);
    let register = MultisigRegister::with_account(random_account_id(), source_domain.clone(), spec);

    let signer_in_spec = register
        .spec
        .signatories
        .keys()
        .next()
        .expect("signatory exists");
    assert_eq!(register.home_domain.as_ref(), Some(&source_domain));
    assert_eq!(signer_in_spec.controller(), signer.controller());
}

#[test]
fn multisig_metadata_cannot_reconstruct_missing_native_account_state() {
    let state = blank_multisig_state("multisig-native-state-required");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();

    let domain_id = DomainId::try_new("bsp", "cbsi").expect("parse FI domain");
    let SingleSignerMultisigFixture {
        signer_id,
        multisig_id: registered_multisig_id,
        ..
    } = register_single_signer_multisig(&mut state_transaction, &domain_id, "register multisig");
    state_transaction
        .world
        .smart_contract_state
        .remove(multisig_account_state_key(&registered_multisig_id));
    let error = execute_propose(
        &mut state_transaction,
        &signer_id,
        &MultisigPropose::new(registered_multisig_id.clone(), Vec::new(), None),
    )
    .expect_err("metadata alone must not materialize native multisig state");
    assert!(matches!(
        error,
        ValidationFail::QueryFailed(QueryExecutionFail::NotFound)
    ));
    assert!(
        state_transaction
            .world
            .smart_contract_state
            .get(&multisig_account_state_key(&registered_multisig_id))
            .is_none(),
        "rejected proposal must not recreate native account state",
    );
}

#[test]
fn multisig_metadata_must_match_native_account_state() {
    let state = blank_multisig_state("multisig-metadata-native-state-consistency");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();

    let domain_id = DomainId::try_new("bsp", "cbsi").expect("parse FI domain");
    let SingleSignerMultisigFixture {
        signer_id,
        spec,
        multisig_id: registered_multisig_id,
        ..
    } = register_single_signer_multisig(&mut state_transaction, &domain_id, "register multisig");
    let mut divergent_spec = spec.clone();
    divergent_spec.transaction_ttl_ms = NonZeroU64::new(DEFAULT_MULTISIG_TTL_MS + 1).unwrap();
    state_transaction
        .world
        .accounts
        .get_mut(&registered_multisig_id)
        .expect("multisig account")
        .metadata
        .insert(spec_key(), Json::new(divergent_spec));

    let error = execute_propose(
        &mut state_transaction,
        &signer_id,
        &MultisigPropose::new(registered_multisig_id.clone(), Vec::new(), None),
    )
    .expect_err("spec metadata disagreement must fail closed");
    assert!(matches!(
        error,
        ValidationFail::QueryFailed(QueryExecutionFail::Conversion(message))
            if message.contains("multisig/spec metadata disagrees")
    ));

    let account = state_transaction
        .world
        .accounts
        .get_mut(&registered_multisig_id)
        .expect("multisig account");
    account.metadata.insert(spec_key(), Json::new(spec));
    account
        .metadata
        .insert(home_domain_key(), Json::new(None::<DomainId>));

    let error = execute_propose(
        &mut state_transaction,
        &signer_id,
        &MultisigPropose::new(registered_multisig_id, Vec::new(), None),
    )
    .expect_err("home-domain metadata disagreement must fail closed");
    assert!(matches!(
        error,
        ValidationFail::QueryFailed(QueryExecutionFail::Conversion(message))
            if message.contains("home-domain metadata disagrees")
    ));
}

#[test]
fn multisig_register_supports_domainless_home_domain() {
    let state = blank_multisig_state("multisig-domainless-register");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();

    let owner_id = random_account_id();
    Register::account(iroha_data_model::account::NewAccount::new(owner_id.clone()))
        .execute(&owner_id, &mut state_transaction)
        .expect("register domainless owner");

    let signer = random_account_id();
    let spec = test_multisig_spec(BTreeMap::from([(signer.clone(), 1)]), 1);
    let multisig_seed = random_account_id();

    execute_register(
        &mut state_transaction,
        &owner_id,
        MultisigRegister::with_account(
            multisig_seed,
            None::<iroha_data_model::domain::DomainId>,
            spec,
        ),
    )
    .expect("register domainless multisig");

    let registered_multisig_id = state_transaction
        .world
        .accounts_iter()
        .find(|account| account.id().multisig_policy().is_some())
        .map(|account| account.id().clone())
        .expect("registered multisig account");
    assert_eq!(
        multisig_home_domain(&state_transaction, &registered_multisig_id)
            .expect("multisig home domain"),
        None,
        "domainless multisig should persist an empty home domain",
    );
    assert!(
        state_transaction
            .world
            .account(&registered_multisig_id)
            .is_ok(),
        "registered multisig should remain present"
    );
    assert!(
        state_transaction.world.account(&signer).is_ok(),
        "materialized signatory should remain present"
    );
}

#[test]
fn multisig_spec_uses_domainless_subject_identity() {
    let shared_key = checked_keypair().public_key().clone();

    let first = AccountId::new(shared_key.clone());
    let second = AccountId::new(shared_key);
    let spec = test_multisig_spec(BTreeMap::from([(first, 1), (second, 1)]), 1);

    assert_eq!(
        spec.signatories.len(),
        1,
        "domainless account ids must collapse identical subjects"
    );
}

#[test]
fn set_account_quorum_rejects_unreachable_quorum() {
    let state = blank_multisig_state("multisig-set-quorum-invalid");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("wonderland", "universal").unwrap();

    let owner_key = checked_keypair();
    let owner_id = new_account_id(&owner_key);
    Register::domain(Domain::new(domain_id.clone()))
        .execute(&owner_id, &mut state_transaction)
        .expect("domain registration");
    register_account_in_domain(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        &owner_id,
        "register owner",
    );

    let (_, signer1_id) = register_random_signer(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        "register signer1",
    );
    let (_, signer2_id) = register_random_signer(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        "register signer2",
    );

    let (_, multisig_id) = register_two_signer_multisig(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        [&signer1_id, &signer2_id],
        1,
    );

    let unreachable_quorum = NonZeroU16::new(3).unwrap();
    let err = SetAccountQuorum::new(multisig_id, unreachable_quorum)
        .execute(&owner_id, &mut state_transaction)
        .expect_err("quorum above total weight should fail");
    assert!(
        matches!(
            err,
            InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(_))
        ),
        "unexpected error for unreachable quorum: {err:?}"
    );
}

#[test]
fn multisig_propose_rejects_ttl_above_default() {
    let state = blank_multisig_state("multisig-ttl-chain");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("ttl", "universal").unwrap();

    let (signer1_id, signer2_id) = register_two_signer_domain(&mut state_transaction, &domain_id);

    let spec = test_multisig_spec(
        BTreeMap::from([(signer1_id.clone(), 1), (signer2_id.clone(), 1)]),
        2,
    );
    let multisig_account_key = checked_keypair();
    let multisig_id = new_account_id(&multisig_account_key);
    let register =
        MultisigRegister::with_account(multisig_id.clone(), domain_id.clone(), spec.clone());
    Executor::Initial
        .execute_instruction(
            &mut state_transaction,
            &signer1_id,
            InstructionBox::from(register),
        )
        .expect("multisig register");

    let policy = multisig_policy_from_spec(&spec).expect("policy");
    let expected_id = AccountId::new_multisig(policy);
    let override_ttl = NonZeroU64::new(spec.transaction_ttl_ms.get().saturating_add(1)).unwrap();
    let propose = MultisigPropose::new(expected_id.clone(), Vec::new(), Some(override_ttl));

    let result = Executor::Initial.execute_instruction(
        &mut state_transaction,
        &signer1_id,
        InstructionBox::from(propose),
    );
    match result {
        Err(ValidationFail::NotPermitted(msg)) => {
            assert!(
                msg.contains("ttl violates the restriction"),
                "unexpected error: {msg}"
            );
        }
        other => panic!("expected TTL violation, got {other:?}"),
    }
}

#[test]
fn multisig_signatory_can_propose_without_roles() {
    let state = blank_multisig_state("multisig-signatory-propose");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("signatory", "universal").unwrap();

    let (signer1_id, signer2_id) = register_two_signer_domain(&mut state_transaction, &domain_id);

    let (_, multisig_id) = register_two_signer_multisig(
        &mut state_transaction,
        &signer1_id,
        &domain_id,
        [&signer1_id, &signer2_id],
        2,
    );

    let instructions: Vec<InstructionBox> = Vec::new();
    let propose = MultisigPropose::new(multisig_id.clone(), instructions, None);
    execute_propose(&mut state_transaction, &signer1_id, &propose)
        .expect("signatory propose without roles");
}

#[test]
fn multisig_propose_repairs_missing_state_from_controller() {
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("repairable", "universal").unwrap();

    let signer1 = checked_keypair();
    let signer2 = checked_keypair();
    let signer1_id = new_account_id(&signer1);
    let signer2_id = new_account_id(&signer2);
    let mut world = World::new();
    let selector = crate::sns::selector_for_domain(&domain_id).expect("selector");
    let address = iroha_data_model::account::AccountAddress::from_account_id(&signer1_id)
        .expect("signer address");
    let lease = iroha_data_model::sns::NameRecordV1::new(
        selector.clone(),
        signer1_id.clone(),
        vec![iroha_data_model::sns::NameControllerV1::account(&address)],
        0,
        0,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        Metadata::default(),
    );
    world.smart_contract_state_mut_for_testing().insert(
        crate::sns::record_storage_key(&selector),
        norito::codec::Encode::encode(&lease),
    );
    let state = multisig_state(world, "multisig-repair-from-controller");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();

    register_domain_accounts(
        &mut state_transaction,
        &signer1_id,
        &domain_id,
        TestDomainRegistration::WithNameLease,
        &[
            (&signer1_id, "register signer1"),
            (&signer2_id, "register signer2"),
        ],
    );

    let (_, multisig_id) = register_two_signer_multisig(
        &mut state_transaction,
        &signer1_id,
        &domain_id,
        [&signer1_id, &signer2_id],
        2,
    );

    state_transaction
        .world
        .smart_contract_state
        .remove(multisig_account_state_key(&multisig_id));
    state_transaction
        .world
        .smart_contract_state
        .remove(multisig_signatory_index_key(&signer1_id));
    state_transaction
        .world
        .smart_contract_state
        .remove(multisig_signatory_index_key(&signer2_id));
    let account = state_transaction
        .world
        .accounts
        .get_mut(&multisig_id)
        .expect("registered multisig");
    account.metadata = Metadata::default();
    account.insert((*MULTISIG_CREATED_VIA_KEY).clone(), Json::new("implicit"));

    let instructions: Vec<InstructionBox> = Vec::new();
    let propose = MultisigPropose::new(multisig_id.clone(), instructions, None);
    let error = execute_propose(&mut state_transaction, &signer1_id, &propose)
        .expect_err("controller data must not reconstruct missing authenticated state");
    assert!(matches!(
        error,
        ValidationFail::QueryFailed(QueryExecutionFail::NotFound)
    ));
    assert!(
        state_transaction
            .world
            .smart_contract_state
            .get(&multisig_account_state_key(&multisig_id))
            .is_none(),
        "failed reconstruction must leave native multisig state absent"
    );
    assert!(load_signatory_memberships(&state_transaction, &signer1_id).is_empty());
    assert!(load_signatory_memberships(&state_transaction, &signer2_id).is_empty());
}

#[test]
fn multisig_register_indexes_signatory_memberships() {
    let state = blank_multisig_state("multisig-signatory-index-register");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("signatory-index", "universal").unwrap();

    let (signer1_id, signer2_id) = register_two_signer_domain(&mut state_transaction, &domain_id);

    let (_, multisig_account_id) = register_two_signer_multisig(
        &mut state_transaction,
        &signer1_id,
        &domain_id,
        [&signer1_id, &signer2_id],
        2,
    );

    assert_eq!(
        load_signatory_memberships(&state_transaction, &signer1_id),
        BTreeSet::from([multisig_account_id.clone()])
    );
    assert_eq!(
        load_signatory_memberships(&state_transaction, &signer2_id),
        BTreeSet::from([multisig_account_id])
    );
}

#[test]
fn multisig_rekey_repoints_signatory_memberships() {
    let state = blank_multisig_state("multisig-signatory-index-rekey");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("signatory-rekey", "universal").unwrap();

    let signer1 = checked_keypair();
    let signer2 = checked_keypair();
    let signer3 = checked_keypair();
    let signer1_id = new_account_id(&signer1);
    let signer2_id = new_account_id(&signer2);
    let signer3_id = new_account_id(&signer3);

    register_domain_accounts(
        &mut state_transaction,
        &signer1_id,
        &domain_id,
        TestDomainRegistration::WithNameLease,
        &[
            (&signer1_id, "register signer1"),
            (&signer2_id, "register signer2"),
            (&signer3_id, "register signer3"),
        ],
    );

    let (_, initial_multisig_account_id) = register_two_signer_multisig(
        &mut state_transaction,
        &signer1_id,
        &domain_id,
        [&signer1_id, &signer2_id],
        2,
    );

    AddSignatory {
        account: initial_multisig_account_id.clone(),
        signatory: signer3.public_key().clone(),
    }
    .execute(&signer1_id, &mut state_transaction)
    .expect("add signatory");

    let updated_spec = test_multisig_spec(
        BTreeMap::from([
            (signer1_id.clone(), 1),
            (signer2_id.clone(), 1),
            (signer3_id.clone(), 1),
        ]),
        2,
    );
    let updated_multisig_account_id =
        AccountId::new_multisig(multisig_policy_from_spec(&updated_spec).expect("policy"));

    assert_ne!(initial_multisig_account_id, updated_multisig_account_id);
    assert_eq!(
        load_signatory_memberships(&state_transaction, &signer1_id),
        BTreeSet::from([updated_multisig_account_id.clone()])
    );
    assert_eq!(
        load_signatory_memberships(&state_transaction, &signer2_id),
        BTreeSet::from([updated_multisig_account_id.clone()])
    );
    assert_eq!(
        load_signatory_memberships(&state_transaction, &signer3_id),
        BTreeSet::from([updated_multisig_account_id])
    );
}

#[test]
fn multisig_approval_preserves_contract_call_trigger_metadata_for_non_default_entrypoints() {
    use iroha_data_model::{
        HasMetadata,
        events::execute_trigger::ExecuteTriggerEventFilter,
        isi::ExecuteTrigger,
        metadata::Metadata,
        name::Name,
        prelude::Json,
        transaction::Executable,
        trigger::{
            Trigger,
            action::{Action, Repeats},
        },
    };
    use ivm::{
        KotodamaCompiler,
        kotodama::compiler::{CompilerMode, CompilerOptions},
    };

    let state = blank_multisig_state("multisig-trigger-contract-entrypoint");

    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();

    let signer1 = checked_keypair();
    let signer2 = checked_keypair();
    let signer1_id = new_account_id(&signer1);
    let signer2_id = new_account_id(&signer2);
    let owner_keypair = checked_keypair();
    let owner_id = new_account_id(&owner_keypair);

    Register::account(iroha_data_model::account::NewAccount::new(owner_id.clone()))
        .execute(&owner_id, &mut state_transaction)
        .expect("register owner");
    Register::account(iroha_data_model::account::NewAccount::new(
        signer1_id.clone(),
    ))
    .execute(&owner_id, &mut state_transaction)
    .expect("register signer1");
    Register::account(iroha_data_model::account::NewAccount::new(
        signer2_id.clone(),
    ))
    .execute(&owner_id, &mut state_transaction)
    .expect("register signer2");

    let spec = test_multisig_spec(
        BTreeMap::from([(signer1_id.clone(), 1), (signer2_id.clone(), 1)]),
        2,
    );
    let multisig_id = random_account_id();
    execute_register(
        &mut state_transaction,
        &owner_id,
        MultisigRegister::with_account(
            multisig_id.clone(),
            None::<iroha_data_model::domain::DomainId>,
            spec.clone(),
        ),
    )
    .expect("register multisig account");
    let multisig_id = state_transaction
        .world
        .accounts_iter()
        .find(|account| account.id().multisig_policy().is_some())
        .map(|account| account.id().clone())
        .expect("registered multisig account");
    Grant::account_permission(
        Permission::new("Admin".to_owned(), Json::new(())),
        multisig_id.clone(),
    )
    .execute(&owner_id, &mut state_transaction)
    .expect("grant trigger entrypoint permission to the multisig authority");

    let (program, manifest) =
            KotodamaCompiler::new_with_options(CompilerOptions {
                mode: CompilerMode::Production,
                ..CompilerOptions::default()
            })
            .compile_source_with_manifest(
                r#"
seiyaku TriggerDispatch {
  kotoage fn main() authorize("Admin") {
    ledger::account::set_detail(account: context::authority(), key: Name::parse("entrypoint"), value: Json::parse("1"));
  }

  kotoage fn alternate() authorize("Admin") {
    ledger::account::set_detail(account: context::authority(), key: Name::parse("entrypoint"), value: Json::parse("2"));
  }
}
"#,
            )
            .expect("compile trigger dispatch contract");
    let (bytecode, contract_address) = install_trigger_contract(
        &mut state_transaction,
        &owner_id,
        &owner_keypair,
        program,
        manifest,
        6_061,
    );

    let trigger_id: iroha_data_model::trigger::TriggerId = "contract_dispatch".parse().unwrap();
    let mut trigger_metadata = Metadata::default();
    trigger_metadata.insert(
        Name::from_str("contract_entrypoint").expect("static metadata key"),
        Json::new("alternate"),
    );
    trigger_metadata.insert(
        Name::from_str("contract_address").expect("static metadata key"),
        Json::new(contract_address.to_string()),
    );
    let trigger = Trigger::new(
        trigger_id.clone(),
        Action::new(
            Executable::Ivm(bytecode),
            Repeats::Exactly(1),
            multisig_id.clone(),
            ExecuteTriggerEventFilter::new().for_trigger(trigger_id.clone()),
        )
        .with_metadata(trigger_metadata),
    );

    let instructions = vec![
        InstructionBox::from(Register::trigger(trigger)),
        InstructionBox::from(ExecuteTrigger::new(trigger_id.clone())),
    ];
    let instructions_hash = HashOf::new(&instructions);
    execute_propose(
        &mut state_transaction,
        &signer1_id,
        &MultisigPropose::new(multisig_id.clone(), instructions, None),
    )
    .expect("signatory propose");

    let proposal = proposal_value(&state_transaction, &multisig_id, &instructions_hash)
        .expect("proposal exists after propose");
    let register = proposal
        .instructions
        .first()
        .expect("proposal should register trigger")
        .as_any()
        .downcast_ref::<iroha_data_model::isi::RegisterBox>()
        .expect("first instruction must be register");
    let iroha_data_model::isi::RegisterBox::Trigger(register_trigger) = register else {
        panic!("first instruction must be register trigger");
    };
    let stored_entrypoint = register_trigger
        .object()
        .action()
        .metadata()
        .get("contract_entrypoint")
        .expect("stored trigger metadata should keep contract_entrypoint")
        .clone()
        .try_into_any_norito::<String>()
        .expect("entrypoint metadata should decode as string");
    assert_eq!(stored_entrypoint, "alternate");

    execute_approve(
        &mut state_transaction,
        &signer2_id,
        &MultisigApprove::new(multisig_id.clone(), instructions_hash),
    )
    .expect("signatory approve should execute alternate entrypoint");

    let entrypoint_key: Name = "entrypoint".parse().expect("entrypoint metadata key");
    let executed_value = state_transaction
        .world
        .account(&multisig_id)
        .expect("multisig account should exist")
        .metadata()
        .get(&entrypoint_key)
        .expect("alternate entrypoint should write account metadata")
        .clone()
        .try_into_any_norito::<norito::json::Value>()
        .expect("entrypoint account metadata should decode");
    assert_eq!(executed_value, norito::json!(2));
}

#[test]
fn multisig_signatory_can_approve_without_roles() {
    let state = blank_multisig_state("multisig-signatory-approve");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("signatory-approve", "universal").unwrap();

    let (signer1_id, signer2_id) = register_two_signer_domain(&mut state_transaction, &domain_id);

    let (_, multisig_id) = register_two_signer_multisig(
        &mut state_transaction,
        &signer1_id,
        &domain_id,
        [&signer1_id, &signer2_id],
        2,
    );

    let instructions: Vec<InstructionBox> = Vec::new();
    let instructions_hash = HashOf::new(&instructions);
    let propose = MultisigPropose::new(multisig_id.clone(), instructions, None);
    execute_propose(&mut state_transaction, &signer1_id, &propose).expect("signatory propose");

    let pending_entrypoint_hash = Hash::prehashed([0xa4; Hash::LENGTH]);
    state_transaction.tx_call_hash = Some(pending_entrypoint_hash);
    let pending_approve = MultisigApprove::new(multisig_id.clone(), instructions_hash);
    execute_approve(&mut state_transaction, &signer1_id, &pending_approve)
        .expect("duplicate subject approval should remain below quorum");
    let pending_outcome_key = multisig_approval_outcome_state_key(
        *pending_entrypoint_hash.as_ref(),
        &multisig_id,
        &instructions_hash,
    );
    let pending_outcome_bytes = state_transaction
        .world
        .smart_contract_state
        .get(&pending_outcome_key)
        .expect("successful pre-quorum approval should leave an exact outcome");
    let pending_outcome =
        norito::decode_from_bytes::<MultisigApprovalOutcomeV1>(pending_outcome_bytes)
            .expect("pre-quorum approval outcome should decode");
    assert_eq!(
        pending_outcome.status,
        MultisigApprovalOutcomeStatusV1::NotExecuted
    );
    assert_eq!(pending_outcome.entrypoint_account_id, multisig_id);
    assert_eq!(pending_outcome.resolved_multisig_account_id, multisig_id);

    let terminal_entrypoint_hash = Hash::prehashed([0xa5; Hash::LENGTH]);
    state_transaction.tx_call_hash = Some(terminal_entrypoint_hash);
    let approve = MultisigApprove::new(multisig_id.clone(), instructions_hash);
    execute_approve(&mut state_transaction, &signer2_id, &approve)
        .expect("signatory approve without roles");

    let execution_key = multisig_proposal_terminal_execution_state_key(
        *terminal_entrypoint_hash.as_ref(),
        &multisig_id,
        &instructions_hash,
    );
    let execution_bytes = state_transaction
        .world
        .smart_contract_state
        .get(&execution_key)
        .expect("finalized proposal should leave transaction-bound terminal state")
        .clone();
    let execution_state =
        norito::decode_from_bytes::<MultisigProposalTerminalExecutionStateV1>(&execution_bytes)
            .expect("transaction-bound terminal state should decode");
    assert_eq!(execution_state.terminal_block_height, 1);
    assert_eq!(execution_state.entrypoint_account_id, multisig_id);
    assert_eq!(
        execution_state.terminal_entrypoint_hash,
        *terminal_entrypoint_hash.as_ref()
    );
    let executed_outcome_key = multisig_approval_outcome_state_key(
        *terminal_entrypoint_hash.as_ref(),
        &multisig_id,
        &instructions_hash,
    );
    let executed_outcome_bytes = state_transaction
        .world
        .smart_contract_state
        .get(&executed_outcome_key)
        .expect("quorum approval should leave an exact executed outcome");
    let executed_outcome =
        norito::decode_from_bytes::<MultisigApprovalOutcomeV1>(executed_outcome_bytes)
            .expect("executed approval outcome should decode");
    assert_eq!(
        executed_outcome.status,
        MultisigApprovalOutcomeStatusV1::Executed
    );
    assert_eq!(executed_outcome.entrypoint_account_id, multisig_id);
    assert_eq!(executed_outcome.resolved_multisig_account_id, multisig_id);

    let mut conflicting_state = execution_state.terminal;
    conflicting_state.terminal_at_ms = conflicting_state.terminal_at_ms.saturating_add(1);
    let err = store_multisig_proposal_terminal_execution_state(
        &mut state_transaction,
        &conflicting_state,
        &multisig_id,
    )
    .expect_err("transaction-bound terminal state must be append-only");
    assert!(
        matches!(err, ValidationFail::InternalError(message) if message.contains("conflicting immutable multisig terminal execution state"))
    );
    assert_eq!(
        state_transaction
            .world
            .smart_contract_state
            .get(&execution_key),
        Some(&execution_bytes),
        "conflicting write must not alter transaction-bound terminal state"
    );
}

#[test]
fn relayed_multisig_execution_leaves_only_transaction_bound_terminal_state() {
    let state = blank_multisig_state("multisig-relayed-terminal-state");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();

    let relay_account = random_account_id();
    let relay_instructions = vec![InstructionBox::from(Log::new(
        Level::INFO,
        "relay execution".to_owned(),
    ))];
    let relay_instructions_hash = HashOf::new(&relay_instructions);
    let relay_state = MultisigProposalState::new(
        relay_account.clone(),
        relay_instructions_hash,
        relay_instructions,
        1,
        u64::MAX,
        BTreeSet::from([relay_account.clone()]),
        Some(true),
    );
    let terminal_entrypoint_hash = Hash::prehashed([0xb7; Hash::LENGTH]);
    state_transaction.tx_call_hash = Some(terminal_entrypoint_hash);

    maybe_store_relayed_proposal_execution_state(
        &mut state_transaction,
        &relay_state,
        &relay_account,
    )
    .expect("relayed execution should persist immutable evidence");

    let execution_key = multisig_proposal_terminal_execution_state_key(
        *terminal_entrypoint_hash.as_ref(),
        &relay_account,
        &relay_instructions_hash,
    );
    let execution_bytes = state_transaction
        .world
        .smart_contract_state
        .get(&execution_key)
        .expect("relayed execution should leave transaction-bound terminal state");
    let execution_state =
        norito::decode_from_bytes::<MultisigProposalTerminalExecutionStateV1>(execution_bytes)
            .expect("relayed terminal execution state should decode");
    assert_eq!(
        execution_state.terminal.status,
        MultisigProposalTerminalStatus::Finalized
    );
    assert_eq!(execution_state.terminal.proposal.is_relayed, Some(true));
    assert_eq!(execution_state.entrypoint_account_id, relay_account);
    assert_eq!(execution_state.terminal_block_height, 1);
    assert_eq!(
        execution_state.terminal_entrypoint_hash,
        *terminal_entrypoint_hash.as_ref()
    );
    assert!(
        state_transaction
            .world
            .smart_contract_state
            .get(&multisig_proposal_terminal_state_key(
                &relay_account,
                &relay_instructions_hash,
            ))
            .is_none(),
        "relayed lifecycle state remains active and must not create the mutable terminal key"
    );
}

#[test]
fn terminal_state_rekey_does_not_fabricate_transaction_bound_execution_evidence() {
    let state = blank_multisig_state("multisig-terminal-rekey-evidence");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();

    let old_account = random_account_id();
    let new_account = random_account_id();
    let instructions = vec![InstructionBox::from(Log::new(
        Level::INFO,
        "historical execution".to_owned(),
    ))];
    let instructions_hash = HashOf::new(&instructions);
    let terminal_state = MultisigProposalTerminalState::new(
        old_account.clone(),
        instructions_hash,
        MultisigProposalValue::new(
            instructions,
            1,
            u64::MAX,
            BTreeSet::from([old_account.clone()]),
            None,
        ),
        MultisigProposalTerminalStatus::Finalized,
        2,
    );
    store_multisig_proposal_terminal_state(&mut state_transaction, &terminal_state)
        .expect("historical terminal state should store");

    let rekey_entrypoint_hash = Hash::prehashed([0xc9; Hash::LENGTH]);
    state_transaction.tx_call_hash = Some(rekey_entrypoint_hash);
    move_multisig_proposals(&mut state_transaction, &old_account, &new_account)
        .expect("terminal state should move during rekey");

    let moved_bytes = state_transaction
        .world
        .smart_contract_state
        .get(&multisig_proposal_terminal_state_key(
            &new_account,
            &instructions_hash,
        ))
        .expect("rekeyed terminal state should exist");
    let moved_state = norito::decode_from_bytes::<MultisigProposalTerminalState>(moved_bytes)
        .expect("rekeyed terminal state should decode");
    assert_eq!(moved_state.multisig_account_id, new_account);
    assert!(
        state_transaction
            .world
            .smart_contract_state
            .get(&multisig_proposal_terminal_execution_state_key(
                *rekey_entrypoint_hash.as_ref(),
                &new_account,
                &instructions_hash,
            ))
            .is_none(),
        "rekeying historical lifecycle state must not create execution evidence"
    );
}

#[test]
fn multisig_approve_executes_staged_mint_like_trigger_with_json_args() {
    use iroha_data_model::{
        events::execute_trigger::ExecuteTriggerEventFilter,
        transaction::Executable,
        trigger::{
            Trigger,
            action::{Action, Repeats},
        },
    };

    let state = blank_multisig_state("multisig-staged-mint-json-args");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id: DomainId = DomainId::try_new("staged", "universal").unwrap();

    let signer1 = checked_keypair();
    let signer2 = checked_keypair();
    let signer1_id = new_account_id(&signer1);
    let signer2_id = new_account_id(&signer2);
    register_domain_accounts(
        &mut state_transaction,
        &signer1_id,
        &domain_id,
        TestDomainRegistration::Plain,
        &[
            (&signer1_id, "register signer1"),
            (&signer2_id, "register signer2"),
        ],
    );

    let (_, multisig_id) = register_two_signer_multisig(
        &mut state_transaction,
        &signer1_id,
        &domain_id,
        [&signer1_id, &signer2_id],
        2,
    );
    Grant::account_permission(
        Permission::new("staged_mint_request_run".into(), Json::new(())),
        multisig_id.clone(),
    )
    .execute(&signer1_id, &mut state_transaction)
    .expect("grant staged mint permission");

    let src = format!(
        r#"
            seiyaku StagedMintRequest {{
              // Runtime trigger authority: {multisig_id}
              error enum StagedMintError {{
                DuplicateRequest = 1,
                UnsupportedAction = 2,
                UnsupportedAssetDefinition = 3,
                DestinationAccountMismatch = 4,
                InvalidAmount = 5,
                MissingOrInvalidField = 6,
              }}

              state StateMap<Name, bytes> Requests_requested_by_actor;
              state StateMap<Name, AccountId> ToAccount;
              state StateMap<Name, quantity> amount_by_request;
              state StateMap<Name, int> ProposalStatus;
              state StateMap<Name, int> CreatedAtMs;
              state StateMap<Name, int> ExpiresAtMs;

              fn run_impl(Json ev) -> Option<bool> {{
                let request_id = ev.get_name(Name::parse("request_id"))?;
                require(!ProposalStatus.contains(request_id), StagedMintError::DuplicateRequest);
                let action = ev.get_name(Name::parse("action"))?;
                require(action == Name::parse("create"), StagedMintError::UnsupportedAction);
                let asset_id = ev.get_asset_definition_id(Name::parse("asset_id"))?;
                let expected_asset = AssetDefinitionId::parse("66owaQmAQMuHxPzxUN3bqZ6FJfDa");
                require(asset_id == expected_asset, StagedMintError::UnsupportedAssetDefinition);
                let to_account_id = ev.get_account_id(Name::parse("to_account_id"))?;
                require(
                  to_account_id == context::authority(),
                  StagedMintError::DestinationAccountMismatch,
                );
                let amount = ev.get_quantity(Name::parse("amount"))?;
                let requested_by_actor = ev.get_blob_hex(Name::parse("requested_by_actor_hex"))?;
                let created_at_ms = ev.get_int(Name::parse("created_at_ms"))?;
                let expires_at_ms = ev.get_int(Name::parse("expires_at_ms"))?;
                require(amount > 0, StagedMintError::InvalidAmount);

                Requests_requested_by_actor[request_id] = requested_by_actor;
                ToAccount[request_id] = to_account_id;
                amount_by_request[request_id] = amount;
                ProposalStatus[request_id] = 1;
                CreatedAtMs[request_id] = created_at_ms;
                ExpiresAtMs[request_id] = expires_at_ms;
                Option::some(true)
              }}

              kotoage fn run(Json ev) authorize("staged_mint_request_run") {{
                require(run_impl(ev).is_some(), StagedMintError::MissingOrInvalidField);
              }}
            }}
            "#,
        multisig_id = multisig_id,
    );
    let (program, manifest) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(&src)
        .expect("compile staged mint-like contract");
    let (bytecode, contract_address) = install_trigger_contract(
        &mut state_transaction,
        &signer1_id,
        &signer1,
        program,
        manifest,
        6_455,
    );
    let trigger_id: iroha_data_model::trigger::TriggerId = "staged_mint_like".parse().unwrap();
    let mut trigger_metadata = Metadata::default();
    trigger_metadata.insert(
        Name::from_str("contract_entrypoint").expect("static metadata key"),
        Json::new("run"),
    );
    trigger_metadata.insert(
        Name::from_str("contract_address").expect("static metadata key"),
        Json::new(contract_address.to_string()),
    );
    let trigger = Trigger::new(
        trigger_id.clone(),
        Action::new(
            Executable::Ivm(bytecode),
            Repeats::Indefinitely,
            multisig_id.clone(),
            ExecuteTriggerEventFilter::new()
                .for_trigger(trigger_id.clone())
                .under_authority(multisig_id.clone()),
        )
        .with_metadata(trigger_metadata),
    );
    Register::trigger(trigger)
        .execute(&multisig_id, &mut state_transaction)
        .expect("register event-argument-aware staged mint trigger");

    let args_json = format!(
        r#"{{
                "ev": {{
                    "action":"create",
                    "request_id":"mrtest",
                    "asset_id":"66owaQmAQMuHxPzxUN3bqZ6FJfDa",
                    "to_account_id":"{multisig_id}",
                    "amount":"111",
                    "requested_by_actor_hex":"0x7b226163746f72223a226f70657261746f7231227d",
                    "created_at_ms":1779225455574,
                    "expires_at_ms":1779311855574
                }}
            }}"#,
        multisig_id = multisig_id,
    );
    let instructions = vec![InstructionBox::from(
        ExecuteTrigger::new(trigger_id)
            .with_args(Json::from_raw_json(args_json).expect("valid event arguments JSON")),
    )];
    let instructions_hash = HashOf::new(&instructions);
    execute_propose(
        &mut state_transaction,
        &signer1_id,
        &MultisigPropose::new(multisig_id.clone(), instructions, None),
    )
    .expect("signatory propose staged mint");

    execute_approve(
        &mut state_transaction,
        &signer2_id,
        &MultisigApprove::new(multisig_id.clone(), instructions_hash),
    )
    .expect("signatory approve should execute staged mint trigger");

    assert!(
        proposal_state(&state_transaction, &multisig_id, &instructions_hash).is_err(),
        "finalized proposal should be pruned from active proposal state"
    );
    assert!(
        state_transaction
            .world
            .smart_contract_state
            .get(&multisig_proposal_terminal_state_key(
                &multisig_id,
                &instructions_hash,
            ))
            .is_some(),
        "finalized proposal should leave terminal proposal state"
    );

    let statuses = durable_state_values_under_contract_prefix(
        &state_transaction,
        &contract_address,
        "ProposalStatus",
    );
    assert_eq!(
        statuses.len(),
        1,
        "staged mint trigger should write one visible ProposalStatus entry"
    );
    assert_eq!(
        durable_int_value(&statuses[0]),
        1,
        "staged mint trigger should persist pending status"
    );
}

#[test]
fn multisig_propose_replaces_expired_duplicate() {
    let state = blank_multisig_state("multisig-expired-duplicate-replace");

    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("retryable", "universal").unwrap();
    let signer1 = checked_keypair();
    let signer2 = checked_keypair();
    let signer1_id = new_account_id(&signer1);
    let signer2_id = new_account_id(&signer2);
    let spec = MultisigSpec {
        signatories: BTreeMap::from([(signer1_id.clone(), 1), (signer2_id.clone(), 1)]),
        quorum: NonZeroU16::new(2).unwrap(),
        transaction_ttl_ms: NonZeroU64::new(1).unwrap(),
    };

    let multisig_id = {
        let mut block = test_block(&state, 1, 1);
        let mut state_transaction = block.transaction();

        register_domain_accounts(
            &mut state_transaction,
            &signer1_id,
            &domain_id,
            TestDomainRegistration::WithNameLease,
            &[
                (&signer1_id, "register signer1"),
                (&signer2_id, "register signer2"),
            ],
        );

        let multisig_id = register_multisig_account(
            &mut state_transaction,
            &signer1_id,
            &domain_id,
            &spec,
            "register multisig account",
        );
        let instructions = Vec::<InstructionBox>::new();
        execute_propose(
            &mut state_transaction,
            &signer1_id,
            &MultisigPropose::new(multisig_id.clone(), instructions, None),
        )
        .expect("initial propose");

        state_transaction.apply();
        block.commit().expect("commit first block");
        multisig_id
    };

    let mut block = test_block(&state, 2, 3);
    let mut state_transaction = block.transaction();

    let instructions_hash = propose_empty(
        &mut state_transaction,
        &signer2_id,
        &multisig_id,
        "expired duplicate should be replaced",
    );

    let proposal = proposal_value(&state_transaction, &multisig_id, &instructions_hash)
        .expect("replacement proposal");
    assert_eq!(proposal.proposed_at_ms, 3);
    assert_eq!(proposal.expires_at_ms, 4);
    assert_eq!(
        proposal.approvals,
        BTreeSet::from([signer2_id]),
        "replacement proposal should record only the new proposer approval"
    );
}

#[test]
fn multisig_register_accepts_cross_domain_signatory_subjects() {
    let state = blank_multisig_state("multisig-cross-domain-signatories");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();

    let multisig_domain: iroha_data_model::domain::DomainId =
        DomainId::try_new("multisig-home", "universal").unwrap();
    let signer_domain: iroha_data_model::domain::DomainId =
        DomainId::try_new("signatory-remote", "universal").unwrap();

    let owner = checked_keypair();
    let signer1 = checked_keypair();
    let signer2 = checked_keypair();

    let owner_id = new_account_id(&owner);
    let signer1_remote = new_account_id(&signer1);
    let signer2_remote = new_account_id(&signer2);

    register_domain_with_name_lease(
        &mut state_transaction,
        &owner_id,
        &multisig_domain,
        "register multisig domain",
    );
    register_domain_with_name_lease(
        &mut state_transaction,
        &owner_id,
        &signer_domain,
        "register signer domain",
    );

    register_account_in_domain(
        &mut state_transaction,
        &owner_id,
        &multisig_domain,
        &owner_id,
        "register owner",
    );
    register_account_in_domain(
        &mut state_transaction,
        &owner_id,
        &signer_domain,
        &signer1_remote,
        "register signer1 remote",
    );
    register_account_in_domain(
        &mut state_transaction,
        &owner_id,
        &signer_domain,
        &signer2_remote,
        "register signer2 remote",
    );
    assert_eq!(
        domain_owner(&state_transaction, &multisig_domain).expect("domain owner lookup"),
        owner_id,
        "multisig domain owner should follow registering authority",
    );

    let spec = test_multisig_spec(
        BTreeMap::from([(signer1_remote.clone(), 1), (signer2_remote.clone(), 1)]),
        2,
    );
    let multisig_seed = random_account_id();
    let register = MultisigRegister::with_account(
        multisig_seed.clone(),
        multisig_domain.clone(),
        spec.clone(),
    );

    execute_register(&mut state_transaction, &owner_id, register)
        .expect("register multisig from cross-domain signatories");

    let registered_multisig_id = state_transaction
        .world
        .accounts_iter()
        .find(|account| account.id().multisig_policy().is_some())
        .map(|account| account.id().clone())
        .expect("registered multisig account");

    let stored_spec =
        multisig_spec(&state_transaction, &registered_multisig_id).expect("stored spec");
    assert!(
        stored_spec
            .signatories
            .keys()
            .any(|account| account.subject_id() == signer1_remote.subject_id()),
        "remote signatory subject must be preserved in multisig spec"
    );
    assert!(
        stored_spec
            .signatories
            .keys()
            .any(|account| account.subject_id() == signer2_remote.subject_id()),
        "remote signatory subject must be preserved in multisig spec"
    );
    assert_eq!(
        multisig_home_domain(&state_transaction, &registered_multisig_id)
            .expect("multisig home domain"),
        Some(multisig_domain),
        "registered multisig must retain the explicit home domain"
    );

    let instructions_hash = propose_empty(
        &mut state_transaction,
        &signer1_remote,
        &registered_multisig_id,
        "remote-domain signatory should be able to propose by subject",
    );
    execute_approve(
        &mut state_transaction,
        &signer2_remote,
        &MultisigApprove::new(registered_multisig_id.clone(), instructions_hash),
    )
    .expect("remote-domain signatory should be able to approve by subject");
}

#[test]
fn multisig_approval_counts_subject_once_with_multiple_domain_links() {
    let state = blank_multisig_state("multisig-unique-subject-approvals");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();

    let home_domain: iroha_data_model::domain::DomainId =
        DomainId::try_new("subject-home", "universal").unwrap();
    let alt_domain: iroha_data_model::domain::DomainId =
        DomainId::try_new("subject-alt", "universal").unwrap();

    let owner = checked_keypair();
    let shared_subject = checked_keypair();
    let signer_b = checked_keypair();
    let signer_c = checked_keypair();

    let owner_id = new_account_id(&owner);
    let shared_account = new_account_id(&shared_subject);
    let signer_b_id = new_account_id(&signer_b);
    let signer_c_id = new_account_id(&signer_c);

    register_domain_with_name_lease(
        &mut state_transaction,
        &owner_id,
        &home_domain,
        "register home domain",
    );
    register_domain_with_name_lease(
        &mut state_transaction,
        &owner_id,
        &alt_domain,
        "register alt domain",
    );

    for account in [
        owner_id.clone(),
        shared_account.clone(),
        signer_b_id.clone(),
        signer_c_id.clone(),
    ] {
        register_account_in_domain(
            &mut state_transaction,
            &owner_id,
            &home_domain,
            &account,
            "register account",
        );
    }
    assert_eq!(
        domain_owner(&state_transaction, &home_domain).expect("domain owner lookup"),
        owner_id,
        "home domain owner should follow registering authority",
    );

    let spec = test_multisig_spec(
        BTreeMap::from([
            (shared_account.clone(), 1),
            (signer_b_id.clone(), 1),
            (signer_c_id.clone(), 1),
        ]),
        3,
    );
    let multisig_seed = random_account_id();
    execute_register(
        &mut state_transaction,
        &owner_id,
        MultisigRegister::with_account(multisig_seed, home_domain.clone(), spec.clone()),
    )
    .expect("register multisig");

    let multisig_account = state_transaction
        .world
        .accounts_iter()
        .find(|account| account.id().multisig_policy().is_some())
        .map(|account| account.id().clone())
        .expect("registered multisig account");

    let instructions: Vec<InstructionBox> = Vec::new();
    let instructions_hash = HashOf::new(&instructions);
    let loaded_spec =
        multisig_spec(&state_transaction, &multisig_account).expect("load multisig spec");
    execute_propose(
        &mut state_transaction,
        &signer_b_id,
        &MultisigPropose::new(multisig_account.clone(), instructions, None),
    )
    .expect("propose");
    let proposed = proposal_value(&state_transaction, &multisig_account, &instructions_hash)
        .expect("proposal exists after propose");
    assert_eq!(
        approved_weight_by_subject(&loaded_spec, &proposed.approvals),
        1,
        "proposer should contribute one distinct subject weight"
    );
    execute_approve(
        &mut state_transaction,
        &shared_account,
        &MultisigApprove::new(multisig_account.clone(), instructions_hash),
    )
    .expect("approve from subject home account");
    let approved_once = proposal_value(&state_transaction, &multisig_account, &instructions_hash)
        .expect("proposal exists after first subject approval");
    assert_eq!(
        approved_weight_by_subject(&loaded_spec, &approved_once.approvals),
        2,
        "subject approval should increase distinct subject weight"
    );
    execute_approve(
        &mut state_transaction,
        &shared_account,
        &MultisigApprove::new(multisig_account.clone(), instructions_hash),
    )
    .expect("approve from subject with additional domain link");
    let approved_twice = proposal_value(&state_transaction, &multisig_account, &instructions_hash)
        .expect("proposal should persist after duplicate-subject approval");
    assert_eq!(
        approved_weight_by_subject(&loaded_spec, &approved_twice.approvals),
        2,
        "same subject with multiple domain links must not satisfy quorum twice"
    );

    execute_approve(
        &mut state_transaction,
        &signer_c_id,
        &MultisigApprove::new(multisig_account.clone(), instructions_hash),
    )
    .expect("approve from third signatory");

    assert!(
        matches!(
            proposal_value(&state_transaction, &multisig_account, &instructions_hash),
            Err(ValidationFail::QueryFailed(QueryExecutionFail::NotFound))
        ),
        "proposal should be pruned after quorum is reached by distinct subjects"
    );
}

#[test]
fn multisig_signatories_must_be_single_accounts() {
    let state = blank_multisig_state("multisig-signatories-single");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("signatory-single", "universal").unwrap();

    let (owner, leaf_a, leaf_b) = (checked_keypair(), checked_keypair(), checked_keypair());

    let owner_id = new_account_id(&owner);
    let first_leaf_account_id = new_account_id(&leaf_a);
    let second_leaf_account_id = new_account_id(&leaf_b);

    register_domain_with_name_lease(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        "domain registration",
    );
    for (account_id, label) in [
        (owner_id.clone(), "register owner"),
        (first_leaf_account_id.clone(), "register leaf a"),
        (second_leaf_account_id.clone(), "register leaf b"),
    ] {
        register_account_in_domain(
            &mut state_transaction,
            &owner_id,
            &domain_id,
            &account_id,
            label,
        );
    }

    let child_spec = test_multisig_spec(
        BTreeMap::from([
            (first_leaf_account_id.clone(), 1),
            (second_leaf_account_id.clone(), 1),
        ]),
        2,
    );
    let child_id = register_multisig_account(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        &child_spec,
        "register child multisig account",
    );

    let parent_spec = test_multisig_spec(
        BTreeMap::from([(owner_id.clone(), 1), (child_id.clone(), 1)]),
        2,
    );
    let parent_key = checked_keypair();
    let parent_id = new_account_id(&parent_key);
    let register = MultisigRegister::with_account(parent_id, domain_id.clone(), parent_spec);
    let err = Executor::Initial
        .execute_instruction(
            &mut state_transaction,
            &owner_id,
            InstructionBox::from(register),
        )
        .expect_err("multisig signatory must be single");
    match err {
        ValidationFail::NotPermitted(msg) => {
            assert!(
                msg.contains("single-key account"),
                "unexpected error message: {msg}"
            );
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn multisig_deferred_execution_reenters_active_executor_and_preserves_valid_flow() {
    let state = blank_multisig_state("multisig-deferred-active-executor");
    let mut block = test_block(&state, 2, 0);
    let mut state_transaction = block.transaction();
    let domain_id = DomainId::try_new("deferred", "universal").expect("domain id");
    let signer_id = random_account_id();

    register_domain_with_name_lease(
        &mut state_transaction,
        &signer_id,
        &domain_id,
        "register deferred-execution domain",
    );
    register_account_in_domain(
        &mut state_transaction,
        &signer_id,
        &domain_id,
        &signer_id,
        "register deferred-execution signer",
    );
    let spec = test_multisig_spec(BTreeMap::from([(signer_id.clone(), 1)]), 1);
    let multisig_id = register_multisig_account(
        &mut state_transaction,
        &signer_id,
        &domain_id,
        &spec,
        "register deferred-execution multisig",
    );

    let metadata_key: Name = "deferred_executor_valid".parse().expect("metadata key");
    let metadata_value = Json::new("validated");
    let valid_instructions = vec![InstructionBox::from(SetKeyValue::account(
        multisig_id.clone(),
        metadata_key.clone(),
        metadata_value.clone(),
    ))];
    let valid_hash = HashOf::new(&valid_instructions);
    Executor::Initial
        .execute_instruction(
            &mut state_transaction,
            &signer_id,
            MultisigPropose::new(multisig_id.clone(), valid_instructions, None).into(),
        )
        .expect("propose valid deferred instruction");
    Executor::Initial
        .execute_instruction(
            &mut state_transaction,
            &signer_id,
            MultisigApprove::new(multisig_id.clone(), valid_hash).into(),
        )
        .expect("active initial executor should allow self-owned metadata mutation");
    assert_eq!(
        state_transaction
            .world
            .account(&multisig_id)
            .expect("multisig account")
            .metadata()
            .get(&metadata_key),
        Some(&metadata_value),
        "a valid deferred instruction should still execute"
    );

    let privileged_permission: Permission =
        iroha_executor_data_model::permission::executor::CanUpgradeExecutor.into();
    let privileged_instructions = vec![InstructionBox::from(Grant::account_permission(
        privileged_permission.clone(),
        signer_id.clone(),
    ))];
    let privileged_hash = HashOf::new(&privileged_instructions);
    Executor::Initial
        .execute_instruction(
            &mut state_transaction,
            &signer_id,
            MultisigPropose::new(multisig_id.clone(), privileged_instructions, None).into(),
        )
        .expect("propose privileged deferred instruction");
    let privileged_error = Executor::Initial
        .execute_instruction(
            &mut state_transaction,
            &signer_id,
            MultisigApprove::new(multisig_id.clone(), privileged_hash).into(),
        )
        .expect_err("multisig must not bypass genesis-only permission delegation");
    assert!(
        matches!(&privileged_error, ValidationFail::NotPermitted(_)),
        "unexpected privileged-instruction error: {privileged_error:?}"
    );
    assert!(
        !state_transaction
            .world
            .account_permissions_iter(&signer_id)
            .expect("signer permissions")
            .any(|permission| permission == &privileged_permission),
        "denied deferred grant must not mutate permissions"
    );

    let denied_instructions = vec![InstructionBox::from(Log::new(
        Level::INFO,
        "deferred instruction must reach the active executor".to_owned(),
    ))];
    let denied_hash = HashOf::new(&denied_instructions);
    Executor::Initial
        .execute_instruction(
            &mut state_transaction,
            &signer_id,
            MultisigPropose::new(multisig_id.clone(), denied_instructions, None).into(),
        )
        .expect("propose instruction before executor replacement");
    *state_transaction.world.executor.get_mut() =
        crate::executor::denying_executor_for_testing("deferred instruction denied");
    let denied_error = execute_approve(
        &mut state_transaction,
        &signer_id,
        &MultisigApprove::new(multisig_id, denied_hash),
    )
    .expect_err("final approval must submit stored instructions to the active executor");
    assert_eq!(
        denied_error,
        ValidationFail::NotPermitted("deferred instruction denied".to_owned())
    );
    assert!(
        state_transaction
            .multisig_deferred_execution_stack
            .is_empty(),
        "failed deferred execution must unwind its recursion guard"
    );
}

#[test]
fn multisig_deferred_execution_guard_rejects_cycles_and_excessive_depth() {
    let account = random_account_id();
    let first_hash = HashOf::new(&vec![InstructionBox::from(Log::new(
        Level::INFO,
        "cycle".to_owned(),
    ))]);
    let first_id = (account.clone(), first_hash);
    let mut execution_stack = Vec::new();
    begin_multisig_deferred_execution(&mut execution_stack, &first_id)
        .expect("first proposal may execute");
    let cycle_error = begin_multisig_deferred_execution(&mut execution_stack, &first_id)
        .expect_err("an active proposal may not recursively execute itself");
    assert!(matches!(cycle_error, ValidationFail::NotPermitted(_)));
    finish_multisig_deferred_execution(&mut execution_stack, &first_id);

    let mut execution_ids = Vec::with_capacity(MAX_MULTISIG_DEFERRED_EXECUTION_DEPTH);
    for depth in 0..MAX_MULTISIG_DEFERRED_EXECUTION_DEPTH {
        let hash = HashOf::new(&vec![InstructionBox::from(Log::new(
            Level::INFO,
            format!("depth-{depth}"),
        ))]);
        let execution_id = (account.clone(), hash);
        begin_multisig_deferred_execution(&mut execution_stack, &execution_id)
            .expect("proposal within the deferred execution depth bound");
        execution_ids.push(execution_id);
    }
    let beyond_limit = (
        account,
        HashOf::new(&vec![InstructionBox::from(Log::new(
            Level::INFO,
            "beyond-limit".to_owned(),
        ))]),
    );
    assert_eq!(
        begin_multisig_deferred_execution(&mut execution_stack, &beyond_limit),
        Err(ValidationFail::TooComplex)
    );
    for execution_id in execution_ids.iter().rev() {
        finish_multisig_deferred_execution(&mut execution_stack, execution_id);
    }
    assert!(execution_stack.is_empty());
}

#[test]
fn multisig_expiry_traversal_rejects_cycles_and_excessive_depth() {
    let member_key = checked_keypair();
    let member = MultisigMember::new(member_key.public_key().clone(), 1).expect("multisig member");
    let policy = MultisigPolicy::new(1, vec![member]).expect("multisig policy");
    let multisig_id = AccountId::new_multisig(policy);
    let owner_id = random_account_id();
    let world = World::with([], [Account::new(multisig_id.clone()).build(&owner_id)], []);
    let state = multisig_state(world, "multisig-expiry-traversal-guard");
    let mut block = test_block(&state, 1, 1);
    let mut state_transaction = block.transaction();

    let cycle_hash = HashOf::new(&Vec::<InstructionBox>::new());
    let cycle_instruction = MultisigApprove::new(multisig_id.clone(), cycle_hash);
    store_multisig_proposal_state(
        &mut state_transaction,
        &MultisigProposalState::new(
            multisig_id.clone(),
            cycle_hash,
            vec![cycle_instruction.into()],
            0,
            0,
            BTreeSet::new(),
            None,
        ),
    )
    .expect("store cyclic proposal state");
    let cycle_error = prune_expired(
        &mut state_transaction,
        &multisig_id,
        &cycle_hash,
        &multisig_id,
    )
    .expect_err("cyclic expiry traversal must fail closed");
    assert!(matches!(cycle_error, ValidationFail::NotPermitted(_)));

    let chain_hashes: Vec<_> = (0..=MAX_MULTISIG_DEFERRED_EXECUTION_DEPTH)
        .map(|depth| {
            HashOf::new(&vec![InstructionBox::from(Log::new(
                Level::INFO,
                format!("expiry-depth-{depth}"),
            ))])
        })
        .collect();
    for pair in chain_hashes.windows(2) {
        store_multisig_proposal_state(
            &mut state_transaction,
            &MultisigProposalState::new(
                multisig_id.clone(),
                pair[0],
                vec![MultisigApprove::new(multisig_id.clone(), pair[1]).into()],
                0,
                0,
                BTreeSet::new(),
                None,
            ),
        )
        .expect("store deep proposal state");
    }
    let depth_error = prune_expired(
        &mut state_transaction,
        &multisig_id,
        &chain_hashes[0],
        &multisig_id,
    )
    .expect_err("expiry traversal beyond the deterministic depth bound must fail");
    assert_eq!(depth_error, ValidationFail::TooComplex);
}

#[test]
fn multisig_spec_missing_metadata_returns_error() {
    let state = blank_multisig_state("multisig-missing-spec");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("missing", "universal").unwrap();

    let (_, owner_id) = register_domain_owner(&mut state_transaction, &domain_id);

    let err = multisig_spec(&state_transaction, &owner_id)
        .expect_err("missing multisig spec should error");
    match err {
        ValidationFail::QueryFailed(QueryExecutionFail::NotFound) => {}
        other => panic!("unexpected error for missing multisig spec: {other:?}"),
    }
}

#[test]
fn multisig_role_for_large_policy_uses_hash_suffix() {
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("weights", "universal").unwrap();
    let member_count = (u8::MAX as usize) + 1;
    let mut members = Vec::with_capacity(member_count);
    for _ in 0..member_count {
        let key = checked_keypair();
        let member = MultisigMember::new(key.public_key().clone(), 1).expect("multisig member");
        members.push(member);
    }
    let policy = MultisigPolicy::new(1, members).expect("multisig policy");
    let account = AccountId::new_multisig(policy);
    let canonical = account
        .canonical_i105()
        .expect("large multisig policy should encode into canonical I105");

    let role_id = multisig_role_for(Some(&domain_id), &account);
    let role_name = role_id.name().to_string();
    let expected_suffix = HashOf::new(&account).to_string();
    assert!(
        role_name.ends_with(&expected_suffix),
        "role name should use hash suffix for large multisig policy"
    );
    assert!(
        !role_name.ends_with(&canonical),
        "large multisig role ids should still fall back to the hash suffix when the canonical literal is too long"
    );
}

#[test]
fn multisig_approval_weight_sum_does_not_overflow() {
    let state = blank_multisig_state("multisig-weight-overflow");
    let mut block = test_block(&state, 1, 0);
    let mut state_transaction = block.transaction();
    let domain_id: iroha_data_model::domain::DomainId =
        DomainId::try_new("weights", "universal").unwrap();

    let (_, owner_id) = register_domain_owner(&mut state_transaction, &domain_id);

    let weight = u8::MAX;
    let signatory_count = (u16::MAX as usize / weight as usize) + 1;
    let mut signatories = BTreeMap::new();
    for _ in 0..signatory_count {
        let signer_key = checked_keypair();
        let signer_id = new_account_id(&signer_key);
        register_account_in_domain(
            &mut state_transaction,
            &owner_id,
            &domain_id,
            &signer_id,
            "register signatory",
        );
        signatories.insert(signer_id, weight);
    }

    let spec = test_multisig_spec(signatories.clone(), u16::MAX);
    let multisig_id = register_multisig_account(
        &mut state_transaction,
        &owner_id,
        &domain_id,
        &spec,
        "register multisig account",
    );

    let instructions: Vec<InstructionBox> = Vec::new();
    let instructions_hash = HashOf::new(&instructions);
    let proposer = signatories
        .keys()
        .next()
        .expect("signatories present")
        .clone();
    let proposal = MultisigPropose::new(multisig_id.clone(), instructions, None);
    Executor::Initial
        .execute_instruction(
            &mut state_transaction,
            &proposer,
            InstructionBox::from(proposal),
        )
        .expect("multisig propose");

    let mut seeded_value = proposal_value(&state_transaction, &multisig_id, &instructions_hash)
        .expect("proposal value");
    seeded_value.approvals = signatories.keys().cloned().collect();
    store_multisig_proposal_state(
        &mut state_transaction,
        &MultisigProposalState::new(
            multisig_id.clone(),
            instructions_hash,
            seeded_value.instructions,
            seeded_value.proposed_at_ms,
            seeded_value.expires_at_ms,
            seeded_value.approvals,
            seeded_value.is_relayed,
        ),
    )
    .expect("seed approvals");

    let approver = signatories
        .keys()
        .next_back()
        .expect("signatories present")
        .clone();
    let approve = MultisigApprove::new(multisig_id.clone(), instructions_hash);
    Executor::Initial
        .execute_instruction(
            &mut state_transaction,
            &approver,
            InstructionBox::from(approve),
        )
        .expect("multisig approve");

    assert!(
        proposal_value(&state_transaction, &multisig_id, &instructions_hash).is_err(),
        "proposal should be pruned after reaching quorum"
    );
}
