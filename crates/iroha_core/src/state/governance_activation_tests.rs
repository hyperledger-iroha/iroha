fn fee_sponsor_activation_lease(
    program_id: FeeSponsorProgramId,
    revision: u64,
    expires_at_height: u64,
) -> VerifiedFeeSponsorVaultAllocation {
    use iroha_model_base::topology::DataSpaceId;
    let asset_definition_id = AssetDefinitionId::parse_address_literal(
        &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
    )
    .expect("default fee asset is canonical");
    let lease_id =
        Hash::new(format!("fee-sponsor-activation-{revision}-{expires_at_height}").as_bytes());
    VerifiedFeeSponsorVaultAllocation::new(
        program_id,
        revision,
        asset_definition_id,
        Quantity::from(10_u32),
        DataSpaceId::UNIVERSAL,
        1,
        Hash::new(b"fee-sponsor-activation-source-state"),
        expires_at_height,
        lease_id,
        Hash::new(b"fee-sponsor-activation-proof"),
        *Hash::new(b"fee-sponsor-activation-statement").as_ref(),
        Hash::new(b"fee-sponsor-activation-proof-digest"),
        1,
        *Hash::new(b"fee-sponsor-activation-manifest").as_ref(),
        AxtFastpqBinding {
            parameter: "fastpq-state-transition-stark-v1".to_owned(),
            source_dsid: DataSpaceId::UNIVERSAL.as_u64(),
            source_dataspace: "universal".to_owned(),
            source_receipt_id: "fee-sponsor-activation".to_owned(),
            source_tx_commitment: "aa".repeat(32),
            claim_type: "fee_sponsor_vault_allocation".to_owned(),
            claim_digest: "bb".repeat(32),
            witness_commitment: "cc".repeat(32),
            policy_commitment: "dd".repeat(32),
            verified_effect_type: "fee_sponsor_vault_allocation".to_owned(),
            corridor: "fee-sponsor".to_owned(),
            verifier_id: "fastpq".to_owned(),
            verifier_version: "v1".to_owned(),
            target_dsids: vec![DataSpaceId::UNIVERSAL.as_u64()],
            effect_binding: None,
            remote_spend_intent_commitments: Vec::new(),
        },
    )
}
fn insert_fee_sponsor_activation_lease(
    world: &mut WorldTransaction<'_, '_>,
    record: VerifiedFeeSponsorVaultAllocation,
) {
    let key: StatePath = VerifiedFeeSponsorVaultAllocation::state_key_for(
        &record.program_id,
        &record.asset_definition_id,
        &record.lease_id,
    )
    .parse()
    .expect("verified allocation state key");
    let json = Json::try_new(record).expect("verified allocation JSON");
    world.smart_contract_state.insert(
        key,
        norito::to_bytes(&json).expect("verified allocation state"),
    );
}
#[test]
fn fee_sponsor_safe_activation_height_fails_closed_for_non_draining_lease() {
    let sponsor = fee_sponsor_activation_account(b"fee-sponsor-never-drains");
    let program_id =
        FeeSponsorProgramId::new(sponsor, "never_drains".parse().expect("program name"));
    let record = fee_sponsor_activation_lease(program_id.clone(), 1, u64::MAX);
    let mut world = World::default();
    let key: StatePath = VerifiedFeeSponsorVaultAllocation::state_key_for(
        &record.program_id,
        &record.asset_definition_id,
        &record.lease_id,
    )
    .parse()
    .expect("verified allocation state key");
    world.smart_contract_state_mut_for_testing().insert(
        key,
        norito::to_bytes(&Json::try_new(record).expect("verified allocation JSON"))
            .expect("verified allocation state"),
    );
    let world = world.block();
    let error = fee_sponsor_revision_safe_activation_height(&world, &program_id, 2, 2, 2)
        .expect_err("u64::MAX lease must not admit a successor revision");
    assert!(error.contains("never drains"));
}
#[test]
fn fee_sponsor_safe_activation_height_clamps_elapsed_lower_bound() {
    let sponsor = fee_sponsor_activation_account(b"fee-sponsor-elapsed-activation");
    let program_id = FeeSponsorProgramId::new(sponsor, "elapsed".parse().expect("program name"));
    let world = World::default();
    let world = world.block();
    for (requested, expected) in [(0, 146), (144, 146), (146, 146), (147, 147)] {
        assert_eq!(
            fee_sponsor_revision_safe_activation_height(&world, &program_id, 1, 146, requested)
                .expect("requested activation is a lower bound"),
            expected
        );
    }
}
#[test]
fn fee_sponsor_safe_activation_height_preserves_later_request() {
    let sponsor = fee_sponsor_activation_account(b"fee-sponsor-later-activation");
    let program_id = FeeSponsorProgramId::new(sponsor, "later".parse().expect("program name"));
    let record = fee_sponsor_activation_lease(program_id.clone(), 1, 5);
    let mut world = World::default();
    let key: StatePath = VerifiedFeeSponsorVaultAllocation::state_key_for(
        &record.program_id,
        &record.asset_definition_id,
        &record.lease_id,
    )
    .parse()
    .expect("verified allocation state key");
    world.smart_contract_state_mut_for_testing().insert(
        key,
        norito::to_bytes(&Json::try_new(record).expect("verified allocation JSON"))
            .expect("verified allocation state"),
    );
    let world = world.block();
    assert_eq!(
        fee_sponsor_revision_safe_activation_height(&world, &program_id, 2, 2, 9)
            .expect("finite lease drains"),
        9
    );
    assert_eq!(
        fee_sponsor_revision_safe_activation_height(&world, &program_id, 2, 2, 2)
            .expect("finite lease drains"),
        6
    );
    assert_eq!(
        fee_sponsor_revision_safe_activation_height(&world, &program_id, 2, 2, 0)
            .expect("elapsed lower bound cannot bypass a live older-revision lease"),
        6
    );
    assert_eq!(
        fee_sponsor_revision_safe_activation_height(&world, &program_id, 2, 5, 1)
            .expect("lease remains live through its expiry height"),
        6
    );
    assert_eq!(
        fee_sponsor_revision_safe_activation_height(&world, &program_id, 2, 6, 1)
            .expect("expired lease cannot move activation behind current height"),
        6
    );
}
#[test]
fn fee_sponsor_revision_activation_materializes_at_scheduled_block_height() {
    use iroha_data_model::nexus::{
        FeeSponsorEligibility, FeeSponsorProgramActivation, FeeSponsorProgramRevisionKey,
    };
    let sponsor = fee_sponsor_activation_account(b"fee-sponsor-activation");
    let program_id = FeeSponsorProgramId::new(sponsor, "scheduled".parse().expect("program name"));
    let revision = FeeSponsorProgramRevision {
        program_id: program_id.clone(),
        revision: 1,
        eligibility: FeeSponsorEligibility::EnrolledOnly,
        rules: Vec::new(),
        asset_budgets: Vec::new(),
    };
    let mut program = FeeSponsorProgram::new(program_id.clone(), program_id.sponsor.clone());
    program.staged_revision = Some(1);
    program.scheduled_activation = Some(FeeSponsorProgramActivation {
        revision: 1,
        activate_at_height: 2,
    });
    let state = State::new(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let first_header = BlockHeader::new(NonZeroU64::new(1).unwrap(), None, None, 0, 0);
    let mut first_block = state.block(first_header);
    {
        let mut transaction = first_block.transaction();
        transaction.world.fee_sponsor_program_revisions.insert(
            FeeSponsorProgramRevisionKey::new(program_id.clone(), 1),
            revision,
        );
        transaction.world.store_fee_sponsor_program(program);
        transaction.apply();
    }
    first_block
        .commit_empty_block_for_testing()
        .expect("commit scheduled program");
    let second_header = BlockHeader::new(NonZeroU64::new(2).unwrap(), None, None, 0, 0);
    let second_block = state.block(second_header);
    let activated = second_block
        .world
        .fee_sponsor_programs
        .get(&program_id)
        .expect("scheduled program exists");
    assert_eq!(activated.active_revision, Some(1));
    assert_eq!(activated.staged_revision, None);
    assert_eq!(activated.scheduled_activation, None);
    assert_eq!(activated.lifecycle, FeeSponsorProgramLifecycle::Active);
}
#[test]
fn fee_sponsor_revision_activation_waits_for_old_lease_to_drain() {
    use iroha_data_model::nexus::{
        FeeSponsorEligibility, FeeSponsorProgramActivation, FeeSponsorProgramRevisionKey,
    };
    let sponsor = fee_sponsor_activation_account(b"fee-sponsor-drain-activation");
    let program_id = FeeSponsorProgramId::new(sponsor, "drain".parse().expect("program name"));
    let revision = |revision| FeeSponsorProgramRevision {
        program_id: program_id.clone(),
        revision,
        eligibility: FeeSponsorEligibility::EnrolledOnly,
        rules: Vec::new(),
        asset_budgets: Vec::new(),
    };
    let mut program = FeeSponsorProgram::new(program_id.clone(), program_id.sponsor.clone());
    program.lifecycle = FeeSponsorProgramLifecycle::Active;
    program.active_revision = Some(1);
    program.staged_revision = Some(2);
    program.scheduled_activation = Some(FeeSponsorProgramActivation {
        revision: 2,
        activate_at_height: 2,
    });
    let state = State::new(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let first_header = BlockHeader::new(NonZeroU64::new(1).unwrap(), None, None, 0, 0);
    let mut first_block = state.block(first_header);
    {
        let mut transaction = first_block.transaction();
        for revision in [revision(1), revision(2)] {
            transaction.world.fee_sponsor_program_revisions.insert(
                FeeSponsorProgramRevisionKey::new(program_id.clone(), revision.revision),
                revision,
            );
        }
        transaction.world.store_fee_sponsor_program(program);
        insert_fee_sponsor_activation_lease(
            &mut transaction.world,
            fee_sponsor_activation_lease(program_id.clone(), 1, 3),
        );
        transaction.apply();
    }
    first_block
        .commit_empty_block_for_testing()
        .expect("commit scheduled program");
    let second_header = BlockHeader::new(NonZeroU64::new(2).unwrap(), None, None, 0, 0);
    let second_block = state.block(second_header);
    let deferred = second_block
        .world
        .fee_sponsor_programs
        .get(&program_id)
        .expect("scheduled program exists");
    assert_eq!(deferred.active_revision, Some(1));
    assert_eq!(
        deferred.scheduled_activation,
        Some(FeeSponsorProgramActivation {
            revision: 2,
            activate_at_height: 4,
        })
    );
    second_block
        .commit_empty_block_for_testing()
        .expect("commit deferred activation");
    let third_header = BlockHeader::new(NonZeroU64::new(3).unwrap(), None, None, 0, 0);
    state
        .block(third_header)
        .commit_empty_block_for_testing()
        .expect("commit final lease height");
    let fourth_header = BlockHeader::new(NonZeroU64::new(4).unwrap(), None, None, 0, 0);
    let fourth_block = state.block(fourth_header);
    let activated = fourth_block
        .world
        .fee_sponsor_programs
        .get(&program_id)
        .expect("scheduled program exists");
    assert_eq!(activated.active_revision, Some(2));
    assert_eq!(activated.staged_revision, None);
    assert_eq!(activated.scheduled_activation, None);
}
fn fee_sponsor_activation_account(seed: &[u8]) -> iroha_data_model::account::AccountId {
    iroha_data_model::account::AccountId::new(
        iroha_crypto::KeyPair::try_from_seed(seed.to_vec(), iroha_crypto::Algorithm::Ed25519)
            .expect("derive fee-sponsor activation fixture key")
            .public_key()
            .clone(),
    )
}

#[test]
fn fee_sponsor_activation_index_rebuild_keeps_both_schedule_cuts() {
    use iroha_data_model::nexus::FeeSponsorProgramActivation;
    let sponsor = fee_sponsor_activation_account(b"fee-sponsor-index-cut");
    let id = FeeSponsorProgramId::new(sponsor.clone(), "index".parse().unwrap());
    let stable = FeeSponsorProgramId::new(sponsor.clone(), "stable".parse().unwrap());
    let cancelled = FeeSponsorProgramId::new(sponsor.clone(), "cancelled".parse().unwrap());
    let mut program = FeeSponsorProgram::new(id.clone(), sponsor.clone());
    program.staged_revision = Some(1);
    let rows = Storage::default();
    for height in [8, 12] {
        let mut block = rows.block();
        program.scheduled_activation = Some(FeeSponsorProgramActivation {
            revision: 1,
            activate_at_height: height,
        });
        block.insert(id.clone(), program.clone());
        if height == 8 {
            let mut unchanged = FeeSponsorProgram::new(stable.clone(), sponsor.clone());
            unchanged.staged_revision = Some(1);
            unchanged.scheduled_activation = program.scheduled_activation;
            block.insert(stable.clone(), unchanged);
        }
        let mut other = FeeSponsorProgram::new(cancelled.clone(), sponsor.clone());
        other.staged_revision = Some(1);
        if height == 8 {
            other.scheduled_activation = program.scheduled_activation;
        }
        block.insert(cancelled.clone(), other);
        block.commit();
    }
    let index = fee_sponsor_activation_index_storage(&rows);
    {
        let now = index.view();
        assert_eq!(now.get(&(12, id.clone())), Some(&()));
        assert_eq!(now.get(&(8, id.clone())), None);
        assert_eq!(now.get(&(8, stable.clone())), Some(&()));
        assert_eq!(now.get(&(8, cancelled.clone())), None);
        assert_eq!(now.iter().count(), 2);
    }
    let previous = index.block_and_revert();
    assert_eq!(previous.get(&(12, id.clone())), None);
    assert_eq!(previous.get(&(8, id)), Some(&()));
    assert_eq!(previous.get(&(8, stable)), Some(&()));
    assert_eq!(previous.get(&(8, cancelled)), Some(&()));
    assert_eq!(previous.iter().count(), 3);
}

#[test]
fn private_fee_sponsor_due_request_lapses_without_reopening_a_paused_program() {
    use iroha_data_model::nexus::FeeSponsorProgramActivation;
    use iroha_test_samples::ALICE_ID;

    let (state, _, _) = crate::executor::root_fees::private_sponsor_fixture();
    let id = FeeSponsorProgramId::new(ALICE_ID.clone(), "lapse".parse().unwrap());
    let mut program = FeeSponsorProgram::new(id.clone(), ALICE_ID.clone());
    program.lifecycle = FeeSponsorProgramLifecycle::Paused;
    program.active_revision = Some(1);
    program.staged_revision = Some(2);
    program.scheduled_activation = Some(FeeSponsorProgramActivation {
        revision: 2,
        activate_at_height: 2,
    });
    // A future request can lose its last enrollment before its height.
    let mut prior = state.world.block();
    prior
        .fee_sponsor_programs
        .insert(id.clone(), program.clone());
    prior
        .fee_sponsor_activation_index
        .insert((2, id.clone()), ());
    prior.commit();
    let block = state.block(BlockHeader::new(
        NonZeroU64::new(2).unwrap(),
        None,
        None,
        1,
        0,
    ));
    program.scheduled_activation = None;
    assert_eq!(block.world.fee_sponsor_programs.get(&id), Some(&program));
    assert!(
        block
            .world
            .fee_sponsor_activation_index
            .get(&(2, id))
            .is_none()
    );
}
