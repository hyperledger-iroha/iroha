#[test]
fn vega_governance_does_not_reassign_retired_or_revoked_keys() {
    let state = state_with_exact_vega_activation();
    let header = test_header();
    let header_hash = header.hash();
    let mut block = state.block(header);
    let issuer_id = PrivacyIssuerIdV1::new([0xD7; 32]);
    let origin = vega_issuer_record(
        issuer_id,
        1,
        5,
        None,
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    {
        let mut transaction = block.transaction();
        grant_governance(&mut transaction);
        RegisterPrivacyVegaIssuerV1::new(origin)
            .execute(&ALICE_ID, &mut transaction)
            .expect("register Vega origin before historical-key probes");
        transaction.apply();
    }

    let rotated = vega_issuer_record(
        issuer_id,
        2,
        6,
        Some(origin.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    {
        let mut transaction = block.transaction();
        RotatePrivacyVegaIssuerV1::new(origin.record_digest, rotated)
            .execute(&ALICE_ID, &mut transaction)
            .expect("retire the origin key with a canonical rotation");
        transaction.apply();
    }
    block
        .commit()
        .expect("commit the origin and canonical Vega key rotation");
    let mut block = state.block(successor_test_header(header_hash, "successor height"));
    {
        let transaction = block.transaction();
        assert_eq!(
            privacy_vega_issuer_record_count_v1(&transaction.world.privacy_commitments)
                .expect("committed Vega rotation lineage"),
            2
        );
        assert_eq!(
            load_privacy_vega_issuer_v1(issuer_id, &transaction.world.privacy_commitments)
                .expect("committed Vega rotation"),
            rotated
        );
    }

    let retired_key_alias = vega_issuer_record(
        PrivacyIssuerIdV1::new([0xD8; 32]),
        1,
        5,
        None,
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    {
        let mut transaction = block.transaction();
        let budget_before = transaction.privacy_budget_for_testing();
        let error = RegisterPrivacyVegaIssuerV1::new(retired_key_alias)
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("a retired Vega key cannot acquire a new issuer identity");
        assert_parameter_contains(&error, "permanently owned");
        assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
    }

    let reactivated = vega_issuer_record(
        issuer_id,
        3,
        5,
        Some(rotated.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    {
        let mut transaction = block.transaction();
        let budget_before = transaction.privacy_budget_for_testing();
        let error = RotatePrivacyVegaIssuerV1::new(rotated.record_digest, reactivated)
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("a Vega rotation cannot reactivate its retired origin key");
        assert_parameter_contains(&error, "reactivate a retired");
        assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
    }

    let revoked = vega_issuer_record(
        issuer_id,
        3,
        6,
        Some(rotated.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Revoked,
    );
    {
        let mut transaction = block.transaction();
        RevokePrivacyVegaIssuerV1::new(rotated.record_digest, revoked)
            .execute(&ALICE_ID, &mut transaction)
            .expect("canonically revoke the rotated Vega key");
        transaction.apply();
    }

    let revoked_key_alias = vega_issuer_record(
        PrivacyIssuerIdV1::new([0xD9; 32]),
        1,
        6,
        None,
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    {
        let mut transaction = block.transaction();
        let budget_before = transaction.privacy_budget_for_testing();
        let error = RegisterPrivacyVegaIssuerV1::new(revoked_key_alias)
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("a revoked Vega key cannot acquire a new issuer identity");
        assert_parameter_contains(&error, "permanently owned");
        assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
    }

    let transaction = block.transaction();
    assert_eq!(
        privacy_vega_issuer_record_count_v1(&transaction.world.privacy_commitments)
            .expect("rejected historical aliases preserve the registry"),
        3
    );
    assert_eq!(
        load_privacy_vega_issuer_v1(issuer_id, &transaction.world.privacy_commitments)
            .expect("canonical revocation remains current"),
        revoked
    );
}

#[test]
fn vega_governance_rejects_the_exact_lineage_cap_without_mutation() {
    let state = state_with_exact_vega_activation();
    let mut block = state.block(test_header());
    let mut transaction = block.transaction();
    grant_governance(&mut transaction);
    let issuer_id = PrivacyIssuerIdV1::new([0xD2; 32]);
    let mut current = vega_issuer_record(
        issuer_id,
        1,
        2,
        None,
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    for epoch in 1..=VEGA_MAX_ISSUER_RECORD_REVISIONS_PER_LINEAGE_V1 {
        if epoch > 1 {
            current = vega_issuer_record(
                issuer_id,
                u64::try_from(epoch).expect("lineage epoch fits u64"),
                u64::try_from(epoch).expect("lineage key scalar fits u64") + 1,
                Some(current.record_digest),
                PrivacyVegaIssuerRecordLifecycleV1::Active,
            );
        }
        transaction.world.privacy_commitments.insert(
            PrivacyCommitmentKeyV1::vega_issuer_revision(issuer_id, current.record_epoch)
                .expect("bounded Vega revision key"),
            PrivacyStateItemRecordV1::vega_issuer_governance(current, 1)
                .expect("bounded Vega revision"),
        );
    }
    assert_eq!(
        privacy_vega_issuer_record_count_v1(&transaction.world.privacy_commitments)
            .expect("exact lineage cap is valid"),
        VEGA_MAX_ISSUER_RECORD_REVISIONS_PER_LINEAGE_V1
    );
    let successor = vega_issuer_record(
        issuer_id,
        current.record_epoch + 1,
        current.record_epoch + 2,
        Some(current.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    let budget_before = transaction.privacy_budget_for_testing();
    let error = RotatePrivacyVegaIssuerV1::new(current.record_digest, successor)
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("exactly full Vega lineage must reject another revision");
    assert_parameter_contains(&error, "lineage is full");
    assert_eq!(
        privacy_vega_issuer_record_count_v1(&transaction.world.privacy_commitments)
            .expect("cap rejection preserves registry"),
        VEGA_MAX_ISSUER_RECORD_REVISIONS_PER_LINEAGE_V1
    );
    assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
}

#[path = "../zk_x509_governance_tests.rs"]
mod zk_x509_governance_tests;
#[test]
fn zk_ace_policy_governance_registers_rotates_revokes_and_is_failure_atomic() {
    let state = state_with_exact_zk_ace_activation();
    let header = test_header();
    let header_hash = header.hash();
    let mut block = state.block(header);
    let initial = valid_zk_ace_policy();
    let policy_key = PrivacyCommitmentKeyV1::zk_ace_policy(initial.policy_id).expect("policy key");

    {
        let mut transaction = block.transaction();
        let error = RegisterPrivacyZkAcePolicyV1::new(initial.clone())
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("governance permission is mandatory");
        assert_error_contains(&error, "CanEnactGovernance");
        assert_eq!(transaction.world.privacy_commitments.get(&policy_key), None);
        assert_eq!(transaction.privacy_budget_for_testing(), (0, 0, 0, 0));
    }

    {
        let mut transaction = block.transaction();
        grant_governance(&mut transaction);
        RegisterPrivacyZkAcePolicyV1::new(initial.clone())
            .execute(&ALICE_ID, &mut transaction)
            .expect("exact compiled-profile policy registration");
        assert_eq!(
            load_privacy_zk_ace_policy_v1(
                initial.policy_id,
                &transaction.world.privacy_commitments,
            )
            .expect("registered policy"),
            initial
        );
        transaction.apply();
    }

    {
        let mut transaction = block.transaction();
        let budget_before = transaction.privacy_budget_for_testing();
        let error = RegisterPrivacyZkAcePolicyV1::new(initial.clone())
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("duplicate policy registration");
        assert_parameter_contains(&error, "already registered");
        assert_eq!(
            transaction.privacy_budget_for_testing(),
            budget_before,
            "duplicate rejection must not reserve budget"
        );
    }

    let rotated = zk_ace_policy(2, 0xA4, PrivacyZkAcePolicyLifecycleV1::Active);
    {
        let mut transaction = block.transaction();
        RotatePrivacyZkAcePolicyV1::new(initial.record_digest, rotated.clone())
            .execute(&ALICE_ID, &mut transaction)
            .expect("one-epoch policy rotation");
        assert_eq!(
            load_privacy_zk_ace_policy_v1(
                initial.policy_id,
                &transaction.world.privacy_commitments,
            )
            .expect("rotated policy"),
            rotated
        );
        transaction.apply();
    }

    block
        .commit()
        .expect("commit ZK-ACE registration and rotation block");
    let next_header = successor_test_header(header_hash, "non-zero height");
    let mut block = state.block(next_header);

    {
        let mut transaction = block.transaction();
        let budget_before = transaction.privacy_budget_for_testing();
        let stale_successor = zk_ace_policy(3, 0xA5, PrivacyZkAcePolicyLifecycleV1::Active);
        let error = RotatePrivacyZkAcePolicyV1::new(initial.record_digest, stale_successor)
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("stale expected-current digest");
        assert_parameter_contains(&error, "stale or substituted");
        assert_eq!(
            transaction.privacy_budget_for_testing(),
            budget_before,
            "stale rotation must not reserve budget"
        );
        assert_eq!(
            load_privacy_zk_ace_policy_v1(
                initial.policy_id,
                &transaction.world.privacy_commitments,
            )
            .expect("unchanged rotated policy"),
            rotated
        );
    }

    let revoked = zk_ace_policy(3, 0xA4, PrivacyZkAcePolicyLifecycleV1::Revoked);
    {
        let mut transaction = block.transaction();
        RevokePrivacyZkAcePolicyV1::new(rotated.record_digest, revoked.clone())
            .execute(&ALICE_ID, &mut transaction)
            .expect("one-epoch irreversible revocation");
        assert_eq!(
            load_privacy_zk_ace_policy_v1(
                initial.policy_id,
                &transaction.world.privacy_commitments,
            )
            .expect("revoked policy"),
            revoked
        );
        transaction.apply();
    }

    {
        let mut transaction = block.transaction();
        let budget_before = transaction.privacy_budget_for_testing();
        let post_terminal = zk_ace_policy(4, 0xA5, PrivacyZkAcePolicyLifecycleV1::Active);
        let error = RotatePrivacyZkAcePolicyV1::new(revoked.record_digest, post_terminal)
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("revoked policy is terminal");
        assert_parameter_contains(&error, "not active");
        assert_eq!(
            transaction.privacy_budget_for_testing(),
            budget_before,
            "terminal-policy rejection must not reserve budget"
        );
        assert_eq!(
            load_privacy_zk_ace_policy_v1(
                initial.policy_id,
                &transaction.world.privacy_commitments,
            )
            .expect("terminal policy remains unchanged"),
            revoked
        );
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn zk_ace_submit_atomically_transfers_and_records_replay_nullifier() {
    let fixture: ZkAceRuntimeFixtureForTest = zk_ace_runtime_fixture_for_test();
    let PrivacyStatementV1::ZkAcePqAuthorizationV0(statement) = &fixture.envelope.statement else {
        unreachable!("ZK-ACE runtime fixture")
    };
    let domain = Domain::new(statement.asset_definition_id.domain().clone()).build(&ALICE_ID);
    let alice = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let source = Account::new(statement.source.clone()).build(&ALICE_ID);
    let destination = Account::new(statement.destination.clone()).build(&ALICE_ID);
    let asset_definition =
        AssetDefinition::numeric(statement.asset_definition_id.clone()).build(&ALICE_ID);
    let policy = PrivacyZkAcePolicyRecordV1::new(
        statement.policy_id,
        statement.identity_commitment,
        statement.policy_digest,
        statement.authorization_epoch,
        statement.asset_definition_id.clone(),
        vec![statement.source.clone()],
        PrivacyZkAcePolicyLifecycleV1::Active,
    )
    .expect("authoritative ZK-ACE runtime policy");
    let policy_key =
        PrivacyCommitmentKeyV1::zk_ace_policy(policy.policy_id).expect("ZK-ACE policy key");
    let mut world = World::with([domain], [alice, source, destination], [asset_definition]);
    world.privacy_activations.insert(
        PrivacyActivationKeyV1::new(PrivacyProtocolIdV1::ZkAcePqAuthorizationV0),
        fixture.activation,
    );
    world.privacy_commitments.insert(
        policy_key,
        PrivacyStateItemRecordV1::zk_ace_policy_governance(policy.clone(), 2)
            .expect("ZK-ACE policy state record"),
    );
    let state = state_with_fixture_world(world, &fixture.chain_id, fixture.genesis_hash);
    let header = test_block_header(
        NonZeroU64::new(fixture.current_height).expect("non-zero ZK-ACE height"),
        None,
        fixture.block_timestamp_ms,
    );
    let mut block = state.block(header);
    let mut transaction = block.transaction();
    let source_asset_id = AssetId::new(
        statement.asset_definition_id.clone(),
        statement.source.clone(),
    );
    let destination_asset_id = AssetId::new(
        statement.asset_definition_id.clone(),
        statement.destination.clone(),
    );
    Mint::asset_quantity(100_u32, source_asset_id.clone())
        .execute(&ALICE_ID, &mut transaction)
        .expect("fund ZK-ACE source");

    let instruction = SubmitPrivacyProofV1::new(fixture.envelope.clone());
    bind_submit_privacy_instruction(&mut transaction, &instruction);
    instruction
        .clone()
        .execute(&ALICE_ID, &mut transaction)
        .expect("native ZK-ACE submit and state transition");
    assert_eq!(
        transaction
            .world
            .assets
            .get(&source_asset_id)
            .map(|value| value.as_ref().clone()),
        Some(Quantity::from(81_u32))
    );
    assert_eq!(
        transaction
            .world
            .assets
            .get(&destination_asset_id)
            .map(|value| value.as_ref().clone()),
        Some(Quantity::from(19_u32))
    );
    let replay_key =
        PrivacyNullifierKeyV1::zk_ace_replay(statement.policy_id, statement.replay_nullifier)
            .expect("ZK-ACE replay key");
    assert!(
        transaction
            .world
            .privacy_nullifiers
            .get(&replay_key)
            .is_some()
    );

    let budget_after_success = transaction.privacy_budget_for_testing();
    bind_submit_privacy_instruction(&mut transaction, &instruction);
    let replay_error = instruction
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("ZK-ACE replay must reject");
    assert!(
        smart_contract_parameter_message(&replay_error).contains("already consumed"),
        "{replay_error:?}"
    );
    assert_eq!(
        transaction.privacy_budget_for_testing(),
        budget_after_success,
        "replay rejection must not reserve budget"
    );
    assert_eq!(
        transaction
            .world
            .assets
            .get(&source_asset_id)
            .map(|value| value.as_ref().clone()),
        Some(Quantity::from(81_u32)),
        "replay rejection must not debit twice"
    );
    assert_eq!(
        transaction
            .world
            .assets
            .get(&destination_asset_id)
            .map(|value| value.as_ref().clone()),
        Some(Quantity::from(19_u32)),
        "replay rejection must not credit twice"
    );
}

#[test]
fn zk_ams_submit_commits_batch_successor_then_provisions_once() {
    let fixture: ZkAmsRuntimeFixtureForTest = zk_ams_runtime_fixture_for_test();
    let namespace = fixture.bootstrap.namespace();
    let bootstrap_digest = fixture.bootstrap.digest();
    let bootstrap_provenance =
        PrivacyRootProvenanceV1::zk_ams_registry_bootstrap(bootstrap_digest, 2)
            .expect("ZK-AMS bootstrap root provenance");
    let prestate_provenance = PrivacyRootProvenanceV1::zk_ams_registry_successor(
        bootstrap_digest,
        fixture.prestate_statement_digest,
        2,
        0,
        fixture.bootstrap.initial_registry_epoch,
        fixture.bootstrap.initial_registry_root,
    )
    .expect("ZK-AMS prestate successor provenance");
    let prestate_item = PrivacyStateItemRecordV1::zk_ams_verified_proof(
        bootstrap_digest,
        fixture.prestate_statement_digest,
        2,
        0,
    )
    .expect("ZK-AMS prestate item provenance");
    let issuer_record_key = PrivacyCommitmentKeyV1::zk_ams_issuer_policy_record(
        namespace,
        fixture.bootstrap.issuer_policy_record_digest(),
    )
    .expect("ZK-AMS issuer record key");
    let mut world = World::with([], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], []);
    world.privacy_activations.insert(
        PrivacyActivationKeyV1::new(PrivacyProtocolIdV1::IrohaZkAmsV1),
        fixture.activation,
    );
    world.privacy_commitments.insert(
        issuer_record_key,
        PrivacyStateItemRecordV1::zk_ams_governance(bootstrap_digest, 2)
            .expect("ZK-AMS issuer governance record"),
    );
    for anchor in &fixture.prestate_anchors {
        world.privacy_commitments.insert(
            PrivacyCommitmentKeyV1::zk_ams_phc(namespace, anchor.phc_hash)
                .expect("ZK-AMS prestate PHC key"),
            prestate_item.clone(),
        );
        world.privacy_commitments.insert(
            PrivacyCommitmentKeyV1::zk_ams_seed_key(namespace, anchor.seed_public_key)
                .expect("ZK-AMS prestate seed key"),
            prestate_item.clone(),
        );
    }
    world.privacy_roots.insert(
        PrivacyRootKeyV1::new(
            namespace,
            PrivacyRootRoleV1::AccountRegistry,
            fixture.bootstrap.initial_registry_epoch,
            fixture.bootstrap.initial_registry_root,
        )
        .expect("ZK-AMS bootstrap root key"),
        bootstrap_provenance,
    );
    world.privacy_roots.insert(
        PrivacyRootKeyV1::new(
            namespace,
            PrivacyRootRoleV1::AccountRegistry,
            fixture.current_epoch,
            fixture.current_root,
        )
        .expect("ZK-AMS prestate root key"),
        prestate_provenance,
    );
    let head_key = PrivacyRootHeadKeyV1::new(namespace, PrivacyRootRoleV1::AccountRegistry)
        .expect("ZK-AMS root-head key");
    world.privacy_root_heads.insert(
        head_key,
        PrivacyRootHeadRecordV1::new(
            fixture.current_epoch,
            fixture.current_root,
            prestate_provenance,
            None,
        )
        .expect("ZK-AMS prestate root head"),
    );
    let state = state_with_fixture_world(world, &fixture.chain_id, fixture.genesis_hash);
    let header = test_block_header(
        NonZeroU64::new(fixture.current_height).expect("non-zero ZK-AMS height"),
        None,
        fixture.block_timestamp_ms,
    );
    let mut block = state.block(header);
    let mut transaction = block.transaction();

    let batch_instruction = SubmitPrivacyProofV1::new(fixture.batch_envelope.clone());
    bind_submit_privacy_instruction(&mut transaction, &batch_instruction);
    batch_instruction
        .execute(&ALICE_ID, &mut transaction)
        .expect("native ZK-AMS batch state transition");
    let PrivacyStatementV1::IrohaZkAmsV1(batch_statement) = &fixture.batch_envelope.statement
    else {
        unreachable!("ZK-AMS batch fixture")
    };
    let PrivacyZkAmsActionV1::BatchAdmission(batch) = &batch_statement.action else {
        unreachable!("ZK-AMS batch action")
    };
    let head_after_batch = transaction
        .world
        .privacy_root_heads
        .get(&head_key)
        .copied()
        .expect("ZK-AMS successor root head");
    assert_eq!(
        (head_after_batch.epoch(), head_after_batch.root()),
        (
            batch.next_account_registry_root_epoch,
            batch.next_account_registry_root
        )
    );
    for anchor in &batch.anchors {
        assert!(
            transaction
                .world
                .privacy_commitments
                .get(
                    &PrivacyCommitmentKeyV1::zk_ams_seed_key(namespace, anchor.seed_public_key,)
                        .expect("admitted ZK-AMS seed key")
                )
                .is_some()
        );
    }

    let provision_instruction = SubmitPrivacyProofV1::new(fixture.provision_envelope.clone());
    bind_submit_privacy_instruction(&mut transaction, &provision_instruction);
    provision_instruction
        .clone()
        .execute(&ALICE_ID, &mut transaction)
        .expect("native ZK-AMS provisioning transition");
    let PrivacyStatementV1::IrohaZkAmsV1(provision_statement) =
        &fixture.provision_envelope.statement
    else {
        unreachable!("ZK-AMS provision fixture")
    };
    let PrivacyZkAmsActionV1::ProvisionAccount(provision) = &provision_statement.action else {
        unreachable!("ZK-AMS provision action")
    };
    assert!(
        transaction
            .world
            .accounts
            .get(&provision.account_id)
            .is_some(),
        "ZK-AMS provisioning must create the proof-bound account"
    );
    let key_image_key = PrivacyNullifierKeyV1::zk_ams_key_image(namespace, provision.key_image)
        .expect("ZK-AMS key-image key");
    assert!(
        transaction
            .world
            .privacy_nullifiers
            .get(&key_image_key)
            .is_some(),
        "ZK-AMS provisioning must persist the replay key image"
    );

    let budget_after_success = transaction.privacy_budget_for_testing();
    bind_submit_privacy_instruction(&mut transaction, &provision_instruction);
    let replay_error = provision_instruction
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("ZK-AMS key-image replay must reject");
    assert!(
        smart_contract_parameter_message(&replay_error).contains("already consumed"),
        "{replay_error:?}"
    );
    assert_eq!(
        transaction.privacy_budget_for_testing(),
        budget_after_success,
        "ZK-AMS replay rejection must not reserve budget"
    );
}

#[test]
fn zk_ace_policy_governance_rejects_every_profile_substitution_without_mutation() {
    let mutations: [(&str, fn(&mut PrivacyProtocolActivationRecordV1)); 8] = [
        ("proof system", |record| {
            record.proof_system_id = PrivacyProofSystemIdV1::JindoPolynomialCommitment;
        }),
        ("engine", |record| {
            record.engine_id = PrivacyEngineIdV1::NativeJindo;
        }),
        ("parameter id", |record| record.parameter_id.0[0] ^= 1),
        ("parameter digest", |record| {
            record.parameter_digest.0[0] ^= 1;
        }),
        ("verifier digest", |record| record.verifier_digest.0[0] ^= 1),
        ("statement schema", |record| {
            record.statement_schema_digest.0[0] ^= 1;
        }),
        ("engine manifest", |record| {
            record.engine_manifest_digest.0[0] ^= 1;
        }),
        ("protocol limits", |record| {
            record.protocol_limits = PrivacyProtocolActivationLimitsV1::AnonymousPgcKOutOfNV1(
                AnonymousPgcActivationLimitsV1 {
                    max_anonymity_set_size: 16,
                    max_recipient_count: 8,
                },
            );
        }),
    ];

    for (label, mutate) in mutations {
        let state = state_with_exact_zk_ace_activation();
        let mut block = state.block(test_header());
        let mut transaction = block.transaction();
        grant_governance(&mut transaction);
        let activation_key =
            PrivacyActivationKeyV1::new(PrivacyProtocolIdV1::ZkAcePqAuthorizationV0);
        let mut substituted = *transaction
            .world
            .privacy_activations
            .get(&activation_key)
            .expect("exact ZK-ACE activation");
        mutate(&mut substituted);
        transaction
            .world
            .privacy_activations
            .insert(activation_key, substituted);
        let budget_before = transaction.privacy_budget_for_testing();

        let error = RegisterPrivacyZkAcePolicyV1::new(valid_zk_ace_policy())
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("substituted activation must fail closed");
        assert!(
            matches!(error, Error::InvariantViolation(_)),
            "profile substitution `{label}` returned {error:?}"
        );
        assert_eq!(
            transaction.world.privacy_commitments.iter().count(),
            0,
            "profile substitution `{label}` created policy state"
        );
        assert_eq!(
            transaction.privacy_budget_for_testing(),
            budget_before,
            "profile substitution `{label}` reserved budget"
        );
    }
}

#[test]
fn consensus_policy_schedule_rejects_bad_authority_timing_limits_and_overwrite() {
    let mut next_limits = PrivacyConsensusLimitsV1::taira_default();
    next_limits.max_actions_per_block -= 1;
    next_limits.retained_root_count -= 1;
    let valid =
        SchedulePrivacyConsensusPolicyTighteningV1::new(TEST_BLOCK_HEIGHT + 300, next_limits);
    let state = state_with_activation(active_lifecycle());
    let mut block = state.block(test_header());
    let mut transaction = block.transaction();
    let original = *transaction.world.privacy_consensus_policy.get();

    let error = valid
        .clone()
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("governance permission is mandatory");
    assert_error_contains(&error, "CanEnactGovernance");
    assert_eq!(*transaction.world.privacy_consensus_policy.get(), original);

    grant_governance(&mut transaction);
    for invalid in [
        SchedulePrivacyConsensusPolicyTighteningV1::new(1, next_limits),
        SchedulePrivacyConsensusPolicyTighteningV1::new(TEST_BLOCK_HEIGHT, next_limits),
        SchedulePrivacyConsensusPolicyTighteningV1::new(TEST_BLOCK_HEIGHT + 299, next_limits),
        SchedulePrivacyConsensusPolicyTighteningV1::new(
            TEST_BLOCK_HEIGHT + 300,
            PrivacyConsensusLimitsV1::taira_default(),
        ),
        {
            let mut increased = next_limits;
            increased.max_actions_per_block =
                PrivacyConsensusLimitsV1::taira_default().max_actions_per_block + 1;
            SchedulePrivacyConsensusPolicyTighteningV1::new(TEST_BLOCK_HEIGHT + 300, increased)
        },
    ] {
        invalid
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("malformed or non-tightening schedule");
        assert_eq!(
            *transaction.world.privacy_consensus_policy.get(),
            original,
            "rejected scheduling must be read-only"
        );
    }

    valid
        .execute(&ALICE_ID, &mut transaction)
        .expect("exact +300 strict tightening");
    let scheduled = *transaction.world.privacy_consensus_policy.get();
    assert_eq!(scheduled.current_limits, original.current_limits);
    let pending = scheduled.pending_tightening.expect("pending tightening");
    assert_eq!(pending.scheduled_at_height, TEST_BLOCK_HEIGHT);
    assert_eq!(pending.effective_at_height, TEST_BLOCK_HEIGHT + 300);
    assert_eq!(pending.next_limits, next_limits);

    let mut other_limits = next_limits;
    other_limits.retained_root_count -= 1;
    let error =
        SchedulePrivacyConsensusPolicyTighteningV1::new(TEST_BLOCK_HEIGHT + 301, other_limits)
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("a pending schedule cannot be overwritten");
    assert_error_contains(&error, "already has a pending");
    assert_eq!(
        *transaction.world.privacy_consensus_policy.get(),
        scheduled,
        "overwrite rejection must preserve the first schedule byte-for-byte"
    );
}

#[test]
fn protocol_limit_schedule_rejects_bad_authority_mismatch_increase_noop_and_overwrite() {
    let state = state_with_activation(active_lifecycle());
    let mut block = state.block(test_header());
    let mut transaction = block.transaction();
    let key = PrivacyActivationKeyV1::new(PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1);
    let mut current = *transaction
        .world
        .privacy_activations
        .get(&key)
        .expect("Anonymous PGC activation");
    current.protocol_limits =
        PrivacyProtocolActivationLimitsV1::AnonymousPgcKOutOfNV1(AnonymousPgcActivationLimitsV1 {
            max_anonymity_set_size: 32,
            max_recipient_count: 8,
        });
    transaction.world.privacy_activations.insert(key, current);
    let next =
        PrivacyProtocolActivationLimitsV1::AnonymousPgcKOutOfNV1(AnonymousPgcActivationLimitsV1 {
            max_anonymity_set_size: 16,
            max_recipient_count: 8,
        });
    let valid = SchedulePrivacyProtocolLimitsTighteningV1::new(
        PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1,
        TEST_BLOCK_HEIGHT + 300,
        next,
    );

    let error = valid
        .clone()
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("governance permission is mandatory");
    assert_error_contains(&error, "CanEnactGovernance");
    assert_eq!(
        transaction.world.privacy_activations.get(&key),
        Some(&current)
    );

    grant_governance(&mut transaction);
    let invalid = [
        SchedulePrivacyProtocolLimitsTighteningV1::new(
            PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1,
            TEST_BLOCK_HEIGHT + 299,
            next,
        ),
        SchedulePrivacyProtocolLimitsTighteningV1::new(
            PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1,
            TEST_BLOCK_HEIGHT + 300,
            current.protocol_limits,
        ),
        SchedulePrivacyProtocolLimitsTighteningV1::new(
            PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1,
            TEST_BLOCK_HEIGHT + 300,
            PrivacyProtocolActivationLimitsV1::AnonymousPgcKOutOfNV1(
                AnonymousPgcActivationLimitsV1 {
                    max_anonymity_set_size: 64,
                    max_recipient_count: 8,
                },
            ),
        ),
        SchedulePrivacyProtocolLimitsTighteningV1::new(
            PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1,
            TEST_BLOCK_HEIGHT + 300,
            PrivacyProtocolActivationLimitsV1::VeRangeTransparentRangeV1(
                iroha_data_model::privacy::VeRangeActivationLimitsV1 {
                    max_aggregation_count: 8,
                },
            ),
        ),
        SchedulePrivacyProtocolLimitsTighteningV1::new(
            PrivacyProtocolIdV1::PqMaspStarkV0,
            TEST_BLOCK_HEIGHT + 300,
            PrivacyProtocolActivationLimitsV1::PqMaspStarkV0(
                iroha_data_model::privacy::PqMaspActivationLimitsV1 {
                    max_input_count: 1,
                    max_output_count: 1,
                },
            ),
        ),
    ];
    for instruction in invalid {
        instruction
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("invalid protocol schedule");
        assert_eq!(
            transaction.world.privacy_activations.get(&key),
            Some(&current),
            "rejected scheduling must preserve the activation"
        );
    }

    valid
        .execute(&ALICE_ID, &mut transaction)
        .expect("exact +300 strict protocol tightening");
    let scheduled = *transaction
        .world
        .privacy_activations
        .get(&key)
        .expect("scheduled activation");
    assert_eq!(scheduled.protocol_limits, current.protocol_limits);
    let pending = scheduled
        .pending_protocol_limits_tightening
        .expect("pending protocol limits");
    assert_eq!(pending.scheduled_at_height, TEST_BLOCK_HEIGHT);
    assert_eq!(pending.effective_at_height, TEST_BLOCK_HEIGHT + 300);
    assert_eq!(pending.next_limits, next);

    let error = SchedulePrivacyProtocolLimitsTighteningV1::new(
        PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1,
        TEST_BLOCK_HEIGHT + 301,
        next,
    )
    .execute(&ALICE_ID, &mut transaction)
    .expect_err("a pending protocol schedule cannot be overwritten");
    assert_error_contains(&error, "already has a pending");
    assert_eq!(
        transaction.world.privacy_activations.get(&key),
        Some(&scheduled)
    );
}

#[test]
fn pgc_bootstrap_rejects_authority_inactive_and_future_activation_without_mutation() {
    let instruction = valid_bootstrap_instruction();

    let state = state_with_activation(active_lifecycle());
    let mut block = state.block(test_header());
    let mut transaction = block.transaction();
    let error = instruction
        .clone()
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("authority without exact governance permission");
    assert_error_contains(&error, "CanEnactGovernance");
    assert_empty_and_unbudgeted(&transaction);

    for lifecycle in [
        PrivacyProtocolLifecycleV1::Proposed(PrivacyProposedLifecycleV1 {
            proposed_at_height: 1,
            activate_at_height: 20,
        }),
        PrivacyProtocolLifecycleV1::Active(PrivacyActiveLifecycleV1 {
            proposed_at_height: 1,
            activated_at_height: 20,
            state_since_height: 20,
        }),
    ] {
        let state = state_with_activation(lifecycle);
        let mut block = state.block(test_header());
        let mut transaction = block.transaction();
        grant_governance(&mut transaction);
        let error = instruction
            .clone()
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("inactive or future activation");
        assert!(
            error.to_string().contains("before") || error.to_string().contains("not effective"),
            "{error}"
        );
        assert_empty_and_unbudgeted(&transaction);
    }
}

#[test]
fn pgc_bootstrap_cap_and_action_budget_rejections_are_non_mutating() {
    let mut oversized = valid_bootstrap_instruction();
    oversized.proof = PrivacyPgcBootstrapProofBytesV1::new(vec![
        1;
        usize::try_from(
            TAIRA_PRIVACY_MAX_PGC_BOOTSTRAP_PROOF_BYTES_V1
        )
        .expect("proof cap fits usize")
            + 1
    ]);
    let state = state_with_activation(active_lifecycle());
    let mut block = state.block(test_header());
    let mut transaction = block.transaction();
    grant_governance(&mut transaction);
    let error = oversized
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("oversized bootstrap proof");
    assert_error_contains(&error, "exceeding maximum");
    assert_empty_and_unbudgeted(&transaction);

    let state = state_with_activation(active_lifecycle());
    let mut block = state.block(test_header());
    let mut transaction = block.transaction();
    grant_governance(&mut transaction);
    transaction
        .reserve_privacy_action(0, 64)
        .expect("consume the sole transaction action");
    let budget_before = transaction.privacy_budget_for_testing();
    let error = valid_bootstrap_instruction()
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("exhausted action budget");
    assert_error_contains(&error, "action count per transaction exceeded");
    assert_eq!(privacy_map_counts(&transaction), (0, 0, 0, 0));
    assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
}

#[test]
fn altered_pgc_bootstrap_fields_and_proof_leave_all_state_unchanged() {
    let mut altered_root = valid_bootstrap_instruction();
    altered_root.bootstrap.initial_root = PrivacyRootV1::new([0xD1; 32]);
    let state = state_with_activation(active_lifecycle());
    let mut block = state.block(test_header());
    let mut transaction = block.transaction();
    grant_governance(&mut transaction);
    let error = altered_root
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("altered public bootstrap root");
    assert_error_contains(&error, "root does not match");
    assert_empty_and_unbudgeted(&transaction);

    let mut altered_supply = valid_bootstrap_instruction();
    altered_supply.bootstrap.total_supply += 1;
    let state = state_with_activation(active_lifecycle());
    let mut block = state.block(test_header());
    let mut transaction = block.transaction();
    grant_governance(&mut transaction);
    let error = altered_supply
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("altered public aggregate supply");
    assert_error_contains(&error, "root does not match");
    assert_empty_and_unbudgeted(&transaction);

    let mut altered_proof = valid_bootstrap_instruction();
    let middle = altered_proof.proof.bytes.len() / 2;
    altered_proof.proof.bytes[middle] ^= 1;
    let state = state_with_activation(active_lifecycle());
    let mut block = state.block(test_header());
    let mut transaction = block.transaction();
    grant_governance(&mut transaction);
    let error = altered_proof
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("altered native proof");
    assert_error_contains(&error, "proof verification failed");
    assert_empty_and_unbudgeted(&transaction);
}

#[test]
fn pgc_bootstrap_rejects_each_preexisting_orphan_without_new_mutation() {
    #[derive(Clone, Copy, Debug)]
    enum Orphan {
        Invariant,
        Account,
        Root,
        Head,
    }

    let instruction = valid_bootstrap_instruction();
    let bootstrap_digest = instruction.bootstrap.digest().expect("bootstrap digest");
    let proof_digest = instruction.proof.digest().expect("proof digest");
    let root_provenance =
        PrivacyRootProvenanceV1::verified_bootstrap(bootstrap_digest, proof_digest, 9)
            .expect("root provenance");
    let account_provenance =
        PrivacyPgcAccountProvenanceV1::bootstrap(bootstrap_digest, proof_digest, 9)
            .expect("account provenance");
    let invariant_key =
        PrivacyPgcPoolInvariantKeyV1::new(instruction.bootstrap.namespace).expect("invariant key");
    let invariant = PrivacyPgcPoolInvariantV1::new(
        instruction.bootstrap.total_supply,
        instruction.bootstrap.initial_root,
        bootstrap_digest,
        proof_digest,
    )
    .expect("invariant");
    let first_account = &instruction.bootstrap.accounts[0];
    let account_key =
        PrivacyPgcAccountKeyV1::new(instruction.bootstrap.namespace, first_account.public_key)
            .expect("account key");
    let account_state = PrivacyPgcAccountStateV1::new(
        first_account.encrypted_balance,
        instruction.bootstrap.initial_epoch,
        account_provenance,
    )
    .expect("account state");
    let root_key = PrivacyRootKeyV1::new(
        instruction.bootstrap.namespace,
        PrivacyRootRoleV1::PgcAccountState,
        instruction.bootstrap.initial_epoch,
        instruction.bootstrap.initial_root,
    )
    .expect("root key");
    let head_key = PrivacyRootHeadKeyV1::new(
        instruction.bootstrap.namespace,
        PrivacyRootRoleV1::PgcAccountState,
    )
    .expect("head key");
    let head = PrivacyRootHeadRecordV1::new(
        instruction.bootstrap.initial_epoch,
        instruction.bootstrap.initial_root,
        root_provenance,
        None,
    )
    .expect("root head");

    for orphan in [
        Orphan::Invariant,
        Orphan::Account,
        Orphan::Root,
        Orphan::Head,
    ] {
        let state = state_with_activation(active_lifecycle());
        let mut block = state.block(test_header());
        let mut transaction = block.transaction();
        grant_governance(&mut transaction);
        match orphan {
            Orphan::Invariant => {
                transaction
                    .world
                    .privacy_pgc_pool_invariants
                    .insert(invariant_key, invariant);
            }
            Orphan::Account => {
                transaction
                    .world
                    .privacy_pgc_accounts
                    .insert(account_key, account_state);
            }
            Orphan::Root => {
                transaction
                    .world
                    .privacy_roots
                    .insert(root_key, root_provenance);
            }
            Orphan::Head => {
                transaction.world.privacy_root_heads.insert(head_key, head);
            }
        }
        let counts_before = privacy_map_counts(&transaction);
        let budget_before = transaction.privacy_budget_for_testing();
        assert!(
            valid_bootstrap_instruction()
                .execute(&ALICE_ID, &mut transaction)
                .is_err(),
            "{orphan:?} must reject"
        );
        assert_eq!(
            privacy_map_counts(&transaction),
            counts_before,
            "{orphan:?}: rejection added privacy state"
        );
        assert_eq!(
            transaction.privacy_budget_for_testing(),
            budget_before,
            "{orphan:?}: rejection consumed privacy budget"
        );
    }
}

#[test]
fn successful_pgc_bootstrap_is_atomic_and_double_bootstrap_rejects() {
    let instruction = valid_bootstrap_instruction();
    let encoded_action_bytes = u64::try_from(
        norito::to_bytes(&instruction)
            .expect("instruction encoding")
            .len(),
    )
    .expect("encoded length");
    let state = state_with_activation(active_lifecycle());
    let mut block = state.block(test_header());

    {
        let mut transaction = block.transaction();
        grant_governance(&mut transaction);
        instruction
            .clone()
            .execute(&ALICE_ID, &mut transaction)
            .expect("complete native bootstrap");
        assert_eq!(privacy_map_counts(&transaction), (1, 16, 1, 1));
        assert_eq!(
            transaction.privacy_budget_for_testing(),
            (1, encoded_action_bytes, 1, encoded_action_bytes)
        );
        transaction.apply();
    }

    {
        let mut transaction = block.transaction();
        let counts_before = privacy_map_counts(&transaction);
        let budget_before = transaction.privacy_budget_for_testing();
        let error = instruction
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("double bootstrap");
        assert_parameter_contains(&error, "already initialized");
        assert_eq!(privacy_map_counts(&transaction), counts_before);
        assert_eq!(transaction.privacy_budget_for_testing(), budget_before);
    }
}

#[test]
fn payment_rejects_missing_stale_substituted_and_consumed_intent_before_effects() {
    let bootstrap = valid_bootstrap_instruction();
    let payment = valid_payment_instruction();
    let state = state_with_activation(active_lifecycle());
    let mut block = state.block(test_header());
    {
        let mut transaction = block.transaction();
        grant_governance(&mut transaction);
        bootstrap
            .execute(&ALICE_ID, &mut transaction)
            .expect("complete native bootstrap");
        transaction.apply();
    }

    let assert_unchanged = |transaction: &StateTransaction<'_, '_>,
                            expected_maps: (usize, usize, usize, usize),
                            expected_budget: (u32, u64, u32, u64)| {
        assert_eq!(privacy_map_counts(transaction), expected_maps);
        assert_eq!(
            transaction.privacy_budget_for_testing(),
            expected_budget,
            "intent rejection must not reserve privacy budget"
        );
    };

    {
        let mut transaction = block.transaction();
        let before = privacy_map_counts(&transaction);
        let budget_before = transaction.privacy_budget_for_testing();
        let error = payment
            .clone()
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("contract, trigger, IVM, and ad-hoc paths have no direct binding");
        assert_parameter_contains(&error, "no bound direct");
        assert_unchanged(&transaction, before, budget_before);
    }

    {
        let mut transaction = block.transaction();
        let before = privacy_map_counts(&transaction);
        let budget_before = transaction.privacy_budget_for_testing();
        let submission_hash = crate::privacy::privacy_signed_submission_hash_v1(&payment)
            .expect("payment submission hash");
        transaction.bind_privacy_transaction_intent_v1(Some((
            PrivacyTransactionIntentDigestV1::new([0xEE; 32]),
            submission_hash,
        )));
        let error = payment
            .clone()
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("stale signed-payload binding");
        assert_parameter_contains(&error, "digest differs");
        assert_unchanged(&transaction, before, budget_before);
    }

    {
        let mut substituted = payment.clone();
        substituted.envelope.proof.bytes_mut().bytes[0] ^= 1;
        let mut transaction = block.transaction();
        let before = privacy_map_counts(&transaction);
        let budget_before = transaction.privacy_budget_for_testing();
        bind_payment_instruction(&mut transaction, &payment);
        let error = substituted
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("child overlay substituted another proof");
        assert_parameter_contains(&error, "differs from the exact direct");
        assert_unchanged(&transaction, before, budget_before);
    }

    {
        let mut transaction = block.transaction();
        let before = privacy_map_counts(&transaction);
        let budget_before = transaction.privacy_budget_for_testing();
        bind_payment_instruction(&mut transaction, &payment);
        let digest = payment
            .envelope
            .statement
            .context()
            .transaction_intent_digest;
        let submission_hash = crate::privacy::privacy_signed_submission_hash_v1(&payment)
            .expect("payment submission hash");
        transaction
            .consume_privacy_transaction_intent_v1(digest, submission_hash)
            .expect("simulate prior child consumption");
        let error = payment
            .execute(&ALICE_ID, &mut transaction)
            .expect_err("the exact submission cannot be replayed in a child overlay");
        assert_parameter_contains(&error, "already been consumed");
        assert_unchanged(&transaction, before, budget_before);
    }
}

#[test]
fn tampered_pgc_payment_proof_preserves_every_state_map_and_budget() {
    let bootstrap = valid_bootstrap_instruction();
    let mut payment = valid_payment_instruction();
    let PrivacyProofV1::AnonymousPgcKOutOfNV1(proof) = &mut payment.envelope.proof else {
        unreachable!("Anonymous PGC payment fixture")
    };
    let middle = proof.bytes.len() / 2;
    proof.bytes[middle] ^= 1;

    let state = state_with_activation(active_lifecycle());
    let mut block = state.block(test_header());
    {
        let mut transaction = block.transaction();
        grant_governance(&mut transaction);
        bootstrap
            .execute(&ALICE_ID, &mut transaction)
            .expect("complete native bootstrap");
        transaction.apply();
    }

    let mut transaction = block.transaction();
    let invariants_before = pgc_invariant_entries(&transaction);
    let accounts_before = pgc_account_entries(&transaction);
    let roots_before = privacy_root_entries(&transaction);
    let heads_before = privacy_root_head_entries(&transaction);
    let budget_before = transaction.privacy_budget_for_testing();

    bind_payment_instruction(&mut transaction, &payment);
    let error = payment
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("one-bit proof mutation");
    assert_eq!(
        smart_contract_parameter_message(&error),
        "privacy proof admission rejected: native Anonymous-PGC verification failed: \
             Anonymous-PGC payment proof equation failed",
        "unexpected typed proof rejection: {error:?}"
    );
    assert_eq!(pgc_invariant_entries(&transaction), invariants_before);
    assert_eq!(pgc_account_entries(&transaction), accounts_before);
    assert_eq!(privacy_root_entries(&transaction), roots_before);
    assert_eq!(privacy_root_head_entries(&transaction), heads_before);
    assert_eq!(
        transaction.privacy_budget_for_testing(),
        budget_before,
        "failed native verification cannot reserve transaction or block budget"
    );
}

#[test]
fn verified_pgc_payment_replaces_complete_table_atomically_and_replay_rejects() {
    let bootstrap = valid_bootstrap_instruction();
    let payment = valid_payment_instruction();
    let payment_bytes = u64::try_from(
        norito::to_bytes(&payment.envelope)
            .expect("payment encoding")
            .len(),
    )
    .expect("payment length");
    let state = state_with_activation(active_lifecycle());
    let header = test_header();
    let header_hash = header.hash();
    let mut block = state.block(header);

    {
        let mut transaction = block.transaction();
        grant_governance(&mut transaction);
        bootstrap
            .clone()
            .execute(&ALICE_ID, &mut transaction)
            .expect("complete native bootstrap");
        transaction.apply();
    }

    {
        let mut transaction = block.transaction();
        let invariant_key = PrivacyPgcPoolInvariantKeyV1::new(bootstrap.bootstrap.namespace)
            .expect("invariant key");
        let invariant_before = *transaction
            .world
            .privacy_pgc_pool_invariants
            .get(&invariant_key)
            .expect("bootstrapped invariant");
        let first_key = PrivacyPgcAccountKeyV1::new(
            bootstrap.bootstrap.namespace,
            bootstrap.bootstrap.accounts[0].public_key,
        )
        .expect("first account key");
        let first_balance_before = transaction
            .world
            .privacy_pgc_accounts
            .get(&first_key)
            .expect("first account")
            .encrypted_balance();

        bind_payment_instruction(&mut transaction, &payment);
        payment
            .clone()
            .execute(&ALICE_ID, &mut transaction)
            .expect("complete native payment");
        assert_eq!(privacy_map_counts(&transaction), (1, 16, 2, 1));
        assert_eq!(
            transaction
                .world
                .privacy_pgc_pool_invariants
                .get(&invariant_key),
            Some(&invariant_before),
            "payments cannot replace bootstrap supply provenance"
        );
        assert_ne!(
            transaction
                .world
                .privacy_pgc_accounts
                .get(&first_key)
                .expect("updated first account")
                .encrypted_balance(),
            first_balance_before,
            "the complete successor table must replace current ciphertexts"
        );
        let head_key = PrivacyRootHeadKeyV1::new(
            bootstrap.bootstrap.namespace,
            PrivacyRootRoleV1::PgcAccountState,
        )
        .expect("head key");
        assert_eq!(
            transaction
                .world
                .privacy_root_heads
                .get(&head_key)
                .expect("payment head")
                .epoch(),
            2
        );
        let budget = transaction.privacy_budget_for_testing();
        assert_eq!(budget.0, 1);
        assert_eq!(budget.1, payment_bytes);
        assert_eq!(budget.2, 2);
        transaction.apply();
    }

    {
        let mut transaction = block.transaction();
        let mut next_limits = PrivacyConsensusLimitsV1::taira_default();
        next_limits.retained_root_count = 1;
        SchedulePrivacyConsensusPolicyTighteningV1::new(TEST_BLOCK_HEIGHT + 300, next_limits)
            .execute(&ALICE_ID, &mut transaction)
            .expect("schedule exact delayed PGC retention tightening");
        transaction.apply();
    }
    block.commit().expect("commit bootstrap and payment block");

    let next_header = test_block_header(
        NonZeroU64::new(TEST_BLOCK_HEIGHT + 300).expect("effective height"),
        Some(header_hash),
        1_800_000_000_001,
    );
    let mut next_block = state.block(next_header);
    let mut transaction = next_block.transaction();
    assert_eq!(
        privacy_map_counts(&transaction),
        (1, 16, 1, 1),
        "effective-height hook must prune PGC history to the tightened cap"
    );
    let head_key = PrivacyRootHeadKeyV1::new(
        bootstrap.bootstrap.namespace,
        PrivacyRootRoleV1::PgcAccountState,
    )
    .expect("PGC head key");
    let head = transaction
        .world
        .privacy_root_heads
        .get(&head_key)
        .expect("pruned PGC head");
    let anchor = head
        .retention_anchor()
        .expect("pruning must commit the removed prefix anchor");
    assert_eq!(anchor.epoch(), bootstrap.bootstrap.initial_epoch);
    assert_eq!(anchor.root(), bootstrap.bootstrap.initial_root);
    assert_eq!(
        transaction
            .world
            .privacy_consensus_policy
            .get()
            .current_limits
            .retained_root_count,
        1
    );
    assert_eq!(
        transaction
            .world
            .privacy_consensus_policy
            .get()
            .pending_tightening,
        None
    );
    let counts_before = privacy_map_counts(&transaction);
    bind_payment_instruction(&mut transaction, &payment);
    let error = payment
        .execute(&ALICE_ID, &mut transaction)
        .expect_err("stale payment replay");
    assert!(
        smart_contract_parameter_message(&error).contains("StaleHead"),
        "unexpected replay rejection: {error:?}"
    );
    assert_eq!(privacy_map_counts(&transaction), counts_before);
    assert_eq!(
        transaction.privacy_budget_for_testing(),
        (0, 0, 0, 0),
        "failed replay must not consume the new block budget"
    );
}
